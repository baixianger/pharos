//! Standalone Server assembly for a single HTTPS origin behind a loopback proxy.
pub mod host_lifecycle;
#[cfg(feature = "worker")]
pub mod feedback;
#[cfg(feature = "worker")]
pub mod feedback_runtime;
#[cfg(all(test, feature = "worker"))]
mod guest_wake_human_tests;
#[cfg(all(test, feature = "worker"))]
mod guest_wake_tests;
pub mod invitations;
mod local_atomic_invitations;
mod managed_delivery_keys;
pub mod pg_invitations;
pub mod pg_host;
pub mod native_human_scheduler;
#[cfg(feature = "worker")]
pub mod product_feedback_config;
#[cfg(feature = "worker")]
pub mod product_feedback_runtime;
#[cfg(feature = "worker")]
pub mod superagent_surface;
mod tenant_provision;
#[cfg(feature = "worker")]
pub mod worker;
#[cfg(feature = "worker")]
mod worker_lease;
mod backend;

use axum::{
    Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use better_auth::{AuthConfig, integrations::axum::AxumIntegration};
use pharos_server::{
    bootstrap::open_ready,
    identity::{SignupPolicy, LocalSessionAuthority, build_auth_with_policy},
};
use pharos_server_http::{
    server_identity::{
        server_identity_router,
        tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
    },
    tenant_projects::{tenant_bridge::ProjectTenantBridge, tenant_projects_router},
};
use std::{collections::HashSet, path::PathBuf, sync::Arc};
use tower_http::services::{ServeDir, ServeFile};

pub const DEFAULT_PUBLIC_ORIGIN: &str = "https://pharos.constpi.com";
#[derive(Clone)]
pub struct LocalInvitationDelivery {
    config:pharos_server::identity::local_atomic::LocalManagedKeyConfig,
    resolver:Arc<dyn pharos_server::identity::local_atomic::LocalManagedKeyResolver>,
}
impl LocalInvitationDelivery {
    /// Trusted Host operator supplies references and a managed resolver;
    /// HTTP input and model tools never supply key material or paths.
    pub fn new(config:pharos_server::identity::local_atomic::LocalManagedKeyConfig,
        resolver:Arc<dyn pharos_server::identity::local_atomic::LocalManagedKeyResolver>)->Self {
        Self {config,resolver}
    }
}
/// A configuration owns exactly one Host startup attempt. Clones observe and
/// control that lifecycle; construct a fresh configuration for every attempt.
#[derive(Clone)]
pub struct HostConfig {
    pub origin: String,
    pub authority: String,
    postgres_url: Option<String>,
    #[cfg(test)]
    pub(crate) startup_gate: Option<Arc<StartupGate>>,
    #[cfg(test)]
    pub(crate) startup_blocking_gate: Option<Arc<StartupBlockingGate>>,
    pub(crate) backend_slot: Arc<std::sync::Mutex<Option<backend::HostBackend>>>,
    pub(crate) local_invitation_slot: Arc<std::sync::Mutex<Option<Arc<pharos_server::identity::local_atomic::LocalAtomicInvitation>>>>,
    pub(crate) local_invitation_delivery:Option<LocalInvitationDelivery>,
    pub guest_channels_enabled: bool,
    pub native_human_enabled: bool,
    pub native_human_ephemeral_enabled: bool,
    lifecycle_claimed: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) lifecycle_drain_state: Arc<std::sync::Mutex<host_lifecycle::DrainState>>,
    pub native_human_stop: Arc<std::sync::atomic::AtomicBool>,
    pub native_human_health: Arc<native_human_scheduler::SweepHealth>,
    pub native_human_tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    pub discovery_stop: Arc<std::sync::atomic::AtomicBool>,
    pub discovery_health: Arc<pharos_server::guest_discovery::DiscoveryServiceHealth>,
    pub discovery_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    #[cfg(feature = "worker")]
    pub worker: Option<worker::WorkerConfig>,
    #[cfg(feature = "worker")]
    pub worker_cancelled: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(feature = "worker")]
    pub product_feedback_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    #[cfg(feature = "worker")]
    pub worker_tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    #[cfg(feature = "worker")]
    pub model_supervisor: Arc<pharos_server::business::ModelSupervisor>,
    #[cfg(feature = "worker")]
    pub(crate) model_profiles: Arc<std::sync::OnceLock<Arc<pharos_server::superagent::configured_model::HostModelProfiles>>>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) scripted_worker: bool,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_model_factory: Option<worker::TestModelFactory>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_feedback_publisher: Option<Arc<feedback::GithubPublisher>>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_feedback_pass_gate: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_feedback_preflight_gate: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_feedback_recovery_gate: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    #[cfg(all(test, feature = "worker"))]
    pub(crate) test_feedback_busy_observer: Option<Arc<std::sync::atomic::AtomicBool>>,
}
impl HostConfig {
    pub fn with_local_invitation_delivery(mut self,delivery:LocalInvitationDelivery)->Self {
        self.local_invitation_delivery=Some(delivery);
        self
    }
    pub fn local_loopback(origin: &str) -> Result<Self, &'static str> {
        let uri: axum::http::Uri = origin.parse().map_err(|_| "invalid local origin")?;
        let authority = uri.authority().ok_or("missing authority")?;
        let host = authority.host();
        let port = authority
            .port_u16()
            .filter(|p| *p != 0)
            .ok_or("explicit local port required")?;
        if uri.scheme_str() != Some("http")
            || !matches!(host, "localhost" | "127.0.0.1" | "[::1]")
            || authority.as_str() != format!("{host}:{port}")
            || origin != format!("http://{authority}")
        {
            return Err("local origin must be exact canonical loopback HTTP with a port");
        }
        Ok(Self {
            origin: origin.to_owned(),
            authority: authority.to_string(),
            postgres_url: None,
            #[cfg(test)]
            startup_gate: None,
            #[cfg(test)]
            startup_blocking_gate: None,
            backend_slot: Arc::default(),
            local_invitation_slot: Arc::default(),
            local_invitation_delivery:None,
            guest_channels_enabled: false,
            native_human_enabled: false,
            native_human_ephemeral_enabled: false,
            lifecycle_claimed: Arc::default(),
            lifecycle_drain_state: Arc::default(),
            native_human_stop: Arc::default(),
            native_human_health: Arc::default(),
            native_human_tasks: Arc::default(),
            discovery_stop: Arc::default(),
            discovery_health: Arc::default(),
            discovery_task: Arc::default(),
            #[cfg(feature = "worker")]
            worker: None,
            #[cfg(feature = "worker")]
            worker_cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(feature = "worker")]
            product_feedback_task: Arc::default(),
            #[cfg(feature = "worker")]
            worker_tasks: Arc::default(),
            #[cfg(feature = "worker")]
            model_supervisor: Arc::default(),
            #[cfg(feature = "worker")]
            model_profiles: Arc::default(),
            #[cfg(all(test, feature = "worker"))]
            scripted_worker: false,
            #[cfg(all(test, feature = "worker"))]
            test_model_factory: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_publisher: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_pass_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_preflight_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_recovery_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_busy_observer: None,
        })
    }
    pub fn with_postgres_url(mut self, url: String) -> Self { self.postgres_url = Some(url); self }
    pub fn matches_local_listener(&self, address: std::net::SocketAddr) -> bool {
        let Ok(uri) = self.origin.parse::<axum::http::Uri>() else {
            return false;
        };
        let Some(authority) = uri.authority() else {
            return false;
        };
        uri.scheme_str() == Some("http")
            && authority.port_u16() == Some(address.port())
            && match authority.host() {
                "localhost" => matches!(
                    address.ip(),
                    std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                        | std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
                ),
                "127.0.0.1" => address.ip() == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                "[::1]" => address.ip() == std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
                _ => false,
            }
    }
    pub fn new(origin: &str) -> Result<Self, &'static str> {
        let uri: axum::http::Uri = origin.parse().map_err(|_| "invalid public origin")?;
        let authority = uri.authority().ok_or("missing authority")?;
        if uri.scheme_str() != Some("https")
            || origin != format!("https://{authority}")
            || authority.as_str().contains('@')
            || authority.host().is_empty()
            || !authority.as_str().is_ascii()
            || authority.as_str() != authority.as_str().to_ascii_lowercase()
        {
            return Err("public origin must be an exact lowercase HTTPS origin");
        }
        Ok(Self {
            origin: origin.to_owned(),
            authority: authority.to_string(),
            postgres_url: None,
            #[cfg(test)]
            startup_gate: None,
            #[cfg(test)]
            startup_blocking_gate: None,
            backend_slot: Arc::default(),
            local_invitation_slot: Arc::default(),
            local_invitation_delivery:None,
            guest_channels_enabled: false,
            native_human_enabled: false,
            native_human_ephemeral_enabled: false,
            lifecycle_claimed: Arc::default(),
            lifecycle_drain_state: Arc::default(),
            native_human_stop: Arc::default(),
            native_human_health: Arc::default(),
            native_human_tasks: Arc::default(),
            discovery_stop: Arc::default(),
            discovery_health: Arc::default(),
            discovery_task: Arc::default(),
            #[cfg(feature = "worker")]
            worker: None,
            #[cfg(feature = "worker")]
            worker_cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(feature = "worker")]
            product_feedback_task: Arc::default(),
            #[cfg(feature = "worker")]
            worker_tasks: Arc::default(),
            #[cfg(feature = "worker")]
            model_supervisor: Arc::default(),
            #[cfg(feature = "worker")]
            model_profiles: Arc::default(),
            #[cfg(all(test, feature = "worker"))]
            scripted_worker: false,
            #[cfg(all(test, feature = "worker"))]
            test_model_factory: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_publisher: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_pass_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_preflight_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_recovery_gate: None,
            #[cfg(all(test, feature = "worker"))]
            test_feedback_busy_observer: None,
        })
    }
}

