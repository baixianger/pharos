//! Host inventory, agent presence probes (60s TTL), directory browser, and
//! Git worktree discovery routes (REPORT §11.3–11.7, P8/P9).
//!
//! Security & honesty boundaries:
//! - Never read, log, or transmit raw credential/token contents; login checks
//!   are strict `stat`-only existence checks or env-var presence checks.
//! - Directory browsing stays 1-level, rejects relative paths and `..`
//!   traversal with `400 invalidRequest`, and caps responses at `MAX_FS_ENTRIES`.
//! - `mkdir` creates a single child directory (`create_dir`, non-recursive) and
//!   answers `409 directoryExists` when the target already exists.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use pharos_api::{
    AdapterKind, AgentPresence, DirectoryEntry, DirectoryListing, GitWorktree, HostDescriptor,
    MachineObservation, MachineProjectsSnapshot, MachineProviderUsage, MachineSessionsResponse,
    MachineSystemMetrics, MachineUsageSnapshot, OwnerMachineSessionsPage, PharosApiError,
};
use pharos_session::{ArchivedFilter, DiscoveredSessionRecord, LifecycleStore};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::{ApiError, ApiResult};
use crate::machine_discovery::{
    DiscoveryScanResult, build_machine_usage, merge_machine_sessions, merge_owner_machine_sessions,
    sample_local_system_metrics, scan_local_sessions,
};
use crate::state::AppState;

/// Default TTL for cached per-host agent presence probes (P8).
pub const AGENT_CACHE_TTL: Duration = Duration::from_secs(60);
// Refresh before the API labels a sample stale after 60 seconds.
const SYSTEM_METRICS_CACHE_TTL: Duration = Duration::from_secs(45);
/// Hard cap for one single-level directory listing response (P9).
pub const MAX_FS_ENTRIES: usize = 1_000;
/// Process-local routing alias; production descriptors use the mesh device ID.
pub const LOCAL_HOST_ID: &str = "local";

#[derive(Debug, Clone)]
struct CachedPresence {
    probed_at: Instant,
    agents: Vec<AgentPresence>,
}

#[derive(Clone)]
struct CachedMetrics {
    collected_at: Instant,
    metrics: MachineSystemMetrics,
}

/// Thread-safe registry of known hosts, cached agent presence snapshots,
/// incremental session discovery, and per-machine usage computation.
pub struct HostRegistry {
    local_host_id: String,
    hosts: RwLock<HashMap<String, HostDescriptor>>,
    cache: RwLock<HashMap<String, CachedPresence>>,
    overrides: RwLock<HashMap<String, Vec<AgentPresence>>>,
    usage_overrides: RwLock<HashMap<String, Vec<MachineProviderUsage>>>,
    system_metrics_cache: RwLock<HashMap<String, CachedMetrics>>,
    system_metrics_sample_lock: tokio::sync::Mutex<()>,
    usage_inventory_cache: RwLock<Option<(Instant, DiscoveryScanResult)>>,
    discovery_root: RwLock<Option<PathBuf>>,
    lifecycle: Arc<LifecycleStore>,
    magpie: Option<Arc<crate::magpie::MagpieQuotaClient>>,
    magpie_sessions: Option<Arc<crate::magpie_sessions::MagpieSessionReader>>,
    native_discovery_expected: bool,
    remote_observations: RwLock<Option<Arc<crate::machine_remote::MachineObservationHub>>>,
    owner_inventory_snapshots: Mutex<HashMap<String, OwnerInventorySnapshot>>,
}

#[derive(Clone)]
struct OwnerInventorySnapshot {
    host_id: String,
    archived: String,
    page_size: usize,
    expires_at: Instant,
    as_of: String,
    inventory: MachineSessionsResponse,
}

impl std::fmt::Debug for HostRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRegistry").finish_non_exhaustive()
    }
}

impl Default for HostRegistry {
    fn default() -> Self {
        Self::with_local_host()
    }
}

impl HostRegistry {
    /// Construct a registry seeded with the current machine as `"local"`.
    pub fn with_local_host() -> Self {
        let mut hosts = HashMap::new();
        let hostname = detect_hostname();
        let display_name = hostname.clone().unwrap_or_else(default_local_display_name);
        hosts.insert(
            LOCAL_HOST_ID.to_string(),
            HostDescriptor {
                host_id: LOCAL_HOST_ID.to_string(),
                display_name,
                hostname,
                platform: Some(std::env::consts::OS.to_string()),
                arch: Some(std::env::consts::ARCH.to_string()),
                roles: vec!["local".to_string(), "workbench".to_string()],
                reachable: true,
                last_seen_at: Some(rfc3339_now()),
                is_this_host: true,
                agents: Vec::new(),
            },
        );
        Self {
            local_host_id: LOCAL_HOST_ID.into(),
            hosts: RwLock::new(hosts),
            cache: RwLock::new(HashMap::new()),
            overrides: RwLock::new(HashMap::new()),
            usage_overrides: RwLock::new(HashMap::new()),
            system_metrics_cache: RwLock::new(HashMap::new()),
            system_metrics_sample_lock: tokio::sync::Mutex::new(()),
            usage_inventory_cache: RwLock::new(None),
            discovery_root: RwLock::new(None),
            lifecycle: Arc::new(
                LifecycleStore::open_in_memory().expect("in-memory lifecycle store"),
            ),
            magpie: None,
            magpie_sessions: None,
            native_discovery_expected: false,
            remote_observations: RwLock::new(None),
            owner_inventory_snapshots: Mutex::new(HashMap::new()),
        }
    }

    /// Construct only the local host view using the caller's resolved identity
    /// and the same lifecycle store as the Node Session service. Identity
    /// resolution and transport authentication remain the caller's responsibility.
    pub fn for_node(
        identity: &pharos_mesh::MeshNodeIdentity,
        lifecycle: Arc<LifecycleStore>,
    ) -> Result<Self, ApiError> {
        if identity.device_id.trim().is_empty()
            || identity.device_id.chars().any(char::is_control)
            || identity.device_id == LOCAL_HOST_ID
        {
            return Err(ApiError::invalid_request("invalid Node device identity"));
        }
        let hostname = detect_hostname();
        let display_name = node_display_name(
            &identity.display_name,
            &identity.device_id,
            hostname.as_deref(),
        );
        let local = HostDescriptor {
            host_id: identity.device_id.clone(),
            display_name: display_name.to_owned(),
            hostname,
            platform: Some(std::env::consts::OS.to_string()),
            arch: Some(std::env::consts::ARCH.to_string()),
            roles: identity.roles.clone(),
            reachable: true,
            last_seen_at: Some(rfc3339_now()),
            is_this_host: true,
            agents: Vec::new(),
        };
        Ok(Self {
            local_host_id: identity.device_id.clone(),
            hosts: RwLock::new(HashMap::from([(identity.device_id.clone(), local)])),
            cache: RwLock::new(HashMap::new()),
            overrides: RwLock::new(HashMap::new()),
            usage_overrides: RwLock::new(HashMap::new()),
            system_metrics_cache: RwLock::new(HashMap::new()),
            system_metrics_sample_lock: tokio::sync::Mutex::new(()),
            usage_inventory_cache: RwLock::new(None),
            discovery_root: RwLock::new(None),
            lifecycle,
            magpie: None,
            magpie_sessions: None,
            native_discovery_expected: true,
            remote_observations: RwLock::new(None),
            owner_inventory_snapshots: Mutex::new(HashMap::new()),
        })
    }

