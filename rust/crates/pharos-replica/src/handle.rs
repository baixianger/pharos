//! `ReplicaHandle` — Peer RPC + local replica mutations for other streams.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use pharos_iroh::{
    EndpointAddr, EndpointId, MeshIrohEndpoint, MeshIrohError, MeshRequestHandler, MeshTcpEndpoint,
    MeshTcpError, MeshTransportExchange, PeerDial,
};
use pharos_protocol::ReplicaRpcOperation;
use pharos_protocol::host_machine::{HostMachineQueryRequest, HostMachineQueryResponse};
use pharos_protocol::host_session::{
    ACTION_CAPABILITY, HostSessionActionRequest, HostSessionActionResponse, HostSessionErrorBody,
    HostSessionErrorCode, HostSessionQueryRequest, HostSessionQueryResponse, QUERY_CAPABILITY,
};
use serde::Serialize;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::host_machine::HostMachineHandler;
use crate::host_session::{
    ActionDispatcher, HostSessionAudit, HostSessionFault, HostSessionHandler,
};
use crate::rpc::{
    HostRuntimeCallRequest, HostRuntimeCallResponse, HostRuntimeHello, ReplicaRpcError,
    ReplicaRpcHeader, ReplicaSyncPullRequest, ReplicaSyncPullResponse, ReplicaSyncPushRequest,
    ReplicaSyncPushResponse, SyncedMessage,
};
use crate::runtime_client::RuntimeClient;
use crate::store::{MessageRow, ReplicaStore};

#[path = "live_authority.rs"]
mod live_authority;
use live_authority::AuthorityState;
pub use live_authority::ReplicaTrustState;

/// Default bound for the host session action replay cache.
const ACTION_REPLAY_CAPACITY: usize = 256;

#[derive(Clone)]
pub struct ReplicaHandleConfig {
    /// Mesh directory containing node identity, endpoint key and replica.sqlite3.
    pub data_dir: PathBuf,
    pub device_id: String,
    pub trust_group_id: String,
    pub membership_epoch: u64,
    /// Optional local agent-runtime Unix socket for host.runtime.call forwarding.
    pub runtime_socket: Option<PathBuf>,
    /// Disable iroh relays (LAN / loopback smoke).
    pub relay_disabled: bool,
    /// None disables the independent TCP listener. Requires an explicit paired allowlist.
    pub tcp_bind: Option<SocketAddr>,
    /// Serve `host.session.query.v1` / `host.session.action.v1` from this hook.
    /// When `None` the host answers those operations with an explicit
    /// `unsupported-operation` error.
    pub host_session_handler: Option<Arc<dyn HostSessionHandler>>,
    /// Optional async, read-only owning-machine observation hook.
    pub host_machine_handler: Option<Arc<dyn HostMachineHandler>>,
    pub host_chat_handler: Option<Arc<dyn crate::PeerChatHandler>>,
    /// When `Some`, host session RPCs are only served to these peer endpoint
    /// IDs (the paired-peer allowlist). `None` keeps the legacy
    /// trust-group/epoch-only authorization.
    pub allowed_peer_endpoint_ids: Option<Vec<String>>,
}

impl std::fmt::Debug for ReplicaHandleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplicaHandleConfig")
            .field("data_dir", &self.data_dir)
            .field("device_id", &self.device_id)
            .field("trust_group_id", &self.trust_group_id)
            .field("membership_epoch", &self.membership_epoch)
            .field("runtime_socket", &self.runtime_socket)
            .field("relay_disabled", &self.relay_disabled)
            .field("tcp_bind", &self.tcp_bind)
            .field("host_session_handler", &self.host_session_handler.is_some())
            .field("host_machine_handler", &self.host_machine_handler.is_some())
            .field("host_chat_handler", &self.host_chat_handler.is_some())
            .field("allowed_peer_endpoint_ids", &self.allowed_peer_endpoint_ids)
            .finish()
    }
}

/// Process-local replica and shared authorized RPCs over Iroh or paired TLS/TCP.
pub struct ReplicaHandle {
    legacy_replication: bool,
    store: Option<Arc<Mutex<ReplicaStore>>>,
    node_store: Option<Arc<Mutex<crate::NodeStore>>>,
    endpoint: MeshIrohEndpoint,
    tcp: Option<MeshTcpEndpoint>,
    tcp_attempts: AtomicU64,
    iroh_attempts: AtomicU64,
    tcp_received: AtomicU64,
    tcp_completed: AtomicU64,
    iroh_completed: AtomicU64,
    config: ReplicaHandleConfig,
    runtime: Option<RuntimeClient>,
    host_sessions: Option<Arc<dyn HostSessionHandler>>,
    authority: std::sync::RwLock<AuthorityState>,
    authority_writer: Mutex<()>,
    actions: ActionDispatcher,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplicaTransportStatus {
    pub tcp_local_address: Option<SocketAddr>,
    pub tcp_outbound_attempts: u64,
    pub iroh_outbound_attempts: u64,
    pub tcp_authenticated_requests: u64,
    pub tcp_outbound_completions: u64,
    pub iroh_outbound_completions: u64,
}

impl ReplicaHandle {
    pub async fn open(config: ReplicaHandleConfig) -> Result<Arc<Self>, ReplicaRpcError> {
        Self::open_with_mode(config, false, true).await
    }

    /// Product Chat uses scoped capabilities; pairing never grants replica access.
    pub async fn open_scoped(config: ReplicaHandleConfig) -> Result<Arc<Self>, ReplicaRpcError> {
        Self::open_with_mode(config, false, false).await
    }

    /// Control-only transport over the dedicated, already initialized Node authority.
    pub async fn open_node_control(
        config: ReplicaHandleConfig,
    ) -> Result<Arc<Self>, ReplicaRpcError> {
        Self::open_with_mode(config, true, false).await
    }

