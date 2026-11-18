//! Canonical Channel/Thread operations sharing the durable chat connection.
use crate::model::*;
use crate::{ChatError, ChatService, SenderIdentity, SqliteChatStore, WakeDeliveryState};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn nonempty(value: &str, label: &str) -> Result<String, ChatError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(ChatError::InvalidRequest(format!("empty {label}")));
    }
    Ok(value.into())
}
fn hash(value: &serde_json::Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}
fn strings(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<String>, ChatError> {
    Ok(conn
        .prepare(sql)?
        .query_map(values, |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn projects(
    conn: &Connection,
    channel: &str,
    thread: Option<&str>,
) -> Result<Vec<String>, ChatError> {
    if let Some(thread) = thread {
        strings(
            conn,
            "SELECT project_id FROM thread_projects WHERE channel_id=?1 AND thread_id=?2 ORDER BY project_id",
            params![channel, thread],
        )
    } else {
        strings(
            conn,
            "SELECT project_id FROM channel_projects WHERE channel_id=?1 ORDER BY project_id",
            [channel],
        )
    }
}
fn replace_projects(
    conn: &Connection,
    scope: &ConversationRef,
    ids: &[String],
) -> Result<(), ChatError> {
    for id in ids {
        nonempty(id, "project ID")?;
    }
    match scope {
        ConversationRef::Channel { channel_id } => {
            conn.execute(
                "DELETE FROM channel_projects WHERE channel_id=?1",
                [channel_id],
            )?;
            for id in ids {
                conn.execute(
                    "INSERT OR IGNORE INTO channel_projects VALUES (?1,?2)",
                    params![channel_id, id],
                )?;
            }
        }
        ConversationRef::Thread {
            channel_id,
            thread_id,
        } => {
            conn.execute(
                "DELETE FROM thread_projects WHERE channel_id=?1 AND thread_id=?2",
                params![channel_id, thread_id],
            )?;
            for id in ids {
                conn.execute(
                    "INSERT OR IGNORE INTO thread_projects VALUES (?1,?2,?3)",
                    params![channel_id, thread_id, id],
                )?;
            }
        }
    }
    Ok(())
}

impl SqliteChatStore {
    fn chat_last_activity(
        conn: &Connection,
        scope: &ConversationRef,
    ) -> Result<Option<String>, ChatError> {
        let value: Option<f64> = conn.query_row(
            "SELECT MAX(ts) FROM chat_messages WHERE channel_id=?1 AND thread_id IS ?2",
            params![scope.channel_id(), scope.thread_id()],
            |r| r.get(0),
        )?;
        value
            .map(pharos_api::chat::format_chat_timestamp)
            .transpose()
            .map_err(ChatError::Store)
    }

    /// Stored identity survives a tombstone for owner reconciliation and receipt
    /// completion. This never admits a send, a binding or a new credential.
    pub(crate) fn validate_saved_conversation(
        conn: &Connection,
        scope: &ConversationRef,
    ) -> Result<(), ChatError> {
        let channel: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE id=?1)",
            [scope.channel_id()],
            |r| r.get(0),
        )?;
        let child = if let Some(thread) = scope.thread_id() {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE channel_id=?1 AND id=?2)",
                params![scope.channel_id(), thread],
                |r| r.get::<_, bool>(0),
            )?
        } else {
            true
        };
        if !channel || !child {
            return Err(ChatError::NotFound("conversation".into()));
        }
        Ok(())
    }
    pub fn chat_message(
        &self,
        scope: &ConversationRef,
        id: &str,
    ) -> Result<ChatMessage, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        Self::chat_message_in_conn(&conn, scope, id)
    }
    fn chat_receipt_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        message: &str,
    ) -> Result<ChatReceiptState, ChatError> {
        let states = strings(
            conn,
            "SELECT state FROM chat_wake_deliveries WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND message_id=?4",
            params![scope.kind(), scope.channel_id(), scope.id(), message],
        )?;
        let states = states
            .iter()
            .map(|raw| WakeDeliveryState::parse(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let reason:Option<String>=conn.query_row("SELECT automatic_delivery_reason FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3",params![message,scope.channel_id(),scope.thread_id()],|r|r.get(0))?;
        if states.contains(&WakeDeliveryState::Uncertain) {
            return Ok(ChatReceiptState::DeliveryUncertain);
        }
        if states.is_empty() {
            return Ok(if reason.is_some() {
                ChatReceiptState::DeliveryRejected
            } else {
                ChatReceiptState::Stored
            });
        }
        if states.iter().all(|s| *s == WakeDeliveryState::Failed) {
            return Ok(ChatReceiptState::DeliveryRejected);
        }
        if reason.is_some() || states.contains(&WakeDeliveryState::Failed) {
            return Ok(ChatReceiptState::DeliveryMixed);
        }
        if states.iter().all(|s| *s == WakeDeliveryState::Consumed) {
            return Ok(ChatReceiptState::Consumed);
        }
        if states
            .iter()
            .any(|s| matches!(s, WakeDeliveryState::Pending | WakeDeliveryState::InFlight))
        {
            return Ok(ChatReceiptState::Pending);
        }
        Ok(ChatReceiptState::Delivered)
    }
    /// Historical titles are only used for explicit companion-store migration.
    /// Normal requests must always use ConversationRef with exact IDs.
    pub fn legacy_channel_map(&self) -> Result<Vec<(String, String)>, ChatError> {
        Ok(self
            .lock()?
            .prepare(
                "SELECT legacy_name,channel_id FROM chat_legacy_channel_map ORDER BY legacy_name",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn validate_conversation(
        conn: &Connection,
        scope: &ConversationRef,
        write: bool,
    ) -> Result<(), ChatError> {
        nonempty(scope.channel_id(), "channel ID")?;
        let channel: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE id=?1 AND deleted=0)",
            [scope.channel_id()],
            |r| r.get(0),
        )?;
        if !channel {
            return Err(ChatError::NotFound("conversation".into()));
        }
        if let Some(thread) = scope.thread_id() {
            nonempty(thread, "thread ID")?;
            let status: Option<String> = conn
                .query_row(
                    "SELECT status FROM chat_threads WHERE channel_id=?1 AND id=?2",
                    params![scope.channel_id(), thread],
                    |r| r.get(0),
                )
                .optional()?;
            match status.as_deref() {
                None => return Err(ChatError::NotFound("conversation".into())),
                Some("archived") if write => {
                    return Err(ChatError::Conflict(
                        "thread is archived; reopen before sending".into(),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn channel_in_conn(conn: &Connection, id: &str) -> Result<ChannelSummary, ChatError> {
        Self::validate_conversation(conn, &ConversationRef::channel(id), false)?;
        Ok(ChannelSummary {
            channel_id: id.into(),
            title: conn.query_row("SELECT title FROM channels WHERE id=?1", [id], |r| r.get(0))?,
            project_ids: projects(conn, id, None)?,
            member_ids: strings(
                conn,
                "SELECT member_id FROM channel_memberships WHERE channel_id=?1 AND deleted=0 ORDER BY member_id",
                [id],
            )?,
            unread_count: Self::chat_unread_in_conn(conn, &ConversationRef::channel(id), "human")?,
            last_activity_at: Self::chat_last_activity(conn, &ConversationRef::channel(id))?,
        })
    }
    fn child_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
    ) -> Result<ThreadSummary, ChatError> {
        Self::validate_conversation(conn, scope, false)?;
        let thread = scope
            .thread_id()
            .ok_or_else(|| ChatError::InvalidRequest("expected child conversation".into()))?;
        let (title,root,assignee,status)=conn.query_row("SELECT title,root_message_id,default_assignee_member_id,status FROM chat_threads WHERE channel_id=?1 AND id=?2",params![scope.channel_id(),thread],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        Ok(ThreadSummary {
            thread_id: thread.into(),
            channel_id: scope.channel_id().into(),
            title,
            root_message_id: root,
            default_assignee_member_id: assignee,
            status,
            project_ids: projects(conn, scope.channel_id(), Some(thread))?,
            participant_ids: strings(
                conn,
                "SELECT p.member_id FROM thread_participants p JOIN channel_memberships m ON m.channel_id=p.channel_id AND m.member_id=p.member_id WHERE p.channel_id=?1 AND p.thread_id=?2 AND p.deleted=0 AND m.deleted=0 ORDER BY p.member_id",
                params![scope.channel_id(), thread],
            )?,
            unread_count: Self::chat_unread_in_conn(conn, scope, "human")?,
            last_activity_at: Self::chat_last_activity(conn, scope)?,
        })
    }
    fn creation_replay<T: serde::de::DeserializeOwned>(
        conn: &Connection,
        kind: &str,
        channel: &str,
        key: &str,
        fingerprint: &str,
    ) -> Result<Option<T>, ChatError> {
        let found:Option<(String,String)>=conn.query_row("SELECT request_hash,response_json FROM chat_creation_idempotency WHERE kind=?1 AND channel_id=?2 AND sender_id='human' AND idempotency_key=?3",params![kind,channel,key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match found {
            Some((old, _)) if old != fingerprint => Err(ChatError::Conflict(
                "idempotency key reused with different creation parameters".into(),
            )),
            Some((_, json)) => Ok(Some(serde_json::from_str(&json)?)),
            None => Ok(None),
        }
    }
    fn record_creation(
        conn: &Connection,
        kind: &str,
        channel: &str,
        key: &str,
        fingerprint: &str,
        id: &str,
        response: &impl serde::Serialize,
    ) -> Result<(), ChatError> {
        conn.execute(
            "INSERT INTO chat_creation_idempotency VALUES (?1,?2,'human',?3,?4,?5,?6)",
            params![
                kind,
                channel,
                key,
                fingerprint,
                id,
                serde_json::to_string(response)?
            ],
        )?;
        Ok(())
    }
    pub(crate) fn chat_message_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        id: &str,
    ) -> Result<ChatMessage, ChatError> {
        let (sender,name,text,ts,targets,parent):(Option<String>,String,String,f64,String,Option<String>)=conn.query_row("SELECT author_member_id,author_nick,text,ts,target_member_ids_json,reply_to_message_id FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3",params![id,scope.channel_id(),scope.thread_id()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?.ok_or_else(||ChatError::NotFound("message".into()))?;
        let reply_to=parent.map(|parent|->Result<Option<ChatReplyRef>,ChatError>{
            Ok(conn.query_row("SELECT author_nick,text FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3",params![parent,scope.channel_id(),scope.thread_id()],|r|Ok(ChatReplyRef {message_id:parent.clone(),sender_name:r.get(0)?,preview:r.get(1)?})).optional()?)
        }).transpose()?.flatten();
        Ok(ChatMessage {
            id: id.into(),
            conversation: scope.clone(),
            sender_id: sender.unwrap_or_default(),
            sender_name: name,
            sender_avatar_seed: None,
            text,
            timestamp: pharos_api::chat::format_chat_timestamp(ts).map_err(ChatError::Store)?,
            receipt: Self::chat_receipt_in_conn(conn, scope, id)?,
            target_member_ids: serde_json::from_str(&targets)?,
            reply_to,
        })
    }
    pub(crate) fn send_chat_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
    ) -> Result<ChatMessage, ChatError> {
        Self::send_chat_with_budget_in_conn(
            conn,
            scope,
            sender,
            request,
            crate::DEFAULT_MAX_AUTO_HOPS,
        )
    }
    pub(crate) fn send_chat_with_budget_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        budget: i64,
    ) -> Result<ChatMessage, ChatError> {
        Self::send_chat_with_identity_in_conn(conn, scope, sender, request, budget, None)
    }
    pub(crate) fn send_chat_with_identity_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        budget: i64,
        entity_id: Option<&str>,
    ) -> Result<ChatMessage, ChatError> {
        Ok(
            Self::send_chat_result_in_conn(conn, scope, sender, request, budget, entity_id)?
                .message,
        )
    }
    /// The dispatch projection and public message use the same admission path.
    pub(crate) fn send_chat_result_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        budget: i64,
        entity_id: Option<&str>,
    ) -> Result<crate::SendWithDeliveriesResult, ChatError> {
        Self::validate_conversation(conn, scope, true)?;
        if let Some(key) = &request.idempotency_key {
            nonempty(key, "idempotency key")?;
        }
        if sender.member_id == crate::DEFAULT_HUMAN_MEMBER_ID {
            Self::ensure_human_in_room(conn, scope.channel_id())?;
        }
        Self::member_nick(conn, scope.channel_id(), &sender.member_id)?;
        let is_human = sender.member_id == crate::DEFAULT_HUMAN_MEMBER_ID;
        let origin = if !is_human {
            if let Some(parent) = request.reply_to_message_id.as_deref() {
                Self::chat_message_in_conn(conn, scope, parent)?;
                conn.query_row("SELECT m.chain_id FROM chat_messages m WHERE m.id=?1 AND m.channel_id=?2 AND m.thread_id IS ?3 AND EXISTS(SELECT 1 FROM chat_wake_deliveries d JOIN chat_member_bindings b ON b.conversation_kind=d.conversation_kind AND b.channel_id=d.channel_id AND b.conversation_id=d.conversation_id AND b.member_id=d.member_id AND b.version=d.binding_version AND b.session_id=d.session_id AND b.host_id=d.host_id AND b.provider=d.provider WHERE d.message_id=m.id AND d.conversation_kind=?4 AND d.channel_id=?2 AND d.conversation_id=?5 AND d.member_id=?6 AND d.state IN ('stored','in_flight','consumed'))",params![parent,scope.channel_id(),scope.thread_id(),scope.kind(),scope.id(),sender.member_id],|r|r.get::<_,Option<String>>(0)).optional()?.flatten()
            } else {
                None
            }
        } else {
            None
        };
        let mut result = Self::send_message_with_identity_in_tx(
            conn,
            scope,
            sender,
            request,
            origin.as_deref(),
            is_human,
            budget,
            entity_id,
        )?;
        let message = Self::chat_message_in_conn(conn, scope, &result.message.id)?;
        conn.execute("UPDATE chat_send_idempotency SET response_json=?1 WHERE conversation_kind=?2 AND channel_id=?3 AND conversation_id=?4 AND sender_id=?5 AND message_id=?6",params![serde_json::to_string(&message)?,scope.kind(),scope.channel_id(),scope.id(),sender.member_id,message.id])?;
        result.message = message;
        Ok(result)
    }
}

impl ChatService for SqliteChatStore {
    fn create_channel(
        &self,
        title: &str,
        project_ids: &[String],
        members: &[String],
        key: &str,
    ) -> Result<ChannelSummary, ChatError> {
        let title = nonempty(title, "channel title")?;
        let key = nonempty(key, "idempotency key")?;
        let fingerprint =
            hash(&serde_json::json!({"title":title,"projectIds":project_ids,"memberIds":members}));
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(previous) = Self::creation_replay(&tx, "channel", "", &key, &fingerprint)? {
            tx.commit()?;
            return Ok(previous);
        }
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO channels VALUES (?1,?2,?3,0)",
            params![id, title, now()],
        )?;
        tx.execute(
            "INSERT INTO channel_memberships VALUES (?1,?2,'human','Human','human',0)",
            params![Uuid::new_v4().to_string(), id],
        )?;
        for member in members {
            nonempty(member, "member ID")?;
            tx.execute(
                "INSERT OR IGNORE INTO channel_memberships VALUES (?1,?2,?3,?3,'agent',0)",
                params![Uuid::new_v4().to_string(), id, member],
            )?;
        }
        replace_projects(&tx, &ConversationRef::channel(&id), project_ids)?;
        let result = Self::channel_in_conn(&tx, &id)?;
        Self::record_creation(&tx, "channel", "", &key, &fingerprint, &id, &result)?;
        tx.commit()?;
        Ok(result)
    }
    fn get_channel(&self, id: &str) -> Result<ChannelSummary, ChatError> {
        Self::channel_in_conn(&*self.lock()?, id)
    }
    fn list_channels(&self) -> Result<Vec<ChannelSummary>, ChatError> {
        let conn = self.lock()?;
        strings(
            &conn,
            "SELECT id FROM channels WHERE deleted=0 ORDER BY created_at,id",
            [],
        )?
        .iter()
        .map(|id| Self::channel_in_conn(&conn, id))
        .collect()
    }
    fn update_channel(
        &self,
        id: &str,
        title: Option<&str>,
        project_ids: Option<&[String]>,
    ) -> Result<ChannelSummary, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, &ConversationRef::channel(id), false)?;
        if let Some(title) = title {
            tx.execute(
                "UPDATE channels SET title=?1 WHERE id=?2",
                params![nonempty(title, "title")?, id],
            )?;
        }
        if let Some(ids) = project_ids {
            replace_projects(&tx, &ConversationRef::channel(id), ids)?;
        }
        let result = Self::channel_in_conn(&tx, id)?;
        tx.commit()?;
        Ok(result)
    }
    fn create_thread(
        &self,
        channel: &str,
        title: &str,
        root: Option<&str>,
        project_ids: &[String],
        key: &str,
    ) -> Result<ThreadSummary, ChatError> {
        let title = nonempty(title, "thread title")?;
        let key = nonempty(key, "idempotency key")?;
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, &ConversationRef::channel(channel), false)?;
        let fingerprint =
            hash(&serde_json::json!({"title":title,"rootMessageId":root,"projectIds":project_ids}));
        if let Some(previous) = Self::creation_replay(&tx, "thread", channel, &key, &fingerprint)? {
            tx.commit()?;
            return Ok(previous);
        }
        if let Some(root) = root {
            Self::chat_message_in_conn(&tx, &ConversationRef::channel(channel), root)?;
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads WHERE channel_id=?1 AND root_message_id=?2)",params![channel,root],|r|r.get(0))?;
            if exists {
                return Err(ChatError::Conflict(
                    "root message already has a thread".into(),
                ));
            }
        }
        let id = Uuid::new_v4().to_string();
        let scope = ConversationRef::thread(channel, &id);
        let ts = now();
        tx.execute("INSERT INTO chat_threads (id,channel_id,title,root_message_id,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?5)",params![id,channel,title,root,ts])?;
        replace_projects(&tx, &scope, project_ids)?;
        let result = Self::child_in_conn(&tx, &scope)?;
        Self::record_creation(&tx, "thread", channel, &key, &fingerprint, &id, &result)?;
        tx.commit()?;
        Ok(result)
    }
    fn get_thread(&self, scope: &ConversationRef) -> Result<ThreadSummary, ChatError> {
        Self::child_in_conn(&*self.lock()?, scope)
    }
    fn list_threads(&self, channel: &str) -> Result<Vec<ThreadSummary>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, &ConversationRef::channel(channel), false)?;
        strings(
            &conn,
            "SELECT id FROM chat_threads WHERE channel_id=?1 ORDER BY created_at,id",
            [channel],
        )?
        .iter()
        .map(|id| Self::child_in_conn(&conn, &ConversationRef::thread(channel, id)))
        .collect()
    }
    fn update_thread(
        &self,
        scope: &ConversationRef,
        title: Option<&str>,
        projects: Option<&[String]>,
        status: Option<&str>,
    ) -> Result<ThreadSummary, ChatError> {
        self.patch_chat_thread(scope, title, projects, status, None)
    }
    fn list_messages(
        &self,
        scope: &ConversationRef,
        limit: Option<u32>,
        since: Option<&str>,
    ) -> Result<Vec<ChatMessage>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        let after = if let Some(id) = since {
            Self::chat_message_in_conn(&conn, scope, id)?;
            conn.query_row("SELECT rowid FROM chat_messages WHERE id=?1", [id], |r| {
                r.get::<_, i64>(0)
            })?
        } else {
            0
        };
        let sql = if since.is_some() {
            "SELECT id FROM chat_messages WHERE channel_id=?1 AND thread_id IS ?2 AND rowid>?3 ORDER BY rowid ASC LIMIT ?4"
        } else {
            "SELECT id FROM (SELECT id,rowid AS ordinal FROM chat_messages WHERE channel_id=?1 AND thread_id IS ?2 AND rowid>?3 ORDER BY rowid DESC LIMIT ?4) ORDER BY ordinal"
        };
        let ids = strings(
            &conn,
            sql,
            params![
                scope.channel_id(),
                scope.thread_id(),
                after,
                limit.unwrap_or(40).clamp(1, 200)
            ],
        )?;
        ids.iter()
            .map(|id| Self::chat_message_in_conn(&conn, scope, id))
            .collect()
    }
    fn send_message(
        &self,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
    ) -> Result<ChatMessage, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = Self::send_chat_in_conn(&tx, scope, sender, request)?;
        tx.commit()?;
        Ok(result)
    }
    fn reply_once(
        &self,
        scope: &ConversationRef,
        request: ReplyChatMessageRequest,
    ) -> Result<ChatMessage, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = Self::reply_chat_in_conn(&tx, scope, request, &self.scope_id)?;
        tx.commit()?;
        Ok(result)
    }
}

