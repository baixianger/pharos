//! Session service for RFC-007 stream S2.
//!
//! Consumes vendor drivers as [`pharos_agent_session::SessionAdapter`] (`dyn`).
//! Emits [`pharos_api::ClientEvent`] shapes for S4 WS bridging.
//!
//! Cross-host (mesh) support:
//! - [`host_bridge`] — callee side: serves another host's `host.session.*`
//!   queries/actions from the local [`SessionService`].
//! - [`remote`] — caller side: [`MeshRemoteHostSessionSource`] queries/actions
//!   another host over the Peer RPC contract and namespaces its session ids as
//!   `peer:<host>:<session>`.

mod error;
mod events;
pub mod host_bridge;
pub mod lifecycle_store;
pub mod remote;
mod service;
pub mod surface;
pub mod surface_service;
pub mod surface_sha256;
pub mod surface_store;

pub use error::SessionError;
pub use events::{
    EventSink, RecordingEventSink, emit_approval_required, emit_approval_resolved, emit_progress,
};
pub use host_bridge::SessionServiceHostHandler;
pub use lifecycle_store::{
    ChannelKanbanCardPatch, ChannelKanbanCardRecord, DiscoveredSessionRecord, IdempotencyMatch,
    LifecycleRecord, LifecycleStore, SessionMetadataRecord, SessionQueueRecord,
    read_agy_conversation_summaries,
};
pub use remote::{
    MeshRemoteHostSessionSource, REMOTE_SESSION_PREFIX, RemoteSessionSource, is_remote_session_id,
    remote_session_id, split_remote_session_id,
};
pub use service::{AdapterSessionService, ArchivedFilter, SessionService};
pub use surface::{
    HIGH_FREQUENCY_SECTIONS, MAX_UPDATES_PER_TURN_SECOND, SurfaceProjection,
    SurfaceProjectionError, SurfaceUpdate,
};
pub use surface_service::{
    DEFAULT_COMMAND_PAGE_BYTES, DEFAULT_TREE_DEPTH, MAX_COMMAND_PAGE_BYTES,
    MAX_INLINE_CONTENT_BYTES, MAX_TREE_DEPTH, MAX_TREE_ENTRIES, SurfaceContent, SurfaceHub,
    SurfaceImage, SurfaceServiceError, SurfaceUpdateNotice, TerminalNotice,
};
pub use surface_store::{
    CommandAppend, CommandOutput, CommandRecord, StoredArtifact, SurfaceArtifactManifest,
    SurfaceArtifactRecord, SurfaceIndex, SurfaceIndexEntry, SurfaceStore, SurfaceStoreError,
    SurfaceStoreLimits, TerminalAppend, TerminalIndex, TerminalStream, TerminalStreamRecord,
    encode_component,
};
