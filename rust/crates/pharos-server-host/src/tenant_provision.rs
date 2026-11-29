//! Authenticated, idempotent provisioning of an existing organization.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use pharos_server::tenant_access::{AccessError, MembershipAuthority};
use pharos_server_http::server_identity::tenant_bridge::{
    IdentityTenantBridge, SessionAuthenticator,
};
use serde_json::json;
use std::sync::Arc;

struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origin: String,
}
pub fn router<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origin: String,
) -> Router {
    Router::new()
        .route(
            "/api/v1/organizations/{organization_id}/tenant",
            post(provision::<S, A>),
        )
        .with_state(Arc::new(App { bridge, origin }))
}
async fn provision<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(app): State<Arc<App<S, A>>>,
    Path(org): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    if !matches!((origins.next(), origins.next()), (Some(v), None) if v.to_str().ok() == Some(app.origin.as_str()))
    {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let principal = match app.bridge.sessions.authenticate(&headers).await {
        Ok(p) => p,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "unauthorized"),
    };
    match app
        .bridge
        .tenants
        .provision_for_admin(&principal.id, &org)
        .await
    {
        Ok(id) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"tenantId":id.as_str(),"orgId":org})),
        )
            .into_response(),
        Err(AccessError::Denied) => error(StatusCode::FORBIDDEN, "forbidden"),
        Err(AccessError::Unavailable) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":"Request rejected"}})),
    )
        .into_response()
}
