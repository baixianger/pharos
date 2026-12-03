//! Production composition on one existing mesh identity. Provider data stays
//! on its owning host, including that host's optional local Magpie gateway.
use crate::{
    AppState,
    error::{ApiError, ApiResult},
    hosts::{
        HostRegistry, LOCAL_HOST_ID, MachineReadState, read_machine_sessions, read_machine_usage,
    },
    machine_remote::{
        MachineObservationHub, MachinePeerBinding, RemoteMachineFault, RemoteMachineSource,
    },
    services::SessionService,
};
use async_trait::async_trait;
use pharos_mesh::{
    HostMachineFuture, HostMachineHandler, HostSessionFault, PeerDial, ReplicaHandle,
    ReplicaRpcError,
};
use pharos_protocol::{
    host_machine::{
        HostMachineQuery, HostMachineQueryData, HostMachineQueryRequest, HostMachineQueryResponse,
    },
    host_session::HostSessionErrorCode,
};
use pharos_session::remote::session_summary_to_wire;
use std::{
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};

/// Weak registry ownership prevents registry → sources → replica → hook cycles.
pub struct MachineOwnerHandler {
    hosts: Weak<HostRegistry>,
    sessions: Arc<dyn SessionService>,
}
impl MachineOwnerHandler {
    pub fn new(hosts: &Arc<HostRegistry>, sessions: Arc<dyn SessionService>) -> Self {
        Self {
            hosts: Arc::downgrade(hosts),
            sessions,
        }
    }
}
impl HostMachineHandler for MachineOwnerHandler {
    fn query(&self, request: HostMachineQueryRequest) -> HostMachineFuture<'_> {
        Box::pin(async move {
            request
                .validate()
                .map_err(|e| HostSessionFault::InvalidRequest(e.message))?;
            let hosts = self.hosts.upgrade().ok_or_else(|| {
                HostSessionFault::AdapterUnavailable("owner registry is closed".into())
            })?;
            let owner = hosts.get_host(LOCAL_HOST_ID).map_err(|_| {
                HostSessionFault::AdapterUnavailable("owner registry unavailable".into())
            })?;
            if request.host_device_id != owner.host_id || !owner.is_this_host {
                return Err(HostSessionFault::InvalidRequest(
                    "machine query targets another owner".into(),
                ));
            }
            let context = MachineReadState {
                hosts,
                sessions: self.sessions.clone(),
            };
            let data = match request.query {
                HostMachineQuery::Sessions {} => {
                    let inventory = read_machine_sessions(context, &owner.host_id)
                        .await
                        .map_err(owner_error)?;
                    HostMachineQueryData::Sessions {
                        machine_id: inventory.machine_id,
                        observation: inventory.observation,
                        inventory_stale: inventory.inventory_stale,
                        stale_providers: inventory.stale_providers,
                        sessions: inventory
                            .sessions
                            .iter()
                            .map(session_summary_to_wire)
                            .collect(),
                    }
                }
                HostMachineQuery::Usage { refresh } => {
                    let snapshot = read_machine_usage(context, &owner.host_id, refresh)
                        .await
                        .map_err(owner_error)?;
                    HostMachineQueryData::Usage {
                        snapshot: Box::new(snapshot),
                    }
                }
            };
            Ok(HostMachineQueryResponse::new(owner.host_id, data))
        })
    }
}
fn owner_error(_: ApiError) -> HostSessionFault {
    HostSessionFault::AdapterUnavailable("owning-machine data could not be read".into())
}

struct MeshMachineSource {
    binding: MachinePeerBinding,
    handle: Arc<ReplicaHandle>,
    peer: PeerDial,
}
#[async_trait]
impl RemoteMachineSource for MeshMachineSource {
    fn binding(&self) -> &MachinePeerBinding {
        &self.binding
    }
    async fn query(
        &self,
        request: HostMachineQueryRequest,
    ) -> Result<HostMachineQueryResponse, RemoteMachineFault> {
        self.handle
            .peer_host_machine_query(self.peer.clone(), request, Duration::from_secs(10))
            .await
            .map_err(|e| match e {
                ReplicaRpcError::Unreachable(_) => RemoteMachineFault::Unreachable,
                ReplicaRpcError::Unauthorized(_)
                | ReplicaRpcError::HostSession {
                    code: HostSessionErrorCode::Unauthorized,
                    ..
                } => RemoteMachineFault::Refused,
                ReplicaRpcError::HostSession {
                    code:
                        HostSessionErrorCode::AdapterUnavailable
                        | HostSessionErrorCode::UnsupportedOperation
                        | HostSessionErrorCode::Internal,
                    ..
                } => RemoteMachineFault::Unavailable,
                _ => RemoteMachineFault::Invalid,
            })
    }
}

