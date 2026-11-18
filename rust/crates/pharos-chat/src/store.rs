//! Shared SQLite connection, owner membership and store path selection.
//! Canonical operations live in chat_store; no group message/CLI adapter lives here.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use pharos_store_schema::paths;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::error::ChatError;
use crate::reply::REPLY_ONCE_SCOPE_LOCAL;

/// Default human member ID automatically seeded in every Channel.
pub const DEFAULT_HUMAN_MEMBER_ID: &str = "human";
/// Default display nick for the human participant when none is already stored.
pub const DEFAULT_HUMAN_NICK: &str = "Human";

/// Resolve the replica DB path for a Host or mesh `--data-dir`.
///
/// CLI convention (Swift parity): `--data-dir` points at the mesh directory
/// and the DB is `replica.sqlite3` inside it. Host data-dir uses
/// `mesh/replica.sqlite3`.
pub fn resolve_db_path(data_dir: &Path) -> PathBuf {
    let direct = data_dir.join(paths::REPLICA_DB);
    let nested = data_dir.join(paths::MESH_DIR).join(paths::REPLICA_DB);
    if direct.exists() {
        return direct;
    }
    if nested.exists() {
        return nested;
    }
    if data_dir.join(paths::MESH_DIR).is_dir() || data_dir.join(paths::RUNTIME_DIR).is_dir() {
        nested
    } else {
        direct
    }
}

pub fn open_chat_db(data_dir: &Path) -> Result<SqliteChatStore, ChatError> {
    let path = resolve_db_path(data_dir);
    SqliteChatStore::open(&path)
}

pub struct SqliteChatStore {
    conn: Mutex<Connection>,
    /// Trust-group / scope id for replyOnce hashing. S3 may replace with real UUID.
    pub(crate) scope_id: String,
}

