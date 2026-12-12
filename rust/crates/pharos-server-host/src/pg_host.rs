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

/// Trusted delivery-to-run bridge for the PostgreSQL Host. It only accepts a
/// channel this Host actually configured a worker for, and authenticates the
/// configured agent credential so the run carries a real Agent proof. An
/// unconfigured channel returns `Ok(None)` and stays an unadmitted event.
#[cfg(feature = "worker")]
struct PgWebhookWake {
    identity: PgIdentityStore,
    bindings: Vec<crate::worker::WorkerBinding>,
}

#[cfg(feature = "worker")]
#[async_trait]
impl pharos_server_http::pg_webhooks_manage::DeliveryWake for PgWebhookWake {
    async fn wake(
        &self,
        tenant: &str,
        channel: &str,
        delivery: &str,
        event: &str,
        digest: &str,
        message: &str,
    ) -> Result<Option<String>, ()> {
        let Some(binding) = self
            .bindings
            .iter()
            .find(|b| b.tenant == tenant && b.channel == channel)
        else {
            return Ok(None);
        };
        let tenant_id = TenantId::parse(tenant).map_err(|_| ())?;
        let token = binding.agent_secret.resolve().map_err(|_| ())?;
        let service = pharos_server::business::PgSuperAgentService::open(
            &self.identity,
            &tenant_id,
            &token,
            channel,
        )
        .await
        .map_err(|_| ())?;
        if !service.matches_host(
            &binding.tenant,
            &binding.channel,
            &binding.principal,
            &binding.member_instance,
            &binding.agent,
            &binding.model_ref,
        ) {
            return Err(());
        }
        let (run, _duplicate) = service
            .wake_event(delivery, digest, event, message, "webhook")
            .await
            .map_err(|_| ())?;
        Ok(Some(run))
    }
}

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
    let model_key = pharos_server::model_keys_store::ModelKeyEncryptionKey::derive_from_host_secret(&secret);
    let connections_key = pharos_server::webhooks_store::WebhookSecretKey::derive_from_host_secret(&secret);
    let model_keys = Arc::new(
        pharos_server::model_keys_pg::PgModelKeysStore::open(&identity, model_key)
            .await
            .map_err(|_| "PostgreSQL model keys unavailable; initialize the model-keys component")?,
    );
    let authority = PgSessionAuthority::new(crate::auth_config(secret, config), &identity)
        .await
        .map_err(|_| "PostgreSQL session authority unavailable")?;
    let auth = authority.auth();
    let bridge = Arc::new(PgTenantBridge {
        sessions: BetterAuthSessions(auth.clone()),
        identity: identity.clone(),
    });
    let origins = std::collections::HashSet::from([config.origin.clone()]);
    // The checked authority and the Host's installed model profiles are the only
    // inputs to owner configuration; an absent worker configuration leaves the
    // Super Agent surface unmounted instead of guessing a profile.
    #[cfg(feature = "worker")]
    let profiles = match config.worker.as_ref() {
        Some(worker_config) => {
            worker_config
                .validate()
                .map_err(|_| "invalid worker configuration")?;
            let entries: Vec<_> = worker_config
                .bindings
                .iter()
                .map(|binding| (crate::worker::pg_profile_id(binding), binding.clone()))
                .collect();
            let profiles = Arc::new(crate::worker::pg_install_profiles(&entries, true, true)?);
            config
                .model_profiles
                .set(profiles.clone())
                .map_err(|_| "worker profiles already installed")?;
            Some(profiles)
        }
        None => None,
    };
    #[cfg(feature = "worker")]
    if let (Some(worker_config), Some(profiles)) = (config.worker.as_ref(), profiles.as_ref()) {
        for binding in &worker_config.bindings {
            let Ok(tenant) = TenantId::parse(&binding.tenant) else { continue };
            let profile_id = crate::worker::pg_profile_id(binding);
            let task = tokio::spawn(crate::worker::pg_worker_loop(
                identity.clone(),
                tenant,
                binding.clone(),
                profile_id,
                profiles.clone(),
                config.model_supervisor.clone(),
                model_keys.clone(),
                config.worker_cancelled.clone(),
                worker_config.poll_seconds,
            ));
            config
                .worker_tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(task);
        }
    }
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
    let nodes = pharos_server_http::pg_node_http::nodes::pg_nodes_router(
        authority.clone(),
        config.origin.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL node enrollment unavailable")?;
    let node_stream_hub =
        Arc::new(pharos_server_http::pg_node_http::stream::PgNodeStreamHub::new());
    let node_stream = pharos_server_http::pg_node_http::stream::pg_node_stream_router(
        authority.clone(),
        node_stream_hub,
        config.origin.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL node stream unavailable")?;
    let directory = pharos_server_http::pg_node_http::directory::pg_directory_router(authority.clone())
        .await
        .map_err(|_| "PostgreSQL directory unavailable; initialize the node and directory stores")?;
    let agents = pharos_server_http::pg_agents::postgres_agents_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL agents unavailable")?;
    #[cfg(feature = "worker")]
    let superagent_owner = match profiles.as_ref() {
        Some(profiles) => Some(
            pharos_server_http::pg_superagent_owner::postgres_superagent_owner_router(
                authority.clone(),
                profiles.clone(),
                origins.clone(),
            )
            .await
            .map_err(|_| "PostgreSQL Super Agent owner transport unavailable")?,
        ),
        None => None,
    };
    let superagent_settings =
        pharos_server_http::pg_superagent_settings::postgres_superagent_settings_router(
            authority.clone(),
            origins.clone(),
        )
        .await
        .map_err(|_| "PostgreSQL Super Agent settings unavailable")?;
    let superagent_direct =
        pharos_server_http::pg_superagent_direct::postgres_superagent_direct_router(
            authority.clone(),
            origins.clone(),
        )
        .await
        .map_err(|_| "PostgreSQL Super Agent direct conversation unavailable")?;
    let superagent_list =
        pharos_server_http::pg_superagent_list::postgres_superagent_list_router(
            authority.clone(),
            origins.clone(),
        )
        .await
        .map_err(|_| "PostgreSQL Super Agent inventory unavailable")?;
    #[cfg(feature = "worker")]
    let model_providers: Vec<pharos_server_http::pg_model_keys_manage::ProviderView> =
        crate::worker::MODEL_PROVIDERS
            .iter()
            .map(|p| pharos_server_http::pg_model_keys_manage::ProviderView {
                name: p.name.to_owned(),
                endpoint: p.endpoint.to_owned(),
            })
            .collect();
    #[cfg(not(feature = "worker"))]
    let model_providers: Vec<pharos_server_http::pg_model_keys_manage::ProviderView> = Vec::new();
    let model_keys_router =
        pharos_server_http::pg_model_keys_manage::postgres_model_keys_router(
            authority.clone(),
            model_keys.clone(),
            origins.clone(),
            model_providers,
        )
        .await
        .map_err(|_| "PostgreSQL model keys surface unavailable")?;
    #[cfg(feature = "worker")]
    let webhook_wake: Option<Arc<dyn pharos_server_http::pg_webhooks_manage::DeliveryWake>> =
        config.worker.as_ref().map(|worker_config| {
            Arc::new(PgWebhookWake {
                identity: identity.clone(),
                bindings: worker_config.bindings.clone(),
            }) as Arc<dyn pharos_server_http::pg_webhooks_manage::DeliveryWake>
        });
    #[cfg(not(feature = "worker"))]
    let webhook_wake: Option<Arc<dyn pharos_server_http::pg_webhooks_manage::DeliveryWake>> = None;
    let webhooks = pharos_server_http::pg_webhooks_manage::postgres_webhooks_router(
        authority.clone(),
        connections_key.clone(),
        config.origin.clone(),
        origins.clone(),
        webhook_wake,
    )
    .await
    .map_err(|_| "PostgreSQL webhooks unavailable")?;
    let connections = pharos_server_http::pg_connections_manage::postgres_connections_router(
        authority.clone(),
        connections_key,
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL connections unavailable")?;
    let human_worker = pharos_server_http::pg_human_worker::pg_human_worker_router(
        authority.clone(),
        origins.clone(),
    );
    let node_worker = pharos_server_http::pg_node_worker::postgres_node_worker_router(
        authority.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL node worker unavailable")?;
    let worker_grants = pharos_server_http::pg_worker_grants::postgres_worker_grants_router(
        authority.clone(),
        origins.clone(),
    )
    .await
    .map_err(|_| "PostgreSQL worker grants unavailable")?;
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
                    let checks = pharos_server::business::host_readiness(&identity).await;
                    let ok = checks.iter().all(|(_, ready)| *ready);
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
        .merge(nodes)
        .merge(node_stream)
        .merge(human_worker)
        .merge(node_worker)
        .merge(worker_grants)
        .merge(webhooks)
        .merge(connections)
        .merge(projects)
        .merge(superagent_settings)
        .merge(superagent_direct)
        .merge(superagent_list)
        .merge(model_keys_router)
        .route("/api", axum::routing::any(pg_host_api_not_found))
        .route("/api/{*path}", axum::routing::any(pg_host_api_not_found))
        .fallback_service(
            tower_http::services::ServeDir::new(&web_root)
                .fallback(tower_http::services::ServeFile::new(web_root.join("index.html"))),
        );
    #[cfg(feature = "worker")]
    let app = {
        let app = app.merge(coordinator_human);
        match superagent_owner {
            Some(router) => app.merge(router),
            None => app,
        }
    };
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