#[path = "machine_lan.rs"]
mod lan;
pub use lan::{MachineLanCandidate, MachineLanObservation};

#[path = "machine_pairing.rs"]
mod pairing;
pub(crate) use pairing::routes as pairing_routes;
pub use pairing::{PairingChange, PairingContact, PeerRoute, PeerRouteStatus};

/// One process-owned endpoint and one serialized publication path. The owner
/// state intentionally has no controller reference, preventing a strong cycle.
pub struct MachineMeshController {
    mesh_dir: std::path::PathBuf,
    owner_state: Arc<AppState>,
    session_routes: Arc<crate::services::RemoteSessionMergedService>,
    runtime: tokio::sync::Mutex<MeshRuntime>,
}
#[derive(Default)]
struct MeshRuntime {
    handle: Option<Arc<ReplicaHandle>>,
    active: bool,
    closed: bool,
    lan: Option<Arc<pharos_mesh::LanDiscovery>>,
    lan_error: Option<&'static str>,
}
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineMeshStatus {
    /// Runtime activation only; registration is never proof of reachability.
    pub state: &'static str,
    pub endpoint_id: Option<String>,
    pub transport: Option<pharos_mesh::ReplicaTransportStatus>,
    pub bonjour: Option<pharos_mesh::LanDiscoveryStatus>,
    pub bonjour_error: Option<&'static str>,
}
impl MachineMeshController {
    fn status_of(runtime: &MeshRuntime) -> MachineMeshStatus {
        MachineMeshStatus {
            state: if runtime.closed {
                "closed"
            } else if runtime.active {
                "active"
            } else if runtime.handle.is_some() {
                "inactive"
            } else {
                "unbound"
            },
            endpoint_id: runtime.handle.as_ref().map(|h| h.endpoint_id_string()),
            transport: runtime.handle.as_ref().map(|h| h.transport_status()),
            bonjour: runtime.lan.as_ref().map(|l| l.status()),
            bonjour_error: runtime.lan_error,
        }
    }
    pub async fn status(&self) -> MachineMeshStatus {
        Self::status_of(&*self.runtime.lock().await)
    }

    /// Reconcile the current verified files, without restarting the daemon,
    /// replacing an endpoint, rebuilding the router or starting more workers.
    /// On failure remote authority remains disabled; activation is explicit.
    pub async fn activate(self: &Arc<Self>) -> ApiResult<MachineMeshStatus> {
        let controller = self.clone();
        tokio::spawn(async move { controller.activate_inner().await })
            .await
            .map_err(|_| {
                ApiError::backend_error("mesh activation outcome unverified; inspect status")
            })?
    }
    async fn activate_inner(&self) -> ApiResult<MachineMeshStatus> {
        let mut runtime = self.runtime.lock().await;
        self.activate_locked(&mut runtime).await?;
        Ok(Self::status_of(&runtime))
    }

