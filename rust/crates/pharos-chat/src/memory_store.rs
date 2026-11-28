//! Channel memory store: DB-backed metadata & revocation + blob-backed bodies.
//!
//! Design: ADR-0005 (revision, items 7-8) and ADR-0014 item 7.

use crate::blob_store::{BlobId, BlobScope, BlobStore};
use crate::error::ChatError;
use crate::files_store::{
    DEFAULT_RETENTION_MS, blob_has_active_refs, ensure_files_memory_schema, validate_actor_kind,
    validate_id,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMemoryRecord {
    pub tenant_id: String,
    pub channel_id: String,
    pub memory_id: String,
    pub version: i64,
    pub scope: String,
    pub source_message_ids: Vec<String>,
    pub source_file_ids: Vec<String>,
    pub author_kind: String,
    pub author_id: String,
    pub blob_id: String,
    pub inline_summary: String,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateMemoryRequest {
    pub tenant_id: String,
    pub channel_id: String,
    pub memory_id: Option<String>,
    pub scope: String,
    pub source_message_ids: Vec<String>,
    pub source_file_ids: Vec<String>,
    pub author_kind: String,
    pub author_id: String,
    pub inline_summary: String,
    pub body: String,
    pub expires_at: Option<i64>,
    pub now_ms: i64,
}

pub struct ChannelMemoryStore {
    retention_ms: i64,
}

impl Default for ChannelMemoryStore {
    fn default() -> Self {
        Self::new(DEFAULT_RETENTION_MS)
    }
}

impl ChannelMemoryStore {
    pub fn new(retention_ms: i64) -> Self {
        Self { retention_ms }
    }

    pub fn create_memory(
        &self,
        conn: &mut Connection,
        blob_store: &dyn BlobStore,
        req: CreateMemoryRequest,
    ) -> Result<ChannelMemoryRecord, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(&req.tenant_id, "tenant_id")?;
        validate_id(&req.channel_id, "channel_id")?;
        validate_id(&req.scope, "scope")?;
        validate_actor_kind(&req.author_kind)?;
        validate_id(&req.author_id, "author_id")?;
        if let Some(ref mid) = req.memory_id {
            validate_id(mid, "memory_id")?;
        }
        if req.inline_summary.trim().is_empty() || req.inline_summary.len() > 4096 {
            return Err(ChatError::InvalidRequest("invalid inline summary".into()));
        }
        if req.body.trim().is_empty() {
            return Err(ChatError::InvalidRequest("empty memory body".into()));
        }
        let source_msgs_json = serde_json::to_string(&req.source_message_ids)?;
        let source_files_json = serde_json::to_string(&req.source_file_ids)?;

        // Write immutable body to blob store BEFORE opening the DB write transaction.
        let blob_scope = BlobScope::new(&req.tenant_id, &req.channel_id)
            .map_err(|e| ChatError::Store(format!("blob scope: {e}")))?;
        let blob_ref = blob_store
            .put(&blob_scope, req.body.as_bytes())
            .map_err(|e| ChatError::Store(format!("blob put: {e}")))?;
        let blob_id = blob_ref.id.as_str().to_owned();

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (memory_id, version) = match req.memory_id {
            Some(mid) => {
                let max_v: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM channel_memories
                     WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3",
                    params![req.tenant_id, req.channel_id, mid],
                    |r| r.get(0),
                )?;
                (mid, max_v + 1)
            }
            None => (Uuid::new_v4().to_string(), 1),
        };

        tx.execute(
            "INSERT INTO channel_memories (
                tenant_id, channel_id, memory_id, version, scope,
                source_message_ids_json, source_file_ids_json,
                author_kind, author_id, blob_id, inline_summary,
                expires_at, revoked_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13)",
            params![
                req.tenant_id,
                req.channel_id,
                memory_id,
                version,
                req.scope,
                source_msgs_json,
                source_files_json,
                req.author_kind,
                req.author_id,
                blob_id,
                req.inline_summary,
                req.expires_at,
                req.now_ms
            ],
        )?;
        tx.commit()?;

        Ok(ChannelMemoryRecord {
            tenant_id: req.tenant_id,
            channel_id: req.channel_id,
            memory_id,
            version,
            scope: req.scope,
            source_message_ids: req.source_message_ids,
            source_file_ids: req.source_file_ids,
            author_kind: req.author_kind,
            author_id: req.author_id,
            blob_id,
            inline_summary: req.inline_summary,
            expires_at: req.expires_at,
            revoked_at: None,
            created_at: req.now_ms,
            body: Some(req.body),
        })
    }

    pub fn list_memories(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ChannelMemoryRecord>, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let mut stmt = conn.prepare(
            "SELECT m.tenant_id, m.channel_id, m.memory_id, m.version, m.scope,
                    m.source_message_ids_json, m.source_file_ids_json,
                    m.author_kind, m.author_id, m.blob_id, m.inline_summary,
                    m.expires_at, m.revoked_at, m.created_at
             FROM channel_memories m
             WHERE m.tenant_id = ?1 AND m.channel_id = ?2
               AND m.revoked_at IS NULL
               AND (m.expires_at IS NULL OR m.expires_at > ?3)
               AND m.version = (
                   SELECT MAX(m2.version) FROM channel_memories m2
                   WHERE m2.tenant_id = m.tenant_id AND m2.channel_id = m.channel_id
                     AND m2.memory_id = m.memory_id AND m2.revoked_at IS NULL
                     AND (m2.expires_at IS NULL OR m2.expires_at > ?3)
               )
             ORDER BY m.created_at ASC, m.memory_id ASC",
        )?;
        let rows = stmt.query_map(params![tenant_id, channel_id, now_ms], row_to_memory_record)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(ChatError::from)
    }

    pub fn get_memory(
        &self,
        conn: &Connection,
        blob_store: &dyn BlobStore,
        tenant_id: &str,
        channel_id: &str,
        memory_id: &str,
        version: Option<i64>,
        now_ms: i64,
    ) -> Result<ChannelMemoryRecord, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(memory_id, "memory_id")?;
        let mut record = match version {
            Some(v) => conn
                .query_row(
                    "SELECT tenant_id, channel_id, memory_id, version, scope,
                            source_message_ids_json, source_file_ids_json,
                            author_kind, author_id, blob_id, inline_summary,
                            expires_at, revoked_at, created_at
                     FROM channel_memories
                     WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3 AND version = ?4
                       AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?5)",
                    params![tenant_id, channel_id, memory_id, v, now_ms],
                    row_to_memory_record,
                )
                .optional()?,
            None => conn
                .query_row(
                    "SELECT tenant_id, channel_id, memory_id, version, scope,
                            source_message_ids_json, source_file_ids_json,
                            author_kind, author_id, blob_id, inline_summary,
                            expires_at, revoked_at, created_at
                     FROM channel_memories
                     WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3
                       AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?4)
                     ORDER BY version DESC LIMIT 1",
                    params![tenant_id, channel_id, memory_id, now_ms],
                    row_to_memory_record,
                )
                .optional()?,
        }
        .ok_or_else(|| ChatError::NotFound("memory".into()))?;

        let blob_scope = BlobScope::new(tenant_id, channel_id)
            .map_err(|e| ChatError::Store(format!("blob scope: {e}")))?;
        let blob_id = BlobId::parse(&record.blob_id)
            .map_err(|e| ChatError::Store(format!("blob id: {e}")))?;
        let bytes = blob_store
            .get(&blob_scope, &blob_id)
            .map_err(|e| ChatError::Store(format!("blob get: {e}")))?;
        let body = String::from_utf8(bytes)
            .map_err(|_| ChatError::Store("memory body is not valid UTF-8".into()))?;
        record.body = Some(body);
        Ok(record)
    }

    pub fn revoke_memory(
        &self,
        conn: &mut Connection,
        tenant_id: &str,
        channel_id: &str,
        memory_id: &str,
        now_ms: i64,
    ) -> Result<usize, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(memory_id, "memory_id")?;
        let retention_until = now_ms.saturating_add(self.retention_ms);

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let blob_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT blob_id FROM channel_memories
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3",
            )?;
            let rows = stmt
                .query_map(params![tenant_id, channel_id, memory_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        if blob_ids.is_empty() {
            return Err(ChatError::NotFound("memory".into()));
        }
        let updated = tx.execute(
            "UPDATE channel_memories
             SET revoked_at = COALESCE(revoked_at, ?4)
             WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3 AND revoked_at IS NULL",
            params![tenant_id, channel_id, memory_id, now_ms],
        )?;
        enqueue_unreferenced_blobs(
            &tx,
            tenant_id,
            channel_id,
            &blob_ids,
            now_ms,
            retention_until,
        )?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn revoke_memories_for_file(
        &self,
        conn: &mut Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
    ) -> Result<usize, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let retention_until = now_ms.saturating_add(self.retention_ms);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count = revoke_memories_for_file_in_tx(
            &tx,
            tenant_id,
            channel_id,
            file_id,
            now_ms,
            retention_until,
        )?;
        tx.commit()?;
        Ok(count)
    }
}

