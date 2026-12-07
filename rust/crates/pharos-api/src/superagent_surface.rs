//! Non-secret information desk wire types.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SuperAgent {
    pub channel_id: String,
    pub agent_id: String,
    pub availability: Availability,
    pub scheduler_health: SchedulerHealth,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerHealth {
    pub progress: SchedulerProgress,
    pub last_progress_ms: Option<i64>,
    pub last_cron_success_ms: Option<i64>,
    pub last_cron_error_ms: Option<i64>,
    pub last_cron_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SchedulerProgress {
    Unknown,
    Fresh,
    Stale,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Ready,
    Unavailable,
    Unknown,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendMessage {
    pub body: String,
    #[serde(default)]
    pub model_selection: Option<String>,
    #[serde(default)]
    pub consent: Option<PublicConsent>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicConsent {
    pub actions: Vec<String>,
    pub thread_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedMessage {
    pub message_id: String,
    pub run_id: String,
    pub status: AcceptedStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AcceptedStatus {
    Accepted,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VisibleMessage {
    pub id: String,
    pub run_id: String,
    pub role: MessageRole,
    pub body: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectRun {
    pub run_id: String,
    pub status: RunStatus,
    pub blocked_reason: Option<BlockedReason>,
    pub effects: Vec<DirectEffect>,
}

/// Confirmed tool ledger facts. A successful dispatch is admission, not task completion.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectEffect {
    pub operation_id: String,
    pub tool: String,
    pub state: String,
    pub outcome: EffectOutcome,
    pub references: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EffectOutcome {
    Pending,
    Waiting,
    Uncertain,
    Succeeded,
    Rejected,
    Unclassified,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockedReason {
    ScopeMismatch,
    RetryPending,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Accepted,
    Blocked,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    Uncertain,
}
