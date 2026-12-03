//! Mesh node + trust-group pairing for RFC-007 S3.
//!
//! Exposes helpers used by `pharos-mesh-node` and by agent-runtime wiring snippets.

mod daemon_lease;
mod lan_discovery;
pub use lan_discovery::{
    LAN_SERVICE_TYPE, LanAdvertisement, LanCandidate, LanDiscovery, LanDiscoveryError,
    LanDiscoveryStatus, LanObservation,
};
mod pairing;
mod pairing_issue;
mod pairing_join;
mod pairing_publish;
pub use daemon_lease::HostDaemonLease;
pub use pairing_issue::issue_node_invitation;
pub use pairing_join::{PairingJoinOutcome, join_invitation};
pub use pairing_publish::publish_acceptance;

pub use pairing::{
    IssueInvitationArgs, PairingError, TrustAcceptance, TrustInvitation, accept_invitation,
    decode_ticket, encode_ticket, issue_invitation, redeem_acceptance, verify_acceptance,
};
pub use pharos_iroh::{EndpointAddr, EndpointId, PHAROS_MESH_ALPN, PeerDial, TcpPeerAddress};
pub use pharos_replica::PairingReceipt;
pub use pharos_replica::{
    HostMachineFuture, HostMachineHandler, HostMachineService, HostRuntimeCallRequest,
    HostRuntimeCallResponse, HostRuntimeHello, HostSessionFault, HostSessionHandler,
    PeerChatFuture, PeerChatHandler, ReplicaHandle, ReplicaHandleConfig, ReplicaRpcError,
    ReplicaSyncPullRequest, ReplicaSyncPushRequest, ReplicaTransportStatus, ReplicaTrustState,
    SyncedMessage,
};

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MeshError {
    #[error("pairing: {0}")]
    Pairing(#[from] PairingError),
    #[error("replica: {0}")]
    Replica(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshNodeIdentity {
    pub device_id: String,
    pub display_name: String,
    pub trust_group_id: String,
    pub membership_epoch: u64,
    pub signing_public_key_b64: String,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshPeerRecord {
    pub device_id: String,
    pub endpoint_id: String,
    pub display_name: String,
    pub roles: Vec<String>,
    #[serde(default)]
    pub endpoint_addr_json: Option<String>,
    /// Address hint only: TLS still verifies endpoint_id. None selects Iroh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_address: Option<TcpPeerAddress>,
}

/// TCP listener configuration in the existing mesh profile, not a second registry.
/// Missing configuration chooses an ephemeral IPv4 port. The actual port is
/// available from transport_status; automatic Bonjour advertising is separate.
/// A stable port can be chosen with tcp-listen.json.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshTcpListenConfig {
    pub listen: std::net::SocketAddr,
}
pub fn load_tcp_listen(data_dir: &Path) -> Result<std::net::SocketAddr, MeshError> {
    let path = data_dir.join("tcp-listen.json");
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice::<MeshTcpListenConfig>(&bytes)?.listen),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(std::net::SocketAddr::from(([0, 0, 0, 0], 0)))
        }
        Err(error) => Err(error.into()),
    }
}

/// Initialize a new trust group + device identity under `data_dir`.
/// Existing or partially written identity material is never overwritten.
pub fn init_node(
    data_dir: &std::path::Path,
    display_name: &str,
) -> Result<(MeshNodeIdentity, ed25519_dalek::SigningKey), MeshError> {
    let _lock = lock_identity(data_dir)?;
    reject_node_root(data_dir)?;
    init_node_locked(data_dir, display_name, false)
}

