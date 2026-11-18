//! Typed destinations; a display title never grants identity or execution scope.
use serde::{Deserialize, Serialize};

pub use pharos_protocol::chat::ConversationRef;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSummary {
    pub channel_id: String,
    pub title: String,
    pub project_ids: Vec<String>,
    pub member_ids: Vec<String>,
    pub unread_count: u32,
    pub last_activity_at: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummary {
    pub thread_id: String,
    pub channel_id: String,
    pub title: String,
    pub root_message_id: Option<String>,
    pub project_ids: Vec<String>,
    pub participant_ids: Vec<String>,
    pub default_assignee_member_id: Option<String>,
    pub status: String,
    pub unread_count: u32,
    pub last_activity_at: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub conversation: ConversationRef,
    pub sender_id: String,
    pub sender_name: String,
    pub sender_avatar_seed: Option<String>,
    pub text: String,
    pub timestamp: String,
    pub receipt: ChatReceiptState,
    pub target_member_ids: Vec<String>,
    pub reply_to: Option<ChatReplyRef>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatReceiptState {
    Stored,
    Pending,
    Delivered,
    DeliveryUncertain,
    Consumed,
    DeliveryRejected,
    DeliveryMixed,
    UnverifiedFallback,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReplyRef {
    pub message_id: String,
    pub sender_name: String,
    pub preview: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendChatMessageRequest {
    pub text: String,
    #[serde(default)]
    pub target_member_ids: Vec<String>,
    pub reply_to_message_id: Option<String>,
    pub idempotency_key: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplyChatMessageRequest {
    pub as_member: String,
    pub text: String,
    pub message_id: Option<String>,
    #[serde(default)]
    pub target_member_ids: Vec<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateChannelRequest {
    pub title: String,
    #[serde(default)]
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub member_ids: Vec<String>,
    pub idempotency_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateThreadRequest {
    pub title: String,
    pub root_message_id: Option<String>,
    #[serde(default)]
    pub project_ids: Vec<String>,
    pub idempotency_key: String,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateChannelRequest {
    pub title: Option<String>,
    pub project_ids: Option<Vec<String>>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateThreadRequest {
    pub title: Option<String>,
    pub project_ids: Option<Vec<String>>,
    pub status: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_assignee_member_id: Option<Option<String>>,
}
fn present_optional<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

/// API timestamps use the same RFC3339 representation as Session timestamps.
/// Reject unsupported stored epochs rather than presenting a fabricated date.
pub fn format_chat_timestamp(seconds: f64) -> Result<String, String> {
    if !seconds.is_finite() {
        return Err("non-finite chat timestamp".into());
    }
    time::OffsetDateTime::from_unix_timestamp_nanos((seconds * 1_000_000_000.0) as i128)
        .map_err(|e| e.to_string())?
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| e.to_string())
}

/// Explicit grant request; member callers may name only their verified identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildReadCapabilityRequest {
    pub member_id: String,
}

/// Explicit context window. Start anchors inclusively; snapshot is a high-water message ID.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadContextQuery {
    pub start: Option<String>,
    #[serde(default)]
    pub offset: u64,
    pub limit: Option<u32>,
    #[serde(default)]
    pub oldest: bool,
    pub snapshot: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadContextPage {
    pub conversation: ConversationRef,
    pub messages: Vec<ChatMessage>,
    pub snapshot_message_id: Option<String>,
    pub total: u64,
    pub offset: u64,
    pub oldest: bool,
    pub has_more: bool,
    pub next_offset: Option<u64>,
}
