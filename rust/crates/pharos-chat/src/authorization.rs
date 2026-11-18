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
    /// Read grants have no representation in the execution-token authenticator.
    pub fn authenticate_chat_read_token(
        &self,
        scope: &ConversationRef,
        token: &str,
    ) -> Result<Option<String>, ChatError> {
        let conn = self.lock()?;
        if let Some(cap) = Self::authenticate_chat_token_in_conn(&conn, scope, token)? {
            return Ok(Some(cap.member_id));
        }
        if scope.thread_id().is_none() || Self::validate_conversation(&conn, scope, false).is_err()
        {
            return Ok(None);
        }
        let hash = format!("{:x}", Sha256::digest(token.trim().as_bytes()));
        Ok(conn.query_row(
            "SELECT r.member_id FROM chat_child_read_capabilities r JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_id WHERE r.token_hash=?1 AND r.channel_id=?2 AND r.thread_id=?3 AND r.revoked_at IS NULL AND r.expires_at>CAST(strftime('%s','now') AS REAL) AND m.deleted=0",
            params![hash,scope.channel_id(),scope.id()], |row| row.get(0),
        ).optional()?)
    }
    /// None is the already-authenticated owner seam. A supplied credential must
    /// be a live parent execution token belonging to this exact member.
    pub fn issue_child_read_capability(
        &self,
        scope: &ConversationRef,
        member: &str,
        parent_token: Option<&str>,
    ) -> Result<String, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if scope.thread_id().is_none() || member == "human" || member.trim().is_empty() {
            return Err(ChatError::InvalidRequest(
                "read capability requires an exact child and Agent member".into(),
            ));
        }
        Self::validate_conversation(&tx, scope, false)?;
        Self::member_nick(&tx, scope.channel_id(), member)?;
        let parent = ConversationRef::channel(scope.channel_id());
        if let Some(token) = parent_token {
            let cap =
                Self::authenticate_chat_token_in_conn(&tx, &parent, token)?.ok_or_else(rejected)?;
            // Attempt-bound wake tokens authorize the original attempt only.
            if cap.member_id != member || cap.attempt_message_id.is_some() {
                return Err(rejected());
            }
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        tx.execute("INSERT INTO chat_child_read_capabilities(token_hash,channel_id,thread_id,member_id,issued_at,expires_at) VALUES(?1,?2,?3,?4,CAST(strftime('%s','now') AS REAL),CAST(strftime('%s','now') AS REAL)+3600)",params![hash,scope.channel_id(),scope.id(),member])?;
        tx.commit()?;
        Ok(token)
    }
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
