//! Pharos daemon API and WebSocket server.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use pharos_http::services::{
    AttachmentService, FileAttachmentService, FileMemberSettingsService, LEGACY_BINDINGS_FILE,
    MemberSettingsService, RealOptions, SessionAdapterChoice, build_real_app_state,
    import_legacy_bindings,
};
use pharos_http::{
    AppState, ApprovalService, EventBus, FakeSessionService, InMemoryApprovalService,
    NativeApprovalService, NativeQuestionService, SqliteChatStore,
};
pub use pharos_http::{migrate_approval_v1, migrate_question_v1};
use tracing::{info, warn};

/// Durable pending-approval store file name inside the Host data dir.
pub const PENDING_APPROVALS_FILE: &str = "pending-approvals.json";
/// Durable pending-question store file name (separate namespace, REPORT §4.1).
pub const PENDING_QUESTIONS_FILE: &str = "pending-questions.json";

pub mod auth;
pub mod daemon;
pub mod node_daemon;

pub use auth::{AuthToken, require_bearer, with_bearer_auth};

/// Resolve the single Host data dir.
///
/// Order (first wins):
/// 1. explicit `--data-dir`
/// 2. `PHAROS_DATA_DIR`
/// 3. platform default: macOS `~/Library/Application Support/Pharos`,
///    other Unix `$XDG_DATA_HOME/pharos` or `~/.local/share/pharos`,
///    Windows `%LOCALAPPDATA%\Pharos`.
///
/// The Thread replica (`mesh/replica.sqlite3`), goals (`mesh/goals.sqlite3`)
/// and `pending-approvals.json` all live under this one directory.
pub fn resolve_data_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    default_data_dir()
}

/// Default on-disk root for durable data (Thread replica, goals, approvals).
///
/// See
/// [`resolve_data_dir`] for the full order.
pub fn default_data_dir() -> Result<PathBuf, String> {
    data_dir_from(|key| std::env::var_os(key))
}

fn data_dir_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    if let Some(raw) = get("PHAROS_DATA_DIR") {
        let path = PathBuf::from(raw);
        if path.as_os_str().is_empty() {
            return Err("PHAROS_DATA_DIR is set but empty".to_string());
        }
        return Ok(path);
    }

    #[cfg(target_os = "macos")]
    {
        let home = require_home(get("HOME"))?;
        Ok(home
            .join("Library")
            .join("Application Support")
            .join("Pharos"))
    }

    #[cfg(windows)]
    {
        let base = get("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or("LOCALAPPDATA is not set; set --data-dir/PHAROS_DATA_DIR")?;
        if !base.is_absolute() {
            return Err("LOCALAPPDATA must be absolute; set --data-dir/PHAROS_DATA_DIR".into());
        }
        Ok(base.join("Pharos"))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = get("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(xdg).join("pharos"));
        }
        let home = require_home(get("HOME"))?;
        Ok(home.join(".local").join("share").join("pharos"))
    }
}

#[cfg(unix)]
fn require_home(home: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    home.filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            "HOME is not set and PHAROS_DATA_DIR was not provided; \
             set --data-dir/PHAROS_DATA_DIR"
                .to_string()
        })
}

/// Open the durable pending-approval store inside `data_dir`.
///
/// A corrupt or unreadable store is surfaced as an error instead of silently
/// falling back to memory — a faked "persisted" success is worse than a
/// failure. Never rewrites/truncates existing bytes on open.
fn open_approval_store(data_dir: &Path) -> Result<NativeApprovalService, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|err| format!("create data dir {}: {err}", data_dir.display()))?;
    let store_path = data_dir.join(PENDING_APPROVALS_FILE);
    let approvals = NativeApprovalService::open(&store_path).map_err(|err| {
        format!(
            "open pending approval store {}: {err}",
            store_path.display()
        )
    })?;
    info!(
        store = %store_path.display(),
        "file-backed pending approvals enabled; snapshot is written on mutation"
    );
    Ok(approvals)
}

/// Open the versioned pending-question store; older files require explicit offline migration.
fn open_question_store(data_dir: &Path) -> Result<NativeQuestionService, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|err| format!("create data dir {}: {err}", data_dir.display()))?;
    let store_path = data_dir.join(PENDING_QUESTIONS_FILE);
    let questions = NativeQuestionService::open(&store_path).map_err(|err| {
        format!(
            "open pending question store {}: {err}",
            store_path.display()
        )
    })?;
    info!(
        store = %store_path.display(),
        "file-backed pending questions enabled; snapshot is written on mutation"
    );
    Ok(questions)
}