    async fn open_with_mode(
        config: ReplicaHandleConfig,
        node_only: bool,
        legacy_replication: bool,
    ) -> Result<Arc<Self>, ReplicaRpcError> {
        if node_only
            && (config.allowed_peer_endpoint_ids.is_none()
                || config.host_chat_handler.is_some()
                || config.runtime_socket.is_some())
        {
            return Err(ReplicaRpcError::Invalid(
                "node control requires an explicit allowlist without chat or a legacy runtime socket".into(),
            ));
        }
        let authority = AuthorityState::new(&config)?;
        let tcp_allowed = if config.tcp_bind.is_some() {
            let allowed = config
                .allowed_peer_endpoint_ids
                .as_ref()
                .ok_or_else(|| {
                    ReplicaRpcError::Invalid("TCP requires an explicit paired allowlist".into())
                })?
                .iter()
                .map(|id| {
                    id.parse::<EndpointId>()
                        .map_err(|_| ReplicaRpcError::Invalid("invalid TCP paired endpoint".into()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Some(allowed)
        } else {
            None
        };
        let (store, node_store) = if node_only {
            if !config
                .data_dir
                .join(crate::NODE_AUTHORITY_DB)
                .try_exists()
                .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
            {
                return Err(ReplicaRpcError::Invalid(
                    "node authority must be initialized before transport".into(),
                ));
            }
            match crate::AuthorityStore::open_existing(&config.data_dir)
                .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
            {
                crate::AuthorityStore::Node(store) => {
                    let identity: serde_json::Value = serde_json::from_slice(
                        &std::fs::read(config.data_dir.join("node-identity.json"))
                            .map_err(|e| ReplicaRpcError::Store(e.to_string()))?,
                    )
                    .map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
                    let pin = identity
                        .get("signingPublicKeyB64")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let signing: [u8; 32] = std::fs::read(config.data_dir.join("signing.key"))
                        .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
                        .try_into()
                        .map_err(|_| ReplicaRpcError::Unauthorized("invalid signing key".into()))?;
                    let public = pharos_iroh::SecretKey::from_bytes(&signing).public();
                    let expected_pin = base64_public_key(public.as_bytes());
                    if pin != expected_pin
                        || identity.get("deviceId").and_then(|v| v.as_str())
                            != Some(config.device_id.as_str())
                        || identity.get("trustGroupId").and_then(|v| v.as_str())
                            != Some(config.trust_group_id.as_str())
                        || identity.get("membershipEpoch").and_then(|v| v.as_u64())
                            != Some(config.membership_epoch)
                        || pin.is_empty()
                        || store
                            .pending_pairing_join()
                            .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
                            .is_some()
                        || !store
                            .pairing_publications(true)
                            .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
                            .is_empty()
                    {
                        return Err(ReplicaRpcError::Unauthorized(
                            "node identity or pending pairing requires recovery".into(),
                        ));
                    }
                    let group = store
                        .get_trust_group(&config.trust_group_id)
                        .map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
                    let devices = store
                        .list_device_identities()
                        .map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
                    if group.as_ref().map(|g| g.membership_epoch)
                        != i64::try_from(config.membership_epoch).ok()
                        || !devices
                            .iter()
                            .any(|d| d.device_id == config.device_id && d.public_key_pem == pin)
                    {
                        return Err(ReplicaRpcError::Unauthorized(
                            "node identity does not match persisted authority".into(),
                        ));
                    }
                    (None, Some(Arc::new(Mutex::new(store))))
                }
                crate::AuthorityStore::Legacy(_) => {
                    return Err(ReplicaRpcError::Invalid(
                        "legacy root cannot open node control".into(),
                    ));
                }
            }
        } else {
            let store = ReplicaStore::open_mesh_dir(&config.data_dir)
                .map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
            store
                .upsert_trust_group(&config.trust_group_id, config.membership_epoch as i64, "{}")
                .map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
            (Some(Arc::new(Mutex::new(store))), None)
        };
        let actions = ActionDispatcher::open(&config.data_dir, ACTION_REPLAY_CAPACITY)
            .map_err(|error| ReplicaRpcError::Store(error.message().into()))?;
        let endpoint = MeshIrohEndpoint::bind(Some(&config.data_dir), config.relay_disabled)
            .await
            .map_err(|e| ReplicaRpcError::Runtime(e.to_string()))?;
        let tcp = if let Some(address) = config.tcp_bind {
            match endpoint
                .bind_tcp(address, tcp_allowed.unwrap_or_default())
                .await
            {
                Ok(tcp) => Some(tcp),
                Err(error) => {
                    let _ = endpoint.close().await;
                    return Err(ReplicaRpcError::Runtime(error.to_string()));
                }
            }
        } else {
            None
        };
        let runtime = config
            .runtime_socket
            .as_ref()
            .map(|p| RuntimeClient::new(p.clone()));
        let host_sessions = config.host_session_handler.clone();
        let handle = Arc::new(Self {
            legacy_replication,
            store,
            node_store,
            endpoint,
            tcp,
            tcp_attempts: AtomicU64::new(0),
            iroh_attempts: AtomicU64::new(0),
            tcp_received: AtomicU64::new(0),
            tcp_completed: AtomicU64::new(0),
            iroh_completed: AtomicU64::new(0),
            config,
            runtime,
            host_sessions,
            authority: std::sync::RwLock::new(authority),
            authority_writer: Mutex::new(()),
            actions,
        });
        let serve = Arc::downgrade(&handle);
        let request_handler: MeshRequestHandler = Arc::new(move |req, remote| {
            let serve = serve.upgrade();
            Box::pin(async move {
                match serve {
                    Some(serve) => serve.handle_incoming(req, remote).await,
                    None => MeshTransportExchange {
                        header: Vec::new(),
                        body: None,
                    },
                }
            })
        });
        let iroh_handler = request_handler.clone();
        handle
            .endpoint
            .set_handler(move |req, remote| iroh_handler(req, remote))
            .await;
        if let Some(tcp) = &handle.tcp {
            let serve = Arc::downgrade(&handle);
            tcp.set_handler(Arc::new(move |req, remote| {
                if let Some(serve) = serve.upgrade() {
                    serve.tcp_received.fetch_add(1, Ordering::Relaxed);
                }
                request_handler(req, remote)
            }))
            .await;
        }
        info!(
            device = %handle.config.device_id,
            endpoint = %handle.endpoint.endpoint_id_string(),
            "replica handle online"
        );
        Ok(handle)
    }

    /// Actual bound listener and process-local attempt counters; not reachability evidence.
    pub fn transport_status(&self) -> ReplicaTransportStatus {
        ReplicaTransportStatus {
            tcp_local_address: self.tcp.as_ref().map(MeshTcpEndpoint::local_addr),
            tcp_outbound_attempts: self.tcp_attempts.load(Ordering::Relaxed),
            iroh_outbound_attempts: self.iroh_attempts.load(Ordering::Relaxed),
            tcp_authenticated_requests: self.tcp_received.load(Ordering::Relaxed),
            tcp_outbound_completions: self.tcp_completed.load(Ordering::Relaxed),
            iroh_outbound_completions: self.iroh_completed.load(Ordering::Relaxed),
        }
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.endpoint_id()
    }

    pub fn endpoint_id_string(&self) -> String {
        self.endpoint.endpoint_id_string()
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.endpoint_addr()
    }

    pub fn device_id(&self) -> &str {
        &self.config.device_id
    }

    pub fn trust_group_id(&self) -> Result<String, ReplicaRpcError> {
        Ok(self.authority_snapshot()?.trust_group_id.clone())
    }

    pub fn membership_epoch(&self) -> Result<u64, ReplicaRpcError> {
        Ok(self.authority_snapshot()?.membership_epoch)
    }

    fn request_header(
        &self,
        operation: ReplicaRpcOperation,
    ) -> Result<ReplicaRpcHeader, ReplicaRpcError> {
        let authority = self.authority_snapshot()?;
        Ok(ReplicaRpcHeader::request(
            operation,
            &authority.trust_group_id,
            authority.membership_epoch,
        ))
    }

    pub async fn store(&self) -> tokio::sync::MutexGuard<'_, ReplicaStore> {
        self.store
            .as_ref()
            .expect("replica store is unavailable on a node control handle")
            .lock()
            .await
    }

    /// Local host.runtime.hello payload (also served to peers).
    pub fn local_hello(&self) -> Result<HostRuntimeHello, ReplicaRpcError> {
        let authority = self.authority_snapshot()?;
        Ok(self.hello_with_authority(&authority))
    }

    fn hello_with_authority(&self, authority: &live_authority::LiveAuthority) -> HostRuntimeHello {
        let mut hello = HostRuntimeHello::local(&self.config.device_id);
        if self.runtime.is_none() {
            hello
                .capabilities
                .retain(|c| c != pharos_protocol::runtime_methods::DELIVERY_SUBMIT_MEMBER);
        }
        if self.host_sessions.is_some() {
            hello.capabilities.push(QUERY_CAPABILITY.to_string());
            hello.capabilities.push(ACTION_CAPABILITY.to_string());
            hello
                .capabilities
                .push(pharos_protocol::host_session::DURABLE_ACTION_CAPABILITY.into());
            if self
                .host_sessions
                .as_ref()
                .is_some_and(|handler| handler.supports_session_control())
            {
                hello
                    .capabilities
                    .push(pharos_protocol::host_session::CONTROL_CAPABILITY.into());
            }
        }
        if authority.chat.is_some() && authority.allowed.is_some() {
            hello
                .capabilities
                .push(pharos_protocol::peer_chat::CAPABILITY.into());
            if authority
                .chat
                .as_ref()
                .is_some_and(|handler| handler.supports_wake_staging())
            {
                hello
                    .capabilities
                    .push(pharos_protocol::peer_chat::WAKE_STAGE_CAPABILITY.into());
            }
        }
        if authority.machines.is_supported() {
            hello
                .capabilities
                .push(pharos_protocol::host_machine::QUERY_CAPABILITY.into());
        }
        hello
    }

    /// Whether this host serves cross-host session queries/actions.
    pub fn supports_host_sessions(&self) -> bool {
        self.host_sessions.is_some()
    }

    /// Query exactly one paired owner. The authenticated PeerDial endpoint and
    /// request/response envelopes are bound by the transport and exchange.
    pub async fn peer_host_machine_query(
        &self,
        peer: PeerDial,
        request: HostMachineQueryRequest,
        timeout: Duration,
    ) -> Result<HostMachineQueryResponse, ReplicaRpcError> {
        request
            .validate()
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        let header = self.request_header(ReplicaRpcOperation::HostMachineQuery)?;
        let (_, body) = self.exchange(peer, header, Some(&request), timeout).await?;
        let response: HostMachineQueryResponse = decode_body(body)?;
        response
            .validate_for(&request)
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        Ok(response)
    }

    pub async fn peer_chat_request(
        &self,
        peer: PeerDial,
        request: pharos_protocol::peer_chat::PeerChatRequest,
        timeout: Duration,
    ) -> Result<pharos_protocol::peer_chat::PeerChatResponse, ReplicaRpcError> {
        request
            .validate()
            .map_err(|_| ReplicaRpcError::Invalid("invalid scoped Chat request".into()))?;
        let started = std::time::Instant::now();
        let hello = self.peer_host_runtime_hello(peer.clone(), timeout).await?;
        if hello.host_device_id != request.host_device_id
            || hello.service != pharos_protocol::AGENT_RUNTIME_SERVICE
            || hello.protocol_version != pharos_protocol::AGENT_RUNTIME_PROTOCOL_VERSION
        {
            return Err(ReplicaRpcError::Invalid(
                "scoped Chat peer does not identify the requested owner".into(),
            ));
        }
        if !hello
            .capabilities
            .iter()
            .any(|c| c == pharos_protocol::peer_chat::CAPABILITY)
        {
            return Err(ReplicaRpcError::HostSession {
                code: HostSessionErrorCode::UnsupportedOperation,
                message: "peer does not support scoped Chat; no operation submitted".into(),
            });
        }
        if matches!(
            request.operation,
            pharos_protocol::peer_chat::PeerChatOperation::PrepareWake { .. }
        ) && !hello
            .capabilities
            .iter()
            .any(|c| c == pharos_protocol::peer_chat::WAKE_STAGE_CAPABILITY)
        {
            return Err(ReplicaRpcError::HostSession {
                code: HostSessionErrorCode::UnsupportedOperation,
                message: "peer cannot stage a scoped wake; no provider action submitted".into(),
            });
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ReplicaRpcError::Unreachable(
                "scoped Chat negotiation deadline expired before submission".into(),
            ));
        }
        let header = self.request_header(ReplicaRpcOperation::HostChatMember)?;
        let (_, body) = self
            .exchange(peer, header, Some(&request), remaining)
            .await?;
        let response: pharos_protocol::peer_chat::PeerChatResponse = decode_body(body)?;
        response.validate_for(&request).map_err(|_| {
            ReplicaRpcError::Invalid(
                "scoped Chat response owner/scope mismatch; inspect source before retrying a reply"
                    .into(),
            )
        })?;
        Ok(response)
    }

    /// Peer: host.session.query.v1
    pub async fn peer_host_session_query(
        &self,
        peer: PeerDial,
        request: HostSessionQueryRequest,
        timeout: Duration,
    ) -> Result<HostSessionQueryResponse, ReplicaRpcError> {
        request
            .validate()
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        let header = self.request_header(ReplicaRpcOperation::HostSessionQuery)?;
        let (_, body) = self.exchange(peer, header, Some(request), timeout).await?;
        let response: HostSessionQueryResponse = decode_body(body)?;
        response
            .validate()
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        Ok(response)
    }

    /// Peer: host.session.action.v1
    pub async fn peer_host_session_action(
        &self,
        peer: PeerDial,
        request: HostSessionActionRequest,
        timeout: Duration,
    ) -> Result<HostSessionActionResponse, ReplicaRpcError> {
        request
            .validate()
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        let started = std::time::Instant::now();
        let hello = self.peer_host_runtime_hello(peer.clone(), timeout).await?;
        require_durable_action_peer(&hello, &request.host_device_id)?;
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ReplicaRpcError::Unreachable(
                "action deadline expired during read-only negotiation; action was not submitted"
                    .into(),
            ));
        }
        let header = self.request_header(ReplicaRpcOperation::HostSessionAction)?;
        let (_, body) = self
            .exchange(peer, header, Some(request), remaining)
            .await?;
        let response: HostSessionActionResponse = decode_body(body)?;
        response
            .validate()
            .map_err(|body| ReplicaRpcError::HostSession {
                code: body.code,
                message: body.message,
            })?;
        Ok(response)
    }

