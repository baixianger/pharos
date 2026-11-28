//! Claude Code ephemeral: `claude -p --output-format stream-json`.

use super::cli::{resolve_on_path, run_command};
use crate::error::AdapterError;
use crate::ephemeral::runner::{
    EphemeralRunRequest, EphemeralVendor, VendorCapabilities, VendorRunOutput,
};
use std::path::PathBuf;

pub struct ClaudeEphemeral {
    executable: PathBuf,
    torn_down: bool,
}

impl ClaudeEphemeral {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            torn_down: false,
        }
    }

    pub fn from_path() -> Result<Self, AdapterError> {
        resolve_on_path("claude")
            .map(Self::new)
            .ok_or_else(|| AdapterError::new("claude binary not found on PATH"))
    }
}

impl EphemeralVendor for ClaudeEphemeral {
    fn capabilities(&self) -> VendorCapabilities {
        VendorCapabilities {
            id: "claude",
            supports_native_resume: true,
            supports_multi_thread_session: false,
            headless_oneshot: true,
        }
    }

    fn run_once(
        &mut self,
        prompt: &str,
        request: &EphemeralRunRequest,
    ) -> Result<VendorRunOutput, AdapterError> {
        self.torn_down = false;
        let mut args = vec![
            "-p".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];
        if let Some(model) = &request.model {
            args.push("--model".into());
            args.push(model.clone());
        }
        args.push(prompt.to_owned());
        run_command(&self.executable, &args, request, None)
    }

    fn teardown(&mut self) -> Result<(), AdapterError> {
        self.torn_down = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ephemeral::parse_structured_report_from_stream_json;

    /// Recorded-shape Claude stream-json (live OAuth may be expired; keep fixture green).
    const CLAUDE_STREAM_FIXTURE: &str = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"```json\n{\"conclusion\":\"fixture ok\",\"changes\":[],\"artifacts\":[],\"open_issues\":[]}\n```"}]}}
{"type":"result","subtype":"success","result":"done"}
"#;

    #[test]
    fn fixture_stream_json_yields_report() {
        let report = parse_structured_report_from_stream_json(CLAUDE_STREAM_FIXTURE).expect("fixture report");
        assert_eq!(report.conclusion, "fixture ok");
    }

    #[test]
    fn capabilities_are_oneshot_exclusive_session() {
        let vendor = ClaudeEphemeral::new(PathBuf::from("claude"));
        let caps = vendor.capabilities();
        assert_eq!(caps.id, "claude");
        assert!(caps.headless_oneshot);
        assert!(!caps.supports_multi_thread_session);
    }
}
