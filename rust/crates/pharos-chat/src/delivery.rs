//! Transactional Thread delivery, member bindings, programmatic anti-loop
//! chains, per-thread SuperAgent configuration, and GitHub repo bindings.

use crate::ConversationRef;
use pharos_api::{ChatMessage, ChatReceiptState, SendChatMessageRequest};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::ChatError;
use crate::service::SenderIdentity;
use crate::store::{DEFAULT_HUMAN_MEMBER_ID, SqliteChatStore, unix_secs};

/// Default hard cap on automatic agent-to-agent / SuperAgent hops per human chain.
pub const DEFAULT_MAX_AUTO_HOPS: i64 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeDeliveryState {
    Stored,
    Pending,
    InFlight,
    Uncertain,
    Consumed,
    Failed,
}

impl WakeDeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Uncertain => "uncertain",
            Self::Consumed => "consumed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ChatError> {
        match raw.trim() {
            "stored" => Ok(Self::Stored),
            "pending" => Ok(Self::Pending),
            "in_flight" => Ok(Self::InFlight),
            "uncertain" => Ok(Self::Uncertain),
            "consumed" | "completed" => Ok(Self::Consumed),
            "failed" => Ok(Self::Failed),
            other => Err(ChatError::Store(format!("unknown wake state: {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeDeliveryRecord {
    pub conversation: ConversationRef,
    pub message_id: String,
    pub member_id: String,
    pub session_id: String,
    pub host_id: String,
    pub provider: String,
    pub binding_version: i64,
    pub state: WakeDeliveryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    pub chain_depth: i64,
    pub updated_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_at: Option<f64>,
}

/// Input to the once-only historical JSON importer, never a routing API.
#[derive(Debug, Clone)]
pub struct LegacyChannelBinding {
    pub legacy_channel: String,
    pub member_id: String,
    pub host_id: String,
    pub provider: String,
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMemberBindingRecord {
    pub conversation: ConversationRef,
    pub member_id: String,
    pub host_id: String,
    pub provider: String,
    pub session_id: String,
    pub version: i64,
    pub updated_at: f64,
}

pub struct MemberSessionTarget {
    pub host_id: String,
    pub provider: String,
    pub session_id: String,
}

/// A short-lived capability is returned only to the enrolling caller.
pub struct MemberEnrollment {
    pub associated_project_id: Option<String>,
    pub token: String,
    pub binding: Option<ChatMemberBindingRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoChainRecord {
    pub chain_id: String,
    pub conversation: ConversationRef,
    pub origin_message_id: String,
    pub max_hops: i64,
    pub used_hops: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticDeliveryAdmissionState {
    Queued,
    Partial,
    Stopped,
    NotQueued,
}

/// Durable admission describes queue creation, never provider consumption.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticDeliveryAdmission {
    pub admission: AutomaticDeliveryAdmissionState,
    pub queued_targets: Vec<String>,
    pub reason: Option<String>,
    pub chain: Option<AutoChainRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSuperAgentConfig {
    pub conversation: ConversationRef,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub status: String,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelGitHubRepoRecord {
    pub channel_id: String,
    pub github_host: String,
    pub repo_id: String,
    pub full_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
    pub allowed_events: Vec<String>,
    pub enabled: bool,
    pub created_at: f64,
}

#[derive(Debug, Clone)]
pub struct SendWithDeliveriesResult {
    pub message: ChatMessage,
    pub deliveries: Vec<WakeDeliveryRecord>,
    pub chain: Option<AutoChainRecord>,
    pub exhausted_reason: Option<String>,
}

fn map_channel_github_repo_row(row: &Row<'_>) -> rusqlite::Result<ChannelGitHubRepoRecord> {
    let events_raw: String = row.get(5)?;
    let allowed_events = serde_json::from_str(&events_raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(ChannelGitHubRepoRecord {
        channel_id: row.get(0)?,
        github_host: row.get(1)?,
        repo_id: row.get(2)?,
        full_name: row.get(3)?,
        installation_id: row.get(4)?,
        allowed_events,
        enabled: row.get::<_, i64>(6)? != 0,
        created_at: row.get(7)?,
    })
}

fn conversation_from_columns(
    row: &Row<'_>,
    kind_column: usize,
    channel_column: usize,
    thread_column: usize,
) -> rusqlite::Result<ConversationRef> {
    let kind: String = row.get(kind_column)?;
    let channel: String = row.get(channel_column)?;
    let thread: Option<String> = row.get(thread_column)?;
    match (kind.as_str(), thread) {
        ("channel", None) => Ok(ConversationRef::channel(channel)),
        ("thread", Some(thread)) => Ok(ConversationRef::thread(channel, thread)),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(crate) fn map_delivery_row(row: &Row<'_>) -> rusqlite::Result<WakeDeliveryRecord> {
    let state_raw: String = row.get(7)?;
    let state = WakeDeliveryState::parse(&state_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(WakeDeliveryRecord {
        conversation: conversation_from_columns(row, 14, 15, 16)?,
        message_id: row.get(1)?,
        member_id: row.get(2)?,
        session_id: row.get(3)?,
        host_id: row.get(4)?,
        provider: row.get(5)?,
        binding_version: row.get(6)?,
        state,
        error: row.get(8)?,
        retry_token: row.get(9)?,
        chain_id: row.get(10)?,
        chain_depth: row.get(11)?,
        updated_at: row.get(12)?,
        consumed_at: row.get(13)?,
    })
}

pub(crate) const DELIVERY_SELECT: &str =
    "SELECT conversation_id, message_id, member_id, session_id, host_id, provider,
       binding_version, state, error, retry_token, chain_id, chain_depth, updated_at, consumed_at,
       conversation_kind,channel_id,thread_id
       FROM chat_wake_deliveries";

impl SqliteChatStore {
    pub(crate) fn binding_in_conn(
        conn: &Connection,
        room_id: &str,
        member: &str,
    ) -> Result<Option<ChatMemberBindingRecord>, ChatError> {
        Self::binding_in_scope(conn, &ConversationRef::channel(room_id), member)
    }

    pub(crate) fn binding_in_scope(
        conn: &Connection,
        scope: &ConversationRef,
        member: &str,
    ) -> Result<Option<ChatMemberBindingRecord>, ChatError> {
        Ok(conn
            .query_row(
                "SELECT conversation_id, member_id, host_id, provider, session_id, version, updated_at
             FROM chat_member_bindings WHERE conversation_id = ?1 AND member_id = ?2 AND conversation_kind=?3 AND channel_id=?4",
                params![scope.id(), member,scope.kind(),scope.channel_id()],
                |r| {
                    Ok(ChatMemberBindingRecord {
                        conversation: scope.clone(),
                        member_id: r.get(1)?,
                        host_id: r.get(2)?,
                        provider: r.get(3)?,
                        session_id: r.get(4)?,
                        version: r.get(5)?,
                        updated_at: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// One-time import, never replaying an old JSON file over newer bindings
    /// or resurrecting a binding removed after migration. Preserve the file.
    pub fn import_legacy_bindings(
        &self,
        bindings: &[LegacyChannelBinding],
    ) -> Result<(), ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS chat_migrations (name TEXT PRIMARY KEY)")?;
        let imported: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_migrations WHERE name = 'json_bindings_v1')",
            [],
            |r| r.get(0),
        )?;
        if !imported {
            for binding in bindings {
                // Only the frozen migration map or an exact saved UUID can
                // establish historical ownership. A reused current title must
                // never redirect a retained Session binding to another Channel.
                let ids: Vec<String> = tx.prepare(
                    "SELECT channel_id FROM chat_legacy_channel_map WHERE legacy_name=?1 UNION SELECT id FROM channels WHERE id=?1"
                )?.query_map([&binding.legacy_channel], |r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
                let room_id = match ids.as_slice() {
                    [id] => id.clone(),
                    [] => return Err(ChatError::Conflict(
                        "legacy binding has no frozen Channel identity; reconcile before import"
                            .into(),
                    )),
                    _ => return Err(ChatError::Conflict(
                        "legacy binding has ambiguous Channel identity; reconcile before import"
                            .into(),
                    )),
                };
                if Self::binding_in_conn(&tx, &room_id, &binding.member_id)?.is_none() {
                    Self::upsert_binding_in_conn(
                        &tx,
                        &room_id,
                        &binding.member_id,
                        &binding.host_id,
                        &binding.provider,
                        &binding.session_id,
                    )?;
                }
            }
            tx.execute(
                "INSERT INTO chat_migrations(name) VALUES ('json_bindings_v1')",
                [],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn legacy_bindings_imported(&self) -> Result<bool, ChatError> {
        Ok(self.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_migrations WHERE name='json_bindings_v1')",
            [],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn upsert_binding_in_conn(
        conn: &Connection,
        room_id: &str,
        member: &str,
        host: &str,
        provider: &str,
        session: &str,
    ) -> Result<ChatMemberBindingRecord, ChatError> {
        Self::upsert_scoped_binding(
            conn,
            &ConversationRef::channel(room_id),
            member,
            host,
            provider,
            session,
        )
    }

    pub(crate) fn upsert_scoped_binding(
        conn: &Connection,
        scope: &ConversationRef,
        member_id: &str,
        host_id: &str,
        provider: &str,
        session_id: &str,
    ) -> Result<ChatMemberBindingRecord, ChatError> {
        Self::validate_conversation(conn, scope, true)?;
        let room_id = scope.id();
        let member_id = member_id.trim();
        let session_id = session_id.trim();
        if member_id.is_empty() || session_id.is_empty() {
            return Err(ChatError::InvalidRequest(
                "member_id and session_id are required".into(),
            ));
        }
        let host_id = if host_id.trim().is_empty() {
            "local"
        } else {
            host_id.trim()
        };
        let now = unix_secs();
        let existing_version: Option<i64> = conn
            .query_row(
                "SELECT MAX(version) FROM (
                    SELECT version FROM chat_member_bindings WHERE conversation_id=?1 AND member_id=?2 AND conversation_kind=?3 AND channel_id=?4
                    UNION ALL SELECT version FROM chat_binding_epochs WHERE conversation_id=?1 AND member_id=?2 AND conversation_kind=?3 AND channel_id=?4
                    UNION ALL SELECT binding_version FROM chat_member_tokens WHERE conversation_id=?1 AND member_id=?2 AND conversation_kind=?3 AND channel_id=?4
                    UNION ALL SELECT binding_version FROM chat_wake_deliveries WHERE conversation_id=?1 AND member_id=?2 AND conversation_kind=?3 AND channel_id=?4)",
                params![room_id, member_id,scope.kind(),scope.channel_id()],
                |row| row.get(0),
            )?;
        if let Some(existing) = Self::binding_in_scope(conn, scope, member_id)?
            && existing.host_id == host_id
            && existing.provider == provider
            && existing.session_id == session_id
        {
            return Ok(existing);
        }
        let version = existing_version.unwrap_or(0) + 1;
        conn.execute(
            "INSERT INTO chat_binding_epochs(conversation_kind, channel_id, thread_id,conversation_id,member_id,version) VALUES (?4, ?5, ?6,?1,?2,?3)
            ON CONFLICT(conversation_kind,conversation_id,member_id) DO UPDATE SET version=excluded.version",
            params![room_id, member_id, version,scope.kind(),scope.channel_id(),scope.thread_id()],
        )?;
        if let Some(thread) = scope.thread_id() {
            Self::member_nick(conn, scope.channel_id(), member_id)?;
            conn.execute("INSERT INTO thread_participants (channel_id,thread_id,member_id,deleted) VALUES (?1,?2,?3,0) ON CONFLICT(thread_id,member_id) DO UPDATE SET deleted=0",params![scope.channel_id(),thread,member_id])?;
        } else {
            let existing_member_id: Option<String> = conn
                .query_row(
                    "SELECT id FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2",
                    params![room_id, member_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(id) = existing_member_id {
                conn.execute(
                "UPDATE channel_memberships SET deleted = 0, kind = COALESCE(kind, 'agent') WHERE id = ?1",
                params![id],
            )?;
            } else {
                let membership_id = Uuid::new_v4().to_string();
                conn.execute(
                "INSERT INTO channel_memberships (id, channel_id, member_id, nick, kind, deleted)
                 VALUES (?1, ?2, ?3, ?4, 'agent', 0)",
                params![membership_id, room_id, member_id, member_id],
            )?;
            }
        }
        conn.execute(
            "INSERT INTO chat_member_bindings (conversation_kind, channel_id, thread_id,conversation_id, member_id, host_id, provider, session_id, version, updated_at)
             VALUES (?8, ?9, ?10,?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(conversation_kind,conversation_id, member_id) DO UPDATE SET
               host_id = excluded.host_id,
               provider = excluded.provider,
               session_id = excluded.session_id,
               version = excluded.version,
               updated_at = excluded.updated_at",
            params![room_id, member_id, host_id, provider, session_id, version, now,scope.kind(),scope.channel_id(),scope.thread_id()],
        )?;
        // Prevent older pending deliveries from being delivered to the new session,
        // and revoke prior member capability tokens bound to the old session.
        conn.execute(
            "UPDATE chat_wake_deliveries
             SET state = 'failed', error = 'binding_changed', updated_at = ?1
             WHERE conversation_id = ?2 AND member_id = ?3 AND state='pending' AND binding_version < ?4 AND conversation_kind=?5 AND channel_id=?6",
            params![now, room_id, member_id, version,scope.kind(),scope.channel_id()],
        )?;
        conn.execute(
            "UPDATE chat_member_tokens
             SET revoked_at = ?1
             WHERE conversation_id = ?2 AND member_id = ?3 AND revoked_at IS NULL AND conversation_kind=?4 AND channel_id=?5",
            params![now, room_id, member_id,scope.kind(),scope.channel_id()],
        )?;
        Ok(ChatMemberBindingRecord {
            conversation: scope.clone(),
            member_id: member_id.to_string(),
            host_id: host_id.to_string(),
            provider: provider.to_string(),
            session_id: session_id.to_string(),
            version,
            updated_at: now,
        })
    }

    fn get_message_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        message_id: &str,
    ) -> Result<Option<ChatMessage>, ChatError> {
        match Self::chat_message_in_conn(conn, scope, message_id) {
            Ok(message) => Ok(Some(message)),
            Err(ChatError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Persist a message and its admitted deliveries in one transaction.
    /// Scope and sender identity determine origin authority inside admission.
    pub fn send_chat_with_deliveries(
        &self,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        max_hops: i64,
    ) -> Result<SendWithDeliveriesResult, ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = Self::send_chat_result_in_conn(&tx, scope, sender, request, max_hops, None)?;
        tx.commit()?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_message_with_identity_in_tx(
        tx: &Connection,
        scope: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        chain_id: Option<&str>,
        is_human_origin: bool,
        max_hops: i64,
        entity_id: Option<&str>,
    ) -> Result<SendWithDeliveriesResult, ChatError> {
        Self::validate_conversation(tx, scope, true)?;
        let room_id = scope.id();
        Self::member_nick(tx, scope.channel_id(), &sender.member_id)?;
        let text = request.text.trim();
        if text.is_empty() {
            return Err(ChatError::InvalidRequest("empty message text".into()));
        }
        let idempotency_key = request
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut normalized_targets: Vec<String> = request
            .target_member_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        normalized_targets.sort();
        normalized_targets.dedup();
        let normalized_reply_to = request
            .reply_to_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let mut fingerprint_payload = serde_json::json!({
            "senderId": sender.member_id,
            "text": text,
            "targetMemberIds": normalized_targets,
            "replyToMessageId": normalized_reply_to,
        });
        // Preserve historical default fingerprints, but a caller may not reuse
        // one key to silently change an explicitly configured chain budget.
        if max_hops != DEFAULT_MAX_AUTO_HOPS {
            fingerprint_payload["maxAutomaticDeliveries"] = serde_json::json!(max_hops.max(1));
        }
        let fingerprint_payload = fingerprint_payload.to_string();
        let text_hash = format!("{:x}", Sha256::digest(fingerprint_payload.as_bytes()));
        if let Some(ref idem) = idempotency_key {
            let rows:Vec<(String,String,String)>=tx.prepare("SELECT message_id,sender_id,text_hash FROM chat_send_idempotency WHERE conversation_kind=?1 AND channel_id=?2 AND conversation_id=?3 AND idempotency_key=?4 AND (sender_id=?5 OR sender_id='')")?.query_map(params![scope.kind(),scope.channel_id(),scope.id(),idem,sender.member_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            if rows.len() > 1 {
                return Err(ChatError::Conflict(
                    "multiple retained idempotency receipts; reconcile before retrying".into(),
                ));
            }
            if let Some((msg_id, previous_sender, previous_hash)) = rows.into_iter().next() {
                let found=Self::get_message_in_conn(tx,scope,&msg_id)?.ok_or_else(||ChatError::Conflict("idempotent send is missing its original message; reconcile before retrying".into()))?;
                Self::chat_message_in_conn(tx, scope, &msg_id)?;
                if found.sender_id != sender.member_id {
                    return Err(ChatError::Conflict(
                        "retained receipt cannot establish this sender identity".into(),
                    ));
                }
                if previous_sender.is_empty() || previous_hash.is_empty() {
                    let mut targets = found.target_member_ids.clone();
                    targets.sort();
                    targets.dedup();
                    let mut retained = serde_json::json!({"senderId":found.sender_id,"text":found.text.trim(),"targetMemberIds":targets,"replyToMessageId":found.reply_to.as_ref().map(|r|r.message_id.as_str()).unwrap_or("")});
                    if max_hops != DEFAULT_MAX_AUTO_HOPS {
                        let budget:Option<i64>=tx.query_row("SELECT c.max_hops FROM chat_messages m JOIN chat_auto_chains c ON c.chain_id=m.chain_id WHERE m.id=?1 AND m.channel_id=?2 AND m.thread_id IS ?3",params![msg_id,scope.channel_id(),scope.thread_id()],|r|r.get(0)).optional()?;
                        let budget = budget.ok_or_else(|| {
                            ChatError::Conflict(
                                "historical send has no authoritative automatic budget".into(),
                            )
                        })?;
                        retained["maxAutomaticDeliveries"] = serde_json::json!(budget);
                    }
                    let retained = format!("{:x}", Sha256::digest(retained.to_string().as_bytes()));
                    if retained != text_hash {
                        return Err(ChatError::Conflict("historical send parameters differ; inspect the saved sender, origin and recipients".into()));
                    }
                    tx.execute("UPDATE chat_send_idempotency SET sender_id=?1,text_hash=?2 WHERE conversation_kind=?3 AND channel_id=?4 AND conversation_id=?5 AND idempotency_key=?6 AND sender_id=?7",params![sender.member_id,text_hash,scope.kind(),scope.channel_id(),scope.id(),idem,previous_sender])?;
                } else if previous_sender != sender.member_id || previous_hash != text_hash {
                    return Err(ChatError::Conflict(
                        "idempotency key reused with different send parameters".into(),
                    ));
                }
                return Self::replayed_send_result(tx, scope, found);
            }
        }
        let max_hops = max_hops.max(1);
        let author_nick = Self::member_nick(tx, scope.channel_id(), &sender.member_id)?;
        let target_member_ids = Self::resolve_chat_recipients(
            tx,
            scope,
            &sender.member_id,
            &request.target_member_ids,
        )?;
        let id = entity_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let ts = unix_secs();
        if let Some(parent) = request.reply_to_message_id.as_deref() {
            Self::chat_message_in_conn(tx, scope, parent)?;
        }
        tx.execute("INSERT INTO chat_messages (id,channel_id,thread_id,author_member_id,author_nick,text,ts,reply_to_message_id,target_member_ids_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![id,scope.channel_id(),scope.thread_id(),sender.member_id,author_nick,text,ts,request.reply_to_message_id,serde_json::to_string(&target_member_ids)?])?;
        if let Some(idem) = idempotency_key {
            tx.execute(
                "INSERT INTO chat_send_idempotency
                 (conversation_kind, channel_id,thread_id, conversation_id, idempotency_key, sender_id, text_hash, message_id, created_at)
                 VALUES (?7, ?8, ?9,?1, ?2, ?3, ?4, ?5, ?6)",
                params![room_id, idem, sender.member_id, text_hash, id, ts,scope.kind(),scope.channel_id(),scope.thread_id()],
            )?;
        }

        // Resolve or create the anti-loop chain inside the same transaction.
        let mut exhausted_reason: Option<String> = None;
        let active_chain_id: String;
        let mut used_hops: i64 = 0;
        let mut chain_max_hops = max_hops;

        if is_human_origin {
            active_chain_id = chain_id
                .filter(|c| !c.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            tx.execute(
                "INSERT INTO chat_auto_chains (conversation_kind, channel_id,thread_id, chain_id, conversation_id, origin_message_id, max_hops, used_hops, exhausted_reason, created_at, updated_at)
                 VALUES (?6, ?7, ?8,?1, ?2, ?3, ?4, 0, NULL, ?5, ?5)",
                params![active_chain_id, room_id, id, max_hops, ts,scope.kind(),scope.channel_id(),scope.thread_id()],
            )?;
        } else if let Some(cid) = chain_id.filter(|c| !c.trim().is_empty()) {
            #[allow(clippy::type_complexity)]
        let row: Option<(i64, i64, Option<String>)> = tx
                .query_row(
                    "SELECT max_hops, used_hops, exhausted_reason FROM chat_auto_chains WHERE chain_id = ?1 AND conversation_id = ?2 AND conversation_kind=?3 AND channel_id=?4",
                    params![cid, room_id,scope.kind(),scope.channel_id()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match row {
                Some((m, u, ex)) => {
                    active_chain_id = cid.to_string();
                    chain_max_hops = m;
                    used_hops = u;
                    exhausted_reason = ex;
                }
                None => {
                    // Unknown origin chain cannot reset or mint fresh auto-hop budget.
                    active_chain_id = cid.to_string();
                    used_hops = max_hops;
                    exhausted_reason = Some("unknown_origin_chain".to_string());
                }
            }
        } else {
            active_chain_id = Uuid::new_v4().to_string();
            used_hops = max_hops;
            if target_member_ids
                .iter()
                .any(|m| m != DEFAULT_HUMAN_MEMBER_ID && m != &sender.member_id)
            {
                exhausted_reason = Some("missing_origin_chain".to_string());
            }
        }

        let mut deliveries = Vec::new();
        for target_member in &target_member_ids {
            if target_member == DEFAULT_HUMAN_MEMBER_ID || target_member == &sender.member_id {
                continue;
            }
            let binding: Option<(String, String, String, i64)> = tx
                .query_row(
                    "SELECT session_id, host_id, provider, version
                     FROM chat_member_bindings
                     WHERE conversation_id = ?1 AND member_id = ?2 AND conversation_kind=?3 AND channel_id=?4",
                    params![room_id, target_member,scope.kind(),scope.channel_id()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((session_id, host_id, provider, binding_version)) = binding else {
                continue;
            };

            if !is_human_origin {
                if used_hops >= chain_max_hops {
                    if exhausted_reason.is_none() {
                        exhausted_reason = Some(format!(
                            "auto_hop_limit_reached ({used_hops}/{chain_max_hops})"
                        ));
                    }
                    tx.execute(
                        "UPDATE chat_auto_chains SET exhausted_reason = ?1, updated_at = ?2 WHERE chain_id = ?3 AND conversation_id=?4 AND conversation_kind=?5 AND channel_id=?6",
                        params![exhausted_reason, ts, active_chain_id, room_id,scope.kind(),scope.channel_id()],
                    )?;
                    continue;
                }
                used_hops += 1;
                tx.execute(
                    "UPDATE chat_auto_chains SET used_hops = ?1, updated_at = ?2 WHERE chain_id = ?3 AND conversation_id=?4 AND conversation_kind=?5 AND channel_id=?6",
                    params![used_hops, ts, active_chain_id, room_id,scope.kind(),scope.channel_id()],
                )?;
            }

            let chain_depth = if is_human_origin { 0 } else { used_hops };
            tx.execute(
                "INSERT OR IGNORE INTO chat_wake_deliveries
                 (conversation_kind, channel_id,thread_id, conversation_id, message_id, member_id, session_id, host_id, provider, binding_version, state, chain_id, chain_depth, updated_at)
                 VALUES (?11, ?12,?13, ?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?10)",
                params![
                    room_id,
                    id,
                    target_member,
                    session_id,
                    host_id,
                    provider,
                    binding_version,
                    active_chain_id,
                    chain_depth,
                    ts,scope.kind(),scope.channel_id(),scope.thread_id()
                ],
            )?;
            deliveries.push(WakeDeliveryRecord {
                conversation: scope.clone(),
                message_id: id.clone(),
                member_id: target_member.clone(),
                session_id,
                host_id,
                provider,
                binding_version,
                state: WakeDeliveryState::Pending,
                error: None,
                retry_token: None,
                chain_id: Some(active_chain_id.clone()),
                chain_depth,
                updated_at: ts,
                consumed_at: None,
            });
        }

        tx.execute(
            "UPDATE chat_messages SET chain_id = ?1, automatic_delivery_reason = ?2 WHERE id = ?3 AND conversation_id=?4",
            params![active_chain_id, exhausted_reason, id, room_id],
        )?;

        let msg = Self::chat_message_in_conn(tx, scope, &id)?;
        let chain =
            Self::auto_chain_in_conn(tx, &active_chain_id)?.filter(|c| c.conversation == *scope);
        Ok(SendWithDeliveriesResult {
            message: msg,
            deliveries,
            chain,
            exhausted_reason,
        })
    }

    pub(crate) fn reply_request_fingerprint(
        member: &str,
        text: &str,
        parent: Option<&str>,
        targets: &[String],
    ) -> String {
        let mut targets: Vec<_> = targets
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        targets.sort_unstable();
        targets.dedup();
        let request = serde_json::json!({
            "asMember": member.trim(), "text": text.trim(),
            "messageId": parent.map(str::trim).filter(|s| !s.is_empty()),
            "targetMemberIds": targets,
        });
        format!("{:x}", Sha256::digest(request.to_string().as_bytes()))
    }

    fn replayed_send_result(
        conn: &Connection,
        scope: &ConversationRef,
        mut message: ChatMessage,
    ) -> Result<SendWithDeliveriesResult, ChatError> {
        let admission = Self::message_admission_in_conn(conn, scope, &message.id)?;
        match admission.admission {
            AutomaticDeliveryAdmissionState::Stopped => {
                message.receipt = ChatReceiptState::DeliveryRejected
            }
            AutomaticDeliveryAdmissionState::Partial => {
                message.receipt = ChatReceiptState::DeliveryMixed
            }
            _ => {}
        }
        Ok(SendWithDeliveriesResult {
            message,
            deliveries: Vec::new(),
            chain: admission.chain,
            exhausted_reason: admission.reason,
        })
    }

    pub(crate) fn message_admission_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        message_id: &str,
    ) -> Result<AutomaticDeliveryAdmission, ChatError> {
        let (chain_id, reason):(Option<String>,Option<String>)=conn.query_row(
            "SELECT chain_id,automatic_delivery_reason FROM chat_messages WHERE conversation_id=?1 AND id=?2 AND channel_id=?3 AND thread_id IS ?4",
            params![scope.id(),message_id,scope.channel_id(),scope.thread_id()],|r|Ok((r.get(0)?,r.get(1)?)),
        ).optional()?.ok_or_else(||ChatError::NotFound(message_id.into()))?;
        let mut stmt=conn.prepare("SELECT member_id FROM chat_wake_deliveries WHERE conversation_id=?1 AND message_id=?2 AND conversation_kind=?3 AND channel_id=?4 ORDER BY member_id")?;
        let queued_targets = stmt
            .query_map(
                params![scope.id(), message_id, scope.kind(), scope.channel_id()],
                |r| r.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let chain = match chain_id {
            Some(id) => Self::auto_chain_in_conn(conn, &id)?.filter(|c| c.conversation == *scope),
            None => None,
        };
        let admission = match (queued_targets.is_empty(), reason.is_some()) {
            (false, false) => AutomaticDeliveryAdmissionState::Queued,
            (false, true) => AutomaticDeliveryAdmissionState::Partial,
            (true, true) => AutomaticDeliveryAdmissionState::Stopped,
            (true, false) => AutomaticDeliveryAdmissionState::NotQueued,
        };
        Ok(AutomaticDeliveryAdmission {
            admission,
            queued_targets,
            reason,
            chain,
        })
    }

    pub(crate) fn claim_scoped_wake(
        &self,
        scope: &ConversationRef,
        message_id: &str,
        member_id: &str,
        expected_binding_version: Option<i64>,
    ) -> Result<Option<WakeDeliveryRecord>, ChatError> {
        let mut conn = self.lock()?;
        Self::validate_conversation(&conn, scope, true)?;
        let room_id = scope.id();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let target_info: Option<(String, i64)> = tx
            .query_row(
                "SELECT d.session_id, m.rowid
                 FROM chat_wake_deliveries d
                 JOIN chat_messages m ON m.id = d.message_id AND m.conversation_id = d.conversation_id
                 JOIN chat_member_bindings b ON b.conversation_id=d.conversation_id AND b.conversation_kind=d.conversation_kind AND b.channel_id=d.channel_id AND b.member_id=d.member_id
                    AND b.version=d.binding_version AND b.session_id=d.session_id AND b.host_id=d.host_id AND b.provider=d.provider
                 WHERE d.conversation_id = ?1 AND d.message_id = ?2 AND d.member_id = ?3 AND d.state = 'pending' AND d.conversation_kind=?4 AND d.channel_id=?5",
                params![room_id, message_id, member_id,scope.kind(),scope.channel_id()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((session_id, target_rowid)) = target_info else {
            return Ok(None);
        };
        let active_or_uncertain: i64 = tx.query_row(
            "SELECT COUNT(*) FROM chat_wake_deliveries
             WHERE session_id = ?1 AND state IN ('in_flight', 'uncertain')",
            params![session_id],
            |r| r.get(0),
        )?;
        if active_or_uncertain > 0 {
            return Ok(None);
        }
        let older_pending: i64 = tx.query_row(
            "SELECT COUNT(*) FROM chat_wake_deliveries d
             JOIN chat_messages m ON m.id = d.message_id AND m.conversation_id = d.conversation_id
             WHERE d.session_id = ?1 AND d.state = 'pending' AND m.rowid < ?2",
            params![session_id, target_rowid],
            |r| r.get(0),
        )?;
        if older_pending > 0 {
            return Ok(None);
        }

        let token = Uuid::new_v4().to_string();
        let now = unix_secs();
        let updated = if let Some(ver) = expected_binding_version {
            tx.execute(
                "UPDATE chat_wake_deliveries
                 SET state = 'in_flight', retry_token = ?1, error = NULL, updated_at = ?2
                 WHERE conversation_id = ?3 AND message_id = ?4 AND member_id = ?5 AND state = 'pending' AND binding_version = ?6 AND conversation_kind=?7 AND channel_id=?8",
                params![token, now, room_id, message_id, member_id, ver,scope.kind(),scope.channel_id()],
            )?
        } else {
            tx.execute(
                "UPDATE chat_wake_deliveries
                 SET state = 'in_flight', retry_token = ?1, error = NULL, updated_at = ?2
                 WHERE conversation_id = ?3 AND message_id = ?4 AND member_id = ?5 AND state = 'pending' AND conversation_kind=?6 AND channel_id=?7",
                params![token, now, room_id, message_id, member_id,scope.kind(),scope.channel_id()],
            )?
        };
        if updated != 1 {
            return Ok(None);
        }
        let sql = format!(
            "{DELIVERY_SELECT} WHERE conversation_id = ?1 AND message_id = ?2 AND member_id = ?3 AND conversation_kind=?4 AND channel_id=?5"
        );
        let rec = tx.query_row(
            &sql,
            params![
                room_id,
                message_id,
                member_id,
                scope.kind(),
                scope.channel_id()
            ],
            map_delivery_row,
        )?;
        tx.commit()?;
        Ok(Some(rec))
    }

    pub(crate) fn complete_scoped_wake(
        &self,
        scope: &ConversationRef,
        message_id: &str,
        member_id: &str,
        retry_token: &str,
        new_state: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ChatError> {
        if matches!(new_state, WakeDeliveryState::InFlight) {
            return Err(ChatError::InvalidRequest(
                "complete_wake cannot transition to in_flight".into(),
            ));
        }
        let conn = self.lock()?;
        Self::validate_saved_conversation(&conn, scope)?;
        let room_id = scope.id();
        let now = unix_secs();
        let consumed_at = matches!(new_state, WakeDeliveryState::Consumed).then_some(now);
        let changed = conn.execute(
            "UPDATE chat_wake_deliveries
             SET state = ?1, error = ?2, updated_at = ?3, consumed_at = COALESCE(?4, consumed_at)
             WHERE conversation_id = ?5 AND message_id = ?6 AND member_id = ?7 AND state = 'in_flight' AND retry_token = ?8 AND conversation_kind=?9 AND channel_id=?10",
            params![
                new_state.as_str(),
                error,
                now,
                consumed_at,
                room_id,
                message_id,
                member_id,
                retry_token,scope.kind(),scope.channel_id()
            ],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn reconcile_scoped_wake(
        &self,
        scope: &ConversationRef,
        message_id: &str,
        member_id: &str,
        resolution: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ChatError> {
        if !matches!(
            resolution,
            WakeDeliveryState::Pending | WakeDeliveryState::Consumed | WakeDeliveryState::Failed
        ) {
            return Err(ChatError::InvalidRequest(
                "reconcile_wake allows pending, consumed, or failed".into(),
            ));
        }
        let conn = self.lock()?;
        if resolution == WakeDeliveryState::Pending {
            Self::validate_conversation(&conn, scope, true)?;
        } else {
            Self::validate_saved_conversation(&conn, scope)?;
        }
        let room_id = scope.id();
        let now = unix_secs();
        let consumed_at = matches!(resolution, WakeDeliveryState::Consumed).then_some(now);
        let changed = conn.execute(
            "UPDATE chat_wake_deliveries
             SET state = ?1, error = ?2, retry_token = NULL, updated_at = ?3, consumed_at = COALESCE(?4, consumed_at)
             WHERE conversation_id = ?5 AND message_id = ?6 AND member_id = ?7 AND state IN ('uncertain', 'failed') AND conversation_kind=?8 AND channel_id=?9
               AND (?1 != 'pending' OR EXISTS (
                 SELECT 1 FROM chat_member_bindings b
                 WHERE b.conversation_kind=chat_wake_deliveries.conversation_kind AND b.channel_id=chat_wake_deliveries.channel_id AND b.conversation_id=chat_wake_deliveries.conversation_id AND b.member_id=chat_wake_deliveries.member_id
                   AND b.version=chat_wake_deliveries.binding_version AND b.session_id=chat_wake_deliveries.session_id
                   AND b.host_id=chat_wake_deliveries.host_id AND b.provider=chat_wake_deliveries.provider))",
            params![
                resolution.as_str(),
                error,
                now,
                consumed_at,
                room_id,
                message_id,
                member_id,scope.kind(),scope.channel_id()
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn list_pending_deliveries_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<WakeDeliveryRecord>, ChatError> {
        let conn = self.lock()?;
        let sql = format!(
            "{DELIVERY_SELECT} WHERE session_id = ?1 AND state = 'pending'
             ORDER BY (SELECT m.rowid FROM chat_messages m WHERE m.id=chat_wake_deliveries.message_id
                 AND m.conversation_id=chat_wake_deliveries.conversation_id), member_id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![session_id], map_delivery_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn list_all_pending_deliveries(&self) -> Result<Vec<WakeDeliveryRecord>, ChatError> {
        let conn = self.lock()?;
        let sql = format!(
            "{DELIVERY_SELECT} WHERE state = 'pending'
             ORDER BY (SELECT m.rowid FROM chat_messages m WHERE m.id=chat_wake_deliveries.message_id
                 AND m.conversation_id=chat_wake_deliveries.conversation_id), member_id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_delivery_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// On process startup, any `in_flight` rows from a prior crash become
    /// `uncertain` instead of blindly replaying.
    pub fn recover_in_flight_on_startup(&self) -> Result<usize, ChatError> {
        let conn = self.lock()?;
        let now = unix_secs();
        let changed = conn.execute(
            "UPDATE chat_wake_deliveries
             SET state = 'uncertain', error = COALESCE(error, 'process_restarted_in_flight'), updated_at = ?1
             WHERE state = 'in_flight'",
            params![now],
        )?;
        Ok(changed)
    }

    pub fn get_auto_chain(&self, chain_id: &str) -> Result<Option<AutoChainRecord>, ChatError> {
        let conn = self.lock()?;
        Self::auto_chain_in_conn(&conn, chain_id)
    }

    fn auto_chain_in_conn(
        conn: &Connection,
        chain_id: &str,
    ) -> Result<Option<AutoChainRecord>, ChatError> {
        conn.query_row(
            "SELECT chain_id, conversation_id, origin_message_id, max_hops, used_hops, exhausted_reason, conversation_kind, channel_id, thread_id
             FROM chat_auto_chains WHERE chain_id = ?1",
            params![chain_id],
            |row| {
                Ok(AutoChainRecord {
                    chain_id: row.get(0)?,
                    conversation: conversation_from_columns(row, 6, 7, 8)?,
                    origin_message_id: row.get(2)?,
                    max_hops: row.get(3)?,
                    used_hops: row.get(4)?,
                    exhausted_reason: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_chat_superagent_config(
        &self,
        scope: &ConversationRef,
    ) -> Result<ChatSuperAgentConfig, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, scope, false)?;
        Self::scoped_superagent_config_in_conn(&conn, scope)
    }
    pub(crate) fn scoped_superagent_config_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
    ) -> Result<ChatSuperAgentConfig, ChatError> {
        let room_id = scope.id();
        let row: Option<ChatSuperAgentConfig> = conn
            .query_row(
                "SELECT conversation_id, mode, member_id, session_id, host_id, status, updated_at
                 FROM chat_superagent_configs WHERE conversation_id = ?1 AND conversation_kind=?2 AND channel_id=?3",
                params![room_id,scope.kind(),scope.channel_id()],
                |r| {
                    Ok(ChatSuperAgentConfig {
                        conversation: scope.clone(),
                        mode: r.get(1)?,
                        member_id: r.get(2)?,
                        session_id: r.get(3)?,
                        host_id: r.get(4)?,
                        status: r.get(5)?,
                        updated_at: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_else(|| ChatSuperAgentConfig {
            conversation: scope.clone(),
            mode: "none".to_string(),
            member_id: None,
            session_id: None,
            host_id: None,
            status: "unconfigured".to_string(),
            updated_at: 0.0,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_chat_superagent_config(
        &self,
        scope: &ConversationRef,
        mode: &str,
        member_id: Option<&str>,
        session_id: Option<&str>,
        host_id: Option<&str>,
        status: &str,
    ) -> Result<ChatSuperAgentConfig, ChatError> {
        if !matches!(mode, "none" | "builtin" | "grokbot") {
            return Err(ChatError::InvalidRequest(format!(
                "unsupported superagent mode: {mode}"
            )));
        }
        let mut conn = self.lock()?;
        let room_id = scope.id();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, true)?;
        let previous = Self::scoped_superagent_config_in_conn(&tx, scope)?;
        if (previous.mode != mode
            || previous.member_id.as_deref() != member_id
            || previous.session_id.as_deref() != session_id
            || previous.host_id.as_deref() != host_id)
            && let Some(old_member) = previous.member_id.as_deref()
        {
            let unresolved: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_wake_deliveries
                 WHERE conversation_kind=?3 AND channel_id=?4 AND conversation_id=?1 AND member_id=?2 AND state IN ('in_flight','uncertain'))",
                params![room_id,old_member,scope.kind(),scope.channel_id()],
                |r| r.get(0),
            )?;
            if unresolved {
                return Err(ChatError::Conflict(
                    "reconcile existing SuperAgent in-flight/uncertain deliveries before switching"
                        .into(),
                ));
            }
        }
        // The HTTP handler may have observed a binding before another process
        // rebound it. Validate that snapshot inside this configuration write.
        if let Some(member) = member_id {
            Self::require_scoped_binding(&tx, scope, member)?;
            let binding = Self::binding_in_scope(&tx, scope, member)?;
            if binding.as_ref().map(|b| b.session_id.as_str()) != session_id
                || binding.as_ref().map(|b| b.host_id.as_str()) != host_id
            {
                return Err(ChatError::Conflict(
                    "SuperAgent binding changed during configuration".into(),
                ));
            }
        }
        let now = unix_secs();
        tx.execute(
            "INSERT INTO chat_superagent_configs (conversation_kind, channel_id,thread_id, conversation_id, mode, member_id, session_id, host_id, status, updated_at)
             VALUES (?8, ?9, ?10, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(conversation_kind,conversation_id) DO UPDATE SET
               mode = excluded.mode,
               member_id = excluded.member_id,
               session_id = excluded.session_id,
               host_id = excluded.host_id,
               status = excluded.status,
               updated_at = excluded.updated_at",
            params![room_id, mode, member_id, session_id, host_id, status, now,scope.kind(),scope.channel_id(),scope.thread_id()],
        )?;
        tx.commit()?;
        Ok(ChatSuperAgentConfig {
            conversation: scope.clone(),
            mode: mode.to_string(),
            member_id: member_id.map(str::to_string),
            session_id: session_id.map(str::to_string),
            host_id: host_id.map(str::to_string),
            status: status.to_string(),
            updated_at: now,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_github_repo(
        &self,
        channel_id: &str,
        github_host: &str,
        repo_id: &str,
        full_name: &str,
        installation_id: Option<&str>,
        allowed_events: &[String],
    ) -> Result<ChannelGitHubRepoRecord, ChatError> {
        let github_host = if github_host.trim().is_empty() {
            "github.com"
        } else {
            github_host.trim()
        };
        if repo_id.trim().is_empty() || full_name.trim().is_empty() {
            return Err(ChatError::InvalidRequest(
                "repo_id and full_name are required".into(),
            ));
        }
        let conn = self.lock()?;
        Self::validate_conversation(&conn, &ConversationRef::channel(channel_id), true)?;
        let now = unix_secs();
        let events_json = serde_json::to_string(allowed_events)?;
        conn.execute(
            "INSERT INTO channel_github_repos (channel_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
             ON CONFLICT(channel_id, github_host, repo_id) DO UPDATE SET
               full_name = excluded.full_name,
               installation_id = excluded.installation_id,
               allowed_events = excluded.allowed_events,
               enabled = 1",
            params![channel_id, github_host, repo_id, full_name, installation_id, events_json, now],
        )?;
        Ok(ChannelGitHubRepoRecord {
            channel_id: channel_id.into(),
            github_host: github_host.to_string(),
            repo_id: repo_id.to_string(),
            full_name: full_name.to_string(),
            installation_id: installation_id.map(str::to_string),
            allowed_events: allowed_events.to_vec(),
            enabled: true,
            created_at: now,
        })
    }

    pub fn unbind_github_repo(
        &self,
        channel_id: &str,
        github_host: &str,
        repo_id: &str,
    ) -> Result<bool, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, &ConversationRef::channel(channel_id), true)?;
        let changed = conn.execute(
            "DELETE FROM channel_github_repos WHERE channel_id = ?1 AND github_host = ?2 AND repo_id = ?3",
            params![channel_id, github_host, repo_id],
        )?;
        Ok(changed > 0)
    }

    pub fn list_github_repos(
        &self,
        channel_id: &str,
    ) -> Result<Vec<ChannelGitHubRepoRecord>, ChatError> {
        let conn = self.lock()?;
        Self::validate_conversation(&conn, &ConversationRef::channel(channel_id), true)?;
        let mut stmt = conn.prepare(
            "SELECT channel_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at
             FROM channel_github_repos WHERE channel_id = ?1 ORDER BY full_name ASC",
        )?;
        let rows = stmt.query_map(params![channel_id], map_channel_github_repo_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn channels_for_github_repo(
        &self,
        github_host: &str,
        repo_id: &str,
    ) -> Result<Vec<ChannelGitHubRepoRecord>, ChatError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT channel_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at
             FROM channel_github_repos
             WHERE github_host = ?1 AND repo_id = ?2 AND enabled = 1
             ORDER BY channel_id ASC",
        )?;
        let rows = stmt.query_map(params![github_host, repo_id], map_channel_github_repo_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Record a GitHub webhook delivery ID atomically (with optional raw verified
    /// JSON payload for active failure recovery). Returns `true` if newly inserted.
    pub fn record_github_delivery_with_payload(
        &self,
        delivery_id: &str,
        github_host: &str,
        repo_id: &str,
        event_name: &str,
        payload_json: Option<&str>,
    ) -> Result<bool, ChatError> {
        if delivery_id.trim().is_empty() {
            return Err(ChatError::InvalidRequest("empty delivery_id".into()));
        }
        let conn = self.lock()?;
        let now = unix_secs();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO github_webhook_deliveries
             (delivery_id, github_host, repo_id, event_name, payload_json, received_at, status, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'accepted', NULL)",
            params![delivery_id, github_host, repo_id, event_name, payload_json, now],
        )?;
        Ok(inserted == 1)
    }

    pub fn record_github_delivery_if_new(
        &self,
        delivery_id: &str,
        github_host: &str,
        repo_id: &str,
        event_name: &str,
    ) -> Result<bool, ChatError> {
        self.record_github_delivery_with_payload(
            delivery_id,
            github_host,
            repo_id,
            event_name,
            None,
        )
    }

    /// Atomically commit a GitHub webhook event message, enqueue target
    /// deliveries, and mark `(delivery_id, channel_id)` `succeeded` in ONE
    /// `Immediate` SQLite transaction (eliminating the crash window between
    /// message insert and dispatch status update).
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_github_channel_message_atomic(
        &self,
        delivery_id: &str,
        channel_id: &str,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
        max_hops: i64,
    ) -> Result<Option<SendWithDeliveriesResult>, ChatError> {
        let mut conn = self.lock()?;
        let scope = ConversationRef::channel(channel_id);
        Self::validate_conversation(&conn, &scope, true)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT status FROM github_webhook_channel_dispatches WHERE delivery_id = ?1 AND channel_id = ?2",
                params![delivery_id, channel_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(status) = existing {
            if status == "succeeded" {
                return Ok(None);
            }
            // New dispatches commit the message and success marker together.
            // Any other retained state predates that proof and needs explicit
            // reconciliation; a legacy unknown must never create a new send.
            return Err(ChatError::Conflict(
                "retained GitHub dispatch requires reconciliation before retry".into(),
            ));
        }
        // Verified GitHub ingress is an explicit system-origin objective.
        let outcome = Self::send_message_with_identity_in_tx(
            &tx, &scope, sender, request, None, true, max_hops, None,
        )?;
        tx.execute(
            "INSERT INTO github_webhook_channel_dispatches (delivery_id, channel_id, status, message_id, error, updated_at)
             VALUES (?1, ?2, 'succeeded', ?3, NULL, ?4)
             ON CONFLICT(delivery_id, channel_id) DO UPDATE SET
               status = 'succeeded',
               message_id = excluded.message_id,
               error = NULL,
               updated_at = excluded.updated_at",
            params![delivery_id, channel_id, outcome.message.id, unix_secs()],
        )?;
        tx.commit()?;
        Ok(Some(outcome))
    }

    /// List verified GitHub deliveries that have stored payloads and are not yet
    /// fully `succeeded` (for active recovery without relying on GitHub retries).
    pub fn list_recoverable_github_deliveries(
        &self,
    ) -> Result<Vec<RecoverableGitHubDelivery>, ChatError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT delivery_id, github_host, repo_id, event_name, payload_json
             FROM github_webhook_deliveries
             WHERE status != 'succeeded' AND payload_json IS NOT NULL
             ORDER BY received_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RecoverableGitHubDelivery {
                delivery_id: r.get(0)?,
                github_host: r.get(1)?,
                repo_id: r.get(2)?,
                event_name: r.get(3)?,
                payload_json: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn update_github_delivery_status(
        &self,
        delivery_id: &str,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), ChatError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE github_webhook_deliveries SET status = ?1, error = ?2 WHERE delivery_id = ?3",
            params![status, error, delivery_id],
        )?;
        Ok(())
    }

    /// Issue a reply capability only while this exact attempt still owns the
    /// live binding. Validation and minting share one write transaction, so an
    /// old claimant cannot acquire a replacement Session's capability.
    pub fn issue_wake_member_token(
        &self,
        delivery: &WakeDeliveryRecord,
        ttl: f64,
    ) -> Result<String, ChatError> {
        self.issue_scoped_wake_member_token(&delivery.conversation, delivery, ttl)
    }

    pub(crate) fn issue_scoped_wake_member_token(
        &self,
        scope: &ConversationRef,
        delivery: &WakeDeliveryRecord,
        ttl_secs: f64,
    ) -> Result<String, ChatError> {
        let conflict =
            || ChatError::Conflict("wake claim no longer owns the current binding".into());
        if delivery.conversation != *scope || delivery.state != WakeDeliveryState::InFlight {
            return Err(conflict());
        }
        let retry_token = delivery
            .retry_token
            .as_deref()
            .filter(|token| !token.is_empty())
            .ok_or_else(conflict)?;
        let mut conn = self.lock()?;
        Self::validate_conversation(&conn, scope, true)?;
        let room_id = scope.id();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::require_scoped_binding(&tx, scope, &delivery.member_id)?;
        let owns_binding: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM chat_wake_deliveries d
                JOIN chat_member_bindings b ON b.conversation_kind=d.conversation_kind AND b.channel_id=d.channel_id AND b.conversation_id=d.conversation_id AND b.member_id=d.member_id
                    AND b.version=d.binding_version AND b.session_id=d.session_id
                    AND b.host_id=d.host_id AND b.provider=d.provider
                WHERE d.conversation_id=?1 AND d.message_id=?2 AND d.member_id=?3
                    AND d.session_id=?4 AND d.host_id=?5 AND d.provider=?6 AND d.binding_version=?7
                    AND d.state='in_flight' AND d.retry_token=?8 AND d.conversation_kind=?9 AND d.channel_id=?10
            )",
            params![
                room_id,
                delivery.message_id,
                delivery.member_id,
                delivery.session_id,
                delivery.host_id,
                delivery.provider,
                delivery.binding_version,
                retry_token,scope.kind(),scope.channel_id()
            ],
            |row| row.get(0),
        )?;
        if !owns_binding {
            return Err(conflict());
        }
        let token = Self::issue_scoped_member_token_in_conn(
            &tx,
            scope,
            &delivery.member_id,
            ttl_secs,
            true,
            Some(delivery),
        )?;
        tx.commit()?;
        Ok(token)
    }

    pub(crate) fn issue_scoped_member_token_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        member_id: &str,
        ttl_secs: f64,
        allow_existing: bool,
        attempt: Option<&WakeDeliveryRecord>,
    ) -> Result<String, ChatError> {
        let room_id = scope.id();
        let member_id = member_id.trim();
        if member_id.is_empty() || member_id == DEFAULT_HUMAN_MEMBER_ID {
            return Err(ChatError::InvalidRequest(
                "cannot issue external capability token for human or blank member".into(),
            ));
        }
        if !allow_existing {
            let exists_member: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2 AND deleted = 0)",
                params![scope.channel_id(), member_id],
                |r| r.get(0),
            )?;
            let exists_binding: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_member_bindings WHERE conversation_id = ?1 AND member_id = ?2 AND conversation_kind=?3 AND channel_id=?4)",
                params![room_id, member_id,scope.kind(),scope.channel_id()],
                |r| r.get(0),
            )?;
            if exists_member || exists_binding {
                return Err(ChatError::InvalidRequest(format!(
                    "member `{member_id}` already exists or is bound in thread `{room_id}`"
                )));
            }
        } else {
            Self::member_nick(conn, scope.channel_id(), member_id)?;
        }
        let binding_version: i64 = conn
            .query_row(
                "SELECT version FROM chat_member_bindings WHERE conversation_id = ?1 AND member_id = ?2 AND conversation_kind=?3 AND channel_id=?4",
                params![room_id, member_id,scope.kind(),scope.channel_id()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let raw_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let token_hash = sha256_hex_bytes(raw_token.as_bytes());
        let now = unix_secs();
        let expires_at = now + ttl_secs.max(60.0);
        conn.execute("INSERT INTO chat_member_tokens (conversation_kind,channel_id,thread_id,token_hash,conversation_id,member_id,binding_version,issued_at,expires_at,attempt_message_id,attempt_session_id,attempt_host_id,attempt_provider,attempt_retry_token) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",params![scope.kind(),scope.channel_id(),scope.thread_id(),token_hash,scope.id(),member_id,binding_version,now,expires_at,attempt.map(|a|a.message_id.as_str()),attempt.map(|a|a.session_id.as_str()),attempt.map(|a|a.host_id.as_str()),attempt.map(|a|a.provider.as_str()),attempt.and_then(|a|a.retry_token.as_deref())])?;
        Ok(raw_token)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverableGitHubDelivery {
    pub delivery_id: String,
    pub github_host: String,
    pub repo_id: String,
    pub event_name: String,
    pub payload_json: String,
}

fn sha256_hex_bytes(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (input.len() as u64) * 8;
    let mut padded = input.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let b = i * 4;
            *word = u32::from_be_bytes([chunk[b], chunk[b + 1], chunk[b + 2], chunk[b + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use crate as pharos_chat;
    mod chat_fixture {
        use crate as pharos_chat;
        include!("../../../test-support/chat_fixture.rs");
    }
    use super::*;

    #[test]
    fn unknown_persisted_delivery_state_is_not_reported_as_failed() {
        let store = setup_store();
        let scope = ConversationRef::channel(
            chat_fixture::channel_scope(&store, "t-del")
                .channel_id()
                .to_owned(),
        );
        let sent = crate::ChatService::send_message(
            &store,
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            crate::SendChatMessageRequest {
                text: "inspect unknown state".into(),
                target_member_ids: vec!["codex".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
        {
            let conn = store.lock().unwrap();
            // Simulate an externally written/future state, outside the current
            // schema contract, so the read boundary must fail closed.
            conn.execute_batch("PRAGMA ignore_check_constraints=ON")
                .unwrap();
            conn.execute(
                "UPDATE chat_wake_deliveries SET state='future_unknown' WHERE message_id=?1",
                [&sent.id],
            )
            .unwrap();
        }
        let result = store.chat_deliveries(&scope, Some(&sent.id));
        assert!(
            result.is_err(),
            "unknown persisted state must be an error, got {result:?}"
        );
        assert!(
            store.chat_message(&scope, &sent.id).is_err(),
            "unknown wake state must not become a Delivered message receipt"
        );
        assert!(crate::ChatService::list_messages(&store, &scope, None, None).is_err());
        let conn = store.lock().unwrap();
        let raw: String = conn
            .query_row(
                "SELECT state FROM chat_wake_deliveries WHERE message_id=?1",
                [&sent.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, "future_unknown");
    }

    #[test]
    fn pending_enumeration_uses_message_fifo_after_reconciliation() {
        let store = setup_store();
        let send = |text: &str| {
            store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &SenderIdentity {
                        member_id: "human".into(),
                        nick: "Human".into(),
                    },
                    SendChatMessageRequest {
                        text: text.into(),
                        target_member_ids: vec!["codex".into()],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                    DEFAULT_MAX_AUTO_HOPS,
                )
                .unwrap()
        };
        let first = send("first");
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &first.message.id,
                "codex",
                Some(1),
            )
            .unwrap()
            .unwrap();
        assert!(
            store
                .complete_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &first.message.id,
                    "codex",
                    claimed.retry_token.as_deref().unwrap(),
                    WakeDeliveryState::Failed,
                    Some("known pre-send failure")
                )
                .unwrap()
        );
        let second = send("second");
        assert!(
            store
                .reconcile_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &first.message.id,
                    "codex",
                    WakeDeliveryState::Pending,
                    Some("operator verified unsent")
                )
                .unwrap()
        );
        // Make the timestamp inversion deterministic, including coarse clocks.
        store.lock().unwrap().execute("UPDATE chat_wake_deliveries SET updated_at=CASE WHEN message_id=?1 THEN 100 ELSE 1 END", params![first.message.id]).unwrap();
        let expected = vec![first.message.id, second.message.id];
        assert_eq!(
            store
                .list_pending_deliveries_for_session("sess-codex")
                .unwrap()
                .into_iter()
                .map(|d| d.message_id)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            store
                .list_all_pending_deliveries()
                .unwrap()
                .into_iter()
                .map(|d| d.message_id)
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn enrollment_is_atomic_and_duplicate_binding_preserves_pending_and_tokens() {
        let store = setup_store();
        let target = MemberSessionTarget {
            host_id: "local".into(),
            provider: "codex".into(),
            session_id: "s-new".into(),
        };
        let enrolled = store
            .enroll_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "new",
                "New",
                Some(&target),
            )
            .unwrap();
        let binding = enrolled.binding.unwrap();
        assert!(
            store
                .verify_chat_token(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    "new",
                    &enrolled.token
                )
                .unwrap()
        );
        let msg = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "hello".into(),
                    target_member_ids: vec!["new".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let unchanged = store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "new",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("codex").into(),
                    session_id: ("s-new").into(),
                },
            )
            .unwrap();
        assert_eq!(binding.version, unchanged.version);
        assert!(
            store
                .verify_chat_token(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    "new",
                    &enrolled.token
                )
                .unwrap()
        );
        assert!(
            store
                .claim_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &msg.message.id,
                    "new",
                    Some(binding.version)
                )
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .enroll_chat_member(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    "new",
                    "Hijack",
                    Some(&target)
                )
                .is_err()
        );
        let invalid = MemberSessionTarget {
            session_id: "".into(),
            ..target
        };
        assert!(
            store
                .enroll_chat_member(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    "rollback",
                    "Rollback",
                    Some(&invalid)
                )
                .is_err()
        );
        let scope = ConversationRef::channel(
            chat_fixture::channel_scope(&store, "t-del")
                .channel_id()
                .to_owned(),
        );
        assert!(
            store
                .chat_members(&scope)
                .unwrap()
                .iter()
                .all(|member| member["memberId"] != "rollback")
        );
    }

    #[test]
    fn legacy_binding_import_uses_frozen_identity_after_title_reuse() {
        use crate::ChatService;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replica.sqlite3");
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(pharos_store_schema::PHASE0_DDL).unwrap();
            db.execute_batch("INSERT INTO rooms VALUES ('original-channel','Original title',1,0); INSERT INTO memberships VALUES ('agent-member','original-channel','agent','Agent','agent',0);").unwrap();
        }
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .update_channel("original-channel", Some("Renamed"), None)
            .unwrap();
        let newer = store
            .create_channel("Original title", &[], &["agent".into()], "newer")
            .unwrap();
        store
            .import_legacy_bindings(&[LegacyChannelBinding {
                legacy_channel: "Original title".into(),
                member_id: "agent".into(),
                host_id: "local".into(),
                provider: "simulated".into(),
                session_id: "retained-session".into(),
            }])
            .unwrap();
        let original = store
            .chat_binding(&ConversationRef::channel("original-channel"), "agent")
            .unwrap();
        assert_eq!(
            original.as_ref().map(|b| b.session_id.as_str()),
            Some("retained-session")
        );
        assert!(
            store
                .chat_binding(&ConversationRef::channel(newer.channel_id), "agent")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn legacy_binding_import_rejects_unmapped_titles_atomically() {
        use crate::ChatService;
        let store = SqliteChatStore::open_in_memory().unwrap();
        let c = store
            .create_channel("Current title", &[], &["agent".into()], "c")
            .unwrap();
        let make = |identity: &str| LegacyChannelBinding {
            legacy_channel: identity.into(),
            member_id: "agent".into(),
            host_id: "local".into(),
            provider: "simulated".into(),
            session_id: "retained-session".into(),
        };
        assert!(
            store
                .import_legacy_bindings(&[make(&c.channel_id), make("Current title")])
                .is_err()
        );
        assert!(
            store
                .chat_binding(&ConversationRef::channel(&c.channel_id), "agent")
                .unwrap()
                .is_none()
        );
        assert!(!store.legacy_bindings_imported().unwrap());
    }

    #[test]
    fn legacy_import_does_not_overwrite_or_resurrect_removed_bindings() {
        let store = setup_store();
        let legacy = LegacyChannelBinding {
            legacy_channel: chat_fixture::channel_scope(&store, "t-del")
                .channel_id()
                .to_owned(),
            member_id: "codex".into(),
            host_id: "local".into(),
            provider: "codex".into(),
            session_id: "old-session".into(),
        };
        store
            .import_legacy_bindings(std::slice::from_ref(&legacy))
            .unwrap();
        assert_eq!(
            store
                .chat_bindings(&chat_fixture::channel_scope(&store, "t-del"))
                .unwrap()
                .iter()
                .find(|b| b.member_id == "codex")
                .unwrap()
                .session_id,
            "sess-codex"
        );
        store
            .remove_chat_binding(&chat_fixture::channel_scope(&store, "t-del"), "codex")
            .unwrap();
        store.import_legacy_bindings(&[legacy]).unwrap();
        assert!(
            !store
                .chat_bindings(&chat_fixture::channel_scope(&store, "t-del"))
                .unwrap()
                .iter()
                .any(|b| b.member_id == "codex")
        );
    }

    // Observe actual canonical persistence; no duplicate reply algorithm.
    fn reply_and_observe(
        store: &SqliteChatStore,
        scope: &ConversationRef,
        request: pharos_api::ReplyChatMessageRequest,
    ) -> Result<SendWithDeliveriesResult, ChatError> {
        use crate::ChatService;
        let before = store.chat_deliveries(scope, None)?;
        let message = store.reply_once(scope, request)?;
        let deliveries = store
            .chat_deliveries(scope, Some(&message.id))?
            .into_iter()
            .filter(|row| {
                !before
                    .iter()
                    .any(|old| old.message_id == row.message_id && old.member_id == row.member_id)
            })
            .collect();
        let admission = store.chat_admission(scope, &message.id)?;
        Ok(SendWithDeliveriesResult {
            message,
            deliveries,
            chain: admission.chain,
            exhausted_reason: admission.reason,
        })
    }

    fn accept_fixture_delivery(store: &SqliteChatStore, message: &str, member: &str) {
        let scope = chat_fixture::channel_scope(store, "t-del");
        let claimed = store
            .claim_chat_wake(&scope, message, member, None)
            .unwrap()
            .expect("fixture delivery must be the pending FIFO head");
        assert!(
            store
                .complete_chat_wake(
                    &scope,
                    message,
                    member,
                    claimed.retry_token.as_deref().unwrap(),
                    WakeDeliveryState::Stored,
                    None
                )
                .unwrap()
        );
    }

    fn setup_store() -> SqliteChatStore {
        let store = SqliteChatStore::open_in_memory().unwrap();
        chat_fixture::enroll_scenario(&store, "t-del", "human", "Human").unwrap();
        chat_fixture::enroll_scenario(&store, "t-del", "codex", "Codex").unwrap();
        chat_fixture::enroll_scenario(&store, "t-del", "agy", "AGY").unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "codex",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("codex").into(),
                    session_id: ("sess-codex").into(),
                },
            )
            .unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "agy",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("agy").into(),
                    session_id: ("sess-agy").into(),
                },
            )
            .unwrap();
        store
    }

    #[test]
    fn foreign_reply_cannot_mutate_or_expose_another_conversations_budget() {
        let store = setup_store();
        chat_fixture::enroll_scenario(&store, "foreign-room", "human", "Human").unwrap();
        let foreign = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "foreign-room"),
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "foreign budget".into(),
                    target_member_ids: vec!["human".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        let foreign_chain = foreign.chain.unwrap();
        let result = store.send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "t-del"),
            &SenderIdentity {
                member_id: "codex".into(),
                nick: "Codex".into(),
            },
            SendChatMessageRequest {
                text: "untrusted foreign chain".into(),
                target_member_ids: vec!["agy".into()],
                reply_to_message_id: Some(foreign.message.id),
                idempotency_key: None,
            },
            2,
        );
        assert!(matches!(result, Err(ChatError::NotFound(_))));
        assert_eq!(
            store
                .get_auto_chain(&foreign_chain.chain_id)
                .unwrap()
                .unwrap(),
            foreign_chain
        );
        assert!(
            crate::ChatService::list_messages(
                &store,
                &chat_fixture::channel_scope(&store, "t-del"),
                None,
                None
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn partial_admission_and_reason_survive_an_exact_reply_retry() {
        let store = setup_store();
        chat_fixture::enroll_scenario(&store, "t-del", "other", "Other").unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "other",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("agent").into(),
                    session_id: ("sess-other").into(),
                },
            )
            .unwrap();
        let source = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "one automatic target".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                1,
            )
            .unwrap();
        accept_fixture_delivery(&store, &source.message.id, "codex");
        let request = pharos_api::ReplyChatMessageRequest {
            as_member: "codex".into(),
            text: "bounded fanout".into(),
            message_id: Some(source.message.id.clone()),
            target_member_ids: vec!["agy".into(), "other".into()],
            idempotency_key: Some("partial".into()),
        };
        let first = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            request.clone(),
        )
        .unwrap();
        assert_eq!(first.deliveries.len(), 1);
        assert_eq!(first.message.receipt, ChatReceiptState::DeliveryMixed);
        let admission = store
            .chat_admission(
                &chat_fixture::channel_scope(&store, "t-del"),
                &first.message.id,
            )
            .unwrap();
        assert_eq!(
            admission.admission,
            AutomaticDeliveryAdmissionState::Partial
        );
        assert_eq!(admission.queued_targets, vec!["agy"]);
        assert_eq!(
            admission.chain.as_ref().unwrap().origin_message_id,
            source.message.id
        );
        let retry = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            request,
        )
        .unwrap();
        assert!(retry.deliveries.is_empty());
        assert_eq!(retry.exhausted_reason, first.exhausted_reason);
        assert_eq!(retry.message.receipt, ChatReceiptState::DeliveryMixed);
        assert_eq!(
            store
                .chat_admission(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &retry.message.id
                )
                .unwrap(),
            admission
        );
        assert_eq!(
            store
                .chat_deliveries(&chat_fixture::channel_scope(&store, "t-del"), None)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn unlinked_legacy_reply_cannot_borrow_a_newer_human_chains_budget() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let scope = ConversationRef::channel(
            chat_fixture::channel_scope(&store, "t-del")
                .channel_id()
                .to_owned(),
        );
        let legacy_id = Uuid::new_v4().to_string();
        store.lock().unwrap().execute(
            "INSERT INTO chat_messages (id,channel_id,author_member_id,author_nick,text,ts,target_member_ids_json) VALUES (?1,?2,'human','Human','old transcript without a chain',?3,?4)",
            params![legacy_id,scope.channel_id(),unix_secs(),r#"["codex"]"#],
        ).unwrap();
        let legacy = store.chat_message(&scope, &legacy_id).unwrap();
        let fresh = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "independent new human message".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        let chain = fresh.chain.unwrap();
        accept_fixture_delivery(&store, &fresh.message.id, "codex");
        let stopped = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "codex".into(),
                text: "legacy callback must not trigger another Agent".into(),
                message_id: Some(legacy.id),
                target_member_ids: vec!["agy".into()],
                idempotency_key: None,
            },
        )
        .unwrap();
        assert!(stopped.deliveries.is_empty());
        assert_eq!(
            stopped.exhausted_reason.as_deref(),
            Some("missing_origin_chain")
        );
        assert_eq!(
            store
                .get_auto_chain(&chain.chain_id)
                .unwrap()
                .unwrap()
                .used_hops,
            0
        );
        let valid = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "codex".into(),
                text: "valid linked follow-up".into(),
                message_id: Some(fresh.message.id.clone()),
                target_member_ids: vec!["agy".into()],
                idempotency_key: None,
            },
        )
        .unwrap();
        assert_eq!(valid.deliveries.len(), 1);
        assert_eq!(valid.chain.unwrap().origin_message_id, fresh.message.id);
        assert!(
            store
                .chat_message(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &stopped.message.id
                )
                .is_ok()
        );
    }

    #[test]
    fn historical_foreign_reply_references_never_expand_another_rooms_preview() {
        let store = setup_store();
        chat_fixture::enroll_scenario(&store, "other-room", "human", "Human").unwrap();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let send = |room: &str, text: &str| {
            store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(&store, room),
                    &human,
                    SendChatMessageRequest {
                        text: text.into(),
                        target_member_ids: vec!["human".into()],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                    DEFAULT_MAX_AUTO_HOPS,
                )
                .unwrap()
        };
        let source = send("t-del", "source-only context");
        let destination = send("other-room", "retained historical message");
        // Reproduce a row written by an older version without rewriting it.
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE chat_messages SET reply_to_message_id=?1 WHERE id=?2",
                params![source.message.id, destination.message.id],
            )
            .unwrap();
        let scope = ConversationRef::channel(
            chat_fixture::channel_scope(&store, "other-room")
                .channel_id()
                .to_owned(),
        );
        let history = crate::ChatService::list_messages(&store, &scope, Some(200), None).unwrap();
        assert!(history[0].reply_to.is_none());
        let retained: String = store
            .lock()
            .unwrap()
            .query_row(
                "SELECT reply_to_message_id FROM chat_messages WHERE id=?1",
                [&destination.message.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained, source.message.id);
        assert!(
            store
                .chat_message(
                    &chat_fixture::channel_scope(&store, "other-room"),
                    &destination.message.id
                )
                .unwrap()
                .reply_to
                .is_none()
        );
        let room_id = chat_fixture::channel_scope(&store, "other-room")
            .channel_id()
            .to_owned();
        let conn = store.lock().unwrap();
        assert!(
            SqliteChatStore::get_message_in_conn(
                &conn,
                &ConversationRef::channel(&room_id),
                &destination.message.id
            )
            .unwrap()
            .unwrap()
            .reply_to
            .is_none()
        );
    }

    #[test]
    fn legacy_reply_receipts_upgrade_only_when_stored_routing_matches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.sqlite3");
        {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE thread_reply_idempotency (
                thread_id TEXT NOT NULL,idempotency_key TEXT NOT NULL,as_member TEXT NOT NULL DEFAULT '',text_hash TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,created_at REAL NOT NULL,PRIMARY KEY(thread_id,idempotency_key));").unwrap();
        }
        let store = SqliteChatStore::open(&path).unwrap();
        chat_fixture::enroll_scenario(&store, "legacy", "human", "Human").unwrap();
        chat_fixture::enroll_scenario(&store, "legacy", "agent", "Agent").unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "legacy"),
                "agent",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("test").into(),
                    session_id: ("legacy-session").into(),
                },
            )
            .unwrap();
        let source = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "legacy"),
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "original".into(),
                    target_member_ids: vec!["agent".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let request = pharos_api::ReplyChatMessageRequest {
            as_member: "agent".into(),
            text: "reply".into(),
            message_id: Some(source.message.id.clone()),
            target_member_ids: vec!["human".into()],
            idempotency_key: Some("legacy-key".into()),
        };
        let original = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "legacy"),
            request.clone(),
        )
        .unwrap();
        store
            .lock()
            .unwrap()
            .execute("UPDATE chat_reply_idempotency SET request_hash=''", [])
            .unwrap();
        drop(store);
        let store = SqliteChatStore::open(&path).unwrap();
        let mut implicit = request.clone();
        implicit.message_id = None;
        assert!(matches!(
            reply_and_observe(
                &store,
                &chat_fixture::channel_scope(&store, "legacy"),
                implicit
            ),
            Err(ChatError::Conflict(_))
        ));
        let mut mismatched = request.clone();
        mismatched.target_member_ids = vec!["agent".into()];
        assert!(matches!(
            reply_and_observe(
                &store,
                &chat_fixture::channel_scope(&store, "legacy"),
                mismatched
            ),
            Err(ChatError::Conflict(_))
        ));
        let repeated = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "legacy"),
            request,
        )
        .unwrap();
        assert_eq!(repeated.message.id, original.message.id);
        assert!(repeated.deliveries.is_empty());
        let hash: String = store
            .lock()
            .unwrap()
            .query_row("SELECT request_hash FROM chat_reply_idempotency", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!hash.is_empty());
        assert_eq!(
            crate::ChatService::list_messages(
                &store,
                &ConversationRef::channel(
                    chat_fixture::channel_scope(&store, "legacy")
                        .channel_id()
                        .to_owned()
                ),
                Some(200),
                None
            )
            .unwrap()
            .len(),
            2
        );
    }

    #[test]
    fn coordinator_configuration_rejects_stale_bindings_and_unresolved_switches() {
        let store = setup_store();
        store
            .set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "builtin",
                Some("codex"),
                Some("sess-codex"),
                Some("local"),
                "configured",
            )
            .unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "codex",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("codex").into(),
                    session_id: ("new-session").into(),
                },
            )
            .unwrap();
        assert!(matches!(
            store.set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "builtin",
                Some("codex"),
                Some("sess-codex"),
                Some("local"),
                "configured"
            ),
            Err(ChatError::Conflict(_))
        ));
        assert_eq!(
            store
                .get_chat_superagent_config(&chat_fixture::channel_scope(&store, "t-del"))
                .unwrap()
                .session_id
                .as_deref(),
            Some("sess-codex")
        );
        store
            .set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "builtin",
                Some("codex"),
                Some("new-session"),
                Some("local"),
                "configured",
            )
            .unwrap();
        let sent = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "work with unknown outcome".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &sent.message.id,
                "codex",
                None,
            )
            .unwrap()
            .unwrap();
        // Core callers cannot bypass the HTTP switch guard or disable a live
        // coordinator while a request may already be executing.
        assert!(matches!(
            store.set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "none",
                None,
                None,
                None,
                "unconfigured"
            ),
            Err(ChatError::Conflict(_))
        ));
        store
            .complete_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &sent.message.id,
                "codex",
                claimed.retry_token.as_deref().unwrap(),
                WakeDeliveryState::Uncertain,
                Some("simulated drop after send"),
            )
            .unwrap();
        assert!(matches!(
            store.set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "builtin",
                Some("agy"),
                Some("sess-agy"),
                Some("local"),
                "configured"
            ),
            Err(ChatError::Conflict(_))
        ));
        assert_eq!(
            store
                .get_chat_superagent_config(&chat_fixture::channel_scope(&store, "t-del"))
                .unwrap()
                .member_id
                .as_deref(),
            Some("codex")
        );
        store
            .reconcile_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &sent.message.id,
                "codex",
                WakeDeliveryState::Consumed,
                Some("operator verified original outcome"),
            )
            .unwrap();
        store
            .set_chat_superagent_config(
                &chat_fixture::channel_scope(&store, "t-del"),
                "builtin",
                Some("agy"),
                Some("sess-agy"),
                Some("local"),
                "configured",
            )
            .unwrap();
        assert_eq!(
            store
                .chat_deliveries(&chat_fixture::channel_scope(&store, "t-del"), None)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn transactional_send_enqueues_deliveries_and_human_all_does_not_spend_auto_budget() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let res = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "Please check".into(),
                    target_member_ids: vec!["codex".into(), "agy".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        assert_eq!(res.deliveries.len(), 2);
        let chain = res.chain.unwrap();
        assert_eq!(chain.used_hops, 0);
        accept_fixture_delivery(&store, &res.message.id, "codex");
        accept_fixture_delivery(&store, &res.message.id, "agy");

        // Agent->agent automatic fanout consumes 1 hop per target and stops at max_hops=2.
        let codex = SenderIdentity {
            member_id: "codex".into(),
            nick: "Codex".into(),
        };
        let auto1 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &codex,
                SendChatMessageRequest {
                    text: "@agy check this".into(),
                    target_member_ids: vec!["agy".into()],
                    reply_to_message_id: Some(res.message.id.clone()),
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        assert_eq!(auto1.deliveries.len(), 1);
        assert_eq!(auto1.chain.as_ref().unwrap().used_hops, 1);
        accept_fixture_delivery(&store, &auto1.message.id, "agy");

        let agy = SenderIdentity {
            member_id: "agy".into(),
            nick: "AGY".into(),
        };
        let auto2 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &agy,
                SendChatMessageRequest {
                    text: "@codex confirmed".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: Some(auto1.message.id.clone()),
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        assert_eq!(auto2.deliveries.len(), 1);
        assert_eq!(auto2.chain.as_ref().unwrap().used_hops, 2);
        accept_fixture_delivery(&store, &auto2.message.id, "codex");

        // Next hop is blocked at the programmatic cap, even though message is stored.
        let auto3 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &codex,
                SendChatMessageRequest {
                    text: "@agy loop again".into(),
                    target_member_ids: vec!["agy".into()],
                    reply_to_message_id: Some(auto2.message.id.clone()),
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        assert!(auto3.deliveries.is_empty());
        assert!(auto3.exhausted_reason.is_some());

        // An unlinked Agent message cannot mint fresh budget.
        let spoofed = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &codex,
                SendChatMessageRequest {
                    text: "@agy spoof".into(),
                    target_member_ids: vec!["agy".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                2,
            )
            .unwrap();
        assert!(spoofed.deliveries.is_empty());
        assert_eq!(
            spoofed.exhausted_reason.as_deref(),
            Some("missing_origin_chain")
        );
    }

    #[test]
    fn rebind_invalidates_stale_pending_and_startup_marks_in_flight_uncertain() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let res = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "Hi".into(),
                    target_member_ids: vec!["codex".into(), "agy".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                4,
            )
            .unwrap();

        // Claim codex (now in_flight), then simulate restart -> becomes uncertain.
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &res.message.id,
                "codex",
                Some(1),
            )
            .unwrap()
            .unwrap();
        assert_eq!(claimed.state, WakeDeliveryState::InFlight);
        assert_eq!(store.recover_in_flight_on_startup().unwrap(), 1);

        // Rebind agy -> stale pending v1 delivery is failed, never misrouted.
        let rebound = store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-del"),
                "agy",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("agy").into(),
                    session_id: ("sess-agy-new").into(),
                },
            )
            .unwrap();
        assert_eq!(rebound.version, 2);

        let deliveries = store
            .chat_deliveries(&chat_fixture::channel_scope(&store, "t-del"), None)
            .unwrap();
        let codex_del = deliveries.iter().find(|d| d.member_id == "codex").unwrap();
        let agy_del = deliveries.iter().find(|d| d.member_id == "agy").unwrap();
        assert_eq!(codex_del.state, WakeDeliveryState::Uncertain);
        assert_eq!(agy_del.state, WakeDeliveryState::Failed);
        assert_eq!(agy_del.error.as_deref(), Some("binding_changed"));
    }

    #[test]
    fn github_repo_binding_and_delivery_deduplication() {
        let store = setup_store();
        store
            .bind_github_repo(
                chat_fixture::channel_scope(&store, "t-del").channel_id(),
                "github.com",
                "12345",
                "pai/pharos",
                Some("inst-1"),
                &["pull_request".into(), "issue_comment".into()],
            )
            .unwrap();
        let threads = store
            .channels_for_github_repo("github.com", "12345")
            .unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].full_name, "pai/pharos");
        assert!(
            store
                .record_github_delivery_if_new("deliv-1", "github.com", "12345", "pull_request")
                .unwrap()
        );
        assert!(
            !store
                .record_github_delivery_if_new("deliv-1", "github.com", "12345", "pull_request")
                .unwrap()
        );
    }

    #[test]
    fn get_message_exact_lookup_past_200_and_idempotency_conflict_check() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let first = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "first-message".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        for i in 0..205 {
            store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &human,
                    SendChatMessageRequest {
                        text: format!("msg-{i}"),
                        target_member_ids: vec!["codex".into()],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                    DEFAULT_MAX_AUTO_HOPS,
                )
                .unwrap();
        }
        let found = store
            .chat_message(
                &chat_fixture::channel_scope(&store, "t-del"),
                &first.message.id,
            )
            .expect("message #1 must be found past 200-message window");
        assert_eq!(found.text, "first-message");

        // Idempotent reply: same key + same member + same text -> same reply ID.
        let r1 = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "codex".into(),
                text: "ack-first".into(),
                message_id: Some(first.message.id.clone()),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
        )
        .unwrap();
        let r2 = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "codex".into(),
                text: "ack-first".into(),
                message_id: Some(first.message.id.clone()),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
        )
        .unwrap();
        assert_eq!(r1.message.id, r2.message.id);

        // The same sender cannot reuse a key for different text.
        let conflict_text = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "codex".into(),
                text: "different-text".into(),
                message_id: Some(first.message.id.clone()),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
        );
        assert!(matches!(conflict_text, Err(ChatError::Conflict(_))));

        // Retry identities are scoped to the verified sender. Another sender
        // gets its own transcript entry without borrowing the first reply.
        let other_member = reply_and_observe(
            &store,
            &chat_fixture::channel_scope(&store, "t-del"),
            pharos_api::ReplyChatMessageRequest {
                as_member: "agy".into(),
                text: "ack-first".into(),
                message_id: Some(first.message.id),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
        )
        .unwrap();
        assert_ne!(other_member.message.id, r1.message.id);
        assert_eq!(other_member.message.sender_id, "agy");
        assert!(other_member.deliveries.is_empty());
        assert_eq!(
            store
                .chat_message(
                    &chat_fixture::channel_scope(&store, "t-del"),
                    &r1.message.id
                )
                .unwrap()
                .sender_id,
            "codex"
        );
    }

    #[test]
    fn consumed_ack_never_swallows_pending_or_in_flight() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let m1 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "msg-1".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &m1.message.id,
                "codex",
                Some(1),
            )
            .unwrap()
            .unwrap();
        store
            .complete_chat_wake(
                &chat_fixture::channel_scope(&store, "t-del"),
                &m1.message.id,
                "codex",
                claimed.retry_token.as_deref().unwrap_or(""),
                WakeDeliveryState::Stored,
                None,
            )
            .unwrap();

        let m2 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-del"),
                &human,
                SendChatMessageRequest {
                    text: "msg-2-pending".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        // m2 is still Pending! Acking m1 must not swallow m2.
        let consumed = store
            .ack_chat_messages(
                &chat_fixture::channel_scope(&store, "t-del"),
                "codex",
                Some(&m1.message.id),
                None,
            )
            .unwrap();
        assert_eq!(consumed, 1);

        let deliveries = store
            .chat_deliveries(&chat_fixture::channel_scope(&store, "t-del"), None)
            .unwrap();
        let d1 = deliveries
            .iter()
            .find(|d| d.member_id == "codex" && d.message_id == m1.message.id)
            .unwrap();
        let d2 = deliveries
            .iter()
            .find(|d| d.member_id == "codex" && d.message_id == m2.message.id)
            .unwrap();
        assert_eq!(d1.state, WakeDeliveryState::Consumed);
        assert_eq!(d2.state, WakeDeliveryState::Pending);
    }

    #[test]
    fn github_atomic_dispatch_commits_once_without_a_separate_start_marker() {
        let store = setup_store();
        let channel_id = chat_fixture::channel_scope(&store, "t-del")
            .channel_id()
            .to_owned();
        let sender = SenderIdentity {
            member_id: "human".into(),
            nick: "GitHub".into(),
        };
        let res = store
            .dispatch_github_channel_message_atomic(
                "gh-1",
                &channel_id,
                &sender,
                SendChatMessageRequest {
                    text: "PR #1".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap()
            .expect("atomic dispatch succeeds");
        assert_eq!(res.deliveries.len(), 1);
        let second = store
            .dispatch_github_channel_message_atomic(
                "gh-1",
                &channel_id,
                &sender,
                SendChatMessageRequest {
                    text: "PR #1".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert!(second.is_none(), "completed dispatch must not duplicate");
    }

    #[test]
    fn claim_wake_enforces_session_fifo_and_blocks_on_uncertain() {
        let store = SqliteChatStore::open_in_memory().unwrap();
        chat_fixture::enroll_scenario(&store, "t-fifo", "human", "Human").unwrap();
        chat_fixture::enroll_scenario(&store, "t-fifo", "codex", "Codex").unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-fifo"),
                "codex",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("codex").into(),
                    session_id: ("sess-1").into(),
                },
            )
            .unwrap();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let r1 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-fifo"),
                &human,
                SendChatMessageRequest {
                    text: "@Codex first".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let r2 = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-fifo"),
                &human,
                SendChatMessageRequest {
                    text: "@Codex second".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();

        // Head-of-line: msg-2 cannot be claimed while msg-1 is still pending.
        assert!(
            store
                .claim_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-fifo"),
                    &r2.message.id,
                    "codex",
                    None
                )
                .unwrap()
                .is_none()
        );
        // Claim msg-1 -> in_flight; msg-2 still blocked.
        let c1 = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t-fifo"),
                &r1.message.id,
                "codex",
                None,
            )
            .unwrap()
            .expect("msg-1 claimable");
        assert!(
            store
                .claim_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-fifo"),
                    &r2.message.id,
                    "codex",
                    None
                )
                .unwrap()
                .is_none()
        );
        // Mark msg-1 uncertain -> msg-2 MUST remain blocked.
        assert!(
            store
                .complete_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-fifo"),
                    &r1.message.id,
                    "codex",
                    c1.retry_token.as_deref().unwrap(),
                    WakeDeliveryState::Uncertain,
                    Some("timeout")
                )
                .unwrap()
        );
        assert!(
            store
                .claim_chat_wake(
                    &chat_fixture::channel_scope(&store, "t-fifo"),
                    &r2.message.id,
                    "codex",
                    None
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn scoped_send_honors_idempotency_key_and_rejects_mismatch() {
        let store = SqliteChatStore::open_in_memory().unwrap();
        chat_fixture::enroll_scenario(&store, "t-idem", "human", "Human").unwrap();
        chat_fixture::enroll_scenario(&store, "t-idem", "codex", "Codex").unwrap();
        store
            .bind_chat_member(
                &chat_fixture::channel_scope(&store, "t-idem"),
                "codex",
                &pharos_chat::MemberSessionTarget {
                    host_id: ("local").into(),
                    provider: ("codex").into(),
                    session_id: ("sess-1").into(),
                },
            )
            .unwrap();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let first = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-idem"),
                &human,
                SendChatMessageRequest {
                    text: "@Codex once".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: Some("send-key-1".into()),
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert_eq!(first.deliveries.len(), 1);

        let retry = store
            .send_chat_with_deliveries(
                &chat_fixture::channel_scope(&store, "t-idem"),
                &human,
                SendChatMessageRequest {
                    text: "@Codex once".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: Some("send-key-1".into()),
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert_eq!(retry.message.id, first.message.id);
        assert!(retry.deliveries.is_empty());
        assert!(
            store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(&store, "t-idem"),
                    &human,
                    SendChatMessageRequest {
                        text: "@Codex once".into(),
                        target_member_ids: vec!["codex".into()],
                        reply_to_message_id: None,
                        idempotency_key: Some("send-key-1".into())
                    },
                    2
                )
                .is_err(),
            "a retry must not change the automatic-delivery budget"
        );

        let conflict = store.send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "t-idem"),
            &human,
            SendChatMessageRequest {
                text: "@Codex different".into(),
                target_member_ids: vec!["codex".into()],
                reply_to_message_id: None,
                idempotency_key: Some("send-key-1".into()),
            },
            DEFAULT_MAX_AUTO_HOPS,
        );
        assert!(matches!(conflict, Err(ChatError::Conflict(_))));
    }
}
