//! Durable SQLite bookkeeping for session lifecycle (archive / restore / delete
//! tombstones & idempotency, schema v2, P13).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use pharos_api::CanonicalTurn;
use pharos_protocol::session_lifecycle::SessionLifecycleResponse;
use pharos_store_schema::{MIGRATIONS, MIGRATIONS_TABLE, PHASE0_DDL, paths, tables};
use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::SessionError;

static NEXT_QUEUE_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn next_queue_item_id() -> String {
    let seq = NEXT_QUEUE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("q-{}-{seq}", now_ms())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSessionRecord {
    pub agent: String,
    pub machine_id: String,
    pub native_id: String,
    pub cwd: String,
    pub title: String,
    pub model: Option<String>,
    pub updated_at: String,
    pub source_path: String,
    pub size: u64,
    pub mtime: i64,
    pub parse_offset: u64,
    pub tokens_used: u64,
    /// None is authoritative when resume_command_known is true (e.g. editor history).
    pub resume_command: Option<String>,
    pub resume_command_known: bool,
}

impl DiscoveredSessionRecord {
    /// An explicit upstream read-only/no-resume verdict. Unknown legacy
    /// metadata still requires the configured adapter to prove capability.
    pub fn is_read_only_history(&self) -> bool {
        self.resume_command_known
            && self
                .resume_command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMetadataRecord {
    pub session_id: String,
    pub host_id: String,
    pub agent_type: String,
    pub workspace_path: String,
    pub native_id: Option<String>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub title: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionQueueRecord {
    pub item_id: String,
    pub session_id: String,
    pub text: String,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleRecord {
    pub session_id: String,
    pub machine_id: String,
    pub agent_type: String,
    pub archived: bool,
    pub archived_at: Option<String>,
    pub deleted: bool,
    pub deleted_at: Option<String>,
    pub origin: String,
    pub provider_ref: Option<String>,
    pub idempotency_key: Option<String>,
    pub request_fingerprint: Option<String>,
    pub response_json: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyMatch {
    NotFound,
    Replay(SessionLifecycleResponse),
    Conflict,
}

/// Thread-safe SQLite store persisting session archive flags, delete tombstones,
/// and idempotency records across restarts.
pub struct LifecycleStore {
    conn: Mutex<Connection>,
}

impl LifecycleStore {
    /// Companion migration from historical group titles to immutable Channel
    /// IDs. Call with the chat migration's frozen map, never today's roster.
    pub fn migrate_channel_kanban_ids(
        &self,
        mapping: &[(String, String)],
    ) -> Result<usize, SessionError> {
        let apply = || -> rusqlite::Result<usize> {
            let conn = self
                .conn
                .lock()
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS lifecycle_migrations (name TEXT PRIMARY KEY NOT NULL)",
            )?;
            let applied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM lifecycle_migrations WHERE name='channel_kanban_ids_v1')",[],|r|r.get(0))?;
            if applied {
                tx.commit()?;
                return Ok(0);
            }
            let cards: Vec<(String, String)> = tx
                .prepare("SELECT card_id,channel_id FROM channel_kanban_cards")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut count = 0;
            // Resolve the original snapshot before updating, so mapping order
            // cannot cascade a card through another Channel's old title.
            for (card, old) in cards {
                let is_id = mapping.iter().any(|(_, id)| id == &old);
                let by_title = mapping.iter().find(|(title, _)| title == &old);
                if is_id && by_title.is_some_and(|(_, id)| id != &old) {
                    return Err(rusqlite::Error::InvalidParameterName(
                        "ambiguous legacy Channel identity".into(),
                    ));
                }
                if !is_id {
                    let (_, id) = by_title.ok_or_else(|| {
                        rusqlite::Error::InvalidParameterName(
                            "unmapped legacy Kanban Channel".into(),
                        )
                    })?;
                    count += tx.execute(
                        "UPDATE channel_kanban_cards SET channel_id=?1 WHERE card_id=?2",
                        params![id, card],
                    )?;
                }
            }
            tx.execute(
                "INSERT INTO lifecycle_migrations VALUES ('channel_kanban_ids_v1')",
                [],
            )?;
            tx.commit()?;
            Ok(count)
        };
        apply().map_err(|e| SessionError::new(format!("channel Kanban identity migration: {e}")))
    }
    pub fn default_path_under(data_dir: &Path) -> PathBuf {
        data_dir
            .join(paths::MESH_DIR)
            .join(paths::SESSION_LIFECYCLE_DB)
    }

    pub fn open_under_data_dir(data_dir: &Path) -> Result<Self, SessionError> {
        Self::open_path(&Self::default_path_under(data_dir))
    }

    pub fn open_path(path: &Path) -> Result<Self, SessionError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| SessionError::new(format!("create lifecycle dir: {error}")))?;
        }
        let conn = Connection::open(path)
            .map_err(|error| SessionError::new(format!("open lifecycle db: {error}")))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, SessionError> {
        let conn = Connection::open_in_memory()
            .map_err(|error| SessionError::new(format!("open in-memory lifecycle db: {error}")))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, SessionError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|error| SessionError::new(format!("lifecycle pragma: {error}")))?;
        conn.execute_batch(PHASE0_DDL)
            .map_err(|error| SessionError::new(format!("lifecycle phase0 ddl: {error}")))?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS session_turn_history (sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, turn_json TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_session_turn_history_session ON session_turn_history(session_id, sequence);")
            .map_err(|error| SessionError::new(format!("session history ddl: {error}")))?;
        for migration in MIGRATIONS {
            let already: Option<i64> = conn
                .query_row(
                    &format!("SELECT version FROM {MIGRATIONS_TABLE} WHERE version = ?1"),
                    params![migration.version as i64],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| {
                    SessionError::new(format!("lifecycle migration query: {error}"))
                })?;
            if already.is_none() {
                if migration.version > 1 {
                    conn.execute_batch(migration.sql).map_err(|error| {
                        SessionError::new(format!(
                            "lifecycle migration {}: {error}",
                            migration.name
                        ))
                    })?;
                }
                let now = rfc3339_now();
                conn.execute(
                    &format!(
                        "INSERT INTO {MIGRATIONS_TABLE} (version, name, applied_at) VALUES (?1, ?2, ?3)"
                    ),
                    params![migration.version as i64, migration.name, now],
                )
                .map_err(|error| SessionError::new(format!("lifecycle migration insert: {error}")))?;
            }
        }
        // Kanban lives in the lifecycle DB, separate from replica.sqlite3.
        // Preserve its Channel ownership atomically without fabricating rows in
        // the unrelated chat registry. Old API names are a Task 4 adapter only.
        let kanban_tx = conn
            .unchecked_transaction()
            .map_err(|e| SessionError::new(format!("kanban migration transaction: {e}")))?;
        let old:bool=kanban_tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='thread_kanban_cards')",[],|r|r.get(0)).map_err(|e|SessionError::new(format!("kanban migration inventory: {e}")))?;
        if old {
            kanban_tx.execute_batch("ALTER TABLE thread_kanban_cards RENAME TO channel_kanban_cards; ALTER TABLE channel_kanban_cards RENAME COLUMN thread_id TO channel_id;").map_err(|e|SessionError::new(format!("channel kanban migration: {e}")))?;
        }
        kanban_tx
            .commit()
            .map_err(|e| SessionError::new(format!("kanban migration commit: {e}")))?;
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {} (
                    agent        TEXT NOT NULL,
                    machine_id   TEXT NOT NULL,
                    native_id    TEXT NOT NULL,
                    cwd          TEXT NOT NULL DEFAULT '',
                    title        TEXT NOT NULL,
                    model        TEXT,
                    updated_at   TEXT NOT NULL,
                    source_path  TEXT NOT NULL,
                    size         INTEGER NOT NULL DEFAULT 0,
                    mtime        INTEGER NOT NULL DEFAULT 0,
                    parse_offset INTEGER NOT NULL DEFAULT 0,
                    tokens_used  INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (agent, machine_id, native_id)
                );
                CREATE INDEX IF NOT EXISTS idx_discovered_sessions_machine
                    ON {}(machine_id, updated_at);",
            tables::DISCOVERED_SESSIONS,
            tables::DISCOVERED_SESSIONS
        ))
        .map_err(|error| SessionError::new(format!("discovered_sessions ddl: {error}")))?;
        // Additive metadata belongs to this lifecycle DB. Existing rows keep
        // legacy resume derivation; explicit unsupported native capabilities
        // survive restarts. The transaction also handles partially upgraded DBs.
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| SessionError::new(format!("discovery metadata migration: {e}")))?;
        let columns: Vec<String> = tx
            .prepare("PRAGMA table_info(discovered_sessions)")
            .and_then(|mut stmt| stmt.query_map([], |row| row.get(1))?.collect())
            .map_err(|e| SessionError::new(format!("discovery metadata columns: {e}")))?;
        if !columns.iter().any(|name| name == "resume_command") {
            tx.execute_batch("ALTER TABLE discovered_sessions ADD COLUMN resume_command TEXT")
                .map_err(|e| SessionError::new(format!("discovery resume migration: {e}")))?;
        }
        if !columns.iter().any(|name| name == "resume_command_known") {
            tx.execute_batch("ALTER TABLE discovered_sessions ADD COLUMN resume_command_known INTEGER NOT NULL DEFAULT 0 CHECK(resume_command_known IN (0,1))")
                .map_err(|e| SessionError::new(format!("discovery capability migration: {e}")))?;
        }
        tx.commit()
            .map_err(|e| SessionError::new(format!("discovery metadata commit: {e}")))?;
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {} (
                    session_id     TEXT PRIMARY KEY NOT NULL,
                    host_id        TEXT NOT NULL DEFAULT '',
                    agent_type     TEXT NOT NULL DEFAULT '',
                    workspace_path TEXT NOT NULL DEFAULT '',
                    native_id      TEXT,
                    mode           TEXT,
                    model          TEXT,
                    title          TEXT NOT NULL DEFAULT '',
                    created_at_ms  INTEGER NOT NULL DEFAULT 0,
                    updated_at_ms  INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS {} (
                    item_id       TEXT PRIMARY KEY NOT NULL,
                    session_id    TEXT NOT NULL,
                    text          TEXT NOT NULL,
                    position      INTEGER NOT NULL,
                    state         TEXT NOT NULL DEFAULT 'pending',
                    created_at_ms INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_session_queue_session
                    ON {}(session_id, position, created_at_ms);
                CREATE TABLE IF NOT EXISTS {} (
                    card_id            TEXT PRIMARY KEY NOT NULL,
                    channel_id          TEXT NOT NULL,
                    title              TEXT NOT NULL,
                    status             TEXT NOT NULL,
                    assignee_member_id TEXT,
                    session_id         TEXT,
                    blocker_reason     TEXT,
                    position           INTEGER NOT NULL,
                    created_at_ms      INTEGER NOT NULL,
                    updated_at_ms      INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_channel_kanban_channel
                    ON {}(channel_id, status, position, created_at_ms);",
            tables::SESSION_METADATA,
            tables::SESSION_QUEUE,
            tables::SESSION_QUEUE,
            tables::CHANNEL_KANBAN_CARDS,
            tables::CHANNEL_KANBAN_CARDS
        ))
        .map_err(|error| SessionError::new(format!("session metadata/queue ddl: {error}")))?;
        let mut col_stmt = conn
            .prepare(&format!("PRAGMA table_info({})", tables::SESSION_QUEUE))
            .map_err(|error| SessionError::new(format!("session_queue pragma: {error}")))?;
        let cols: Vec<String> = col_stmt
            .query_map([], |row| row.get(1))
            .map_err(|error| SessionError::new(format!("session_queue cols: {error}")))?
            .collect::<Result<_, _>>()
            .map_err(|error| SessionError::new(format!("session_queue col read: {error}")))?;
        drop(col_stmt);
        if !cols.iter().any(|c| c == "state") {
            conn.execute(
                &format!(
                    "ALTER TABLE {} ADD COLUMN state TEXT NOT NULL DEFAULT 'pending'",
                    tables::SESSION_QUEUE
                ),
                [],
            )
            .map_err(|error| SessionError::new(format!("session_queue alter: {error}")))?;
        }
        // Any queue item left in_flight across a crash becomes uncertain, never blindly replayed.
        conn.execute(
            &format!(
                "UPDATE {} SET state = 'uncertain', updated_at_ms = ?1 WHERE state = 'in_flight'",
                tables::SESSION_QUEUE
            ),
            params![now_ms()],
        )
        .map_err(|error| SessionError::new(format!("session_queue recover: {error}")))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn get(&self, session_id: &str) -> Result<Option<LifecycleRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.query_row(
            &format!(
                "SELECT session_id, machine_id, agent_type, archived, archived_at, deleted, deleted_at, \
                 origin, provider_ref, idempotency_key, request_fingerprint, response_json, updated_at \
                 FROM {} WHERE session_id = ?1",
                tables::SESSION_LIFECYCLE
            ),
            params![session_id],
            row_to_record,
        )
        .optional()
        .map_err(|error| SessionError::new(format!("lifecycle get: {error}")))
    }

    pub fn is_deleted(&self, session_id: &str) -> Result<bool, SessionError> {
        Ok(self.get(session_id)?.is_some_and(|r| r.deleted))
    }

    pub fn list_archived_ids(&self) -> Result<Vec<String>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT session_id FROM {} WHERE archived = 1 AND deleted = 0 ORDER BY session_id",
                tables::SESSION_LIFECYCLE
            ))
            .map_err(|error| {
                SessionError::new(format!("lifecycle list_archived prepare: {error}"))
            })?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| {
                SessionError::new(format!("lifecycle list_archived query: {error}"))
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| SessionError::new(format!("lifecycle list_archived collect: {error}")))
    }

    pub fn check_idempotency(
        &self,
        session_id: &str,
        key: &str,
        fingerprint: &str,
    ) -> Result<IdempotencyMatch, SessionError> {
        let Some(record) = self.get(session_id)? else {
            return Ok(IdempotencyMatch::NotFound);
        };
        if record.idempotency_key.as_deref() != Some(key) {
            return Ok(IdempotencyMatch::NotFound);
        }
        if record.request_fingerprint.as_deref() != Some(fingerprint) {
            return Ok(IdempotencyMatch::Conflict);
        }
        let Some(raw) = record.response_json else {
            return Ok(IdempotencyMatch::NotFound);
        };
        match serde_json::from_str::<SessionLifecycleResponse>(&raw) {
            Ok(mut response) => {
                response.applied = false;
                Ok(IdempotencyMatch::Replay(response))
            }
            Err(_) => Ok(IdempotencyMatch::NotFound),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_archived(
        &self,
        session_id: &str,
        machine_id: &str,
        agent_type: &str,
        archived: bool,
        archived_at: Option<&str>,
        idempotency_key: Option<&str>,
        fingerprint: Option<&str>,
        response: Option<&SessionLifecycleResponse>,
    ) -> Result<(), SessionError> {
        let now = rfc3339_now();
        let effective_archived_at = if archived {
            Some(archived_at.unwrap_or(&now).to_string())
        } else {
            None
        };
        let response_json = response
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| SessionError::new(format!("serialize lifecycle response: {error}")))?;
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            &format!(
                "INSERT INTO {} (
                    session_id, machine_id, agent_type, archived, archived_at, deleted, deleted_at,
                    origin, provider_ref, idempotency_key, request_fingerprint, response_json, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, 'provider', NULL, ?6, ?7, ?8, ?9)
                ON CONFLICT(session_id) DO UPDATE SET
                    machine_id = COALESCE(NULLIF(excluded.machine_id, ''), machine_id),
                    agent_type = COALESCE(NULLIF(excluded.agent_type, ''), agent_type),
                    archived = excluded.archived,
                    archived_at = excluded.archived_at,
                    idempotency_key = COALESCE(excluded.idempotency_key, idempotency_key),
                    request_fingerprint = COALESCE(excluded.request_fingerprint, request_fingerprint),
                    response_json = COALESCE(excluded.response_json, response_json),
                    updated_at = excluded.updated_at",
                tables::SESSION_LIFECYCLE
            ),
            params![
                session_id,
                machine_id,
                agent_type,
                if archived { 1 } else { 0 },
                effective_archived_at,
                idempotency_key,
                fingerprint,
                response_json,
                now,
            ],
        )
        .map_err(|error| SessionError::new(format!("lifecycle upsert_archived: {error}")))?;
        Ok(())
    }

    pub fn mark_deleted(
        &self,
        session_id: &str,
        machine_id: &str,
        agent_type: &str,
        idempotency_key: Option<&str>,
        fingerprint: Option<&str>,
        response: Option<&SessionLifecycleResponse>,
    ) -> Result<(), SessionError> {
        let now = rfc3339_now();
        let response_json = response
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| SessionError::new(format!("serialize lifecycle response: {error}")))?;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let tx = conn
            .transaction()
            .map_err(|error| SessionError::Storage(error.to_string()))?;
        tx.execute(
            &format!(
                "INSERT INTO {} (
                    session_id, machine_id, agent_type, archived, archived_at, deleted, deleted_at,
                    origin, provider_ref, idempotency_key, request_fingerprint, response_json, updated_at
                ) VALUES (?1, ?2, ?3, 0, NULL, 1, ?4, 'provider', NULL, ?5, ?6, ?7, ?4)
                ON CONFLICT(session_id) DO UPDATE SET
                    deleted = 1,
                    deleted_at = COALESCE(deleted_at, excluded.deleted_at),
                    idempotency_key = COALESCE(excluded.idempotency_key, idempotency_key),
                    request_fingerprint = COALESCE(excluded.request_fingerprint, request_fingerprint),
                    response_json = COALESCE(excluded.response_json, response_json),
                    updated_at = excluded.updated_at",
                tables::SESSION_LIFECYCLE
            ),
            params![
                session_id,
                machine_id,
                agent_type,
                now,
                idempotency_key,
                fingerprint,
                response_json,
            ],
        )
        .map_err(|error| SessionError::new(format!("lifecycle mark_deleted: {error}")))?;
        tx.execute(
            "DELETE FROM session_turn_history WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|error| SessionError::Storage(error.to_string()))?;
        tx.commit()
            .map_err(|error| SessionError::Storage(error.to_string()))?;
        Ok(())
    }

    pub fn clear_tombstone(&self, session_id: &str) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            &format!(
                "DELETE FROM {} WHERE session_id = ?1 AND deleted = 1",
                tables::SESSION_LIFECYCLE
            ),
            params![session_id],
        )
        .map_err(|error| SessionError::new(format!("lifecycle clear_tombstone: {error}")))?;
        Ok(())
    }

    pub fn upsert_discovered_session(
        &self,
        record: &DiscoveredSessionRecord,
    ) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            &format!(
                "INSERT INTO {} (
                    agent, machine_id, native_id, cwd, title, model, updated_at,
                    source_path, size, mtime, parse_offset, tokens_used, resume_command, resume_command_known
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                ON CONFLICT(agent, machine_id, native_id) DO UPDATE SET
                    cwd = excluded.cwd,
                    title = excluded.title,
                    model = excluded.model,
                    updated_at = excluded.updated_at,
                    source_path = excluded.source_path,
                    size = excluded.size,
                    mtime = excluded.mtime,
                    parse_offset = excluded.parse_offset,
                    tokens_used = excluded.tokens_used,
                    resume_command = excluded.resume_command,
                    resume_command_known = excluded.resume_command_known",
                tables::DISCOVERED_SESSIONS
            ),
            params![
                record.agent,
                record.machine_id,
                record.native_id,
                record.cwd,
                record.title,
                record.model,
                record.updated_at,
                record.source_path,
                record.size as i64,
                record.mtime,
                record.parse_offset as i64,
                record.tokens_used as i64,
                record.resume_command,
                record.resume_command_known,
            ],
        )
        .map_err(|error| {
            SessionError::new(format!("lifecycle upsert_discovered_session: {error}"))
        })?;
        Ok(())
    }

    pub fn get_discovered_session(
        &self,
        agent: &str,
        machine_id: &str,
        native_id: &str,
    ) -> Result<Option<DiscoveredSessionRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.query_row(
            &format!(
                "SELECT agent, machine_id, native_id, cwd, title, model, updated_at, \
                 source_path, size, mtime, parse_offset, tokens_used, resume_command, resume_command_known \
                 FROM {} WHERE agent = ?1 AND machine_id = ?2 AND native_id = ?3",
                tables::DISCOVERED_SESSIONS
            ),
            params![agent, machine_id, native_id],
            row_to_discovered_record,
        )
        .optional()
        .map_err(|error| SessionError::new(format!("lifecycle get_discovered_session: {error}")))
    }

    /// Resolve a stored discovery identity, never infer ownership from its text.
    /// Exact qualified IDs win over native aliases; ambiguous aliases fail closed.
    /// Reuses the discovery table and its existing deletion filtering.
    pub fn resolve_discovered_session(
        &self,
        session_id: &str,
    ) -> Result<Option<DiscoveredSessionRecord>, SessionError> {
        let mut records = self.list_discovered_sessions(None)?;
        let qualified = |record: &DiscoveredSessionRecord| {
            format!(
                "discovered:{}:{}:{}",
                record.agent, record.machine_id, record.native_id
            ) == session_id
        };
        let exact = records.iter().any(qualified);
        records.retain(|record| {
            if exact {
                qualified(record)
            } else {
                record.native_id == session_id
            }
        });
        match records.len() {
            0 => Ok(None),
            1 => Ok(records.pop()),
            _ => Err(SessionError::InvalidRequest(
                "ambiguous discovered session identity; use an exact owner-qualified session ID"
                    .into(),
            )),
        }
    }

    pub fn list_discovered_sessions(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<DiscoveredSessionRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let base_select = format!(
            "SELECT d.agent, d.machine_id, d.native_id, d.cwd, d.title, d.model, d.updated_at, \
             d.source_path, d.size, d.mtime, d.parse_offset, d.tokens_used, d.resume_command, d.resume_command_known \
             FROM {} d \
             WHERE NOT EXISTS ( \
                 SELECT 1 FROM {} l WHERE l.deleted = 1 AND ( \
                     l.session_id = d.native_id OR \
                     l.session_id = ('discovered:' || d.agent || ':' || d.machine_id || ':' || d.native_id) \
                 ) \
             )",
            tables::DISCOVERED_SESSIONS,
            tables::SESSION_LIFECYCLE
        );
        if let Some(mid) = machine_id {
            let mut stmt = conn
                .prepare(&format!(
                    "{base_select} AND d.machine_id = ?1 ORDER BY d.updated_at DESC"
                ))
                .map_err(|error| {
                    SessionError::new(format!("lifecycle list_discovered prepare: {error}"))
                })?;
            let rows = stmt
                .query_map(params![mid], row_to_discovered_record)
                .map_err(|error| {
                    SessionError::new(format!("lifecycle list_discovered query: {error}"))
                })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|error| {
                SessionError::new(format!("lifecycle list_discovered collect: {error}"))
            })
        } else {
            let mut stmt = conn
                .prepare(&format!("{base_select} ORDER BY d.updated_at DESC"))
                .map_err(|error| {
                    SessionError::new(format!("lifecycle list_discovered prepare: {error}"))
                })?;
            let rows = stmt
                .query_map([], row_to_discovered_record)
                .map_err(|error| {
                    SessionError::new(format!("lifecycle list_discovered query: {error}"))
                })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|error| {
                SessionError::new(format!("lifecycle list_discovered collect: {error}"))
            })
        }
    }

    pub fn upsert_session_metadata(
        &self,
        record: &SessionMetadataRecord,
    ) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            &format!(
                "INSERT INTO {} (
                    session_id, host_id, agent_type, workspace_path, native_id, mode, model, title, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(session_id) DO UPDATE SET
                    host_id        = excluded.host_id,
                    agent_type     = excluded.agent_type,
                    workspace_path = excluded.workspace_path,
                    native_id      = COALESCE(excluded.native_id, session_metadata.native_id),
                    mode           = COALESCE(excluded.mode, session_metadata.mode),
                    model          = COALESCE(excluded.model, session_metadata.model),
                    title          = CASE WHEN excluded.title != '' THEN excluded.title ELSE session_metadata.title END,
                    updated_at_ms  = excluded.updated_at_ms",
                tables::SESSION_METADATA
            ),
            params![
                record.session_id,
                record.host_id,
                record.agent_type,
                record.workspace_path,
                record.native_id,
                record.mode,
                record.model,
                record.title,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(|error| SessionError::new(format!("upsert_session_metadata: {error}")))?;
        Ok(())
    }

    pub fn get_session_metadata(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionMetadataRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.query_row(
            &format!(
                "SELECT session_id, host_id, agent_type, workspace_path, native_id, mode, model, title, created_at_ms, updated_at_ms \
                 FROM {} WHERE session_id = ?1",
                tables::SESSION_METADATA
            ),
            params![session_id],
            row_to_metadata_record,
        )
        .optional()
        .map_err(|error| SessionError::new(format!("get_session_metadata: {error}")))
    }

    pub fn list_session_metadata(&self) -> Result<Vec<SessionMetadataRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let mut statement = conn.prepare(&format!(
            "SELECT session_id, host_id, agent_type, workspace_path, native_id, mode, model, title, created_at_ms, updated_at_ms FROM {} ORDER BY updated_at_ms DESC",
            tables::SESSION_METADATA
        )).map_err(|error| SessionError::new(format!("list_session_metadata: {error}")))?;
        let rows = statement
            .query_map([], row_to_metadata_record)
            .map_err(|error| SessionError::new(format!("list_session_metadata: {error}")))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| SessionError::new(format!("list_session_metadata: {error}")))
    }

    pub fn append_session_turn(&self, turn: &CanonicalTurn) -> Result<i64, SessionError> {
        let json = serde_json::to_string(turn)
            .map_err(|error| SessionError::Storage(error.to_string()))?;
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            "INSERT INTO session_turn_history (session_id, turn_json) VALUES (?1, ?2)",
            params![turn.session_id, json],
        )
        .map_err(|error| SessionError::Storage(format!("append session turn: {error}")))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_session_turn(
        &self,
        sequence: i64,
        turn: &CanonicalTurn,
    ) -> Result<(), SessionError> {
        let json = serde_json::to_string(turn)
            .map_err(|error| SessionError::Storage(error.to_string()))?;
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let changed = conn.execute("UPDATE session_turn_history SET turn_json = ?1 WHERE sequence = ?2 AND session_id = ?3", params![json, sequence, turn.session_id])
            .map_err(|error| SessionError::Storage(format!("update session turn: {error}")))?;
        if changed != 1 {
            return Err(SessionError::Storage(
                "session turn history row missing".into(),
            ));
        }
        Ok(())
    }

    pub fn list_session_turns(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let mut statement = conn.prepare("SELECT turn_json FROM session_turn_history WHERE session_id = ?1 ORDER BY sequence")
            .map_err(|error| SessionError::Storage(format!("list session turns: {error}")))?;
        let rows = statement
            .query_map(params![session_id], |row| row.get::<_, String>(0))
            .map_err(|error| SessionError::Storage(format!("list session turns: {error}")))?;
        rows.map(|row| {
            let json = row.map_err(|error| SessionError::Storage(error.to_string()))?;
            let mut turn: CanonicalTurn = serde_json::from_str(&json)
                .map_err(|error| SessionError::Storage(format!("decode session turn: {error}")))?;
            if matches!(
                turn.status,
                pharos_api::TurnStatus::InProgress | pharos_api::TurnStatus::NeedsHuman
            ) {
                turn.status = pharos_api::TurnStatus::Unknown;
            }
            Ok(turn)
        })
        .collect()
    }

    pub fn list_session_metadata_by_native_id(
        &self,
        native_id: &str,
    ) -> Result<Vec<SessionMetadataRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT session_id, host_id, agent_type, workspace_path, native_id, mode, model, title, created_at_ms, updated_at_ms \
                 FROM {} WHERE native_id = ?1",
                tables::SESSION_METADATA
            ))
            .map_err(|error| SessionError::new(format!("list_session_metadata_by_native_id: {error}")))?;
        let rows = stmt
            .query_map(params![native_id], row_to_metadata_record)
            .map_err(|error| {
                SessionError::new(format!("list_session_metadata_by_native_id: {error}"))
            })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| {
                SessionError::new(format!("list_session_metadata_by_native_id: {error}"))
            })?);
        }
        Ok(out)
    }

    pub fn find_session_metadata_by_native_id(
        &self,
        native_id: &str,
    ) -> Result<Option<SessionMetadataRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.query_row(
            &format!(
                "SELECT session_id, host_id, agent_type, workspace_path, native_id, mode, model, title, created_at_ms, updated_at_ms \
                 FROM {} WHERE native_id = ?1 LIMIT 1",
                tables::SESSION_METADATA
            ),
            params![native_id],
            row_to_metadata_record,
        )
        .optional()
        .map_err(|error| SessionError::new(format!("find_session_metadata_by_native_id: {error}")))
    }

    pub fn update_session_native_id(
        &self,
        session_id: &str,
        native_id: &str,
    ) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
            &format!(
                "UPDATE {} SET native_id = ?2, updated_at_ms = ?3 WHERE session_id = ?1",
                tables::SESSION_METADATA
            ),
            params![session_id, native_id, now_ms()],
        )
        .map_err(|error| SessionError::new(format!("update_session_native_id: {error}")))?;
        Ok(())
    }

    pub fn list_session_queue(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionQueueRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        query_queue_items(&conn, session_id)
    }

    pub fn enqueue_session_prompt(
        &self,
        session_id: &str,
        text: &str,
    ) -> Result<SessionQueueRecord, SessionError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(SessionError::InvalidRequest(
                "queued prompt text cannot be empty".into(),
            ));
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let next_pos: i64 = conn
            .query_row(
                &format!(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM {} WHERE session_id = ?1",
                    tables::SESSION_QUEUE
                ),
                params![session_id],
                |row| row.get(0),
            )
            .map_err(|error| SessionError::new(format!("enqueue_session_prompt pos: {error}")))?;
        let ts = now_ms();
        let record = SessionQueueRecord {
            item_id: next_queue_item_id(),
            session_id: session_id.to_owned(),
            text: trimmed.to_owned(),
            position: next_pos,
            created_at_ms: ts,
            updated_at_ms: ts,
            state: "pending".into(),
        };
        conn.execute(
            &format!(
                "INSERT INTO {} (item_id, session_id, text, position, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                tables::SESSION_QUEUE
            ),
            params![
                record.item_id,
                record.session_id,
                record.text,
                record.position,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(|error| SessionError::new(format!("enqueue_session_prompt insert: {error}")))?;
        Ok(record)
    }

    pub fn update_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
        text: Option<&str>,
        action: Option<&str>,
    ) -> Result<Option<Vec<SessionQueueRecord>>, SessionError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| SessionError::new(format!("queue update tx: {error}")))?;
        let mut items = query_queue_items(&tx, session_id)?;
        let Some(idx) = items.iter().position(|item| item.item_id == item_id) else {
            return Ok(None);
        };
        ensure_queue_item_pending(&tx, session_id, item_id)?;
        let ts = now_ms();
        if let Some(new_text) = text {
            let trimmed = new_text.trim();
            if trimmed.is_empty() {
                return Err(SessionError::InvalidRequest(
                    "queued prompt text cannot be empty".into(),
                ));
            }
            items[idx].text = trimmed.to_owned();
            items[idx].updated_at_ms = ts;
        }
        if let Some(act) = action {
            match act {
                "moveUp" | "move_up" => {
                    if idx > 0 {
                        ensure_queue_item_pending(&tx, session_id, &items[idx - 1].item_id)?;
                        items.swap(idx, idx - 1);
                    }
                }
                "moveDown" | "move_down" => {
                    if idx + 1 < items.len() {
                        ensure_queue_item_pending(&tx, session_id, &items[idx + 1].item_id)?;
                        items.swap(idx, idx + 1);
                    }
                }
                other => {
                    return Err(SessionError::InvalidRequest(format!(
                        "unsupported queue item action: {other}"
                    )));
                }
            }
        }
        for (pos, item) in items.iter_mut().enumerate() {
            item.position = pos as i64;
            tx.execute(
                &format!(
                    "UPDATE {} SET text = ?3, position = ?4, updated_at_ms = ?5 WHERE session_id = ?1 AND item_id = ?2",
                    tables::SESSION_QUEUE
                ),
                params![session_id, item.item_id, item.text, item.position, ts,],
            )
            .map_err(|error| SessionError::new(format!("queue update row: {error}")))?;
        }
        tx.commit()
            .map_err(|error| SessionError::new(format!("queue update commit: {error}")))?;
        Ok(Some(items))
    }

    pub fn delete_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
    ) -> Result<bool, SessionError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| SessionError::new(format!("queue delete tx: {error}")))?;
        let exists: bool = tx
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE session_id = ?1 AND item_id = ?2)",
                    tables::SESSION_QUEUE
                ),
                params![session_id, item_id],
                |row| row.get(0),
            )
            .map_err(|error| SessionError::new(format!("queue delete lookup: {error}")))?;
        if !exists {
            return Ok(false);
        }
        ensure_queue_item_pending(&tx, session_id, item_id)?;
        let deleted = tx
            .execute(
                &format!(
                    "DELETE FROM {} WHERE session_id = ?1 AND item_id = ?2",
                    tables::SESSION_QUEUE
                ),
                params![session_id, item_id],
            )
            .map_err(|error| SessionError::new(format!("delete_session_queue_item: {error}")))?;
        if deleted == 0 {
            return Ok(false);
        }
        let items = query_queue_items(&tx, session_id)?;
        for (pos, item) in items.iter().enumerate() {
            tx.execute(
                &format!(
                    "UPDATE {} SET position = ?3 WHERE session_id = ?1 AND item_id = ?2",
                    tables::SESSION_QUEUE
                ),
                params![session_id, item.item_id, pos as i64],
            )
            .map_err(|error| SessionError::new(format!("queue reindex row: {error}")))?;
        }
        tx.commit()
            .map_err(|error| SessionError::new(format!("queue reindex commit: {error}")))?;
        Ok(true)
    }

    pub fn pop_next_session_queue_item(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionQueueRecord>, SessionError> {
        let items = self.list_session_queue(session_id)?;
        let Some(first) = items.into_iter().next() else {
            return Ok(None);
        };
        let _ = self.delete_session_queue_item(session_id, &first.item_id)?;
        Ok(Some(first))
    }

    /// Atomically claim the head `pending` queue item as `in_flight` without
    /// deleting it so failed sends are never lost and uncertain sends never
    /// auto-duplicate.
    pub fn claim_next_session_queue_item(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionQueueRecord>, SessionError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| {
                SessionError::new(format!("claim_next_session_queue_item begin: {error}"))
            })?;
        // Strict head-of-line FIFO: any active `in_flight` or unresolved `uncertain`
        // item on this session blocks all subsequent queued items.
        let blocked: bool = tx
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE session_id = ?1 AND state IN ('in_flight', 'uncertain'))",
                    tables::SESSION_QUEUE
                ),
                params![session_id],
                |row| row.get(0),
            )
            .map_err(|error| {
                SessionError::new(format!("claim_next_session_queue_item blocked check: {error}"))
            })?;
        if blocked {
            return Ok(None);
        }
        let item_id: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT item_id FROM {}
                     WHERE session_id = ?1 AND state = 'pending'
                     ORDER BY position ASC, created_at_ms ASC LIMIT 1",
                    tables::SESSION_QUEUE
                ),
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                SessionError::new(format!("claim_next_session_queue_item select: {error}"))
            })?;
        let Some(item_id) = item_id else {
            return Ok(None);
        };
        let updated = tx
            .execute(
                &format!(
                    "UPDATE {} SET state = 'in_flight', updated_at_ms = ?1
                     WHERE session_id = ?2 AND item_id = ?3 AND state = 'pending'",
                    tables::SESSION_QUEUE
                ),
                params![now_ms(), session_id, item_id],
            )
            .map_err(|error| {
                SessionError::new(format!("claim_next_session_queue_item update: {error}"))
            })?;
        if updated != 1 {
            return Ok(None);
        }
        let record = tx
            .query_row(
                &format!(
                    "SELECT item_id, session_id, text, position, created_at_ms, updated_at_ms
                     FROM {} WHERE session_id = ?1 AND item_id = ?2",
                    tables::SESSION_QUEUE
                ),
                params![session_id, item_id],
                |row| {
                    Ok(SessionQueueRecord {
                        item_id: row.get(0)?,
                        session_id: row.get(1)?,
                        text: row.get(2)?,
                        position: row.get(3)?,
                        created_at_ms: row.get(4)?,
                        updated_at_ms: row.get(5)?,
                        state: "in_flight".into(),
                    })
                },
            )
            .optional()
            .map_err(|error| {
                SessionError::new(format!("claim_next_session_queue_item fetch: {error}"))
            })?;
        tx.commit().map_err(|error| {
            SessionError::new(format!("claim_next_session_queue_item commit: {error}"))
        })?;
        Ok(record)
    }

    pub fn ack_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
    ) -> Result<bool, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let deleted = conn.execute(
            &format!("DELETE FROM {} WHERE session_id = ?1 AND item_id = ?2 AND state IN ('in_flight', 'uncertain')", tables::SESSION_QUEUE),
            params![session_id, item_id],
        ).map_err(|error| SessionError::Storage(format!("ack session queue item: {error}")))?;
        Ok(deleted == 1)
    }

    pub fn release_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
        uncertain: bool,
    ) -> Result<bool, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let next_state = if uncertain { "uncertain" } else { "pending" };
        let changed = conn
            .execute(
                &format!(
                    "UPDATE {} SET state = ?1, updated_at_ms = ?2
                     WHERE session_id = ?3 AND item_id = ?4 AND state = 'in_flight'",
                    tables::SESSION_QUEUE
                ),
                params![next_state, now_ms(), session_id, item_id],
            )
            .map_err(|error| SessionError::new(format!("release_session_queue_item: {error}")))?;
        Ok(changed == 1)
    }

    /// Resolve an uncertain outcome only after an explicit human choice.
    pub fn reconcile_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
        retry: bool,
    ) -> Result<bool, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let changed = if retry {
            conn.execute(&format!("UPDATE {} SET state = 'pending', updated_at_ms = ?3 WHERE session_id = ?1 AND item_id = ?2 AND state = 'uncertain'", tables::SESSION_QUEUE), params![session_id, item_id, now_ms()])
        } else {
            conn.execute(&format!("DELETE FROM {} WHERE session_id = ?1 AND item_id = ?2 AND state = 'uncertain'", tables::SESSION_QUEUE), params![session_id, item_id])
        }
            .map_err(|error| SessionError::Storage(format!("reconcile session queue: {error}")))?;
        Ok(changed == 1)
    }

    pub fn list_channel_kanban_cards(
        &self,
        channel_id: &str,
    ) -> Result<Vec<ChannelKanbanCardRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        query_kanban_cards(&conn, channel_id)
    }

    pub fn create_channel_kanban_card(
        &self,
        channel_id: &str,
        title: &str,
        status: Option<&str>,
        assignee_member_id: Option<&str>,
        session_id: Option<&str>,
        blocker_reason: Option<&str>,
    ) -> Result<ChannelKanbanCardRecord, SessionError> {
        let trimmed_title = title.trim();
        if trimmed_title.is_empty() {
            return Err(SessionError::InvalidRequest(
                "kanban card title cannot be empty".into(),
            ));
        }
        let validated_status = validate_kanban_status(status.unwrap_or("backlog"))?;
        let assignee = normalize_opt_str(assignee_member_id);
        let sess = normalize_opt_str(session_id);
        let blocker = normalize_opt_str(blocker_reason);
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let next_pos: i64 = conn
            .query_row(
                &format!(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM {} WHERE channel_id = ?1 AND status = ?2",
                    tables::CHANNEL_KANBAN_CARDS
                ),
                params![channel_id, validated_status],
                |row| row.get(0),
            )
            .map_err(|error| SessionError::new(format!("create_channel_kanban_card pos: {error}")))?;
        let ts = now_ms();
        let record = ChannelKanbanCardRecord {
            card_id: next_kanban_card_id(),
            channel_id: channel_id.to_owned(),
            title: trimmed_title.to_owned(),
            status: validated_status,
            assignee_member_id: assignee,
            session_id: sess,
            blocker_reason: blocker,
            position: next_pos,
            created_at_ms: ts,
            updated_at_ms: ts,
        };
        conn.execute(
            &format!(
                "INSERT INTO {} (
                    card_id, channel_id, title, status, assignee_member_id, session_id, blocker_reason,
                    position, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                tables::CHANNEL_KANBAN_CARDS
            ),
            params![
                record.card_id,
                record.channel_id,
                record.title,
                record.status,
                record.assignee_member_id,
                record.session_id,
                record.blocker_reason,
                record.position,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(|error| SessionError::new(format!("create_channel_kanban_card insert: {error}")))?;
        Ok(record)
    }

    pub fn update_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
        patch: ChannelKanbanCardPatch,
    ) -> Result<Option<ChannelKanbanCardRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let existing: Option<ChannelKanbanCardRecord> = conn
            .query_row(
                &format!(
                    "SELECT card_id, channel_id, title, status, assignee_member_id, session_id, blocker_reason, \
                     position, created_at_ms, updated_at_ms \
                     FROM {} WHERE channel_id = ?1 AND card_id = ?2",
                    tables::CHANNEL_KANBAN_CARDS
                ),
                params![channel_id, card_id],
                row_to_kanban_record,
            )
            .optional()
            .map_err(|error| SessionError::new(format!("update_channel_kanban_card fetch: {error}")))?;
        let Some(mut record) = existing else {
            return Ok(None);
        };
        if let Some(title) = patch.title {
            let trimmed = title.trim();
            if trimmed.is_empty() {
                return Err(SessionError::InvalidRequest(
                    "kanban card title cannot be empty".into(),
                ));
            }
            record.title = trimmed.to_owned();
        }
        if let Some(status) = patch.status {
            record.status = validate_kanban_status(&status)?;
        }
        if let Some(assignee) = patch.assignee_member_id {
            record.assignee_member_id = assignee.and_then(|s| normalize_opt_str(Some(&s)));
        }
        if let Some(session_id) = patch.session_id {
            record.session_id = session_id.and_then(|s| normalize_opt_str(Some(&s)));
        }
        if let Some(blocker) = patch.blocker_reason {
            record.blocker_reason = blocker.and_then(|s| normalize_opt_str(Some(&s)));
        }
        if let Some(pos) = patch.position {
            record.position = pos.max(0);
        }
        record.updated_at_ms = now_ms();
        conn.execute(
            &format!(
                "UPDATE {} SET
                    title = ?1,
                    status = ?2,
                    assignee_member_id = ?3,
                    session_id = ?4,
                    blocker_reason = ?5,
                    position = ?6,
                    updated_at_ms = ?7
                 WHERE channel_id = ?8 AND card_id = ?9",
                tables::CHANNEL_KANBAN_CARDS
            ),
            params![
                record.title,
                record.status,
                record.assignee_member_id,
                record.session_id,
                record.blocker_reason,
                record.position,
                record.updated_at_ms,
                channel_id,
                card_id,
            ],
        )
        .map_err(|error| {
            SessionError::new(format!("update_channel_kanban_card update: {error}"))
        })?;
        Ok(Some(record))
    }

    pub fn delete_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
    ) -> Result<bool, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        let deleted = conn
            .execute(
                &format!(
                    "DELETE FROM {} WHERE channel_id = ?1 AND card_id = ?2",
                    tables::CHANNEL_KANBAN_CARDS
                ),
                params![channel_id, card_id],
            )
            .map_err(|error| SessionError::new(format!("delete_channel_kanban_card: {error}")))?;
        Ok(deleted > 0)
    }
}

