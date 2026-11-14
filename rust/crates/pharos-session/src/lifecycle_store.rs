//! Durable SQLite bookkeeping for session lifecycle (archive / restore / delete
//! tombstones & idempotency, schema v2, P13).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pharos_protocol::session_lifecycle::SessionLifecycleResponse;
use pharos_store_schema::{MIGRATIONS, MIGRATIONS_TABLE, PHASE0_DDL, paths, tables};
use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::SessionError;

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
        let conn = self
            .conn
            .lock()
            .map_err(|_| SessionError::new("lifecycle db lock poisoned"))?;
        conn.execute(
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
                    source_path, size, mtime, parse_offset, tokens_used
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(agent, machine_id, native_id) DO UPDATE SET
                    cwd = excluded.cwd,
                    title = excluded.title,
                    model = excluded.model,
                    updated_at = excluded.updated_at,
                    source_path = excluded.source_path,
                    size = excluded.size,
                    mtime = excluded.mtime,
                    parse_offset = excluded.parse_offset,
                    tokens_used = excluded.tokens_used",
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
                 source_path, size, mtime, parse_offset, tokens_used \
                 FROM {} WHERE agent = ?1 AND machine_id = ?2 AND native_id = ?3",
                tables::DISCOVERED_SESSIONS
            ),
            params![agent, machine_id, native_id],
            row_to_discovered_record,
        )
        .optional()
        .map_err(|error| SessionError::new(format!("lifecycle get_discovered_session: {error}")))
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
             d.source_path, d.size, d.mtime, d.parse_offset, d.tokens_used \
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
