//! Claude Code ephemeral: `claude -p --output-format stream-json`.
//!
//! On macOS, OAuth lives in the login Keychain. Keep the process **real HOME**
//! (never isolate credentials via a fake HOME). Isolate hooks/project policy with
//! a temp workspace and optional `--settings` only.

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
        // Inherit ambient HOME so Keychain OAuth works. Do not clear or rewrite HOME.
        // `-p` + `stream-json` requires `--verbose` (Claude CLI 2.x).
        let mut args = vec![
            "-p".into(),
            "--verbose".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--max-turns".into(),
            "4".into(),
        ];
        let settings = request.workspace.join(".claude").join("settings.json");
        if settings.is_file() {
            args.push("--settings".into());
            args.push(settings.display().to_string());
        }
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

    #[test]
    fn capabilities_are_oneshot_exclusive_session() {
        let vendor = ClaudeEphemeral::new(PathBuf::from("claude"));
        let caps = vendor.capabilities();
        assert_eq!(caps.id, "claude");
        assert!(caps.headless_oneshot);
        assert!(!caps.supports_multi_thread_session);
    }
}
