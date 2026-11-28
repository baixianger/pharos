//! Node-side execution against [`MemoryEphemeralHub`] (and later real Server HTTP).

use super::adapters::{
    ClaudeEphemeral, CodexEphemeral, CursorEphemeral, FakeEphemeral, OpenCodeEphemeral,
};
use super::guard::ProcessOwnership;
use super::hub::{ClaimedEphemeralRun, MemoryEphemeralHub};
use super::runner::{EphemeralStatus, EphemeralVendor, run_ephemeral};
use crate::error::AdapterError;

pub fn execute_claimed_on_hub(
    hub: &MemoryEphemeralHub,
    node_bearer: &str,
    claimed: &ClaimedEphemeralRun,
) -> Result<EphemeralStatus, AdapterError> {
    let request = claimed.objective.to_run_request();
    let mut ownership = ProcessOwnership::default();
    let mut vendor = vendor_for(&claimed.objective.vendor)?;
    let _ = hub.post_progress(
        node_bearer,
        &claimed.run_id,
        &super::runner::EphemeralProgress {
            status: EphemeralStatus::Starting,
            context_percent: None,
            recent_tools: Vec::new(),
            attempt: 1,
        },
    )?;
    let result = run_ephemeral(&mut vendor, &mut ownership, &request);
    for progress in &result.progress {
        if matches!(
            progress.status,
            EphemeralStatus::Running | EphemeralStatus::AwaitingApproval
        ) {
            let _ = hub.post_progress(node_bearer, &claimed.run_id, progress);
        }
    }
    match result.status {
        EphemeralStatus::Delivered => {
            hub.post_result(
                node_bearer,
                &claimed.run_id,
                result.report.as_ref(),
                result.attempts,
                "",
                true,
            )?;
        }
        other => {
            hub.post_result(
                node_bearer,
                &claimed.run_id,
                None,
                result.attempts,
                &result.raw_stderr,
                false,
            )?;
            if other == EphemeralStatus::Cancelled {
                return Ok(other);
            }
        }
    }
    Ok(result.status)
}

enum DynVendor {
    Fake(FakeEphemeral),
    Codex(CodexEphemeral),
    Claude(ClaudeEphemeral),
    Cursor(CursorEphemeral),
    OpenCode(OpenCodeEphemeral),
}

impl EphemeralVendor for DynVendor {
    fn capabilities(&self) -> super::runner::VendorCapabilities {
        match self {
            Self::Fake(v) => v.capabilities(),
            Self::Codex(v) => v.capabilities(),
            Self::Claude(v) => v.capabilities(),
            Self::Cursor(v) => v.capabilities(),
            Self::OpenCode(v) => v.capabilities(),
        }
    }

    fn run_once(
        &mut self,
        prompt: &str,
        request: &super::runner::EphemeralRunRequest,
    ) -> Result<super::runner::VendorRunOutput, AdapterError> {
        match self {
            Self::Fake(v) => v.run_once(prompt, request),
            Self::Codex(v) => v.run_once(prompt, request),
            Self::Claude(v) => v.run_once(prompt, request),
            Self::Cursor(v) => v.run_once(prompt, request),
            Self::OpenCode(v) => v.run_once(prompt, request),
        }
    }

    fn teardown(&mut self) -> Result<(), AdapterError> {
        match self {
            Self::Fake(v) => v.teardown(),
            Self::Codex(v) => v.teardown(),
            Self::Claude(v) => v.teardown(),
            Self::Cursor(v) => v.teardown(),
            Self::OpenCode(v) => v.teardown(),
        }
    }
}

fn vendor_for(vendor: &str) -> Result<DynVendor, AdapterError> {
    match vendor {
        "fake" => Ok(DynVendor::Fake(FakeEphemeral::deliver_on_attempt(1))),
        "codex" => Ok(DynVendor::Codex(CodexEphemeral::from_path()?)),
        "claude" => Ok(DynVendor::Claude(ClaudeEphemeral::from_path()?)),
        "cursor" => Ok(DynVendor::Cursor(CursorEphemeral::from_path()?)),
        "opencode" => Ok(DynVendor::OpenCode(OpenCodeEphemeral::from_path()?)),
        other => Err(AdapterError::new(format!("unknown ephemeral vendor: {other}"))),
    }
}
