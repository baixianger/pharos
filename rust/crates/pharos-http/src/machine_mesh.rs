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

/// Real backend async startup. No paired peers means no listener/cache. No
/// daemon is replaced: duplicate ownership or bind failure fails startup.
pub async fn start_machine_mesh(
    state: &mut AppState,
    mesh_dir: &Path,
) -> ApiResult<Option<Arc<ReplicaHandle>>> {
    let identity = pharos_mesh::load_identity(mesh_dir)
        .map_err(|_| ApiError::backend_error("machine mesh identity unavailable"))?;
    if state.hosts.get_host(LOCAL_HOST_ID)?.host_id != identity.device_id {
        return Err(ApiError::invalid_request(
            "machine mesh owner differs from HTTP owner",
        ));
    }
    // Install the stable routing object even when still unpaired, before the
    // daemon creates HTTP handlers or queue workers. Later activation updates
    // this same object rather than replacing those consumers' local backend.
    let session_routes = if let Some(routes) = state.remote_session_routes.clone() {
        let current: Arc<dyn crate::services::SessionService> = routes.clone();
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
    let local_sessions = session_routes.local().clone();
    let peers = pharos_mesh::load_peers(mesh_dir)
        .map_err(|_| ApiError::backend_error("paired machine records unavailable"))?;
    if peers.is_empty() {
        return Ok(None);
    }
    let chat_sources = crate::peer_chat::paired_chat_sources(&peers)?;
    let mut dials = Vec::new();
    for peer in &peers {
        if state.hosts.get_host(&peer.device_id)?.is_this_host {
            return Err(ApiError::invalid_request(
                "paired machine cannot target this owner",
            ));
        }
        let endpoint_id = peer
            .endpoint_id
            .parse()
            .map_err(|_| ApiError::invalid_request("invalid paired machine endpoint"))?;
        let addr = peer
            .endpoint_addr_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| ApiError::invalid_request("invalid paired machine address"))?;
        let dial = PeerDial {
            endpoint_id,
            addr,
            tcp_address: peer.tcp_address.clone(),
        };
        if let Some(address) = &dial.tcp_address {
            address
                .validate()
                .map_err(|_| ApiError::invalid_request("invalid paired TCP address"))?;
        }
        dial.validated_addr()
            .map_err(|_| ApiError::invalid_request("paired address targets another endpoint"))?;
        dials.push(dial);
    }
    let handler = Arc::new(MachineOwnerHandler::new(
        &state.hosts,
        local_sessions.clone(),
    ));
    // Use the same frozen identity/peers for transport authorization and caller
    // cache bindings, rather than reading pairing a second time inside bind.
    let chat_owner_state = Arc::new(state.clone());
    let chat_handler = Arc::new(
        crate::peer_chat::ChatOwnerHandler::new(identity.device_id.clone(), &chat_owner_state)
            .with_sources(chat_sources),
    );
    let handle = ReplicaHandle::open(pharos_mesh::ReplicaHandleConfig {
        data_dir: mesh_dir.to_owned(),
        device_id: identity.device_id.clone(),
        trust_group_id: identity.trust_group_id.clone(),
        membership_epoch: identity.membership_epoch,
        runtime_socket: None,
        relay_disabled: false,
        tcp_bind: Some(
            pharos_mesh::load_tcp_listen(mesh_dir).map_err(|_| {
                ApiError::invalid_request("invalid mesh TCP listener configuration")
            })?,
        ),
        host_session_handler: Some(Arc::new(crate::session_mesh::SessionOwnerHandler::new(
            state.hosts.get_host(LOCAL_HOST_ID)?,
            local_sessions,
        ))),
        host_machine_handler: Some(handler),
        host_chat_handler: Some(chat_handler),
        allowed_peer_endpoint_ids: Some(peers.iter().map(|p| p.endpoint_id.clone()).collect()),
    })
    .await
    .map_err(|error| ApiError::backend_error(format!("machine mesh startup failed: {error}")))?;
    let install = (|| -> ApiResult<()> {
        // A pairing edit during the async bind cannot publish mixed authority.
        let current_identity = pharos_mesh::load_identity(mesh_dir)
            .map_err(|_| ApiError::backend_error("machine identity changed during startup"))?;
        let current_peers = pharos_mesh::load_peers(mesh_dir)
            .map_err(|_| ApiError::backend_error("paired machines changed during startup"))?;
        if snapshot_bytes(&identity)? != snapshot_bytes(&current_identity)?
            || snapshot_bytes(&peers)? != snapshot_bytes(&current_peers)?
        {
            return Err(ApiError::backend_error(
                "machine identity or pairing changed during startup; restart to reconcile",
            ));
        }
        state.peer_chat.install(
            handle.clone(),
            peers
                .iter()
                .zip(dials.iter())
                .map(|(peer, dial)| (peer.device_id.clone(), dial.clone()))
                .collect(),
        )?;
        state.peer_chat_owner_lease = Some(chat_owner_state);
        let session_sources = peers
            .iter()
            .zip(dials.iter())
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
        let sources = peers
            .into_iter()
            .zip(dials)
            .map(|(peer, dial)| {
                Arc::new(MeshMachineSource {
                    binding: MachinePeerBinding {
                        owner: peer.device_id,
                        endpoint: peer.endpoint_id,
                        trust_group: identity.trust_group_id.clone(),
                        epoch: identity.membership_epoch,
                    },
                    handle: handle.clone(),
                    peer: dial,
                }) as Arc<dyn RemoteMachineSource>
            })
            .collect();
        let hub = Arc::new(MachineObservationHub::open(
            &mesh_dir.join("machine-observations.sqlite3"),
            sources,
        )?);
        state.hosts.set_remote_observations(hub)?;
        session_routes.replace_remotes(session_sources)?;
        Ok(())
    })();
    if let Err(error) = install {
        handle.shutdown().await.ok();
        return Err(error);
    }
    Ok(Some(handle))
}

fn snapshot_bytes<T: serde::Serialize>(value: &T) -> ApiResult<Vec<u8>> {
    serde_json::to_vec(value)
        .map_err(|_| ApiError::backend_error("invalid machine startup snapshot"))
}
