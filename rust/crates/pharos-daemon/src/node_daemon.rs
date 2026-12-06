//! Explicit Node daemon composition. No collaboration store or UI is opened.
use pharos_http::{NodeOptions, services::SessionAdapterChoice};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct NodeDaemonOptions {
    pub addr: SocketAddr,
    pub data_dir: PathBuf,
    pub token_file: PathBuf,
    pub session_adapter: String,
    pub control_enabled: bool,
}
type Error = Box<dyn std::error::Error + Send + Sync>;

async fn await_control_close(
    task: &mut Option<tokio::task::JoinHandle<Result<(), String>>>,
) -> std::io::Result<()> {
    if let Some(pending) = task.as_mut() {
        let result = pending.await;
        task.take();
        result
            .map_err(|e| std::io::Error::other(e.to_string()))?
            .map_err(std::io::Error::other)?;
    }
    Ok(())
}

struct NodeControlGuard {
    handle: Option<Arc<pharos_mesh::ReplicaHandle>>,
    fence: Option<pharos_mesh::NodeConfigurationFence>,
    lease: Option<Arc<pharos_mesh::HostDaemonLease>>,
    shutdown_task: Option<tokio::task::JoinHandle<Result<(), String>>>,
    shutdown_failed: bool,
}
impl NodeControlGuard {
    async fn shutdown(&mut self) -> std::io::Result<()> {
        if self.shutdown_failed {
            return Err(std::io::Error::other("control shutdown outcome unverified"));
        }
        if self.shutdown_task.is_none() {
            if let Some(handle) = self.handle.as_ref().cloned() {
                self.shutdown_task = Some(tokio::spawn(async move {
                    handle.shutdown().await.map_err(|e| e.to_string())
                }));
            }
        }
        if let Err(error) = await_control_close(&mut self.shutdown_task).await {
            self.shutdown_failed = true;
            return Err(error);
        }
        self.handle.take();
        self.fence.take();
        self.lease.take();
        Ok(())
    }
}
impl Drop for NodeControlGuard {
    fn drop(&mut self) {
        let handle = self.handle.take();
        let fence = self.fence.take();
        let lease = self.lease.take();
        let pending = self.shutdown_task.take();
        if self.shutdown_failed {
            if let Some(control) = handle {
                std::mem::forget(control);
            }
            if let Some(fence) = fence {
                std::mem::forget(fence);
            }
            if let Some(lease) = lease {
                std::mem::forget(lease);
            }
            return;
        }
        if let Some(control) = handle {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let closed = match pending {
                        Some(task) => matches!(task.await, Ok(Ok(()))),
                        None => control.shutdown().await.is_ok(),
                    };
                    if !closed {
                        std::mem::forget(control);
                        if let Some(fence) = fence {
                            std::mem::forget(fence);
                        }
                        if let Some(lease) = lease {
                            std::mem::forget(lease);
                        }
                    }
                });
            } else {
                std::mem::forget(control);
                if let Some(task) = pending {
                    std::mem::forget(task);
                }
                if let Some(fence) = fence {
                    std::mem::forget(fence);
                }
                if let Some(lease) = lease {
                    std::mem::forget(lease);
                }
            }
        }
    }
}

// The caller may be cancelled while the opener has already installed a live
// handler. The spawned future remains alive, and its output guard owns cleanup.
async fn finish_control_start<F, T>(open: F) -> Result<T, tokio::task::JoinError>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(open).await
}

