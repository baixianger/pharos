//! Pharos Codex adapter (RFC-007 stream S5a).
//!
//! Provides:
//! - [`SessionAdapter`] / [`DeliveryWorker`] traits (contract-bump proposal for S2)
//! - [`CodexSessionAdapter`] over Codex CLI App Server 0.167
//! - JSONL daemon-proxy bridge binary compatibility for `pharos-meshd`

pub mod codex;
pub mod delivery;
pub mod error;
pub mod external_queue;
pub mod history;
pub mod reply;
pub mod resolve;
pub mod session;
pub mod surface_ingest;
pub(crate) mod thread_turns;
pub mod transport;

pub use codex::{
    CodexSessionAdapter, approval_policy_for_mode, codex_exec_turn_parts, msg_test_root,
    run_jsonl_daemon_proxy_bridge,
};
pub use delivery::{DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt};
pub use error::AdapterError;
pub use external_queue::{CodexSourceIdentity, codex_home};
pub use reply::{ReplyInspection, assistant_reply_text, final_answer_text, inspect_turn_reply};
pub use session::{
    InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn,
    TurnOutcome, TurnStatus,
};
pub use surface_ingest::{
    CodexSurfaceAccumulator, codex_surface_manifest_capabilities, ingest_codex_frames,
    ingest_codex_notification, ingest_codex_response, ingest_codex_thread,
};
pub use transport::{
    AppServerTransport, CodexTransport, DaemonProxyAppServer, RecordedAppServer, RecordedRequest,
    StdioAppServer,
};


/// Provider-owned discovery layout for this vendor's session store.
    pub fn discovery_spec() -> pharos_agent_session::DiscoverySourceSpec {
        pharos_agent_session::DiscoverySourceSpec {
            agent: "codex",
            rel_dirs: &[".codex/sessions"],
            extensions: &["jsonl"],
            max_depth: 4,
            env_dir: Some(("CODEX_HOME", "sessions")),
            path_filter: None,
        }
    }

/// Display-only resume command for a discovered session. The core trims and
/// validates the id and owns the agent/alias routing; this never executes.
pub fn resume_command(native_id: &str) -> String {
    format!("codex resume {native_id}")
}

#[cfg(test)]
mod discovery_spec_tests {
    #[test]
    fn codex_layout_is_unchanged() {
        let spec = super::discovery_spec();
        assert_eq!(spec.agent, "codex");
        assert_eq!(spec.rel_dirs, [".codex/sessions"].as_slice());
        assert_eq!(spec.extensions, ["jsonl"].as_slice());
        assert_eq!(spec.max_depth, 4);
        assert_eq!(spec.env_dir, Some(("CODEX_HOME", "sessions")));
    }

    #[test]
    fn resume_command_renders_the_existing_string() {
        assert_eq!(super::resume_command("native-1"), "codex resume native-1");
    }
}
