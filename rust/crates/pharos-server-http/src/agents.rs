//! Strict Agent bearer boundary. Registry authority is resolved from the live
//! tenant membership service immediately before this function is called.
use axum::http::{header, HeaderMap, StatusCode};
use pharos_server::agents::{Agent, Authority, Registry};

/// Resolve only an Agent credential. Never fall back to a user or Node identity.
/// The caller must independently resolve the tenant from the URL and must not
/// combine this with cookie or other Authorization credentials.
pub fn resolve_agent(
    headers: &HeaderMap,
    registry: &Registry,
    authority: &impl Authority,
) -> Result<Agent, StatusCode> {
    if headers.contains_key(header::COOKIE) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok().and_then(|s| s.strip_prefix("Bearer ")),
        _ => None,
    }
    .ok_or(StatusCode::UNAUTHORIZED)?;
    if !token.starts_with("pha1_") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    registry
        .resolve(authority, token)
        .map_err(|_| StatusCode::UNAUTHORIZED)
}

use crate::server_identity::tenant_bridge::{IdentityTenantBridge, SessionAuthenticator};
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind},
    tenant_access::MembershipAuthority,
    TenantId, TenantRuntime,
};
/// Authenticate an Agent bearer, then resolve the current owner membership.
/// No business data may be accessed before this function returns successfully.
pub async fn resolve_live_agent<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    headers: &HeaderMap,
    tenant: &str,
    bridge: &IdentityTenantBridge<S, A>,
) -> Result<(ChatActor, TenantRuntime, Vec<String>), StatusCode> {
    if headers.contains_key(header::COOKIE) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let token = match (all.next(), all.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|s| s.strip_prefix("Bearer ")),
        _ => None,
    }
    .filter(|s| s.starts_with("pha1_"))
    .ok_or(StatusCode::UNAUTHORIZED)?;
    let tid = TenantId::parse(tenant).map_err(|_| StatusCode::FORBIDDEN)?;
    let (_, runtime) = bridge
        .tenants
        .authentication_runtime(&tid)
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let registry = Registry::open(&runtime).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let candidate = registry
        .credential_candidate(token)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let membership = bridge
        .tenants
        .membership_id(&candidate.owner, &tid)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    if membership != candidate.membership {
        return Err(StatusCode::FORBIDDEN);
    }
    let verified = Snapshot {
        tenant: tenant.into(),
        principal: candidate.owner.clone(),
        membership,
        admin: false,
    };
    let agent = registry
        .resolve(&verified, token)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id,
        owner_principal_id: agent.owner,
        membership_instance: agent.membership,
        session_ref: agent.session_ref,
    };
    Ok((actor, runtime, agent.capabilities))
}
struct Snapshot {
    tenant: String,
    principal: String,
    membership: String,
    admin: bool,
}
impl Authority for Snapshot {
    fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
        self.tenant == t && self.principal == p && self.membership == m
    }
    fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
        self.admin && self.membership_current(t, p, m)
    }
}