/// Own lease, producers and transport together, including cancellation cleanup.
pub(crate) struct NodeDaemonOwned {
    lease: Option<Arc<pharos_mesh::HostDaemonLease>>,
    runtime: Option<pharos_http::NodeRuntime>,
    control: Option<NodeControlGuard>,
    lan: Option<Arc<pharos_http::node_lan::NodeLan>>,
    provider_clean: bool,
    provider_cleanup: Arc<dyn Fn() + Send + Sync>,
}
impl NodeDaemonOwned {
    pub(crate) async fn stop_producers(&mut self) -> std::io::Result<()> {
        if let Some(lan) = self.lan.as_ref() {
            lan.shutdown().await;
        }
        self.lan.take();
        let result = if let Some(control) = self.control.as_mut() {
            control.shutdown().await
        } else {
            Ok(())
        };
        if result.is_ok() {
            self.control.take();
        }
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.stop_producers().await;
        }
        let cleanup_fn = self.provider_cleanup.clone();
        let cleanup = tokio::task::spawn_blocking(move || cleanup_fn())
            .await
            .map_err(|e| std::io::Error::other(format!("Node provider shutdown failed: {e}")));
        if cleanup.is_ok() {
            self.provider_clean = true;
        }
        result.and(cleanup)
    }
    pub(crate) async fn finish(self) {
        // The detached task retains the lease even if the caller cancels while
        // the approval tap is being joined.
        let task = tokio::spawn(async move {
            let mut owned = self;
            if let Some(runtime) = owned.runtime.take() {
                runtime.finish().await;
            }
            if owned.control.is_none() && owned.lan.is_none() && owned.provider_clean {
                owned.lease.take();
            }
        });
        if let Err(error) = task.await {
            tracing::warn!(?error, "Node shutdown task failed");
        }
    }
}
impl Drop for NodeDaemonOwned {
    fn drop(&mut self) {
        let control = self.control.take();
        let lan = self.lan.take();
        let runtime = self.runtime.take();
        let lease = self.lease.take();
        let provider_clean = self.provider_clean;
        let provider_cleanup = self.provider_cleanup.clone();
        if control.is_none() && lan.is_none() && runtime.is_none() && provider_clean {
            drop(lease);
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Some(lan) = lan {
                    lan.shutdown().await;
                }
                let mut failed_control = None;
                if let Some(mut control) = control {
                    if control.shutdown().await.is_err() {
                        failed_control = Some(control);
                    } else {
                        drop(control);
                    }
                }
                let mut runtime = runtime;
                if let Some(runtime) = runtime.as_mut() {
                    runtime.stop_producers().await;
                }
                if !provider_clean
                    && tokio::task::spawn_blocking(move || provider_cleanup())
                        .await
                        .is_err()
                {
                    if let Some(control) = failed_control {
                        std::mem::forget(control);
                    }
                    if let Some(lease) = lease {
                        std::mem::forget(lease);
                    }
                    if let Some(runtime) = runtime {
                        std::mem::forget(runtime);
                    }
                    return;
                }
                if let Some(runtime) = runtime {
                    runtime.finish().await;
                }
                if let Some(control) = failed_control {
                    std::mem::forget(control);
                    if let Some(lease) = lease {
                        std::mem::forget(lease);
                    }
                } else {
                    drop(lease);
                }
            });
        } else {
            // No executor remains to prove asynchronous resource shutdown.
            if let Some(lan) = lan {
                std::mem::forget(lan);
            }
            if let Some(control) = control {
                std::mem::forget(control);
            }
            if let Some(runtime) = runtime {
                std::mem::forget(runtime);
            }
            if let Some(lease) = lease {
                std::mem::forget(lease);
            }
        }
    }
}

/// The machine-wide lease covers initialization, serving and all shutdown.
pub async fn run(options: NodeDaemonOptions) -> Result<(), Error> {
    let lease = Arc::new(pharos_mesh::HostDaemonLease::acquire()?);
    run_with_lease(options, lease).await
}

