//! Deterministic vendor for unit tests.

use crate::error::AdapterError;
use crate::ephemeral::guard::ApprovalHandle;
use crate::ephemeral::runner::{
    EphemeralRunRequest, EphemeralVendor, VendorCapabilities, VendorRunOutput,
};

pub struct FakeEphemeral {
    pub deliver_on: u8,
    pub run_count: u8,
    pub teardown_count: u8,
    pub cancelled: Vec<ApprovalHandle>,
    pub fail: bool,
}

impl FakeEphemeral {
    pub fn deliver_on_attempt(attempt: u8) -> Self {
        Self {
            deliver_on: attempt,
            run_count: 0,
            teardown_count: 0,
            cancelled: Vec::new(),
            fail: false,
        }
    }

    pub fn never_deliver() -> Self {
        Self {
            deliver_on: 255,
            run_count: 0,
            teardown_count: 0,
            cancelled: Vec::new(),
            fail: false,
        }
    }
}

impl EphemeralVendor for FakeEphemeral {
    fn capabilities(&self) -> VendorCapabilities {
        VendorCapabilities {
            id: "fake",
            supports_native_resume: false,
            supports_multi_thread_session: false,
            headless_oneshot: true,
        }
    }

    fn run_once(
        &mut self,
        _prompt: &str,
        _request: &EphemeralRunRequest,
    ) -> Result<VendorRunOutput, AdapterError> {
        self.run_count = self.run_count.saturating_add(1);
        if self.fail {
            return Err(AdapterError::new("fake vendor failed"));
        }
        let stdout = if self.run_count == self.deliver_on {
            r#"```json
{"conclusion":"done","changes":["a.rs"],"artifacts":[],"open_issues":[]}
```"#
            .to_owned()
        } else {
            "not a report".to_owned()
        };
        Ok(VendorRunOutput {
            stdout,
            stderr: String::new(),
            exit_code: Some(0),
            recent_tools: vec!["fake.tool".into()],
            context_percent: Some(12),
        })
    }

    fn teardown(&mut self) -> Result<(), AdapterError> {
        self.teardown_count = self.teardown_count.saturating_add(1);
        Ok(())
    }

    fn on_teardown_cancel_approvals(&mut self, handles: &[ApprovalHandle]) {
        self.cancelled.extend(handles.iter().cloned());
    }
}