/// Open the existing mesh identity, or initialize a genuinely new node.
/// A restart cannot rename the owner or silently repair corrupt/partial trust
/// material by minting a different identity. The same lock serializes creators
/// across threads and backend processes.
pub fn load_or_init_node(
    data_dir: &Path,
    display_name: &str,
) -> Result<MeshNodeIdentity, MeshError> {
    let _lock = lock_identity(data_dir)?;
    reject_node_root(data_dir)?;
    if pharos_replica::authority_material_exists(&data_dir.join("node-identity.json"))?
        && !pharos_replica::authority_material_exists(&data_dir.join("replica.sqlite3"))?
    {
        return Err(MeshError::Replica(
            "identity without legacy authority requires explicit recovery".into(),
        ));
    }
    pairing_join::recover_locked(data_dir)?;
    pairing_publish::recover_locked(data_dir)?;
    if !data_dir.join("node-identity.json").try_exists()?
        && !data_dir.join("signing.key").try_exists()?
    {
        if data_dir.join("peers.json").try_exists()? {
            return Err(MeshError::Replica(
                "paired node is missing its identity".into(),
            ));
        }
        return init_node_locked(data_dir, display_name, false).map(|(identity, _)| identity);
    }
    let identity = load_identity(data_dir)?;
    let signing = load_signing_key(data_dir)?;
    let expected = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        signing.verifying_key().as_bytes(),
    );
    if identity.device_id.trim().is_empty()
        || identity.device_id == "local"
        || identity.trust_group_id.trim().is_empty()
        || identity.membership_epoch == 0
        || identity.signing_public_key_b64 != expected
    {
        return Err(MeshError::Replica(
            "invalid or mismatched node identity".into(),
        ));
    }
    Ok(identity)
}

fn reject_node_root(data_dir: &Path) -> Result<(), MeshError> {
    if pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_CONFIGURATION_FENCE),
    )? || pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_AUTHORITY_DB),
    )? || pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_MODE_MARKER),
    )? {
        return Err(MeshError::Replica(
            "node authority root cannot be opened in legacy mode".into(),
        ));
    }
    Ok(())
}

/// Open a fresh isolated Node authority; legacy roots require an explicit offline cutover.
pub fn load_or_init_node_control(
    data_dir: &Path,
    display_name: &str,
) -> Result<MeshNodeIdentity, MeshError> {
    let _lock = lock_identity(data_dir)?;
    load_or_init_node_control_locked(data_dir, display_name)
}

/// Hold Node configuration stable while its control transport is active.
/// Existing pairing/identity mutations fail busy rather than waiting or
/// changing authority behind the running endpoint. Read-only access is free.
pub struct NodeConfigurationFence {
    _file: std::fs::File,
}
impl Drop for NodeConfigurationFence {
    fn drop(&mut self) {
        // A concurrent Unix fork can temporarily duplicate this descriptor
        // before exec closes it. Release when the owning guard ends, rather
        // than letting that unrelated child extend Node's configuration fence.
        let _ = self._file.unlock();
    }
}

#[cfg(all(test, unix))]
mod configuration_fence_tests {
    use super::NodeConfigurationFence;

    #[test]
    fn owner_drop_releases_fence_even_with_a_duplicated_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fence");
        let open = || {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)
                .unwrap()
        };
        let file = open();
        file.try_lock().unwrap();
        let copy = file.try_clone().unwrap();
        let fence = NodeConfigurationFence { _file: file };
        let other = open();
        assert!(other.try_lock_shared().is_err());
        drop(fence);
        other
            .try_lock_shared()
            .expect("only the owning guard controls the fence lifetime");
        // Keep the duplicate alive until after the assertion, like a child
        // between fork and exec. Closing only the owner used to leave it busy.
        drop(copy);
    }
}

