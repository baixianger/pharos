//! Ephemeral objective envelope embedded in worker `objective` (ADR-0019 phase 2).

use super::brief::EphemeralBrief;
use crate::error::AdapterError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

pub const EPHEMERAL_OPERATION: &str = "ephemeral.run";
pub const OBJECTIVE_MARKER: &str = "ephemeral.run";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralObjective {
    pub pharos: String,
    pub version: u32,
    pub vendor: String,
    pub workspace: String,
    pub brief: EphemeralBriefWire,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub member_agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralBriefWire {
    pub goal: String,
    pub done_criteria: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub boundaries: String,
    #[serde(default)]
    pub human_decision: Option<String>,
}

impl EphemeralBriefWire {
    pub fn into_brief(self) -> EphemeralBrief {
        EphemeralBrief {
            goal: self.goal,
            done_criteria: self.done_criteria,
            context: self.context,
            boundaries: self.boundaries,
            human_decision: self.human_decision,
        }
    }
}

impl EphemeralObjective {
    pub fn parse(objective: &str) -> Result<Self, AdapterError> {
        let trimmed = objective.trim();
        let value: Self = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed)
                .map_err(|e| AdapterError::new(format!("ephemeral objective json: {e}")))?
        } else {
            return Err(AdapterError::new(
                "ephemeral objective must be a JSON object",
            ));
        };
        if value.pharos != OBJECTIVE_MARKER {
            return Err(AdapterError::new("ephemeral objective marker mismatch"));
        }
        if value.version != 1 {
            return Err(AdapterError::new("unsupported ephemeral objective version"));
        }
        if value.vendor.trim().is_empty() || value.workspace.trim().is_empty() {
            return Err(AdapterError::new("ephemeral objective missing vendor/workspace"));
        }
        if value.brief.goal.trim().is_empty() || value.brief.done_criteria.trim().is_empty() {
            return Err(AdapterError::new("ephemeral objective brief incomplete"));
        }
        Ok(value)
    }

    pub fn to_run_request(&self) -> super::runner::EphemeralRunRequest {
        super::runner::EphemeralRunRequest {
            workspace: PathBuf::from(&self.workspace),
            brief: self.brief.clone().into_brief(),
            model: self.model.clone(),
            timeout: Duration::from_secs(self.timeout_seconds.unwrap_or(600).max(1)),
        }
    }

    pub fn looks_like(objective: &str) -> bool {
        let trimmed = objective.trim();
        trimmed.contains("\"pharos\"") && trimmed.contains(OBJECTIVE_MARKER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_envelope() {
        let raw = r#"{"pharos":"ephemeral.run","version":1,"vendor":"fake","workspace":"/tmp/w","brief":{"goal":"g","doneCriteria":"d"}}"#;
        let obj = EphemeralObjective::parse(raw).expect("parse");
        assert_eq!(obj.vendor, "fake");
        assert_eq!(obj.brief.goal, "g");
    }
}
