//! Wire contracts for the Channel's canonical main conversation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendChannelMessage {
    pub body: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMessageAuthor {
    pub kind: ChannelAuthorKind,
    pub actor_id: String,
    pub owner_principal_id: String,
    pub session_ref: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelAuthorKind {
    User,
    Agent,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMessage {
    pub id: String,
    pub channel_id: String,
    pub author: ChannelMessageAuthor,
    pub body: String,
    pub reply_to_message_id: Option<String>,
}