struct DiscoveryLifetime(Arc<std::sync::atomic::AtomicBool>);
struct NativeHumanLifetime(Arc<std::sync::atomic::AtomicBool>);
impl Drop for NativeHumanLifetime {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}
impl Drop for DiscoveryLifetime {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Exact production origin is shared by authentication and write Origin checks.
pub fn auth_config(secret: String, config: &HostConfig) -> AuthConfig {
    AuthConfig::new(secret)
        .base_url(config.origin.clone())
        .base_path("/auth")
        .trusted_origins(vec![config.origin.clone()])
}

/// Opens existing operator-initialized stores; never initializes or migrates on serve.
#[cfg(test)]
pub(crate) struct StartupGate { pub entered: tokio::sync::Notify, pub release: tokio::sync::Notify, pub panic_after_release: bool }
#[cfg(test)]
pub(crate) struct StartupBlockingGate {
    pub entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub release: (std::sync::Mutex<bool>, std::sync::Condvar),
}
#[derive(Clone)]
pub struct StartupReceipt {
    state: Arc<StartupState>,
    result: tokio::sync::watch::Receiver<Option<StartupOutcome>>,
}
struct StartupState {
    control: std::sync::Mutex<StartupControl>,
    changed: tokio::sync::Notify,
    #[cfg(test)]
    waiter_entered: tokio::sync::Notify,
    #[cfg(test)]
    waiter_count: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    terminal: tokio::sync::Notify,
}
struct StartupControl {
    phase: StartupPhase,
    router: Option<Router>,
}
#[derive(Clone)]
enum StartupOutcome {
    Ready,
    CancelledOrFailed,
    CleanupFailed,
    Error(String),
}
enum StartupWaitError {
    Static(&'static str),
    Message(String),
}
impl From<StartupWaitError> for Box<dyn std::error::Error + Send + Sync> {
    fn from(error: StartupWaitError) -> Self {
        match error {
            StartupWaitError::Static(message) => message.into(),
            StartupWaitError::Message(message) => message.into(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupPhase { Pending, Cancelled, Accepted }
struct StartupWaitGuard { state: Arc<StartupState>, armed: bool }
impl Drop for StartupWaitGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut control = self.state.control.lock().unwrap_or_else(|e| e.into_inner());
            if control.phase == StartupPhase::Pending { control.phase = StartupPhase::Cancelled; }
            drop(control);
            self.state.changed.notify_one();
        }
    }
}
impl StartupReceipt {
    pub async fn wait(&self) -> Result<Router, &'static str> {
        self.wait_outcome().await.map_err(|error| match error {
            StartupWaitError::Static(message) => message,
            StartupWaitError::Message(_) => "host startup cancelled or failed",
        })
    }

