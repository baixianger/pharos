//! Cursor ephemeral: `agent -p` without `--resume` (ADR-0019).

use super::cli::{resolve_on_path, run_command};
use crate::error::AdapterError;
use crate::ephemeral::runner::{
    EphemeralRunRequest, EphemeralVendor, VendorCapabilities, VendorRunOutput,
};
use std::path::PathBuf;

pub struct CursorEphemeral {
    executable: PathBuf,
    torn_down: bool,
}

impl CursorEphemeral {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            torn_down: false,
        }
    }

    pub fn from_path() -> Result<Self, AdapterError> {
        resolve_on_path("agent")
            .map(Self::new)
            .ok_or_else(|| AdapterError::new("agent (Cursor) binary not found on PATH"))
    }
}

impl EphemeralVendor for CursorEphemeral {
    fn capabilities(&self) -> VendorCapabilities {
        VendorCapabilities {
            id: "cursor",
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
        // Ephemeral: no --resume / --continue.
        let mut args = vec![
            "--print".into(),
            "--trust".into(),
            "--workspace".into(),
            request.workspace.display().to_string(),
            "--output-format".into(),
            "stream-json".into(),
            "--mode".into(),
            "ask".into(),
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

    #[test]
    fn capabilities_are_oneshot_without_multi_thread() {
        let vendor = CursorEphemeral::new(PathBuf::from("agent"));
        let caps = vendor.capabilities();
        assert_eq!(caps.id, "cursor");
        assert!(caps.headless_oneshot);
        assert!(!caps.supports_multi_thread_session);
    }
}
