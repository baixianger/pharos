//! Provider-neutral contracts used by Pharos Session adapters.

pub mod delivery;
pub mod discovery;
pub mod ephemeral;
pub mod error;
pub mod process;
mod process_identity;
pub mod http_host;
pub mod http_worker;
pub mod session;

/// Stable digest for binding a local request ID to its exact prompt.
pub fn request_fingerprint(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub use delivery::{DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt};
pub use discovery::DiscoverySourceSpec;
pub use ephemeral::{
    ApprovalHandle, ClaimedEphemeralRun, ClaudeEphemeral, CodexEphemeral, CursorEphemeral,
    DispatchEphemeralRequest, EPHEMERAL_OPERATION, EphemeralBrief, EphemeralBriefWire,
    EphemeralObjective, EphemeralProgress, EphemeralResult, EphemeralRunRecord,
    EphemeralRunRequest, EphemeralStatus, EphemeralVendor, FakeEphemeral, MemoryEphemeralHub,
    OBJECTIVE_MARKER, OpenCodeEphemeral, ProcessOwnership, StructuredReport, ThreadMessage,
    VendorCapabilities, VendorRunOutput, execute_claimed_on_hub, format_final_message,
    format_progress_card, parse_structured_report, render_brief, resolve_on_path, run_ephemeral,
};
pub use error::{AdapterError, SendFailureStage};
pub use session::{
    InterruptOutcome, NativeReplyDelivery, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