    /// Open the existing mesh owner and paired-peer inventory. Registration
    /// alone never proves peer reachability; transport must establish that.
    pub fn open(mesh_dir: &Path) -> Result<Self, ApiError> {
        let name = detect_hostname().unwrap_or_else(default_local_display_name);
        let identity = pharos_mesh::load_or_init_node(mesh_dir, &name)
            .map_err(|error| ApiError::backend_error(format!("open machine identity: {error}")))?;
        let peers = pharos_mesh::load_peers(mesh_dir)
            .map_err(|error| ApiError::backend_error(format!("open machine peers: {error}")))?;
        let mut registry = Self::with_local_host();
        let mut local = registry.get_host(LOCAL_HOST_ID)?;
        local.host_id = identity.device_id.clone();
        local.display_name = node_display_name(
            &identity.display_name,
            &identity.device_id,
            local.hostname.as_deref(),
        )
        .to_owned();
        local.roles = identity.roles;
        let mut hosts = HashMap::new();
        hosts.insert(local.host_id.clone(), local);
        for peer in peers {
            if peer.device_id.trim().is_empty()
                || peer.device_id == LOCAL_HOST_ID
                || hosts.contains_key(&peer.device_id)
                || peer.endpoint_id.trim().is_empty()
            {
                return Err(ApiError::backend_error(
                    "invalid or duplicate paired machine",
                ));
            }
            hosts.insert(
                peer.device_id.clone(),
                HostDescriptor {
                    host_id: peer.device_id,
                    display_name: peer.display_name,
                    hostname: None,
                    platform: None,
                    arch: None,
                    roles: peer.roles,
                    reachable: false,
                    last_seen_at: None,
                    is_this_host: false,
                    agents: Vec::new(),
                },
            );
        }
        registry.local_host_id = identity.device_id;
        registry.hosts = RwLock::new(hosts);
        registry.native_discovery_expected = true;
        registry.with_native_readers(mesh_dir.parent().unwrap_or(mesh_dir))
    }

    /// Install the same native readers for split Node and legacy combined hosts.
    /// Profiles are private to this Node's data root; credentials stay native.
    pub(crate) fn with_native_readers(mut self, root: &Path) -> Result<Self, ApiError> {
        self.magpie = crate::magpie::MagpieQuotaClient::from_env(root.join("magpie-quota-reader"))?
            .map(Arc::new);
        self.magpie_sessions = crate::magpie_sessions::MagpieSessionReader::from_env(
            root.join("magpie-session-reader"),
        )
        .map_err(ApiError::invalid_request)?
        .map(Arc::new);
        Ok(self)
    }

    /// Configure this owner's local Magpie gateway without changing vendor or
    /// Magpie settings. Remote requests cannot use this reader.
    pub fn with_magpie(mut self, client: crate::magpie::MagpieQuotaClient) -> Self {
        self.magpie = Some(Arc::new(client));
        self
    }

    pub fn with_magpie_sessions(
        mut self,
        reader: crate::magpie_sessions::MagpieSessionReader,
    ) -> Self {
        self.magpie_sessions = Some(Arc::new(reader));
        self.native_discovery_expected = true;
        self
    }

    /// Install one process-owned remote reader after the mesh endpoint starts.
    /// Startup-only installation; online updates use publish_mesh_directory
    /// under the controller's suspended remote authority.
    pub fn set_remote_observations(
        &self,
        hub: Arc<crate::machine_remote::MachineObservationHub>,
    ) -> ApiResult<()> {
        let mut current = self
            .remote_observations
            .write()
            .map_err(|_| ApiError::backend_error("machine reader lock poisoned"))?;
        if current.is_some() {
            return Err(ApiError::invalid_request(
                "machine reader already installed",
            ));
        }
        *current = Some(hub);
        Ok(())
    }

    /// Publish descriptors and their observation reader while the owning
    /// controller has disabled remote authority. Never replace the local ID.
    pub(crate) fn publish_mesh_directory(
        &self,
        identity: &pharos_mesh::MeshNodeIdentity,
        peers: &[pharos_mesh::MeshPeerRecord],
        hub: Arc<crate::machine_remote::MachineObservationHub>,
    ) -> ApiResult<()> {
        if identity.device_id != self.local_host_id {
            return Err(ApiError::invalid_request(
                "machine directory cannot replace local identity",
            ));
        }
        let mut local = self.get_host(LOCAL_HOST_ID)?;
        local.display_name = node_display_name(
            &identity.display_name,
            &identity.device_id,
            local.hostname.as_deref(),
        )
        .to_owned();
        local.roles = identity.roles.clone();
        let mut next = HashMap::new();
        next.insert(local.host_id.clone(), local);
        for peer in peers {
            if peer.device_id.is_empty()
                || peer.device_id == LOCAL_HOST_ID
                || next.contains_key(&peer.device_id)
            {
                return Err(ApiError::invalid_request(
                    "invalid paired machine directory",
                ));
            }
            next.insert(
                peer.device_id.clone(),
                HostDescriptor {
                    host_id: peer.device_id.clone(),
                    display_name: peer.display_name.clone(),
                    hostname: None,
                    platform: None,
                    arch: None,
                    roles: peer.roles.clone(),
                    reachable: false,
                    last_seen_at: None,
                    is_this_host: false,
                    agents: vec![],
                },
            );
        }
        let mut hosts = self
            .hosts
            .write()
            .map_err(|_| ApiError::backend_error("host registry lock poisoned"))?;
        let mut observations = self
            .remote_observations
            .write()
            .map_err(|_| ApiError::backend_error("machine reader lock poisoned"))?;
        *hosts = next;
        *observations = Some(hub);
        Ok(())
    }

    fn remote_observations(&self) -> Option<Arc<crate::machine_remote::MachineObservationHub>> {
        self.remote_observations.read().ok()?.clone()
    }

    fn observed_host(&self, mut host: HostDescriptor) -> HostDescriptor {
        if !host.is_this_host
            && let Some(hub) = self.remote_observations()
        {
            let contact = hub.contact(&host.host_id);
            host.reachable = contact.as_ref().is_some_and(|c| c.0);
            host.last_seen_at = contact.and_then(|c| c.1);
        }
        host
    }

    /// Share the durable `LifecycleStore` so `discovered_sessions` and delete
    /// tombstones persist across restarts.
    pub fn with_lifecycle_store(mut self, lifecycle: Arc<LifecycleStore>) -> Self {
        self.lifecycle = lifecycle;
        self
    }

    /// Pin an explicit home/root directory for session discovery (isolated tests).
    pub fn set_discovery_root(&self, root: impl Into<PathBuf>) {
        if let Ok(mut guard) = self.discovery_root.write() {
            *guard = Some(root.into());
        }
        if let Ok(mut cache) = self.usage_inventory_cache.write() {
            *cache = None;
        }
    }

    /// Override computed per-machine platform usage (deterministic tests).
    pub fn set_usage_override(&self, host_id: &str, providers: Vec<MachineProviderUsage>) {
        let host_id = self.canonical_host_id(host_id);
        if let Ok(mut guard) = self.usage_overrides.write() {
            guard.insert(host_id.to_owned(), providers);
        }
    }

    pub fn lifecycle(&self) -> &Arc<LifecycleStore> {
        &self.lifecycle
    }

    pub fn discovery_root_path(&self) -> Option<PathBuf> {
        self.discovery_root.read().ok().and_then(|g| g.clone())
    }

    /// Scan local vendor session stores incrementally for `machine_id`.
    pub fn discover_local_sessions(&self, _machine_id: &str) -> DiscoveryScanResult {
        let custom_root = self.discovery_root_path();
        // This database's local discovery namespace is stable across enrollment.
        // Public owner IDs are assigned when merging; rewriting opaque Session
        // IDs here would disconnect archive/delete tombstones and bindings.
        let mut failure_reason = "magpie_session_reader_not_installed".to_owned();
        if custom_root.is_none()
            && let Some(reader) = &self.magpie_sessions
        {
            let magpie = reader.scan(&self.lifecycle);
            let unavailable = magpie
                .observation
                .as_ref()
                .is_some_and(|observation| observation.status == "unavailable");
            // Magpie owns the happy path; when it cannot produce a live scan,
            // fall back to the bounded on-disk reader so Cursor/Codex/etc. still
            // surface instead of only retained cache rows.
            if !unavailable {
                return magpie;
            }
            failure_reason = magpie
                .observation
                .and_then(|o| o.reason)
                .unwrap_or_else(|| "magpie_session_reader_failed".into());
        }
        let mut scan = scan_local_sessions(LOCAL_HOST_ID, custom_root.as_deref(), &self.lifecycle);
        if custom_root.is_none() && self.native_discovery_expected {
            scan.stale_providers.extend(
                crate::magpie_sessions::PROVIDERS
                    .iter()
                    .map(|s| s.to_string()),
            );
            scan.stale_providers.sort();
            scan.stale_providers.dedup();
            scan.observation = Some(pharos_api::MachineObservation {
                status: "partial".into(),
                source: "legacy_bounded_session_scan".into(),
                sampled_at: Some(rfc3339_now()),
                reason: Some(failure_reason),
            });
        }
        scan
    }

