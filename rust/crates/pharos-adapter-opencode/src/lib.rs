//! OpenCode SessionAdapter implementations.
mod opencode_adapter;
mod opencode_http_adapter;
pub use opencode_adapter::{OpenCodeCliAdapter, resolve_opencode_executable};
pub use opencode_http_adapter::OpenCodeHttpAdapter;


/// Provider-owned discovery layout for this vendor's session store.
    pub fn discovery_spec() -> pharos_agent_session::DiscoverySourceSpec {
        pharos_agent_session::DiscoverySourceSpec {
            agent: "opencode",
            rel_dirs: &[
                ".local/share/opencode/sessions",
                ".local/share/opencode/storage/session",
            ],
            extensions: &["json", "jsonl"],
            max_depth: 3,
            env_dir: None,
            path_filter: None,
        }
    }

/// Display-only resume command for a discovered session. The core trims and
/// validates the id and owns the agent/alias routing; this never executes.
pub fn resume_command(native_id: &str) -> String {
    format!("opencode --session {native_id}")
}

#[cfg(test)]
mod discovery_spec_tests {
    #[test]
    fn opencode_layout_is_unchanged() {
        let spec = super::discovery_spec();
        assert_eq!(spec.agent, "opencode");
        assert_eq!(spec.rel_dirs, [
            ".local/share/opencode/sessions",
            ".local/share/opencode/storage/session",
        ].as_slice());
        assert_eq!(spec.extensions, ["json", "jsonl"].as_slice());
        assert_eq!(spec.max_depth, 3);
    }

    #[test]
    fn resume_command_renders_the_existing_string() {
        assert_eq!(super::resume_command("native-1"), "opencode --session native-1");
    }
}