fn ensure_queue_item_pending(
    conn: &Connection,
    session_id: &str,
    item_id: &str,
) -> Result<(), SessionError> {
    let state: String = conn
        .query_row(
            &format!(
                "SELECT state FROM {} WHERE session_id = ?1 AND item_id = ?2",
                tables::SESSION_QUEUE
            ),
            params![session_id, item_id],
            |row| row.get(0),
        )
        .map_err(|error| SessionError::new(format!("queue state lookup: {error}")))?;
    if state != "pending" {
        return Err(SessionError::SessionActive {
            session_id: session_id.to_owned(),
            message: format!("queue item {item_id} is {state} and cannot be edited or cancelled"),
            activity: Vec::new(),
        });
    }
    Ok(())
}

fn query_queue_items(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionQueueRecord>, SessionError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT item_id, session_id, text, position, created_at_ms, updated_at_ms, state \
             FROM {} WHERE session_id = ?1 ORDER BY position ASC, created_at_ms ASC, item_id ASC",
            tables::SESSION_QUEUE
        ))
        .map_err(|error| SessionError::new(format!("query_queue_items prepare: {error}")))?;
    let rows = stmt
        .query_map(params![session_id], row_to_queue_record)
        .map_err(|error| SessionError::new(format!("query_queue_items query: {error}")))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| SessionError::new(format!("query_queue_items collect: {error}")))
}