    async fn activate_locked(&self, runtime: &mut MeshRuntime) -> ApiResult<Arc<ReplicaHandle>> {
        if runtime.closed {
            return Err(ApiError::backend_error("machine mesh controller is closed"));
        }
        runtime.active = false;
        if let Some(handle) = &runtime.handle {
            handle.suspend_authority().await.map_err(mesh_error)?;
        }
        let identity = pharos_mesh::load_identity(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("machine mesh identity unavailable"))?;
        if identity.device_id != self.owner_state.hosts.get_host(LOCAL_HOST_ID)?.host_id {
            return Err(ApiError::invalid_request(
                "machine mesh owner differs from HTTP owner",
            ));
        }
        let peers = pharos_mesh::load_peers(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("paired machine records unavailable"))?;
        let chat_sources = crate::peer_chat::paired_chat_sources(&peers)?;
        let dials = peer_dials(&identity, &peers)?;
        let local_sessions = self.session_routes.local().clone();
        let handle = if let Some(handle) = &runtime.handle {
            handle.clone()
        } else {
            // Empty authority while the initial application graph is staged.
            // No second endpoint will be opened, including after failed activation.
            let handle = ReplicaHandle::open_scoped(pharos_mesh::ReplicaHandleConfig {
                data_dir: self.mesh_dir.clone(),
                device_id: identity.device_id.clone(),
                trust_group_id: identity.trust_group_id.clone(),
                membership_epoch: identity.membership_epoch,
                runtime_socket: None,
                relay_disabled: false,
                tcp_bind: Some(pharos_mesh::load_tcp_listen(&self.mesh_dir).map_err(|_| {
                    ApiError::invalid_request("invalid mesh TCP listener configuration")
                })?),
                host_session_handler: Some(Arc::new(
                    crate::session_mesh::SessionOwnerHandler::new(
                        self.owner_state.hosts.get_host(LOCAL_HOST_ID)?,
                        local_sessions.clone(),
                        self.owner_state.hosts.lifecycle().clone(),
                    ),
                )),
                host_machine_handler: Some(Arc::new(MachineOwnerHandler::new(
                    &self.owner_state.hosts,
                    local_sessions,
                ))),
                host_chat_handler: None,
                allowed_peer_endpoint_ids: Some(vec![]),
            })
            .await
            .map_err(mesh_error)?;
            runtime.handle = Some(handle.clone());
            handle.suspend_authority().await.map_err(mesh_error)?;
            handle
        };
        let chat_handler = Arc::new(
            crate::peer_chat::ChatOwnerHandler::new(identity.device_id.clone(), &self.owner_state)
                .with_sources(chat_sources),
        );
        let session_sources: Vec<Arc<dyn pharos_session::RemoteSessionSource>> = peers
            .iter()
            .zip(&dials)
            .map(|(peer, dial)| {
                Arc::new(
                    pharos_session::MeshRemoteHostSessionSource::new(
                        handle.clone(),
                        dial.clone(),
                        peer.device_id.clone(),
                        Duration::from_secs(10),
                    )
                    .with_action_timeout(Duration::from_secs(300)),
                ) as Arc<dyn pharos_session::RemoteSessionSource>
            })
            .collect();
        // Validate Session owner aliases before any application snapshot changes.
        let _ = crate::services::RemoteSessionMergedService::new(
            self.session_routes.local().clone(),
            session_sources.clone(),
        )?;
        let machine_sources = peers
            .iter()
            .zip(&dials)
            .map(|(peer, dial)| {
                Arc::new(MeshMachineSource {
                    binding: MachinePeerBinding {
                        owner: peer.device_id.clone(),
                        endpoint: peer.endpoint_id.clone(),
                        trust_group: identity.trust_group_id.clone(),
                        epoch: identity.membership_epoch,
                    },
                    handle: handle.clone(),
                    peer: dial.clone(),
                }) as Arc<dyn RemoteMachineSource>
            })
            .collect();
        let observations = Arc::new(MachineObservationHub::open(
            &self.mesh_dir.join("machine-observations.sqlite3"),
            machine_sources,
        )?);
        let current_identity = pharos_mesh::load_identity(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("machine identity changed during activation"))?;
        let current_peers = pharos_mesh::load_peers(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("paired machines changed during activation"))?;
        if snapshot_bytes(&identity)? != snapshot_bytes(&current_identity)?
            || snapshot_bytes(&peers)? != snapshot_bytes(&current_peers)?
        {
            return Err(ApiError::backend_error(
                "machine configuration changed during activation; reconcile explicitly",
            ));
        }
        let chat_peers = peers
            .iter()
            .zip(&dials)
            .map(|(peer, dial)| (peer.device_id.clone(), dial.clone()))
            .collect();
        handle
            .publish_verified_trust(
                pharos_mesh::ReplicaTrustState {
                    trust_group_id: identity.trust_group_id.clone(),
                    membership_epoch: identity.membership_epoch,
                    paired_endpoint_ids: peers
                        .iter()
                        .map(|peer| peer.endpoint_id.clone())
                        .collect(),
                    chat_handler: Some(chat_handler),
                },
                || {
                    self.owner_state
                        .peer_chat
                        .install(handle.clone(), chat_peers)
                        .map_err(publication_error)?;
                    self.owner_state
                        .hosts
                        .publish_mesh_directory(&identity, &peers, observations)
                        .map_err(publication_error)?;
                    self.session_routes
                        .replace_remotes(session_sources)
                        .map_err(publication_error)?;
                    Ok(())
                },
            )
            .await
            .map_err(mesh_error)?;
        runtime.active = true;
        // Discovery failure is explicit in status but cannot disable already
        // authenticated TCP/Iroh Session and Chat paths.
        let _ = self.ensure_lan_locked(runtime);
        Ok(handle)
    }

    /// The daemon closes a lazily created endpoint too. A closed controller
    /// never reopens itself or releases ownership by spawning a replacement.
    pub async fn shutdown(self: &Arc<Self>) -> ApiResult<()> {
        let controller = self.clone();
        tokio::spawn(async move { controller.shutdown_inner().await })
            .await
            .map_err(|_| ApiError::backend_error("mesh shutdown outcome unverified"))?
    }
    async fn shutdown_inner(&self) -> ApiResult<()> {
        let mut runtime = self.runtime.lock().await;
        runtime.active = false;
        runtime.closed = true;
        if let Some(lan) = runtime.lan.take()
            && lan.shutdown().await.is_err()
        {
            runtime.lan_error = Some("bonjourShutdownUnverified");
        }
        if let Some(handle) = &runtime.handle {
            handle.suspend_authority().await.map_err(mesh_error)?;
            handle.shutdown().await.map_err(mesh_error)?;
        }
        Ok(())
    }
}

