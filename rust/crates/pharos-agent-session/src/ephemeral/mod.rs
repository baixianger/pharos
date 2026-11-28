//! Ephemeral headless member runner (ADR-0019).
//!
//! Node owns vendor processes, injects a task brief, accepts only a structured
//! report, retries once on undelivered, and tears down on deliver (T3 busy /
//! approval guards, stricter than warm idle).

mod adapters;
mod brief;
mod guard;
mod hub;
mod node_bridge;
mod objective;
mod report;
mod runner;
mod thread_cards;

pub use adapters::{
    ClaudeEphemeral, CodexEphemeral, CursorEphemeral, FakeEphemeral, OpenCodeEphemeral,
    resolve_on_path,
};
pub use brief::{EphemeralBrief, REPORT_FORMAT_INSTRUCTIONS, render_brief};
pub use guard::{ApprovalHandle, ProcessOwnership};
pub use hub::{
    ClaimedEphemeralRun, DispatchEphemeralRequest, EphemeralRunRecord, MemoryEphemeralHub,
    ThreadMessage,
};
pub use node_bridge::execute_claimed_on_hub;
pub use objective::{
    EPHEMERAL_OPERATION, EphemeralBriefWire, EphemeralObjective, OBJECTIVE_MARKER,
};
pub use report::{
    StructuredReport, parse_structured_report, parse_structured_report_from_stream_json,
};
pub use runner::{
    EphemeralProgress, EphemeralResult, EphemeralRunRequest, EphemeralStatus, EphemeralVendor,
    VendorCapabilities, VendorRunOutput, run_ephemeral,
};
pub use thread_cards::{format_final_message, format_progress_card, format_undelivered_message};
