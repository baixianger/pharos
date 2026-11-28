//! Task brief template injected before every ephemeral vendor turn (ADR-0019 §4).

/// Instructions appended so the model emits a machine-checkable report.
pub const REPORT_FORMAT_INSTRUCTIONS: &str = r#"Return your final answer as a single fenced JSON block with exactly these keys:
{
  "conclusion": "<one-paragraph outcome>",
  "changes": ["<file or change summary>", "..."],
  "artifacts": ["<path or URL>", "..."],
  "open_issues": ["<remaining risk or follow-up>", "..."]
}
Do not omit keys. Use empty arrays when none. Put no text after the JSON fence."#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralBrief {
    pub goal: String,
    pub done_criteria: String,
    pub context: String,
    pub boundaries: String,
    /// Optional prior human decision (Approve path) injected into a new run.
    pub human_decision: Option<String>,
}

pub fn render_brief(brief: &EphemeralBrief) -> String {
    let mut out = String::new();
    out.push_str("# Pharos ephemeral task brief\n\n");
    out.push_str("## Goal\n");
    out.push_str(brief.goal.trim());
    out.push_str("\n\n## Done criteria\n");
    out.push_str(brief.done_criteria.trim());
    out.push_str("\n\n## Context\n");
    out.push_str(if brief.context.trim().is_empty() {
        "(none)"
    } else {
        brief.context.trim()
    });
    out.push_str("\n\n## Boundaries\n");
    out.push_str(if brief.boundaries.trim().is_empty() {
        "Stay inside the workspace. Stop and ask when blocked by missing credentials or destructive actions outside the goal."
    } else {
        brief.boundaries.trim()
    });
    if let Some(decision) = brief.human_decision.as_deref() {
        out.push_str("\n\n## Human decision (must follow)\n");
        out.push_str(decision.trim());
    }
    out.push_str("\n\n## Required structured report\n");
    out.push_str(REPORT_FORMAT_INSTRUCTIONS);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_includes_goal_and_report_contract() {
        let text = render_brief(&EphemeralBrief {
            goal: "Add health check".into(),
            done_criteria: "Endpoint returns 200".into(),
            context: "Thread #12".into(),
            boundaries: "No prod deploys".into(),
            human_decision: Some("Use GET /healthz".into()),
        });
        assert!(text.contains("Add health check"));
        assert!(text.contains("GET /healthz"));
        assert!(text.contains("conclusion"));
        assert!(text.contains("open_issues"));
    }
}