use axum::{
    body::{to_bytes, Body},
    extract::{Path, State},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
}
fn response(status: StatusCode, body: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}
fn failed(status: StatusCode) -> Response {
    response(status, json!({"error":{"code":"requestRejected"}}))
}
fn metadata(a: &Agent) -> Value {
    json!({"id":a.id,"name":a.name,"ownerPrincipalId":a.owner,"providerType":a.provider,"sessionRef":a.session_ref,"expiresAt":a.expires,"revoked":a.revoked,"capabilities":a.capabilities})
}
fn origin(headers: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(headers, allowed)
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    app: &App<S, A>,
    headers: &HeaderMap,
    tenant: &str,
) -> Result<(String, String, bool, TenantRuntime), StatusCode> {
    if headers.contains_key(header::ORIGIN) && !crate::human_client::origin(headers, &app.origins) { return Err(StatusCode::FORBIDDEN); }
    // A bearer credential is never interpreted as a user session on these routes.
    if !crate::human_client::human_headers(headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let principal = app
        .bridge
        .sessions
        .authenticate(headers)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let id = TenantId::parse(tenant).map_err(|_| StatusCode::FORBIDDEN)?;
    let (_, rt) = app
        .bridge
        .tenants
        .resolve(&principal.id, &id)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let membership = app
        .bridge
        .tenants
        .membership_id(&principal.id, &id)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let admin = app
        .bridge
        .tenants
        .is_admin(&principal.id, &id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok((principal.id, membership, admin, rt))
}
async fn list<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(app): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (principal, membership, admin, rt) = match user(&app, &headers, &tenant).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    let registry = match Registry::open(&rt) {
        Ok(v) => v,
        Err(_) => return failed(StatusCode::SERVICE_UNAVAILABLE),
    };
    let snapshot = Snapshot {
        tenant,
        principal: principal.clone(),
        membership: membership.clone(),
        admin,
    };
    match registry.list(
        &snapshot,
        &pharos_server::agents::User {
            principal: &principal,
            membership: &membership,
        },
    ) {
        Ok(v) => response(
            StatusCode::OK,
            json!({"agents":v.iter().map(metadata).collect::<Vec<_>>()}),
        ),
        Err(_) => failed(StatusCode::FORBIDDEN),
    }
}
async fn create<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(app): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&headers, &app.origins) {
        return failed(StatusCode::FORBIDDEN);
    }
    let mut types = headers.get_all(header::CONTENT_TYPE).iter();
    if !matches!((types.next(),types.next()), (Some(v),None) if v.to_str().ok().and_then(|s|s.split(';').next()).map(str::trim) == Some("application/json"))
    {
        return failed(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let (principal, membership, admin, rt) = match user(&app, &headers, &tenant).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    let raw = match to_bytes(body, 16384).await {
        Ok(v) => v,
        Err(_) => return failed(StatusCode::PAYLOAD_TOO_LARGE),
    };
    let v: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return failed(StatusCode::BAD_REQUEST),
    };
    let Some(obj) = v.as_object() else {
        return failed(StatusCode::BAD_REQUEST);
    };
    if obj.keys().any(|k| {
        ![
            "name",
            "providerType",
            "sessionRef",
            "expiresAt",
            "capabilities",
        ]
        .contains(&k.as_str())
    }) {
        return failed(StatusCode::BAD_REQUEST);
    }
    let (Some(name), Some(expires), Some(caps)) = (
        v["name"].as_str(),
        v["expiresAt"].as_i64(),
        v["capabilities"].as_array(),
    ) else {
        return failed(StatusCode::BAD_REQUEST);
    };
    let caps: Option<Vec<String>> = caps.iter().map(|v| v.as_str().map(str::to_owned)).collect();
    let Some(caps) = caps else {
        return failed(StatusCode::BAD_REQUEST);
    };
    let optional = |key: &str| -> Result<Option<&str>, ()> {
        match v.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            _ => Err(()),
        }
    };
    let (Ok(provider), Ok(session)) = (optional("providerType"), optional("sessionRef")) else {
        return failed(StatusCode::BAD_REQUEST);
    };
    let mut registry = match Registry::open(&rt) {
        Ok(v) => v,
        Err(_) => return failed(StatusCode::SERVICE_UNAVAILABLE),
    };
    let snapshot = Snapshot {
        tenant,
        principal: principal.clone(),
        membership: membership.clone(),
        admin,
    };
    match registry.register(
        &snapshot,
        &pharos_server::agents::User {
            principal: &principal,
            membership: &membership,
        },
        name,
        provider,
        session,
        expires,
        &caps,
    ) {
        Ok((agent, token)) => response(
            StatusCode::CREATED,
            json!({"agent":metadata(&agent),"token":token}),
        ),
        Err(_) => failed(StatusCode::BAD_REQUEST),
    }
}
async fn revoke<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(app): State<Arc<App<S, A>>>,
    Path((tenant, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !origin(&headers, &app.origins) {
        return failed(StatusCode::FORBIDDEN);
    }
    let (principal, membership, admin, rt) = match user(&app, &headers, &tenant).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    let mut registry = match Registry::open(&rt) {
        Ok(v) => v,
        Err(_) => return failed(StatusCode::SERVICE_UNAVAILABLE),
    };
    let snapshot = Snapshot {
        tenant,
        principal: principal.clone(),
        membership: membership.clone(),
        admin,
    };
    match registry.revoke(
        &snapshot,
        &pharos_server::agents::User {
            principal: &principal,
            membership: &membership,
        },
        &id,
    ) {
        Ok(()) => response(StatusCode::OK, json!({"revoked":true})),
        Err(_) => failed(StatusCode::NOT_FOUND),
    }
}
pub fn agent_router<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/agents",
            get(list::<S, A>).post(create::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/agents/{id}/revoke",
            axum::routing::post(revoke::<S, A>),
        )
        .with_state(Arc::new(App { bridge, origins }))
}

/// Synchronous adapter for Coordinator ports, backed by a fresh authoritative
/// async membership lookup on every call. It never caches an allow decision.
pub struct LiveAuthority<S, A> {
    pub bridge: Arc<IdentityTenantBridge<S, A>>,
}
impl<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static> Authority
    for LiveAuthority<S, A>
{
    fn membership_current(&self, tenant: &str, principal: &str, membership: &str) -> bool {
        let Ok(tenant) = TenantId::parse(tenant) else {
            return false;
        };
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return false;
                    };
                    runtime
                        .block_on(self.bridge.tenants.membership_id(principal, &tenant))
                        .is_ok_and(|id| id == membership)
                })
                .join()
                .unwrap_or(false)
        })
    }
    fn is_admin(&self, tenant: &str, principal: &str, membership: &str) -> bool {
        if !self.membership_current(tenant, principal, membership) {
            return false;
        }
        let Ok(tenant) = TenantId::parse(tenant) else {
            return false;
        };
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return false;
                    };
                    runtime
                        .block_on(self.bridge.tenants.is_admin(principal, &tenant))
                        .unwrap_or(false)
                })
                .join()
                .unwrap_or(false)
        })
    }
}