async fn run_with_lease(
    options: NodeDaemonOptions,
    lease: Arc<pharos_mesh::HostDaemonLease>,
) -> Result<(), Error> {
    let mut owned = NodeDaemonOwned {
        lease: Some(lease),
        runtime: None,
        control: None,
        lan: None,
        provider_clean: false,
        provider_cleanup: Arc::new(pharos_agent_session::http_worker::shutdown_owned_servers),
    };
    if !options.addr.ip().is_loopback() {
        return Err("Node HTTP must bind loopback".into());
    }
    let token = read_owner_token(&options.token_file)?;
    let adapter = SessionAdapterChoice::parse(&options.session_adapter)?;
    prepare_root(&options.data_dir)?;
    let name = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Node".into());
    let (identity, fence) = if options.control_enabled {
        let (identity, fence) =
            pharos_mesh::load_or_init_node_control_fenced(&options.data_dir, &name)?;
        (identity, Some(fence))
    } else {
        (
            pharos_mesh::load_or_init_node_control(&options.data_dir, &name)?,
            None,
        )
    };
    let state = pharos_http::build_node_state(NodeOptions {
        data_dir: options.data_dir.clone(),
        identity: identity.clone(),
        session_adapter: adapter,
    })?;
    let listener = tokio::net::TcpListener::bind(options.addr).await?;
    let addr = listener.local_addr()?;
    if let Some(fence) = fence {
        // Opening installs live handlers before returning. A detached opener
        // owns the fence and lease even if the caller is cancelled mid-open.
        let root = options.data_dir.clone();
        let identity = identity.clone();
        let node = state.clone();
        let lease = owned.lease.as_ref().expect("Node lease").clone();
        let opener = finish_control_start(async move {
            let handle = open_control(&root, &identity, &node).await?;
            Ok::<_, Error>(NodeControlGuard {
                handle: Some(handle),
                fence: Some(fence),
                lease: Some(lease),
                shutdown_task: None,
                shutdown_failed: false,
            })
        });
        owned.control = Some(
            opener
                .await
                .map_err(|e| format!("Node control startup failed: {e}"))??,
        );
    }
    owned.runtime = Some(pharos_http::NodeRuntime::start(&state)?);
    // The existing enrollment key authenticates a dedicated read-only listener.
    // Missing enrollment stays inactive and is retried in the same Node process.
    let lan = pharos_http::node_lan::NodeLan::start(
        state.clone(),
        pharos_http::node_lan_authority::LanIdentity {
            device_path: lan_device_path(&options.data_dir),
            data_dir: options.data_dir.clone(),
            local_node_id: identity.device_id.clone(),
        },
        std::net::SocketAddr::from(([0, 0, 0, 0], 0)),
    ).await;
    owned.lan = Some(lan.clone());
    // Bind hosted control to the server ID derived from this daemon's actual
    // signing key, not its different local UUID or a request-supplied ID.
    let owner_router = compose_hosted_directory(
        pharos_http::node_router(state.clone()).merge(pharos_http::node_lan::router(lan)),
        state.clone(),
        &options.data_dir,
        &identity,
        std::env::var_os("PHAROS_NODE_HITL_GRANT_FILE"),
        std::env::var_os("PHAROS_NODE_DIRECTORY_GRANT_FILE"),
        std::env::var_os("PHAROS_NODE_DIRECTORY_GRANT_DIR"),
        std::env::var_os("PHAROS_NODE_DEVICE_FILE"),
        std::env::var("PHAROS_NODE_BROWSER_ORIGIN").ok(),
    )?;
    let app = match std::env::var("PHAROS_NODE_BROWSER_ORIGIN") {
        Ok(origin) => with_node_browser_directory_auth(owner_router, token, state, &origin)?,
        Err(std::env::VarError::NotPresent) => with_node_owner_directory_auth(owner_router, token),
        Err(_) => return Err("invalid PHAROS_NODE_BROWSER_ORIGIN".into()),
    };
    tracing::info!(%addr, control_enabled = options.control_enabled, "Node daemon listening");
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = shutdown_rx.await;
    });
    crate::run_until_shutdown(
        std::future::IntoFuture::into_future(server),
        shutdown_signal(),
        crate::DaemonRuntime::Node(owned),
        shutdown_tx,
        || async {},
        std::time::Duration::from_secs(5),
    )
    .await?;
    Ok(())
}