/// Construct `AppState` with an explicit approval service + fake S1/S2 services.
pub fn app_state_with_approvals(approvals: Arc<dyn ApprovalService>) -> AppState {
    let events = EventBus::new(64);
    let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
    let sessions = Arc::new(FakeSessionService::new(events.clone()));
    AppState::with_approvals(threads, sessions, events, approvals).with_channel_kanban(Arc::new(
        pharos_http::services::LifecycleChannelKanbanService::in_memory()
            .expect("in-memory kanban"),
    ))
}

/// Construct AppState wired to **fake** S1/S2 services and an in-memory
/// approval snapshot (S4 acceptance tests only; the `--fake` binary mode uses
/// [`persistent_app_state`] so approvals stay durable).
pub fn fake_app_state() -> AppState {
    app_state_with_approvals(Arc::new(InMemoryApprovalService::new()))
}

/// Open the durable web-endpoint stores (bindings / member settings + avatars /
/// attachments) under `data_dir`.
///
/// A corrupt or unreadable store is surfaced as an error instead of silently
/// falling back to memory or an empty store: a faked "persisted" success is
/// worse than a failure. Never rewrites/truncates existing bytes on open.
type SharedMemberSettingsService = Arc<dyn MemberSettingsService>;
type SharedAttachmentService = Arc<dyn AttachmentService>;

fn open_web_stores(
    data_dir: &Path,
) -> Result<(SharedMemberSettingsService, SharedAttachmentService), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|err| format!("create data dir {}: {err}", data_dir.display()))?;
    let members = FileMemberSettingsService::open_in(data_dir).map_err(|err| {
        format!(
            "open member settings store under {}: {err}",
            data_dir.display()
        )
    })?;
    let attachments = FileAttachmentService::open_in(data_dir)
        .map_err(|err| format!("open attachments store under {}: {err}", data_dir.display()))?;
    Ok((Arc::new(members), Arc::new(attachments)))
}

/// Construct AppState wired to **fake** S1/S2 services whose pending approvals
/// AND web-endpoint stores (bindings / member settings / avatars / attachments)
/// are persisted in `data_dir` (used by the explicit `--fake` binary mode).
///
/// Sessions are simulated; canonical collaboration uses the real SQLite store. All web-endpoint
/// routes persist is durable across restarts, exactly like the real mode.
pub fn persistent_app_state(data_dir: &Path) -> Result<AppState, String> {
    let approvals = open_approval_store(data_dir)?;
    let questions = open_question_store(data_dir)?;
    let (members, attachments) = open_web_stores(data_dir)?;
    let events = EventBus::new(64);
    let sessions = Arc::new(FakeSessionService::new(events.clone()));
    let chat = Arc::new(
        pharos_chat::SqliteChatStore::open(&pharos_chat::resolve_db_path(data_dir))
            .map_err(|e| e.to_string())?,
    );
    import_legacy_bindings(&chat, &data_dir.join(LEGACY_BINDINGS_FILE))
        .map_err(|e| e.to_string())?;
    Ok(AppState::with_extras(
        chat,
        sessions,
        events,
        Arc::new(approvals),
        Arc::new(questions),
        members,
        attachments,
    )
    .with_channel_kanban(Arc::new(
        pharos_http::services::LifecycleChannelKanbanService::in_memory()
            .map_err(|e| e.to_string())?,
    ))
    .with_data_dir(data_dir))
}

/// Construct AppState wired to the **real** durable S1/S2 backends plus the
/// durable pending-approval store, all under `data_dir`.
///
/// This is the default `pharos serve` mode.
pub fn real_app_state(data_dir: &Path, adapter: SessionAdapterChoice) -> Result<AppState, String> {
    let approvals = open_approval_store(data_dir)?;
    let questions = open_question_store(data_dir)?;
    let mut state = build_real_app_state(RealOptions::new(data_dir).with_session_adapter(adapter))
        .map_err(|error| {
            format!(
                "failed to open real backend under {}: {error}",
                data_dir.display()
            )
        })?;
    state.approvals = Arc::new(approvals);
    state.questions = Arc::new(questions);
    Ok(state)
}

