//! Pharos DSH adapter (RFC-007 stream S5b).
//!
//! Thin client over an isolated `dsh web` Host (HTTP + journal poll), implementing
//! the shared [`SessionAdapter`] / [`DeliveryWorker`] traits currently defined in
//! `pharos-codex-adapter` (contract-bump proposal: promote those traits).
//!
//! Honesty boundary: the adapter only reports a terminal turn it observed; it
//! never posts the room reply itself and never reports `delivered`. The actual
//! `delivery.poll` -> `agent.followup` -> `delivery.ack` loop lives in the DSH
//! plugin (`integrations/dsh-plugin-pharos`), and the Codex final-answer relay
//! lives in `pharos-agent-runtime` (`reply_sink.rs`).

mod adapter;
mod history;
mod host;
mod managed_host;
mod mux;
// Pure vendor-frame -> `SurfaceIngestItem` mapper (Phase 2b), public for the
// same cross-crate replay/tests usage the other adapters expose.
pub mod surface_ingest;
#[cfg(test)]
mod test_support;
mod transport;

pub use adapter::{
    DshSessionAdapter, RUNTIME_DRIVER_CAPABILITIES, dsh_event_result_body, msg_test_root,
};
pub use history::{TurnRecord, parse_turns, peek_open_turn};
pub use host::{DshHost, DshHostConfig, prepare_isolated_home};
pub use mux::{DshEventMux, MuxEvent, REMOTE_EVENT_STREAM_ENDPOINT, REMOTE_STREAM_MUX_PATH};
pub use surface_ingest::{
    DshChanges, DshSurfaceFrames, dsh_workspace_changes_marker, ingest_dsh_event_frame,
    ingest_dsh_open, ingest_dsh_surface,
};
pub use transport::DshHttpTransport;

// Re-export the shared adapter surface S2 will consume (current location).
pub use pharos_agent_session::{
    AdapterError, DeliveryDispatchResult, DeliveryJob, DeliveryWorker, InterruptOutcome,
    PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn, TurnOutcome,
    TurnStatus, format_delivery_prompt,
};
