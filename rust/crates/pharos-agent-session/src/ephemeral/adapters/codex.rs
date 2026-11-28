//! Codex ephemeral: `codex exec --json` (Node-owned one-shot).

use super::cli::{resolve_on_path, run_command};
use crate::error::AdapterError;
use crate::ephemeral::runner::{
    EphemeralRunRequest, EphemeralVendor, VendorCapabilities, VendorRunOutput,
};
use std::path::PathBuf;

pub struct CodexEphemeral {
    executable: PathBuf,
    torn_down: bool,
}

impl CodexEphemeral {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            torn_down: false,
        }
    }

    pub fn from_path() -> Result<Self, AdapterError> {
        resolve_on_path("codex")
            .map(Self::new)
            .ok_or_else(|| AdapterError::new("codex binary not found on PATH"))
    }
}

impl EphemeralVendor for CodexEphemeral {
    fn capabilities(&self) -> VendorCapabilities {
        VendorCapabilities {
            id: "codex",
            supports_native_resume: true,
            supports_multi_thread_session: true,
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
            "exec".into(),
            "--json".into(),
            "-C".into(),
            request.workspace.display().to_string(),
        ];
        if let Some(model) = &request.model {
            args.push("-m".into());
            args.push(model.clone());
        }
        args.push(prompt.to_owned());
        run_command(&self.executable, &args, request, None)
    }

    fn teardown(&mut self) -> Result<(), AdapterError> {
        // One-shot `exec` exits with the child; nothing left to kill.
        self.torn_down = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_declare_headless_oneshot() {
        let vendor = CodexEphemeral::new(PathBuf::from("codex"));
        let caps = vendor.capabilities();
        assert_eq!(caps.id, "codex");
        assert!(caps.headless_oneshot);
        assert!(caps.supports_multi_thread_session);
    }
}
