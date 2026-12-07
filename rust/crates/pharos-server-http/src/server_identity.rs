//! Independent Server read router. The host must supply a real session and tenant authority.
//! This router is not mounted by the legacy Node or combined routers.
use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use pharos_api::{
    CONTRACTS_VERSION,
    identity::{ServerPrincipal, ServerTenant, ServerTenantList},
};
use serde_json::json;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    Unauthenticated,
    Invalid,
    Denied,
    Unavailable,
}

/// Implementations authenticate from the incoming request, never from caller-supplied
/// principal/role headers; access checks must consult current membership per request.
#[async_trait]
pub trait ServerIdentityAccess: Send + Sync + 'static {
    async fn principal(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError>;
    async fn own_display_name(&self, _headers: &HeaderMap, _principal: &ServerPrincipal) -> Option<String> { None }
    async fn tenants(&self, principal: &ServerPrincipal) -> Result<Vec<ServerTenant>, ReadError>;
    async fn tenant(
        &self,
        principal: &ServerPrincipal,
        tenant_id: &str,
    ) -> Result<ServerTenant, ReadError>;
}

struct ServerState {
    access: Arc<dyn ServerIdentityAccess>,
}

pub fn server_identity_router(access: Arc<dyn ServerIdentityAccess>) -> Router {
    Router::new()
        .route("/api/v1/me", get(me))
        .route("/api/v1/tenants", get(tenants))
        .route("/api/v1/tenants/{tenant_id}", get(tenant))
        .with_state(Arc::new(ServerState { access }))
}

fn error(err: ReadError) -> Response {
    let (status, code, message) = match err {
        ReadError::Unauthenticated => (
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Authentication required",
        ),
        ReadError::Invalid => (
            StatusCode::BAD_REQUEST,
            "invalidRequest",
            "Invalid authentication",
        ),
        ReadError::Denied => (StatusCode::FORBIDDEN, "forbidden", "Access denied"),
        ReadError::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Identity or tenant service unavailable",
        ),
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":message},"contractsVersion":CONTRACTS_VERSION})),
    )
        .into_response()
}
fn success<T: serde::Serialize>(value: T) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
async fn me(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    match state.access.principal(&headers).await {
        Ok(mut p) => {
            p.display_name = state.access.own_display_name(&headers, &p).await;
            success(p)
        },
        Err(e) => error(e),
    }
}
async fn tenants(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    let p = match state.access.principal(&headers).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    match state.access.tenants(&p).await {
        Ok(tenants) => success(ServerTenantList { tenants }),
        Err(e) => error(e),
    }
}
async fn tenant(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let p = match state.access.principal(&headers).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    match state.access.tenant(&p, &id).await {
        Ok(tenant) => success(tenant),
        Err(e) => error(e),
    }
}

/// Real tenant-access bridge; session verification is injected by the framework host.
/// Enabling this alone does not configure or mount a production Server.
#[cfg(feature = "server-identity")]
pub mod tenant_bridge {
    use super::*;
    use pharos_server::{
        TenantId,
        tenant_access::{AccessError, MembershipAuthority, TenantAccess, TenantGrant},
    };

    #[async_trait]
    pub trait SessionAuthenticator: Send + Sync + 'static {
        async fn authenticate(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError>;
        async fn own_display_name(&self, _headers: &HeaderMap, _principal: &str) -> Option<String> { None }
    }

    /// Delegates session verification to the framework's extractor.
    pub struct BetterAuthSessions(pub pharos_server::identity::IdentityAuth);

    #[async_trait]
    impl SessionAuthenticator for BetterAuthSessions {
        async fn authenticate(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
            if !crate::human_client::human_headers(headers) { return Err(ReadError::Unauthenticated); }
            match pharos_server::identity::authenticate_headers(&self.0, headers).await {
                Ok(Some(id)) => Ok(ServerPrincipal { id, display_name: None }),
                Ok(None) => Err(ReadError::Unauthenticated),
                Err(StatusCode::BAD_REQUEST) => Err(ReadError::Invalid),
                Err(_) => Err(ReadError::Unavailable),
            }
        }
        async fn own_display_name(&self, headers: &HeaderMap, principal: &str) -> Option<String> {
            if !crate::human_client::human_headers(headers) { return None; }
            let (id, name) = pharos_server::identity::authenticate_headers_profile(&self.0, headers).await.ok()??;
            if id == principal { name } else { None }
        }
    }

    pub struct IdentityTenantBridge<S, A> {
        pub sessions: S,
        pub tenants: TenantAccess<A>,
    }
    fn read_error(e: AccessError) -> ReadError {
        match e {
            AccessError::Denied => ReadError::Denied,
            AccessError::Unavailable => ReadError::Unavailable,
        }
    }
    fn tenant(g: TenantGrant) -> ServerTenant {
        ServerTenant {
            tenant_id: g.tenant_id.as_str().to_owned(),
            org_id: g.org_id,
        }
    }
    #[async_trait]
    impl<S, A> ServerIdentityAccess for IdentityTenantBridge<S, A>
    where
        S: SessionAuthenticator,
        A: MembershipAuthority + Send + Sync + 'static,
    {
        async fn principal(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
            self.sessions.authenticate(headers).await
        }
        async fn own_display_name(&self, headers: &HeaderMap, principal: &ServerPrincipal) -> Option<String> {
            self.sessions.own_display_name(headers, &principal.id).await
        }
        async fn tenants(
            &self,
            principal: &ServerPrincipal,
        ) -> Result<Vec<ServerTenant>, ReadError> {
            self.tenants
                .list(&principal.id)
                .await
                .map(|v| v.into_iter().map(tenant).collect())
                .map_err(read_error)
        }
        async fn tenant(
            &self,
            principal: &ServerPrincipal,
            id: &str,
        ) -> Result<ServerTenant, ReadError> {
            let id = TenantId::parse(id).map_err(|_| ReadError::Denied)?;
            self.tenants
                .resolve(&principal.id, &id)
                .await
                .map(|(grant, _)| tenant(grant))
                .map_err(read_error)
        }
    }
}