    /// Peer: host.runtime.hello.v1
    pub async fn peer_host_runtime_hello(
        &self,
        peer: PeerDial,
        timeout: Duration,
    ) -> Result<HostRuntimeHello, ReplicaRpcError> {
        let header = self.request_header(ReplicaRpcOperation::HostRuntimeHello)?;
        let response = self.exchange(peer, header, None::<()>, timeout).await?;
        decode_body(response.1)
    }

    /// Peer: host.runtime.call.v1 (allowlisted delivery.submit-member).
    pub async fn peer_host_runtime_call(
        &self,
        peer: PeerDial,
        request: HostRuntimeCallRequest,
        timeout: Duration,
    ) -> Result<HostRuntimeCallResponse, ReplicaRpcError> {
        request.validate()?;
        let header = self.request_header(ReplicaRpcOperation::HostRuntimeCall)?;
        let response = self.exchange(peer, header, Some(request), timeout).await?;
        decode_body(response.1)
    }

    /// Peer: replica.sync.pull.v1
    pub async fn peer_sync_pull(
        &self,
        peer: PeerDial,
        request: ReplicaSyncPullRequest,
        timeout: Duration,
    ) -> Result<ReplicaSyncPullResponse, ReplicaRpcError> {
        let header = self.request_header(ReplicaRpcOperation::ReplicaSyncPull)?;
        let response = self.exchange(peer, header, Some(request), timeout).await?;
        decode_body(response.1)
    }

