//! Scope adapters around the shared durable delivery and binding algorithms.
use crate::{
    ChatError, ChatMemberBindingRecord, ConversationRef, MemberSessionTarget, SqliteChatStore,
    WakeDeliveryRecord, WakeDeliveryState,
};
use rusqlite::{Connection, OptionalExtension, params};

impl SqliteChatStore {
    pub fn chat_binding(
        &self,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<Option<ChatMemberBindingRecord>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        if Self::require_scoped_binding(&conn, scope, member).is_err() {
            return Ok(None);
        }
        Self::binding_in_scope(&conn, scope, member)
    }
    pub fn unresolved_chat_deliveries_for_session(
        &self,
        session: &str,
    ) -> Result<Vec<WakeDeliveryRecord>, ChatError> {
        let conn = self.lock()?;
        let sql = format!(
            "{} WHERE session_id=?1 AND state IN ('in_flight','uncertain')",
            crate::delivery::DELIVERY_SELECT
        );
        Ok(conn
            .prepare(&sql)?
            .query_map([session], crate::delivery::map_delivery_row)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn leave_chat_member(
        &self,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<bool, ChatError> {
        self.leave_chat_member_authorized(scope, member, None)
    }
    pub fn leave_chat_member_authorized(
        &self,
        scope: &ConversationRef,
        member: &str,
        token: Option<&str>,
    ) -> Result<bool, ChatError> {
        if member == crate::DEFAULT_HUMAN_MEMBER_ID {
            return Err(ChatError::InvalidRequest(
                "the human owner cannot leave".into(),
            ));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, false)?;
        if let Some(token) = token {
            let cap = Self::authenticate_chat_token_in_conn(&tx, scope, token)?
                .ok_or_else(|| ChatError::CapabilityRejected("revoked capability".into()))?;
            if cap.member_id != member {
                return Err(ChatError::CapabilityRejected("wrong member".into()));
            }
        }
        tx.execute("UPDATE chat_child_read_capabilities SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='membership_left' WHERE channel_id=?1 AND (?2 IS NULL OR thread_id=?2) AND member_id=?3 AND revoked_at IS NULL",params![scope.channel_id(),scope.thread_id(),member])?;
        let changed = if scope.thread_id().is_some() {
            let changed=tx.execute("UPDATE thread_participants SET deleted=1 WHERE channel_id=?1 AND thread_id=?2 AND member_id=?3 AND deleted=0",params![scope.channel_id(),scope.id(),member])?>0;
            Self::invalidate_scoped_binding(&tx, scope, member, "thread_left")?;
            changed
        } else {
            let ids: Vec<String> = tx
                .prepare("SELECT id FROM chat_threads WHERE channel_id=?1")?
                .query_map([scope.channel_id()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in ids {
                Self::invalidate_scoped_binding(
                    &tx,
                    &ConversationRef::thread(scope.channel_id(), id),
                    member,
                    "parent_membership_removed",
                )?;
            }
            tx.execute(
                "UPDATE thread_participants SET deleted=1 WHERE channel_id=?1 AND member_id=?2",
                params![scope.channel_id(), member],
            )?;
            let changed=tx.execute("UPDATE channel_memberships SET deleted=1 WHERE channel_id=?1 AND member_id=?2 AND deleted=0",params![scope.channel_id(),member])?>0;
            Self::invalidate_scoped_binding(&tx, scope, member, "channel_left")?;
            changed
        };
        tx.commit()?;
        Ok(changed)
    }
    pub fn issue_chat_wake_token(
        &self,
        scope: &ConversationRef,
        delivery: &WakeDeliveryRecord,
        ttl: f64,
    ) -> Result<String, ChatError> {
        self.issue_scoped_wake_member_token(scope, delivery, ttl)
    }
    pub fn verify_chat_token(
        &self,
        scope: &ConversationRef,
        member: &str,
        token: &str,
    ) -> Result<bool, ChatError> {
        Self::verify_chat_token_in_conn(&*self.lock()?, scope, member, token)
    }
    pub(crate) fn verify_chat_token_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
        token: &str,
    ) -> Result<bool, ChatError> {
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(token.trim().as_bytes()));
        if Self::validate_conversation(conn, scope, false).is_err() {
            return Ok(false);
        }
        let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM chat_member_tokens t JOIN channel_memberships m ON m.channel_id=t.channel_id AND m.member_id=t.member_id WHERE t.token_hash=?1 AND t.conversation_kind=?2 AND t.channel_id=?3 AND t.conversation_id=?4 AND t.member_id=?5 AND t.revoked_at IS NULL AND t.expires_at>CAST(strftime('%s','now') AS REAL) AND m.deleted=0 AND (t.thread_id IS NULL OR EXISTS(SELECT 1 FROM thread_participants p WHERE p.channel_id=t.channel_id AND p.thread_id=t.thread_id AND p.member_id=t.member_id AND p.deleted=0)) AND ((t.binding_version=0 AND NOT EXISTS(SELECT 1 FROM chat_member_bindings b WHERE b.conversation_kind=t.conversation_kind AND b.channel_id=t.channel_id AND b.conversation_id=t.conversation_id AND b.member_id=t.member_id)) OR EXISTS(SELECT 1 FROM chat_member_bindings b WHERE b.conversation_kind=t.conversation_kind AND b.channel_id=t.channel_id AND b.conversation_id=t.conversation_id AND b.member_id=t.member_id AND b.version=t.binding_version AND (t.attempt_message_id IS NULL OR (b.session_id=t.attempt_session_id AND b.host_id=t.attempt_host_id AND b.provider=t.attempt_provider)))) AND (t.attempt_message_id IS NULL OR EXISTS(SELECT 1 FROM chat_wake_deliveries d WHERE d.conversation_kind=t.conversation_kind AND d.channel_id=t.channel_id AND d.conversation_id=t.conversation_id AND d.member_id=t.member_id AND d.message_id=t.attempt_message_id AND d.session_id=t.attempt_session_id AND d.host_id=t.attempt_host_id AND d.provider=t.attempt_provider AND d.binding_version=t.binding_version AND d.retry_token=t.attempt_retry_token AND d.state IN ('stored','in_flight','consumed'))))",params![hash,scope.kind(),scope.channel_id(),scope.id(),member],|r|r.get(0))?;
        Ok(valid)
    }
    pub fn reconcile_chat_wake(
        &self,
        scope: &ConversationRef,
        message: &str,
        member: &str,
        state: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ChatError> {
        self.reconcile_scoped_wake(scope, message, member, state, error)
    }
    pub fn bind_chat_member(
        &self,
        scope: &ConversationRef,
        member: &str,
        target: &MemberSessionTarget,
    ) -> Result<ChatMemberBindingRecord, ChatError> {
        self.bind_chat_member_with_project(scope, member, target, None)
    }
    pub fn bind_chat_member_with_project(
        &self,
        scope: &ConversationRef,
        member: &str,
        target: &MemberSessionTarget,
        location: Option<&pharos_api::ProjectLocation>,
    ) -> Result<ChatMemberBindingRecord, ChatError> {
        if member == crate::DEFAULT_HUMAN_MEMBER_ID {
            return Err(ChatError::InvalidRequest(
                "the human owner cannot be bound to an Agent Session".into(),
            ));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, true)?;
        if member.is_empty()
            || member.len() > 40
            || !member
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_@.-".contains(&c))
        {
            return Err(ChatError::InvalidRequest(
                "invalid Agent member identity".into(),
            ));
        }
        if scope.thread_id().is_some() {
            Self::member_nick(&tx, scope.channel_id(), member)?;
        }
        let result = Self::upsert_scoped_binding(
            &tx,
            scope,
            member,
            &target.host_id,
            &target.provider,
            &target.session_id,
        )?;
        Self::associate_session_project_in_conn(&tx, scope, location)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn set_thread_assignee(
        &self,
        scope: &ConversationRef,
        member: Option<&str>,
    ) -> Result<(), ChatError> {
        self.patch_chat_thread(scope, None, None, None, Some(member))?;
        Ok(())
    }
    pub(crate) fn require_scoped_binding(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<(), ChatError> {
        let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM chat_member_bindings b JOIN channel_memberships m ON m.channel_id=b.channel_id AND m.member_id=b.member_id WHERE b.conversation_kind=?1 AND b.channel_id=?2 AND b.conversation_id=?3 AND b.member_id=?4 AND m.deleted=0 AND m.member_id!='human' AND (b.thread_id IS NULL OR EXISTS(SELECT 1 FROM thread_participants p WHERE p.channel_id=b.channel_id AND p.thread_id=b.thread_id AND p.member_id=b.member_id AND p.deleted=0)))",params![scope.kind(),scope.channel_id(),scope.id(),member],|r|r.get(0))?;
        if !valid {
            return Err(ChatError::InvalidRequest(format!(
                "recipient {member} has no eligible binding in this conversation"
            )));
        }
        Ok(())
    }
    pub(crate) fn resolve_chat_recipients(
        conn: &Connection,
        scope: &ConversationRef,
        author: &str,
        explicit: &[String],
    ) -> Result<Vec<String>, ChatError> {
        Self::member_nick(conn, scope.channel_id(), author)?;
        let mut targets = explicit.to_vec();
        if targets.is_empty()
            && author == crate::DEFAULT_HUMAN_MEMBER_ID
            && scope.thread_id().is_some()
        {
            let assignment: Option<String> = conn.query_row(
                "SELECT default_assignee_member_id FROM chat_threads WHERE channel_id=?1 AND id=?2",
                params![scope.channel_id(), scope.id()],
                |r| r.get(0),
            )?;
            if let Some(member) = assignment {
                targets.push(member);
            }
        }
        targets.sort();
        targets.dedup();
        for member in &targets {
            let member_kind:Option<String>=conn.query_row("SELECT COALESCE(kind,'agent') FROM channel_memberships WHERE channel_id=?1 AND member_id=?2 AND deleted=0",params![scope.channel_id(),member],|r|r.get(0)).optional()?;
            match member_kind.as_deref() {
                None => return Err(ChatError::MemberNotFound(member.clone())),
                Some(_) if member == crate::DEFAULT_HUMAN_MEMBER_ID => {}
                _ => Self::require_scoped_binding(conn, scope, member)?,
            }
        }
        Ok(targets)
    }
    pub fn remove_chat_binding(
        &self,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<bool, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, false)?;
        if Self::binding_in_scope(&tx, scope, member)?.is_none() {
            return Ok(false);
        }
        let changed = Self::invalidate_scoped_binding(&tx, scope, member, "binding_removed")?;
        tx.commit()?;
        Ok(changed)
    }
    pub(crate) fn invalidate_scoped_binding(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
        reason: &str,
    ) -> Result<bool, ChatError> {
        let changed=conn.execute("DELETE FROM chat_member_bindings WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND member_id=?4",params![scope.kind(),scope.channel_id(),scope.id(),member])?>0;
        conn.execute("UPDATE chat_wake_deliveries SET state='failed',error=?1 WHERE conversation_kind=?2 AND channel_id=?3 AND conversation_id=?4 AND member_id=?5 AND state='pending'",params![reason,scope.kind(),scope.channel_id(),scope.id(),member])?;
        conn.execute("UPDATE chat_member_tokens SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason=?1 WHERE conversation_kind=?2 AND channel_id=?3 AND conversation_id=?4 AND member_id=?5 AND revoked_at IS NULL",params![reason,scope.kind(),scope.channel_id(),scope.id(),member])?;
        if scope.thread_id().is_some() {
            conn.execute("UPDATE chat_threads SET default_assignee_member_id=NULL WHERE channel_id=?1 AND id=?2 AND default_assignee_member_id=?3",params![scope.channel_id(),scope.id(),member])?;
        }
        Ok(changed)
    }
    pub fn chat_deliveries(
        &self,
        scope: &ConversationRef,
        message: Option<&str>,
    ) -> Result<Vec<WakeDeliveryRecord>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        let sql = format!(
            "{} WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND (?4 IS NULL OR message_id=?4) ORDER BY (SELECT rowid FROM chat_messages WHERE id=message_id),member_id",
            crate::delivery::DELIVERY_SELECT
        );
        Ok(conn
            .prepare(&sql)?
            .query_map(
                params![scope.kind(), scope.channel_id(), scope.id(), message],
                crate::delivery::map_delivery_row,
            )?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn claim_chat_wake(
        &self,
        scope: &ConversationRef,
        message: &str,
        member: &str,
        version: Option<i64>,
    ) -> Result<Option<WakeDeliveryRecord>, ChatError> {
        self.claim_scoped_wake(scope, message, member, version)
    }
    pub fn complete_chat_wake(
        &self,
        scope: &ConversationRef,
        message: &str,
        member: &str,
        attempt: &str,
        state: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ChatError> {
        self.complete_scoped_wake(scope, message, member, attempt, state, error)
    }
}
