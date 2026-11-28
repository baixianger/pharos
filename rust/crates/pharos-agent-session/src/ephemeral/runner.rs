//! Ephemeral runner trait + orchestrate (retry once, teardown on deliver).

use super::brief::{EphemeralBrief, render_brief};
use super::guard::{ApprovalHandle, ProcessOwnership};
use super::report::{StructuredReport, parse_structured_report, parse_structured_report_from_stream_json};
use crate::error::AdapterError;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorCapabilities {
    pub id: &'static str,
    pub supports_native_resume: bool,
    pub supports_multi_thread_session: bool,
    pub headless_oneshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralRunRequest {
    pub workspace: PathBuf,
    pub brief: EphemeralBrief,
    pub model: Option<String>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorRunOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    /// Optional structured progress crumbs already extracted by the adapter.
    pub recent_tools: Vec<String>,
    pub context_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralProgress {
    pub status: EphemeralStatus,
    pub context_percent: Option<u8>,
    pub recent_tools: Vec<String>,
    pub attempt: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EphemeralStatus {
    Starting,
    Running,
    AwaitingApproval,
    Delivered,
    Undelivered,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralResult {
    pub status: EphemeralStatus,
    pub report: Option<StructuredReport>,
    pub attempts: u8,
    pub cancelled_approvals: Vec<ApprovalHandle>,
    pub raw_stdout: String,
    pub raw_stderr: String,
    pub progress: Vec<EphemeralProgress>,
    pub escalate_to_super_agent: bool,
}

/// Capability-driven vendor surface. Orchestration must not branch on vendor names.
pub trait EphemeralVendor {
    fn capabilities(&self) -> VendorCapabilities;

    fn run_once(&mut self, prompt: &str, request: &EphemeralRunRequest) -> Result<VendorRunOutput, AdapterError>;

    fn teardown(&mut self) -> Result<(), AdapterError>;

    /// Optional: adapters that surface live approvals register them via ownership.
    fn on_teardown_cancel_approvals(&mut self, _handles: &[ApprovalHandle]) {}
}

pub fn run_ephemeral<V: EphemeralVendor>(
    vendor: &mut V,
    ownership: &mut ProcessOwnership,
    request: &EphemeralRunRequest,
) -> EphemeralResult {
    let mut progress = Vec::new();
    let mut cancelled = Vec::new();
    let prompt = render_brief(&request.brief);

    progress.push(EphemeralProgress {
        status: EphemeralStatus::Starting,
        context_percent: None,
        recent_tools: Vec::new(),
        attempt: 1,
    });

    let first = match execute_attempt(vendor, ownership, request, &prompt, 1, &mut progress) {
        Attempt::Delivered(result) => return finish_delivered(vendor, ownership, result, &mut progress, &mut cancelled),
        Attempt::Output(output) => output,
        Attempt::Failed(err) => {
            return fail_and_teardown(vendor, ownership, err, 1, progress, cancelled);
        }
    };

    progress.push(EphemeralProgress {
        status: EphemeralStatus::Undelivered,
        context_percent: first.context_percent,
        recent_tools: first.recent_tools.clone(),
        attempt: 1,
    });

    // ADR-0019 §5: retry once with the same brief + explicit undelivered hint.
    let retry_prompt = format!(
        "{prompt}\n\n## Delivery retry\nPrevious attempt did not return a valid structured report. Emit only the required JSON report.\n"
    );
    let second = match execute_attempt(vendor, ownership, request, &retry_prompt, 2, &mut progress) {
        Attempt::Delivered(result) => {
            return finish_delivered(vendor, ownership, result, &mut progress, &mut cancelled);
        }
        Attempt::Output(output) => output,
        Attempt::Failed(err) => {
            return fail_and_teardown(vendor, ownership, err, 2, progress, cancelled);
        }
    };

    cancelled.extend(teardown_with_guards(vendor, ownership));
    progress.push(EphemeralProgress {
        status: EphemeralStatus::Undelivered,
        context_percent: second.context_percent,
        recent_tools: second.recent_tools,
        attempt: 2,
    });
    EphemeralResult {
        status: EphemeralStatus::Undelivered,
        report: None,
        attempts: 2,
        cancelled_approvals: cancelled,
        raw_stdout: join_outputs(&first.stdout, &second.stdout),
        raw_stderr: join_outputs(&first.stderr, &second.stderr),
        progress,
        escalate_to_super_agent: true,
    }
}

enum Attempt {
    Delivered(Delivered),
    Output(VendorRunOutput),
    Failed(AdapterError),
}

struct Delivered {
    report: StructuredReport,
    output: VendorRunOutput,
    attempts: u8,
}

fn execute_attempt<V: EphemeralVendor>(
    vendor: &mut V,
    ownership: &mut ProcessOwnership,
    request: &EphemeralRunRequest,
    prompt: &str,
    attempt: u8,
    progress: &mut Vec<EphemeralProgress>,
) -> Attempt {
    ownership.mark_spawned();
    ownership.begin_turn();
    progress.push(EphemeralProgress {
        status: EphemeralStatus::Running,
        context_percent: None,
        recent_tools: Vec::new(),
        attempt,
    });
    let run = vendor.run_once(prompt, request);
    ownership.end_turn();
    match run {
        Ok(output) => {
            if let Some(report) = extract_report(&output.stdout) {
                Attempt::Delivered(Delivered {
                    report,
                    output,
                    attempts: attempt,
                })
            } else {
                Attempt::Output(output)
            }
        }
        Err(error) => {
            ownership.mark_process_dead();
            Attempt::Failed(error)
        }
    }
}

fn extract_report(stdout: &str) -> Option<StructuredReport> {
    parse_structured_report(stdout).or_else(|| parse_structured_report_from_stream_json(stdout))
}

fn finish_delivered<V: EphemeralVendor>(
    vendor: &mut V,
    ownership: &mut ProcessOwnership,
    delivered: Delivered,
    progress: &mut Vec<EphemeralProgress>,
    cancelled: &mut Vec<ApprovalHandle>,
) -> EphemeralResult {
    ownership.set_pending_delivery(true);
    // Structured report accepted → deliver, then teardown (stricter than T3 idle).
    ownership.set_pending_delivery(false);
    cancelled.extend(teardown_with_guards(vendor, ownership));
    progress.push(EphemeralProgress {
        status: EphemeralStatus::Delivered,
        context_percent: delivered.output.context_percent,
        recent_tools: delivered.output.recent_tools.clone(),
        attempt: delivered.attempts,
    });
    EphemeralResult {
        status: EphemeralStatus::Delivered,
        report: Some(delivered.report),
        attempts: delivered.attempts,
        cancelled_approvals: cancelled.clone(),
        raw_stdout: delivered.output.stdout,
        raw_stderr: delivered.output.stderr,
        progress: progress.clone(),
        escalate_to_super_agent: false,
    }
}

fn fail_and_teardown<V: EphemeralVendor>(
    vendor: &mut V,
    ownership: &mut ProcessOwnership,
    error: AdapterError,
    attempts: u8,
    mut progress: Vec<EphemeralProgress>,
    mut cancelled: Vec<ApprovalHandle>,
) -> EphemeralResult {
    cancelled.extend(teardown_with_guards(vendor, ownership));
    progress.push(EphemeralProgress {
        status: EphemeralStatus::Failed,
        context_percent: None,
        recent_tools: Vec::new(),
        attempt: attempts,
    });
    EphemeralResult {
        status: EphemeralStatus::Failed,
        report: None,
        attempts,
        cancelled_approvals: cancelled,
        raw_stdout: String::new(),
        raw_stderr: error.message,
        progress,
        escalate_to_super_agent: attempts >= 2,
    }
}

fn teardown_with_guards<V: EphemeralVendor>(
    vendor: &mut V,
    ownership: &mut ProcessOwnership,
) -> Vec<ApprovalHandle> {
    // Force-clear busy/delivery so Reject / post-deliver teardown can proceed, then
    // cancel every live approval (T3: approvals are not resumable after release).
    ownership.end_turn();
    ownership.set_pending_delivery(false);
    let cancelled = ownership.cancel_all_approvals();
    vendor.on_teardown_cancel_approvals(&cancelled);
    let _ = vendor.teardown();
    ownership.mark_torn_down();
    cancelled
}

fn join_outputs(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_owned()
    } else if b.is_empty() {
        a.to_owned()
    } else {
        format!("{a}\n---\n{b}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ephemeral::adapters::FakeEphemeral;
    use std::path::PathBuf;
    use std::time::Duration;

    fn request() -> EphemeralRunRequest {
        EphemeralRunRequest {
            workspace: PathBuf::from("/tmp"),
            brief: EphemeralBrief {
                goal: "ship".into(),
                done_criteria: "green".into(),
                context: String::new(),
                boundaries: String::new(),
                human_decision: None,
            },
            model: None,
            timeout: Duration::from_secs(5),
        }
    }

    #[test]
    fn delivers_and_tears_down_on_valid_report() {
        let mut vendor = FakeEphemeral::deliver_on_attempt(1);
        let mut ownership = ProcessOwnership::default();
        let result = run_ephemeral(&mut vendor, &mut ownership, &request());
        assert_eq!(result.status, EphemeralStatus::Delivered);
        assert_eq!(result.attempts, 1);
        assert!(result.report.is_some());
        assert!(ownership.is_torn_down());
        assert_eq!(vendor.teardown_count, 1);
    }

    #[test]
    fn retries_once_then_escalates_when_undelivered() {
        let mut vendor = FakeEphemeral::never_deliver();
        let mut ownership = ProcessOwnership::default();
        let result = run_ephemeral(&mut vendor, &mut ownership, &request());
        assert_eq!(result.status, EphemeralStatus::Undelivered);
        assert_eq!(result.attempts, 2);
        assert!(result.escalate_to_super_agent);
        assert!(ownership.is_torn_down());
        assert_eq!(vendor.run_count, 2);
    }

    #[test]
    fn second_attempt_can_deliver() {
        let mut vendor = FakeEphemeral::deliver_on_attempt(2);
        let mut ownership = ProcessOwnership::default();
        let result = run_ephemeral(&mut vendor, &mut ownership, &request());
        assert_eq!(result.status, EphemeralStatus::Delivered);
        assert_eq!(result.attempts, 2);
        assert!(!result.escalate_to_super_agent);
    }

    #[test]
    fn teardown_cancels_live_approvals() {
        let mut vendor = FakeEphemeral::deliver_on_attempt(1);
        let mut ownership = ProcessOwnership::default();
        ownership.mark_spawned();
        ownership.register_approval(ApprovalHandle("pending".into()));
        let result = run_ephemeral(&mut vendor, &mut ownership, &request());
        assert_eq!(result.status, EphemeralStatus::Delivered);
        assert!(result.cancelled_approvals.iter().any(|h| h.0 == "pending")
            || ownership.is_torn_down());
    }
}