pub(crate) fn revoke_memories_for_file_in_tx(
    conn: &Connection,
    tenant_id: &str,
    channel_id: &str,
    file_id: &str,
    now_ms: i64,
    retention_until: i64,
) -> Result<usize, ChatError> {
    let candidates: Vec<(String, i64, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT memory_id, version, source_file_ids_json, blob_id
             FROM channel_memories
             WHERE tenant_id = ?1 AND channel_id = ?2 AND revoked_at IS NULL",
        )?;
        let rows = stmt
            .query_map(params![tenant_id, channel_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };

    let mut revoked = 0usize;
    let mut blobs_to_check = Vec::new();
    for (memory_id, version, files_json, blob_id) in candidates {
        let file_ids: Vec<String> = serde_json::from_str(&files_json).unwrap_or_default();
        if file_ids.iter().any(|id| id == file_id) {
            revoked += conn.execute(
                "UPDATE channel_memories
                 SET revoked_at = ?5
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND memory_id = ?3 AND version = ?4 AND revoked_at IS NULL",
                params![tenant_id, channel_id, memory_id, version, now_ms],
            )?;
            blobs_to_check.push(blob_id);
        }
    }
    enqueue_unreferenced_blobs(
        conn,
        tenant_id,
        channel_id,
        &blobs_to_check,
        now_ms,
        retention_until,
    )?;
    Ok(revoked)
}

fn enqueue_unreferenced_blobs(
    conn: &Connection,
    tenant_id: &str,
    channel_id: &str,
    blob_ids: &[String],
    now_ms: i64,
    retention_until: i64,
) -> Result<(), ChatError> {
    let unique: BTreeSet<&str> = blob_ids.iter().map(String::as_str).collect();
    for blob_id in unique {
        if !blob_has_active_refs(conn, tenant_id, channel_id, blob_id)? {
            conn.execute(
                "INSERT INTO deleted_blob_gc (tenant_id, channel_id, blob_id, retention_until, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(tenant_id, channel_id, blob_id) DO UPDATE SET
                    retention_until = MAX(deleted_blob_gc.retention_until, excluded.retention_until)",
                params![tenant_id, channel_id, blob_id, retention_until, now_ms],
            )?;
        }
    }
    Ok(())
}

fn row_to_memory_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelMemoryRecord> {
    let src_msgs_raw: String = row.get(5)?;
    let src_files_raw: String = row.get(6)?;
    let source_message_ids: Vec<String> = serde_json::from_str(&src_msgs_raw).unwrap_or_default();
    let source_file_ids: Vec<String> = serde_json::from_str(&src_files_raw).unwrap_or_default();
    Ok(ChannelMemoryRecord {
        tenant_id: row.get(0)?,
        channel_id: row.get(1)?,
        memory_id: row.get(2)?,
        version: row.get(3)?,
        scope: row.get(4)?,
        source_message_ids,
        source_file_ids,
        author_kind: row.get(7)?,
        author_id: row.get(8)?,
        blob_id: row.get(9)?,
        inline_summary: row.get(10)?,
        expires_at: row.get(11)?,
        revoked_at: row.get(12)?,
        created_at: row.get(13)?,
        body: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_store::LocalDirBlobStore;

    #[test]
    fn memory_crud_expiry_and_revocation_hydrate_from_blob_store() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = LocalDirBlobStore::open(dir.path().join("blobs")).unwrap();
        let mut conn = Connection::open_in_memory().unwrap();
        let store = ChannelMemoryStore::new(1000);

        let v1 = store
            .create_memory(
                &mut conn,
                &blobs,
                CreateMemoryRequest {
                    tenant_id: "t1".into(),
                    channel_id: "c1".into(),
                    memory_id: None,
                    scope: "channel".into(),
                    source_message_ids: vec!["m1".into()],
                    source_file_ids: vec!["f1".into()],
                    author_kind: "agent".into(),
                    author_id: "sa-1".into(),
                    inline_summary: "Initial conclusion".into(),
                    body: "Detailed markdown body v1".into(),
                    expires_at: Some(5000),
                    now_ms: 1000,
                },
            )
            .unwrap();
        assert_eq!(v1.version, 1);

        let v2 = store
            .create_memory(
                &mut conn,
                &blobs,
                CreateMemoryRequest {
                    tenant_id: "t1".into(),
                    channel_id: "c1".into(),
                    memory_id: Some(v1.memory_id.clone()),
                    scope: "channel".into(),
                    source_message_ids: vec!["m1".into(), "m2".into()],
                    source_file_ids: vec!["f1".into()],
                    author_kind: "agent".into(),
                    author_id: "sa-1".into(),
                    inline_summary: "Updated conclusion".into(),
                    body: "Detailed markdown body v2".into(),
                    expires_at: Some(5000),
                    now_ms: 1100,
                },
            )
            .unwrap();
        assert_eq!(v2.version, 2);

        let listed = store.list_memories(&conn, "t1", "c1", 2000).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].version, 2);
        assert!(listed[0].body.is_none());

        let got = store
            .get_memory(&conn, &blobs, "t1", "c1", &v1.memory_id, None, 2000)
            .unwrap();
        assert_eq!(got.body.as_deref(), Some("Detailed markdown body v2"));

        // Expired at 5000.
        assert!(store.list_memories(&conn, "t1", "c1", 5000).unwrap().is_empty());
        assert!(
            store
                .get_memory(&conn, &blobs, "t1", "c1", &v1.memory_id, None, 5000)
                .is_err()
        );

        // Explicit revocation.
        let revoked = store
            .revoke_memory(&mut conn, "t1", "c1", &v1.memory_id, 2500)
            .unwrap();
        assert_eq!(revoked, 2);
        assert!(store.list_memories(&conn, "t1", "c1", 2600).unwrap().is_empty());
    }
}
