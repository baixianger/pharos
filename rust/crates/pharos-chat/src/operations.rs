//! Scope-exact operations on the same durable store and delivery engine.
use crate::{ChatError, ConversationRef, MemberEnrollment, MemberSessionTarget, SqliteChatStore};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use uuid::Uuid;
impl SqliteChatStore {
    pub(crate) fn chat_unread_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<u32, ChatError> {
        Ok(conn.query_row("SELECT COUNT(*) FROM chat_messages m WHERE m.channel_id=?1 AND m.thread_id IS ?2 AND COALESCE(m.author_member_id,'')!=?3 AND m.rowid>COALESCE((SELECT through_rowid FROM chat_read_cursors WHERE conversation_kind=?4 AND channel_id=?1 AND conversation_id=?5 AND member_id=?3),0)",params![scope.channel_id(),scope.thread_id(),member,scope.kind(),scope.id()],|r|r.get(0))?)
    }
    pub(crate) fn require_chat_member(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<(), ChatError> {
        Self::validate_conversation(conn, scope, false)?;
        Self::member_nick(conn, scope.channel_id(), member)?;
        if scope.thread_id().is_some() && member != "human" {
            let present:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM thread_participants WHERE channel_id=?1 AND thread_id=?2 AND member_id=?3 AND deleted=0)",params![scope.channel_id(),scope.id(),member],|r|r.get(0))?;
            if !present {
                return Err(ChatError::MemberNotFound(member.into()));
            }
        }
        Ok(())
    }
    pub fn chat_members(&self, scope: &ConversationRef) -> Result<Vec<Value>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        let result=conn.prepare("SELECT member_id,nick,kind FROM channel_memberships m WHERE channel_id=?1 AND deleted=0 AND (?2 IS NULL OR member_id='human' OR EXISTS(SELECT 1 FROM thread_participants p WHERE p.channel_id=m.channel_id AND p.thread_id=?2 AND p.member_id=m.member_id AND p.deleted=0)) ORDER BY member_id")?.query_map(params![scope.channel_id(),scope.thread_id()],|r|Ok(json!({"memberId":r.get::<_,String>(0)?,"nick":r.get::<_,String>(1)?,"kind":r.get::<_,Option<String>>(2)?})))?.collect::<rusqlite::Result<_>>()?;
        Ok(result)
    }
    pub fn chat_bindings(
        &self,
        scope: &ConversationRef,
    ) -> Result<Vec<crate::ChatMemberBindingRecord>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        let ids:Vec<String>=conn.prepare("SELECT member_id FROM chat_member_bindings WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 ORDER BY member_id")?.query_map(params![scope.kind(),scope.channel_id(),scope.id()],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
        ids.iter()
            .map(|id| {
                Self::binding_in_scope(&conn, scope, id)?
                    .ok_or_else(|| ChatError::MemberNotFound(id.clone()))
            })
            .collect()
    }
    pub fn chat_bindings_for_member(&self, member: &str) -> Result<Vec<Value>, ChatError> {
        let conn = self.lock()?;
        let rows=conn.prepare("SELECT b.conversation_kind,b.channel_id,b.thread_id,b.session_id,b.host_id,b.provider,b.version,b.updated_at FROM chat_member_bindings b JOIN channels c ON c.id=b.channel_id JOIN channel_memberships m ON m.channel_id=b.channel_id AND m.member_id=b.member_id WHERE b.member_id=?1 AND c.deleted=0 AND m.deleted=0 AND (b.thread_id IS NULL OR EXISTS(SELECT 1 FROM thread_participants p WHERE p.channel_id=b.channel_id AND p.thread_id=b.thread_id AND p.member_id=b.member_id AND p.deleted=0)) ORDER BY b.channel_id,b.conversation_kind,b.conversation_id")?.query_map([member],|r| {
            let channel:String=r.get(1)?;let thread:Option<String>=r.get(2)?;let scope=if let Some(thread)=thread {ConversationRef::thread(channel,thread)}else{ConversationRef::channel(channel)};
            Ok(json!({"conversation":scope,"memberId":member,"sessionId":r.get::<_,String>(3)?,"hostId":r.get::<_,String>(4)?,"provider":r.get::<_,String>(5)?,"version":r.get::<_,i64>(6)?,"updatedAt":pharos_api::chat::format_chat_timestamp(r.get::<_,f64>(7)?).map_err(|_|rusqlite::Error::InvalidQuery)?}))
        })?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
    pub fn enroll_chat_member(
        &self,
        scope: &ConversationRef,
        member: &str,
        nick: &str,
        target: Option<&MemberSessionTarget>,
    ) -> Result<MemberEnrollment, ChatError> {
        self.enroll_chat_member_with_project(scope, member, nick, target, None)
    }
    pub fn enroll_chat_member_with_project(
        &self,
        scope: &ConversationRef,
        member: &str,
        nick: &str,
        target: Option<&MemberSessionTarget>,
        location: Option<&pharos_api::ProjectLocation>,
    ) -> Result<MemberEnrollment, ChatError> {
        if member.is_empty()
            || member == "human"
            || member.len() > 40
            || !member
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_@.-".contains(&c))
            || nick.trim().is_empty()
            || nick.chars().count() > 120
        {
            return Err(ChatError::InvalidRequest(
                "invalid Agent identity or nick".into(),
            ));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, true)?;
        if scope.thread_id().is_some() {
            Self::member_nick(&tx, scope.channel_id(), member)?;
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM thread_participants WHERE channel_id=?1 AND thread_id=?2 AND member_id=?3 AND deleted=0)",params![scope.channel_id(),scope.id(),member],|r|r.get(0))?;
            if exists {
                return Err(ChatError::Conflict("memberAlreadyExists".into()));
            }
            tx.execute("INSERT INTO thread_participants(channel_id,thread_id,member_id,deleted) VALUES(?1,?2,?3,0) ON CONFLICT(thread_id,member_id) DO UPDATE SET deleted=0",params![scope.channel_id(),scope.id(),member])?;
        } else {
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM channel_memberships WHERE channel_id=?1 AND member_id=?2 AND deleted=0)",params![scope.channel_id(),member],|r|r.get(0))?;
            if exists {
                return Err(ChatError::Conflict("memberAlreadyExists".into()));
            }
            tx.execute("INSERT INTO channel_memberships VALUES(?1,?2,?3,?4,'agent',0) ON CONFLICT(channel_id,member_id) DO UPDATE SET nick=excluded.nick,kind='agent',deleted=0",params![Uuid::new_v4().to_string(),scope.channel_id(),member,nick.trim()])?;
        }
        let binding = target
            .map(|t| {
                Self::upsert_scoped_binding(
                    &tx,
                    scope,
                    member,
                    &t.host_id,
                    &t.provider,
                    &t.session_id,
                )
            })
            .transpose()?;
        let associated_project_id = if target.is_some() {
            Self::associate_session_project_in_conn(&tx, scope, location)?
        } else {
            None
        };
        let token =
            Self::issue_scoped_member_token_in_conn(&tx, scope, member, 3600.0, true, None)?;
        tx.commit()?;
        Ok(MemberEnrollment {
            token,
            binding,
            associated_project_id,
        })
    }
    pub fn issue_chat_member_token(
        &self,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<String, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, true)?;
        Self::require_chat_member(&tx, scope, member)?;
        let token =
            Self::issue_scoped_member_token_in_conn(&tx, scope, member, 3600.0, true, None)?;
        tx.commit()?;
        Ok(token)
    }
    pub fn revoke_chat_member_tokens(
        &self,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<usize, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, false)?;
        // Count before the parent-token trigger can revoke the same grants.
        let reads = tx.execute("UPDATE chat_child_read_capabilities SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='owner_revoked' WHERE channel_id=?1 AND (?2 IS NULL OR thread_id=?2) AND member_id=?3 AND revoked_at IS NULL",params![scope.channel_id(),scope.thread_id(),member])?;
        let writes = tx.execute("UPDATE chat_member_tokens SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='owner_revoked' WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND member_id=?4 AND revoked_at IS NULL",params![scope.kind(),scope.channel_id(),scope.id(),member])?;
        tx.commit()?;
        Ok(reads + writes)
    }

    pub fn ack_chat_messages(
        &self,
        scope: &ConversationRef,
        member: &str,
        up_to: Option<&str>,
        token: Option<&str>,
    ) -> Result<usize, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::require_chat_member(&tx, scope, member)?;
        if let Some(token) = token {
            let cap = Self::authenticate_chat_token_in_conn(&tx, scope, token)?
                .ok_or_else(|| ChatError::CapabilityRejected("revoked capability".into()))?;
            if cap.member_id != member {
                return Err(ChatError::CapabilityRejected("wrong member".into()));
            }
        }
        let through: i64 = if let Some(id) = up_to {
            Self::chat_message_in_conn(&tx, scope, id)?;
            tx.query_row("SELECT rowid FROM chat_messages WHERE id=?1", [id], |r| {
                r.get(0)
            })?
        } else {
            tx.query_row("SELECT COALESCE(MAX(rowid),0) FROM chat_messages WHERE channel_id=?1 AND thread_id IS ?2",params![scope.channel_id(),scope.thread_id()],|r|r.get(0))?
        };
        tx.execute("INSERT INTO chat_read_cursors VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(conversation_kind,conversation_id,member_id) DO UPDATE SET through_rowid=MAX(through_rowid,excluded.through_rowid)",params![scope.kind(),scope.channel_id(),scope.thread_id(),scope.id(),member,through])?;
        let consumed = if member == "human" {
            0
        } else {
            tx.execute("UPDATE chat_wake_deliveries SET state='consumed',consumed_at=CAST(strftime('%s','now') AS REAL),updated_at=CAST(strftime('%s','now') AS REAL) WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND member_id=?4 AND state='stored' AND message_id IN (SELECT id FROM chat_messages WHERE channel_id=?2 AND thread_id IS ?5 AND rowid<=?6) AND EXISTS(SELECT 1 FROM chat_member_bindings b WHERE b.conversation_kind=chat_wake_deliveries.conversation_kind AND b.channel_id=chat_wake_deliveries.channel_id AND b.conversation_id=chat_wake_deliveries.conversation_id AND b.member_id=chat_wake_deliveries.member_id AND b.version=chat_wake_deliveries.binding_version AND b.session_id=chat_wake_deliveries.session_id AND b.host_id=chat_wake_deliveries.host_id AND b.provider=chat_wake_deliveries.provider)",params![scope.kind(),scope.channel_id(),scope.id(),member,scope.thread_id(),through])?
        };
        tx.commit()?;
        Ok(consumed)
    }
    pub fn chat_admission(
        &self,
        scope: &ConversationRef,
        message: &str,
    ) -> Result<crate::AutomaticDeliveryAdmission, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        Self::chat_message_in_conn(&conn, scope, message)?;
        Self::message_admission_in_conn(&conn, scope, message)
    }
    pub fn dispatch_chat_superagent(
        &self,
        scope: &ConversationRef,
        request: crate::SendChatMessageRequest,
        budget: u32,
    ) -> Result<crate::ChatMessage, ChatError> {
        if !(1..=32).contains(&budget) {
            return Err(ChatError::InvalidRequest(
                "maxAutomaticDeliveries must be 1..=32".into(),
            ));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, true)?;
        let cfg = Self::scoped_superagent_config_in_conn(&tx, scope)?;
        let member = cfg
            .member_id
            .as_deref()
            .filter(|_| cfg.mode != "none")
            .ok_or_else(|| {
                ChatError::Conflict("configure a bound SuperAgent before dispatching".into())
            })?;
        Self::require_scoped_binding(&tx, scope, member)?;
        let b = Self::binding_in_scope(&tx, scope, member)?
            .ok_or_else(|| ChatError::MemberNotFound(member.into()))?;
        if Some(b.session_id.as_str()) != cfg.session_id.as_deref()
            || Some(b.host_id.as_str()) != cfg.host_id.as_deref()
        {
            return Err(ChatError::Conflict(
                "SuperAgent binding changed; explicitly configure it again".into(),
            ));
        }
        let request = crate::SendChatMessageRequest {
            target_member_ids: vec![member.into()],
            ..request
        };
        let m = Self::send_chat_with_budget_in_conn(
            &tx,
            scope,
            &crate::SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            request,
            i64::from(budget),
        )?;
        tx.commit()?;
        Ok(m)
    }
}
