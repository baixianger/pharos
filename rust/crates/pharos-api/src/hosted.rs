//! Hosted collaboration wire types. Task identity is the owning Thread ID.
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateTask {
    pub objective: String,
    pub review_policy: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DispatchTask {
    pub node_id: String,
    pub grant_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewTask {
    pub revision: i64,
    pub result_digest: String,
    pub approve: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishGrant {
    pub channel_id: String,
    pub session_ref: String,
    pub project_ref: Option<String>,
    pub allowed_operations: Vec<String>,
    pub expires_at: i64,
    pub revision: i64,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandReceipt {
    pub attempt_id: String,
    pub lease_epoch: i64,
    pub kind: String,
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_revision: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelControl { pub attempt_id: String, pub lease_epoch: i64 }
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelReport { pub attempt_id: String, pub lease_epoch: i64, pub cancel_revision: i64, pub status: String }
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub thread_id: String,
    pub objective: String,
    pub state: String,
    pub revision: i64,
    pub result: Option<String>,
    pub result_digest: Option<String>,
    pub review_policy: String,
    pub cancel_status: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub channel_id: String,
    pub operation_id: String,
    pub attempt_id: String,
    pub thread_id: String,
    pub node_id: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub session_ref: String,
    pub project_ref: Option<String>,
    pub lease_epoch: i64,
    pub lease_expires_at: i64,
    pub operation: String,
    pub objective: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelTask {
    pub expected_revision: i64,
}
