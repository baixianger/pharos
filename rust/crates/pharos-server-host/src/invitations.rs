//! Invitation HTTP admission. The signup-enabled auth object is never mounted.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use better_auth::{prelude::HttpMethod, server_api::EndpointInput};
use pharos_server::{
    TenantId,
    identity::{
        CheckedIdentity, IdentityAuth, IdentityMembership, InvitationLedger, authenticate_headers,
        invitations::{Invitation, InvitationError},
    },
    tenant_access::TenantAccess,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

struct StateData {
    auth: IdentityAuth,
    trusted: IdentityAuth,
    identity: CheckedIdentity,
    memberships: IdentityMembership,
    tenants: TenantAccess<IdentityMembership>,
    store: InvitationLedger,
    origin: String,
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
fn origin(h: &HeaderMap, s: &StateData) -> bool {
    let mut values = h.get_all(header::ORIGIN).iter();
    matches!((values.next(),values.next()),(Some(v),None) if v.to_str().ok()==Some(s.origin.as_str()))
}
async fn body(h: &HeaderMap, b: Body) -> Result<Value, Response> {
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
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
    let principal = authenticate_headers(&s.auth, h)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let tenant = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (grant, _) = s
        .tenants
        .resolve(&principal, &tenant)
        .await
        .map_err(|e| match e {
            pharos_server::tenant_access::AccessError::Denied => {
                err(StatusCode::FORBIDDEN, "forbidden")
            }
            pharos_server::tenant_access::AccessError::Unavailable => unavailable(),
        })?;
    let role = s
        .memberships
        .role(&principal, &grant.org_id)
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
    Ok((principal, grant.org_id))
}
pub fn router(
    auth: IdentityAuth,
    trusted: IdentityAuth,
    identity: CheckedIdentity,
    tenants: TenantAccess<IdentityMembership>,
    store: InvitationLedger,
    origin: String,
) -> Router {
    let memberships = IdentityMembership::new(&identity);
    let state = Arc::new(StateData {
        auth,
        trusted,
        identity,
        memberships,
        tenants,
        store,
        origin,
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/invitations",
            get(list).post(create),
        )
        .route("/api/v1/tenants/{tenant}/invitations/{id}", delete(revoke))
        .route("/api/v1/invitations/accept", post(accept))
        .with_state(state)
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
    if !origin(&h, &s) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, org) = match admin(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(o) = v.as_object() else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if o.len() != 2 {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let Some(email) = v["email"]
        .as_str()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
    else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    let Some(role) = v["role"]
        .as_str()
        .filter(|v| matches!(*v, "member" | "admin"))
    else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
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
    let headers = match forwarded(&h) {
        Ok(h) => h,
        Err(e) => return e,
    };
    let response = match s
        .trusted
        .call_endpoint(
            HttpMethod::Post,
            "/organization/invite-member",
            EndpointInput {
                headers: Some(headers),
                body: Some(json!({"email":email,"role":role,"organizationId":org})),
                ..Default::default()
            },
        )
        .await
    {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let value = match response.body.json() {
        Ok(Some(v)) => v,
        _ => return unavailable(),
    };
    let Some(fid) = value["id"].as_str() else {
        return unavailable();
    };
    match s.store.create(&tenant, &org, &email, role, fid).await {
        Ok((i, token)) => ok(
            json!({"invitation":summary(&i),"acceptLink":format!("{}/invite#token={}",s.origin,token)}),
        ),
        Err(_) => unavailable(),
    }
}
async fn revoke(
    State(s): State<Arc<StateData>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s) {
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
    if !origin(&h, &s) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(o) = v.as_object() else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "token" | "name" | "password"))
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let Some(token) = v["token"].as_str().filter(|t| t.len() == 69) else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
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
    let principal = match authenticate_headers(&s.auth, &h).await {
        Ok(v) => v,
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
        let Some(name) = v["name"]
            .as_str()
            .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        else {
            return err(StatusCode::BAD_REQUEST, "invalidRequest");
        };
        let Some(password) = v["password"]
            .as_str()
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