impl SqliteChatStore {
    pub fn open(path: &Path) -> Result<Self, ChatError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ChatError::Store(format!("create db dir: {e}")))?;
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Mutex::new(conn),
            scope_id: REPLY_ONCE_SCOPE_LOCAL.to_string(),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, ChatError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Mutex::new(conn),
            scope_id: REPLY_ONCE_SCOPE_LOCAL.to_string(),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn with_scope(mut self, scope_id: impl Into<String>) -> Self {
        self.scope_id = scope_id.into();
        self
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, Connection>, ChatError> {
        self.conn
            .lock()
            .map_err(|_| ChatError::Store("db lock poisoned".into()))
    }

    fn migrate(&self) -> Result<(), ChatError> {
        pharos_store_schema::migrate_chat_v3(&mut *self.lock()?)?;
        Ok(())
    }

    pub(crate) fn ensure_human_in_room(conn: &Connection, room_id: &str) -> Result<(), ChatError> {
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT id, deleted FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2",
                params![room_id, DEFAULT_HUMAN_MEMBER_ID],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((id, deleted)) if deleted != 0 => {
                conn.execute(
                    "UPDATE channel_memberships SET deleted = 0, kind = COALESCE(kind, 'human') WHERE id = ?1",
                    params![id],
                )?;
            }
            Some(_) => {}
            None => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO channel_memberships (id, channel_id, member_id, nick, kind, deleted)
                     VALUES (?1, ?2, ?3, ?4, 'human', 0)",
                    params![id, room_id, DEFAULT_HUMAN_MEMBER_ID, DEFAULT_HUMAN_NICK],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn member_nick(
        conn: &Connection,
        room_id: &str,
        member_id: &str,
    ) -> Result<String, ChatError> {
        conn.query_row(
            "SELECT nick FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2 AND deleted = 0",
            params![room_id, member_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| ChatError::MemberNotFound(member_id.to_string()))
    }
}

pub(crate) fn unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ChatService, ConversationRef, MemberSessionTarget, ReplyChatMessageRequest,
        SendChatMessageRequest, SenderIdentity,
    };

    fn fixture() -> (SqliteChatStore, ConversationRef) {
        let store = SqliteChatStore::open_in_memory().unwrap();
        let c = store
            .create_channel("canonical", &[], &["agent".into()], "fixture")
            .unwrap();
        let scope = ConversationRef::channel(c.channel_id);
        store
            .bind_chat_member(
                &scope,
                "agent",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulated".into(),
                    session_id: "session".into(),
                },
            )
            .unwrap();
        (store, scope)
    }
    fn request(text: &str, targets: &[&str]) -> SendChatMessageRequest {
        SendChatMessageRequest {
            text: text.into(),
            target_member_ids: targets.iter().map(|v| (*v).into()).collect(),
            reply_to_message_id: None,
            idempotency_key: None,
        }
    }
    fn human() -> SenderIdentity {
        SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        }
    }

    #[test]
    fn canonical_reply_once_retains_id_text_and_one_sql_row() {
        let (store, scope) = fixture();
        let original = store
            .send_message(&scope, &human(), request("original", &["agent"]))
            .unwrap();
        let reply = ReplyChatMessageRequest {
            as_member: "agent".into(),
            text: "ack".into(),
            message_id: Some(original.id.clone()),
            target_member_ids: vec![],
            idempotency_key: None,
        };
        let first = store.reply_once(&scope, reply.clone()).unwrap();
        assert_eq!(
            store.reply_once(&scope, reply.clone()).unwrap().id,
            first.id
        );
        assert_eq!(
            first.id,
            crate::reply_once_id("local", scope.channel_id(), "agent", &original.id)
        );
        let mut changed = reply;
        changed.text = "must not replace".into();
        assert!(store.reply_once(&scope, changed).is_err());
        let conn = store.lock().unwrap();
        let (count, text): (i64, String) = conn
            .query_row(
                "SELECT count(*),text FROM chat_messages WHERE id=?1",
                [&first.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, text), (1, "ack".into()));
    }

    #[test]
    fn canonical_history_pages_and_literal_mentions_never_choose_targets() {
        let (store, scope) = fixture();
        let first = store
            .send_message(&scope, &human(), request("@agent @all literal text", &[]))
            .unwrap();
        assert!(first.target_member_ids.is_empty());
        assert!(
            store
                .chat_deliveries(&scope, Some(&first.id))
                .unwrap()
                .is_empty()
        );
        let second = store
            .send_message(&scope, &human(), request("explicit", &["agent"]))
            .unwrap();
        let page = store
            .list_messages(&scope, Some(1), Some(&first.id))
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, second.id);
        assert_eq!(page[0].target_member_ids, vec!["agent"]);
        assert_eq!(
            store
                .chat_deliveries(&scope, Some(&second.id))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn channel_retry_and_human_send_keep_one_owner_membership() {
        let store = SqliteChatStore::open_in_memory().unwrap();
        let members = vec!["human".into(), "agent".into()];
        let first = store
            .create_channel("owner", &[], &members, "same")
            .unwrap();
        assert_eq!(
            store
                .create_channel("owner", &[], &members, "same")
                .unwrap()
                .channel_id,
            first.channel_id
        );
        let scope = ConversationRef::channel(first.channel_id);
        store
            .send_message(&scope, &human(), request("owner marker", &[]))
            .unwrap();
        let conn = store.lock().unwrap();
        let count: i64 = conn.query_row("SELECT count(*) FROM channel_memberships WHERE channel_id=?1 AND member_id='human' AND deleted=0", [scope.channel_id()], |r|r.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn reply_without_an_explicit_origin_or_retry_key_does_not_guess_from_history() {
        let (store, scope) = fixture();
        store
            .send_message(&scope, &human(), request("directed", &["agent"]))
            .unwrap();
        assert!(
            store
                .reply_once(
                    &scope,
                    ReplyChatMessageRequest {
                        as_member: "agent".into(),
                        text: "no guessed origin".into(),
                        message_id: None,
                        target_member_ids: vec![],
                        idempotency_key: None
                    }
                )
                .is_err()
        );
        assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 1);
    }
}