fn mesh_error(_: ReplicaRpcError) -> ApiError {
    ApiError::backend_error(
        "machine mesh activation unavailable; inspect runtime status before retrying",
    )
}
fn publication_error<E>(_: E) -> ReplicaRpcError {
    ReplicaRpcError::Runtime(
        "machine route publication failed; remote authority remains disabled".into(),
    )
}
fn peer_dials(
    identity: &pharos_mesh::MeshNodeIdentity,
    peers: &[pharos_mesh::MeshPeerRecord],
) -> ApiResult<Vec<PeerDial>> {
    peers
        .iter()
        .map(|peer| {
            if peer.device_id == identity.device_id || peer.device_id == LOCAL_HOST_ID {
                return Err(ApiError::invalid_request(
                    "paired machine cannot target this owner",
                ));
            }
            let dial = PeerDial {
                endpoint_id: peer
                    .endpoint_id
                    .parse()
                    .map_err(|_| ApiError::invalid_request("invalid paired machine endpoint"))?,
                addr: peer
                    .endpoint_addr_json
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|_| ApiError::invalid_request("invalid paired machine address"))?,
                tcp_address: peer.tcp_address.clone(),
            };
            if let Some(address) = &dial.tcp_address {
                address
                    .validate()
                    .map_err(|_| ApiError::invalid_request("invalid paired TCP address"))?;
            }
            dial.validated_addr().map_err(|_| {
                ApiError::invalid_request("paired address targets another endpoint")
            })?;
            Ok(dial)
        })
        .collect()
}

/// Ordinary startup installs shared routing and a controller before any router
/// or worker clones are created. Unpaired startup remains unbound; invitation
/// or explicit activation may bind one endpoint later. The returned handle is
/// only the initially bound endpoint; daemon shutdown uses the controller.
pub async fn start_machine_mesh(
    state: &mut AppState,
    mesh_dir: &Path,
) -> ApiResult<Option<Arc<ReplicaHandle>>> {
    if state.machine_mesh.is_some() {
        return Err(ApiError::backend_error(
            "machine mesh controller already installed",
        ));
    }
    let identity = pharos_mesh::load_identity(mesh_dir)
        .map_err(|_| ApiError::backend_error("machine mesh identity unavailable"))?;
    if state.hosts.get_host(LOCAL_HOST_ID)?.host_id != identity.device_id {
        return Err(ApiError::invalid_request(
            "machine mesh owner differs from HTTP owner",
        ));
    }
    let routes = if let Some(routes) = state.remote_session_routes.clone() {
        let current: Arc<dyn SessionService> = routes.clone();
        if !Arc::ptr_eq(&state.sessions, &current) {
            return Err(ApiError::backend_error(
                "Session routing was replaced after startup",
            ));
        }
        routes
    } else {
        let routes = Arc::new(crate::services::RemoteSessionMergedService::new(
            state.sessions.clone(),
            vec![],
        )?);
        state.sessions = routes.clone();
        state.remote_session_routes = Some(routes.clone());
        routes
    };
    let peers = pharos_mesh::load_peers(mesh_dir)
        .map_err(|_| ApiError::backend_error("paired machine records unavailable"))?;
    // Validate even before an endpoint bind, preserving fail-before-bind behavior.
    crate::peer_chat::paired_chat_sources(&peers)?;
    peer_dials(&identity, &peers)?;
    let controller = Arc::new(MachineMeshController {
        mesh_dir: mesh_dir.to_owned(),
        owner_state: Arc::new(state.clone()),
        session_routes: routes,
        runtime: tokio::sync::Mutex::new(MeshRuntime::default()),
    });
    if peers.is_empty() {
        state.machine_mesh = Some(controller);
        return Ok(None);
    }
    let result = controller
        .activate_locked(&mut *controller.runtime.lock().await)
        .await;
    match result {
        Ok(handle) => {
            state.machine_mesh = Some(controller);
            Ok(Some(handle))
        }
        Err(error) => {
            controller.shutdown().await.ok();
            Err(error)
        }
    }
}
fn snapshot_bytes<T: serde::Serialize>(value: &T) -> ApiResult<Vec<u8>> {
    serde_json::to_vec(value)
        .map_err(|_| ApiError::backend_error("invalid machine configuration snapshot"))
}