    /// Peer: replica.sync.push.v1
    pub async fn peer_sync_push(
        &self,
        peer: PeerDial,
        request: ReplicaSyncPushRequest,
        timeout: Duration,
    ) -> Result<ReplicaSyncPushResponse, ReplicaRpcError> {
        let header = self.request_header(ReplicaRpcOperation::ReplicaSyncPush)?;
        let response = self.exchange(peer, header, Some(request), timeout).await?;
        decode_body(response.1)
    }

    /// Insert a local message (used by sync push smoke / tests).
    pub async fn upsert_local_message(
        &self,
        message: SyncedMessage,
    ) -> Result<(), ReplicaRpcError> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| {
                ReplicaRpcError::Invalid("chat replica unavailable on node control".into())
            })?
            .lock()
            .await;
        store
            .upsert_message(&message_row(&message))
            .map_err(|e| ReplicaRpcError::Store(e.to_string()))
    }

    pub async fn upsert_local_channel(
        &self,
        channel: crate::SyncedChannel,
    ) -> Result<(), ReplicaRpcError> {
        self.store
            .as_ref()
            .ok_or_else(|| {
                ReplicaRpcError::Invalid("chat replica unavailable on node control".into())
            })?
            .lock()
            .await
            .upsert_channel(&channel)
            .map_err(|e| ReplicaRpcError::Store(e.to_string()))
    }

    /// Close this handle's iroh endpoint. Tests use it to simulate a Host
    /// going offline; production callers keep the handle alive for its process.
    pub async fn shutdown(&self) -> Result<(), ReplicaRpcError> {
        if let Some(tcp) = &self.tcp {
            tcp.close().await;
        }
        self.endpoint
            .close()
            .await
            .map_err(|error| ReplicaRpcError::Runtime(error.to_string()))
    }

    async fn exchange<B: Serialize>(
        &self,
        peer: PeerDial,
        header: ReplicaRpcHeader,
        body: Option<B>,
        timeout: Duration,
    ) -> Result<(ReplicaRpcHeader, Option<Vec<u8>>), ReplicaRpcError> {
        let authority = self.authority_snapshot()?;
        if header.trust_group_id != authority.trust_group_id
            || header.membership_epoch != authority.membership_epoch
        {
            return Err(ReplicaRpcError::Unreachable(
                "authority changed before submission; no request sent".into(),
            ));
        }
        Self::authorize_with(&authority, peer.endpoint_id)
            .map_err(|fault| ReplicaRpcError::Unauthorized(fault.message().into()))?;
        let body_bytes = match body {
            Some(value) => Some(serde_json::to_vec(&value)?),
            None => None,
        };
        let request = MeshTransportExchange {
            header: header.encode()?,
            body: body_bytes,
        };
        // Route selection is explicit. In particular, no uncertain operation is
        // retried through Iroh after TCP has started application output.
        let response = if let Some(address) = &peer.tcp_address {
            let tcp = self
                .tcp
                .as_ref()
                .ok_or_else(|| ReplicaRpcError::Unreachable("TCP transport is disabled".into()))?;
            self.tcp_attempts.fetch_add(1, Ordering::Relaxed);
            tcp.exchange(peer.endpoint_id, address, request, timeout)
                .await
                .map_err(|error| map_tcp_exchange_error(error, header.operation))?
        } else {
            self.iroh_attempts.fetch_add(1, Ordering::Relaxed);
            self.endpoint
                .exchange(&peer, request, timeout)
                .await
                .map_err(|error| map_exchange_error(error, header.operation))?
        };
        let response_header = ReplicaRpcHeader::decode(&response.header)?;
        response_header.validate_response_for(&header)?;
        if peer.tcp_address.is_some() {
            self.tcp_completed.fetch_add(1, Ordering::Relaxed);
        } else {
            self.iroh_completed.fetch_add(1, Ordering::Relaxed);
        }
        info!(
            route = if peer.tcp_address.is_some() { "tcp" } else { "iroh" },
            remote = %peer.endpoint_id, request_id = %header.request_id,
            operation = header.operation.as_str(),
            "mesh RPC exchange completed"
        );
        if response_header.disposition == pharos_protocol::ReplicaRpcDisposition::Error {
            let raw_code = response_header
                .error_code
                .clone()
                .unwrap_or_else(|| "peer-error".into());
            // Host session failures carry a structured body so callers can map
            // explicit codes (unauthorized / unknown-session / adapter-unavailable).
            if matches!(
                response_header.operation,
                ReplicaRpcOperation::HostSessionQuery
                    | ReplicaRpcOperation::HostSessionAction
                    | ReplicaRpcOperation::HostMachineQuery
                    | ReplicaRpcOperation::HostChatMember
            ) && let Some(body) = response.body.as_deref()
                && let Ok(error_body) = serde_json::from_slice::<HostSessionErrorBody>(body)
            {
                return Err(ReplicaRpcError::HostSession {
                    code: error_body.code,
                    message: error_body.message,
                });
            }
            if let Some(code) = HostSessionErrorCode::parse(&raw_code) {
                return Err(ReplicaRpcError::HostSession {
                    code,
                    message: raw_code,
                });
            }
            return Err(ReplicaRpcError::Runtime(raw_code));
        }
        Ok((response_header, response.body))
    }

    async fn handle_incoming(
        self: &Arc<Self>,
        request: MeshTransportExchange,
        remote: EndpointId,
    ) -> MeshTransportExchange {
        match self.dispatch(request, remote).await {
            Ok(exchange) => exchange,
            Err(err) => {
                warn!(error = %err, %remote, "replica rpc dispatch failed");
                let fallback = ReplicaRpcHeader {
                    version: 1,
                    request_id: uuid::Uuid::nil(),
                    operation: ReplicaRpcOperation::HostRuntimeHello,
                    trust_group_id: self.config.trust_group_id.clone(),
                    membership_epoch: self.config.membership_epoch,
                    disposition: pharos_protocol::ReplicaRpcDisposition::Error,
                    error_code: Some("dispatch-failed".into()),
                };
                MeshTransportExchange {
                    header: fallback.encode().unwrap_or_default(),
                    body: None,
                }
            }
        }
    }

    async fn dispatch(
        self: &Arc<Self>,
        request: MeshTransportExchange,
        remote: EndpointId,
    ) -> Result<MeshTransportExchange, ReplicaRpcError> {
        let header = ReplicaRpcHeader::decode(&request.header)?;
        let authority = match self.authority_snapshot() {
            Ok(authority) => authority,
            Err(_) => {
                return Ok(error_exchange_with_body(
                    &header,
                    HostSessionErrorBody::new(
                        HostSessionErrorCode::AdapterUnavailable,
                        "node authority update is pending",
                    ),
                ));
            }
        };
        if header.trust_group_id != authority.trust_group_id {
            return Ok(reject_or_error(
                &header,
                "trust-group-mismatch",
                HostSessionErrorBody::unauthorized("peer trust group does not match this host"),
            ));
        }
        if header.membership_epoch != authority.membership_epoch {
            return Ok(reject_or_error(
                &header,
                "membership-epoch-mismatch",
                HostSessionErrorBody::unauthorized(
                    "peer membership epoch does not match this host",
                ),
            ));
        }
        // Group/epoch values are public routing metadata, not proof of pairing.
        // Enforce the endpoint allowlist before every operation, including sync.
        if let Err(fault) = Self::authorize_with(&authority, remote) {
            self.audit_host_session(&header, remote, None, fault.code().as_str());
            return Ok(error_exchange_with_body(&header, fault.body()));
        }
        match header.operation {
            ReplicaRpcOperation::HostChatMember => {
                if authority.allowed.is_none() {
                    return Ok(error_exchange_with_body(
                        &header,
                        HostSessionErrorBody::unauthorized(
                            "scoped Chat requires explicit paired peers",
                        ),
                    ));
                }
                let call: pharos_protocol::peer_chat::PeerChatRequest =
                    match decode_required_body(request.body.as_deref()) {
                        Ok(value) => value,
                        Err(_) => {
                            return Ok(error_exchange_with_body(
                                &header,
                                HostSessionErrorBody::invalid("invalid scoped Chat request"),
                            ));
                        }
                    };
                if call.host_device_id != self.config.device_id || call.validate().is_err() {
                    return Ok(error_exchange_with_body(
                        &header,
                        HostSessionErrorBody::invalid("scoped Chat owner or request invalid"),
                    ));
                }
                let Some(handler) = authority.chat.as_ref() else {
                    return Ok(error_exchange_with_body(
                        &header,
                        HostSessionErrorBody::new(
                            HostSessionErrorCode::UnsupportedOperation,
                            "scoped Chat is not configured",
                        ),
                    ));
                };
                if matches!(
                    call.operation,
                    pharos_protocol::peer_chat::PeerChatOperation::PrepareWake { .. }
                ) && !handler.supports_wake_staging()
                {
                    return Ok(error_exchange_with_body(
                        &header,
                        HostSessionErrorBody::unsupported("scoped wake staging unavailable"),
                    ));
                }
                match handler
                    .request_from_peer(&remote.to_string(), call.clone())
                    .await
                {
                    Ok(response) if response.validate_for(&call).is_ok() => {
                        ok_exchange(&header, Some(response))
                    }
                    Ok(_) => Ok(error_exchange_with_body(
                        &header,
                        HostSessionErrorBody::new(
                            HostSessionErrorCode::Internal,
                            "invalid scoped Chat result",
                        ),
                    )),
                    Err(error) => Ok(error_exchange_with_body(&header, error.body())),
                }
            }
            ReplicaRpcOperation::HostMachineQuery => {
                let query: HostMachineQueryRequest =
                    match decode_required_body(request.body.as_deref()) {
                        Ok(query) => query,
                        Err(_) => {
                            return Ok(error_exchange_with_body(
                                &header,
                                HostSessionErrorBody::invalid("invalid machine query body"),
                            ));
                        }
                    };
                match authority
                    .machines
                    .query(&remote.to_string(), &header, query)
                    .await
                {
                    Ok(response) => {
                        self.audit_host_session(&header, remote, None, "ok");
                        ok_exchange(&header, Some(response))
                    }
                    Err(fault) => {
                        self.audit_host_session(&header, remote, None, fault.code().as_str());
                        Ok(error_exchange_with_body(&header, fault.body()))
                    }
                }
            }
            ReplicaRpcOperation::HostRuntimeHello => {
                let hello = self.hello_with_authority(&authority);
                ok_exchange(&header, Some(hello))
            }
            ReplicaRpcOperation::HostRuntimeCall => {
                let call: HostRuntimeCallRequest = decode_required_body(request.body.as_deref())?;
                call.validate()?;
                if call.host_device_id != self.config.device_id {
                    return Ok(error_exchange(&header, "runtime-identity-mismatch"));
                }
                let runtime = self.runtime.as_ref().ok_or_else(|| {
                    ReplicaRpcError::Runtime("runtime socket not configured".into())
                })?;
                let jsonrpc_response = runtime
                    .call_raw(&call.jsonrpc_request)
                    .map_err(|e| ReplicaRpcError::Runtime(e.to_string()))?;
                let response = HostRuntimeCallResponse {
                    host_device_id: self.config.device_id.clone(),
                    jsonrpc_response,
                };
                info!(%remote, "host.runtime.call forwarded");
                ok_exchange(&header, Some(response))
            }
            ReplicaRpcOperation::ReplicaSyncPull | ReplicaRpcOperation::ReplicaSyncPush => {
                dispatch_replica_sync(self.legacy_replication, self.store.as_deref(), &header, request.body.as_deref()).await
            }
            ReplicaRpcOperation::HostSessionQuery => {
                let request: HostSessionQueryRequest =
                    match decode_required_body(request.body.as_deref()) {
                        Ok(request) => request,
                        Err(error) => {
                            return Ok(error_exchange_with_body(
                                &header,
                                HostSessionFault::InvalidRequest(error.to_string()).body(),
                            ));
                        }
                    };
                let handle = Arc::clone(self);
                tokio::task::spawn_blocking(move || {
                    handle.dispatch_host_session_query(&header, request, remote, &authority)
                })
                .await
                .map_err(|_| ReplicaRpcError::Runtime("host Session callback failed".into()))?
            }
            ReplicaRpcOperation::HostSessionAction => {
                let request: HostSessionActionRequest =
                    match decode_required_body(request.body.as_deref()) {
                        Ok(request) => request,
                        Err(error) => {
                            return Ok(error_exchange_with_body(
                                &header,
                                HostSessionFault::InvalidRequest(error.to_string()).body(),
                            ));
                        }
                    };
                let handle = Arc::clone(self);
                tokio::task::spawn_blocking(move || {
                    handle.dispatch_host_session_action(&header, request, remote, &authority)
                })
                .await
                .map_err(|_| ReplicaRpcError::Runtime("host Session callback failed".into()))?
            }
        }
    }

    fn dispatch_host_session_query(
        &self,
        header: &ReplicaRpcHeader,
        request: HostSessionQueryRequest,
        remote: EndpointId,
        authority: &live_authority::LiveAuthority,
    ) -> Result<MeshTransportExchange, ReplicaRpcError> {
        let session_id = request.session_id.clone();
        let outcome = (|| {
            Self::authorize_with(authority, remote)?;
            let handler = self.host_session_handler()?;
            if request.host_device_id != self.config.device_id {
                return Err(HostSessionFault::InvalidRequest(
                    "hostDeviceId does not target this host".into(),
                ));
            }
            request
                .validate()
                .map_err(|body| HostSessionFault::InvalidRequest(body.message))?;
            handler.query(request)
        })();
        match outcome {
            Ok(response) => {
                self.audit_host_session(header, remote, session_id.as_deref(), "ok");
                ok_exchange(header, Some(response))
            }
            Err(fault) => {
                self.audit_host_session(
                    header,
                    remote,
                    session_id.as_deref(),
                    fault.code().as_str(),
                );
                Ok(error_exchange_with_body(header, fault.body()))
            }
        }
    }

    fn dispatch_host_session_action(
        &self,
        header: &ReplicaRpcHeader,
        request: HostSessionActionRequest,
        remote: EndpointId,
        authority: &live_authority::LiveAuthority,
    ) -> Result<MeshTransportExchange, ReplicaRpcError> {
        let session_id = Some(request.session_id.clone());
        let outcome = (|| {
            Self::authorize_with(authority, remote)?;
            let handler = self.host_session_handler()?;
            if request.host_device_id != self.config.device_id {
                return Err(HostSessionFault::InvalidRequest(
                    "hostDeviceId does not target this host".into(),
                ));
            }
            request
                .validate()
                .map_err(|body| HostSessionFault::InvalidRequest(body.message))?;
            self.actions
                .execute(&remote.to_string(), request, |request| {
                    handler.action(request.clone())
                })
        })();
        match outcome {
            Ok(response) => {
                self.audit_host_session(header, remote, session_id.as_deref(), "ok");
                ok_exchange(header, Some(response))
            }
            Err(fault) => {
                self.audit_host_session(
                    header,
                    remote,
                    session_id.as_deref(),
                    fault.code().as_str(),
                );
                Ok(error_exchange_with_body(header, fault.body()))
            }
        }
    }

    /// Enforce the configured paired-peer allowlist for every RPC operation.
    /// Standalone legacy handles with no configured list retain their explicit
    /// trust-group-only contract; normal backend startup always supplies a list.
    fn authorize_with(
        authority: &live_authority::LiveAuthority,
        remote: EndpointId,
    ) -> Result<(), HostSessionFault> {
        let Some(allowed) = authority.allowed.as_ref() else {
            return Ok(());
        };
        let remote = remote.to_string();
        if allowed.iter().any(|entry| entry == &remote) {
            Ok(())
        } else {
            Err(HostSessionFault::Unauthorized(
                "peer is not in this host's paired allowlist".into(),
            ))
        }
    }

    fn host_session_handler(&self) -> Result<&Arc<dyn HostSessionHandler>, HostSessionFault> {
        self.host_sessions.as_ref().ok_or_else(|| {
            HostSessionFault::Unsupported(
                "host session operations are not enabled on this host".into(),
            )
        })
    }

    fn audit_host_session(
        &self,
        header: &ReplicaRpcHeader,
        remote: EndpointId,
        session_id: Option<&str>,
        outcome: &str,
    ) {
        let remote_endpoint = remote.to_string();
        let audit = HostSessionAudit {
            operation: header.operation.as_str(),
            host_device_id: &self.config.device_id,
            remote_endpoint: &remote_endpoint,
            session_id,
            outcome,
        };
        info!("host session audit {}", audit.render());
    }
}