pub fn load_or_init_node_control_fenced(
    data_dir: &Path,
    display_name: &str,
) -> Result<(MeshNodeIdentity, NodeConfigurationFence), MeshError> {
    let _identity = lock_identity_unfenced(data_dir)?;
    // The identity lock prevents writers from entering during the one fresh
    // initialization, before the persistent fence file is created.
    if !has_durable_node_material(data_dir)? {
        let identity = load_or_init_node_control_locked(data_dir, display_name)?;
        let fence = open_node_configuration_fence(data_dir)?;
        fence
            .try_lock()
            .map_err(|e| MeshError::Replica(format!("Node configuration busy: {e}")))?;
        return Ok((identity, NodeConfigurationFence { _file: fence }));
    }
    if !pharos_replica::authority_material_exists(&data_dir.join(pharos_replica::NODE_MODE_MARKER))?
        || !pharos_replica::authority_material_exists(
            &data_dir.join(pharos_replica::NODE_AUTHORITY_DB),
        )?
        || pharos_replica::authority_material_exists(&data_dir.join("replica.sqlite3"))?
        || pharos_replica::authority_material_exists(&data_dir.join("mesh"))?
    {
        return Err(MeshError::Replica(
            "incomplete or legacy authority requires explicit recovery".into(),
        ));
    }
    let fence = open_node_configuration_fence(data_dir)?;
    fence
        .try_lock()
        .map_err(|e| MeshError::Replica(format!("Node configuration busy: {e}")))?;
    let identity = load_or_init_node_control_locked(data_dir, display_name)?;
    Ok((identity, NodeConfigurationFence { _file: fence }))
}

fn load_or_init_node_control_locked(
    data_dir: &Path,
    display_name: &str,
) -> Result<MeshNodeIdentity, MeshError> {
    let node_path = data_dir.join(pharos_replica::NODE_AUTHORITY_DB);
    if data_dir.join("replica.sqlite3").try_exists()? || data_dir.join("mesh").try_exists()? {
        return Err(MeshError::Replica(
            "legacy mixed root requires explicit offline cutover".into(),
        ));
    }
    if !node_path.try_exists()? {
        if has_durable_node_material(data_dir)? {
            return Err(MeshError::Replica(
                "existing identity without node authority requires explicit recovery".into(),
            ));
        }
        return init_node_locked(data_dir, display_name, true).map(|(identity, _)| identity);
    }
    pairing_join::recover_locked(data_dir)?;
    pairing_publish::recover_locked(data_dir)?;
    let identity = load_identity(data_dir)?;
    let signing = load_signing_key(data_dir)?;
    let key = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        signing.verifying_key().as_bytes(),
    );
    if identity.device_id.trim().is_empty()
        || identity.device_id == "local"
        || identity.trust_group_id.trim().is_empty()
        || identity.membership_epoch == 0
        || identity.signing_public_key_b64 != key
    {
        return Err(MeshError::Replica(
            "invalid or mismatched node identity".into(),
        ));
    }
    let store = pharos_replica::AuthorityStore::open_existing(data_dir)
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    let group = store
        .get_trust_group(&identity.trust_group_id)
        .map_err(|e| MeshError::Replica(e.to_string()))?
        .ok_or_else(|| MeshError::Replica("node trust group missing".into()))?;
    let devices = store
        .list_device_identities()
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    if u64::try_from(group.membership_epoch).ok() != Some(identity.membership_epoch)
        || !devices
            .iter()
            .any(|d| d.device_id == identity.device_id && d.public_key_pem == key)
    {
        return Err(MeshError::Replica(
            "node identity differs from persisted authority".into(),
        ));
    }
    Ok(identity)
}

struct IdentityGuard {
    _identity: std::fs::File,
    _node_configuration: Option<std::fs::File>,
}

fn lock_identity_unfenced(data_dir: &Path) -> Result<std::fs::File, MeshError> {
    std::fs::create_dir_all(data_dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join("identity.lock"))?;
    file.lock()?;
    Ok(file)
}
fn open_node_configuration_fence(data_dir: &Path) -> Result<std::fs::File, MeshError> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(data_dir.join(pharos_replica::NODE_CONFIGURATION_FENCE))?)
}
fn lock_identity(data_dir: &Path) -> Result<IdentityGuard, MeshError> {
    let identity = lock_identity_unfenced(data_dir)?;
    let node = pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_MODE_MARKER),
    )? || pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_AUTHORITY_DB),
    )? || pharos_replica::authority_material_exists(
        &data_dir.join(pharos_replica::NODE_CONFIGURATION_FENCE),
    )?;
    let node_configuration = if node {
        let file = open_node_configuration_fence(data_dir)?;
        file.try_lock_shared().map_err(|_| {
            MeshError::Replica(
                "Node configuration busy; stop Node before changing pairing or identity".into(),
            )
        })?;
        Some(file)
    } else {
        None
    };
    Ok(IdentityGuard {
        _identity: identity,
        _node_configuration: node_configuration,
    })
}