/// Headless API/WS composition, without static files or a UI redirect.
pub fn api_router_with_token(mut state: AppState, token: Option<AuthToken>) -> Router {
    state.openapi_auth_profile = if token.is_some() {
        pharos_api::OpenApiAuthProfile::Protected
    } else {
        pharos_api::OpenApiAuthProfile::Bare
    };
    let api = pharos_http::api_router_without_webhook(state.clone());
    let api = match token {
        Some(token) => auth::with_bearer_auth_and_store(api, token, state.chat_store.clone()),
        None => api,
    };
    api.merge(pharos_http::github_webhook_router(state))
}

/// Fence offline package replacement against every production Node owner.
/// Acquiring this never stops a daemon or cancels an active provider task.
pub fn acquire_client_update_lease() -> Result<impl Send + Sync, std::io::Error> {
    pharos_mesh::HostDaemonLease::acquire()
}

/// Refuse non-loopback binds unless a token is configured.
///
/// `0.0.0.0` / `::` (and any routable address) would expose the API beyond the
/// local machine; without a token that is always a misconfiguration. Called by
/// the CLI for a fast, clear error and again by [`serve_with_token`] as
/// defense in depth.
pub fn validate_bind(addr: SocketAddr, token: Option<&AuthToken>) -> Result<(), String> {
    if addr.ip().is_loopback() || token.is_some() {
        return Ok(());
    }
    Err(format!(
        "refusing to bind non-loopback address {addr} without a token; \
         pass --token/PHAROS_TOKEN or bind a loopback address"
    ))
}

/// Bind and serve the daemon API with an optional owner token.
pub async fn serve_with_token(
    addr: SocketAddr,
    state: AppState,
    token: Option<AuthToken>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    validate_bind(addr, token.as_ref())?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    if let Some(ref dir) = state.data_dir {
        let base_url = std::env::var("PHAROS_PUBLIC_BASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("http://{addr}"));
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join("public-base-url"), format!("{base_url}\n"));
    }
    if let Some(dir) = state.data_dir.clone() {
        // Unobtrusive upkeep: first pass after a minute, then every ten minutes.
        // The pass is bounded per database and yields on SQLITE_BUSY.
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            loop {
                let root = dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    pharos_chat::sqlite_maintenance::maintain_tree(&root, &pharos_chat::sqlite_maintenance::Options::default());
                    for report in pharos_chat::retention::retain_tree(&root, &pharos_chat::retention::Options::default()) {
                        if report.sessions > 0 || report.outbox > 0 {
                            tracing::info!(path = %report.path.display(), sessions = report.sessions, outbox = report.outbox, "local retention");
                        }
                    }
                }).await;
                tokio::time::sleep(std::time::Duration::from_secs(600)).await;
            }
        });
    }
    let runtime = pharos_http::runtime::AppRuntime::start(&state)?;
    let app = api_router_with_token(state, token);
    info!(%addr, "Pharos daemon listening");
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = shutdown_rx.await;
    });
    let signal = async {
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
    };
    run_until_shutdown(
        std::future::IntoFuture::into_future(server),
        signal,
        runtime,
        shutdown_tx,
        || async {
            let _ = tokio::task::spawn_blocking(
                pharos_agent_session::http_worker::shutdown_owned_servers,
            )
            .await;
        },
        std::time::Duration::from_secs(5),
    )
    .await?;
    Ok(())
}

enum DaemonRuntime {
    Combined(pharos_http::runtime::AppRuntime),
    Node(node_daemon::NodeDaemonOwned),
}
impl From<pharos_http::runtime::AppRuntime> for DaemonRuntime {
    fn from(runtime: pharos_http::runtime::AppRuntime) -> Self {
        Self::Combined(runtime)
    }
}
impl DaemonRuntime {
    async fn stop_producers(&mut self) -> std::io::Result<()> {
        match self {
            Self::Combined(runtime) => {
                runtime.stop_producers().await;
                Ok(())
            }
            Self::Node(owned) => owned.stop_producers().await,
        }
    }
    async fn finish(self) {
        match self {
            Self::Combined(runtime) => runtime.finish().await,
            Self::Node(owned) => owned.finish().await,
        }
    }
}