fn row_to_metadata_record(
    row: &rusqlite::Row<'_>,
) -> Result<SessionMetadataRecord, rusqlite::Error> {
    Ok(SessionMetadataRecord {
        session_id: row.get(0)?,
        host_id: row.get(1)?,
        agent_type: row.get(2)?,
        workspace_path: row.get(3)?,
        native_id: row.get(4)?,
        mode: row.get(5)?,
        model: row.get(6)?,
        title: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelKanbanCardRecord {
    pub card_id: String,
    pub channel_id: String,
    pub title: String,
    pub status: String,
    pub assignee_member_id: Option<String>,
    pub session_id: Option<String>,
    pub blocker_reason: Option<String>,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelKanbanCardPatch {
    pub title: Option<String>,
    pub status: Option<String>,
    pub assignee_member_id: Option<Option<String>>,
    pub session_id: Option<Option<String>>,
    pub blocker_reason: Option<Option<String>>,
    pub position: Option<i64>,
}

const KANBAN_STATUSES: [&str; 5] = ["backlog", "in_progress", "blocked", "review", "done"];

fn validate_kanban_status(status: &str) -> Result<String, SessionError> {
    let trimmed = status.trim();
    if KANBAN_STATUSES.contains(&trimmed) {
        Ok(trimmed.to_owned())
    } else {
        Err(SessionError::InvalidRequest(format!(
            "unsupported kanban status: {trimmed} (expected backlog, in_progress, blocked, review, or done)"
        )))
    }
}

fn normalize_opt_str(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn next_kanban_card_id() -> String {
    static NEXT_KANBAN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT_KANBAN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("card-{}-{seq}", now_ms())
}

fn query_kanban_cards(
    conn: &Connection,
    channel_id: &str,
) -> Result<Vec<ChannelKanbanCardRecord>, SessionError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT card_id, channel_id, title, status, assignee_member_id, session_id, blocker_reason, \
             position, created_at_ms, updated_at_ms \
             FROM {} WHERE channel_id = ?1 \
             ORDER BY CASE status \
                 WHEN 'backlog' THEN 0 \
                 WHEN 'in_progress' THEN 1 \
                 WHEN 'blocked' THEN 2 \
                 WHEN 'review' THEN 3 \
                 WHEN 'done' THEN 4 \
                 ELSE 5 END ASC, position ASC, created_at_ms ASC, card_id ASC",
            tables::CHANNEL_KANBAN_CARDS
        ))
        .map_err(|error| SessionError::new(format!("query_kanban_cards prepare: {error}")))?;
    let rows = stmt
        .query_map(params![channel_id], row_to_kanban_record)
        .map_err(|error| SessionError::new(format!("query_kanban_cards query: {error}")))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| SessionError::new(format!("query_kanban_cards collect: {error}")))
}

fn row_to_kanban_record(
    row: &rusqlite::Row<'_>,
) -> Result<ChannelKanbanCardRecord, rusqlite::Error> {
    Ok(ChannelKanbanCardRecord {
        card_id: row.get(0)?,
        channel_id: row.get(1)?,
        title: row.get(2)?,
        status: row.get(3)?,
        assignee_member_id: row.get(4)?,
        session_id: row.get(5)?,
        blocker_reason: row.get(6)?,
        position: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn row_to_queue_record(row: &rusqlite::Row<'_>) -> Result<SessionQueueRecord, rusqlite::Error> {
    Ok(SessionQueueRecord {
        item_id: row.get(0)?,
        session_id: row.get(1)?,
        text: row.get(2)?,
        position: row.get(3)?,
        created_at_ms: row.get(4)?,
        updated_at_ms: row.get(5)?,
        state: row.get(6)?,
    })
}

fn row_to_discovered_record(
    row: &rusqlite::Row<'_>,
) -> Result<DiscoveredSessionRecord, rusqlite::Error> {
    Ok(DiscoveredSessionRecord {
        agent: row.get(0)?,
        machine_id: row.get(1)?,
        native_id: row.get(2)?,
        cwd: row.get(3)?,
        title: row.get(4)?,
        model: row.get(5)?,
        updated_at: row.get(6)?,
        source_path: row.get(7)?,
        size: row.get::<_, i64>(8)?.max(0) as u64,
        mtime: row.get(9)?,
        parse_offset: row.get::<_, i64>(10)?.max(0) as u64,
        tokens_used: row.get::<_, i64>(11)?.max(0) as u64,
        resume_command: row.get(12)?,
        resume_command_known: row.get(13)?,
    })
}

fn row_to_record(row: &rusqlite::Row<'_>) -> Result<LifecycleRecord, rusqlite::Error> {
    Ok(LifecycleRecord {
        session_id: row.get(0)?,
        machine_id: row.get(1)?,
        agent_type: row.get(2)?,
        archived: row.get::<_, i64>(3)? != 0,
        archived_at: row.get(4)?,
        deleted: row.get::<_, i64>(5)? != 0,
        deleted_at: row.get(6)?,
        origin: row.get(7)?,
        provider_ref: row.get(8)?,
        idempotency_key: row.get(9)?,
        request_fingerprint: row.get(10)?,
        response_json: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

pub fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn normalize_agy_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return rfc3339_now();
    }
    if let Some((date, rest)) = trimmed.split_once(' ') {
        let mut formatted = format!("{date}T{rest}");
        if formatted.ends_with("+00:00") {
            formatted.truncate(formatted.len() - "+00:00".len());
            formatted.push('Z');
        }
        return formatted;
    }
    trimmed.to_owned()
}

fn parse_agy_workspace_uri(raw: &str) -> String {
    let Ok(uris) = serde_json::from_str::<Vec<String>>(raw) else {
        return String::new();
    };
    uris.into_iter()
        .map(|entry| entry.trim().to_owned())
        .find(|entry| !entry.is_empty())
        .map(|uri| {
            uri.strip_prefix("file://localhost")
                .or_else(|| uri.strip_prefix("file://"))
                .unwrap_or(&uri)
                .to_owned()
        })
        .unwrap_or_default()
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let first_line = raw.lines().next().unwrap_or(raw).trim();
    if first_line.chars().count() <= max_chars {
        return first_line.to_owned();
    }
    let truncated: String = first_line
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    format!("{truncated}…")
}

/// Reads active top-level Antigravity (`agy`) conversations from a SQLite
/// `conversation_summaries.db` store without mutating it.
pub fn read_agy_conversation_summaries(
    db_path: &Path,
    machine_id: &str,
) -> Result<Vec<DiscoveredSessionRecord>, SessionError> {
    if !db_path.is_file() {
        return Ok(Vec::new());
    }
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).map_err(|error| {
        SessionError::new(format!(
            "open agy conversation_summaries db {}: {error}",
            db_path.display()
        ))
    })?;
    let mut stmt = conn
        .prepare(
            "SELECT conversation_id, title, preview, step_count, last_modified_time, workspace_uris \
             FROM conversation_summaries \
             WHERE COALESCE(killed, 0) = 0 AND COALESCE(nesting_depth, 0) = 0 \
             ORDER BY last_modified_time DESC \
             LIMIT 500",
        )
        .map_err(|error| {
            SessionError::new(format!(
                "query agy conversation_summaries db {}: {error}",
                db_path.display()
            ))
        })?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3).unwrap_or(0),
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(|error| {
            SessionError::new(format!(
                "iterate agy conversation_summaries db {}: {error}",
                db_path.display()
            ))
        })?;

    let mut records = Vec::new();
    for item in rows {
        let (conv_id_raw, title_raw, preview_raw, step_count, modified_raw, workspace_uris_raw) =
            item.map_err(|error| {
                SessionError::new(format!("decode agy conversation_summaries row: {error}"))
            })?;
        let native_id = conv_id_raw.trim().to_owned();
        if native_id.is_empty() {
            continue;
        }
        let updated_at = normalize_agy_timestamp(&modified_raw);
        let mtime = OffsetDateTime::parse(&updated_at, &Rfc3339)
            .map(|dt| dt.unix_timestamp())
            .unwrap_or(0);
        let title = {
            let trimmed_title = title_raw.trim();
            if !trimmed_title.is_empty() {
                truncate_single_line(trimmed_title, 100)
            } else {
                let preview = truncate_single_line(&preview_raw, 80);
                if !preview.is_empty() {
                    preview
                } else {
                    let short: String = native_id.chars().take(8).collect();
                    format!("agy · {short}")
                }
            }
        };
        let cwd = parse_agy_workspace_uri(&workspace_uris_raw);
        let steps = step_count.max(0) as u64;
        records.push(DiscoveredSessionRecord {
            agent: "agy".to_owned(),
            machine_id: machine_id.to_owned(),
            native_id: native_id.clone(),
            cwd,
            title,
            model: None,
            updated_at,
            source_path: format!("{}#{native_id}", db_path.display()),
            size: steps,
            mtime,
            parse_offset: steps,
            tokens_used: 0,
            resume_command: None,
            resume_command_known: false,
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history_identity(agent: &str, machine: &str, native: &str) -> DiscoveredSessionRecord {
        DiscoveredSessionRecord {
            agent: agent.into(),
            machine_id: machine.into(),
            native_id: native.into(),
            cwd: "/repo".into(),
            title: "History".into(),
            model: None,
            updated_at: "2026-11-21T00:00:00Z".into(),
            source_path: "/history".into(),
            size: 1,
            mtime: 1,
            parse_offset: 1,
            tokens_used: 0,
            resume_command: None,
            resume_command_known: false,
        }
    }

    #[test]
    fn historical_resume_qualified_reference_wins_over_a_conflicting_native_alias() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let correct = history_identity("codex", "owner", "native");
        let conflicting = history_identity("claude", "other", "discovered:codex:owner:native");
        store.upsert_discovered_session(&correct).unwrap();
        store.upsert_discovered_session(&conflicting).unwrap();
        assert_eq!(
            store
                .resolve_discovered_session("discovered:codex:owner:native")
                .unwrap(),
            Some(correct)
        );
        assert!(
            store
                .resolve_discovered_session("missing")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn historical_resume_raw_reference_requires_one_provider_and_machine_identity() {
        let store = LifecycleStore::open_in_memory().unwrap();
        for (agent, machine) in [("codex", "one"), ("codex", "two"), ("claude", "one")] {
            store
                .upsert_discovered_session(&history_identity(agent, machine, "shared"))
                .unwrap();
        }
        assert!(matches!(
            store.resolve_discovered_session("shared"),
            Err(SessionError::InvalidRequest(_))
        ));
        let exact = store
            .resolve_discovered_session("discovered:codex:two:shared")
            .unwrap()
            .unwrap();
        assert_eq!(exact.agent, "codex");
        assert_eq!(exact.machine_id, "two");
    }

    #[test]
    fn historical_resume_deleted_discovery_is_not_resolved() {
        let store = LifecycleStore::open_in_memory().unwrap();
        store
            .upsert_discovered_session(&history_identity("codex", "owner", "native"))
            .unwrap();
        store
            .mark_deleted(
                "discovered:codex:owner:native",
                "owner",
                "codex",
                None,
                None,
                None,
            )
            .unwrap();
        assert!(
            store
                .resolve_discovered_session("native")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .resolve_discovered_session("discovered:codex:owner:native")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn historical_resume_explicit_no_resume_is_read_only_but_legacy_unknown_is_not() {
        let mut record = history_identity("codex", "owner", "native");
        assert!(!record.is_read_only_history());
        record.resume_command_known = true;
        assert!(record.is_read_only_history());
        record.resume_command = Some("  ".into());
        assert!(record.is_read_only_history());
        record.resume_command = Some("codex resume native".into());
        assert!(!record.is_read_only_history());
    }

    #[test]
    fn legacy_discovery_metadata_upgrade_preserves_identity_and_unsupported_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE discovered_sessions (agent TEXT NOT NULL,machine_id TEXT NOT NULL,native_id TEXT NOT NULL,cwd TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,model TEXT,updated_at TEXT NOT NULL,source_path TEXT NOT NULL,size INTEGER NOT NULL DEFAULT 0,mtime INTEGER NOT NULL DEFAULT 0,parse_offset INTEGER NOT NULL DEFAULT 0,tokens_used INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(agent,machine_id,native_id)); INSERT INTO discovered_sessions(agent,machine_id,native_id,title,updated_at,source_path) VALUES ('cursor-acp','local','native','Preserved','2026-11-18T12:00:00Z','/native.db');").unwrap();
        drop(db);
        let store = LifecycleStore::open_path(&path).unwrap();
        let mut row = store
            .get_discovered_session("cursor-acp", "local", "native")
            .unwrap()
            .unwrap();
        assert!(!row.resume_command_known);
        assert!(row.resume_command.is_none());
        row.resume_command_known = true;
        store.upsert_discovered_session(&row).unwrap();
        drop(store);
        let reopened = LifecycleStore::open_path(&path).unwrap();
        assert_eq!(
            reopened
                .get_discovered_session("cursor-acp", "local", "native")
                .unwrap(),
            Some(row)
        );
        reopened
            .mark_deleted(
                "discovered:cursor-acp:local:native",
                "local",
                "cursor-acp",
                None,
                None,
                None,
            )
            .unwrap();
        assert!(
            reopened
                .list_discovered_sessions(Some("local"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn legacy_kanban_migrates_to_channel_without_losing_card() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY,name TEXT NOT NULL,applied_at TEXT NOT NULL);INSERT INTO schema_migrations VALUES (2,'legacy','before');CREATE TABLE thread_kanban_cards (card_id TEXT PRIMARY KEY,thread_id TEXT NOT NULL,title TEXT NOT NULL,status TEXT NOT NULL,assignee_member_id TEXT,session_id TEXT,blocker_reason TEXT,position INTEGER NOT NULL,created_at_ms INTEGER NOT NULL,updated_at_ms INTEGER NOT NULL);INSERT INTO thread_kanban_cards VALUES ('card-id','channel-uuid','Retained','blocked','agent','native-session','approval',2,10,20);").unwrap();
        drop(db);
        for _ in 0..2 {
            let store = LifecycleStore::open_path(&path).unwrap();
            let cards = store.list_channel_kanban_cards("channel-uuid").unwrap();
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].card_id, "card-id");
            assert_eq!(cards[0].session_id.as_deref(), Some("native-session"));
            let db = Connection::open(&path).unwrap();
            assert_eq!(db.query_row("SELECT channel_id||'|'||blocker_reason||'|'||position||'|'||created_at_ms||'|'||updated_at_ms FROM channel_kanban_cards",[],|r|r.get::<_,String>(0)).unwrap(),"channel-uuid|approval|2|10|20");
            assert_eq!(db.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='thread_kanban_cards'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        }
    }

    #[test]
    fn kanban_identity_migration_uses_frozen_map_once_and_rejects_ambiguity() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let card = store
            .create_channel_kanban_card("Old title", "Retained", None, None, None, None)
            .unwrap();
        assert_eq!(
            store
                .migrate_channel_kanban_ids(&[("Old title".into(), "stable-uuid".into())])
                .unwrap(),
            1
        );
        let cards = store.list_channel_kanban_cards("stable-uuid").unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].card_id, card.card_id);
        assert_eq!(
            store
                .migrate_channel_kanban_ids(&[("stable-uuid".into(), "different-uuid".into())])
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .list_channel_kanban_cards("stable-uuid")
                .unwrap()
                .len(),
            1
        );
        let store = LifecycleStore::open_in_memory().unwrap();
        store
            .create_channel_kanban_card("one", "Ambiguous", None, None, None, None)
            .unwrap();
        assert!(
            store
                .migrate_channel_kanban_ids(&[
                    ("Old title".into(), "one".into()),
                    ("one".into(), "two".into())
                ])
                .is_err()
        );
        assert_eq!(store.list_channel_kanban_cards("one").unwrap().len(), 1);
    }
    use pharos_protocol::session_lifecycle::{LIFECYCLE_VERSION, SessionLifecycleAction};

    #[test]
    fn lifecycle_store_persists_archive_restore_tombstone_and_idempotency() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let resp = SessionLifecycleResponse {
            payload_version: LIFECYCLE_VERSION,
            session_id: "s1".into(),
            action: SessionLifecycleAction::Archive,
            applied: true,
            archived: true,
            deleted: false,
            archived_session_ids: None,
            activity: None,
        };
        store
            .upsert_archived(
                "s1",
                "mini",
                "codex",
                true,
                Some("2026-11-14T10:00:00Z"),
                Some("idem-1"),
                Some("archive:false"),
                Some(&resp),
            )
            .unwrap();
        assert_eq!(store.list_archived_ids().unwrap(), vec!["s1"]);
        assert!(matches!(
            store
                .check_idempotency("s1", "idem-1", "archive:false")
                .unwrap(),
            IdempotencyMatch::Replay(r) if !r.applied && r.archived
        ));
        assert_eq!(
            store
                .check_idempotency("s1", "idem-1", "archive:true")
                .unwrap(),
            IdempotencyMatch::Conflict
        );

        store
            .upsert_archived("s1", "mini", "codex", false, None, None, None, None)
            .unwrap();
        assert!(store.list_archived_ids().unwrap().is_empty());

        store
            .mark_deleted("s1", "mini", "codex", None, None, None)
            .unwrap();
        assert!(store.is_deleted("s1").unwrap());
        store.clear_tombstone("s1").unwrap();
        assert!(!store.is_deleted("s1").unwrap());
    }

    #[test]
    fn session_metadata_and_queue_persist_and_reorder() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let meta = SessionMetadataRecord {
            session_id: "sess-1".into(),
            host_id: "mini".into(),
            agent_type: "claude".into(),
            workspace_path: "/tmp/ws".into(),
            native_id: Some("claude-n-1".into()),
            mode: Some("yolo".into()),
            model: Some("sonnet".into()),
            title: "Claude session".into(),
            created_at_ms: 1000,
            updated_at_ms: 1000,
        };
        store.upsert_session_metadata(&meta).unwrap();
        assert_eq!(store.get_session_metadata("sess-1").unwrap(), Some(meta));
        store
            .update_session_native_id("sess-1", "claude-n-2")
            .unwrap();
        assert_eq!(
            store
                .get_session_metadata("sess-1")
                .unwrap()
                .unwrap()
                .native_id
                .as_deref(),
            Some("claude-n-2")
        );

        let a = store.enqueue_session_prompt("sess-1", "first").unwrap();
        let b = store.enqueue_session_prompt("sess-1", "second").unwrap();
        let c = store.enqueue_session_prompt("sess-1", "third").unwrap();
        let listed = store.list_session_queue("sess-1").unwrap();
        assert_eq!(
            listed.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );

        // Move third up twice -> now first
        let _ = store
            .update_session_queue_item("sess-1", &c.item_id, None, Some("moveUp"))
            .unwrap()
            .unwrap();
        let moved = store
            .update_session_queue_item("sess-1", &c.item_id, Some("third edited"), Some("moveUp"))
            .unwrap()
            .unwrap();
        assert_eq!(
            moved.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["third edited", "first", "second"]
        );

        // Move first down -> becomes second
        let moved_down = store
            .update_session_queue_item("sess-1", &a.item_id, None, Some("moveDown"))
            .unwrap()
            .unwrap();
        assert_eq!(
            moved_down
                .iter()
                .map(|i| i.item_id.as_str())
                .collect::<Vec<_>>(),
            vec![c.item_id.as_str(), b.item_id.as_str(), a.item_id.as_str()]
        );

        let popped = store
            .pop_next_session_queue_item("sess-1")
            .unwrap()
            .unwrap();
        assert_eq!(popped.item_id, c.item_id);
        assert!(
            store
                .delete_session_queue_item("sess-1", &b.item_id)
                .unwrap()
        );
        let rem = store.list_session_queue("sess-1").unwrap();
        assert_eq!(rem.len(), 1);
        assert_eq!(rem[0].item_id, a.item_id);
        assert_eq!(rem[0].position, 0);
    }

    #[test]
    fn channel_kanban_cards_persist_update_and_delete() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let card = store
            .create_channel_kanban_card(
                "thr-1",
                "Implement hooks",
                Some("in_progress"),
                Some("codex"),
                Some("sess-1"),
                None,
            )
            .unwrap();
        assert_eq!(card.status, "in_progress");
        assert_eq!(card.assignee_member_id.as_deref(), Some("codex"));

        let err = store
            .create_channel_kanban_card("thr-1", "Bad status", Some("unknown"), None, None, None)
            .unwrap_err();
        assert!(matches!(err, SessionError::InvalidRequest(_)));

        let updated = store
            .update_channel_kanban_card(
                "thr-1",
                &card.card_id,
                ChannelKanbanCardPatch {
                    status: Some("blocked".into()),
                    blocker_reason: Some(Some("Needs API key".into())),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.status, "blocked");
        assert_eq!(updated.blocker_reason.as_deref(), Some("Needs API key"));

        let list = store.list_channel_kanban_cards("thr-1").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].card_id, card.card_id);

        assert!(
            store
                .delete_channel_kanban_card("thr-1", &card.card_id)
                .unwrap()
        );
        assert!(store.list_channel_kanban_cards("thr-1").unwrap().is_empty());
    }

    #[test]
    fn read_agy_conversation_summaries_filters_and_extracts_rows() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("conversation_summaries.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                title TEXT NOT NULL DEFAULT '',
                preview TEXT NOT NULL DEFAULT '',
                step_count INTEGER NOT NULL DEFAULT 0,
                last_modified_time DATETIME NOT NULL,
                workspace_uris TEXT NOT NULL,
                nesting_depth INTEGER NOT NULL DEFAULT 0,
                killed NUMERIC NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, nesting_depth, killed)
             VALUES ('conv-1', '', 'First line preview\nSecond line', 7, '2026-11-15 09:15:11.579143+00:00', '[\"file:///tmp/ws\"]', 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, nesting_depth, killed)
             VALUES ('sub-1', 'Subagent', '', 2, '2026-11-15 09:16:00+00:00', '[]', 1, 0)",
            [],
        )
        .unwrap();
        drop(conn);

        let rows = read_agy_conversation_summaries(&db_path, "local").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].native_id, "conv-1");
        assert_eq!(rows[0].title, "First line preview");
        assert_eq!(rows[0].cwd, "/tmp/ws");
        assert_eq!(rows[0].updated_at, "2026-11-15T09:15:11.579143Z");
    }

    #[test]
    fn session_queue_two_phase_claim_ack_release_and_startup_recovery() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("lifecycle.db");
        let store = LifecycleStore::open_path(&db_path).unwrap();

        let item1 = store
            .enqueue_session_prompt("sess-q", "first prompt")
            .unwrap();
        let item2 = store
            .enqueue_session_prompt("sess-q", "second prompt")
            .unwrap();

        // Claim first item -> becomes in_flight; concurrent claim MUST block while in_flight.
        let claimed = store
            .claim_next_session_queue_item("sess-q")
            .unwrap()
            .unwrap();
        assert_eq!(claimed.item_id, item1.item_id);
        assert_eq!(
            store.list_session_queue("sess-q").unwrap()[0].state,
            "in_flight"
        );
        assert!(
            store
                .delete_session_queue_item("sess-q", &item1.item_id)
                .is_err()
        );
        assert!(
            store
                .update_session_queue_item("sess-q", &item1.item_id, Some("rewrite"), None)
                .is_err()
        );
        assert!(
            store
                .update_session_queue_item("sess-q", &item2.item_id, None, Some("moveUp"))
                .is_err()
        );
        assert!(
            store
                .claim_next_session_queue_item("sess-q")
                .unwrap()
                .is_none()
        );

        assert!(
            store
                .release_session_queue_item("sess-q", &item1.item_id, false)
                .unwrap()
        );
        let reclaimed = store
            .claim_next_session_queue_item("sess-q")
            .unwrap()
            .unwrap();
        assert_eq!(reclaimed.item_id, item1.item_id);
        drop(store);

        // Simulate crash/restart -> in_flight item1 becomes uncertain and blocks item2 until reconciled.
        let reopened = LifecycleStore::open_path(&db_path).unwrap();
        assert_eq!(
            reopened.list_session_queue("sess-q").unwrap()[0].state,
            "uncertain"
        );
        assert!(
            reopened
                .delete_session_queue_item("sess-q", &item1.item_id)
                .is_err()
        );
        assert!(
            reopened
                .claim_next_session_queue_item("sess-q")
                .unwrap()
                .is_none()
        );

        // Reconciling/acking uncertain item1 unblocks item2.
        assert!(
            reopened
                .ack_session_queue_item("sess-q", &item1.item_id)
                .unwrap()
        );
        let claimed2 = reopened
            .claim_next_session_queue_item("sess-q")
            .unwrap()
            .unwrap();
        assert_eq!(claimed2.item_id, item2.item_id);
        assert!(
            reopened
                .ack_session_queue_item("sess-q", &item2.item_id)
                .unwrap()
        );
        assert!(reopened.list_session_queue("sess-q").unwrap().is_empty());
    }

    #[test]
    fn queue_reconciliation_requires_uncertain_state_and_explicit_choice() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let item = store.enqueue_session_prompt("s", "do once").unwrap();
        assert!(
            !store
                .reconcile_session_queue_item("s", &item.item_id, true)
                .unwrap()
        );
        store.claim_next_session_queue_item("s").unwrap().unwrap();
        assert!(
            !store
                .reconcile_session_queue_item("s", &item.item_id, false)
                .unwrap()
        );
        store
            .release_session_queue_item("s", &item.item_id, true)
            .unwrap();
        assert!(
            store
                .reconcile_session_queue_item("s", &item.item_id, true)
                .unwrap()
        );
        assert_eq!(store.list_session_queue("s").unwrap()[0].state, "pending");
        store.claim_next_session_queue_item("s").unwrap().unwrap();
        store
            .release_session_queue_item("s", &item.item_id, true)
            .unwrap();
        assert!(
            store
                .reconcile_session_queue_item("s", &item.item_id, false)
                .unwrap()
        );
        assert!(store.list_session_queue("s").unwrap().is_empty());
    }
}