fn write_new_identity_file(path: &Path, bytes: &[u8]) -> Result<(), MeshError> {
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn init_node_locked(
    data_dir: &Path,
    display_name: &str,
    node_only: bool,
) -> Result<(MeshNodeIdentity, ed25519_dalek::SigningKey), MeshError> {
    if has_durable_node_material(data_dir)? {
        return Err(MeshError::Replica(
            "node identity exists or durable node material requires explicit identity recovery"
                .into(),
        ));
    }
    if node_only {
        write_new_identity_file(
            &data_dir.join(pharos_replica::NODE_MODE_MARKER),
            pharos_replica::NODE_MODE_CONTENT,
        )?;
    }
    let signing = ed25519_dalek::SigningKey::generate(&mut rand::rngs::OsRng);
    let device_id = uuid::Uuid::new_v4().to_string();
    let trust_group_id = uuid::Uuid::new_v4().to_string();
    let identity = MeshNodeIdentity {
        device_id: device_id.clone(),
        display_name: display_name.to_string(),
        trust_group_id: trust_group_id.clone(),
        membership_epoch: 1,
        signing_public_key_b64: base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            signing.verifying_key().as_bytes(),
        ),
        roles: if node_only {
            vec!["controller".into(), "host".into()]
        } else {
            vec!["controller".into(), "host".into(), "replica".into()]
        },
    };
    let store = if node_only {
        pharos_replica::AuthorityStore::Node(
            pharos_replica::NodeStore::open(&data_dir.join(pharos_replica::NODE_AUTHORITY_DB))
                .map_err(|e| MeshError::Replica(e.to_string()))?,
        )
    } else {
        pharos_replica::AuthorityStore::Legacy(
            pharos_replica::ReplicaStore::open_mesh_dir(data_dir)
                .map_err(|e| MeshError::Replica(e.to_string()))?,
        )
    };
    write_new_identity_file(&data_dir.join("signing.key"), &signing.to_bytes())?;
    write_new_identity_file(
        &data_dir.join("node-identity.json"),
        &serde_json::to_vec_pretty(&identity)?,
    )?;
    store
        .upsert_trust_group(&trust_group_id, 1, "{}")
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    store
        .pin_device_identity(
            &device_id,
            &identity.signing_public_key_b64,
            &serde_json::json!({
                "displayName": display_name,
                "roles": identity.roles,
            })
            .to_string(),
        )
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    Ok((identity, signing))
}

