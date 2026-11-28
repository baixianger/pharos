//! OpenCode ephemeral: `opencode run --format json`.

use super::cli::{resolve_on_path, run_command};
use crate::error::AdapterError;
use crate::ephemeral::runner::{
    EphemeralRunRequest, EphemeralVendor, VendorCapabilities, VendorRunOutput,
};
use std::path::PathBuf;

pub struct OpenCodeEphemeral {
    executable: PathBuf,
    torn_down: bool,
}

impl OpenCodeEphemeral {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            torn_down: false,
        }
    }

    pub fn from_path() -> Result<Self, AdapterError> {
        resolve_on_path("opencode")
            .map(Self::new)
            .ok_or_else(|| AdapterError::new("opencode binary not found on PATH"))
    }
}

impl EphemeralVendor for OpenCodeEphemeral {
    fn capabilities(&self) -> VendorCapabilities {
        VendorCapabilities {
            id: "opencode",
            supports_native_resume: false,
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
        let args = vec![
            "run".into(),
            "--format".into(),
            "json".into(),
            prompt.to_owned(),
        ];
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
    fn capabilities_mark_no_native_resume() {
        let vendor = OpenCodeEphemeral::new(PathBuf::from("opencode"));
        let caps = vendor.capabilities();
        assert_eq!(caps.id, "opencode");
        assert!(!caps.supports_native_resume);
        assert!(caps.headless_oneshot);
    }
}
