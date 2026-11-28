//! Explicit public feedback wire contract. Actor and destination are server-derived.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitFeedback {
    pub security_class: String,
    pub title: String,
    pub body: String,
    pub config_revision: String,
    #[serde(default)]
    pub source_thread_id: Option<String>,
    #[serde(default)]
    pub review_thread_id: Option<String>,
    #[serde(default)]
    pub return_to_thread: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackReceipt {
    pub receipt: String,
    pub status: FeedbackStatus,
    pub issue: Option<IssueRef>,
    pub source_thread_id: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackStatus {
    Accepted,
    ExternalStart,
    Published,
    Uncertain,
    Rejected,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRef {
    pub number: u64,
    pub url: String,
}
