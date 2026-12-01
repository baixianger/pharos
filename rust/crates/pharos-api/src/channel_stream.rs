//! Wire contracts for the Channel's canonical main conversation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendChannelMessage {
    pub body: String,
    #[serde(default, rename = "replyToMessageId")]
    pub reply_to_message_id: Option<String>,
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
    pub created_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn send_accepts_only_explicit_reply_field() {
        let reply: SendChannelMessage = serde_json::from_str(r#"{"body":"hello","replyToMessageId":"source"}"#).unwrap();
        assert_eq!(reply.reply_to_message_id.as_deref(), Some("source"));
        assert!(serde_json::from_str::<SendChannelMessage>(r#"{"body":"hello","reply_id":"source"}"#).is_err());
        assert!(serde_json::from_str::<SendChannelMessage>(r#"{"body":"hello"}"#).unwrap().reply_to_message_id.is_none());
    }
}
