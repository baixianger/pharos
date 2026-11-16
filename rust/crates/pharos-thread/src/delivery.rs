//! Transactional Thread delivery, member bindings, programmatic anti-loop
//! chains, per-thread SuperAgent configuration, and GitHub repo bindings.

use pharos_api::{SendThreadMessageRequest, ThreadMessage};
use pharos_protocol::ThreadReceiptState;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::ThreadError;
use crate::service::SenderIdentity;
use crate::store::{
    DEFAULT_HUMAN_MEMBER_ID, SqliteThreadStore, StoredMessage, format_ts, unix_secs,
};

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

    pub fn parse(raw: &str) -> Result<Self, ThreadError> {
        match raw.trim() {
            "stored" => Ok(Self::Stored),
            "pending" => Ok(Self::Pending),
            "in_flight" => Ok(Self::InFlight),
            "uncertain" => Ok(Self::Uncertain),
            "consumed" | "completed" => Ok(Self::Consumed),
            "failed" => Ok(Self::Failed),
            other => Err(ThreadError::Store(format!("unknown wake state: {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeDeliveryRecord {
    pub thread_id: String,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMemberBindingRecord {
    pub thread_id: String,
    pub member_id: String,
    pub host_id: String,
    pub provider: String,
    pub session_id: String,
    pub version: i64,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoChainRecord {
    pub chain_id: String,
    pub thread_id: String,
    pub origin_message_id: String,
    pub max_hops: i64,
    pub used_hops: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSuperAgentConfig {
    pub thread_id: String,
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
pub struct ThreadGitHubRepoRecord {
    pub thread_id: String,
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
    pub message: ThreadMessage,
    pub deliveries: Vec<WakeDeliveryRecord>,
    pub chain: Option<AutoChainRecord>,
    pub exhausted_reason: Option<String>,
}

fn map_delivery_row(row: &Row<'_>) -> rusqlite::Result<WakeDeliveryRecord> {
    let state_raw: String = row.get(7)?;
    let state = WakeDeliveryState::parse(&state_raw).unwrap_or(WakeDeliveryState::Failed);
    Ok(WakeDeliveryRecord {
        thread_id: row.get(0)?,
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

const DELIVERY_SELECT: &str =
    "SELECT thread_id, message_id, member_id, session_id, host_id, provider,
       binding_version, state, error, retry_token, chain_id, chain_depth, updated_at, consumed_at
       FROM thread_wake_deliveries";

impl SqliteThreadStore {
    /// Atomically upsert a thread member binding in SQLite, bumping its version
    /// and failing any stale `pending` deliveries bound to older versions.
    pub fn upsert_binding(
        &self,
        thread: &str,
        member_id: &str,
        host_id: &str,
        provider: &str,
        session_id: &str,
    ) -> Result<ThreadMemberBindingRecord, ThreadError> {
        let member_id = member_id.trim();
        let session_id = session_id.trim();
        if member_id.is_empty() || session_id.is_empty() {
            return Err(ThreadError::InvalidRequest(
                "member_id and session_id are required".into(),
            ));
        }
        let host_id = if host_id.trim().is_empty() {
            "local"
        } else {
            host_id.trim()
        };
        let mut conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction()?;
        let now = unix_secs();
        let existing_version: Option<i64> = tx
            .query_row(
                "SELECT version FROM thread_member_bindings WHERE thread_id = ?1 AND member_id = ?2",
                params![room_id, member_id],
                |row| row.get(0),
            )
            .optional()?;
        let version = existing_version.unwrap_or(0) + 1;
        let existing_member_id: Option<String> = tx
            .query_row(
                "SELECT id FROM memberships WHERE room_id = ?1 AND member_id = ?2",
                params![room_id, member_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = existing_member_id {
            tx.execute(
                "UPDATE memberships SET deleted = 0, kind = COALESCE(kind, 'agent') WHERE id = ?1",
                params![id],
            )?;
        } else {
            let membership_id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO memberships (id, room_id, member_id, nick, kind, deleted)
                 VALUES (?1, ?2, ?3, ?4, 'agent', 0)",
                params![membership_id, room_id, member_id, member_id],
            )?;
        }
        tx.execute(
            "INSERT INTO thread_member_bindings (thread_id, member_id, host_id, provider, session_id, version, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(thread_id, member_id) DO UPDATE SET
               host_id = excluded.host_id,
               provider = excluded.provider,
               session_id = excluded.session_id,
               version = excluded.version,
               updated_at = excluded.updated_at",
            params![room_id, member_id, host_id, provider, session_id, version, now],
        )?;
        // Prevent older pending deliveries from being delivered to the new session,
        // and revoke prior member capability tokens bound to the old session.
        tx.execute(
            "UPDATE thread_wake_deliveries
             SET state = 'failed', error = 'binding_changed', updated_at = ?1
             WHERE thread_id = ?2 AND member_id = ?3 AND state = 'pending' AND binding_version < ?4",
            params![now, room_id, member_id, version],
        )?;
        tx.execute(
            "UPDATE thread_member_tokens
             SET revoked_at = ?1
             WHERE thread_id = ?2 AND member_id = ?3 AND revoked_at IS NULL",
            params![now, room_id, member_id],
        )?;
        tx.commit()?;
        Ok(ThreadMemberBindingRecord {
            thread_id: room_id,
            member_id: member_id.to_string(),
            host_id: host_id.to_string(),
            provider: provider.to_string(),
            session_id: session_id.to_string(),
            version,
            updated_at: now,
        })
    }

    pub fn remove_binding(&self, thread: &str, member_id: &str) -> Result<bool, ThreadError> {
        let mut conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction()?;
        let now = unix_secs();
        let deleted = tx.execute(
            "DELETE FROM thread_member_bindings WHERE thread_id = ?1 AND member_id = ?2",
            params![room_id, member_id],
        )?;
        tx.execute(
            "UPDATE thread_wake_deliveries
             SET state = 'failed', error = 'binding_removed', updated_at = ?1
             WHERE thread_id = ?2 AND member_id = ?3 AND state = 'pending'",
            params![now, room_id, member_id],
        )?;
        tx.execute(
            "UPDATE thread_member_tokens
             SET revoked_at = ?1
             WHERE thread_id = ?2 AND member_id = ?3 AND revoked_at IS NULL",
            params![now, room_id, member_id],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    pub fn list_bindings(
        &self,
        thread: &str,
    ) -> Result<Vec<ThreadMemberBindingRecord>, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let mut stmt = conn.prepare(
            "SELECT thread_id, member_id, host_id, provider, session_id, version, updated_at
             FROM thread_member_bindings
             WHERE thread_id = ?1
             ORDER BY member_id ASC",
        )?;
        let rows = stmt.query_map(params![room_id], |row| {
            Ok(ThreadMemberBindingRecord {
                thread_id: row.get(0)?,
                member_id: row.get(1)?,
                host_id: row.get(2)?,
                provider: row.get(3)?,
                session_id: row.get(4)?,
                version: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Fetch a single persisted Thread message by exact `(thread, message_id)`
    /// without any recent-window truncation.
    pub fn get_message(
        &self,
        thread: &str,
        message_id: &str,
    ) -> Result<Option<pharos_api::ThreadMessage>, ThreadError> {
        let conn = self.lock()?;
        let (room_id, room_name) = Self::resolve_room(&conn, thread)?;
        Self::get_message_in_conn(&conn, &room_id, &room_name, message_id)
    }

    fn get_message_in_conn(
        conn: &Connection,
        room_id: &str,
        room_name: &str,
        message_id: &str,
    ) -> Result<Option<pharos_api::ThreadMessage>, ThreadError> {
        #[allow(clippy::type_complexity)]
        let row: Option<(
            String,
            Option<String>,
            String,
            String,
            f64,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
        )> = conn
            .query_row(
                "SELECT m.id, m.author_member_id, m.author_nick, m.text, m.ts,
                        m.reply_to_message_id, r.author_nick, r.text,
                        m.target_member_ids_json
                 FROM messages m
                 LEFT JOIN messages r ON r.id = m.reply_to_message_id
                 WHERE m.room_id = ?1 AND m.id = ?2",
                params![room_id, message_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(
            |(
                id,
                author_member_id,
                author_nick,
                text,
                ts,
                reply_to_message_id,
                reply_to_from,
                reply_to_preview,
                targets_json,
            )| {
                let target_member_ids: Vec<String> =
                    serde_json::from_str(&targets_json).unwrap_or_default();
                let to_nicks: Vec<String> = target_member_ids
                    .iter()
                    .filter_map(|mid| Self::member_nick(conn, room_id, mid).ok())
                    .collect();
                Self::to_api(&StoredMessage {
                    id,
                    room_id: room_id.to_string(),
                    room_name: room_name.to_string(),
                    author_member_id,
                    author_nick,
                    text,
                    ts,
                    reply_to_message_id,
                    reply_to_from,
                    reply_to_preview,
                    target_member_ids,
                    to_nicks,
                })
            },
        ))
    }

    /// Atomically persist a Thread message, update/create its anti-loop chain,
    /// and enqueue `pending` deliveries for every bound target member.
    #[allow(clippy::too_many_arguments)]
    pub fn send_message_with_deliveries(
        &self,
        thread: &str,
        sender: &SenderIdentity,
        request: SendThreadMessageRequest,
        chain_id: Option<&str>,
        is_human_origin: bool,
        max_hops: i64,
    ) -> Result<SendWithDeliveriesResult, ThreadError> {
        let mut conn = self.lock()?;
        let (room_id, room_name) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = Self::send_message_with_deliveries_in_tx(
            &tx,
            &room_id,
            &room_name,
            sender,
            request,
            chain_id,
            is_human_origin,
            max_hops,
        )?;
        tx.commit()?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn send_message_with_deliveries_in_tx(
        tx: &rusqlite::Transaction<'_>,
        room_id: &str,
        room_name: &str,
        sender: &SenderIdentity,
        request: SendThreadMessageRequest,
        chain_id: Option<&str>,
        is_human_origin: bool,
        max_hops: i64,
    ) -> Result<SendWithDeliveriesResult, ThreadError> {
        let text = request.text.trim();
        if text.is_empty() {
            return Err(ThreadError::InvalidRequest("empty message text".into()));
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
        let fingerprint_payload = serde_json::json!({
            "senderId": sender.member_id,
            "text": text,
            "targetMemberIds": normalized_targets,
            "replyToMessageId": normalized_reply_to,
        })
        .to_string();
        let text_hash = format!("{:x}", Sha256::digest(fingerprint_payload.as_bytes()));
        if let Some(ref idem) = idempotency_key {
            let existing: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT message_id, sender_id, text_hash
                     FROM thread_send_idempotency
                     WHERE thread_id = ?1 AND idempotency_key = ?2",
                    params![room_id, idem],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((msg_id, prev_sender, prev_hash)) = existing {
                if (!prev_sender.is_empty() && prev_sender != sender.member_id)
                    || (!prev_hash.is_empty() && prev_hash != text_hash)
                {
                    return Err(ThreadError::InvalidRequest(format!(
                        "idempotencyKey `{idem}` reused with different request parameters"
                    )));
                }
                if let Some(found) = Self::get_message_in_conn(tx, room_id, room_name, &msg_id)? {
                    return Ok(SendWithDeliveriesResult {
                        message: found,
                        deliveries: Vec::new(),
                        chain: None,
                        exhausted_reason: None,
                    });
                }
            }
        }
        let max_hops = max_hops.max(1);
        let author_nick = Self::member_nick(tx, room_id, &sender.member_id)?;
        let mut target_member_ids = Self::resolve_target_members(
            tx,
            room_id,
            &sender.member_id,
            text,
            &request.target_member_ids,
        )?;
        if target_member_ids.is_empty() && sender.member_id == DEFAULT_HUMAN_MEMBER_ID {
            // In 1-on-1 threads, an undirected human message targets the sole agent.
            let mut stmt = tx.prepare(
                "SELECT member_id FROM memberships
                 WHERE room_id = ?1 AND deleted = 0 AND member_id != ?2",
            )?;
            let non_human: Vec<String> = stmt
                .query_map(params![room_id, DEFAULT_HUMAN_MEMBER_ID], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            if non_human.len() == 1 {
                target_member_ids = non_human;
            }
        }

        let id = Uuid::new_v4().to_string();
        let ts = unix_secs();
        Self::insert_message(
            tx,
            &id,
            room_id,
            Some(&sender.member_id),
            &author_nick,
            text,
            ts,
            request.reply_to_message_id.as_deref(),
            &target_member_ids,
        )?;
        if let Some(idem) = idempotency_key {
            tx.execute(
                "INSERT INTO thread_send_idempotency
                 (thread_id, idempotency_key, sender_id, text_hash, message_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![room_id, idem, sender.member_id, text_hash, id, ts],
            )?;
        }

        let (reply_to_from, reply_to_preview) = if let Some(ref rid) = request.reply_to_message_id {
            tx.query_row(
                "SELECT author_nick, text FROM messages WHERE id = ?1",
                params![rid],
                |r| Ok((Some(r.get::<_, String>(0)?), Some(r.get::<_, String>(1)?))),
            )
            .optional()?
            .unwrap_or((None, None))
        } else {
            (None, None)
        };

        let mut to_nicks = Vec::new();
        for mid in &target_member_ids {
            if let Ok(nick) = Self::member_nick(tx, room_id, mid) {
                to_nicks.push(nick);
            } else {
                to_nicks.push(mid.clone());
            }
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
                "INSERT INTO thread_auto_chains (chain_id, thread_id, origin_message_id, max_hops, used_hops, exhausted_reason, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, NULL, ?5, ?5)",
                params![active_chain_id, room_id, id, max_hops, ts],
            )?;
        } else if let Some(cid) = chain_id.filter(|c| !c.trim().is_empty()) {
            #[allow(clippy::type_complexity)]
        let row: Option<(i64, i64, Option<String>)> = tx
                .query_row(
                    "SELECT max_hops, used_hops, exhausted_reason FROM thread_auto_chains WHERE chain_id = ?1 AND thread_id = ?2",
                    params![cid, room_id],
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
            exhausted_reason = Some("missing_origin_chain".to_string());
        }

        let mut deliveries = Vec::new();
        for target_member in &target_member_ids {
            if target_member == DEFAULT_HUMAN_MEMBER_ID || target_member == &sender.member_id {
                continue;
            }
            let binding: Option<(String, String, String, i64)> = tx
                .query_row(
                    "SELECT session_id, host_id, provider, version
                     FROM thread_member_bindings
                     WHERE thread_id = ?1 AND member_id = ?2",
                    params![room_id, target_member],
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
                        "UPDATE thread_auto_chains SET exhausted_reason = ?1, updated_at = ?2 WHERE chain_id = ?3",
                        params![exhausted_reason, ts, active_chain_id],
                    )?;
                    continue;
                }
                used_hops += 1;
                tx.execute(
                    "UPDATE thread_auto_chains SET used_hops = ?1, updated_at = ?2 WHERE chain_id = ?3",
                    params![used_hops, ts, active_chain_id],
                )?;
            }

            let chain_depth = if is_human_origin { 0 } else { used_hops };
            tx.execute(
                "INSERT OR IGNORE INTO thread_wake_deliveries
                 (thread_id, message_id, member_id, session_id, host_id, provider, binding_version, state, chain_id, chain_depth, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?10)",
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
                    ts
                ],
            )?;
            deliveries.push(WakeDeliveryRecord {
                thread_id: room_id.to_string(),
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
            "UPDATE messages SET chain_id = ?1 WHERE id = ?2",
            params![active_chain_id, id],
        )?;

        let stored = StoredMessage {
            id: id.clone(),
            room_id: room_id.to_string(),
            room_name: room_name.to_string(),
            author_member_id: Some(sender.member_id.clone()),
            author_nick,
            text: text.to_string(),
            ts,
            reply_to_message_id: request.reply_to_message_id,
            reply_to_from,
            reply_to_preview,
            target_member_ids,
            to_nicks,
        };
        let mut msg = Self::to_api(&stored);
        if deliveries.is_empty() && exhausted_reason.is_none() {
            msg.receipt = ThreadReceiptState::UnverifiedFallback;
        } else {
            msg.receipt = ThreadReceiptState::Pending;
        }
        let _ = format_ts(ts);
        let chain = Some(AutoChainRecord {
            chain_id: active_chain_id,
            thread_id: room_id.to_string(),
            origin_message_id: id,
            max_hops: chain_max_hops,
            used_hops,
            exhausted_reason: exhausted_reason.clone(),
        });
        Ok(SendWithDeliveriesResult {
            message: msg,
            deliveries,
            chain,
            exhausted_reason,
        })
    }

    /// Transactionally persist an Agent/member reply, mark the replying member's
    /// prior messages consumed, derive `chain_id` and remaining hop budget strictly
    /// from persisted DB state (never trusting agent input), and enqueue
    /// Unified transactional reply: verifies idempotency (`idempotency_key` +
    /// `(as_member, text_hash)` consistency), derives `reply_to` and `chain_id`
    /// strictly from persisted DB state, enforces hop limits, marks the replied
    /// message's delivery `consumed`, and records idempotency all inside ONE
    /// `Immediate` transaction.
    pub fn reply_message_with_deliveries(
        &self,
        thread: &str,
        request: pharos_api::ReplyThreadMessageRequest,
        max_hops: i64,
    ) -> Result<SendWithDeliveriesResult, ThreadError> {
        let as_member = request.as_member.trim();
        if as_member.is_empty() {
            return Err(ThreadError::InvalidRequest("empty as_member".into()));
        }
        let text = request.text.trim();
        if text.is_empty() {
            return Err(ThreadError::InvalidRequest("empty message text".into()));
        }
        let idempotency_key = request
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let text_hash = format!("{:x}", Sha256::digest(text.as_bytes()));

        let mut conn = self.lock()?;
        let (room_id, room_name) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        if let Some(ref idem) = idempotency_key {
            let existing: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT message_id, as_member, text_hash
                     FROM thread_reply_idempotency
                     WHERE thread_id = ?1 AND idempotency_key = ?2",
                    params![room_id, idem],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((msg_id, prev_member, prev_hash)) = existing {
                if (!prev_member.is_empty() && prev_member != as_member)
                    || (!prev_hash.is_empty() && prev_hash != text_hash)
                {
                    return Err(ThreadError::InvalidRequest(format!(
                        "idempotencyKey `{idem}` reused with different member or text"
                    )));
                }
                if let Some(found) = Self::get_message_in_conn(&tx, &room_id, &room_name, &msg_id)?
                {
                    return Ok(SendWithDeliveriesResult {
                        message: found,
                        deliveries: Vec::new(),
                        chain: None,
                        exhausted_reason: None,
                    });
                }
            }
        }

        let reply_to = if let Some(ref mid) = request.message_id {
            let exists: Option<String> = tx
                .query_row(
                    "SELECT id FROM messages WHERE room_id = ?1 AND id = ?2",
                    params![room_id, mid],
                    |r| r.get(0),
                )
                .optional()?;
            exists.ok_or_else(|| {
                ThreadError::InvalidRequest(format!("reply target message {mid} not found"))
            })?
        } else {
            tx.query_row(
                "SELECT id FROM messages WHERE room_id = ?1 ORDER BY rowid DESC LIMIT 1",
                params![room_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default()
        };
        let chain_id: Option<String> = if !reply_to.is_empty() {
            tx.query_row(
                "SELECT chain_id FROM messages WHERE room_id = ?1 AND id = ?2",
                params![room_id, reply_to],
                |r| r.get(0),
            )
            .optional()?
            .flatten()
        } else {
            None
        };
        let derived_chain_id = match chain_id {
            Some(c) if !c.trim().is_empty() => Some(c),
            _ => tx
                .query_row(
                    "SELECT chain_id FROM messages WHERE room_id = ?1 AND chain_id IS NOT NULL ORDER BY rowid DESC LIMIT 1",
                    params![room_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten(),
        };
        let reply_to_id = if reply_to.is_empty() {
            None
        } else {
            Some(reply_to)
        };

        let nick = Self::member_nick(&tx, &room_id, as_member)?;
        let is_human = as_member == DEFAULT_HUMAN_MEMBER_ID;
        let outcome = Self::send_message_with_deliveries_in_tx(
            &tx,
            &room_id,
            &room_name,
            &SenderIdentity {
                member_id: as_member.to_string(),
                nick,
            },
            SendThreadMessageRequest {
                text: text.to_string(),
                target_member_ids: request.target_member_ids,
                reply_to_message_id: reply_to_id.clone(),
                idempotency_key: None,
            },
            derived_chain_id.as_deref(),
            is_human,
            max_hops,
        )?;

        // Only confirm the specific delivery being replied to (never sweep unrelated pending wakes).
        if as_member != DEFAULT_HUMAN_MEMBER_ID
            && let Some(ref target_mid) = reply_to_id
        {
            let now = unix_secs();
            tx.execute(
                "UPDATE thread_wake_deliveries
                 SET state = 'consumed', consumed_at = ?1, updated_at = ?1, error = NULL
                 WHERE thread_id = ?2 AND message_id = ?3 AND member_id = ?4
                   AND state IN ('stored', 'in_flight')",
                params![now, room_id, target_mid, as_member],
            )?;
        }
        if let Some(idem) = idempotency_key {
            tx.execute(
                "INSERT INTO thread_reply_idempotency
                 (thread_id, idempotency_key, as_member, text_hash, message_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    room_id,
                    idem,
                    as_member,
                    text_hash,
                    outcome.message.id,
                    unix_secs()
                ],
            )?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Atomically claim a `pending` delivery matching `expected_binding_version`,
    /// enforcing session-level serialization (`in_flight` / `uncertain` blocks
    /// later deliveries) and strict head-of-line FIFO order for `session_id`.
    /// Returns a fresh `retry_token` that must be presented to complete it.
    pub fn claim_wake(
        &self,
        thread: &str,
        message_id: &str,
        member_id: &str,
        expected_binding_version: Option<i64>,
    ) -> Result<Option<WakeDeliveryRecord>, ThreadError> {
        let mut conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let target_info: Option<(String, i64)> = tx
            .query_row(
                "SELECT d.session_id, m.rowid
                 FROM thread_wake_deliveries d
                 JOIN messages m ON m.id = d.message_id AND m.room_id = d.thread_id
                 WHERE d.thread_id = ?1 AND d.message_id = ?2 AND d.member_id = ?3 AND d.state = 'pending'",
                params![room_id, message_id, member_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((session_id, target_rowid)) = target_info else {
            return Ok(None);
        };
        let active_or_uncertain: i64 = tx.query_row(
            "SELECT COUNT(*) FROM thread_wake_deliveries
             WHERE session_id = ?1 AND state IN ('in_flight', 'uncertain')",
            params![session_id],
            |r| r.get(0),
        )?;
        if active_or_uncertain > 0 {
            return Ok(None);
        }
        let older_pending: i64 = tx.query_row(
            "SELECT COUNT(*) FROM thread_wake_deliveries d
             JOIN messages m ON m.id = d.message_id AND m.room_id = d.thread_id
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
                "UPDATE thread_wake_deliveries
                 SET state = 'in_flight', retry_token = ?1, error = NULL, updated_at = ?2
                 WHERE thread_id = ?3 AND message_id = ?4 AND member_id = ?5 AND state = 'pending' AND binding_version = ?6",
                params![token, now, room_id, message_id, member_id, ver],
            )?
        } else {
            tx.execute(
                "UPDATE thread_wake_deliveries
                 SET state = 'in_flight', retry_token = ?1, error = NULL, updated_at = ?2
                 WHERE thread_id = ?3 AND message_id = ?4 AND member_id = ?5 AND state = 'pending'",
                params![token, now, room_id, message_id, member_id],
            )?
        };
        if updated != 1 {
            return Ok(None);
        }
        let sql = format!(
            "{DELIVERY_SELECT} WHERE thread_id = ?1 AND message_id = ?2 AND member_id = ?3"
        );
        let rec = tx.query_row(
            &sql,
            params![room_id, message_id, member_id],
            map_delivery_row,
        )?;
        tx.commit()?;
        Ok(Some(rec))
    }

    /// Complete an `in_flight` delivery only if `retry_token` matches.
    pub fn complete_wake(
        &self,
        thread: &str,
        message_id: &str,
        member_id: &str,
        retry_token: &str,
        new_state: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ThreadError> {
        if matches!(new_state, WakeDeliveryState::InFlight) {
            return Err(ThreadError::InvalidRequest(
                "complete_wake cannot transition to in_flight".into(),
            ));
        }
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let consumed_at = matches!(new_state, WakeDeliveryState::Consumed).then_some(now);
        let changed = conn.execute(
            "UPDATE thread_wake_deliveries
             SET state = ?1, error = ?2, updated_at = ?3, consumed_at = COALESCE(?4, consumed_at)
             WHERE thread_id = ?5 AND message_id = ?6 AND member_id = ?7 AND state = 'in_flight' AND retry_token = ?8",
            params![
                new_state.as_str(),
                error,
                now,
                consumed_at,
                room_id,
                message_id,
                member_id,
                retry_token
            ],
        )?;
        Ok(changed == 1)
    }

    /// Explicit reconciliation for `uncertain` or `failed` deliveries.
    pub fn reconcile_wake(
        &self,
        thread: &str,
        message_id: &str,
        member_id: &str,
        resolution: WakeDeliveryState,
        error: Option<&str>,
    ) -> Result<bool, ThreadError> {
        if !matches!(
            resolution,
            WakeDeliveryState::Pending | WakeDeliveryState::Consumed | WakeDeliveryState::Failed
        ) {
            return Err(ThreadError::InvalidRequest(
                "reconcile_wake allows pending, consumed, or failed".into(),
            ));
        }
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let consumed_at = matches!(resolution, WakeDeliveryState::Consumed).then_some(now);
        let changed = conn.execute(
            "UPDATE thread_wake_deliveries
             SET state = ?1, error = ?2, retry_token = NULL, updated_at = ?3, consumed_at = COALESCE(?4, consumed_at)
             WHERE thread_id = ?5 AND message_id = ?6 AND member_id = ?7 AND state IN ('uncertain', 'failed')",
            params![
                resolution.as_str(),
                error,
                now,
                consumed_at,
                room_id,
                message_id,
                member_id
            ],
        )?;
        Ok(changed == 1)
    }

    /// Mark pending/in_flight/stored deliveries for `(thread, member_id)` as
    /// `consumed` up to `up_to_message_id` (or all if `None`). Never touches
    /// `uncertain` rows so ambiguous sends remain visible for reconciliation.
    pub fn mark_member_messages_consumed(
        &self,
        thread: &str,
        member_id: &str,
        up_to_message_id: Option<&str>,
    ) -> Result<usize, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let changed = if let Some(msg_id) = up_to_message_id.filter(|m| !m.trim().is_empty()) {
            let cutoff_rowid: Option<i64> = conn
                .query_row(
                    "SELECT rowid FROM messages WHERE id = ?1 AND room_id = ?2",
                    params![msg_id, room_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(cutoff_rowid) = cutoff_rowid else {
                return Err(ThreadError::NotFound(msg_id.into()));
            };
            conn.execute(
                "UPDATE thread_wake_deliveries
                 SET state = 'consumed', consumed_at = ?1, updated_at = ?1, error = NULL
                 WHERE thread_id = ?2 AND member_id = ?3
                   AND state = 'stored'
                   AND message_id IN (
                     SELECT id FROM messages WHERE room_id = ?2 AND rowid <= ?4
                   )",
                params![now, room_id, member_id, cutoff_rowid],
            )?
        } else {
            conn.execute(
                "UPDATE thread_wake_deliveries
                 SET state = 'consumed', consumed_at = ?1, updated_at = ?1, error = NULL
                 WHERE thread_id = ?2 AND member_id = ?3 AND state = 'stored'",
                params![now, room_id, member_id],
            )?
        };
        Ok(changed)
    }

    /// Read messages on behalf of an authorized Thread member (verifies
    /// membership in the room and returns messages visible to that member).
    pub fn cli_read_for_member(
        &self,
        thread: &str,
        member_id: &str,
        limit: Option<u32>,
        since: Option<&str>,
    ) -> Result<crate::ThreadReadPayload, ThreadError> {
        let nick = {
            let conn = self.lock()?;
            let (room_id, _) = Self::resolve_room(&conn, thread)?;
            Self::member_nick(&conn, &room_id, member_id)?
        };
        let messages = self
            .load_messages(thread, limit, since)?
            .iter()
            .filter(|m| {
                m.target_member_ids.is_empty()
                    || m.author_member_id.as_deref() == Some(member_id)
                    || m.target_member_ids.iter().any(|t| t == member_id)
            })
            .map(Self::to_cli)
            .collect();
        Ok(crate::ThreadReadPayload {
            thread: thread.to_string(),
            member: member_id.to_string(),
            nick,
            messages,
        })
    }

    /// Resolve a room UUID or name to its canonical API `thread_id` (room name).
    pub fn room_name_for(&self, thread_id_or_name: &str) -> Result<String, ThreadError> {
        let conn = self.lock()?;
        let (_, room_name) = Self::resolve_room(&conn, thread_id_or_name)?;
        Ok(room_name)
    }

    pub fn list_deliveries(
        &self,
        thread: &str,
        state_filter: Option<WakeDeliveryState>,
    ) -> Result<Vec<WakeDeliveryRecord>, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        if let Some(state) = state_filter {
            let sql = format!(
                "{DELIVERY_SELECT} WHERE thread_id = ?1 AND state = ?2 ORDER BY updated_at ASC, message_id ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![room_id, state.as_str()], map_delivery_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        } else {
            let sql = format!(
                "{DELIVERY_SELECT} WHERE thread_id = ?1 ORDER BY updated_at ASC, message_id ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![room_id], map_delivery_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        }
    }

    pub fn list_pending_deliveries_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<WakeDeliveryRecord>, ThreadError> {
        let conn = self.lock()?;
        let sql = format!(
            "{DELIVERY_SELECT} WHERE session_id = ?1 AND state = 'pending' ORDER BY updated_at ASC, message_id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![session_id], map_delivery_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn list_all_pending_deliveries(&self) -> Result<Vec<WakeDeliveryRecord>, ThreadError> {
        let conn = self.lock()?;
        let sql = format!(
            "{DELIVERY_SELECT} WHERE state = 'pending' ORDER BY updated_at ASC, message_id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_delivery_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// On process startup, any `in_flight` rows from a prior crash become
    /// `uncertain` instead of blindly replaying.
    pub fn recover_in_flight_on_startup(&self) -> Result<usize, ThreadError> {
        let conn = self.lock()?;
        let now = unix_secs();
        let changed = conn.execute(
            "UPDATE thread_wake_deliveries
             SET state = 'uncertain', error = COALESCE(error, 'process_restarted_in_flight'), updated_at = ?1
             WHERE state = 'in_flight'",
            params![now],
        )?;
        Ok(changed)
    }

    pub fn get_auto_chain(&self, chain_id: &str) -> Result<Option<AutoChainRecord>, ThreadError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT chain_id, thread_id, origin_message_id, max_hops, used_hops, exhausted_reason
             FROM thread_auto_chains WHERE chain_id = ?1",
            params![chain_id],
            |row| {
                Ok(AutoChainRecord {
                    chain_id: row.get(0)?,
                    thread_id: row.get(1)?,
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

    pub fn get_superagent_config(
        &self,
        thread: &str,
    ) -> Result<ThreadSuperAgentConfig, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let row: Option<ThreadSuperAgentConfig> = conn
            .query_row(
                "SELECT thread_id, mode, member_id, session_id, host_id, status, updated_at
                 FROM thread_superagent_configs WHERE thread_id = ?1",
                params![room_id],
                |r| {
                    Ok(ThreadSuperAgentConfig {
                        thread_id: r.get(0)?,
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
        Ok(row.unwrap_or_else(|| ThreadSuperAgentConfig {
            thread_id: room_id,
            mode: "none".to_string(),
            member_id: None,
            session_id: None,
            host_id: None,
            status: "unconfigured".to_string(),
            updated_at: 0.0,
        }))
    }

    pub fn set_superagent_config(
        &self,
        thread: &str,
        mode: &str,
        member_id: Option<&str>,
        session_id: Option<&str>,
        host_id: Option<&str>,
        status: &str,
    ) -> Result<ThreadSuperAgentConfig, ThreadError> {
        if !matches!(mode, "none" | "builtin" | "grokbot") {
            return Err(ThreadError::InvalidRequest(format!(
                "unsupported superagent mode: {mode}"
            )));
        }
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        conn.execute(
            "INSERT INTO thread_superagent_configs (thread_id, mode, member_id, session_id, host_id, status, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(thread_id) DO UPDATE SET
               mode = excluded.mode,
               member_id = excluded.member_id,
               session_id = excluded.session_id,
               host_id = excluded.host_id,
               status = excluded.status,
               updated_at = excluded.updated_at",
            params![room_id, mode, member_id, session_id, host_id, status, now],
        )?;
        Ok(ThreadSuperAgentConfig {
            thread_id: room_id,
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
        thread: &str,
        github_host: &str,
        repo_id: &str,
        full_name: &str,
        installation_id: Option<&str>,
        allowed_events: &[String],
    ) -> Result<ThreadGitHubRepoRecord, ThreadError> {
        let github_host = if github_host.trim().is_empty() {
            "github.com"
        } else {
            github_host.trim()
        };
        if repo_id.trim().is_empty() || full_name.trim().is_empty() {
            return Err(ThreadError::InvalidRequest(
                "repo_id and full_name are required".into(),
            ));
        }
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let events_json = serde_json::to_string(allowed_events)?;
        conn.execute(
            "INSERT INTO thread_github_repos (thread_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
             ON CONFLICT(thread_id, github_host, repo_id) DO UPDATE SET
               full_name = excluded.full_name,
               installation_id = excluded.installation_id,
               allowed_events = excluded.allowed_events,
               enabled = 1",
            params![room_id, github_host, repo_id, full_name, installation_id, events_json, now],
        )?;
        Ok(ThreadGitHubRepoRecord {
            thread_id: room_id,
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
        thread: &str,
        github_host: &str,
        repo_id: &str,
    ) -> Result<bool, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let changed = conn.execute(
            "DELETE FROM thread_github_repos WHERE thread_id = ?1 AND github_host = ?2 AND repo_id = ?3",
            params![room_id, github_host, repo_id],
        )?;
        Ok(changed > 0)
    }

    pub fn list_github_repos(
        &self,
        thread: &str,
    ) -> Result<Vec<ThreadGitHubRepoRecord>, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let mut stmt = conn.prepare(
            "SELECT thread_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at
             FROM thread_github_repos WHERE thread_id = ?1 ORDER BY full_name ASC",
        )?;
        let rows = stmt.query_map(params![room_id], |row| {
            let events_raw: String = row.get(5)?;
            let allowed_events: Vec<String> = serde_json::from_str(&events_raw).unwrap_or_default();
            Ok(ThreadGitHubRepoRecord {
                thread_id: row.get(0)?,
                github_host: row.get(1)?,
                repo_id: row.get(2)?,
                full_name: row.get(3)?,
                installation_id: row.get(4)?,
                allowed_events,
                enabled: row.get::<_, i64>(6)? != 0,
                created_at: row.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn threads_for_github_repo(
        &self,
        github_host: &str,
        repo_id: &str,
    ) -> Result<Vec<ThreadGitHubRepoRecord>, ThreadError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT thread_id, github_host, repo_id, full_name, installation_id, allowed_events, enabled, created_at
             FROM thread_github_repos
             WHERE github_host = ?1 AND repo_id = ?2 AND enabled = 1
             ORDER BY thread_id ASC",
        )?;
        let rows = stmt.query_map(params![github_host, repo_id], |row| {
            let events_raw: String = row.get(5)?;
            let allowed_events: Vec<String> = serde_json::from_str(&events_raw).unwrap_or_default();
            Ok(ThreadGitHubRepoRecord {
                thread_id: row.get(0)?,
                github_host: row.get(1)?,
                repo_id: row.get(2)?,
                full_name: row.get(3)?,
                installation_id: row.get(4)?,
                allowed_events,
                enabled: row.get::<_, i64>(6)? != 0,
                created_at: row.get(7)?,
            })
        })?;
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
    ) -> Result<bool, ThreadError> {
        if delivery_id.trim().is_empty() {
            return Err(ThreadError::InvalidRequest("empty delivery_id".into()));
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
    ) -> Result<bool, ThreadError> {
        self.record_github_delivery_with_payload(
            delivery_id,
            github_host,
            repo_id,
            event_name,
            None,
        )
    }

    /// Per-`(delivery_id, thread_id)` idempotency gate: returns `true` only if
    /// this thread is neither `succeeded` nor currently `in_progress` for
    /// `delivery_id`, atomically marking it `in_progress` so concurrent
    /// deliveries or retries never double-dispatch.
    pub fn try_begin_github_thread_dispatch(
        &self,
        delivery_id: &str,
        thread_id: &str,
    ) -> Result<bool, ThreadError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT status FROM github_webhook_thread_dispatches WHERE delivery_id = ?1 AND thread_id = ?2",
                params![delivery_id, thread_id],
                |r| r.get(0),
            )
            .optional()?;
        if matches!(existing.as_deref(), Some("succeeded") | Some("in_progress")) {
            return Ok(false);
        }
        let now = unix_secs();
        tx.execute(
            "INSERT INTO github_webhook_thread_dispatches (delivery_id, thread_id, status, message_id, error, updated_at)
             VALUES (?1, ?2, 'in_progress', NULL, NULL, ?3)
             ON CONFLICT(delivery_id, thread_id) DO UPDATE SET
               status = 'in_progress',
               error = NULL,
               updated_at = excluded.updated_at",
            params![delivery_id, thread_id, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Atomically commit a GitHub webhook event message, enqueue target
    /// deliveries, and mark `(delivery_id, thread_id)` `succeeded` in ONE
    /// `Immediate` SQLite transaction (eliminating the crash window between
    /// message insert and dispatch status update).
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_github_thread_message_atomic(
        &self,
        delivery_id: &str,
        thread: &str,
        sender: &SenderIdentity,
        request: SendThreadMessageRequest,
        max_hops: i64,
    ) -> Result<Option<SendWithDeliveriesResult>, ThreadError> {
        let mut conn = self.lock()?;
        let (room_id, room_name) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT status FROM github_webhook_thread_dispatches WHERE delivery_id = ?1 AND thread_id = ?2",
                params![delivery_id, room_id],
                |r| r.get(0),
            )
            .optional()?;
        if matches!(existing.as_deref(), Some("succeeded")) {
            return Ok(None);
        }
        let outcome = Self::send_message_with_deliveries_in_tx(
            &tx, &room_id, &room_name, sender, request, None, true, max_hops,
        )?;
        tx.execute(
            "INSERT INTO github_webhook_thread_dispatches (delivery_id, thread_id, status, message_id, error, updated_at)
             VALUES (?1, ?2, 'succeeded', ?3, NULL, ?4)
             ON CONFLICT(delivery_id, thread_id) DO UPDATE SET
               status = 'succeeded',
               message_id = excluded.message_id,
               error = NULL,
               updated_at = excluded.updated_at",
            params![delivery_id, room_id, outcome.message.id, unix_secs()],
        )?;
        tx.commit()?;
        Ok(Some(outcome))
    }

    pub fn finish_github_thread_dispatch(
        &self,
        delivery_id: &str,
        thread_id: &str,
        message_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), ThreadError> {
        let conn = self.lock()?;
        let status = if error.is_some() {
            "failed"
        } else {
            "succeeded"
        };
        conn.execute(
            "UPDATE github_webhook_thread_dispatches
             SET status = ?1, message_id = COALESCE(?2, message_id), error = ?3, updated_at = ?4
             WHERE delivery_id = ?5 AND thread_id = ?6",
            params![
                status,
                message_id,
                error,
                unix_secs(),
                delivery_id,
                thread_id
            ],
        )?;
        Ok(())
    }

    /// List verified GitHub deliveries that have stored payloads and are not yet
    /// fully `succeeded` (for active recovery without relying on GitHub retries).
    pub fn list_recoverable_github_deliveries(
        &self,
    ) -> Result<Vec<RecoverableGitHubDelivery>, ThreadError> {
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
    ) -> Result<(), ThreadError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE github_webhook_deliveries SET status = ?1, error = ?2 WHERE delivery_id = ?3",
            params![status, error, delivery_id],
        )?;
        Ok(())
    }

    /// Issue a short-lived member capability token. When `allow_existing` is
    /// false (external `/join`), rejects already-existing or bound members so
    /// callers cannot hijack `"human"` or an existing bound agent by guessing IDs.
    /// Stores only the SHA-256 hash; never persists plaintext tokens.
    pub fn issue_member_token(
        &self,
        thread: &str,
        member_id: &str,
        ttl_secs: f64,
        allow_existing: bool,
    ) -> Result<String, ThreadError> {
        let member_id = member_id.trim();
        if member_id.is_empty() || member_id == DEFAULT_HUMAN_MEMBER_ID {
            return Err(ThreadError::InvalidRequest(
                "cannot issue external capability token for human or blank member".into(),
            ));
        }
        let mut conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !allow_existing {
            let exists_member: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM memberships WHERE room_id = ?1 AND member_id = ?2 AND deleted = 0)",
                params![room_id, member_id],
                |r| r.get(0),
            )?;
            let exists_binding: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_member_bindings WHERE thread_id = ?1 AND member_id = ?2)",
                params![room_id, member_id],
                |r| r.get(0),
            )?;
            if exists_member || exists_binding {
                return Err(ThreadError::InvalidRequest(format!(
                    "member `{member_id}` already exists or is bound in thread `{thread}`"
                )));
            }
        }
        let binding_version: i64 = tx
            .query_row(
                "SELECT version FROM thread_member_bindings WHERE thread_id = ?1 AND member_id = ?2",
                params![room_id, member_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let raw_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let token_hash = sha256_hex_bytes(raw_token.as_bytes());
        let now = unix_secs();
        let expires_at = now + ttl_secs.max(60.0);
        tx.execute(
            "INSERT INTO thread_member_tokens (token_hash, thread_id, member_id, binding_version, issued_at, expires_at, revoked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![token_hash, room_id, member_id, binding_version, now, expires_at],
        )?;
        tx.commit()?;
        Ok(raw_token)
    }

    /// Verify a member capability token against `(thread, member_id)` without
    /// storing or logging the plaintext secret.
    pub fn verify_member_token(
        &self,
        thread: &str,
        member_id: &str,
        raw_token: &str,
    ) -> Result<bool, ThreadError> {
        let token_hash = sha256_hex_bytes(raw_token.trim().as_bytes());
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let valid: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM thread_member_tokens
                WHERE token_hash = ?1 AND thread_id = ?2 AND member_id = ?3
                  AND revoked_at IS NULL AND expires_at > ?4
            )",
            params![token_hash, room_id, member_id, now],
            |r| r.get(0),
        )?;
        Ok(valid)
    }

    pub fn verify_any_active_member_token(
        &self,
        thread: &str,
        raw_token: &str,
    ) -> Result<bool, ThreadError> {
        let token_hash = sha256_hex_bytes(raw_token.trim().as_bytes());
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let now = unix_secs();
        let valid: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM thread_member_tokens
                WHERE token_hash = ?1 AND thread_id = ?2
                  AND revoked_at IS NULL AND expires_at > ?3
            )",
            params![token_hash, room_id, now],
            |r| r.get(0),
        )?;
        Ok(valid)
    }

    pub fn revoke_member_tokens(
        &self,
        thread: &str,
        member_id: &str,
    ) -> Result<usize, ThreadError> {
        let conn = self.lock()?;
        let (room_id, _) = Self::resolve_room(&conn, thread)?;
        let changed = conn.execute(
            "UPDATE thread_member_tokens SET revoked_at = ?1
             WHERE thread_id = ?2 AND member_id = ?3 AND revoked_at IS NULL",
            params![unix_secs(), room_id, member_id],
        )?;
        Ok(changed)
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
    use super::*;

    fn setup_store() -> SqliteThreadStore {
        let store = SqliteThreadStore::open_in_memory().unwrap();
        store
            .join("t-del", "human", "Human", Some("human"))
            .unwrap();
        store
            .join("t-del", "codex", "Codex", Some("codex"))
            .unwrap();
        store.join("t-del", "agy", "AGY", Some("agy")).unwrap();
        store
            .upsert_binding("t-del", "codex", "local", "codex", "sess-codex")
            .unwrap();
        store
            .upsert_binding("t-del", "agy", "local", "agy", "sess-agy")
            .unwrap();
        store
    }

    #[test]
    fn transactional_send_enqueues_deliveries_and_human_all_does_not_spend_auto_budget() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let res = store
            .send_message_with_deliveries(
                "t-del",
                &human,
                SendThreadMessageRequest {
                    text: "@all please check".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                2,
            )
            .unwrap();
        assert_eq!(res.deliveries.len(), 2);
        let chain = res.chain.unwrap();
        assert_eq!(chain.used_hops, 0);

        // Agent->agent automatic fanout consumes 1 hop per target and stops at max_hops=2.
        let codex = SenderIdentity {
            member_id: "codex".into(),
            nick: "Codex".into(),
        };
        let auto1 = store
            .send_message_with_deliveries(
                "t-del",
                &codex,
                SendThreadMessageRequest {
                    text: "@agy check this".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: Some(res.message.id.clone()),
                    idempotency_key: None,
                },
                Some(&chain.chain_id),
                false,
                2,
            )
            .unwrap();
        assert_eq!(auto1.deliveries.len(), 1);
        assert_eq!(auto1.chain.as_ref().unwrap().used_hops, 1);

        let agy = SenderIdentity {
            member_id: "agy".into(),
            nick: "AGY".into(),
        };
        let auto2 = store
            .send_message_with_deliveries(
                "t-del",
                &agy,
                SendThreadMessageRequest {
                    text: "@codex confirmed".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: Some(auto1.message.id.clone()),
                    idempotency_key: None,
                },
                Some(&chain.chain_id),
                false,
                2,
            )
            .unwrap();
        assert_eq!(auto2.deliveries.len(), 1);
        assert_eq!(auto2.chain.as_ref().unwrap().used_hops, 2);

        // Next hop is blocked at the programmatic cap, even though message is stored.
        let auto3 = store
            .send_message_with_deliveries(
                "t-del",
                &codex,
                SendThreadMessageRequest {
                    text: "@agy loop again".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: Some(auto2.message.id.clone()),
                    idempotency_key: None,
                },
                Some(&chain.chain_id),
                false,
                2,
            )
            .unwrap();
        assert!(auto3.deliveries.is_empty());
        assert!(auto3.exhausted_reason.is_some());

        // Unknown origin chain cannot mint fresh budget.
        let spoofed = store
            .send_message_with_deliveries(
                "t-del",
                &codex,
                SendThreadMessageRequest {
                    text: "@agy spoof".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                Some("nonexistent-chain"),
                false,
                2,
            )
            .unwrap();
        assert!(spoofed.deliveries.is_empty());
        assert_eq!(
            spoofed.exhausted_reason.as_deref(),
            Some("unknown_origin_chain")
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
            .send_message_with_deliveries(
                "t-del",
                &human,
                SendThreadMessageRequest {
                    text: "@codex @agy hi".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                4,
            )
            .unwrap();

        // Claim codex (now in_flight), then simulate restart -> becomes uncertain.
        let claimed = store
            .claim_wake("t-del", &res.message.id, "codex", Some(1))
            .unwrap()
            .unwrap();
        assert_eq!(claimed.state, WakeDeliveryState::InFlight);
        assert_eq!(store.recover_in_flight_on_startup().unwrap(), 1);

        // Rebind agy -> stale pending v1 delivery is failed, never misrouted.
        let rebound = store
            .upsert_binding("t-del", "agy", "local", "agy", "sess-agy-new")
            .unwrap();
        assert_eq!(rebound.version, 2);

        let deliveries = store.list_deliveries("t-del", None).unwrap();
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
                "t-del",
                "github.com",
                "12345",
                "pai/pharos",
                Some("inst-1"),
                &["pull_request".into(), "issue_comment".into()],
            )
            .unwrap();
        let threads = store
            .threads_for_github_repo("github.com", "12345")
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
            .send_message_with_deliveries(
                "t-del",
                &human,
                SendThreadMessageRequest {
                    text: "first-message".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        for i in 0..205 {
            store
                .send_message_with_deliveries(
                    "t-del",
                    &human,
                    SendThreadMessageRequest {
                        text: format!("msg-{i}"),
                        target_member_ids: vec!["codex".into()],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                    None,
                    true,
                    DEFAULT_MAX_AUTO_HOPS,
                )
                .unwrap();
        }
        let found = store
            .get_message("t-del", &first.message.id)
            .unwrap()
            .expect("message #1 must be found past 200-message window");
        assert_eq!(found.text, "first-message");

        // Idempotent reply: same key + same member + same text -> same reply ID.
        let r1 = store
            .reply_message_with_deliveries(
                "t-del",
                pharos_api::ReplyThreadMessageRequest {
                    as_member: "codex".into(),
                    text: "ack-first".into(),
                    message_id: Some(first.message.id.clone()),
                    target_member_ids: Vec::new(),
                    idempotency_key: Some("idem-1".into()),
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let r2 = store
            .reply_message_with_deliveries(
                "t-del",
                pharos_api::ReplyThreadMessageRequest {
                    as_member: "codex".into(),
                    text: "ack-first".into(),
                    message_id: Some(first.message.id.clone()),
                    target_member_ids: Vec::new(),
                    idempotency_key: Some("idem-1".into()),
                },
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert_eq!(r1.message.id, r2.message.id);

        // Same key with mismatched text or member must be rejected.
        let conflict_text = store.reply_message_with_deliveries(
            "t-del",
            pharos_api::ReplyThreadMessageRequest {
                as_member: "codex".into(),
                text: "different-text".into(),
                message_id: Some(first.message.id.clone()),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
            DEFAULT_MAX_AUTO_HOPS,
        );
        assert!(matches!(conflict_text, Err(ThreadError::InvalidRequest(_))));

        let conflict_member = store.reply_message_with_deliveries(
            "t-del",
            pharos_api::ReplyThreadMessageRequest {
                as_member: "agy".into(),
                text: "ack-first".into(),
                message_id: Some(first.message.id),
                target_member_ids: Vec::new(),
                idempotency_key: Some("idem-1".into()),
            },
            DEFAULT_MAX_AUTO_HOPS,
        );
        assert!(matches!(
            conflict_member,
            Err(ThreadError::InvalidRequest(_))
        ));
    }

    #[test]
    fn consumed_ack_never_swallows_pending_or_in_flight() {
        let store = setup_store();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let m1 = store
            .send_message_with_deliveries(
                "t-del",
                &human,
                SendThreadMessageRequest {
                    text: "msg-1".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let claimed = store
            .claim_wake("t-del", &m1.message.id, "codex", Some(1))
            .unwrap()
            .unwrap();
        store
            .complete_wake(
                "t-del",
                &m1.message.id,
                "codex",
                claimed.retry_token.as_deref().unwrap_or(""),
                WakeDeliveryState::Stored,
                None,
            )
            .unwrap();

        let m2 = store
            .send_message_with_deliveries(
                "t-del",
                &human,
                SendThreadMessageRequest {
                    text: "msg-2-pending".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        // m2 is still Pending! Acking m1 must not swallow m2.
        let consumed = store
            .mark_member_messages_consumed("t-del", "codex", Some(&m1.message.id))
            .unwrap();
        assert_eq!(consumed, 1);

        let deliveries = store.list_deliveries("t-del", None).unwrap();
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
    fn github_atomic_dispatch_locks_in_progress_and_commits_once() {
        let store = setup_store();
        let begin1 = store
            .try_begin_github_thread_dispatch("gh-1", "t-del")
            .unwrap();
        assert!(begin1);
        let begin2 = store
            .try_begin_github_thread_dispatch("gh-1", "t-del")
            .unwrap();
        assert!(!begin2);

        let sender = SenderIdentity {
            member_id: "human".into(),
            nick: "GitHub".into(),
        };
        let res = store
            .dispatch_github_thread_message_atomic(
                "gh-1",
                "t-del",
                &sender,
                SendThreadMessageRequest {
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
            .dispatch_github_thread_message_atomic(
                "gh-1",
                "t-del",
                &sender,
                SendThreadMessageRequest {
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
        let store = SqliteThreadStore::open_in_memory().unwrap();
        store
            .join("t-fifo", "human", "Human", Some("human"))
            .unwrap();
        store
            .join("t-fifo", "codex", "Codex", Some("codex"))
            .unwrap();
        store
            .upsert_binding("t-fifo", "codex", "local", "codex", "sess-1")
            .unwrap();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let r1 = store
            .send_message_with_deliveries(
                "t-fifo",
                &human,
                SendThreadMessageRequest {
                    text: "@Codex first".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        let r2 = store
            .send_message_with_deliveries(
                "t-fifo",
                &human,
                SendThreadMessageRequest {
                    text: "@Codex second".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();

        // Head-of-line: msg-2 cannot be claimed while msg-1 is still pending.
        assert!(
            store
                .claim_wake("t-fifo", &r2.message.id, "codex", None)
                .unwrap()
                .is_none()
        );
        // Claim msg-1 -> in_flight; msg-2 still blocked.
        let c1 = store
            .claim_wake("t-fifo", &r1.message.id, "codex", None)
            .unwrap()
            .expect("msg-1 claimable");
        assert!(
            store
                .claim_wake("t-fifo", &r2.message.id, "codex", None)
                .unwrap()
                .is_none()
        );
        // Mark msg-1 uncertain -> msg-2 MUST remain blocked.
        assert!(
            store
                .complete_wake(
                    "t-fifo",
                    &r1.message.id,
                    "codex",
                    c1.retry_token.as_deref().unwrap(),
                    WakeDeliveryState::Uncertain,
                    Some("timeout"),
                )
                .unwrap()
        );
        assert!(
            store
                .claim_wake("t-fifo", &r2.message.id, "codex", None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn send_message_with_deliveries_honors_idempotency_key_and_rejects_mismatch() {
        let store = SqliteThreadStore::open_in_memory().unwrap();
        store
            .join("t-idem", "human", "Human", Some("human"))
            .unwrap();
        store
            .join("t-idem", "codex", "Codex", Some("codex"))
            .unwrap();
        store
            .upsert_binding("t-idem", "codex", "local", "codex", "sess-1")
            .unwrap();
        let human = SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let first = store
            .send_message_with_deliveries(
                "t-idem",
                &human,
                SendThreadMessageRequest {
                    text: "@Codex once".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: Some("send-key-1".into()),
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert_eq!(first.deliveries.len(), 1);

        let retry = store
            .send_message_with_deliveries(
                "t-idem",
                &human,
                SendThreadMessageRequest {
                    text: "@Codex once".into(),
                    target_member_ids: vec!["codex".into()],
                    reply_to_message_id: None,
                    idempotency_key: Some("send-key-1".into()),
                },
                None,
                true,
                DEFAULT_MAX_AUTO_HOPS,
            )
            .unwrap();
        assert_eq!(retry.message.id, first.message.id);
        assert!(retry.deliveries.is_empty());

        let conflict = store.send_message_with_deliveries(
            "t-idem",
            &human,
            SendThreadMessageRequest {
                text: "@Codex different".into(),
                target_member_ids: vec!["codex".into()],
                reply_to_message_id: None,
                idempotency_key: Some("send-key-1".into()),
            },
            None,
            true,
            DEFAULT_MAX_AUTO_HOPS,
        );
        assert!(matches!(conflict, Err(ThreadError::InvalidRequest(_))));
    }
}