fn lan_device_path(data_dir: &Path) -> PathBuf {
    // The installer sets XDG_CONFIG_HOME (Unix) / PHAROS_NODE_HOME (Windows).
    // An explicit hosted binding takes precedence; no credential bytes enter argv.
    device_path_for(data_dir, std::env::var_os("PHAROS_NODE_DEVICE_FILE"), std::env::var_os("PHAROS_NODE_HOME"), std::env::var_os("XDG_CONFIG_HOME"))
}
fn device_path_for(data_dir: &Path, device: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>, xdg: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(path) = device {
        return PathBuf::from(path);
    }
    if let Some(root) = home {
        return PathBuf::from(root).join("config/pharos/node/device.json");
    }
    if let Some(root) = xdg {
        return PathBuf::from(root).join("pharos/node/device.json");
    }
    data_dir.parent().unwrap_or(data_dir).join("config/pharos/node/device.json")
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        } else {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn open_control(
    root: &Path,
    identity: &pharos_mesh::MeshNodeIdentity,
    state: &pharos_http::NodeState,
) -> Result<Arc<pharos_mesh::ReplicaHandle>, Error> {
    let peers = pharos_mesh::load_peers(root)?;
    let mut ids = Vec::with_capacity(peers.len());
    let mut devices = std::collections::HashSet::new();
    for peer in peers {
        if peer.device_id.trim().is_empty()
            || peer.device_id == identity.device_id
            || !devices.insert(peer.device_id.clone())
        {
            return Err("invalid paired device inventory".into());
        }
        let id: pharos_mesh::EndpointId = peer
            .endpoint_id
            .parse()
            .map_err(|_| "invalid paired endpoint identity")?;
        let id = id.to_string();
        if ids.contains(&id) {
            return Err("duplicate paired endpoint identity".into());
        }
        ids.push(id);
    }
    let config = pharos_mesh::ReplicaHandleConfig {
        data_dir: root.to_owned(),
        device_id: identity.device_id.clone(),
        trust_group_id: identity.trust_group_id.clone(),
        membership_epoch: identity.membership_epoch,
        runtime_socket: None,
        relay_disabled: false,
        tcp_bind: Some(pharos_mesh::load_tcp_listen(root)?),
        host_session_handler: Some(pharos_http::node_session_owner_handler(state)?),
        host_machine_handler: Some(Arc::new(
            pharos_http::machine_mesh::MachineOwnerHandler::new(
                &state.hosts,
                state.sessions.clone(),
            ),
        )),
        host_chat_handler: None,
        allowed_peer_endpoint_ids: Some(ids),
    };
    Ok(pharos_mesh::ReplicaHandle::open_node_control(config).await?)
}

/// Create/accept a private dedicated root, refusing legacy and unrelated roots.
fn prepare_root(path: &Path) -> Result<(), Error> {
    if path.as_os_str().is_empty() {
        return Err("Node data root is empty".into());
    }
    pharos_platform::create_private_dir(path)?;
    let root = path.canonicalize()?;
    if let Ok(legacy) =
        crate::default_data_dir().and_then(|p| p.canonicalize().map_err(|e| e.to_string()))
    {
        if root.starts_with(&legacy) || legacy.starts_with(&root) {
            return Err("Node data root must be separate from the combined root".into());
        }
    }
    for parent in root.ancestors() {
        if parent.join("mesh/replica.sqlite3").exists()
            || parent.join("mesh/node-identity.json").exists()
            || parent.join("mesh/signing.key").exists()
            || parent.join("replica.sqlite3").exists()
        {
            return Err("Node data root overlaps a legacy combined root".into());
        }
    }
    let marker = root.join("node-control.mode");
    let authority = root.join("node-authority.sqlite3");
    let has_marker = marker.try_exists()?;
    let has_authority = authority.try_exists()?;
    if has_marker != has_authority {
        return Err("incomplete Node authority; explicit recovery required".into());
    }
    if !has_marker && std::fs::read_dir(&root)?.next().transpose()?.is_some() {
        return Err("Node data root must be empty or an existing Node authority".into());
    }
    Ok(())
}

fn read_owner_token(path: &Path) -> Result<crate::AuthToken, Error> {
    use std::io::Read;
    let file = pharos_platform::open_private_file(path)
        .map_err(|_| "cannot open Node owner token as a private regular file")?;
    if file.metadata()?.len() > 8192 {
        return Err("Node owner token exceeds 8192 bytes".into());
    }
    let mut value = String::new();
    file.take(8193).read_to_string(&mut value)?;
    if value.len() > 8192 {
        return Err("Node owner token exceeds 8192 bytes".into());
    }
    crate::AuthToken::new(value).map_err(Into::into)
}

/// Compose the Node owner bearer guard with the directory resolver's
/// no-store policy, including rejected authentication responses.
pub fn with_node_owner_directory_auth(
    router: axum::Router,
    token: crate::AuthToken,
) -> axum::Router {
    let router = router.layer(axum::middleware::from_fn(pharos_http::router::node_update_admission));
    crate::auth::with_node_owner_auth(router, token)
        .layer(axum::middleware::from_fn(directory_no_store))
}

/// Apply owner bearer and browser CORS/stream policy to directory responses.
pub fn with_node_browser_directory_auth(
    router: axum::Router,
    token: crate::AuthToken,
    state: pharos_http::NodeState,
    origin: &str,
) -> Result<axum::Router, Box<dyn std::error::Error + Send + Sync>> {
    let router = router.layer(axum::middleware::from_fn(pharos_http::router::node_update_admission));
    Ok(
        crate::auth::with_node_browser_streams(router, token, state, origin)?
            .layer(axum::middleware::from_fn(directory_no_store)),
    )
}

async fn require_machine_origin(
    axum::extract::State(origin): axum::extract::State<Option<String>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request
        .headers()
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count()
        != 1
    {
        return (axum::http::StatusCode::UNAUTHORIZED, axum::Json(serde_json::json!({"error":{"code":"unauthorized","message":"missing or invalid bearer token"}}))).into_response();
    }
    let values = request.headers().get_all(axum::http::header::ORIGIN);
    let mut values = values.iter();
    let accepted = match (origin.as_deref(), values.next(), values.next()) {
        // Standard installations expose the owner-only loopback API, with no
        // browser bridge configured. Native clients authenticate with the
        // private owner bearer and send no browser Origin. Browser requests
        // remain denied unless an exact origin was explicitly configured.
        (None, None, None) => true,
        (Some(expected), Some(actual), None) => actual.as_bytes() == expected.as_bytes(),
        _ => false,
    };
    if !accepted {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"error":{"code":"forbidden"}})),
        )
            .into_response();
    }
    next.run(request).await
}