impl SqliteChatStore {
    pub(crate) fn reply_chat_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        request: ReplyChatMessageRequest,
        namespace: &str,
    ) -> Result<ChatMessage, ChatError> {
        let tx = conn;

        let stable_id = if request.idempotency_key.is_none() {
            request
                .message_id
                .as_deref()
                .map(|id| crate::chat_reply_once_id(namespace, scope, &request.as_member, id))
        } else {
            None
        };
        let key = match request.idempotency_key {
            Some(key) => nonempty(&key, "idempotency key")?,
            None => {
                let original = request.message_id.as_deref().ok_or_else(|| {
                    ChatError::InvalidRequest(
                        "replyOnce requires messageId or idempotencyKey".into(),
                    )
                })?;
                hash(&serde_json::json!([
                    "chat-reply-v3",
                    namespace,
                    scope,
                    request.as_member,
                    original
                ]))
            }
        };
        let sender = SenderIdentity {
            member_id: request.as_member,
            nick: String::new(),
        };
        let fingerprint = Self::reply_request_fingerprint(
            &sender.member_id,
            &request.text,
            request.message_id.as_deref(),
            &request.target_member_ids,
        );
        Self::validate_conversation(tx, scope, true)?;
        if sender.member_id == crate::DEFAULT_HUMAN_MEMBER_ID {
            Self::ensure_human_in_room(tx, scope.channel_id())?;
        }
        Self::member_nick(tx, scope.channel_id(), &sender.member_id)?;
        let receipts:Vec<(String,String,String)>=tx.prepare("SELECT request_hash,message_id,as_member FROM chat_reply_idempotency WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND idempotency_key=?4 AND (as_member=?5 OR as_member='')")?.query_map(params![scope.kind(),scope.channel_id(),scope.id(),key,sender.member_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        if receipts.len() > 1 {
            return Err(ChatError::Conflict(
                "multiple retained reply receipts; reconcile before retrying".into(),
            ));
        }
        if let Some((previous, id, previous_member)) = receipts.into_iter().next() {
            if !previous.is_empty() && previous != fingerprint {
                return Err(ChatError::Conflict(
                    "idempotency key reused with different reply parameters".into(),
                ));
            }
            let result = Self::chat_message_in_conn(tx, scope, &id)?;
            if previous.is_empty() || previous_member.is_empty() {
                let actual = Self::reply_request_fingerprint(
                    &result.sender_id,
                    &result.text,
                    result.reply_to.as_ref().map(|r| r.message_id.as_str()),
                    &result.target_member_ids,
                );
                if actual != fingerprint {
                    return Err(ChatError::Conflict("historical reply routing differs; inspect its explicit origin and recipients".into()));
                }
                tx.execute("UPDATE chat_reply_idempotency SET as_member=?1,request_hash=?2 WHERE conversation_kind=?3 AND channel_id=?4 AND conversation_id=?5 AND idempotency_key=?6 AND as_member=?7",params![sender.member_id,fingerprint,scope.kind(),scope.channel_id(),scope.id(),key,previous_member])?;
            }
            return Ok(result);
        }
        if let Some(id) = stable_id.as_deref() {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id=?1)",
                [id],
                |r| r.get(0),
            )?;
            if exists {
                let result = Self::chat_message_in_conn(tx, scope, id)?;
                let actual = Self::reply_request_fingerprint(
                    &result.sender_id,
                    &result.text,
                    result.reply_to.as_ref().map(|r| r.message_id.as_str()),
                    &result.target_member_ids,
                );
                if actual != fingerprint {
                    return Err(ChatError::Conflict(
                        "reply conflict: stable identity already has different text or routing"
                            .into(),
                    ));
                }
                return Ok(result);
            }
        }
        let reply_origin = request.message_id.clone();
        let result = Self::send_chat_with_identity_in_conn(
            tx,
            scope,
            &sender,
            SendChatMessageRequest {
                text: request.text,
                target_member_ids: request.target_member_ids,
                reply_to_message_id: request.message_id,
                idempotency_key: None,
            },
            crate::DEFAULT_MAX_AUTO_HOPS,
            stable_id.as_deref(),
        )?;
        if let Some(origin) = reply_origin {
            tx.execute("UPDATE chat_wake_deliveries SET state='consumed',consumed_at=?1,updated_at=?1,error=NULL WHERE conversation_kind=?2 AND channel_id=?3 AND conversation_id=?4 AND message_id=?5 AND member_id=?6 AND state IN ('stored','in_flight') AND EXISTS(SELECT 1 FROM chat_member_bindings b WHERE b.conversation_kind=chat_wake_deliveries.conversation_kind AND b.channel_id=chat_wake_deliveries.channel_id AND b.conversation_id=chat_wake_deliveries.conversation_id AND b.member_id=chat_wake_deliveries.member_id AND b.version=chat_wake_deliveries.binding_version AND b.session_id=chat_wake_deliveries.session_id AND b.host_id=chat_wake_deliveries.host_id AND b.provider=chat_wake_deliveries.provider)",params![now(),scope.kind(),scope.channel_id(),scope.id(),origin,sender.member_id])?;
        }
        tx.execute("INSERT INTO chat_reply_idempotency (conversation_kind,channel_id,thread_id,conversation_id,idempotency_key,as_member,text_hash,request_hash,message_id,created_at,response_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?7,?8,?9,?10)",params![scope.kind(),scope.channel_id(),scope.thread_id(),scope.id(),key,sender.member_id,fingerprint,result.id,now(),serde_json::to_string(&result)?])?;
        Ok(result)
    }
}

