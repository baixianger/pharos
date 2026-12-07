//! Pharos Agy adapter (RFC-007 stream S5c).
//!
//! Provides:
//! - [`SessionAdapter`] / [`DeliveryWorker`] traits (**mirrored** from S5a
//!   `pharos-codex-adapter`; contract-bump proposal for Phase 0.x)
//! - [`AgySessionAdapter`] over Antigravity CLI ACP (`agy acp --stdio`)

pub mod agy;
pub mod delivery;
pub mod discovery;
pub mod error;
pub mod resolve;
pub mod session;
pub mod surface_ingest;
pub mod transport;

pub use agy::{AgySessionAdapter, msg_test_root};
pub use delivery::{DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt};
pub use discovery::{
    AgyDiscoveredSession, SUMMARY_DATABASE_PATHS, discovery_spec, read_conversation_summaries,
    resume_command,
};
pub use error::AdapterError;
pub use resolve::resolve_agy_executable;
pub use session::{
    InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn,
    TurnOutcome, TurnStatus,
};
pub use surface_ingest::{
    AgySurfaceMapper, ingest_agy_acp_events, ingest_agy_headless_events, ingest_agy_statusline,
};
pub use transport::{AcpSpawnOptions, AcpTransport};