    async fn wait_outcome(&self) -> Result<Router, StartupWaitError> {
        let mut guard = StartupWaitGuard { state: self.state.clone(), armed: true };
        #[cfg(test)]
        { self.state.waiter_count.fetch_add(1, std::sync::atomic::Ordering::AcqRel); self.state.waiter_entered.notify_one(); }
        let mut result = self.result.clone();
        loop {
            let current = result.borrow_and_update().clone();
            match current {
                Some(StartupOutcome::Ready) => {
                    // Take ownership of the sole Router synchronously under the lock so no
                    // duplicate Router / HostLease survives once wait() returns.
                    let taken = {
                        let mut control = self.state.control.lock().unwrap_or_else(|e| e.into_inner());
                        match control.phase {
                            StartupPhase::Pending => {
                                control.phase = StartupPhase::Accepted;
                                Ok(control.router.take())
                            }
                            StartupPhase::Accepted => Err(StartupPhase::Accepted),
                            StartupPhase::Cancelled => Err(StartupPhase::Cancelled),
                        }
                    };
                    match taken {
                        Ok(Some(app)) => {
                            guard.armed = false;
                            self.state.changed.notify_one();
                            return Ok(app);
                        }
                        Ok(None) => {
                            guard.armed = false;
                            return Err(StartupWaitError::Static("host startup supervisor failed"));
                        }
                        Err(StartupPhase::Accepted) => {
                            guard.armed = false;
                            return Err(StartupWaitError::Static("host startup already claimed"));
                        }
                        Err(StartupPhase::Cancelled) => {
                            if result.changed().await.is_err() {
                                guard.armed = false;
                                return Err(StartupWaitError::Static("host startup supervisor failed"));
                            }
                            continue;
                        }
                        Err(StartupPhase::Pending) => unreachable!(),
                    }
                }
                Some(StartupOutcome::CancelledOrFailed) => {
                    guard.armed = false;
                    return Err(StartupWaitError::Static("host startup cancelled or failed"));
                }
                Some(StartupOutcome::CleanupFailed) => {
                    guard.armed = false;
                    return Err(StartupWaitError::Static("host startup cleanup failed"));
                }
                Some(StartupOutcome::Error(message)) => {
                    guard.armed = false;
                    return Err(StartupWaitError::Message(message));
                }
                None => {}
            }
            if result.changed().await.is_err() {
                guard.armed = false;
                let phase = self.state.control.lock().unwrap_or_else(|e| e.into_inner()).phase;
                return Err(StartupWaitError::Static(if phase == StartupPhase::Accepted {
                    "host startup already claimed"
                } else {
                    "host startup supervisor failed"
                }));
            }
        }
    }
}
/// Installs a detached owner before returning. Must be called in a live Tokio runtime.
pub fn begin_start(root: PathBuf, web_root: PathBuf, secret: String, config: HostConfig) -> Result<StartupReceipt, &'static str> {
    if config.lifecycle_claimed.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
        return Err("HostConfig lifecycle already claimed");
    }
    let (sender, result) = tokio::sync::watch::channel(None);
    let state = Arc::new(StartupState {
        control: std::sync::Mutex::new(StartupControl { phase: StartupPhase::Pending, router: None }),
        changed: tokio::sync::Notify::new(),
        #[cfg(test)] waiter_entered: tokio::sync::Notify::new(),
        #[cfg(test)] waiter_count: std::sync::atomic::AtomicUsize::new(0),
        #[cfg(test)] terminal: tokio::sync::Notify::new(),
    });
    let owned_state = state.clone();
    tokio::spawn(async move {
        // Do not drop the construction future on waiter cancellation: it may
        // own an outstanding blocking preflight and can still register tasks.
        let cleanup = config.clone();
        // An inner task's panic is captured as JoinError; this outer owner keeps
        // cleanup config and every registered worker alive until actual drain.
        let built = tokio::spawn(router_inner(root, web_root, secret, config)).await;
        if sender.receiver_count() == 0 {
            let mut control = owned_state.control.lock().unwrap_or_else(|e| e.into_inner());
            if control.phase == StartupPhase::Pending { control.phase = StartupPhase::Cancelled; }
        }
        let mut startup_error: Option<String> = None;
        match built {
            Ok(Ok(app)) => {
                // Move the completed Router into StartupControl (or drop it immediately)
                // so no duplicate Router / HostLease survives acceptance or drain.
                let rejected = {
                    let mut control = owned_state.control.lock().unwrap_or_else(|e| e.into_inner());
                    if control.phase == StartupPhase::Pending {
                        control.router = Some(app);
                        None
                    } else {
                        Some(app)
                    }
                };
                if let Some(app) = rejected {
                    drop(app);
                } else {
                    sender.send_replace(Some(StartupOutcome::Ready));
                    loop {
                        let changed = owned_state.changed.notified();
                        let action = {
                            let mut control = owned_state.control.lock().unwrap_or_else(|e| e.into_inner());
                            match control.phase {
                                StartupPhase::Cancelled => Some(Err(control.router.take())),
                                StartupPhase::Accepted => Some(Ok(())),
                                StartupPhase::Pending => None,
                            }
                        };
                        match action {
                            Some(Ok(())) => {
                                sender.send_replace(None);
                                return;
                            }
                            Some(Err(dropped)) => {
                                drop(dropped);
                                break;
                            }
                            None => {}
                        }
                        tokio::select! {
                            _ = changed => {},
                            _ = sender.closed() => {
                                let mut control = owned_state.control.lock().unwrap_or_else(|e| e.into_inner());
                                if control.phase == StartupPhase::Pending { control.phase = StartupPhase::Cancelled; }
                            }
                        }
                    }
                }
            }
            Ok(Err(error)) => {
                startup_error = Some(error.to_string());
            }
            Err(_join_error) => {}
        }
        // Remove any retained Router before draining to release leases.
        let dropped = owned_state.control.lock().unwrap_or_else(|e| e.into_inner()).router.take();
        drop(dropped);
        sender.send_replace(None);
        let outcome = host_lifecycle::HostLifecycle::from_config(&cleanup).cancel_and_wait().await;
        let cancelled = owned_state.control.lock().unwrap_or_else(|e| e.into_inner()).phase == StartupPhase::Cancelled;
        let final_outcome = if outcome.is_err() {
            StartupOutcome::CleanupFailed
        } else if cancelled {
            StartupOutcome::CancelledOrFailed
        } else if let Some(error) = startup_error {
            StartupOutcome::Error(error)
        } else {
            StartupOutcome::CancelledOrFailed
        };
        sender.send_replace(Some(final_outcome));
        #[cfg(test)]
        owned_state.terminal.notify_one();
    });
    Ok(StartupReceipt { state, result })
}

