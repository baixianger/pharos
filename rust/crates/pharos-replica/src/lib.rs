//! Replica SQLite + Peer RPC surface used by S1 delivery, S2 host.runtime.call
//! and cross-host session query/action.
//!
//! `ReplicaHandle` is the stable interface other streams should depend on.

mod action_receipts;
mod authority_store;
mod handle;
mod host_machine;
mod host_session;
mod node_store;
mod pairing_joins;
mod pairing_receipts;
mod rpc;
mod runtime_client;
mod store;

pub use authority_store::{
    AuthorityStore, NODE_AUTHORITY_DB, NODE_CONFIGURATION_FENCE, NODE_MODE_CONTENT,
    NODE_MODE_MARKER, authority_material_exists,
};
pub use handle::{ReplicaHandle, ReplicaHandleConfig, ReplicaTransportStatus, ReplicaTrustState};
pub use host_machine::{HostMachineFuture, HostMachineHandler, HostMachineService};
pub use host_session::{
    ActionReplayCache, HostSessionAudit, HostSessionFault, HostSessionHandler, ReplayCheck,
};
pub use node_store::NodeStore;
pub use pairing_joins::{PairingJoinRecord, PairingJoinRegistration};
pub use pairing_receipts::{PairingPublication, PairingReceipt, PairingRegistration};
pub use pharos_iroh::{EndpointAddr, EndpointId, PeerDial};
pub use rpc::{
    HostRuntimeCallRequest, HostRuntimeCallResponse, HostRuntimeHello, ReplicaMessageCursor,
    ReplicaRpcError, ReplicaRpcHeader, ReplicaSyncPullRequest, ReplicaSyncPullResponse,
    ReplicaSyncPushRequest, ReplicaSyncPushResponse, SyncedChannel, SyncedMessage, SyncedThread,
};
pub use runtime_client::{RuntimeClient, RuntimeClientError};
pub use store::{DeviceIdentityRow, ReplicaStore, ReplicaStoreError, TrustGroupRow};

pub type PeerChatFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<pharos_protocol::peer_chat::PeerChatResponse, HostSessionFault>,
            > + Send
            + 'a,
    >,
>;
pub trait PeerChatHandler: Send + Sync {
    fn supports_wake_staging(&self) -> bool {
        false
    }
    /// The endpoint is authenticated by the paired transport, never body data.
    fn request_from_peer(
        &self,
        _peer: &str,
        request: pharos_protocol::peer_chat::PeerChatRequest,
    ) -> PeerChatFuture<'_> {
        self.request(request)
    }

    fn request(&self, request: pharos_protocol::peer_chat::PeerChatRequest) -> PeerChatFuture<'_>;
}