// Standard base64 for the fixed 32-byte Ed25519 public key.
fn base64_public_key(bytes: &[u8; 32]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(44);
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn ok_exchange<B: Serialize>(
    request: &ReplicaRpcHeader,
    body: Option<B>,
) -> Result<MeshTransportExchange, ReplicaRpcError> {
    let header = request.response_for().encode()?;
    let body = match body {
        Some(value) => Some(serde_json::to_vec(&value)?),
        None => None,
    };
    Ok(MeshTransportExchange { header, body })
}

fn error_exchange(request: &ReplicaRpcHeader, code: &str) -> MeshTransportExchange {
    MeshTransportExchange {
        header: request
            .error_for(code)
            .encode()
            .unwrap_or_else(|_| b"{}".to_vec()),
        body: None,
    }
}

/// Reject a request with a structured host session error body when the
/// operation belongs to the host session contract, else keep the legacy
/// opaque error code.
fn reject_or_error(
    request: &ReplicaRpcHeader,
    legacy_code: &str,
    body: HostSessionErrorBody,
) -> MeshTransportExchange {
    if matches!(
        request.operation,
        ReplicaRpcOperation::HostSessionQuery
            | ReplicaRpcOperation::HostSessionAction
            | ReplicaRpcOperation::HostMachineQuery
            | ReplicaRpcOperation::HostChatMember
    ) {
        error_exchange_with_body(request, body)
    } else {
        error_exchange(request, legacy_code)
    }
}

fn error_exchange_with_body(
    request: &ReplicaRpcHeader,
    body: HostSessionErrorBody,
) -> MeshTransportExchange {
    let header = request.error_for(body.code.as_str());
    MeshTransportExchange {
        header: header.encode().unwrap_or_else(|_| b"{}".to_vec()),
        body: serde_json::to_vec(&body).ok(),
    }
}

fn require_durable_action_peer(
    hello: &HostRuntimeHello,
    owner: &str,
) -> Result<(), ReplicaRpcError> {
    if hello.host_device_id != owner
        || hello.service != pharos_protocol::AGENT_RUNTIME_SERVICE
        || hello.protocol_version != pharos_protocol::AGENT_RUNTIME_PROTOCOL_VERSION
    {
        return Err(ReplicaRpcError::HostSession {
            code: HostSessionErrorCode::InvalidRequest,
            message:
                "peer hello does not identify the requested owner/runtime; action was not submitted"
                    .into(),
        });
    }
    if ![
        ACTION_CAPABILITY,
        pharos_protocol::host_session::DURABLE_ACTION_CAPABILITY,
    ]
    .iter()
    .all(|expected| hello.capabilities.iter().any(|value| value == expected))
    {
        return Err(ReplicaRpcError::HostSession { code: HostSessionErrorCode::UnsupportedOperation,
            message: "remote Host Session actions require durable receipt support; upgrade the owning backend; action was not submitted".into() });
    }
    Ok(())
}

fn map_tcp_exchange_error(error: MeshTcpError, operation: ReplicaRpcOperation) -> ReplicaRpcError {
    match error {
        MeshTcpError::BeforeSubmission(message) => ReplicaRpcError::Unreachable(message),
        // Read-only observations may reuse an authorized stale snapshot.
        MeshTcpError::OutcomeUnknown(message)
            if operation == ReplicaRpcOperation::HostMachineQuery =>
        {
            ReplicaRpcError::Unreachable(message)
        }
        other => ReplicaRpcError::Runtime(other.to_string()),
    }
}

fn map_exchange_error(error: MeshIrohError, operation: ReplicaRpcOperation) -> ReplicaRpcError {
    match error {
        MeshIrohError::Timeout => {
            ReplicaRpcError::Unreachable("timed out waiting for peer response".into())
        }
        MeshIrohError::Iroh(message) => ReplicaRpcError::Unreachable(message),
        MeshIrohError::Io(error) => ReplicaRpcError::Unreachable(error.to_string()),
        // A read interrupted inside PHM1 framing can reuse authorized stale
        // observations. Do not reclassify uncertain mutation acknowledgements
        // or infer that an interrupted action was never applied.
        MeshIrohError::Frame(pharos_iroh::FrameError::Io(error))
            if operation == ReplicaRpcOperation::HostMachineQuery =>
        {
            ReplicaRpcError::Unreachable(error.to_string())
        }
        other => ReplicaRpcError::Runtime(other.to_string()),
    }
}

/// Keep the store boundary independently testable without starting a network monitor.
async fn dispatch_replica_sync(
    enabled: bool,
    store: Option<&Mutex<ReplicaStore>>,
    header: &ReplicaRpcHeader,
    body: Option<&[u8]>,
) -> Result<MeshTransportExchange, ReplicaRpcError> {
    if !enabled { return Ok(error_exchange(header, "unsupported-operation")); }
    let Some(store) = store else { return Ok(error_exchange(header, "unsupported-operation")); };
    let store = store.lock().await;
    match header.operation {
        ReplicaRpcOperation::ReplicaSyncPull => {
            let pull = match body {
                Some(bytes) => serde_json::from_slice(bytes)?,
                None => ReplicaSyncPullRequest { conversation: None, cursor: None, limit: 256 },
            };
            let batch = store.sync_pull(&pull).map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
            ok_exchange(header, Some(batch))
        }
        ReplicaRpcOperation::ReplicaSyncPush => {
            let push: ReplicaSyncPushRequest = decode_required_body(body)?;
            let messages: Vec<_> = push.messages.iter().map(message_row).collect();
            let roots: Vec<_> = push.root_messages.iter().map(message_row).collect();
            store.apply_sync(&push.channels, &push.threads, &roots, &messages).map_err(|e| ReplicaRpcError::Store(e.to_string()))?;
            ok_exchange(header, Some(ReplicaSyncPushResponse { applied: push.messages.len() as u64 }))
        }
        _ => Err(ReplicaRpcError::Invalid("not a replica sync operation".into())),
    }
}

fn decode_body<T: serde::de::DeserializeOwned>(
    body: Option<Vec<u8>>,
) -> Result<T, ReplicaRpcError> {
    let bytes = body.ok_or_else(|| ReplicaRpcError::Invalid("missing body".into()))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn decode_required_body<T: serde::de::DeserializeOwned>(
    body: Option<&[u8]>,
) -> Result<T, ReplicaRpcError> {
    let bytes = body.ok_or_else(|| ReplicaRpcError::Invalid("missing body".into()))?;
    Ok(serde_json::from_slice(bytes)?)
}

pub(crate) fn synced_message(row: MessageRow) -> SyncedMessage {
    SyncedMessage {
        id: row.id,
        conversation: row.conversation,
        author_member_id: row.author_member_id,
        author_nick: row.author_nick,
        text: row.text,
        ts: row.ts,
        reply_to_message_id: row.reply_to_message_id,
        target_member_ids_json: row.target_member_ids_json,
        attachments_json: row.attachments_json,
    }
}

pub(crate) fn message_row(message: &SyncedMessage) -> MessageRow {
    MessageRow {
        id: message.id.clone(),
        conversation: message.conversation.clone(),
        author_member_id: message.author_member_id.clone(),
        author_nick: message.author_nick.clone(),
        text: message.text.clone(),
        ts: message.ts,
        reply_to_message_id: message.reply_to_message_id.clone(),
        target_member_ids_json: message.target_member_ids_json.clone(),
        attachments_json: message.attachments_json.clone(),
    }
}

#[cfg(test)]
mod transport_failure_tests {
    use super::*;
    use pharos_iroh::{MeshStreamFrame, MeshStreamFrameKind, encode_frame, read_frame};

    #[tokio::test]
    async fn scoped_replica_handler_rejects_all_store_reads_and_writes() {
        let root = tempfile::tempdir().unwrap();
        let store = Mutex::new(ReplicaStore::open_mesh_dir(root.path()).unwrap());
        store.lock().await.upsert_channel(&crate::SyncedChannel {channel_id:"private".into(),title:"original".into(),created_at:1.0,deleted:false}).unwrap();
        let pull = ReplicaRpcHeader::request(ReplicaRpcOperation::ReplicaSyncPull, "group", 1);
        let push = ReplicaRpcHeader::request(ReplicaRpcOperation::ReplicaSyncPush, "group", 1);
        let baseline = dispatch_replica_sync(true, Some(&store), &pull, None).await.unwrap();
        let mutation = serde_json::to_vec(&ReplicaSyncPushRequest {
            channels:vec![crate::SyncedChannel {channel_id:"private".into(),title:"forged".into(),created_at:1.0,deleted:true}],threads:vec![],root_messages:vec![],messages:vec![]
        }).unwrap();
        for (header, body) in [(&pull,None),(&push,Some(mutation.as_slice())),(&push,Some(b"invalid".as_slice()))] {
            let response = dispatch_replica_sync(false, Some(&store), header, body).await.unwrap();
            let response_header = ReplicaRpcHeader::decode(&response.header).unwrap();
            response_header.validate_response_for(header).unwrap();
            assert_eq!(response_header.error_code.as_deref(),Some("unsupported-operation"));
            assert!(response.body.is_none());
        }
        let after = dispatch_replica_sync(true, Some(&store), &pull, None).await.unwrap();
        assert_eq!(baseline.body, after.body, "refused sync cannot alter private Chat rows");
        // Negative control: the same body really mutates an explicitly legacy store.
        dispatch_replica_sync(true, Some(&store), &push, Some(&mutation)).await.unwrap();
        assert_ne!(baseline.body, dispatch_replica_sync(true, Some(&store), &pull, None).await.unwrap().body);
    }

    #[test]
    fn generic_action_support_does_not_promise_durable_execution() {
        let mut hello = HostRuntimeHello::local("owner");
        hello.capabilities = vec![ACTION_CAPABILITY.into()];
        assert!(matches!(
            require_durable_action_peer(&hello, "owner"),
            Err(ReplicaRpcError::HostSession {
                code: HostSessionErrorCode::UnsupportedOperation,
                ..
            })
        ));
        hello
            .capabilities
            .push(pharos_protocol::host_session::DURABLE_ACTION_CAPABILITY.into());
        assert!(require_durable_action_peer(&hello, "owner").is_ok());
        assert!(require_durable_action_peer(&hello, "other-owner").is_err());
        hello.capabilities.retain(|c| c != ACTION_CAPABILITY);
        assert!(require_durable_action_peer(&hello, "owner").is_err());
    }

    #[test]
    fn tcp_unknown_mutation_is_not_reported_as_unsent_or_unreachable() {
        for operation in [
            ReplicaRpcOperation::HostSessionAction,
            ReplicaRpcOperation::HostRuntimeCall,
            ReplicaRpcOperation::ReplicaSyncPush,
        ] {
            let error = map_tcp_exchange_error(
                MeshTcpError::OutcomeUnknown("response lost".into()),
                operation,
            );
            assert!(matches!(error, ReplicaRpcError::Runtime(_)), "{error}");
            assert!(error.to_string().contains("outcome is unknown"));
        }
        assert!(matches!(
            map_tcp_exchange_error(
                MeshTcpError::BeforeSubmission("connection refused".into()),
                ReplicaRpcOperation::HostSessionAction
            ),
            ReplicaRpcError::Unreachable(_)
        ));
        assert!(matches!(
            map_tcp_exchange_error(
                MeshTcpError::OutcomeUnknown("read response lost".into()),
                ReplicaRpcOperation::HostMachineQuery
            ),
            ReplicaRpcError::Unreachable(_)
        ));
    }

    #[tokio::test]
    async fn interrupted_response_is_unreachable_but_a_corrupt_frame_is_invalid() {
        let frame = MeshStreamFrame {
            kind: MeshStreamFrameKind::Response,
            header: b"header".to_vec(),
            body: Some(b"payload".to_vec()),
        };
        let mut truncated = encode_frame(&frame).unwrap();
        truncated.truncate(truncated.len() - 2);
        let interrupted = read_frame(&mut truncated.as_slice()).await.unwrap_err();
        assert!(
            matches!(
                map_exchange_error(
                    MeshIrohError::Frame(interrupted),
                    ReplicaRpcOperation::HostMachineQuery
                ),
                ReplicaRpcError::Unreachable(_)
            ),
            "disconnect while reading must retain authorized stale observations"
        );
        let uncertain_action = read_frame(&mut truncated.as_slice()).await.unwrap_err();
        assert!(
            matches!(
                map_exchange_error(
                    MeshIrohError::Frame(uncertain_action),
                    ReplicaRpcOperation::HostSessionAction
                ),
                ReplicaRpcError::Runtime(_)
            ),
            "an interrupted mutation acknowledgement must remain uncertain"
        );
        let mut corrupt = encode_frame(&frame).unwrap();
        corrupt[0] = 0;
        let invalid = read_frame(&mut corrupt.as_slice()).await.unwrap_err();
        assert!(
            !matches!(
                map_exchange_error(
                    MeshIrohError::Frame(invalid),
                    ReplicaRpcOperation::HostMachineQuery
                ),
                ReplicaRpcError::Unreachable(_)
            ),
            "invalid peer framing must not be treated as a disconnect"
        );
    }
}