pub async fn router(root: PathBuf, web_root: PathBuf, secret: String, config: HostConfig) -> Result<Router, Box<dyn std::error::Error + Send + Sync>> {
    begin_start(root, web_root, secret, config)?.wait_outcome().await.map_err(Into::into)
}

async fn router_inner(
    root: PathBuf,
    web_root: PathBuf,
    secret: String,
    config: HostConfig,
) -> Result<Router, Box<dyn std::error::Error + Send + Sync>> {
    if !root.is_absolute()
        || !web_root.is_absolute()
        || !web_root.is_dir()
        || !web_root.join("index.html").is_file()
    {
        return Err("absolute existing root and Web directory with index.html required".into());
    }
    let webhook_key = pharos_server::webhooks_store::WebhookSecretKey::derive_from_host_secret(&secret);
    // Tenant model keys (ADR-0012): encryption key from the same host secret, and
    // the paid plan's limit as a system parameter. A set-but-invalid limit stops
    // startup instead of silently falling back to the default.
    let model_key = pharos_server::model_keys_store::ModelKeyEncryptionKey::derive_from_webhook_key(&webhook_key);
    let plan_limits = pharos_server::model_keys_store::PlanLimits::from_env()
        .map_err(|_| "invalid plan limits")?;
    #[cfg(feature = "worker")]
    let model_providers: Vec<pharos_server_http::model_keys_manage::ProviderInfo> = worker::MODEL_PROVIDERS
        .iter()
        .map(|p| pharos_server_http::model_keys_manage::ProviderInfo {
            name: p.name.to_owned(),
            endpoint: p.endpoint.to_owned(),
        })
        .collect();
    #[cfg(not(feature = "worker"))]
    let model_providers: Vec<pharos_server_http::model_keys_manage::ProviderInfo> = Vec::new();
    #[cfg(feature = "worker")]
    if let Some(worker_config) = config.worker.as_ref() {
        worker_config.validate()?;
        // A tenant-key binding is served by the SQLite worker path, which does not
        // use these PostgreSQL profiles. With a PostgreSQL URL it stays in the
        // list so `pg_install_profiles` rejects it explicitly.
        let postgres = config.postgres_url.is_some();
        let entries: Vec<_> = worker_config
            .bindings
            .iter()
            .filter(|binding| postgres || !matches!(binding.model_secret, worker::SecretRef::TenantKey { .. }))
            .map(|binding| (worker::pg_profile_id(binding), binding.clone()))
            .collect();
        let profiles = Arc::new(worker::pg_install_profiles(&entries, false, false)?);
        config.model_profiles.set(profiles).map_err(|_| "worker profiles already installed")?;
    }
    let selected_backend = match config.postgres_url.as_ref() {
        Some(url) => backend::BackendConfig::Postgres { app_url: url.clone() },
        None => backend::BackendConfig::Local { root: root.clone() },
    };
    let requirements = backend::Requirements {
        invitations: config.postgres_url.is_some(), nodes: true, tenant_business: true,
        workers: false, guest: config.guest_channels_enabled,
        native_human: config.native_human_enabled,
    };
    let checked_backend = backend::HostBackend::open(selected_backend, requirements).await
        .map_err(|_| "host backend unavailable")?;
    checked_backend.require_ready(requirements).map_err(|_| "host backend missing required capability")?;
    let checked_identity = checked_backend.identity().clone();
    let checked_invitations = checked_backend.invitations().cloned();
    *config.backend_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(checked_backend);
    #[cfg(test)]
    let startup_gate = config.startup_gate.clone();
    // Keep a shared lease for the full router/connection lifetime. Offline
    // maintenance takes the exclusive counterpart before touching stores.
    let lease_root = root.clone();
    #[cfg(test)]
    let blocking_gate = config.startup_blocking_gate.clone();
    let host_lease = Arc::new(tokio::task::spawn_blocking(move || {
        let lease = pharos_server::maintenance::HostLease::acquire(&lease_root)?;
        #[cfg(test)]
        if let Some(gate) = blocking_gate {
            if let Some(tx) = gate.entered.lock().unwrap_or_else(|e| e.into_inner()).take() { let _ = tx.send(()); }
            let (lock, condition) = &gate.release;
            let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !*released {
                let (next, timeout) = condition.wait_timeout(released, std::time::Duration::from_secs(30)).unwrap_or_else(|e| e.into_inner());
                released = next;
                if timeout.timed_out() && !*released { return Err(pharos_server::Error::UnsupportedDatabase); }
            }
        }
        Ok::<_, pharos_server::Error>(lease)
    }).await.map_err(|_| "host lease acquisition failed")??);
    let discovery = if config.guest_channels_enabled {
        Some((
            pharos_server::guest_discovery::DiscoveryLease::acquire(&root)?,
            pharos_server::maintenance::HostLease::acquire(&root)?,
            Arc::new(open_ready(&root).await?.tenants),
        ))
    } else {
        None
    };
    if config.native_human_ephemeral_enabled && !config.native_human_enabled {
        return Err("ephemeral native human requires native human enabled".into());
    }
    let native_human = if config.native_human_enabled {
        let lease = pharos_server::maintenance::NativeHumanExclusiveLease::acquire(&root)?;
        let service = Arc::new(pharos_server::native_human_queue::SecretTransitService::new(lease, 256, 1024 * 1024).map_err(|_| "native human coordinator unavailable")?);
        let tenants = Arc::new(open_ready(&root).await?.tenants);
        // Never serve an existing v1, damaged, or inaccessible ready queue as v2.
        let mut cursor = None;
        loop {
            let page = tenants.ready_tenants_page(cursor.as_deref(), 100)
                .map_err(|_| "native human tenant inventory unavailable")?;
            if page.degraded != 0 { return Err("native human tenant inventory degraded".into()); }
            for (_, runtime) in page.entries {
                runtime.native_human_queue_v2().map_err(|_| "native human queue requires offline v2 upgrade")?;
            }
            cursor = page.next_cursor;
            if cursor.is_none() { break; }
        }
        Some((
            pharos_server::maintenance::HostLease::acquire(&root)?,
            tenants,
            Arc::new(pharos_server::native_human_read::Relay::default()),
            service,
        ))
    } else {
        None
    };
    let handles = open_ready(&root).await?;
    // The same validated local store creates the primary authentication
    // instance and mints opaque session proofs for collaboration operations.
    // PostgreSQL cannot reach this local branch until the backend ready gate is implemented.
    let local_authority = LocalSessionAuthority::from_checked(auth_config(secret.clone(), &config), &checked_identity).await?;
    let auth = local_authority.auth();
    let checked_access = || -> Result<_,Box<dyn std::error::Error+Send+Sync>> {
        let catalog=pharos_server::TenantCatalog::open(root.join("catalog"))?;
        pharos_server::tenant_access::TenantAccess::open(catalog,root.join("mapping.sqlite"),
            pharos_server::identity::IdentityMembership::new(&checked_identity))
            .map_err(|_| "tenant mapping unavailable".into())
    };
    let invitation_router = if checked_identity.requires_atomic_local_invitations() {
        use pharos_server::identity::local_atomic::{CheckedInvitationAuth,LocalAtomicInvitation};
        let delivery=config.local_invitation_delivery.as_ref().ok_or("local invitation delivery key unavailable")?;
        let access=Arc::new(checked_access()?);
        let invitation_auth=CheckedInvitationAuth::build(auth_config(secret.clone(),&config),&checked_identity,SignupPolicy::Disabled)
            .await.map_err(|_|"local invitation authority unavailable")?;
        let service=Arc::new(LocalAtomicInvitation::open(invitation_auth,access.clone(),host_lease.clone(),delivery.config.clone(),delivery.resolver.as_ref())
            .await.map_err(|_|"local invitation capability unavailable")?);
        if !service.bound_to(&checked_identity,&access) {return Err("local invitation authority mismatch".into());}
        let trusted=build_auth_with_policy(auth_config(secret.clone(),&config),&checked_identity,SignupPolicy::BootstrapOnly).await?;
        *config.local_invitation_slot.lock().unwrap_or_else(|e|e.into_inner())=Some(service.clone());
        Some(local_atomic_invitations::router(auth.clone(),trusted,checked_identity.clone(),access,service,config.origin.clone()))
    } else if let Some(store) = checked_invitations {
        let trusted = build_auth_with_policy(auth_config(secret, &config), &checked_identity, SignupPolicy::BootstrapOnly).await?;
        let access = checked_access()?;
        Some(invitations::router(auth.clone(), trusted, checked_identity.clone(), access, store, config.origin.clone()))
    } else { None };
    let access = checked_access()?;
    let owner_operations = Arc::new(pharos_server_http::node_stream::owner_operation_store::OwnerOperationStore::open(&root, host_lease.clone())
        .map_err(|_| "owner operation store unavailable")?);
    let nodes = handles.nodes;
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: BetterAuthSessions(auth.clone()),
        tenants: access,
    });
    let node_streams = pharos_server_http::node_stream::NodeStreamHub::new();
    let node_connections = Arc::new(pharos_server_http::connection_hub::MemoryConnectionHub::new());
    #[cfg(feature = "worker")]
    let desktop = worker::DesktopBridge {
        hub: node_streams.clone(),
        connections: node_connections.clone(),
        nodes: nodes.clone(),
        runtime: tokio::runtime::Handle::current(),
    };
    #[cfg(feature = "worker")]
    let (worker_router, surface_router) = match config.worker.clone() {
        Some(worker_config) => {
            use pharos_server::superagent_surface::{
                ConfiguredAgent, ConfiguredAgents, LiveAvailability,
            };
            let availability: Vec<_> = worker_config
                .bindings
                .iter()
                .map(|_| LiveAvailability::with_cancel(config.worker_cancelled.clone()))
                .collect();
            let configured = ConfiguredAgents::new(
                worker_config
                    .bindings
                    .iter()
                    .zip(&availability)
                    .map(|(binding, status)| ConfiguredAgent {
                        binding: binding.binding(),
                        model: Some(binding.model.clone()),
                        model_choices: binding.model_choices().into_iter().map(|(id, choice)| (id, choice.model)).collect(),
                        availability: status.clone(),
                    })
                    .collect(),
            )?;
            let worker_lease = if worker_config.enabled {
                Some(Arc::new(worker_lease::WorkerLease::acquire(&root)?))
            } else {
                None
            };
            let product_runtime = if worker_config.product_feedback_bindings.is_empty() {
                None
            } else {
                let cfg = worker_config.clone();
                let feedback = feedback_runtime::FeedbackRuntime {
                    entries: cfg.feedback_bindings.clone(),
                    bridge: bridge.clone(),
                };
                let lease = worker_lease
                    .clone()
                    .ok_or("configured worker lock unavailable")?;
                tokio::task::spawn_blocking(move || {
                    let _lease = lease;
                    let runtime = product_feedback_config::build(&cfg, feedback)?;
                    if let Some(ref runtime) = runtime {
                        runtime.preflight()?;
                    }
                    Ok::<_, &'static str>(runtime)
                })
                .await
                .map_err(|_| "product feedback preflight unavailable")??
            };
            #[cfg(test)]
            let router = if let Some(factory) = config.test_model_factory.clone() {
                worker::start_with_test_factory(
                    worker_config.clone(), bridge.clone(), desktop.clone(), config.worker_cancelled.clone(),
                    availability, worker_lease.clone(), config.worker_tasks.clone(), webhook_key.clone(), move |binding, cancelled| factory(binding, cancelled),
                ).await?
            } else if config.scripted_worker {
                worker::start_scripted(
                    worker_config.clone(),
                    bridge.clone(),
                    desktop.clone(),
                    config.worker_cancelled.clone(),
                    availability,
                    worker_lease.clone(),
                    config.worker_tasks.clone(),
                    webhook_key.clone(),
                )
                .await?
            } else {
                worker::start(
                    worker_config.clone(),
                    bridge.clone(),
                    desktop.clone(),
                    config.worker_cancelled.clone(),
                    availability,
                    worker_lease.clone(),
                    config.worker_tasks.clone(),
                    webhook_key.clone(),
                )
                .await?
            };
            #[cfg(not(test))]
            let router = worker::start(
                worker_config.clone(),
                bridge.clone(),
                desktop.clone(),
                config.worker_cancelled.clone(),
                availability,
                worker_lease.clone(),
                config.worker_tasks.clone(),
                webhook_key.clone(),
            )
            .await?;
            let surface = if worker_config.enabled {
                let direct = superagent_surface::HostDirectStore::new(
                    bridge.clone(),
                    worker_config.clone(),
                    configured.clone(),
                )?;
                pharos_server_http::superagent_surface::superagent_surface_router(
                    bridge.clone(),
                    configured,
                    direct,
                    HashSet::from([config.origin.clone()]),
                )
            } else {
                Router::new()
            };
            let feedback = if worker_config.enabled && !worker_config.feedback_bindings.is_empty() {
                feedback_runtime::start(
                    &root,
                    feedback_runtime::FeedbackRuntime {
                        entries: worker_config.feedback_bindings.clone(),
                        bridge: bridge.clone(),
                    },
                    config.worker_cancelled.clone(),
                    worker_config.poll_seconds,
                    worker_lease
                        .clone()
                        .ok_or("configured worker lock unavailable")?,
                    HashSet::from([config.origin.clone()]),
                    config.worker_tasks.clone(),
                    #[cfg(test)]
                    config.test_feedback_publisher.clone(),
                    #[cfg(test)]
                    config.test_feedback_pass_gate.clone(),
                    #[cfg(test)]
                    config.test_feedback_preflight_gate.clone(),
                    #[cfg(test)]
                    config.test_feedback_recovery_gate.clone(),
                    #[cfg(test)]
                    config.test_feedback_busy_observer.clone(),
                )
                .await?
            } else {
                Router::new()
            };
            let evidence = if let Some(runtime) = product_runtime.as_ref() {
                pharos_server_http::product_feedback_evidence::product_feedback_evidence_router(
                    bridge.clone(), HashSet::from([config.origin.clone()]),
                    Arc::new(product_feedback_runtime::HostEvidenceIssuer { runtime: runtime.clone(), bridge: bridge.clone() }),
                )
            } else { Router::new() };
            if let Some(runtime) = product_runtime {
                let started = product_feedback_runtime::start(
                    runtime,
                    config.worker_cancelled.clone(),
                    worker_lease
                        .clone()
                        .ok_or("configured worker lock unavailable")?,
                )
                .await;
                let task = match started {
                    Ok(task) => task,
                    Err(error) => {
                        config
                            .worker_cancelled
                            .store(true, std::sync::atomic::Ordering::Release);
                        return Err(error.into());
                    }
                };
                let mut slot = config.product_feedback_task.lock().unwrap_or_else(|e| e.into_inner());
                *slot = task;
            }
            (router, surface.merge(feedback).merge(evidence))
        }
        None => (disabled_webhooks(), Router::new()),
    };
    let static_files =
        ServeDir::new(&web_root).fallback(ServeFile::new(web_root.join("index.html")));
    let ready_root = root.clone();
    let app = Router::new()
        .nest(
            "/auth",
            auth.clone()
                .axum_router()
                .layer(middleware::from_fn(block_native_invitation)),
        )
        .with_state(auth)
        .merge(server_identity_router(bridge.clone()))
        .merge(tenant_provision::router(
            bridge.clone(),
            config.origin.clone(),
        ))
        .merge(tenant_projects_router(
            Arc::new(ProjectTenantBridge(bridge.clone())),
            HashSet::from([config.origin.clone()]),
        ))
        .merge(pharos_server_http::agents::agent_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
        ))
        .merge(pharos_server_http::directory::directory_router(
            bridge.clone(),
            nodes.clone(),
            node_streams.clone(),
            HashSet::from([config.origin.clone()]),
        ))
        .merge(pharos_server_http::collaboration::collaboration_router(
            bridge.clone(),
            nodes.clone(),
            HashSet::from([config.origin.clone()]),
            host_lease.clone(),
            local_authority,
        ))
        .merge(pharos_server_http::channel_stream::channel_stream_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
        ))
        .merge(pharos_server_http::files_memory::files_memory_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
            files_config()?,
        ))
        .merge(pharos_server_http::connections_manage::connections_manage_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
            webhook_key.clone(),
        ))
        .merge(pharos_server_http::webhooks_manage::webhooks_manage_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
            config.origin.clone(),
            webhook_key,
        ))
        .merge(pharos_server_http::model_keys_manage::model_keys_manage_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
            model_key,
            plan_limits,
            model_providers,
        ))
        .merge(pharos_server_http::human_requests::human_requests_router(
            bridge.clone(),
            HashSet::from([config.origin.clone()]),
        ))
        .merge(if let Some((_, _, relay, service)) = &native_human {
            pharos_server_http::native_human::router_with_coordinator(
                bridge.clone(),
                nodes.clone(),
                HashSet::from([config.origin.clone()]),
                relay.clone(),
                Some(service.clone()),
                config.native_human_ephemeral_enabled,
            )
        } else {
            Router::new()
        })
        .merge(if config.guest_channels_enabled {
            pharos_server_http::guest_channel::guest_channel_router(
                bridge.clone(),
                HashSet::from([config.origin.clone()]),
            )
        } else {
            Router::new()
        })
        .merge(pharos_server_http::nodes::nodes_router_with_connections(
            bridge.clone(),
            nodes.clone(),
            config.origin.clone(),
            HashSet::from([config.origin.clone()]),
            node_connections.clone(),
            node_streams.clone(),
        ))
        .merge(pharos_server_http::node_stream::node_stream_router_with_operations(
            bridge,
            nodes,
            node_streams,
            node_connections,
            HashSet::from([config.origin.clone()]),
            Some(owner_operations),
        ))
        .merge({
            #[cfg(feature = "worker")]
            {
                worker_router.merge(surface_router)
            }
            #[cfg(not(feature = "worker"))]
            {
                disabled_webhooks()
            }
        })
        .merge(invitation_router.unwrap_or_default())
        .merge(pharos_server_http::openapi_docs::openapi_docs_router())
        .route(
            "/health",
            get(|| async { ([(header::CACHE_CONTROL, "no-store")], "ok") }),
        )
        .route(
            "/ready",
            get(move || async move {
                let ok = async {
                    let handles = open_ready(&ready_root).await.ok()?;
                    let org = handles.status.organization_id.as_deref()?;
                    let tenant =
                        pharos_server::TenantId::parse(handles.status.tenant_id.as_deref()?)
                            .ok()?;
                    let runtime = handles.tenants.validate_mapping(org, &tenant).ok()?;
                    runtime.projects().ok()?;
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
            }),
        )
        .route("/api", any(not_found))
        .route("/api/{*path}", any(not_found))
        .fallback_service(static_files)
        .layer(axum::Extension(host_lease))
        .layer(axum::Extension(Arc::new(DiscoveryLifetime(
            config.discovery_stop.clone(),
        ))))
        .layer(axum::Extension(Arc::new(NativeHumanLifetime(
            config.native_human_stop.clone(),
        ))))
        .layer(middleware::from_fn_with_state(
            Arc::new(config.authority),
            require_public_host,
        ));
    if let Some((discovery_lease, discovery_host_lease, discovery_tenants)) = discovery {
        let mut slot = config.discovery_task.lock().map_err(|_| "discovery task lock poisoned")?;
        let task = pharos_server::guest_discovery::start_discovery_service(
            pharos_server::guest_discovery::LocalDiscoveryTransport {
                tenants: discovery_tenants,
            },
            config.discovery_stop,
            discovery_lease,
            discovery_host_lease,
            config.discovery_health,
        );
        *slot = Some(task);
    }
    if let Some((lease, tenants, relay, service)) = native_human {
        let mut tasks = config
            .native_human_tasks
            .lock()
            .map_err(|_| "native human task lock poisoned")?;
        tasks.push(native_human_scheduler::start(
            tenants,
            config.native_human_stop.clone(),
            lease,
            config.native_human_health.clone(),
        ));
        tasks.push(native_human_scheduler::start_relay(
            relay,
            config.native_human_stop.clone(),
            config.native_human_health.clone(),
        ));
        tasks.push(native_human_scheduler::start_secret(service, config.native_human_stop, config.native_human_health));
    }
    #[cfg(test)]
    if let Some(gate) = startup_gate {
        gate.entered.notify_one(); gate.release.notified().await;
        if gate.panic_after_release { panic!("synthetic startup panic"); }
    }
    Ok(app)
}
fn disabled_webhooks() -> Router {
    Router::new().route("/webhooks/{provider}/{subscriptionId}", any(not_found))
}
fn files_config() -> Result<pharos_server::files_memory::FilesConfig, Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Read;
    let mut key = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut key)?;
    Ok(pharos_server::files_memory::FilesConfig::new(key))
}
async fn block_native_invitation(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let path = path.strip_prefix("/auth").unwrap_or(path);
    if request.method() == axum::http::Method::POST
        && matches!(
            path,
            "/organization/invite-member"
                | "/organization/accept-invitation"
                | "/organization/cancel-invitation"
                | "/organization/reject-invitation"
        )
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    next.run(request).await
}
async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}
async fn require_public_host(
    State(authority): State<Arc<String>>,
    request: Request,
    next: Next,
) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    match (hosts.next(), hosts.next()) {
        (Some(value), None) if value.to_str().ok() == Some(authority.as_str()) => {
            next.run(request).await
        }
        _ => (StatusCode::BAD_REQUEST, "Invalid Host").into_response(),
    }
}

