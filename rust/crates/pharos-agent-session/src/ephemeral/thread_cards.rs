//! Progress card + final result message bodies for Thread posts.

use super::report::StructuredReport;
use super::runner::{EphemeralProgress, EphemeralStatus};

pub fn format_progress_card(run_id: &str, progress: &EphemeralProgress) -> String {
    let status = match progress.status {
        EphemeralStatus::Starting => "starting",
        EphemeralStatus::Running => "running",
        EphemeralStatus::AwaitingApproval => "awaiting_approval",
        EphemeralStatus::Delivered => "delivered",
        EphemeralStatus::Undelivered => "undelivered",
        EphemeralStatus::Failed => "failed",
        EphemeralStatus::Cancelled => "cancelled",
    };
    let ctx = progress
        .context_percent
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "unknown".into());
    let tools = if progress.recent_tools.is_empty() {
        "(none)".into()
    } else {
        progress.recent_tools.join(", ")
    };
    format!(
        "### Ephemeral progress (`{run_id}`)\n- status: **{status}** (attempt {})\n- context: {ctx}\n- recent tools: {tools}\n",
        progress.attempt
    )
}

pub fn format_final_message(run_id: &str, report: &StructuredReport, attempts: u8) -> String {
    let changes = format_list(&report.changes);
    let artifacts = format_list(&report.artifacts);
    let open = format_list(&report.open_issues);
    format!(
        "### Ephemeral result (`{run_id}`)\n**Conclusion:** {}\n\n**Changes:**\n{changes}\n\n**Artifacts:**\n{artifacts}\n\n**Open issues:**\n{open}\n\n_attempts: {attempts}_\n",
        report.conclusion.trim()
    )
}

pub fn format_undelivered_message(run_id: &str, attempts: u8, detail: &str) -> String {
    format!(
        "### Ephemeral undelivered (`{run_id}`)\nNo structured report after {attempts} attempt(s).\n\n```\n{}\n```\n@ Super Agent — escalate.\n",
        detail.trim()
    )
}

fn format_list(items: &[String]) -> String {
    if items.is_empty() {
        "- (none)".into()
    } else {
        items
            .iter()
            .map(|i| format!("- {}", i.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_card_includes_run_id() {
        let body = format_progress_card(
            "run-1",
            &EphemeralProgress {
                status: EphemeralStatus::Running,
                context_percent: Some(33),
                recent_tools: vec!["Read".into()],
                attempt: 1,
            },
        );
        assert!(body.contains("run-1"));
        assert!(body.contains("33%"));
        assert!(body.contains("Read"));
    }
}