// Stop owned workers and providers as soon as the signal arrives, then give
// active HTTP requests a bounded grace period before returning.
async fn run_until_shutdown<S, F, C, CF>(
    server: S,
    signal: F,
    runtime: impl Into<DaemonRuntime>,
    shutdown: tokio::sync::oneshot::Sender<()>,
    cleanup: C,
    grace: std::time::Duration,
) -> std::io::Result<()>
where
    S: std::future::Future<Output = std::io::Result<()>>,
    F: std::future::Future<Output = ()>,
    C: FnOnce() -> CF,
    CF: std::future::Future<Output = ()>,
{
    let mut runtime = runtime.into();
    tokio::pin!(server);
    tokio::pin!(signal);
    let completed = tokio::select! {
        result = &mut server => Some(result),
        _ = &mut signal => None,
    };
    let _ = shutdown.send(());
    let stop = async {
        let result = runtime.stop_producers().await;
        cleanup().await;
        result
    };
    let drain_http = async {
        if let Some(result) = completed {
            return result;
        }
        match tokio::time::timeout(grace, &mut server).await {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!("HTTP shutdown grace period expired");
                Ok(())
            }
        }
    };
    let (stop_result, result) = tokio::join!(stop, drain_http);
    runtime.finish().await;
    stop_result?;
    result
}

/// Spawn a server on an ephemeral loopback port; returns the bound address.
pub async fn serve_ephemeral(
    state: AppState,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), Box<dyn std::error::Error + Send + Sync>> {
    serve_ephemeral_with_token(state, None).await
}

/// Spawn a server on an ephemeral loopback port with an optional bearer token.
pub async fn serve_ephemeral_with_token(
    state: AppState,
    token: Option<AuthToken>,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), Box<dyn std::error::Error + Send + Sync>> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let addr = listener.local_addr()?;
    let runtime = pharos_http::runtime::AppRuntime::start(&state)?;
    let app = api_router_with_token(state, token);
    let handle = tokio::spawn(async move {
        let _runtime = runtime;
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!(?err, "pharos-daemon serve error");
        }
    });
    Ok((addr, handle))
}