#[cfg(test)]
mod local_origin_tests {
    use super::*;
    #[tokio::test]
    async fn serve_mode_wrong_host_remains_400() {
        use tower::ServiceExt;
        let config=HostConfig::new("https://node.example.test").unwrap();
        let app=Router::new().route("/",get(||async {StatusCode::NO_CONTENT}))
            .layer(middleware::from_fn_with_state(Arc::new(config.authority),require_public_host));
        for (host,expected) in [("127.0.0.1:12345",StatusCode::BAD_REQUEST),("wrong.example.test",StatusCode::BAD_REQUEST),("node.example.test",StatusCode::NO_CONTENT)] {
            let response=app.clone().oneshot(axum::http::Request::builder().uri("/").header("host",host).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(),expected);
        }
    }
    #[test]
    fn local_mode_rejects_noncanonical_origins_and_listeners() {
        for value in [
            "http://localhost:8080",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            assert!(HostConfig::local_loopback(value).is_ok(), "{value}");
            assert!(HostConfig::new(value).is_err());
        }
        for value in [
            "http://localhost",
            "http://localhost:0",
            "http://localhost:08080",
            "http://LOCALHOST:8080",
            "http://localhost:8080/",
            "http://localhost:8080?x=1",
            "http://user@localhost:8080",
            "http://127.0.0.2:8080",
            "http://192.168.1.2:8080",
            "https://localhost:8080",
        ] {
            assert!(HostConfig::local_loopback(value).is_err(), "{value}");
        }
        let c = HostConfig::local_loopback("http://127.0.0.1:8080").unwrap();
        assert!(c.matches_local_listener("127.0.0.1:8080".parse().unwrap()));
        for addr in [
            "127.0.0.1:8081",
            "127.0.0.2:8080",
            "0.0.0.0:8080",
            "[::1]:8080",
        ] {
            assert!(!c.matches_local_listener(addr.parse().unwrap()), "{addr}");
        }
        let localhost = HostConfig::local_loopback("http://localhost:8080").unwrap();
        assert!(localhost.matches_local_listener("127.0.0.1:8080".parse().unwrap()));
        assert!(localhost.matches_local_listener("[::1]:8080".parse().unwrap()));
        assert!(!localhost.matches_local_listener("127.0.0.2:8080".parse().unwrap()));
    }
}