async fn directory_no_store(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = request.uri().path();
    let parts: Vec<_> = path.split('/').collect();
    let interrupt = matches!(
        parts.as_slice(),
        ["", "api", "v1", "sessions", _, "interrupt-request"]
            | ["", "api", "v1", "sessions", _, "interrupt-operations", _]
    );
    let sensitive = path.starts_with("/api/v1/node/lan/")
        || path == "/api/v1/node/update-status"
        || interrupt
        || matches!(
            path,
            "/api/v1/node/directory/resolve" | "/api/v1/node/directory/resolve-node"
        );
    let mut response = next.run(request).await;
    if sensitive {
        response.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
    response
}

fn compose_hosted_directory(
    mut router: axum::Router,
    state: pharos_http::NodeState,
    data_dir: &Path,
    identity: &pharos_mesh::MeshNodeIdentity,
    hitl_path: Option<std::ffi::OsString>,
    legacy_mapping_path: Option<std::ffi::OsString>,
    mapping_path: Option<std::ffi::OsString>,
    device_path: Option<std::ffi::OsString>,
    browser_origin: Option<String>,
) -> Result<axum::Router, Error> {
    if legacy_mapping_path.is_some() {
        return Err("single-file directory grants require explicit import into PHAROS_NODE_DIRECTORY_GRANT_DIR".into());
    }
    let current_device = device_path.as_ref().map(PathBuf::from).unwrap_or_else(|| lan_device_path(data_dir));
    let machine_router = pharos_http::node_directory_mapping::owner_node_router_dynamic(
        state.clone(), pharos_http::node_lan_authority::LanIdentity {
            device_path: current_device,
            data_dir: data_dir.to_owned(),
            local_node_id: identity.device_id.clone(),
        },
    )?.layer(axum::middleware::from_fn_with_state(browser_origin, require_machine_origin));
    router = router.merge(machine_router);
    if hitl_path.is_some() || mapping_path.is_some() {
        let device_path =
            device_path.ok_or("hosted Node binding requires PHAROS_NODE_DEVICE_FILE")?;
        let binding = hosted_enrollment(data_dir, identity, device_path.into())?;
        if let Some(path) = hitl_path {
            router = router.merge(pharos_http::node_hitl_grants::owner_bridge_scoped(
                state.clone(),
                path.into(),
                &binding,
            )?);
        }
        if let Some(path) = mapping_path {
            router = router.merge(pharos_http::node_directory_mapping::owner_router(
                state,
                path.into(),
                binding,
            )?);
        }
    }
    Ok(router)
}

fn hosted_enrollment(
    data_dir: &Path,
    identity: &pharos_mesh::MeshNodeIdentity,
    device_path: PathBuf,
) -> Result<pharos_http::node_directory_mapping::VerifiedEnrollment, Error> {
    let key_path = data_dir.join("signing.key");
    let before = pharos_http::node_hitl_grants::read_private_bytes(&key_path)?;
    let signing = pharos_mesh::load_signing_key(data_dir)?;
    if pharos_http::node_hitl_grants::read_private_bytes(&key_path)? != before {
        return Err("Node signing identity changed".into());
    }
    let mut node_id = String::from("ed25519:");
    for byte in signing.verifying_key().as_bytes() {
        use std::fmt::Write as _;
        write!(&mut node_id, "{byte:02x}")?;
    }
    let mut binding = pharos_http::node_directory_mapping::load_enrollment(
        device_path,
        &identity.device_id,
        &node_id,
    )?;
    binding.signing_snapshot = Some((key_path, before));
    Ok(binding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
    };
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[tokio::test]
    async fn node_update_status_requires_owner_and_is_not_cached() {
        use tower::ServiceExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("node");
        prepare_root(&root).unwrap();
        let identity = pharos_mesh::load_or_init_node_control(&root, "update-test").unwrap();
        let state = pharos_http::build_node_state(NodeOptions { data_dir: root, identity, session_adapter: SessionAdapterChoice::None }).unwrap();
        let app = with_node_owner_directory_auth(pharos_http::node_router(state), crate::AuthToken::new("test-owner").unwrap());
        for token in [None, Some("wrong"), Some("test-owner")] {
            let mut request = Request::get("/api/v1/node/update-status");
            if let Some(token) = token { request = request.header("authorization", format!("Bearer {token}")); }
            let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.headers().get(axum::http::header::CACHE_CONTROL).unwrap(), "no-store");
            if token == Some("test-owner") {
                assert_eq!(response.status(), StatusCode::OK);
                let body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 32_768).await.unwrap()).unwrap();
                assert_eq!(body["protocol"], "host-activity-v1");
                assert_eq!(body["processId"], std::process::id());
                assert_eq!(body["blockers"], 0);
            } else { assert_eq!(response.status(), StatusCode::UNAUTHORIZED); }
        }
    }

    #[tokio::test]
    async fn interrupt_routes_require_owner_and_are_never_cacheable() {
        use tower::ServiceExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("node");
        prepare_root(&root).unwrap();
        let identity = pharos_mesh::load_or_init_node_control(&root, "fixture").unwrap();
        let state = pharos_http::build_node_state(NodeOptions {
            data_dir: root,
            identity,
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        let owner = with_node_owner_directory_auth(
            pharos_http::node_router(state.clone()),
            crate::AuthToken::new("fixture-token").unwrap(),
        );
        let browser = with_node_browser_directory_auth(
            pharos_http::node_router(state.clone()),
            crate::AuthToken::new("fixture-token").unwrap(),
            state,
            "https://ui.example",
        )
        .unwrap();
        let mut auth_cases = Vec::new();
        for app in [owner, browser] {
            for (method, path) in [
                ("POST", "/api/v1/sessions/s/interrupt-request"),
                ("GET", "/api/v1/sessions/s/interrupt-operations/op"),
            ] {
                let denied = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(path)
                            .header("origin", "https://ui.example")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                assert_eq!(
                    denied
                        .headers()
                        .get(axum::http::header::CACHE_CONTROL)
                        .unwrap(),
                    "no-store"
                );
                let bytes = axum::body::to_bytes(denied.into_body(), 16384)
                    .await
                    .unwrap();
                auth_cases.push(serde_json::json!({"method":method.to_ascii_lowercase(),"status":401,"body":serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()}));
                let allowed = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(path)
                            .header("origin", "https://ui.example")
                            .header("authorization", "Bearer fixture-token")
                            .header("content-type", "application/json")
                            .body(Body::from(if method == "POST" {
                                r#"{"requestId":"r","interruptOperationId":"op"}"#
                            } else {
                                ""
                            }))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_ne!(allowed.status(), StatusCode::UNAUTHORIZED);
                assert_eq!(
                    allowed
                        .headers()
                        .get(axum::http::header::CACHE_CONTROL)
                        .unwrap(),
                    "no-store"
                );
            }
        }
        if let Some(path) = std::env::var_os("PHAROS_R03_WIRE_EVIDENCE_DIR") {
            std::fs::write(
                std::path::PathBuf::from(path).join("interrupt-auth-wire.json"),
                serde_json::to_vec(&auth_cases).unwrap(),
            )
            .unwrap();
        }
    }

    #[tokio::test]
    async fn directory_auth_failures_are_never_cacheable() {
        use tower::ServiceExt;
        for path in [
            "/api/v1/node/directory/resolve",
            "/api/v1/node/lan/discovery",
            "/api/v1/node/lan/peers",
            "/api/v1/node/lan/peers/unknown/sessions",
        ] {
            let inner = Router::new().route(path, axum::routing::post(|| async { "ok" }));
            let app =
                with_node_owner_directory_auth(inner, crate::AuthToken::new("synthetic").unwrap());
            let response = app
                .oneshot(Request::post(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(
                response.headers().get(axum::http::header::CACHE_CONTROL).unwrap(),
                "no-store",
                "{path}"
            );
        }
    }

    #[test]
    fn hosted_enrollment_binds_distinct_server_key_and_daemon_uuid() {
        let dir = tempfile::tempdir().unwrap();
        let identity = pharos_mesh::load_or_init_node_control(dir.path(), "Synthetic").unwrap();
        let key = pharos_mesh::load_signing_key(dir.path()).unwrap();
        let mut node = String::from("ed25519:");
        for byte in key.verifying_key().as_bytes() {
            use std::fmt::Write as _;
            write!(&mut node, "{byte:02x}").unwrap();
        }
        assert_ne!(node, identity.device_id);
        let path = dir.path().join("device.json");
        let mut binding = serde_json::json!({"bindingVersion":1,"base":"http://127.0.0.1:12345/","origin":"http://127.0.0.1:12345/","tenant":"tenant","nodeId":node,"localNodeId":identity.device_id,"credential":"synthetic"});
        std::fs::write(&path, binding.to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let verified = hosted_enrollment(dir.path(), &identity, path.clone()).unwrap();
        assert_eq!(verified.node_id, node);
        assert_eq!(verified.local_node_id, identity.device_id);
        binding["localNodeId"] = serde_json::json!("other-local");
        std::fs::write(&path, binding.to_string()).unwrap();
        assert!(hosted_enrollment(dir.path(), &identity, path.clone()).is_err());
        binding["localNodeId"] = serde_json::json!(identity.device_id);
        binding["nodeId"] = serde_json::json!("ed25519:wrong");
        std::fs::write(&path, binding.to_string()).unwrap();
        assert!(hosted_enrollment(dir.path(), &identity, path.clone()).is_err());
        binding.as_object_mut().unwrap().remove("localNodeId");
        std::fs::write(&path, binding.to_string()).unwrap();
        assert!(hosted_enrollment(dir.path(), &identity, path).is_err());
    }
    use tower::ServiceExt;

    #[tokio::test]
    async fn cancelled_control_close_keeps_the_same_join_task() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("node");
        let (_, fence) = pharos_mesh::load_or_init_node_control_fenced(&root, "fixture").unwrap();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let mut close = Some(tokio::spawn(async move {
            let _ = wait.await;
            Ok(())
        }));
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                await_control_close(&mut close)
            )
            .await
            .is_err()
        );
        assert!(close.is_some(), "cancelled await must retain the same task");
        assert!(
            pharos_mesh::load_or_init_node_control(&root, "busy")
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        release.send(()).unwrap();
        await_control_close(&mut close).await.unwrap();
        assert!(close.is_none());
        drop(fence);
        pharos_mesh::load_or_init_node_control(&root, "closed").unwrap();
    }

    #[tokio::test]
    async fn cancelled_control_open_holds_fence_until_close() {
        struct DelayedClose {
            fence: Option<pharos_mesh::NodeConfigurationFence>,
            release: Option<tokio::sync::oneshot::Receiver<()>>,
            entered: Option<tokio::sync::oneshot::Sender<()>>,
        }
        impl Drop for DelayedClose {
            fn drop(&mut self) {
                let fence = self.fence.take();
                let release = self.release.take().unwrap();
                let entered = self.entered.take().unwrap();
                tokio::spawn(async move {
                    let _ = entered.send(());
                    let _ = release.await;
                    drop(fence);
                });
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("node");
        let (_, fence) = pharos_mesh::load_or_init_node_control_fenced(&root, "fixture").unwrap();
        let (open_tx, open_rx) = tokio::sync::oneshot::channel::<()>();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (close_tx, close_rx) = tokio::sync::oneshot::channel::<()>();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let outer = tokio::spawn(finish_control_start(async move {
            let _ = started_tx.send(());
            let _ = open_rx.await;
            DelayedClose {
                fence: Some(fence),
                release: Some(close_rx),
                entered: Some(entered_tx),
            }
        }));
        started_rx.await.unwrap();
        outer.abort();
        let _ = outer.await;
        assert!(
            pharos_mesh::load_or_init_node_control(&root, "busy")
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        open_tx.send(()).unwrap();
        entered_rx.await.unwrap();
        assert!(
            pharos_mesh::load_or_init_node_control(&root, "still-busy")
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        close_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if pharos_mesh::load_or_init_node_control(&root, "closed").is_ok() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cancelled_startup_runs_provider_cleanup() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let owned = NodeDaemonOwned {
            lease: None,
            runtime: None,
            control: None,
            lan: None,
            provider_clean: false,
            provider_cleanup: Arc::new(move || {
                let _ = sender.send(());
            }),
        };
        drop(owned);
        tokio::task::spawn_blocking(move || {
            receiver.recv_timeout(std::time::Duration::from_secs(2))
        })
        .await
        .unwrap()
        .expect("provider cleanup after cancelled startup");
    }

    #[test]
    fn rejects_unsafe_token_files_and_legacy_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let token = tmp.path().join("owner");
        std::fs::write(&token, "fixture-token").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_owner_token(&token).unwrap().matches("fixture-token"));
        let link = tmp.path().join("link");
        symlink(&token, &link).unwrap();
        assert!(read_owner_token(&link).is_err());
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_owner_token(&token).is_err());
        assert!(read_owner_token(tmp.path()).is_err());
        assert!(read_owner_token(&tmp.path().join("missing")).is_err());
        let fifo = tmp.path().join("fifo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_owner_token(&fifo).is_err());
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(1))
                .expect("FIFO token open must not block")
        );
        let old = tmp.path().join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir(old.join("mesh")).unwrap();
        assert!(prepare_root(&old).is_err());
        let root = tmp.path().join("node");
        prepare_root(&root).unwrap();
        std::fs::write(root.join("unexpected"), "preserve").unwrap();
        assert!(prepare_root(&root).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("unexpected")).unwrap(),
            "preserve"
        );
    }

    async fn request(app: &Router, uri: &str, authorization: Option<&str>) -> StatusCode {
        let mut builder = Request::builder().uri(uri);
        if let Some(value) = authorization {
            builder = builder.header("authorization", value);
        }
        app.clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn authenticated_node_fixture_keeps_node_database_and_joins() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::env::var_os("PHAROS_NODE_DAEMON_EVIDENCE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| tmp.path().join("node"));
        prepare_root(&root).unwrap();
        let identity = pharos_mesh::load_or_init_node_control(&root, "fixture").unwrap();
        let state = pharos_http::build_node_state(NodeOptions {
            data_dir: root.clone(),
            identity,
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        let router = crate::auth::with_node_owner_auth(
            pharos_http::node_router(state.clone()),
            crate::AuthToken::new("fixture-token").unwrap(),
        );
        assert_eq!(
            request(&router, "/api/v1/sessions", None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(&router, "/api/v1/sessions?token=fixture-token", None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(&router, "/api/v1/sessions", Some("Bearer wrong")).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(&router, "/api/v1/sessions", Some("Bearer fixture-token")).await,
            StatusCode::OK
        );
        assert_eq!(
            request(&router, "/api/v1/channels", Some("Bearer fixture-token")).await,
            StatusCode::NOT_FOUND
        );
        let runtime = pharos_http::NodeRuntime::start(&state).unwrap();
        state
            .events
            .publish(pharos_api::ClientEvent::ApprovalRequired {
                approval: pharos_api::ApprovalRequest {
                    approval_id: "shutdown-fixture".into(),
                    session_id: "fixture".into(),
                    native: Default::default(),
                    kind: pharos_api::ApprovalKind::ToolPermission {
                        tool_name: "fixture".into(),
                        params: serde_json::json!({}),
                        explanation: None,
                    },
                    available_choices: None,
                },
            });
        // In-process fixture listener: no product daemon or host lease is claimed.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
        let server = axum::serve(listener, router).with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        });
        let task = tokio::spawn(crate::run_until_shutdown(
            std::future::IntoFuture::into_future(server),
            async {
                let _ = signal_rx.await;
            },
            crate::DaemonRuntime::Node(NodeDaemonOwned {
                lease: None,
                runtime: Some(runtime),
                control: None,
                lan: None,
                provider_clean: false,
                provider_cleanup: Arc::new(
                    pharos_agent_session::http_worker::shutdown_owned_servers,
                ),
            }),
            shutdown_tx,
            || async {},
            std::time::Duration::from_secs(1),
        ));
        let client = reqwest::Client::new();
        let url = format!("http://{address}/api/v1/sessions");
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .get(&url)
                .bearer_auth("fixture-token")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        signal_tx.send(()).unwrap();
        task.await.unwrap().unwrap();
        drop(state);
        let reopened = pharos_http::build_node_state(NodeOptions {
            data_dir: root.clone(),
            identity: pharos_mesh::load_or_init_node_control(&root, "fixture").unwrap(),
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        assert_eq!(
            reopened.approvals.list_pending(None).await.unwrap().len(),
            1
        );
        assert!(!root.join("replica.sqlite3").exists());
        for db in [
            "lifecycle.sqlite3",
            "goals.sqlite3",
            "node-authority.sqlite3",
        ] {
            let conn = rusqlite::Connection::open(root.join(db)).unwrap();
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master WHERE type='table'")
                .unwrap();
            let names = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            println!("{db}: {names:?}");
            assert!(
                !names
                    .iter()
                    .any(|n| ["channel", "thread", "message", "kanban"]
                        .iter()
                        .any(|word| n.contains(word))),
                "{names:?}"
            );
        }
    }
}

#[cfg(test)]
#[path = "node_machine_resolver_test.rs"]
mod node_machine_resolver_test;
