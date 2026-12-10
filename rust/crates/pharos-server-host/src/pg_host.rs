//! Parallel PostgreSQL Host candidate: identity, login and tenant listing only.
//! Product traffic stays on the SQLite Host; this module proves composition.
use async_trait::async_trait;
use better_auth::integrations::axum::AxumIntegration;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use pharos_server::{
    TenantId,
    business::{BusinessLedger, ready_tenants},
    identity::{PgIdentityStore, PgSessionAuthority},
};
use pharos_api::identity::{ServerPrincipal, ServerTenant};
use pharos_server_http::server_identity::{
    ReadError, ServerIdentityAccess, server_identity_router,
    tenant_bridge::{BetterAuthSessions, SessionAuthenticator},
};
use std::sync::Arc;

/// Tenant access resolved from live PostgreSQL membership, never from headers.
pub struct PgTenantBridge {
    sessions: BetterAuthSessions,
    identity: PgIdentityStore,
}

#[async_trait]
impl ServerIdentityAccess for PgTenantBridge {
    async fn principal(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
        self.sessions.authenticate(headers).await
    }
    async fn own_display_name(
        &self,
        headers: &HeaderMap,
        principal: &ServerPrincipal,
    ) -> Option<String> {
        self.sessions.own_display_name(headers, &principal.id).await
    }
    async fn tenants(&self, principal: &ServerPrincipal) -> Result<Vec<ServerTenant>, ReadError> {
        ready_tenants(&self.identity, &principal.id)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|(org_id, tenant_id)| ServerTenant { tenant_id, org_id })
                    .collect()
            })
            .map_err(|_| ReadError::Unavailable)
    }
    async fn tenant(
        &self,
        principal: &ServerPrincipal,
        tenant_id: &str,
    ) -> Result<ServerTenant, ReadError> {
        if TenantId::parse(tenant_id).is_err() {
            return Err(ReadError::Invalid);
        }
        self.tenants(principal)
            .await?
            .into_iter()
            .find(|tenant| tenant.tenant_id == tenant_id)
            .ok_or(ReadError::Denied)
    }
}

/// Opens checked identity, control and business stores; never initializes them.
pub async fn router(
    secret: String,
    config: &crate::HostConfig,
    app_url: String,
    web_root: std::path::PathBuf,
) -> Result<Router, Box<dyn std::error::Error + Send + Sync>> {
    if !web_root.is_absolute() || !web_root.is_dir() || !web_root.join("index.html").is_file() {
        return Err("absolute existing Web directory with index.html required".into());
    }
    let identity = PgIdentityStore::open(&app_url)
        .await
        .map_err(|_| "PostgreSQL identity unavailable")?;
    pharos_server::control::PgControlStore::open(&identity)
        .await
        .map_err(|_| "PostgreSQL control unavailable")?;
    BusinessLedger::open_postgres(&identity)
        .await
        .map_err(|_| "PostgreSQL business unavailable")?;
    let authority = PgSessionAuthority::new(crate::auth_config(secret, config), &identity)
        .await
        .map_err(|_| "PostgreSQL session authority unavailable")?;
    let auth = authority.auth();
    let bridge = Arc::new(PgTenantBridge {
        sessions: BetterAuthSessions(auth.clone()),
        identity: identity.clone(),
    });
    let origins = std::collections::HashSet::from([config.origin.clone()]);
    let writes = pharos_server_http::collaboration::postgres_human_write_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL collaboration writes unavailable")?;
    let stream = pharos_server_http::pg_channel_stream::postgres_channel_stream_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL channel stream unavailable")?;
    let members = pharos_server_http::pg_channel_members::postgres_channel_members_router(
        authority.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL channel members unavailable")?;
    let human_requests = pharos_server_http::pg_human_requests::postgres_human_requests_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL human requests unavailable")?;
    #[cfg(feature = "worker")]
    let coordinator_human =
        pharos_server_http::pg_coordinator_human::postgres_coordinator_human_router(
            authority.clone(),
            origins.clone(),
        )
        .await
        .map_err(|_| "PostgreSQL coordinator human requests unavailable")?;
    let projects = pharos_server_http::tenant_projects_pg::pg_tenant_projects_router(
        authority.clone(),
        origins.clone(),
    );
    let directory = pharos_server_http::pg_node_http::directory::pg_directory_router(authority.clone())
        .await
        .map_err(|_| "PostgreSQL directory unavailable; initialize the node and directory stores")?;
    let agents = pharos_server_http::pg_agents::postgres_agents_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL agents unavailable")?;
    let ready_identity = identity.clone();
    let app = Router::new()
        .route(
            "/health",
            get(|| async { ([(header::CACHE_CONTROL, "no-store")], "ok") }),
        )
        .route(
            "/ready",
            get(move || {
                let identity = ready_identity.clone();
                async move {
                    let ok = async {
                        pharos_server::control::PgControlStore::open(&identity)
                            .await
                            .ok()?;
                        BusinessLedger::open_postgres(&identity).await.ok()?;
                        Some(())
                    }
                    .await
                    .is_some();
                    (
                        if ok {
                            StatusCode::OK
                        } else {
                            StatusCode::SERVICE_UNAVAILABLE
                        },
                        [(header::CACHE_CONTROL, "no-store")],
                    )
                }
            }),
        )
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth)
        .merge(server_identity_router(bridge))
        .merge(writes)
        .merge(stream)
        .merge(members)
        .merge(human_requests)
        .merge(agents)
        .merge(directory)
        .merge(projects)
        .route("/api", axum::routing::any(pg_host_api_not_found))
        .route("/api/{*path}", axum::routing::any(pg_host_api_not_found))
        .fallback_service(
            tower_http::services::ServeDir::new(&web_root)
                .fallback(tower_http::services::ServeFile::new(web_root.join("index.html"))),
        );
    #[cfg(feature = "worker")]
    let app = app.merge(coordinator_human);
    Ok(app)
}

/// API paths that no mounted PG route served stay API 404s, never the SPA.
pub async fn pg_host_api_not_found() -> (
    StatusCode,
    [(axum::http::HeaderName, &'static str); 1],
    axum::Json<serde_json::Value>,
) {
    (
        StatusCode::NOT_FOUND,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(serde_json::json!({"error":{"code":"notFound"}})),
    )
}
