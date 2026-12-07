//! Pharos Cursor `agent` CLI adapter (RFC-007 stream S5d).
//!
//! Drives the public Cursor CLI in headless `--print` / `stream-json` mode.
//! Does **not** read `~/.cursor` private databases, GUI state, or tokens.
//!
//! Implements [`SessionAdapter`] / [`DeliveryWorker`] from
//! `pharos-codex-adapter` (current trait home until a Phase 0.x contract bump).

pub mod acp;
pub mod cli;
pub mod cursor;
pub mod resolve;
pub mod surface_ingest;

pub use acp::{CursorAcpSessionAdapter, native_frame};
pub use cursor::{CursorSessionAdapter, msg_test_root, unsupported_list_chats};
pub use resolve::resolve_agent_executable;
pub use surface_ingest::{CursorSurfaceMapper, ingest_cursor_acp_events};

pub use pharos_agent_session::{
    AdapterError, DeliveryDispatchResult, DeliveryJob, DeliveryWorker, InterruptOutcome,
    PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn, TurnOutcome,
    TurnStatus, format_delivery_prompt,
};


/// Cursor transcript files that are real sessions: agent transcripts without
/// subagent side files, and the `meta.json` records of chats/ACP/legacy
/// sessions. Everything else the scan finds is ignored.
pub fn keep_discovery_path(path: &std::path::Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if normalized.contains("/agent-transcripts/") {
        return !normalized.contains("/subagents/")
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    }
    if file_name.eq_ignore_ascii_case("meta.json") {
        return normalized.contains("/.cursor/chats/")
            || normalized.contains("/.cursor/acp-sessions/")
            || normalized.contains("/.cursor/sessions/");
    }
    normalized.contains("/.cursor/sessions/")
}

/// Provider-owned discovery layout for Cursor's CLI/ACP/IDE session stores.
pub fn discovery_spec() -> pharos_agent_session::DiscoverySourceSpec {
    pharos_agent_session::DiscoverySourceSpec {
        agent: "cursor-acp",
        rel_dirs: &[
            ".cursor/sessions",
            ".cursor/chats",
            ".cursor/acp-sessions",
            ".cursor/projects",
        ],
        extensions: &["jsonl", "json"],
        max_depth: 4,
        env_dir: None,
        path_filter: Some(keep_discovery_path),
    }
}

/// Display-only resume command for a discovered session. The core trims and
/// validates the id and owns the agent/alias routing; this never executes.
pub fn resume_command(native_id: &str) -> String {
    format!("agent --resume {native_id}")
}

#[cfg(test)]
mod discovery_spec_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn cursor_layout_and_filter_are_unchanged() {
        let spec = discovery_spec();
        assert_eq!(spec.agent, "cursor-acp");
        assert_eq!(spec.rel_dirs.len(), 4);
        assert_eq!(spec.extensions, ["jsonl", "json"].as_slice());
        assert_eq!(spec.max_depth, 4);
        assert!(spec.path_filter.is_some());
    }

    #[test]
    fn cursor_filter_rejects_subagents_and_foreign_meta() {
        assert!(keep_discovery_path(Path::new(
            "/home/u/.cursor/projects/p/agent-transcripts/a/a.jsonl"
        )));
        assert!(!keep_discovery_path(Path::new(
            "/home/u/.cursor/projects/p/agent-transcripts/a/subagents/s.jsonl"
        )));
        assert!(keep_discovery_path(Path::new("/home/u/.cursor/chats/h/meta.json")));
        assert!(!keep_discovery_path(Path::new("/tmp/meta.json")));
    }

    #[test]
    fn resume_command_renders_the_existing_string() {
        assert_eq!(super::resume_command("native-1"), "agent --resume native-1");
    }
}