    /// List already-cached discovered sessions for `machine_id` (tombstone-filtered).
    pub fn list_cached_discovered(&self, machine_id: &str) -> Vec<DiscoveredSessionRecord> {
        let machine_id = if machine_id == self.local_host_id {
            LOCAL_HOST_ID
        } else {
            machine_id
        };
        self.lifecycle
            .list_discovered_sessions(Some(machine_id))
            .unwrap_or_default()
    }

    /// Insert or replace a host descriptor (e.g. remote peers or test fixtures).
    pub fn upsert_host(&self, descriptor: HostDescriptor) {
        if let Ok(mut guard) = self.hosts.write() {
            guard.insert(descriptor.host_id.clone(), descriptor);
        }
    }

    /// Override probed agent presence for a host (deterministic tests).
    pub fn set_agent_override(&self, host_id: &str, agents: Vec<AgentPresence>) {
        let host_id = self.canonical_host_id(host_id);
        if let Ok(mut guard) = self.overrides.write() {
            guard.insert(host_id.to_owned(), agents);
        }
        if let Ok(mut cache) = self.cache.write() {
            cache.remove(host_id);
        }
    }

    /// List all registered hosts (local host first, then sorted by `host_id`).
    pub fn list_hosts(&self) -> Vec<HostDescriptor> {
        let mut list: Vec<HostDescriptor> = self
            .hosts
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| {
            b.is_this_host
                .cmp(&a.is_this_host)
                .then_with(|| a.host_id.cmp(&b.host_id))
        });
        for host in &mut list {
            *host = self.observed_host(host.clone());
        }
        list
    }

    /// Look up one registered host descriptor by id.
    pub fn get_host(&self, host_id: &str) -> Result<HostDescriptor, ApiError> {
        let host_id = self.canonical_host_id(host_id);
        let host = self
            .hosts
            .read()
            .map_err(|_| ApiError::backend_error("host registry lock poisoned"))?
            .get(host_id)
            .cloned()
            .ok_or_else(|| ApiError::host_not_found(host_id))?;
        Ok(self.observed_host(host))
    }

    fn canonical_host_id<'a>(&'a self, host_id: &'a str) -> &'a str {
        if host_id == LOCAL_HOST_ID {
            &self.local_host_id
        } else {
            host_id
        }
    }

    /// Inspect or probe agent presence on `host_id` (60s TTL unless `refresh`).
    pub fn host_agents(
        &self,
        host_id: &str,
        refresh: bool,
    ) -> Result<Vec<AgentPresence>, ApiError> {
        let descriptor = self.get_host(host_id)?;
        let host_id = descriptor.host_id.as_str();
        if !descriptor.reachable {
            return Err(ApiError::host_unreachable(
                host_id,
                format!("host `{host_id}` is unreachable"),
            ));
        }
        if let Ok(overrides) = self.overrides.read()
            && let Some(agents) = overrides.get(host_id)
        {
            return Ok(agents.clone());
        }
        if !refresh
            && let Ok(cache) = self.cache.read()
            && let Some(entry) = cache.get(host_id)
            && entry.probed_at.elapsed() < AGENT_CACHE_TTL
        {
            return Ok(entry.agents.clone());
        }
        let agents = if descriptor.is_this_host {
            probe_local_agents()
        } else if !descriptor.agents.is_empty() {
            descriptor.agents
        } else {
            return Err(ApiError::host_unreachable(
                host_id,
                format!("remote agent probe is unavailable for host `{host_id}`"),
            ));
        };
        if let Ok(mut cache) = self.cache.write() {
            cache.insert(
                host_id.to_owned(),
                CachedPresence {
                    probed_at: Instant::now(),
                    agents: agents.clone(),
                },
            );
        }
        Ok(agents)
    }

    fn require_local_host(&self, host_id: &str) -> Result<HostDescriptor, ApiError> {
        let descriptor = self.get_host(host_id)?;
        if !descriptor.reachable {
            return Err(ApiError::host_unreachable(
                host_id,
                format!("host `{host_id}` is unreachable"),
            ));
        }
        if !descriptor.is_this_host {
            return Err(ApiError::host_unreachable(
                host_id,
                format!("remote filesystem browsing for `{host_id}` is not connected"),
            ));
        }
        Ok(descriptor)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsQuery {
    #[serde(default)]
    pub refresh: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsListQuery {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub include_hidden: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MkdirRequest {
    pub parent_path: String,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesQuery {
    #[serde(default)]
    pub repo_path: Option<String>,
}

pub async fn list_hosts(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let hosts = state.hosts.list_hosts();
    Ok(Json(json!({ "hosts": hosts })))
}

pub async fn get_host(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
) -> ApiResult<Json<HostDescriptor>> {
    Ok(Json(state.hosts.get_host(&host_id)?))
}

pub async fn list_host_agents(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Query(query): Query<AgentsQuery>,
) -> ApiResult<Json<Value>> {
    let refresh = matches!(
        query.refresh.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    let agents = tokio::task::spawn_blocking(move || state.hosts.host_agents(&host_id, refresh))
        .await
        .map_err(|error| {
            ApiError::backend_error(format!("agent probe worker panicked: {error}"))
        })??;
    Ok(Json(json!({ "agents": agents })))
}

pub async fn list_host_fs(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Query(query): Query<FsListQuery>,
) -> ApiResult<Json<DirectoryListing>> {
    state.hosts.require_local_host(&host_id)?;
    let include_hidden = matches!(
        query.include_hidden.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    let listing = tokio::task::spawn_blocking(move || {
        browse_local_directory(query.path.as_deref(), include_hidden)
    })
    .await
    .map_err(|error| ApiError::backend_error(format!("fs worker panicked: {error}")))??;
    Ok(Json(listing))
}

pub async fn mkdir_host_fs(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Json(body): Json<MkdirRequest>,
) -> ApiResult<Json<Value>> {
    state.hosts.require_local_host(&host_id)?;
    let entry = tokio::task::spawn_blocking(move || {
        create_local_subdirectory(&body.parent_path, &body.name)
    })
    .await
    .map_err(|error| ApiError::backend_error(format!("mkdir worker panicked: {error}")))??;
    Ok(Json(json!({ "entry": entry })))
}

pub async fn list_host_worktrees(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Query(query): Query<WorktreesQuery>,
) -> ApiResult<Json<Value>> {
    state.hosts.require_local_host(&host_id)?;
    let repo_path = query.repo_path.unwrap_or_default();
    let repo = resolve_existing_directory(&repo_path)?;
    let worktrees = tokio::task::spawn_blocking(move || list_git_worktrees(&repo))
        .await
        .map_err(|error| ApiError::backend_error(format!("worktree worker panicked: {error}")))??;
    Ok(Json(json!({ "worktrees": worktrees })))
}

/// The two services used by machine reads, separate from chat/UI state. The
/// mesh callee keeps only a weak registry reference to avoid an ownership cycle.
pub(crate) struct MachineReadState {
    pub hosts: Arc<HostRegistry>,
    pub sessions: Arc<dyn crate::services::SessionService>,
}

impl From<&AppState> for MachineReadState {
    fn from(state: &AppState) -> Self {
        Self {
            hosts: state.hosts.clone(),
            sessions: state.sessions.clone(),
        }
    }
}

async fn resolve_machine_descriptor(
    state: &MachineReadState,
    host_id: &str,
) -> Result<(HostDescriptor, Vec<pharos_api::SessionSummary>), ApiError> {
    if let Ok(owner) = state.hosts.get_host(host_id) {
        let sessions = state
            .sessions
            .list_sessions_for_machine(&owner, ArchivedFilter::HideArchived)
            .await?;
        return Ok((owner, sessions));
    }
    let all_sessions = state
        .sessions
        .list_sessions_filtered(ArchivedFilter::HideArchived)
        .await?;

    let descriptor = match state.hosts.get_host(host_id) {
        Ok(host) => host,
        Err(err) => {
            if all_sessions.iter().any(|s| s.machine_id == host_id) {
                HostDescriptor {
                    host_id: host_id.to_string(),
                    display_name: host_id.to_string(),
                    hostname: None,
                    platform: None,
                    arch: None,
                    roles: vec!["session-host".to_string()],
                    reachable: false,
                    last_seen_at: None,
                    is_this_host: false,
                    agents: Vec::new(),
                }
            } else {
                return Err(err);
            }
        }
    };

    let machine_sessions: Vec<pharos_api::SessionSummary> = all_sessions
        .into_iter()
        .filter(|s| {
            s.machine_id == descriptor.host_id
                || (descriptor.is_this_host
                    && (s.machine_id == "local"
                        || descriptor.hostname.as_deref() == Some(s.machine_id.as_str())))
        })
        .collect();

    Ok((descriptor, machine_sessions))
}

async fn build_machine_sessions_internal(
    state: &MachineReadState,
    host_id: &str,
    descriptor: &HostDescriptor,
    live_sessions: Vec<pharos_api::SessionSummary>,
    owner_unbounded: bool,
    reuse_discovery: bool,
) -> ApiResult<(MachineSessionsResponse, HashMap<String, u64>)> {
    let discovery = if descriptor.is_this_host && descriptor.reachable {
        let cached = if reuse_discovery {
            state
                .hosts
                .usage_inventory_cache
                .read()
                .ok()
                .and_then(|cache| {
                    cache
                        .as_ref()
                        .filter(|(at, _)| at.elapsed() < Duration::from_secs(30))
                        .map(|(_, scan)| scan.clone())
                })
        } else {
            None
        };
        if let Some(scan) = cached {
            scan
        } else {
            let hosts = Arc::clone(&state.hosts);
            let machine_id = host_id.to_string();
            let scan =
                tokio::task::spawn_blocking(move || hosts.discover_local_sessions(&machine_id))
                    .await
                    .map_err(|error| {
                        ApiError::backend_error(format!(
                            "session discovery worker panicked: {error}"
                        ))
                    })?;
            if let Ok(mut cache) = state.hosts.usage_inventory_cache.write() {
                *cache = Some((Instant::now(), scan.clone()));
            }
            scan
        }
    } else {
        DiscoveryScanResult {
            records: state.hosts.list_cached_discovered(host_id),
            ..Default::default()
        }
    };

    let mut tokens_by_agent: HashMap<String, u64> = HashMap::new();
    for rec in &discovery.records {
        let key = match rec.agent.to_ascii_lowercase().as_str() {
            "cursor" | "cursor-acp" | "cursor-cli" => "cursor-acp".to_string(),
            "claude" | "claude-code" => "claude".to_string(),
            other => other.to_string(),
        };
        *tokens_by_agent.entry(key).or_insert(0) += rec.tokens_used;
    }

    let mut response = if owner_unbounded {
        merge_owner_machine_sessions(host_id, live_sessions, discovery)
    } else {
        merge_machine_sessions(host_id, live_sessions, discovery)
    };
    if !descriptor.is_this_host || !descriptor.reachable {
        response.inventory_stale = true;
        for session in &mut response.sessions {
            session.inventory_stale = Some(true);
        }
        response.observation = Some(pharos_api::MachineObservation {
            status: "unavailable".into(),
            source: "owning_host_transport_unavailable".into(),
            sampled_at: None,
            reason: Some(
                if descriptor.reachable {
                    "remote_owner_not_connected"
                } else {
                    "host_unreachable"
                }
                .into(),
            ),
        });
    }
    Ok((response, tokens_by_agent))
}

/// `GET /api/v1/machines/{hostId}/sessions` — merged live + discovered sessions (P10).
pub(crate) async fn list_machine_sessions(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Query(query): Query<OwnerInventoryQuery>,
) -> ApiResult<Json<Value>> {
    let state = MachineReadState::from(&state);
    if (query.archived.is_some() || query.limit.is_some() || query.cursor.is_some())
        && let Ok(owner) = state.hosts.get_host(&host_id)
        && owner.is_this_host
    {
        return serde_json::to_value(read_owner_inventory_page(state, owner, query).await?)
            .map(Json)
            .map_err(|error| ApiError::backend_error(error.to_string()));
    }
    serde_json::to_value(read_machine_sessions(state, &host_id).await?)
        .map(Json)
        .map_err(|error| ApiError::backend_error(error.to_string()))
}

pub(crate) async fn read_machine_sessions(
    state: MachineReadState,
    host_id: &str,
) -> ApiResult<MachineSessionsResponse> {
    if let Ok(owner) = state.hosts.get_host(host_id)
        && !owner.is_this_host
        && let Some(hub) = state.hosts.remote_observations()
    {
        return hub.sessions(&owner).await;
    }
    let (descriptor, live_sessions) = resolve_machine_descriptor(&state, host_id).await?;
    let host_id = descriptor.host_id.clone();
    let (response, _) =
        build_machine_sessions_internal(&state, &host_id, &descriptor, live_sessions, false, false)
            .await?;
    Ok(response)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerInventoryQuery {
    pub archived: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

async fn owner_inventory(
    state: &MachineReadState,
    owner: &HostDescriptor,
    archived: &str,
) -> ApiResult<MachineSessionsResponse> {
    let live = state
        .sessions
        .list_sessions_for_machine(owner, ArchivedFilter::IncludeArchived)
        .await?;
    let (mut inventory, _) =
        build_machine_sessions_internal(state, &owner.host_id, owner, live, true, false).await?;
    match archived {
        "hide" => inventory.sessions.retain(|session| !session.archived),
        "only" => inventory.sessions.retain(|session| session.archived),
        "include" => {}
        _ => {
            return Err(ApiError::invalid_request(
                "archived must be hide, include, or only",
            ));
        }
    }
    if inventory.sessions.len() > 20_000 {
        inventory.sessions.truncate(20_000);
        inventory.inventory_stale = true;
        if let Some(observation) = inventory.observation.as_mut() {
            if observation.status != "unavailable" {
                if observation.status == "available" || observation.reason.is_none() {
                    observation.reason = Some("owner_inventory_snapshot_limit".into());
                }
                observation.status = "partial".into();
            }
        }
    }
    Ok(inventory)
}

fn inventory_restart() -> ApiError {
    ApiError::Web {
        status: axum::http::StatusCode::CONFLICT,
        code: "inventorySnapshotExpired",
        message: "Inventory snapshot expired or is invalid; restart the listing".into(),
        field: None,
    }
}

/// Owner-only pages, tied to the current Node and a bounded, immutable snapshot.
pub(crate) async fn read_owner_inventory_page(
    state: MachineReadState,
    owner: HostDescriptor,
    query: OwnerInventoryQuery,
) -> ApiResult<OwnerMachineSessionsPage> {
    let archived = query.archived.as_deref().unwrap_or("include");
    if !matches!(archived, "hide" | "include" | "only") {
        return Err(ApiError::invalid_request("invalid archived filter"));
    }
    let limit = query.limit.unwrap_or(100);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::invalid_request("limit must be between 1 and 200"));
    }
    let now = Instant::now();
    let (id, offset, snapshot) = if let Some(cursor) = query.cursor {
        let (id, offset) = cursor.split_once(':').ok_or_else(inventory_restart)?;
        let offset = offset.parse::<usize>().map_err(|_| inventory_restart())?;
        let snapshot = {
            let mut snapshots = state
                .hosts
                .owner_inventory_snapshots
                .lock()
                .map_err(|_| ApiError::backend_error("inventory snapshot lock failed"))?;
            snapshots.retain(|_, snapshot| snapshot.expires_at > now);
            snapshots.get(id).cloned().ok_or_else(inventory_restart)?
        };
        if snapshot.host_id != owner.host_id
            || snapshot.archived != archived
            || snapshot.page_size != limit
            || offset == 0
            || offset >= snapshot.inventory.sessions.len()
            || offset % limit != 0
        {
            return Err(inventory_restart());
        }
        (id.to_owned(), offset, snapshot)
    } else {
        let inventory = owner_inventory(&state, &owner, archived).await?;
        let snapshot = OwnerInventorySnapshot {
            host_id: owner.host_id.clone(),
            archived: archived.to_owned(),
            page_size: limit,
            expires_at: Instant::now() + Duration::from_secs(60),
            as_of: rfc3339_now(),
            inventory,
        };
        let id = uuid::Uuid::new_v4().to_string();
        if snapshot.inventory.sessions.len() > limit {
            let mut snapshots = state
                .hosts
                .owner_inventory_snapshots
                .lock()
                .map_err(|_| ApiError::backend_error("inventory snapshot lock failed"))?;
            snapshots.retain(|_, snapshot| snapshot.expires_at > now);
            if snapshots.len() >= 4 {
                return Err(ApiError::Web {
                    status: axum::http::StatusCode::TOO_MANY_REQUESTS,
                    code: "inventorySnapshotCapacity",
                    message: "Too many inventory snapshots".into(),
                    field: None,
                });
            }
            snapshots.insert(id.clone(), snapshot.clone());
        }
        (id, 0, snapshot)
    };
    let end = (offset + limit).min(snapshot.inventory.sessions.len());
    let next_cursor = (end < snapshot.inventory.sessions.len()).then(|| format!("{id}:{end}"));
    let inventory = snapshot.inventory;
    let source_complete = !inventory.inventory_stale
        && inventory.stale_providers.is_empty()
        && inventory
            .observation
            .as_ref()
            .is_some_and(|o| o.status == "available");
    Ok(OwnerMachineSessionsPage {
        machine_id: owner.host_id,
        snapshot_id: id,
        as_of: snapshot.as_of,
        next_cursor,
        source_complete,
        observation: inventory.observation,
        inventory_stale: inventory.inventory_stale,
        stale_providers: inventory.stale_providers,
        sessions: inventory.sessions[offset..end].to_vec(),
    })
}

/// `GET /api/v1/machines/{hostId}/projects` — project locations discovered from this
/// machine's session workspaces, grouped by Git worktree root (ADR-0003). Local owner only.
pub async fn get_machine_projects(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
) -> ApiResult<Json<MachineProjectsSnapshot>> {
    read_machine_projects(MachineReadState::from(&state), &host_id)
        .await
        .map(Json)
}

pub(crate) async fn read_machine_projects(
    state: MachineReadState,
    host_id: &str,
) -> ApiResult<MachineProjectsSnapshot> {
    let owner = state.hosts.get_host(host_id)?;
    if !owner.is_this_host {
        return Err(ApiError::host_not_found(host_id));
    }
    let inventory = owner_inventory(&state, &owner, "include").await?;
    let degraded = inventory.inventory_stale
        || inventory
            .observation
            .as_ref()
            .is_some_and(|o| o.status != "available");
    let reason = inventory
        .observation
        .as_ref()
        .and_then(|o| o.reason.clone());
    let machine_id = inventory.machine_id.clone();
    let sessions = inventory.sessions;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let projects = tokio::task::spawn_blocking(move || {
        crate::project_discovery::discover_projects(&sessions, home.as_deref())
    })
    .await
    .map_err(|error| ApiError::backend_error(format!("project discovery failed: {error}")))?;
    Ok(MachineProjectsSnapshot {
        observation: Some(MachineObservation {
            status: if degraded { "partial" } else { "available" }.into(),
            source: "session_workspaces".into(),
            sampled_at: Some(rfc3339_now()),
            reason: if degraded { reason } else { None },
        }),
        machine_id,
        projects,
    })
}

/// `GET /api/v1/machines/{hostId}/usage` — per-machine platform usage snapshot (P11).
pub async fn get_machine_usage(
    State(state): State<AppState>,
    AxumPath(host_id): AxumPath<String>,
    Query(query): Query<AgentsQuery>,
) -> ApiResult<Json<MachineUsageSnapshot>> {
    let refresh = matches!(
        query.refresh.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    read_machine_usage(MachineReadState::from(&state), &host_id, refresh)
        .await
        .map(Json)
}

pub(crate) async fn read_machine_usage(
    state: MachineReadState,
    host_id: &str,
    refresh: bool,
) -> ApiResult<MachineUsageSnapshot> {
    if let Ok(owner) = state.hosts.get_host(host_id)
        && !owner.is_this_host
        && let Some(hub) = state.hosts.remote_observations()
    {
        return hub.usage(&owner, refresh).await;
    }
    let (descriptor, live_sessions) = resolve_machine_descriptor(&state, host_id).await?;
    let host_id = descriptor.host_id.clone();
    let (machine_sessions, tokens_by_agent) =
        build_machine_sessions_internal(&state, &host_id, &descriptor, live_sessions, false, true)
            .await?;

    let agents = if descriptor.reachable {
        let hosts = Arc::clone(&state.hosts);
        let id_clone = host_id.to_string();
        let fallback_agents = descriptor.agents.clone();
        let is_registered = state.hosts.get_host(&host_id).is_ok();
        if is_registered {
            tokio::task::spawn_blocking(move || hosts.host_agents(&id_clone, refresh))
                .await
                .map_err(|error| {
                    ApiError::backend_error(format!("agent probe worker panicked: {error}"))
                })?
                .unwrap_or(fallback_agents)
        } else {
            fallback_agents
        }
    } else {
        descriptor.agents.clone()
    };

    let usage_override = state
        .hosts
        .usage_overrides
        .read()
        .ok()
        .and_then(|guard| guard.get(&host_id).cloned());
    let custom_root = state
        .hosts
        .discovery_root_path()
        .filter(|_| descriptor.is_this_host && descriptor.reachable);
    let has_usage_file = custom_root
        .as_ref()
        .is_some_and(|root| root.join(".pharos/usage.json").exists());
    // Serialize the short local sample and recheck after acquiring the lock:
    // concurrent clients share one refresh and do not spawn duplicate probes.
    let _sample_guard = state.hosts.system_metrics_sample_lock.lock().await;
    let cached_metrics =
        if descriptor.is_this_host && descriptor.reachable && !refresh && !has_usage_file {
            state
                .hosts
                .system_metrics_cache
                .read()
                .ok()
                .and_then(|guard| {
                    guard
                        .get(&host_id)
                        .filter(|sample| sample.collected_at.elapsed() < SYSTEM_METRICS_CACHE_TTL)
                        .map(|sample| sample.metrics.clone())
                })
        } else {
            None
        };

    let system_metrics = if let Some(cached) = cached_metrics {
        Some(cached)
    } else if descriptor.is_this_host && descriptor.reachable {
        let root_clone = custom_root.clone();
        let sampled =
            tokio::task::spawn_blocking(move || sample_local_system_metrics(root_clone.as_deref()))
                .await
                .map_err(|error| {
                    ApiError::backend_error(format!(
                        "system metrics sampler worker panicked: {error}"
                    ))
                })?;
        if let Ok(mut guard) = state.hosts.system_metrics_cache.write() {
            guard.insert(
                host_id.clone(),
                CachedMetrics {
                    collected_at: Instant::now(),
                    metrics: sampled.clone(),
                },
            );
        }
        Some(sampled)
    } else {
        None
    };

    drop(_sample_guard);
    let mut snapshot = build_machine_usage(
        &descriptor,
        &agents,
        &machine_sessions,
        &tokens_by_agent,
        custom_root.as_deref(),
        usage_override,
        system_metrics,
    );
    if descriptor.is_this_host
        && descriptor.reachable
        && let Some(client) = &state.hosts.magpie
    {
        let mut accounts = client.read(refresh).await;
        for account in &mut accounts {
            let provider = match account.provider.as_deref() {
                Some("cursor") => "cursor-acp",
                Some("antigravity") => "agy",
                Some(other) => other,
                None => "",
            };
            account.installed = snapshot
                .providers
                .iter()
                .any(|p| p.id == provider && p.installed);
        }
        if accounts
            .iter()
            .any(|p| p.observation.as_ref().is_some_and(|o| o.status == "stale"))
            && let Some(observation) = &mut snapshot.observation
        {
            observation.status = "stale".into();
        }
        if client.is_native() {
            merge_native_quota(&mut snapshot.providers, accounts);
        } else {
            snapshot.providers.extend(accounts);
        }
    }
    Ok(snapshot)
}

fn merge_native_quota(
    providers: &mut Vec<MachineProviderUsage>,
    accounts: Vec<MachineProviderUsage>,
) {
    for mut account in accounts {
        let id = match account.provider.as_deref() {
            Some("cursor") => "cursor-acp",
            Some("antigravity") => "agy",
            Some(provider) => provider,
            None => continue,
        };
        if let Some(row) = providers.iter_mut().find(|row| row.id == id) {
            account.id.clone_from(&row.id);
            account.installed |= row.installed;
            account.session_count = row.session_count;
            account.tokens_used = row.tokens_used;
            *row = account;
        } else {
            providers.push(account);
        }
    }
}

fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn default_local_display_name() -> String {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This machine"
    }
    .into()
}

fn node_display_name<'a>(name: &'a str, id: &str, host: Option<&'a str>) -> &'a str {
    let name = name.trim();
    if name.is_empty() {
        host.unwrap_or("Node")
    } else if name == id || matches!(name, "Node" | "This Mac" | "This machine") {
        host.unwrap_or(name)
    } else {
        name
    }
}

fn detect_hostname() -> Option<String> {
    if let Ok(value) = std::env::var("HOSTNAME") {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    // Linux services commonly start without HOSTNAME in their environment.
    // Read the kernel's name without requiring an extra CLI package.
    #[cfg(target_os = "linux")]
    if let Ok(value) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn validate_absolute_no_parent_traversal(raw: &str) -> Result<PathBuf, ApiError> {
    let trimmed = raw.trim();
    let expanded = if trimmed.is_empty() || trimmed == "~" {
        home_dir()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    if !expanded.is_absolute() {
        return Err(ApiError::Contract(PharosApiError::InvalidRequest {
            message: format!("path must be absolute, got {raw:?}"),
        }));
    }
    if expanded
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ApiError::Contract(PharosApiError::InvalidRequest {
            message: format!("path must not contain `..` traversal: {raw:?}"),
        }));
    }
    Ok(expanded)
}

pub(crate) fn resolve_existing_directory(raw: &str) -> Result<PathBuf, ApiError> {
    let candidate = validate_absolute_no_parent_traversal(raw)?;
    if !candidate.is_dir() {
        return Err(ApiError::directory_unreadable(
            &candidate.display().to_string(),
            "directory does not exist or is not a directory",
        ));
    }
    Ok(candidate)
}

fn build_crumbs(path: &Path) -> Vec<DirectoryEntry> {
    let mut crumbs = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => {
                current.push("/");
                crumbs.push(DirectoryEntry {
                    name: "/".into(),
                    path: "/".into(),
                    hidden: false,
                    is_git_repo: false,
                });
            }
            Component::Normal(part) => {
                current.push(part);
                let name = part.to_string_lossy().to_string();
                let is_git_repo = current.join(".git").exists();
                crumbs.push(DirectoryEntry {
                    name: name.clone(),
                    path: current.display().to_string(),
                    hidden: name.starts_with('.'),
                    is_git_repo,
                });
            }
            _ => {}
        }
    }
    crumbs
}

pub fn browse_local_directory(
    raw_path: Option<&str>,
    include_hidden: bool,
) -> Result<DirectoryListing, ApiError> {
    let home = home_dir();
    let target = match raw_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => resolve_existing_directory(raw)?,
        None => resolve_existing_directory(&home.display().to_string())?,
    };

    let dir_iter = std::fs::read_dir(&target).map_err(|error| {
        ApiError::directory_unreadable(
            &target.display().to_string(),
            format!("cannot read directory: {error}"),
        )
    })?;

    let mut entries = Vec::new();
    for item in dir_iter {
        let Ok(entry) = item else { continue };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let hidden = name.starts_with('.');
        if hidden && !include_hidden {
            continue;
        }
        let is_git_repo = path.join(".git").exists();
        entries.push(DirectoryEntry {
            name,
            path: path.display().to_string(),
            hidden,
            is_git_repo,
        });
    }

    entries.sort_by_key(|a| a.name.to_lowercase());
    let truncated = entries.len() > MAX_FS_ENTRIES;
    entries.truncate(MAX_FS_ENTRIES);

    Ok(DirectoryListing {
        path: target.display().to_string(),
        home: home.display().to_string(),
        crumbs: build_crumbs(&target),
        entries,
        truncated,
    })
}

pub fn create_local_subdirectory(
    parent_path: &str,
    raw_name: &str,
) -> Result<DirectoryEntry, ApiError> {
    let parent = resolve_existing_directory(parent_path)?;
    let name = raw_name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(ApiError::Contract(PharosApiError::InvalidRequest {
            message: format!("invalid directory name {raw_name:?}"),
        }));
    }
    let target = parent.join(name);
    if target.exists() {
        return Err(ApiError::directory_exists(&target.display().to_string()));
    }
    std::fs::create_dir(&target).map_err(|error| {
        ApiError::directory_unreadable(
            &target.display().to_string(),
            format!("mkdir failed: {error}"),
        )
    })?;
    Ok(DirectoryEntry {
        name: name.to_string(),
        path: target.display().to_string(),
        hidden: name.starts_with('.'),
        is_git_repo: false,
    })
}

pub fn list_git_worktrees(repo: &Path) -> Result<Vec<GitWorktree>, ApiError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|error| {
            ApiError::directory_unreadable(
                &repo.display().to_string(),
                format!("git worktree list failed: {error}"),
            )
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(ApiError::directory_unreadable(
            &repo.display().to_string(),
            if stderr.is_empty() {
                "directory is not a git repository".to_string()
            } else {
                stderr
            },
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let repo_root = repo
        .canonicalize()
        .unwrap_or_else(|_| repo.to_path_buf())
        .display()
        .to_string();
    Ok(parse_git_worktrees(&stdout, &repo_root))
}

fn parse_git_worktrees(stdout: &str, repo_root: &str) -> Vec<GitWorktree> {
    let mut result = Vec::new();
    let mut current: Option<GitWorktree> = None;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            if let Some(wt) = current.take() {
                result.push(wt);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(prev) = current.take() {
                result.push(prev);
            }
            current = Some(GitWorktree {
                path: path.trim().to_string(),
                branch: None,
                commit: None,
                linked: !result.is_empty(),
                base_commit: None,
                repository_root: Some(repo_root.to_string()),
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(sha) = line.strip_prefix("HEAD ") {
                entry.commit = Some(sha.trim().to_string());
            } else if let Some(branch_ref) = line.strip_prefix("branch ") {
                let branch = branch_ref
                    .trim()
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch_ref.trim())
                    .to_string();
                entry.branch = Some(branch);
            }
        }
    }
    if let Some(wt) = current.take() {
        result.push(wt);
    }
    result
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

// GUI/launchd processes often omit user and Homebrew directories from PATH.
// Require an executable file, rather than treating a config directory as a CLI.
fn installed_cli_in(home: &Path, binary: &str) -> bool {
    let mut directories = vec![
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if binary == "agy" {
        directories.push(PathBuf::from(
            "/Applications/Antigravity.app/Contents/Resources/app/bin",
        ));
    }
    directories
        .into_iter()
        .any(|dir| executable_file(&dir.join(binary)))
}

fn executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            metadata.is_file()
        }
    })
}

fn stat_any(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| std::fs::metadata(path).is_ok())
}

fn probe_local_agents() -> Vec<AgentPresence> {
    let home = home_dir();
    probe_local_agents_with(
        &home,
        |bin| {
            if bin == "claude" {
                crate::services::resolve_claude_executable().is_ok() || installed_cli_in(&home, bin)
            } else {
                find_in_path(bin).is_some() || installed_cli_in(&home, bin)
            }
        },
        |key| std::env::var_os(key).is_some_and(|v| !v.is_empty()),
    )
}

fn probe_local_agents_with(
    home: &Path,
    bin_exists: impl Fn(&str) -> bool,
    env_exists: impl Fn(&str) -> bool,
) -> Vec<AgentPresence> {
    let codex_bin = bin_exists("codex");
    let codex_auth = stat_any(&[
        home.join(".codex/auth.json"),
        home.join(".config/codex/auth.json"),
    ]) || env_exists("OPENAI_API_KEY");

    let claude_bin = bin_exists("claude");
    let claude_auth = stat_any(&[
        home.join(".claude/.credentials.json"),
        home.join(".claude.json"),
    ]) || env_exists("ANTHROPIC_API_KEY");

    let dsh_bin = bin_exists("dsh");
    let dsh_auth = stat_any(&[
        home.join(".dsh/.credentials.yaml"),
        home.join(".config/dsh/credentials.yaml"),
    ]);

    let cursor_bin = bin_exists("agent") || bin_exists("cursor-agent");
    let cursor_auth = stat_any(&[
        home.join(".cursor/cli-config.json"),
        home.join(".cursor/auth.json"),
    ]);

    let agy_bin = bin_exists("agy");
    let agy_auth = agy_bin
        && (stat_any(&[
            home.join(".gemini/antigravity"),
            home.join(".gemini/antigravity-cli/antigravity-oauth-token"),
            home.join(".gemini/antigravity-cli/settings.json"),
            home.join(".gemini/jetski-standalone-oauth-token"),
            home.join(".config/antigravity"),
        ]) || env_exists("GEMINI_API_KEY")
            || env_exists("GOOGLE_API_KEY"));

    let opencode_bin = bin_exists("opencode");
    let opencode_auth = stat_any(&[
        home.join(".local/share/opencode/auth.json"),
        home.join(".config/opencode/config.json"),
        home.join(".config/opencode/opencode.json"),
    ]) || env_exists("OPENAI_API_KEY")
        || env_exists("ANTHROPIC_API_KEY");

    let specs = [
        (
            AdapterKind::Codex,
            "codex",
            codex_bin,
            codex_auth,
            "stat:codex",
        ),
        (
            AdapterKind::Claude,
            "claude",
            claude_bin,
            claude_auth,
            "stat:claude",
        ),
        (AdapterKind::Dsh, "dsh", dsh_bin, dsh_auth, "stat:dsh"),
        (
            AdapterKind::Cursor,
            "cursor-acp",
            cursor_bin,
            cursor_auth,
            "stat:cursor-acp",
        ),
        (AdapterKind::Agy, "agy", agy_bin, agy_auth, "stat:agy"),
        (
            AdapterKind::OpenCode,
            "opencode",
            opencode_bin,
            opencode_auth,
            "stat:opencode",
        ),
    ];

    specs
        .into_iter()
        .map(|(kind, provider, installed, logged_in, probe)| {
            let caps = pharos_api::lifecycle_capabilities_for(kind);
            let mut capabilities = Vec::new();
            if caps.archive.supported {
                capabilities.push("session.archive".into());
            }
            if caps.restore.supported {
                capabilities.push("session.restore".into());
            }
            if caps.delete.supported {
                capabilities.push("session.delete".into());
            }
            AgentPresence {
                provider: provider.to_string(),
                installed,
                version: None,
                logged_in: installed && logged_in,
                auth_method: (installed && logged_in).then(|| "local-credentials".to_string()),
                capabilities,
                probe: probe.to_string(),
                detail: (!installed).then(|| format!("binary `{provider}` not on PATH")),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn node_display_uses_real_host_for_legacy_defaults_and_retains_custom_names() {
        assert_eq!(
            node_display_name("This Mac", "id", Some("Mac Pro")),
            "Mac Pro"
        );
        assert_eq!(node_display_name("id", "id", Some("Mac Pro")), "Mac Pro");
        assert_eq!(
            node_display_name("Workstation", "id", Some("Mac Pro")),
            "Workstation"
        );
    }

    #[test]
    fn merges_native_quota_and_discovered_usage_on_the_same_provider() {
        let mut providers = vec![
            serde_json::from_value(serde_json::json!({
                "id": "cursor-acp", "name": "Cursor", "provider": "cursor-acp",
                "installed": true, "status": "connected", "sessionCount": 17, "tokensUsed": 250
            }))
            .unwrap(),
        ];
        let accounts = vec![
            serde_json::from_value(serde_json::json!({
                "id": "magpie:cursor:subscription", "name": "Cursor", "provider": "cursor",
                "installed": false, "status": "connected",
                "windows": [{"label": "Weekly", "usedPercent": 25}]
            }))
            .unwrap(),
        ];
        merge_native_quota(&mut providers, accounts);
        assert_eq!(providers.len(), 1);
        let cursor = &providers[0];
        assert_eq!(cursor.id, "cursor-acp");
        assert!(cursor.installed);
        assert_eq!(cursor.session_count, Some(17));
        assert_eq!(cursor.tokens_used, Some(250));
        assert_eq!(cursor.windows[0].used_percent, Some(25.0));
    }

    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn owner_inventory_expired_cursor_requires_restart() {
        let hosts = Arc::new(HostRegistry::with_local_host());
        let owner = hosts.get_host(LOCAL_HOST_ID).unwrap();
        let fake = Arc::new(crate::services::FakeSessionService::new(
            crate::services::EventBus::new(4),
        ));
        hosts.owner_inventory_snapshots.lock().unwrap().insert(
            "old".into(),
            OwnerInventorySnapshot {
                host_id: owner.host_id.clone(),
                archived: "include".into(),
                page_size: 1,
                expires_at: Instant::now() - Duration::from_secs(1),
                as_of: rfc3339_now(),
                inventory: MachineSessionsResponse {
                    total_sessions: None,
                    machine_id: owner.host_id.clone(),
                    observation: None,
                    inventory_stale: false,
                    stale_providers: vec![],
                    sessions: vec![],
                },
            },
        );
        let error = read_owner_inventory_page(
            MachineReadState {
                hosts,
                sessions: fake,
            },
            owner,
            OwnerInventoryQuery {
                archived: Some("include".into()),
                limit: Some(1),
                cursor: Some("old:1".into()),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::CONFLICT);
    }

    #[test]
    fn parse_git_worktrees_marks_main_and_linked() {
        let porcelain = "\
worktree /repo/main
HEAD 1111111111111111111111111111111111111111
branch refs/heads/main

worktree /repo/feat
HEAD 2222222222222222222222222222222222222222
branch refs/heads/feat/p9
";
        let parsed = parse_git_worktrees(porcelain, "/repo/main");
        assert_eq!(parsed.len(), 2);
        assert!(!parsed[0].linked);
        assert_eq!(parsed[0].branch.as_deref(), Some("main"));
        assert!(parsed[1].linked);
        assert_eq!(parsed[1].branch.as_deref(), Some("feat/p9"));
    }

    #[test]
    fn browse_and_mkdir_enforce_bounds_and_collision() {
        let dir = TempDir::new().unwrap();
        let parent = dir.path().display().to_string();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::create_dir(dir.path().join("alpha")).unwrap();

        let listed = browse_local_directory(Some(&parent), false).unwrap();
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].name, "alpha");

        let created = create_local_subdirectory(&parent, "beta").unwrap();
        assert_eq!(created.name, "beta");

        let err = create_local_subdirectory(&parent, "beta").unwrap_err();
        assert!(matches!(
            err,
            ApiError::WebDetailed {
                code: "directoryExists",
                ..
            }
        ));

        let invalid = browse_local_directory(Some("../escape"), false).unwrap_err();
        assert_eq!(invalid.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn incremental_discovery_caches_and_honors_tombstones_and_stale_dirs() {
        let dir = TempDir::new().unwrap();
        let codex_dir = dir.path().join(".codex/sessions/2026/11");
        std::fs::create_dir_all(&codex_dir).unwrap();
        let rollout_path = codex_dir.join("rollout-abc-123.jsonl");
        std::fs::write(
            &rollout_path,
            concat!(
                r#"{"session_id":"codex-native-1","cwd":"/repo/pharos","model":"gpt-5.3-codex"}"#,
                "\n",
                r#"{"role":"user","content":"Implement machine usage tab","total_tokens":12500}"#,
                "\n"
            ),
        )
        .unwrap();

        let claude_dir = dir.path().join(".claude/projects");
        std::fs::create_dir_all(&claude_dir).unwrap();
        let claude_file = claude_dir.join("claude-s1.jsonl");
        std::fs::write(
            &claude_file,
            r#"{"sessionId":"claude-native-1","cwd":"/repo/other","title":"Claude task"}"#,
        )
        .unwrap();

        let registry = HostRegistry::with_local_host();
        registry.set_discovery_root(dir.path());

        let first = registry.discover_local_sessions(LOCAL_HOST_ID);
        assert_eq!(first.parsed_files, 2);
        assert_eq!(first.cache_hits, 0);
        assert_eq!(first.records.len(), 2);

        // Second scan on unmodified files hits SQLite cache without re-reading.
        let second = registry.discover_local_sessions(LOCAL_HOST_ID);
        assert_eq!(second.cache_hits, 2);
        assert_eq!(second.parsed_files, 0);

        // Tombstone hides the deleted session even when the vendor file remains on disk.
        registry
            .lifecycle()
            .mark_deleted("claude-native-1", LOCAL_HOST_ID, "claude", None, None, None)
            .unwrap();
        let cached_after_delete = registry.list_cached_discovered(LOCAL_HOST_ID);
        assert_eq!(cached_after_delete.len(), 1);
        assert_eq!(cached_after_delete[0].native_id, "codex-native-1");

        // Replacing a vendor dir with an unreadable regular file triggers inventory_stale ("unreadable != empty").
        std::fs::remove_dir_all(dir.path().join(".claude/projects")).unwrap();
        std::fs::write(dir.path().join(".claude/projects"), b"not-a-directory").unwrap();
        let third = registry.discover_local_sessions(LOCAL_HOST_ID);
        assert!(third.stale_providers.contains(&"claude".to_string()));
    }

    #[test]
    fn split_node_initializes_configured_native_readers() {
        // Environment belongs to a fresh child, so parallel tests never race it.
        const ROOT: &str = "PHAROS_TEST_NATIVE_READER_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            let identity = pharos_mesh::MeshNodeIdentity {
                device_id: "test-owner".into(),
                display_name: "Test".into(),
                trust_group_id: "test".into(),
                membership_epoch: 1,
                signing_public_key_b64: "test".into(),
                roles: vec![],
            };
            let node = crate::node::build_node_state(crate::node::NodeOptions {
                data_dir: PathBuf::from(root),
                identity,
                session_adapter: crate::services::SessionAdapterChoice::None,
            })
            .unwrap();
            assert!(node.hosts.magpie.is_some(), "Node omitted quota reader");
            assert!(
                node.hosts.magpie_sessions.is_some(),
                "Node omitted session reader"
            );
            return;
        }
        let dir = TempDir::new().unwrap();
        let helper = dir.path().join("reader");
        std::fs::write(&helper, "not executed during initialization").unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hosts::tests::split_node_initializes_configured_native_readers",
                "--nocapture",
            ])
            .env(ROOT, dir.path().join("node"))
            .env("PHAROS_MAGPIE_READER", helper)
            .env_remove("PHAROS_MAGPIE_URL")
            .env_remove("MAGPIE_NO_ACCOUNTS")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }

    #[test]
    #[cfg(unix)]
    fn cli_detection_checks_user_installations_and_cursor_alias() {
        use std::os::unix::fs::PermissionsExt;
        let home = TempDir::new().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["codex", "cursor-agent", "claude", "agy"] {
            let path = bin.join(name);
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            assert!(!executable_file(&path));
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let agents = probe_local_agents_with(
            home.path(),
            |name| installed_cli_in(home.path(), name),
            |_| false,
        );
        for provider in ["codex", "cursor-acp", "claude", "agy"] {
            assert!(
                agents
                    .iter()
                    .find(|row| row.provider == provider)
                    .unwrap()
                    .installed,
                "{provider}"
            );
        }
        std::fs::create_dir(bin.join("agent")).unwrap();
        assert!(!executable_file(&bin.join("agent")));
    }

    #[test]
    fn probe_local_agents_includes_opencode_and_agy_cli_oauth() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join(".config/opencode")).unwrap();
        std::fs::write(dir.path().join(".config/opencode/opencode.json"), "{}").unwrap();
        std::fs::create_dir_all(dir.path().join(".gemini/antigravity-cli")).unwrap();
        std::fs::write(
            dir.path()
                .join(".gemini/antigravity-cli/antigravity-oauth-token"),
            "{\"token\":\"ok\"}",
        )
        .unwrap();

        let agents = probe_local_agents_with(
            dir.path(),
            |bin| matches!(bin, "opencode" | "agy"),
            |_| false,
        );
        let opencode = agents.iter().find(|a| a.provider == "opencode").unwrap();
        assert!(opencode.installed);
        assert!(opencode.logged_in);

        let agy = agents.iter().find(|a| a.provider == "agy").unwrap();
        assert!(agy.installed);
        assert!(agy.logged_in);
        assert!(agents.iter().all(|a| a.provider != "gemini"));
    }

    #[tokio::test]
    async fn machine_usage_passive_cache_vs_explicit_refresh() {
        let dir = TempDir::new().unwrap();
        let events = crate::EventBus::new(16);
        let threads: Arc<pharos_chat::SqliteChatStore> =
            Arc::new(crate::services::SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn crate::services::SessionService> =
            Arc::new(crate::services::FakeSessionService::new(events.clone()));
        let hosts = Arc::new(HostRegistry::with_local_host());
        hosts.set_discovery_root(dir.path());
        hosts.set_agent_override(LOCAL_HOST_ID, Vec::new());
        {
            let mut guard = hosts.system_metrics_cache.write().unwrap();
            guard.insert(
                LOCAL_HOST_ID.to_string(),
                CachedMetrics {
                    collected_at: Instant::now(),
                    metrics: MachineSystemMetrics {
                        observation: None,
                        cpu_percent: Some(12.5),
                        cpu_sample_window_ms: Some(250),
                        gpu_percent: None,
                        memory_used_bytes: Some(4 * 1024 * 1024 * 1024),
                        memory_total_bytes: Some(16 * 1024 * 1024 * 1024),
                        memory_percent: Some(25.0),
                        disk_used_bytes: Some(100 * 1024 * 1024 * 1024),
                        disk_total_bytes: Some(500 * 1024 * 1024 * 1024),
                        disk_percent: Some(20.0),
                        sampled_at: Some("2000-01-01T00:00:00Z".into()),
                    },
                },
            );
        }

        let state = AppState::new(threads, sessions, events).with_hosts(Arc::clone(&hosts));

        // Passive read hits cached metrics without re-sampling.
        let Json(passive) = get_machine_usage(
            State(state.clone()),
            AxumPath(LOCAL_HOST_ID.into()),
            Query(AgentsQuery { refresh: None }),
        )
        .await
        .unwrap();
        let cached = passive.system_metrics.expect("cached system_metrics");
        assert_eq!(cached.sampled_at.as_deref(), Some("2000-01-01T00:00:00Z"));
        assert_eq!(cached.cpu_percent, Some(12.5));

        // Aging the monotonic cache makes an ordinary read resample; no wall-clock
        // adjustment or provider quota refresh is needed.
        hosts
            .system_metrics_cache
            .write()
            .unwrap()
            .get_mut(LOCAL_HOST_ID)
            .unwrap()
            .collected_at = Instant::now() - SYSTEM_METRICS_CACHE_TTL - Duration::from_secs(1);
        let Json(expired) = get_machine_usage(
            State(state.clone()),
            AxumPath(LOCAL_HOST_ID.into()),
            Query(AgentsQuery { refresh: None }),
        )
        .await
        .unwrap();
        assert_ne!(
            expired.system_metrics.unwrap().sampled_at.as_deref(),
            Some("2000-01-01T00:00:00Z")
        );
        // Install the old fixture again to prove explicit refresh also bypasses a fresh cache.
        hosts.system_metrics_cache.write().unwrap().insert(
            LOCAL_HOST_ID.into(),
            CachedMetrics {
                collected_at: Instant::now(),
                metrics: cached,
            },
        );

        // Explicit ?refresh=1 resamples hardware metrics and updates the cache.
        let Json(refreshed) = get_machine_usage(
            State(state),
            AxumPath(LOCAL_HOST_ID.into()),
            Query(AgentsQuery {
                refresh: Some("1".into()),
            }),
        )
        .await
        .unwrap();
        let fresh = refreshed.system_metrics.expect("fresh system_metrics");
        assert_ne!(fresh.sampled_at.as_deref(), Some("2000-01-01T00:00:00Z"));
        let stored = hosts
            .system_metrics_cache
            .read()
            .unwrap()
            .get(LOCAL_HOST_ID)
            .cloned()
            .expect("cache updated");
        assert_eq!(stored.metrics.sampled_at, fresh.sampled_at);
    }
}
