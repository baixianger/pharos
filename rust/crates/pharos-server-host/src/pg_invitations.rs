//! Invitation HTTP admission. The signup-enabled auth object is never mounted.
use axum::{
    body::{to_bytes, Body},
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use better_auth::{prelude::HttpMethod, server_api::EndpointInput};
use pharos_server::{
    business::{BusinessError, BusinessLedger},
    control::{ControlError, PgControlStore},
    identity::{
        build_auth_with_policy,
        invitations::{Invitation, InvitationError},
        CheckedIdentity, IdentityAuth, IdentityMembership, InvitationLedger, PgSessionAuthority,
        SignupPolicy,
    },
    tenant_access::MembershipAuthority,
    CreateError, InvitationCreateResult, InvitationCreateService, ManagedDeliveryConfig,
    ManagedDeliveryKeyResolver, TenantId,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

struct StateData {
    authority: PgSessionAuthority,
    trusted: IdentityAuth,
    identity: CheckedIdentity,
    memberships: IdentityMembership,
    control: PgControlStore,
    store: InvitationLedger,
    creator: InvitationCreateService,
    business: BusinessLedger,
    origins: HashSet<String>,
}
fn err(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":"Invitation request could not be completed"}})),
    )
        .into_response()
}
fn ok(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn unavailable() -> Response {
    err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}
fn accept_ledger_error(error: InvitationError) -> Response {
    match error {
        InvitationError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        InvitationError::Denied => err(StatusCode::BAD_REQUEST, "invitationInvalid"),
        InvitationError::Conflict => err(StatusCode::CONFLICT, "invitationAcceptanceInProgress"),
        InvitationError::Unavailable => unavailable(),
    }
}
fn origin<'a>(h: &'a HeaderMap, s: &StateData) -> Option<&'a str> {
    let mut values = h.get_all(header::ORIGIN).iter();
    match (values.next(), values.next()) {
        (Some(v), None) => v.to_str().ok().filter(|v| s.origins.contains(*v)),
        _ => None,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    email: String,
    role: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptBody {
    token: String,
    name: Option<String>,
    password: Option<String>,
}
async fn body<T: DeserializeOwned>(h: &HeaderMap, b: Body) -> Result<T, Response> {
    let mut c = h.get_all(header::CONTENT_TYPE).iter();
    if !matches!((c.next(),c.next()),(Some(v),None) if v.to_str().ok().and_then(|v|v.split(';').next()).map(str::trim)==Some("application/json"))
    {
        return Err(err(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let bytes = to_bytes(b, 16384)
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&bytes).map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))
}
fn forwarded(h: &HeaderMap) -> Result<HashMap<String, String>, Response> {
    let mut out = HashMap::new();
    for name in [header::COOKIE, header::AUTHORIZATION, header::ORIGIN] {
        let mut values = h.get_all(&name).iter();
        if let Some(v) = values.next() {
            if values.next().is_some() {
                return Err(err(StatusCode::BAD_REQUEST, "invalidRequest"));
            }
            out.insert(
                name.as_str().into(),
                v.to_str()
                    .map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))?
                    .into(),
            );
        }
    }
    Ok(out)
}
fn operation_key(h: &HeaderMap) -> Result<String, Response> {
    let mut values = h.get_all("idempotency-key").iter();
    match (values.next(), values.next()) {
        (Some(v), None) => match v.to_str() {
            Ok(s) if !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control) => {
                Ok(s.to_owned())
            }
            _ => Err(err(StatusCode::BAD_REQUEST, "invalidRequest")),
        },
        _ => Err(err(StatusCode::BAD_REQUEST, "invalidRequest")),
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs() as i64)
        .unwrap_or(i64::MAX)
}
fn summary(i: &Invitation) -> Value {
    let status = if i.status == "pending" && i.expires < now() {
        "expired"
    } else if i.status == "processing" {
        "accepting"
    } else {
        i.status.as_str()
    };
    let expires = better_auth::seaorm::sea_orm::prelude::DateTimeUtc::from_timestamp(i.expires, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();
    json!({"id":i.id,"email":i.email,"role":i.role,"status":status,"expiresAt":expires})
}
async fn admin(s: &StateData, h: &HeaderMap, tenant: &str) -> Result<(String, String), Response> {
    let principal = s
        .authority
        .authenticate(h)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?
        .principal()
        .to_owned();
    let tenant = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let grant = s
        .control
        .lookup_reserved_tenant(&principal, &tenant)
        .await
        .map_err(|e| match e {
            ControlError::Denied | ControlError::Invalid => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => unavailable(),
        })?;
    let role = s
        .memberships
        .role(&principal, &grant.organization_id)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "forbidden"))?;
    if !role
        .split(',')
        .map(str::trim)
        .any(|r| r == "owner" || r == "admin")
    {
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    Ok((principal, grant.organization_id))
}
/// Creates only a detached PG invitation router; no readiness or tenant provisioning.
/// `auth_config` must be the same host-owned configuration used to build authority.
pub async fn router(
    authority: PgSessionAuthority,
    auth_config: better_auth::AuthConfig,
    origins: HashSet<String>,
    key_config: ManagedDeliveryConfig,
    resolver: &dyn ManagedDeliveryKeyResolver,
) -> Result<Router, &'static str> {
    if origins.is_empty() {
        return Err("invalid origins");
    }
    let pg = authority.checked_store();
    let identity = CheckedIdentity::from(pg.clone());
    let creator =
        InvitationCreateService::open(authority.clone(), auth_config.clone(), key_config, resolver)
            .await
            .map_err(|_| "invitation unavailable")?;
    let business = BusinessLedger::open_postgres(&pg)
        .await
        .map_err(|_| "business unavailable")?;
    let trusted = build_auth_with_policy(auth_config, &identity, SignupPolicy::BootstrapOnly)
        .await
        .map_err(|_| "identity unavailable")?;
    let control = PgControlStore::open(&pg)
        .await
        .map_err(|_| "control unavailable")?;
    let store = InvitationLedger::open_postgres(&pg)
        .await
        .map_err(|_| "invitation unavailable")?;
    let memberships = IdentityMembership::new(&identity);
    let state = Arc::new(StateData {
        authority,
        trusted,
        identity,
        memberships,
        control,
        store,
        creator,
        business,
        origins,
    });
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/invitations",
            get(list).post(create),
        )
        .route("/api/v1/tenants/{tenant}/invitations/{id}", delete(revoke))
        .route("/api/v1/invitations/accept", post(accept))
        .route(
            "/api/v1/organizations/{organization_id}/tenant",
            post(provision_unavailable),
        )
        .with_state(state))
}
// A reserved organization mapping is not a provisioned business tenant.
fn provision_err(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":"Request rejected"}})),
    )
        .into_response()
}
async fn provision_unavailable(
    State(s): State<Arc<StateData>>,
    Path(org): Path<String>,
    h: HeaderMap,
) -> Response {
    if origin(&h, &s).is_none() {
        return provision_err(StatusCode::FORBIDDEN, "forbidden");
    }
    let proof = match s.authority.authenticate(&h).await {
        Ok(Some(p)) => p,
        Ok(None) => return provision_err(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(_) => return provision_err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let key = match operation_key(&h) {
        Ok(k) => k,
        Err(_) => return provision_err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    match s.business.provision_postgres(&proof, &org, &key).await {
        Ok(tenant) => ok(json!({"tenantId":tenant.as_str(),"orgId":org})),
        Err(BusinessError::Denied) => provision_err(StatusCode::FORBIDDEN, "forbidden"),
        Err(BusinessError::Invalid) => provision_err(StatusCode::BAD_REQUEST, "invalidRequest"),
        Err(BusinessError::Conflict) => provision_err(StatusCode::CONFLICT, "conflict"),
        Err(BusinessError::UnknownCommit) => {
            provision_err(StatusCode::SERVICE_UNAVAILABLE, "uncertain")
        }
        _ => provision_err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

async fn list(
    State(s): State<Arc<StateData>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = admin(&s, &h, &tenant).await {
        return e;
    }
    match s.store.list(&tenant).await {
        Ok(items) => ok(json!({"invitations":items.iter().map(summary).collect::<Vec<_>>()})),
        Err(_) => unavailable(),
    }
}
async fn create(
    State(s): State<Arc<StateData>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if origin(&h, &s).is_none() {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (principal, org) = match admin(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v: CreateBody = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let email = v.email.trim().to_ascii_lowercase();
    let role = v.role.as_str();
    if !matches!(role, "member" | "admin") {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    if email.len() < 3
        || email.len() > 254
        || !email.is_ascii()
        || !email.contains('@')
        || email
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let key = match operation_key(&h) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let proof = match s.authority.authenticate(&h).await {
        Ok(Some(p)) if p.principal() == principal => p,
        Ok(Some(_)) | Ok(None) => return err(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(_) => return unavailable(),
    };
    let member = match s.memberships.membership_id(&principal, &org).await {
        Ok(Some(v)) => v,
        Ok(None) => return err(StatusCode::FORBIDDEN, "forbidden"),
        Err(_) => return unavailable(),
    };
    let issued = match s
        .creator
        .create_or_replay(&proof, &h, &tenant, &org, &member, &key, &email, role)
        .await
    {
        Ok(InvitationCreateResult::Issued {
            invitation_id,
            token,
            expires,
        }) => (invitation_id, token, expires),
        Ok(InvitationCreateResult::Uncertain) | Err(CreateError::UnknownCommit) => {
            return err(StatusCode::SERVICE_UNAVAILABLE, "uncertain");
        }
        Err(CreateError::Invalid) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        Err(CreateError::Denied) => return err(StatusCode::FORBIDDEN, "forbidden"),
        Err(CreateError::Conflict) => return err(StatusCode::CONFLICT, "conflict"),
        Err(CreateError::Unavailable) => return unavailable(),
    };
    let item = match s.store.lookup(&issued.1).await {
        Ok(v)
            if v.id == issued.0
                && v.tenant == tenant
                && v.expires == issued.2
                && v.status == "pending"
                && v.expires > now() =>
        {
            v
        }
        _ => return unavailable(),
    };
    let Some(origin) = origin(&h, &s) else {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    ok(
        json!({"invitation":summary(&item),"acceptLink":format!("{origin}/invite#token={}",issued.1.as_str())}),
    )
}
async fn revoke(
    State(s): State<Arc<StateData>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if origin(&h, &s).is_none() {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    if let Err(e) = admin(&s, &h, &tenant).await {
        return e;
    }
    let item = match s.store.list(&tenant).await {
        Ok(v) => v.into_iter().find(|v| v.id == id),
        Err(_) => return unavailable(),
    };
    let Some(item) = item else {
        return err(StatusCode::NOT_FOUND, "invitationInvalid");
    };
    if item.status == "processing" {
        return err(StatusCode::CONFLICT, "invitationAcceptanceInProgress");
    }
    if item.status != "revoked" {
        match s.store.revoke(&tenant, &id).await {
            Ok(()) => (),
            Err(InvitationError::Denied) => {
                return err(StatusCode::CONFLICT, "invitationAcceptanceInProgress");
            }
            Err(_) => return unavailable(),
        }
    }
    let headers = match forwarded(&h) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let canceled = s
        .trusted
        .call_endpoint(
            HttpMethod::Post,
            "/organization/cancel-invitation",
            EndpointInput {
                headers: Some(headers),
                body: Some(json!({"invitationId":item.framework_id})),
                ..Default::default()
            },
        )
        .await;
    if canceled.is_err()
        && !matches!(s.identity.invitation_status(&item.framework_id).await, Ok(Some(ref v)) if v=="canceled")
    {
        return unavailable();
    }
    ok(json!({"revoked":true}))
}
async fn accept(State(s): State<Arc<StateData>>, h: HeaderMap, b: Body) -> Response {
    if origin(&h, &s).is_none() {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let v: AcceptBody = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let token = v.token.as_str();
    if token.len() != 69 {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let item = match s.store.lookup(token).await {
        Ok(v) => v,
        Err(error) => return accept_ledger_error(error),
    };
    if item.status == "revoked" {
        return err(StatusCode::CONFLICT, "invitationRevoked");
    }
    if item.status == "accepted" {
        return err(StatusCode::CONFLICT, "invitationConsumed");
    }
    if item.expires < now() && item.status == "pending" {
        return err(StatusCode::CONFLICT, "invitationExpired");
    }
    let principal = match s.authority.authenticate(&h).await {
        Ok(v) => v.map(|p| p.principal().to_owned()),
        Err(_) => return unavailable(),
    };
    let mut created_cookie = None;
    let (principal, headers) = if let Some(p) = principal {
        let email = match s.identity.user_email(&p).await {
            Ok(Some(v)) => v,
            Ok(None) => return err(StatusCode::FORBIDDEN, "invitationEmailMismatch"),
            Err(_) => return unavailable(),
        };
        if !email.eq_ignore_ascii_case(&item.email) {
            return err(StatusCode::FORBIDDEN, "invitationEmailMismatch");
        }
        if item.status == "pending" {
            if let Err(error) = s.store.claim(token).await {
                return accept_ledger_error(error);
            }
        }
        let headers = match forwarded(&h) {
            Ok(v) => v,
            Err(e) => return e,
        };
        (p, headers)
    } else {
        if item.status != "pending" && item.status != "processing" {
            return err(StatusCode::UNAUTHORIZED, "invitationAuthenticationRequired");
        }
        match s.identity.user_id_for_email(&item.email).await {
            Ok(Some(_)) => {
                return err(StatusCode::UNAUTHORIZED, "invitationAuthenticationRequired");
            }
            Err(_) => return unavailable(),
            _ => {}
        }
        let Some(name) = v
            .name
            .as_deref()
            .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        else {
            return err(StatusCode::BAD_REQUEST, "invalidRequest");
        };
        let Some(password) = v
            .password
            .as_deref()
            .filter(|v| v.len() >= 8 && v.len() <= 1024)
        else {
            return err(StatusCode::BAD_REQUEST, "invalidRequest");
        };
        if item.status == "pending" {
            if let Err(error) = s.store.claim(token).await {
                return accept_ledger_error(error);
            }
        }
        let signup = match s
            .trusted
            .call_endpoint(
                HttpMethod::Post,
                "/sign-up/email",
                EndpointInput {
                    body: Some(json!({"email":item.email,"name":name,"password":password})),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(v) => v,
            Err(_) => return unavailable(),
        };
        let value = match signup.body.json() {
            Ok(Some(v)) => v,
            _ => return unavailable(),
        };
        let Some(p) = value["user"]["id"].as_str() else {
            return unavailable();
        };
        let actual = match s.identity.user_id_for_email(&item.email).await {
            Ok(Some(v)) => v,
            _ => return unavailable(),
        };
        if actual != p {
            return err(StatusCode::UNAUTHORIZED, "invitationAuthenticationRequired");
        }
        let Some(cookie) = signup
            .headers
            .get_all("set-cookie")
            .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
            .map(str::to_owned)
        else {
            return unavailable();
        };
        created_cookie = Some(cookie.clone());
        (p.to_owned(), HashMap::from([("cookie".into(), cookie)]))
    };
    let result = s
        .trusted
        .call_endpoint(
            HttpMethod::Post,
            "/organization/accept-invitation",
            EndpointInput {
                headers: Some(headers),
                body: Some(json!({"invitationId":item.framework_id})),
                ..Default::default()
            },
        )
        .await;
    if result.is_err() {
        let status = s.identity.invitation_status(&item.framework_id).await;
        let membership = s.memberships.role(&principal, &item.organization).await;
        if !matches!(status,Ok(Some(ref v)) if v=="accepted") || !matches!(membership, Ok(Some(_)))
        {
            return unavailable();
        }
    }
    if let Some(cookie) = created_cookie {
        if s.trusted
            .call_endpoint(
                HttpMethod::Post,
                "/sign-out",
                EndpointInput {
                    headers: Some(HashMap::from([("cookie".into(), cookie)])),
                    ..Default::default()
                },
            )
            .await
            .is_err()
        {
            return unavailable();
        }
    }
    if s.store.finish(&item.id).await.is_err() {
        return unavailable();
    }
    ok(json!({"accepted":true,"tenantId":item.tenant,"requiresLogin":true}))
}

#[cfg(test)]
mod controls {
    use super::*;
    #[test]
    fn typed_inputs_reject_injected_authority_and_credentials() {
        assert!(serde_json::from_str::<CreateBody>(
            r#"{"email":"person@example.test","role":"member"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<CreateBody>(
            r#"{"email":"person@example.test","role":"member","tenant":"other"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<AcceptBody>(
            r#"{"token":"synthetic","principal":"forged"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<AcceptBody>(
            r#"{"token":"synthetic","name":"a","password":"x","role":"owner"}"#
        )
        .is_err());
    }
    #[test]
    fn forwarded_credentials_must_be_unique() {
        let mut h = HeaderMap::new();
        h.append(header::AUTHORIZATION, "Bearer synthetic-a".parse().unwrap());
        h.append(header::AUTHORIZATION, "Bearer synthetic-b".parse().unwrap());
        assert!(forwarded(&h).is_err());
    }
}