impl SqliteChatStore {
    pub fn patch_chat_thread(
        &self,
        scope: &ConversationRef,
        title: Option<&str>,
        project_ids: Option<&[String]>,
        status: Option<&str>,
        assignee: Option<Option<&str>>,
    ) -> Result<ThreadSummary, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = Self::child_in_conn(&tx, scope)?;
        if let Some(Some(member)) = assignee {
            if status.unwrap_or(&current.status) != "open" {
                return Err(ChatError::Conflict(
                    "reopen the Thread before assigning work".into(),
                ));
            }
            Self::require_scoped_binding(&tx, scope, member)?;
        }

        if let Some(title) = title {
            tx.execute(
                "UPDATE chat_threads SET title=?1,updated_at=?2 WHERE channel_id=?3 AND id=?4",
                params![
                    nonempty(title, "title")?,
                    now(),
                    scope.channel_id(),
                    scope.id()
                ],
            )?;
        }
        if let Some(ids) = project_ids {
            replace_projects(&tx, scope, ids)?;
        }
        if let Some(status) = status {
            if !["open", "archived"].contains(&status) {
                return Err(ChatError::InvalidRequest(
                    "status must be open or archived".into(),
                ));
            }
            tx.execute(
                "UPDATE chat_threads SET status=?1,updated_at=?2 WHERE channel_id=?3 AND id=?4",
                params![status, now(), scope.channel_id(), scope.id()],
            )?;
            // The shared durable lifecycle guard also covers replica updates.
        }
        if let Some(member) = assignee {
            tx.execute("UPDATE chat_threads SET default_assignee_member_id=?1,updated_at=?2 WHERE channel_id=?3 AND id=?4",params![member,now(),scope.channel_id(),scope.id()])?;
        }
        let result = Self::child_in_conn(&tx, scope)?;
        tx.commit()?;
        Ok(result)
    }
}