/// Warn that the in-memory S1/S2 fakes are in use (honesty in logs).
///
/// Pending HITL approvals are still durable in `--fake` mode; only Thread /
/// Session data is in-memory.
pub fn warn_fake_services() {
    warn!(
        "pharos-daemon using SqliteChatStore + FakeSessionService (S1/S2 fake mode); \
         pending approvals are still persisted to disk"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    use axum::body::to_bytes;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    #[tokio::test]
    async fn signal_cleans_up_despite_pending_http() {
        use tokio::io::AsyncWriteExt;
        let events = pharos_http::EventBus::new(32);
        let state = AppState::new(
            Arc::new(pharos_http::SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(pharos_http::FakeSessionService::new(events.clone())),
            events,
        );
        let runtime = pharos_http::runtime::AppRuntime::start(&state).unwrap();
        let entered = Arc::new(tokio::sync::Notify::new());
        let app = Router::new().route(
            "/pending",
            axum::routing::get({
                let entered = entered.clone();
                move || {
                    let entered = entered.clone();
                    async move {
                        entered.notify_one();
                        std::future::pending::<()>().await;
                        "never"
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let server = axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        });
        let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
        let cleaned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cleaned_copy = cleaned.clone();
        let task = tokio::spawn(run_until_shutdown(
            std::future::IntoFuture::into_future(server),
            async {
                let _ = signal_rx.await;
            },
            runtime,
            shutdown_tx,
            move || async move {
                cleaned_copy.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            std::time::Duration::from_millis(100),
        ));
        let mut connection = tokio::net::TcpStream::connect(address).await.unwrap();
        connection
            .write_all(b"GET /pending HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        entered.notified().await;
        signal_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(cleaned.load(std::sync::atomic::Ordering::SeqCst));
    }

    fn env_map(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), OsString::from(value)))
            .collect();
        move |key| map.get(key).cloned()
    }

    fn addr(raw: &str) -> SocketAddr {
        raw.parse().expect("test addr")
    }

    // --- validate_bind -----------------------------------------------------

    #[test]
    fn validate_bind_allows_loopback_without_token() {
        assert!(validate_bind(addr("127.0.0.1:18790"), None).is_ok());
        assert!(validate_bind(addr("127.0.0.5:1"), None).is_ok());
        assert!(validate_bind(addr("[::1]:18790"), None).is_ok());
    }

    #[test]
    fn validate_bind_rejects_public_binds_without_token() {
        for raw in ["0.0.0.0:18790", "[::]:18790", "192.168.1.20:18790"] {
            assert!(
                validate_bind(addr(raw), None).is_err(),
                "{raw} must be refused without a token"
            );
        }
    }

    #[test]
    fn validate_bind_allows_public_bind_with_token() {
        let token = AuthToken::new("tok").expect("token");
        for raw in ["0.0.0.0:18790", "[::]:18790", "192.168.1.20:18790"] {
            assert!(
                validate_bind(addr(raw), Some(&token)).is_ok(),
                "{raw} must be allowed with a token"
            );
        }
    }

    // --- default data dir --------------------------------------------------

    #[test]
    fn data_dir_env_override_wins() {
        let dir =
            data_dir_from(env_map(&[("PHAROS_DATA_DIR", "/tmp/custom-pharos-data")])).unwrap();
        assert_eq!(dir, PathBuf::from("/tmp/custom-pharos-data"));
        assert!(data_dir_from(env_map(&[("PHAROS_DATA_DIR", "")])).is_err());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn data_dir_uses_xdg_then_home_on_linux() {
        let xdg = data_dir_from(env_map(&[
            ("XDG_DATA_HOME", "/tmp/xdg-home"),
            ("HOME", "/home/pai"),
        ]))
        .expect("xdg");
        assert_eq!(xdg, PathBuf::from("/tmp/xdg-home/pharos"));

        let home = data_dir_from(env_map(&[("HOME", "/home/pai")])).expect("home");
        assert_eq!(home, PathBuf::from("/home/pai/.local/share/pharos"));

        assert!(data_dir_from(env_map(&[])).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn data_dir_uses_application_support_on_macos() {
        let home = data_dir_from(env_map(&[("HOME", "/Users/pai")])).expect("home");
        assert_eq!(
            home,
            PathBuf::from("/Users/pai/Library/Application Support/Pharos")
        );
        assert!(data_dir_from(env_map(&[])).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn data_dir_uses_local_app_data_on_windows() {
        let base = PathBuf::from(r"C:\Users\Pai\AppData\Local");
        let dir = data_dir_from(env_map(&[("LOCALAPPDATA", r"C:\Users\Pai\AppData\Local")]))
            .expect("local app data");
        assert_eq!(dir, base.join("Pharos"));
        assert!(data_dir_from(env_map(&[])).is_err());
        assert!(data_dir_from(env_map(&[("LOCALAPPDATA", "relative")])).is_err());
        assert!(data_dir_from(env_map(&[("LOCALAPPDATA", "")])).is_err());
    }

    #[test]
    fn default_data_dir_reads_pharos_daemon_data_dir_env() {
        let previous = std::env::var_os("PHAROS_DATA_DIR");
        let expected = std::env::temp_dir().join("pharos-daemon-data-dir-env-test");
        // SAFETY: this is the only test in this binary that reads or writes
        // PHAROS_DATA_DIR (the other data-dir tests use the injected
        // lookup helper), and the original value is restored below.
        unsafe { std::env::set_var("PHAROS_DATA_DIR", &expected) };
        let resolved = default_data_dir();
        match previous {
            Some(value) => unsafe { std::env::set_var("PHAROS_DATA_DIR", value) },
            None => unsafe { std::env::remove_var("PHAROS_DATA_DIR") },
        }
        assert_eq!(resolved.expect("env override"), expected);
    }

    // --- backend construction ---------------------------------------------

    fn pending_approval(id: &str) -> pharos_api::ApprovalRequest {
        pharos_api::ApprovalRequest {
            approval_id: id.to_string(),
            session_id: "session-1".to_string(),
            native: Default::default(),
            kind: pharos_api::ApprovalKind::ToolPermission {
                tool_name: "shell".to_string(),
                params: serde_json::json!({ "command": "true" }),
                explanation: None,
            },
            available_choices: Some(vec!["allowedOnce".to_string(), "rejected".to_string()]),
        }
    }

    #[tokio::test]
    async fn real_app_state_persists_approval_store_next_to_real_backends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = real_app_state(dir.path(), SessionAdapterChoice::None).expect("real state");
        assert!(dir.path().join("mesh/replica.sqlite3").is_file());
        assert!(dir.path().join("mesh/goals.sqlite3").is_file());
        state
            .approvals
            .record(pending_approval("real-mode-1"))
            .await
            .expect("record approval");
        // The store file is materialized by the first durable write.
        assert!(dir.path().join(PENDING_APPROVALS_FILE).is_file());
        assert_eq!(
            state
                .approvals
                .list_pending(None)
                .await
                .expect("list pending")
                .len(),
            1
        );
        drop(state);

        // Reopen: real S1/S2 backends + the same durable approval store.
        let reopened =
            real_app_state(dir.path(), SessionAdapterChoice::None).expect("reopened real state");
        let pending = reopened
            .approvals
            .list_pending(None)
            .await
            .expect("list after reopen");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].approval_id, "real-mode-1");
    }

    #[tokio::test]
    async fn fake_mode_still_persists_pending_approvals() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = persistent_app_state(dir.path()).expect("fake+durable state");
        state
            .approvals
            .record(pending_approval("fake-mode-1"))
            .await
            .expect("record approval");
        assert!(dir.path().join(PENDING_APPROVALS_FILE).is_file());
        // In-memory fake S1/S2 services; approvals are durable across reopen.
        drop(state);
        let reopened = persistent_app_state(dir.path()).expect("reopened fake state");
        assert_eq!(
            reopened
                .approvals
                .list_pending(None)
                .await
                .expect("list after reopen")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn fake_mode_persists_web_stores_across_restart() {
        use pharos_chat::ChatService;
        use pharos_http::services::{MemberSettingsPatch, UploadedAttachment};

        let dir = tempfile::tempdir().expect("tempdir");
        {
            let state = persistent_app_state(dir.path()).expect("fake+durable state");
            let store = state.chat_store.as_ref().unwrap();
            let channel = store
                .create_channel("fixture Channel", &[], &["agent".into()], "fixture-channel")
                .unwrap();
            store
                .bind_chat_member(
                    &pharos_api::ConversationRef::channel(channel.channel_id),
                    "agent",
                    &pharos_chat::MemberSessionTarget {
                        host_id: "local".into(),
                        provider: "fake".into(),
                        session_id: "fake-session-1".into(),
                    },
                )
                .unwrap();
            state
                .members
                .patch(
                    "human",
                    MemberSettingsPatch {
                        display_name: Some("Pai".into()),
                        avatar_shape: Some("circle".into()),
                        ..MemberSettingsPatch::default()
                    },
                )
                .await
                .expect("patch member");
            state
                .attachments
                .create(
                    "fake-session-1",
                    UploadedAttachment {
                        filename: "notes.txt".into(),
                        content_type: "text/plain".into(),
                        bytes: b"persisted".to_vec(),
                    },
                )
                .await
                .expect("attachment");
        }
        assert!(pharos_chat::resolve_db_path(dir.path()).is_file());
        assert!(dir.path().join("member-settings.json").is_file());
        assert!(dir.path().join("attachments").join("index.json").is_file());

        let reopened = persistent_app_state(dir.path()).expect("reopened fake state");
        let channels = reopened
            .chat_store
            .as_ref()
            .unwrap()
            .list_channels()
            .unwrap();
        let channel = &channels[0].channel_id;
        assert!(
            reopened
                .chat_store
                .as_ref()
                .unwrap()
                .chat_binding(&pharos_api::ConversationRef::channel(channel), "agent")
                .unwrap()
                .is_some()
        );
        assert_eq!(
            reopened
                .members
                .get("human")
                .await
                .expect("get member")
                .display_name,
            Some("Pai".to_string())
        );
        let attachments = reopened
            .attachments
            .list_for_session("fake-session-1")
            .await
            .expect("list attachments");
        assert_eq!(attachments.len(), 1);
        let bytes = reopened
            .attachments
            .read(&attachments[0].attachment_id)
            .await
            .expect("read attachment")
            .expect("present");
        assert_eq!(bytes, b"persisted".to_vec());
    }

    #[tokio::test]
    async fn real_mode_persists_web_stores_across_restart() {
        use pharos_http::services::{MemberSettingsPatch, UploadedAttachment};

        let dir = tempfile::tempdir().expect("tempdir");
        let channel_id;
        {
            let state = real_app_state(dir.path(), SessionAdapterChoice::None).expect("real state");
            let channel = pharos_chat::ChatService::create_channel(
                state.chat_store.as_ref().expect("chat store").as_ref(),
                "thread-1",
                &[],
                &["grokbot".into()],
                "fixture-channel",
            )
            .expect("Channel");
            channel_id = channel.channel_id;
            state
                .chat_store
                .as_ref()
                .unwrap()
                .bind_chat_member(
                    &pharos_chat::ConversationRef::channel(&channel_id),
                    "grokbot",
                    &pharos_chat::MemberSessionTarget {
                        host_id: "local".into(),
                        provider: "simulated".into(),
                        session_id: "session-1".into(),
                    },
                )
                .expect("bind");
            state
                .members
                .patch(
                    "grokbot",
                    MemberSettingsPatch {
                        display_name: Some("Grok".into()),
                        ..MemberSettingsPatch::default()
                    },
                )
                .await
                .expect("patch member");
            state
                .attachments
                .create(
                    "session-1",
                    UploadedAttachment {
                        filename: "data.json".into(),
                        content_type: "application/json".into(),
                        bytes: b"{}".to_vec(),
                    },
                )
                .await
                .expect("attachment");
        }
        let reopened =
            real_app_state(dir.path(), SessionAdapterChoice::None).expect("reopened real state");
        assert!(
            reopened
                .chat_store
                .as_ref()
                .unwrap()
                .chat_binding(
                    &pharos_chat::ConversationRef::channel(&channel_id),
                    "grokbot"
                )
                .expect("get binding")
                .is_some()
        );
        assert_eq!(
            reopened
                .members
                .get("grokbot")
                .await
                .expect("get member")
                .display_name,
            Some("Grok".to_string())
        );
        assert_eq!(
            reopened
                .attachments
                .list_for_session("session-1")
                .await
                .expect("list attachments")
                .len(),
            1
        );
    }

    #[test]
    fn corrupt_web_store_is_an_error_in_both_modes() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("member-settings.json"), b"{ not json")
            .expect("write corrupt");
        assert!(persistent_app_state(dir.path()).is_err());
        assert!(real_app_state(dir.path(), SessionAdapterChoice::None).is_err());
        assert_eq!(
            std::fs::read(dir.path().join("member-settings.json")).expect("read"),
            b"{ not json".to_vec(),
            "corrupt bytes must be preserved for inspection"
        );
    }

    #[test]
    fn corrupt_approval_store_is_an_error_in_both_modes() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(PENDING_APPROVALS_FILE), b"{ not json")
            .expect("write corrupt");
        assert!(persistent_app_state(dir.path()).is_err());
        assert!(real_app_state(dir.path(), SessionAdapterChoice::None).is_err());
        assert_eq!(
            std::fs::read(dir.path().join(PENDING_APPROVALS_FILE)).expect("read"),
            b"{ not json".to_vec(),
            "corrupt bytes must be preserved for inspection"
        );
    }

    // --- router wiring -----------------------------------------------------

    async fn call(app: Router, request: Request<axum::body::Body>) -> (StatusCode, String) {
        let response = app.oneshot(request).await.expect("router call");
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn request(uri: &str, bearer: Option<&str>) -> Request<axum::body::Body> {
        let mut builder = Request::builder().uri(uri);
        if let Some(bearer) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        }
        builder.body(axum::body::Body::empty()).expect("request")
    }

    #[tokio::test]
    async fn token_protects_api_routes_but_not_health() {
        let token = AuthToken::new("router-token").expect("token");
        let app = api_router_with_token(fake_app_state(), Some(token));

        let (status, body) = call(app.clone(), request("/api/v1/channels", None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.contains("unauthorized"));

        let (status, _) = call(app.clone(), request("/health", None)).await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = call(app, request("/api/v1/channels", Some("router-token"))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn token_also_protects_the_approvals_snapshot_route() {
        let token = AuthToken::new("router-token").expect("token");
        let app = api_router_with_token(fake_app_state(), Some(token));

        let (status, _) = call(
            app.clone(),
            request("/api/v1/approvals?state=pending", None),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, _) = call(
            app,
            request("/api/v1/approvals?state=pending", Some("router-token")),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn no_token_router_is_unchanged() {
        let app = api_router_with_token(fake_app_state(), None);
        let (status, _) = call(app, request("/api/v1/channels", None)).await;
        assert_eq!(status, StatusCode::OK);
    }
}

pub use pharos_store_schema::node_local::migrate_lifecycle_v1 as migrate_node_lifecycle_v1;
pub use pharos_store_schema::node_local::migrate_lifecycle_v2 as migrate_node_lifecycle_v2;
pub use pharos_store_schema::node_local::migrate_lifecycle_v3 as migrate_node_lifecycle_v3;
pub use pharos_store_schema::node_local::migrate_lifecycle_v4 as migrate_node_lifecycle_v4;
pub use pharos_store_schema::node_local::prepare_lifecycle_upgrade as prepare_node_lifecycle_upgrade;
