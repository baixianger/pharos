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
    identity::{
        authenticate_headers,
        invitations::Invitation,
        local_atomic::{LocalAtomicInvitation, LocalLedgerError, Outcome, RevokeOutcome},
        CheckedIdentity, IdentityAuth, IdentityMembership,
    },
    tenant_access::TenantAccess,
    TenantId,
};
use serde_json::{json, Value};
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
    tenants: Arc<TenantAccess<IdentityMembership>>,
    store: Arc<LocalAtomicInvitation>,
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
fn accept_ledger_error(error: LocalLedgerError) -> Response {
    match error {
        LocalLedgerError::Denied => err(StatusCode::BAD_REQUEST, "invitationInvalid"),
        LocalLedgerError::Conflict => err(StatusCode::CONFLICT, "invitationAcceptanceInProgress"),
        LocalLedgerError::Unavailable => unavailable(),
        LocalLedgerError::Unknown => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
    }
}
async fn claim(
    store: &Arc<LocalAtomicInvitation>,
    token: &str,
) -> Result<Invitation, LocalLedgerError> {
    let receipt = store
        .start_claim(token.to_owned())
        .map_err(|_| LocalLedgerError::Unavailable)?;
    let value = receipt
        .wait()
        .await
        .map_err(|_| LocalLedgerError::Unknown)?;
    *value
        .downcast::<Result<Invitation, LocalLedgerError>>()
        .map_err(|_| LocalLedgerError::Unknown)?
}
async fn finish(store: &Arc<LocalAtomicInvitation>, id: &str) -> Result<(), LocalLedgerError> {
    let receipt = store
        .start_finish(id.to_owned())
        .map_err(|_| LocalLedgerError::Unavailable)?;
    let value = receipt
        .wait()
        .await
        .map_err(|_| LocalLedgerError::Unknown)?;
    *value
        .downcast::<Result<(), LocalLedgerError>>()
        .map_err(|_| LocalLedgerError::Unknown)?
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
    tenants: Arc<TenantAccess<IdentityMembership>>,
    store: Arc<LocalAtomicInvitation>,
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
    if let Err(error) = admin(&s, &h, &tenant).await {
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=host_admin_error status={}", error.status().as_u16());
        return error;
    }
    #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=host_admin_ok");
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(object) = v.as_object() else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if object.len() != 2 {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let Some(email) = v["email"].as_str() else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    let Some(role) = v["role"]
        .as_str()
        .filter(|v| matches!(*v, "member" | "admin"))
    else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    let mut values = h.get_all("idempotency-key").iter();
    let Some(key) = values.next().and_then(|v| v.to_str().ok()) else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if values.next().is_some()
        || key.is_empty()
        || key.len() > 200
        || key.chars().any(char::is_control)
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let receipt = match s.store.start(
        h.clone(),
        tenant,
        key.to_owned(),
        email.trim().to_ascii_lowercase(),
        role.to_owned(),
    ) {
        Ok(v) => v,
        Err(_) => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=owner_start_error"); return unavailable(); },
    };
    let value = match receipt.wait().await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
    };
    match value.downcast::<Outcome>() {
        Ok(v) => match *v {
            Outcome::Issued {
                invitation_id,
                email,
                role,
                token,
                expires_ms,
            } => {
                let Some(expires) =
                    better_auth::seaorm::sea_orm::prelude::DateTimeUtc::from_timestamp_millis(
                        expires_ms,
                    )
                else {
                    return unavailable();
                };
                ok(
                    json!({"invitation":{"id":invitation_id,"email":email,"role":role,"status":"pending","expiresAt":expires.to_rfc3339()},"acceptLink":format!("{}/invite#token={}",s.origin,&*token)}),
                )
            }
            Outcome::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            Outcome::Conflict => err(StatusCode::CONFLICT, "conflict"),
            Outcome::Unavailable => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=outcome_unavailable"); unavailable() },
            Outcome::Unknown => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
        },
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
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
    if let Err(error) = admin(&s, &h, &tenant).await {
        return error;
    }
    let receipt = match s.store.start_revoke(h, tenant, id) {
        Ok(v) => v,
        Err(_) => return unavailable(),
    };
    let value = match receipt.wait().await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
    };
    match value.downcast::<RevokeOutcome>() {
        Ok(v) => match *v {
            RevokeOutcome::Revoked => ok(json!({"revoked":true})),
            RevokeOutcome::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            RevokeOutcome::Conflict => err(StatusCode::CONFLICT, "invitationAcceptanceInProgress"),
            RevokeOutcome::Unavailable => unavailable(),
            RevokeOutcome::Unknown => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
        },
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
    }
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
            if let Err(error) = claim(&s.store, token).await {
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
            if let Err(error) = claim(&s.store, token).await {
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
    if finish(&s.store, &item.id).await.is_err() {
        return unavailable();
    }
    ok(json!({"accepted":true,"tenantId":item.tenant,"requiresLogin":true}))
}

#[cfg(all(test, feature = "local-invitation-test"))]
mod tests {
    use super::*;
    use crate::{host_lifecycle::HostLifecycle, HostConfig, LocalInvitationDelivery};
    use pharos_server::{
        bootstrap::{initialize_new, BootstrapOwner},
        identity::{
            build_auth_with_policy,
            local_atomic::{
                migrate_offline, LocalManagedKeyConfig, LocalManagedKeyResolver,
                LocalManagedKeyVersion,
            },
            IdentityStore, SignupPolicy,
        },
        maintenance::ExclusiveMaintenanceLease,
    };
    use std::os::unix::fs::PermissionsExt;
    use tower::ServiceExt;
    use zeroize::Zeroizing;
    struct SyntheticResolver;
    impl LocalManagedKeyResolver for SyntheticResolver {
        fn resolve(&self, reference: &str) -> Result<Zeroizing<[u8; 32]>, ()> {
            if reference != "synthetic-key-reference" {
                return Err(());
            }
            Ok(Zeroizing::new([0x42; 32]))
        }
    }
    async fn request(
        app: &Router,
        phase: &'static str,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        key: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:19002")
            .header(header::ORIGIN, "http://127.0.0.1:19002")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        if let Some(key) = key {
            req = req.header("idempotency-key", key);
        }
        let response = app
            .clone()
            .oneshot(
                req.body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let no_store = response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            == Some("no-store");
        eprintln!(
            "fixture_phase={phase} status={} no_store={no_store}",
            status.as_u16()
        );
        assert!(no_store, "invitation response must be no-store");
        let bytes = to_bytes(response.into_body(), 16384).await.unwrap();
        let value = serde_json::from_slice(&bytes).unwrap();
        (status, value)
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn v3_router_replays_same_link_revokes_and_accepts_migrated_legacy_link() {
        let parent = if let Some(base) = std::env::var_os("PHAROS_TEST_LOCAL_INVITATION_E2E_PARENT")
        {
            tempfile::Builder::new()
                .prefix("local-invitation-")
                .tempdir_in(base)
                .unwrap()
                .keep()
        } else {
            tempfile::Builder::new()
                .prefix("local-invitation-")
                .tempdir()
                .unwrap()
                .keep()
        };
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = parent.join("root");
        let web = parent.join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "fixture").unwrap();
        let secret = "synthetic-isolated-test-secret-32-bytes";
        let cfg = HostConfig::local_loopback("http://127.0.0.1:19002").unwrap();
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &cfg),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        let tenant = status.tenant_id.unwrap();
        let org = status.organization_id.unwrap();
        let identity = CheckedIdentity::from(
            IdentityStore::open(root.join("identity.sqlite"))
                .await
                .unwrap(),
        );
        let auth = build_auth_with_policy(
            crate::auth_config(secret.into(), &cfg),
            &identity,
            SignupPolicy::Disabled,
        )
        .await
        .unwrap();
        // Real initialized auth uses a SecondaryStore facade even without a cache.
        // The facade must preserve the exact inner binding, while a configured
        // secondary backend must reject without invoking the work callback.
        {
            use better_auth::__private_core::store::{secondary::SecondaryStore, MemoryCacheAdapter, TransactionStore, InvitationTransactionError};
            use std::sync::atomic::{AtomicBool, Ordering};
            let original = auth.store().invitation_binding().expect("real store binding");
            let no_cache = SecondaryStore::without_secondary(auth.store().clone(), Arc::new(crate::auth_config(secret.into(), &cfg)), Default::default());
            let forwarded = no_cache.invitation_binding().expect("facade binding");
            assert!(original.same_store(&forwarded));
            let expected = original.clone();
            let value = no_cache.invitation_transaction_boxed(Box::new(move |tx| Box::pin(async move {
                let matched = tx.invitation_binding().is_some_and(|actual| expected.same_store(&actual));
                Ok(Box::new(matched) as Box<dyn std::any::Any+Send>)
            }))).await.expect("facade transaction");
            assert!(*value.downcast::<bool>().unwrap());
            let other = build_auth_with_policy(crate::auth_config(secret.into(), &cfg), &identity, SignupPolicy::Disabled).await.unwrap();
            let other_binding=other.store().invitation_binding().expect("independent store binding");
            assert!(!original.same_store(&other_binding));
            let with_cache = SecondaryStore::new(auth.store().clone(), Arc::new(MemoryCacheAdapter::new()), Arc::new(crate::auth_config(secret.into(), &cfg)), Default::default()).unwrap();
            assert!(with_cache.invitation_binding().is_none());
            let called=Arc::new(AtomicBool::new(false)); let seen=called.clone();
            let rejected=with_cache.invitation_transaction_boxed(Box::new(move |_| Box::pin(async move {
                seen.store(true,Ordering::SeqCst);
                Ok(Box::new(()) as Box<dyn std::any::Any+Send>)
            }))).await;
            assert!(matches!(rejected,Err(InvitationTransactionError::Unsupported)));
            assert!(!called.load(Ordering::SeqCst));
        }
        let login = auth
            .call_endpoint(
                HttpMethod::Post,
                "/sign-in/email",
                EndpointInput {
                    body: Some(
                        json!({"email":"owner@example.test","password":"SyntheticPassword123!"}),
                    ),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let cookie = login
            .headers
            .get_all("set-cookie")
            .find_map(|v| v.split(';').next().filter(|v| v.contains("session_token=")))
            .unwrap()
            .to_owned();
        let framework = auth
            .call_endpoint(
                HttpMethod::Post,
                "/organization/invite-member",
                EndpointInput {
                    headers: Some(HashMap::from([("cookie".into(), cookie.clone())])),
                    body: Some(
                        json!({"email":"legacy@example.test","role":"member","organizationId":org}),
                    ),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let framework_value = framework.body.json().unwrap().unwrap();
        let framework_id = framework_value["id"].as_str().unwrap();
        let legacy = pharos_server::identity::invitations::InvitationStore::open(
            root.join("invitations.sqlite"),
        )
        .unwrap();
        let (_, legacy_token) = legacy
            .create(&tenant, &org, "legacy@example.test", "member", framework_id)
            .unwrap();
        drop(legacy);
        drop(auth);
        drop(identity);
        let lease = ExclusiveMaintenanceLease::acquire(&root).unwrap();
        migrate_offline(
            &root,
            &root.join("identity-before.sqlite"),
            &root.join("invitations-before.sqlite"),
            &lease,
        )
        .await
        .unwrap();
        drop(lease);
        // A migrated host without an operator-supplied key must not start.
        assert!(
            crate::router(root.clone(), web.clone(), secret.into(), cfg.clone())
                .await
                .is_err()
        );
        let cfg = HostConfig::local_loopback("http://127.0.0.1:19002")
            .unwrap()
            .with_local_invitation_delivery(LocalInvitationDelivery::new(
                LocalManagedKeyConfig {
                    active_version: "v1".into(),
                    versions: vec![LocalManagedKeyVersion {
                        version_id: "v1".into(),
                        reference: "synthetic-key-reference".into(),
                    }],
                },
                Arc::new(SyntheticResolver),
            ));
        let lifecycle = HostLifecycle::from_config(&cfg);
        let app = crate::router(root.clone(), web, secret.into(), cfg)
            .await
            .unwrap();
        let path = format!("/api/v1/tenants/{tenant}/invitations");
        // Simulate a lost HTTP acknowledgement: the first response is dropped
        // after the handler commits, then the original key is reused twice.
        let (status, _lost) = request(
            &app,
            "create_first",
            "POST",
            &path,
            Some(&cookie),
            Some("same-intent"),
            json!({"email":"new@example.test","role":"member"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, a) = request(
            &app,
            "create_replay_1",
            "POST",
            &path,
            Some(&cookie),
            Some("same-intent"),
            json!({"email":"new@example.test","role":"member"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, b) = request(
            &app,
            "create_replay_2",
            "POST",
            &path,
            Some(&cookie),
            Some("same-intent"),
            json!({"email":"new@example.test","role":"member"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            a["acceptLink"] == b["acceptLink"]
                && a["invitation"]["expiresAt"] == b["invitation"]["expiresAt"]
        );
        let (status, _) = request(
            &app,
            "changed_body",
            "POST",
            &path,
            Some(&cookie),
            Some("same-intent"),
            json!({"email":"changed@example.test","role":"member"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let id = a["invitation"]["id"].as_str().unwrap();
        let link = a["acceptLink"].as_str().unwrap();
        let new_token = link.split_once("#token=").unwrap().1;
        let revoke = format!("{path}/{id}");
        for _ in 0..2 {
            let (status, _) = request(
                &app,
                "revoke",
                "DELETE",
                &revoke,
                Some(&cookie),
                None,
                json!({}),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, _) = request(
            &app,
            "accept_revoked",
            "POST",
            "/api/v1/invitations/accept",
            None,
            None,
            json!({"token":new_token,"name":"New","password":"SyntheticPassword456!"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = request(
            &app,
            "accept_legacy",
            "POST",
            "/api/v1/invitations/accept",
            None,
            None,
            json!({"token":legacy_token,"name":"Legacy","password":"SyntheticPassword456!"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        drop(app);
        lifecycle.cancel_and_wait().await.unwrap();
        let db = rusqlite::Connection::open_with_flags(
            root.join("identity.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let (framework_count,receipt_count):(i64,i64)=db.query_row("SELECT (SELECT count(*) FROM invitation WHERE email='new@example.test'),(SELECT count(*) FROM pharos_invitation_receipts WHERE email='new@example.test')",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!((framework_count, receipt_count), (1, 1));
        let status: String = db
            .query_row(
                "SELECT status FROM pharos_legacy_invitations WHERE email='legacy@example.test'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "accepted");
    }
}
