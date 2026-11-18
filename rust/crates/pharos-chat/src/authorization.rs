//! Capability admission and mutation share one transaction, including epoch and
//! original attempt checks. Plaintext credentials never enter persisted rows.
use crate::{
    ChatError, ChatMessage, ConversationRef, ReplyChatMessageRequest, SendChatMessageRequest,
    SenderIdentity, SqliteChatStore,
};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct ChatMemberCapability {
    pub member_id: String,
    pub binding_version: i64,
    pub attempt_message_id: Option<String>,
}
fn rejected() -> ChatError {
    ChatError::CapabilityRejected(
        "member capability expired, revoked, or outside this conversation".into(),
    )
}
impl SqliteChatStore {
    pub fn authenticate_chat_token(
        &self,
        scope: &ConversationRef,
        token: &str,
    ) -> Result<Option<ChatMemberCapability>, ChatError> {
        Self::authenticate_chat_token_in_conn(&*self.lock()?, scope, token)
    }
    pub(crate) fn authenticate_chat_token_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        token: &str,
    ) -> Result<Option<ChatMemberCapability>, ChatError> {
        let hash = format!("{:x}", Sha256::digest(token.trim().as_bytes()));
        let found:Option<ChatMemberCapability>=conn.query_row("SELECT member_id,binding_version,attempt_message_id FROM chat_member_tokens WHERE token_hash=?1 AND conversation_kind=?2 AND channel_id=?3 AND conversation_id=?4",params![hash,scope.kind(),scope.channel_id(),scope.id()],|r|Ok(ChatMemberCapability {member_id:r.get(0)?,binding_version:r.get(1)?,attempt_message_id:r.get(2)?})).optional()?;
        if let Some(capability) = found
            && capability.member_id != "human"
            && Self::verify_chat_token_in_conn(conn, scope, &capability.member_id, token)?
        {
            return Ok(Some(capability));
        }
        Ok(None)
    }
    pub fn send_with_member_capability(
        &self,
        scope: &ConversationRef,
        token: &str,
        request: SendChatMessageRequest,
    ) -> Result<ChatMessage, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let capability =
            Self::authenticate_chat_token_in_conn(&tx, scope, token)?.ok_or_else(rejected)?;
        if capability.attempt_message_id.is_some()
            && capability.attempt_message_id != request.reply_to_message_id
        {
            return Err(rejected());
        }
        let message = Self::send_chat_in_conn(
            &tx,
            scope,
            &SenderIdentity {
                member_id: capability.member_id,
                nick: String::new(),
            },
            request,
        )?;
        tx.commit()?;
        Ok(message)
    }
    pub fn reply_with_member_capability(
        &self,
        scope: &ConversationRef,
        token: &str,
        request: ReplyChatMessageRequest,
    ) -> Result<ChatMessage, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let capability =
            Self::authenticate_chat_token_in_conn(&tx, scope, token)?.ok_or_else(rejected)?;
        if capability.member_id != request.as_member
            || (capability.attempt_message_id.is_some()
                && capability.attempt_message_id != request.message_id)
        {
            return Err(rejected());
        }
        let message = Self::reply_chat_in_conn(&tx, scope, request, &self.scope_id)?;
        tx.commit()?;
        Ok(message)
    }
}
