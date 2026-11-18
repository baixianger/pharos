//! Explicit Grokbot chat publication through the shared authenticated Runtime API.
use crate::{RuntimeClient, RuntimeError};
use pharos_api::{ChatMessage, ConversationRef};
use serde_json::json;

/// No queue, implicit enrollment, database fallback, webhook secret or final-text
/// relay. The scoped member capability is supplied privately by the caller.
pub fn reply_chat(
    runtime: &RuntimeClient,
    conversation: &ConversationRef,
    original_message_id: &str,
    text: &str,
    member_token: &str,
) -> Result<ChatMessage, RuntimeError> {
    if conversation.channel_id().trim().is_empty()
        || conversation.id().trim().is_empty()
        || original_message_id.trim().is_empty()
        || text.trim().is_empty()
        || text.len() > 1024 * 1024
        || member_token.trim().is_empty()
        || member_token.len() > 8192
        || member_token.chars().any(char::is_control)
    {
        return Err(RuntimeError::Rpc("explicit chat reply requires exact scope, original message and private member capability".into()));
    }
    let response = runtime.call("chat.reply", json!({
        "conversation": conversation, "asMember": crate::MEMBER_ID,
        "messageId": original_message_id, "text": text, "memberToken": member_token,
    })).map_err(|_| RuntimeError::Rpc("explicit chat reply failed; outcome unconfirmed; inspect the original identity before retrying".into()))?;
    let reply: ChatMessage =
        serde_json::from_value(response).map_err(|_| RuntimeError::InvalidResponse)?;
    if reply.id.is_empty()
        || reply.conversation != *conversation
        || reply.sender_id != crate::MEMBER_ID
        || reply.text != text
        || reply.reply_to.as_ref().map(|r| r.message_id.as_str()) != Some(original_message_id)
    {
        return Err(RuntimeError::InvalidResponse);
    }
    Ok(reply)
}