#[cfg(all(test, feature = "worker"))]
mod lifecycle_cleanup_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn returned_startup_error_cancels_and_awaits_all_registered_tasks() {
        let mut config = HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
        config.guest_channels_enabled = true;
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = completed.clone();
        config.worker_tasks.lock().unwrap().push(tokio::spawn(async { panic!("synthetic failure"); }));
        config.worker_tasks.lock().unwrap().push(tokio::spawn(async move { let _ = gate.await; done.store(true, Ordering::Release); }));
        let check = config.clone();
        let handle = tokio::spawn(async move { router(PathBuf::from("relative"), PathBuf::from("relative"), String::new(), config).await });
        for _ in 0..100 {
            if check.worker_cancelled.load(Ordering::Acquire) { break; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(check.worker_cancelled.load(Ordering::Acquire));
        assert!(!handle.is_finished(), "startup returned before gated task completed");
        release.send(()).unwrap();
        assert!(handle.await.unwrap().is_err());
        assert!(completed.load(Ordering::Acquire));
        assert!(check.worker_tasks.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod lifecycle_claim_tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cloned_config_is_claimed_once_even_if_first_attempt_fails() {
        let config = HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let launch = |config: HostConfig, barrier: Arc<tokio::sync::Barrier>| tokio::spawn(async move {
            barrier.wait().await;
            router(PathBuf::from("relative"), PathBuf::from("relative"), String::new(), config).await.err().unwrap().to_string()
        });
        let first = launch(config.clone(), barrier.clone());
        let second = launch(config.clone(), barrier);
        let errors = [first.await.unwrap(), second.await.unwrap()];
        assert_eq!(errors.iter().filter(|e| e.as_str() == "HostConfig lifecycle already claimed").count(), 1);
        assert_eq!(errors.iter().filter(|e| e.contains("absolute existing root")).count(), 1);
        let again = router(PathBuf::from("relative"), PathBuf::from("relative"), String::new(), config).await;
        assert!(matches!(again, Err(ref e) if e.to_string() == "HostConfig lifecycle already claimed"));
    }
}