// A missing identity/key pair does not make a previously registered node new.
// Keep orphaned transport keys, stores, SQLite recovery files and the legacy
// nested replica intact. lstat also recognizes dangling links to a lost volume;
// other IO errors must propagate instead of silently authorizing a new ID.
fn has_durable_node_material(data_dir: &Path) -> Result<bool, std::io::Error> {
    for name in [
        "node-identity.json",
        "signing.key",
        "peers.json",
        "iroh-secret.key",
        pharos_replica::NODE_AUTHORITY_DB,
        pharos_replica::NODE_MODE_MARKER,
        pharos_replica::NODE_CONFIGURATION_FENCE,
        "replica.sqlite3",
        "replica.sqlite3-wal",
        "replica.sqlite3-shm",
        "replica.sqlite3-journal",
        "action-receipts.sqlite3",
        "action-receipts.sqlite3-wal",
        "action-receipts.sqlite3-shm",
        "action-receipts.sqlite3-journal",
        "mesh",
    ] {
        match std::fs::symlink_metadata(data_dir.join(name)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

pub fn load_identity(data_dir: &std::path::Path) -> Result<MeshNodeIdentity, MeshError> {
    let bytes = std::fs::read(data_dir.join("node-identity.json"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn load_signing_key(
    data_dir: &std::path::Path,
) -> Result<ed25519_dalek::SigningKey, MeshError> {
    let bytes = std::fs::read(data_dir.join("signing.key"))?;
    if bytes.len() != 32 {
        return Err(MeshError::Replica(format!(
            "signing.key must be 32 bytes, got {}",
            bytes.len()
        )));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(ed25519_dalek::SigningKey::from_bytes(&key))
}

pub fn save_peer(data_dir: &std::path::Path, peer: &MeshPeerRecord) -> Result<(), MeshError> {
    validate_peer_record(peer)?;
    let _lock = lock_identity(data_dir)?;
    pairing_join::recover_locked(data_dir)?;
    pairing_publish::recover_locked(data_dir)?;
    save_peer_locked(data_dir, peer)
}

/// Change routing metadata only for an already admitted, unchanged peer.
/// The read/check/write is under the same identity lock; revoked peers or roles
/// can never be recreated by an old signed acceptance plus a fresh address.
pub fn update_peer_contact(
    data_dir: &Path,
    owner: &str,
    expected_roles: &[String],
    dial: &PeerDial,
) -> Result<(), MeshError> {
    let address = dial
        .validated_addr()
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    if let Some(tcp) = &dial.tcp_address {
        tcp.validate()
            .map_err(|e| MeshError::Replica(e.to_string()))?;
    }
    let _lock = lock_identity(data_dir)?;
    pairing_join::recover_locked(data_dir)?;
    pairing_publish::recover_locked(data_dir)?;
    let peers = load_peers(data_dir)?;
    let mut peer = peers
        .into_iter()
        .find(|peer| peer.device_id == owner)
        .ok_or_else(|| MeshError::Replica("contact requires a currently admitted peer".into()))?;
    let mut roles = peer.roles.clone();
    roles.sort();
    let mut expected = expected_roles.to_vec();
    expected.sort();
    if peer.endpoint_id != dial.endpoint_id.to_string() || roles != expected {
        return Err(MeshError::Replica(
            "peer authority changed; contact update refused".into(),
        ));
    }
    peer.endpoint_addr_json = Some(serde_json::to_string(&address)?);
    peer.tcp_address = dial.tcp_address.clone();
    save_peer_locked(data_dir, &peer)
}

fn save_peer_locked(data_dir: &Path, peer: &MeshPeerRecord) -> Result<(), MeshError> {
    let canonical = validate_peer_record(peer)?;
    if data_dir.join("node-identity.json").exists()
        && load_identity(data_dir)?.device_id == peer.device_id
    {
        return Err(MeshError::Replica(
            "cannot register this node as its own peer".into(),
        ));
    }
    let path = data_dir.join("peers.json");
    let mut peers = load_peers(data_dir)?;
    let mut owners = std::collections::BTreeSet::new();
    let mut endpoints = std::collections::BTreeSet::new();
    for known in &peers {
        let endpoint = validate_peer_record(known)?;
        if !owners.insert(known.device_id.as_str()) || !endpoints.insert(endpoint.clone()) {
            return Err(MeshError::Replica(
                "ambiguous paired directory requires explicit reconciliation".into(),
            ));
        }
        if known.device_id == peer.device_id && endpoint != canonical {
            return Err(MeshError::Replica(
                "paired endpoint identity changed; explicit recovery required".into(),
            ));
        }
        if known.device_id != peer.device_id && endpoint == canonical {
            return Err(MeshError::Replica(
                "paired endpoint already belongs to another device".into(),
            ));
        }
    }
    let mut peer = peer.clone();
    peer.endpoint_id = canonical;
    peers.retain(|p| p.device_id != peer.device_id);
    peers.push(peer);
    // Serialize writers and atomically replace a complete, private snapshot.
    // Never truncate the last valid directory before the new one is durable.
    let temporary = data_dir.join(format!("peers.{}.tmp", uuid::Uuid::new_v4().simple()));
    write_new_identity_file(&temporary, &serde_json::to_vec_pretty(&peers)?)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary); // Only our create_new-owned file.
        return Err(error.into());
    }
    std::fs::File::open(data_dir)?.sync_all()?;
    Ok(())
}

fn validate_peer_record(peer: &MeshPeerRecord) -> Result<String, MeshError> {
    if peer.device_id.trim().is_empty()
        || peer.device_id.trim() != peer.device_id
        || peer.device_id == "local"
        || peer.device_id.len() > 512
        || peer.device_id.chars().any(char::is_control)
    {
        return Err(MeshError::Replica("invalid paired device identity".into()));
    }
    let endpoint_id = peer
        .endpoint_id
        .parse::<EndpointId>()
        .map_err(|_| MeshError::Replica("invalid paired endpoint identity".into()))?;
    if let Some(address) = &peer.tcp_address {
        address
            .validate()
            .map_err(|e| MeshError::Replica(e.to_string()))?;
    }
    let addr = peer
        .endpoint_addr_json
        .as_deref()
        .map(serde_json::from_str::<EndpointAddr>)
        .transpose()
        .map_err(|_| MeshError::Replica("invalid paired endpoint address".into()))?;
    PeerDial {
        endpoint_id,
        addr,
        tcp_address: peer.tcp_address.clone(),
    }
    .validated_addr()
    .map_err(|_| MeshError::Replica("paired address targets another endpoint".into()))?;
    Ok(endpoint_id.to_string())
}

pub fn load_peers(data_dir: &std::path::Path) -> Result<Vec<MeshPeerRecord>, MeshError> {
    let path = data_dir.join("peers.json");
    if !path.exists() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// Paired-peer endpoint IDs recorded in `peers.json`.
///
/// Used as the host session allowlist: once a Host has paired peers, only they
/// may query/act on its sessions. An absent/empty peer list keeps the legacy
/// trust-group + membership-epoch authorization.
pub fn paired_peer_endpoint_ids(
    data_dir: &std::path::Path,
) -> Result<Option<Vec<String>>, MeshError> {
    let peers = load_peers(data_dir)?;
    let ids: Vec<String> = peers
        .into_iter()
        .map(|peer| peer.endpoint_id)
        .filter(|id| !id.is_empty())
        .collect();
    Ok(if ids.is_empty() { None } else { Some(ids) })
}

pub async fn open_handle(
    data_dir: PathBuf,
    runtime_socket: Option<PathBuf>,
    relay_disabled: bool,
) -> Result<Arc<ReplicaHandle>, MeshError> {
    open_handle_with_host_sessions(data_dir, runtime_socket, relay_disabled, None).await
}

/// Open a replica handle that also serves cross-host session queries/actions
/// through `handler` to the local SessionService.
pub async fn open_handle_with_host_sessions(
    data_dir: PathBuf,
    runtime_socket: Option<PathBuf>,
    relay_disabled: bool,
    handler: Option<Arc<dyn HostSessionHandler>>,
) -> Result<Arc<ReplicaHandle>, MeshError> {
    open_handle_with_services(data_dir, runtime_socket, relay_disabled, handler, None).await
}

/// Use the same paired identity/transport for Sessions and read-only machine
/// observations. Machine reads require an actual paired endpoint allowlist.
pub async fn open_handle_with_services(
    data_dir: PathBuf,
    runtime_socket: Option<PathBuf>,
    relay_disabled: bool,
    session_handler: Option<Arc<dyn HostSessionHandler>>,
    machine_handler: Option<Arc<dyn HostMachineHandler>>,
) -> Result<Arc<ReplicaHandle>, MeshError> {
    let identity = load_identity(&data_dir)?;
    let allowed_peer_endpoint_ids = paired_peer_endpoint_ids(&data_dir)?;
    let tcp_bind = allowed_peer_endpoint_ids
        .as_ref()
        .map(|_| load_tcp_listen(&data_dir))
        .transpose()?;
    ReplicaHandle::open(ReplicaHandleConfig {
        data_dir,
        device_id: identity.device_id,
        trust_group_id: identity.trust_group_id,
        membership_epoch: identity.membership_epoch,
        runtime_socket,
        relay_disabled,
        tcp_bind,
        host_session_handler: session_handler,
        host_machine_handler: machine_handler,
        host_chat_handler: None,
        allowed_peer_endpoint_ids,
    })
    .await
    .map_err(|e| MeshError::Replica(e.to_string()))
}
