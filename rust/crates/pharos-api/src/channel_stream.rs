//! Wire contracts for the Channel's canonical main conversation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendChannelMessage {
    pub body: String,
    #[serde(default, rename = "replyToMessageId")]
    pub reply_to_message_id: Option<String>,
    #[serde(default, rename = "targetMemberIds")]
    pub target_member_ids: Vec<String>,
}

/// A deterministic, bounded recipient set suitable for an idempotency payload.
/// This checks syntax only; authorization must occur in the write transaction.
pub fn canonical_target_member_ids(ids: &[String]) -> Result<Vec<String>, ()> {
    if ids.len() > 32 || ids.iter().any(|id| {
        id.is_empty() || id.len() > 256 || id.chars().any(char::is_control)
    }) {
        return Err(());
    }
    let mut canonical = ids.to_vec();
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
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
        assert!(serde_json::from_str::<SendChannelMessage>(r#"{"body":"@agent","targetMemberIds":[]}"#).unwrap().target_member_ids.is_empty());
        assert_eq!(serde_json::from_str::<SendChannelMessage>(r#"{"body":"hello","targetMemberIds":["agent"]}"#).unwrap().target_member_ids, vec!["agent"]);
        assert!(serde_json::from_str::<SendChannelMessage>(r#"{"body":"hello","targetMemberIds":[3]}"#).is_err());
    }

    #[test]
    fn recipient_set_is_canonical_and_bounded() {
        let input = vec!["b".into(), "a".into(), "b".into()];
        assert_eq!(canonical_target_member_ids(&input).unwrap(), ["a", "b"]);
        assert!(canonical_target_member_ids(&["bad\nmember".into()]).is_err());
        assert!(canonical_target_member_ids(&vec!["a".into(); 33]).is_err());
        assert!(canonical_target_member_ids(&[]).unwrap().is_empty());
    }
}
