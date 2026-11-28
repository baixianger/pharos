//! Non-guest Channel files: metadata, versioning, `@`-mention grants,
//! short-lived HMAC-SHA256 signed download URLs, soft delete, and orphan blob GC.
//!
//! Design: ADR-0014 & ADR-0005 (revision, items 6-8).
//! Deferred guest flows (ADR-0010/0011, untrusted guest confirmation) are
//! intentionally excluded here.

use crate::blob_store::{BlobId, BlobScope, BlobStore};
use crate::error::ChatError;
use crate::s3_blob_store::{base64url_decode, base64url_encode, constant_time_eq, hmac_sha256};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use uuid::Uuid;

pub const DEFAULT_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_TENANT_QUOTA_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_TENANT_MAX_FILES: u64 = 10_000;
pub const DEFAULT_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
pub const DEFAULT_SIGNED_URL_TTL_MS: i64 = 300 * 1000;

/// Idempotently creates the Channel files, grants, memories, and orphan GC
/// tables on an existing SQLite connection without mutating `PRAGMA user_version`.
pub fn ensure_files_memory_schema(conn: &Connection) -> Result<(), ChatError> {
    conn.execute_batch(pharos_store_schema::FILES_MEMORY_DDL)?;
    Ok(())
}

#[derive(Clone)]
pub struct FilesConfig {
    pub max_file_bytes: u64,
    pub tenant_quota_bytes: u64,
    pub tenant_max_files: u64,
    pub retention_ms: i64,
    pub signing_key: [u8; 32],
    pub allow_octet_stream: bool,
}

impl fmt::Debug for FilesConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FilesConfig")
            .field("max_file_bytes", &self.max_file_bytes)
            .field("tenant_quota_bytes", &self.tenant_quota_bytes)
            .field("tenant_max_files", &self.tenant_max_files)
            .field("retention_ms", &self.retention_ms)
            .field("signing_key", &"[REDACTED]")
            .field("allow_octet_stream", &self.allow_octet_stream)
            .finish()
    }
}

impl FilesConfig {
    pub fn new(signing_key: [u8; 32]) -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            tenant_quota_bytes: DEFAULT_TENANT_QUOTA_BYTES,
            tenant_max_files: DEFAULT_TENANT_MAX_FILES,
            retention_ms: DEFAULT_RETENTION_MS,
            signing_key,
            allow_octet_stream: false,
        }
    }
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self::new([0u8; 32])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MembershipResolution {
    /// Resolve membership dynamically from `channel_memberships` / `hosted_roles`
    /// in the SQLite connection. Fails closed if tables are absent or deleted=1.
    LiveDb,
    /// Caller-supplied authoritative membership boolean (for external authorities
    /// or isolated unit tests without `channel_memberships` tables).
    Explicit(bool),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelFileRecord {
    pub tenant_id: String,
    pub channel_id: String,
    pub file_id: String,
    pub name: String,
    pub version: i64,
    pub blob_id: String,
    pub size_bytes: i64,
    pub content_type: String,
    pub sha256: String,
    pub uploader_kind: String,
    pub uploader_id: String,
    pub deleted_at: Option<i64>,
    pub retention_until: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadFileRequest<'a> {
    pub tenant_id: &'a str,
    pub channel_id: &'a str,
    pub name: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
    pub uploader_kind: &'a str,
    pub uploader_id: &'a str,
    pub now_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersionRef {
    pub file_id: String,
    pub version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileGrantee {
    pub kind: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadTokenClaims {
    pub tenant_id: String,
    pub channel_id: String,
    pub file_id: String,
    pub version: i64,
    pub actor_kind: String,
    pub actor_id: String,
    pub exp_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedDownloadToken {
    pub token: String,
    pub file_id: String,
    pub version: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFileDownload {
    pub record: ChannelFileRecord,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteFileResult {
    pub file_id: String,
    pub deleted_versions: usize,
    pub revoked_memories: usize,
    pub enqueued_blobs: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SweepResult {
    pub deleted_blobs: usize,
    pub retained_referenced_blobs: usize,
    pub skipped_unexpired_blobs: usize,
}

pub fn validate_id<'a>(value: &'a str, field: &str) -> Result<&'a str, ChatError> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(ChatError::InvalidRequest(format!("invalid {field}")));
    }
    Ok(value)
}

pub fn validate_actor_kind(kind: &str) -> Result<&str, ChatError> {
    match kind {
        "user" | "agent" => Ok(kind),
        _ => Err(ChatError::InvalidRequest("invalid actor kind".into())),
    }
}

pub fn validate_file_name(name: &str) -> Result<&str, ChatError> {
    if name.is_empty()
        || name.trim().is_empty()
        || name.len() > 255
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains("..")
        || name.chars().any(char::is_control)
    {
        return Err(ChatError::InvalidRequest("invalid file name".into()));
    }
    Ok(name)
}

pub fn validate_content_type(
    content_type: &str,
    allow_octet_stream: bool,
) -> Result<String, ChatError> {
    let base = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let allowed = matches!(
        base.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/gif"
            | "application/pdf"
            | "text/plain"
            | "text/markdown"
            | "application/json"
            | "text/csv"
    ) || (allow_octet_stream && base == "application/octet-stream");
    if !allowed {
        return Err(ChatError::InvalidRequest(format!(
            "unsupported content type: {base}"
        )));
    }
    Ok(base)
}

pub struct FilesStore {
    config: FilesConfig,
}

impl FilesStore {
    pub fn new(config: FilesConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &FilesConfig {
        &self.config
    }

    pub fn upload_file(
        &self,
        conn: &mut Connection,
        blob_store: &dyn BlobStore,
        req: UploadFileRequest<'_>,
    ) -> Result<ChannelFileRecord, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(req.tenant_id, "tenant_id")?;
        validate_id(req.channel_id, "channel_id")?;
        let name = validate_file_name(req.name)?;
        let content_type = validate_content_type(req.content_type, self.config.allow_octet_stream)?;
        let uploader_kind = validate_actor_kind(req.uploader_kind)?;
        validate_id(req.uploader_id, "uploader_id")?;

        let size = req.bytes.len() as u64;
        if size > self.config.max_file_bytes || size > i64::MAX as u64 {
            return Err(ChatError::InvalidRequest(
                "file exceeds maximum allowed size".into(),
            ));
        }

        // Pre-check quota before pushing blob bytes.
        check_tenant_quota(conn, req.tenant_id, size, &self.config)?;

        let scope = BlobScope::new(req.tenant_id, req.channel_id)
            .map_err(|e| ChatError::Store(format!("blob scope: {e}")))?;
        let blob_ref = blob_store
            .put(&scope, req.bytes)
            .map_err(|e| ChatError::Store(format!("blob put: {e}")))?;
        let blob_id = blob_ref.id.as_str().to_owned();

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Re-check quota inside the write transaction to enforce concurrency invariants.
        check_tenant_quota(&tx, req.tenant_id, size, &self.config)?;

        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT file_id, COALESCE(MAX(version), 0)
                 FROM channel_files
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND name = ?3",
                params![req.tenant_id, req.channel_id, name],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .ok()
            .and_then(|(fid, max_v)| fid.map(|f| (f, max_v)));

        let (file_id, version) = match existing {
            Some((fid, max_v)) => (fid, max_v + 1),
            None => (Uuid::new_v4().to_string(), 1),
        };

        let size_i64 = size as i64;
        tx.execute(
            "INSERT INTO channel_files (
                tenant_id, channel_id, file_id, name, version, blob_id, size_bytes,
                content_type, sha256, uploader_kind, uploader_id, deleted_at, retention_until, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL, ?12)",
            params![
                req.tenant_id,
                req.channel_id,
                file_id,
                name,
                version,
                blob_id,
                size_i64,
                content_type,
                blob_id,
                uploader_kind,
                req.uploader_id,
                req.now_ms
            ],
        )?;
        tx.commit()?;

        Ok(ChannelFileRecord {
            tenant_id: req.tenant_id.to_owned(),
            channel_id: req.channel_id.to_owned(),
            file_id,
            name: name.to_owned(),
            version,
            blob_id: blob_id.clone(),
            size_bytes: size_i64,
            content_type,
            sha256: blob_id,
            uploader_kind: uploader_kind.to_owned(),
            uploader_id: req.uploader_id.to_owned(),
            deleted_at: None,
            retention_until: None,
            created_at: req.now_ms,
        })
    }

    pub fn list_files(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
    ) -> Result<Vec<ChannelFileRecord>, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let mut stmt = conn.prepare(
            "SELECT f.tenant_id, f.channel_id, f.file_id, f.name, f.version, f.blob_id,
                    f.size_bytes, f.content_type, f.sha256, f.uploader_kind, f.uploader_id,
                    f.deleted_at, f.retention_until, f.created_at
             FROM channel_files f
             WHERE f.tenant_id = ?1 AND f.channel_id = ?2 AND f.deleted_at IS NULL
               AND f.version = (
                   SELECT MAX(f2.version) FROM channel_files f2
                   WHERE f2.tenant_id = f.tenant_id AND f2.channel_id = f.channel_id
                     AND f2.file_id = f.file_id AND f2.deleted_at IS NULL
               )
             ORDER BY f.created_at ASC, f.name ASC",
        )?;
        let rows = stmt.query_map(params![tenant_id, channel_id], row_to_file_record)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_file_versions(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
    ) -> Result<Vec<ChannelFileRecord>, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let mut stmt = conn.prepare(
            "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                    size_bytes, content_type, sha256, uploader_kind, uploader_id,
                    deleted_at, retention_until, created_at
             FROM channel_files
             WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND deleted_at IS NULL
             ORDER BY version ASC",
        )?;
        let rows = stmt
            .query_map(params![tenant_id, channel_id, file_id], row_to_file_record)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            return Err(ChatError::NotFound("file".into()));
        }
        Ok(rows)
    }

    pub fn resolve_active_version(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: Option<i64>,
    ) -> Result<ChannelFileRecord, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let row = match version {
            Some(v) => conn
                .query_row(
                    "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                            size_bytes, content_type, sha256, uploader_kind, uploader_id,
                            deleted_at, retention_until, created_at
                     FROM channel_files
                     WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND version = ?4 AND deleted_at IS NULL",
                    params![tenant_id, channel_id, file_id, v],
                    row_to_file_record,
                )
                .optional()?,
            None => conn
                .query_row(
                    "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                            size_bytes, content_type, sha256, uploader_kind, uploader_id,
                            deleted_at, retention_until, created_at
                     FROM channel_files
                     WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND deleted_at IS NULL
                     ORDER BY version DESC LIMIT 1",
                    params![tenant_id, channel_id, file_id],
                    row_to_file_record,
                )
                .optional()?,
        };
        row.ok_or_else(|| ChatError::NotFound("file".into()))
    }

    pub fn attach_message_files_and_grants(
        &self,
        conn: &mut Connection,
        tenant_id: &str,
        channel_id: &str,
        message_id: &str,
        refs: &[FileVersionRef],
        grantees: &[FileGrantee],
        now_ms: i64,
    ) -> Result<(), ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(message_id, "message_id")?;
        for g in grantees {
            validate_actor_kind(&g.kind)?;
            validate_id(&g.id, "grantee_id")?;
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for r in refs {
            validate_id(&r.file_id, "file_id")?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM channel_files
                    WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND version = ?4 AND deleted_at IS NULL
                )",
                params![tenant_id, channel_id, r.file_id, r.version],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(ChatError::NotFound("file version".into()));
            }
            tx.execute(
                "INSERT OR IGNORE INTO message_file_refs (tenant_id, channel_id, message_id, file_id, version, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![tenant_id, channel_id, message_id, r.file_id, r.version, now_ms],
            )?;
            for g in grantees {
                tx.execute(
                    "INSERT OR IGNORE INTO message_file_grants (
                        tenant_id, channel_id, message_id, file_id, version, grantee_kind, grantee_id, created_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        tenant_id,
                        channel_id,
                        message_id,
                        r.file_id,
                        r.version,
                        g.kind,
                        g.id,
                        now_ms
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn authorize_file_read(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: i64,
        actor_kind: &str,
        actor_id: &str,
        membership: MembershipResolution,
    ) -> Result<ChannelFileRecord, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        validate_actor_kind(actor_kind)?;
        validate_id(actor_id, "actor_id")?;

        let record = conn
            .query_row(
                "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                        size_bytes, content_type, sha256, uploader_kind, uploader_id,
                        deleted_at, retention_until, created_at
                 FROM channel_files
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND version = ?4",
                params![tenant_id, channel_id, file_id, version],
                row_to_file_record,
            )
            .optional()?
            .ok_or_else(|| ChatError::NotFound("file".into()))?;

        if record.deleted_at.is_some() {
            return Err(ChatError::NotFound("file deleted".into()));
        }

        let is_member = match membership {
            MembershipResolution::Explicit(val) => val,
            MembershipResolution::LiveDb => {
                is_live_channel_member(conn, channel_id, actor_kind, actor_id)?
            }
        };
        if is_member {
            return Ok(record);
        }

        let has_grant: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM message_file_grants
                WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3 AND version = ?4
                  AND grantee_kind = ?5 AND grantee_id = ?6
            )",
            params![
                tenant_id,
                channel_id,
                file_id,
                version,
                actor_kind,
                actor_id
            ],
            |r| r.get(0),
        )?;
        if has_grant {
            Ok(record)
        } else {
            Err(ChatError::CapabilityRejected("file read denied".into()))
        }
    }

    pub fn mint_download_token(
        &self,
        conn: &Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: Option<i64>,
        actor_kind: &str,
        actor_id: &str,
        membership: MembershipResolution,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<SignedDownloadToken, ChatError> {
        if ttl_ms <= 0 {
            return Err(ChatError::InvalidRequest("ttl must be positive".into()));
        }
        let target = self.resolve_active_version(conn, tenant_id, channel_id, file_id, version)?;
        self.authorize_file_read(
            conn,
            tenant_id,
            channel_id,
            &target.file_id,
            target.version,
            actor_kind,
            actor_id,
            membership,
        )?;
        let exp_ms = now_ms.saturating_add(ttl_ms);
        let claims = DownloadTokenClaims {
            tenant_id: tenant_id.to_owned(),
            channel_id: channel_id.to_owned(),
            file_id: target.file_id.clone(),
            version: target.version,
            actor_kind: actor_kind.to_owned(),
            actor_id: actor_id.to_owned(),
            exp_ms,
        };
        let payload_json = serde_json::to_vec(&claims)?;
        let payload_b64 = base64url_encode(&payload_json);
        let signing_input = format!("v1.{payload_b64}");
        let sig = hmac_sha256(&self.config.signing_key, signing_input.as_bytes());
        let sig_b64 = base64url_encode(&sig);
        Ok(SignedDownloadToken {
            token: format!("{signing_input}.{sig_b64}"),
            file_id: target.file_id,
            version: target.version,
            expires_at: exp_ms,
        })
    }

    pub fn verify_token(
        &self,
        token: &str,
        now_ms: i64,
    ) -> Result<DownloadTokenClaims, ChatError> {
        let mut parts = token.split('.');
        let (Some(ver), Some(payload_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(ChatError::CapabilityRejected("malformed download token".into()));
        };
        if ver != "v1" {
            return Err(ChatError::CapabilityRejected("unsupported download token".into()));
        }
        let signing_input = format!("v1.{payload_b64}");
        let expected_sig = hmac_sha256(&self.config.signing_key, signing_input.as_bytes());
        let provided_sig = base64url_decode(sig_b64)
            .ok_or_else(|| ChatError::CapabilityRejected("invalid token signature".into()))?;
        if !constant_time_eq(&expected_sig, &provided_sig) {
            return Err(ChatError::CapabilityRejected("invalid token signature".into()));
        }
        let payload_bytes = base64url_decode(payload_b64)
            .ok_or_else(|| ChatError::CapabilityRejected("invalid token payload".into()))?;
        let claims: DownloadTokenClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|_| ChatError::CapabilityRejected("invalid token claims".into()))?;
        if claims.exp_ms <= now_ms {
            return Err(ChatError::CapabilityRejected("signed URL expired".into()));
        }
        Ok(claims)
    }

    pub fn verify_download_token_and_read(
        &self,
        conn: &Connection,
        blob_store: &dyn BlobStore,
        token: &str,
        now_ms: i64,
        membership: MembershipResolution,
    ) -> Result<VerifiedFileDownload, ChatError> {
        let claims = self.verify_token(token, now_ms)?;
        let record = self.authorize_file_read(
            conn,
            &claims.tenant_id,
            &claims.channel_id,
            &claims.file_id,
            claims.version,
            &claims.actor_kind,
            &claims.actor_id,
            membership,
        )?;
        let scope = BlobScope::new(&claims.tenant_id, &claims.channel_id)
            .map_err(|e| ChatError::Store(format!("blob scope: {e}")))?;
        let blob_id = BlobId::parse(&record.blob_id)
            .map_err(|e| ChatError::Store(format!("blob id: {e}")))?;
        let bytes = blob_store
            .get(&scope, &blob_id)
            .map_err(|e| ChatError::Store(format!("blob get: {e}")))?;
        Ok(VerifiedFileDownload { record, bytes })
    }

    pub fn delete_file(
        &self,
        conn: &mut Connection,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
    ) -> Result<DeleteFileResult, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let retention_until = now_ms.saturating_add(self.config.retention_ms);

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let blob_ids: Vec<(Option<i64>, String)> = {
            let mut stmt = tx.prepare(
                "SELECT deleted_at, blob_id FROM channel_files
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3",
            )?;
            let rows = stmt
                .query_map(params![tenant_id, channel_id, file_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        if blob_ids.is_empty() {
            return Err(ChatError::NotFound("file".into()));
        }

        let deleted_versions = tx.execute(
            "UPDATE channel_files
             SET deleted_at = COALESCE(deleted_at, ?4),
                 retention_until = COALESCE(retention_until, ?5)
             WHERE tenant_id = ?1 AND channel_id = ?2 AND file_id = ?3",
            params![tenant_id, channel_id, file_id, now_ms, retention_until],
        )?;

        let revoked_memories = crate::memory_store::revoke_memories_for_file_in_tx(
            &tx,
            tenant_id,
            channel_id,
            file_id,
            now_ms,
            retention_until,
        )?;

        let unique_blobs: BTreeSet<String> = blob_ids.into_iter().map(|(_, b)| b).collect();
        let mut enqueued_blobs = 0usize;
        for blob_id in unique_blobs {
            if !blob_has_active_refs(&tx, tenant_id, channel_id, &blob_id)? {
                let inserted = tx.execute(
                    "INSERT INTO deleted_blob_gc (tenant_id, channel_id, blob_id, retention_until, deleted_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(tenant_id, channel_id, blob_id) DO UPDATE SET
                        retention_until = MAX(deleted_blob_gc.retention_until, excluded.retention_until)",
                    params![tenant_id, channel_id, blob_id, retention_until, now_ms],
                )?;
                enqueued_blobs += inserted;
            }
        }
        tx.commit()?;

        Ok(DeleteFileResult {
            file_id: file_id.to_owned(),
            deleted_versions,
            revoked_memories,
            enqueued_blobs,
        })
    }

    pub fn sweep_orphan_blobs(
        &self,
        conn: &mut Connection,
        blob_store: &dyn BlobStore,
        tenant_id: &str,
        channel_id: &str,
        now_ms: i64,
    ) -> Result<SweepResult, ChatError> {
        ensure_files_memory_schema(conn)?;
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let scope = BlobScope::new(tenant_id, channel_id)
            .map_err(|e| ChatError::Store(format!("blob scope: {e}")))?;

        let gc_rows: Vec<(String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT blob_id, retention_until FROM deleted_blob_gc
                 WHERE tenant_id = ?1 AND channel_id = ?2",
            )?;
            let rows = stmt
                .query_map(params![tenant_id, channel_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };

        let mut deleted_blobs = 0usize;
        let mut retained_referenced_blobs = 0usize;
        let mut skipped_unexpired_blobs = 0usize;
        let mut handled: BTreeSet<String> = BTreeSet::new();

        for (blob_id_str, retention_until) in gc_rows {
            handled.insert(blob_id_str.clone());
            if blob_has_active_refs(conn, tenant_id, channel_id, &blob_id_str)? {
                retained_referenced_blobs += 1;
                conn.execute(
                    "DELETE FROM deleted_blob_gc WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3",
                    params![tenant_id, channel_id, blob_id_str],
                )?;
                continue;
            }
            if retention_until > now_ms {
                skipped_unexpired_blobs += 1;
                continue;
            }
            let blob_id = BlobId::parse(&blob_id_str)
                .map_err(|e| ChatError::Store(format!("blob id: {e}")))?;
            // Double-check inside transaction-safe check immediately prior to delete.
            if !blob_has_active_refs(conn, tenant_id, channel_id, &blob_id_str)? {
                if blob_store
                    .delete(&scope, &blob_id)
                    .map_err(|e| ChatError::Store(format!("blob delete: {e}")))?
                {
                    deleted_blobs += 1;
                }
                conn.execute(
                    "DELETE FROM deleted_blob_gc WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3",
                    params![tenant_id, channel_id, blob_id_str],
                )?;
            } else {
                retained_referenced_blobs += 1;
            }
        }

        // Also sweep any true crash-orphans in the blob store that have no metadata rows at all.
        let stored_ids = blob_store
            .list_scope(&scope)
            .map_err(|e| ChatError::Store(format!("blob list_scope: {e}")))?;
        for blob_id in stored_ids {
            let id_str = blob_id.as_str();
            if handled.contains(id_str) {
                continue;
            }
            if blob_has_any_retained_ref(conn, tenant_id, channel_id, id_str, now_ms)? {
                retained_referenced_blobs += 1;
                continue;
            }
            if blob_store
                .delete(&scope, &blob_id)
                .map_err(|e| ChatError::Store(format!("blob delete: {e}")))?
            {
                deleted_blobs += 1;
            }
        }

        Ok(SweepResult {
            deleted_blobs,
            retained_referenced_blobs,
            skipped_unexpired_blobs,
        })
    }
}

pub(crate) fn blob_has_active_refs(
    conn: &Connection,
    tenant_id: &str,
    channel_id: &str,
    blob_id: &str,
) -> Result<bool, ChatError> {
    let in_files: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM channel_files
            WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3 AND deleted_at IS NULL
        )",
        params![tenant_id, channel_id, blob_id],
        |r| r.get(0),
    )?;
    if in_files {
        return Ok(true);
    }
    let in_memories: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM channel_memories
            WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3 AND revoked_at IS NULL
        )",
        params![tenant_id, channel_id, blob_id],
        |r| r.get(0),
    )?;
    Ok(in_memories)
}

fn blob_has_any_retained_ref(
    conn: &Connection,
    tenant_id: &str,
    channel_id: &str,
    blob_id: &str,
    now_ms: i64,
) -> Result<bool, ChatError> {
    if blob_has_active_refs(conn, tenant_id, channel_id, blob_id)? {
        return Ok(true);
    }
    let in_unexpired_files: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM channel_files
            WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3
              AND (retention_until IS NULL OR retention_until > ?4)
        )",
        params![tenant_id, channel_id, blob_id, now_ms],
        |r| r.get(0),
    )?;
    if in_unexpired_files {
        return Ok(true);
    }
    let in_gc: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM deleted_blob_gc
            WHERE tenant_id = ?1 AND channel_id = ?2 AND blob_id = ?3 AND retention_until > ?4
        )",
        params![tenant_id, channel_id, blob_id, now_ms],
        |r| r.get(0),
    )?;
    Ok(in_gc)
}

fn check_tenant_quota(
    conn: &Connection,
    tenant_id: &str,
    new_bytes: u64,
    config: &FilesConfig,
) -> Result<(), ChatError> {
    let (used_bytes, used_files): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(size_bytes), 0), COUNT(*)
         FROM channel_files
         WHERE tenant_id = ?1 AND deleted_at IS NULL",
        [tenant_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let used_bytes_u64 = u64::try_from(used_bytes).unwrap_or(u64::MAX);
    let used_files_u64 = u64::try_from(used_files).unwrap_or(u64::MAX);
    if used_files_u64 >= config.tenant_max_files {
        return Err(ChatError::InvalidRequest("tenant file count quota exceeded".into()));
    }
    if used_bytes_u64.saturating_add(new_bytes) > config.tenant_quota_bytes {
        return Err(ChatError::InvalidRequest("tenant storage quota exceeded".into()));
    }
    Ok(())
}

pub(crate) fn is_live_channel_member(
    conn: &Connection,
    channel_id: &str,
    actor_kind: &str,
    actor_id: &str,
) -> Result<bool, ChatError> {
    let has_hosted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='hosted_roles')
         AND EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='hosted_actors')
         AND EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='channel_memberships')",
        [],
        |r| r.get(0),
    )?;
    if has_hosted {
        let is_member: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM channel_memberships m
                JOIN hosted_roles r ON r.channel_id = m.channel_id AND r.member_key = m.member_id
                JOIN hosted_actors a ON a.member_key = r.member_key
                JOIN channels c ON c.id = m.channel_id
                WHERE m.channel_id = ?1
                  AND m.deleted = 0
                  AND c.deleted = 0
                  AND a.kind = ?2
                  AND a.actor_id = ?3
            )",
            params![channel_id, actor_kind, actor_id],
            |r| r.get(0),
        )?;
        return Ok(is_member);
    }

    let has_local_memberships: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='channel_memberships')
         AND EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='channels')",
        [],
        |r| r.get(0),
    )?;
    if has_local_memberships {
        let is_member: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM channel_memberships m
                JOIN channels c ON c.id = m.channel_id
                WHERE m.channel_id = ?1
                  AND m.member_id = ?2
                  AND m.deleted = 0
                  AND c.deleted = 0
            )",
            params![channel_id, actor_id],
            |r| r.get(0),
        )?;
        return Ok(is_member);
    }

    Ok(false)
}

fn row_to_file_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelFileRecord> {
    Ok(ChannelFileRecord {
        tenant_id: row.get(0)?,
        channel_id: row.get(1)?,
        file_id: row.get(2)?,
        name: row.get(3)?,
        version: row.get(4)?,
        blob_id: row.get(5)?,
        size_bytes: row.get(6)?,
        content_type: row.get(7)?,
        sha256: row.get(8)?,
        uploader_kind: row.get(9)?,
        uploader_id: row.get(10)?,
        deleted_at: row.get(11)?,
        retention_until: row.get(12)?,
        created_at: row.get(13)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_store::LocalDirBlobStore;
    use crate::memory_store::{ChannelMemoryStore, CreateMemoryRequest};
    use crate::{ChatActor, ChatActorKind, SqliteChatStore};

    fn test_config() -> FilesConfig {
        FilesConfig {
            max_file_bytes: 1024,
            tenant_quota_bytes: 2048,
            tenant_max_files: 5,
            retention_ms: 1000,
            signing_key: [7u8; 32],
            allow_octet_stream: false,
        }
    }

    #[test]
    fn mime_allowlist_filename_safety_and_quota_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = LocalDirBlobStore::open(dir.path().join("blobs")).unwrap();
        let mut conn = Connection::open_in_memory().unwrap();
        let store = FilesStore::new(test_config());

        for bad_mime in [
            "text/html",
            "image/svg+xml",
            "application/javascript",
            "application/x-executable",
            "application/x-sh",
            "application/octet-stream",
        ] {
            let res = store.upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "doc.txt",
                    content_type: bad_mime,
                    bytes: b"hello",
                    uploader_kind: "user",
                    uploader_id: "u1",
                    now_ms: 100,
                },
            );
            assert!(res.is_err(), "expected rejection for {bad_mime}");
        }

        for bad_name in ["../secret", "a/b.txt", "a\\b.txt", "a\0b", "a\nb", ""] {
            let res = store.upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: bad_name,
                    content_type: "text/plain",
                    bytes: b"hello",
                    uploader_kind: "user",
                    uploader_id: "u1",
                    now_ms: 100,
                },
            );
            assert!(res.is_err(), "expected rejection for name {bad_name:?}");
        }

        // Single-file cap.
        let oversized = vec![b'a'; 1025];
        assert!(
            store
                .upload_file(
                    &mut conn,
                    &blobs,
                    UploadFileRequest {
                        tenant_id: "t1",
                        channel_id: "c1",
                        name: "big.txt",
                        content_type: "text/plain",
                        bytes: &oversized,
                        uploader_kind: "user",
                        uploader_id: "u1",
                        now_ms: 100,
                    }
                )
                .is_err()
        );

        // Tenant quota: 1024 + 1024 = 2048 ok, + 1 fails.
        let chunk = vec![b'x'; 1024];
        store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "a.txt",
                    content_type: "text/plain",
                    bytes: &chunk,
                    uploader_kind: "user",
                    uploader_id: "u1",
                    now_ms: 100,
                },
            )
            .unwrap();
        store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "b.txt",
                    content_type: "text/plain",
                    bytes: &chunk,
                    uploader_kind: "user",
                    uploader_id: "u1",
                    now_ms: 101,
                },
            )
            .unwrap();
        assert!(
            store
                .upload_file(
                    &mut conn,
                    &blobs,
                    UploadFileRequest {
                        tenant_id: "t1",
                        channel_id: "c1",
                        name: "c.txt",
                        content_type: "text/plain",
                        bytes: b"1",
                        uploader_kind: "user",
                        uploader_id: "u1",
                        now_ms: 102,
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn versioning_grants_signed_urls_and_live_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("collaboration.sqlite3");
        let blobs = LocalDirBlobStore::open(dir.path().join("blobs")).unwrap();

        let chat = SqliteChatStore::initialize_tenant(&db_path, "tenant-a").unwrap();
        let owner = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "alice".into(),
            owner_principal_id: "alice".into(),
            membership_instance: "m-alice".into(),
            session_ref: None,
        };
        let member = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "bob".into(),
            owner_principal_id: "bob".into(),
            membership_instance: "m-bob".into(),
            session_ref: None,
        };
        let ch = chat.hosted_create_channel(&owner, "Files", "k1").unwrap();
        chat.hosted_set_member(&owner, &ch.channel_id, &member, "member", true)
            .unwrap();

        let mut conn = chat.lock().unwrap();
        let store = FilesStore::new(test_config());
        let f1_v1 = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "tenant-a",
                    channel_id: &ch.channel_id,
                    name: "spec.md",
                    content_type: "text/markdown; charset=utf-8",
                    bytes: b"v1",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 1000,
                },
            )
            .unwrap();
        let f1_v2 = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "tenant-a",
                    channel_id: &ch.channel_id,
                    name: "spec.md",
                    content_type: "text/markdown",
                    bytes: b"v2",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 1001,
                },
            )
            .unwrap();
        assert_eq!(f1_v1.file_id, f1_v2.file_id);
        assert_eq!(f1_v1.version, 1);
        assert_eq!(f1_v2.version, 2);

        let f2 = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "tenant-a",
                    channel_id: &ch.channel_id,
                    name: "secret.txt",
                    content_type: "text/plain",
                    bytes: b"only-members",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 1002,
                },
            )
            .unwrap();

        // @-mention grant for non-member agent-1 on f1_v2 ONLY.
        store
            .attach_message_files_and_grants(
                &mut conn,
                "tenant-a",
                &ch.channel_id,
                "msg-1",
                &[FileVersionRef {
                    file_id: f1_v2.file_id.clone(),
                    version: 2,
                }],
                &[FileGrantee {
                    kind: "agent".into(),
                    id: "agent-1".into(),
                }],
                1003,
            )
            .unwrap();

        // Non-member agent-1 can read f1_v2, NOT f1_v1 and NOT f2.
        assert!(
            store
                .authorize_file_read(
                    &conn,
                    "tenant-a",
                    &ch.channel_id,
                    &f1_v2.file_id,
                    2,
                    "agent",
                    "agent-1",
                    MembershipResolution::LiveDb,
                )
                .is_ok()
        );
        assert!(
            store
                .authorize_file_read(
                    &conn,
                    "tenant-a",
                    &ch.channel_id,
                    &f1_v1.file_id,
                    1,
                    "agent",
                    "agent-1",
                    MembershipResolution::LiveDb,
                )
                .is_err()
        );
        assert!(
            store
                .authorize_file_read(
                    &conn,
                    "tenant-a",
                    &ch.channel_id,
                    &f2.file_id,
                    1,
                    "agent",
                    "agent-1",
                    MembershipResolution::LiveDb,
                )
                .is_err()
        );

        // Mint signed URL for channel member bob.
        let tok = store
            .mint_download_token(
                &conn,
                "tenant-a",
                &ch.channel_id,
                &f2.file_id,
                None,
                "user",
                "bob",
                MembershipResolution::LiveDb,
                1005,
                500,
            )
            .unwrap();

        // Valid before expiry.
        let dl = store
            .verify_download_token_and_read(
                &conn,
                &blobs,
                &tok.token,
                1200,
                MembershipResolution::LiveDb,
            )
            .unwrap();
        assert_eq!(dl.bytes, b"only-members");

        // Expired token rejected.
        assert!(
            store
                .verify_download_token_and_read(
                    &conn,
                    &blobs,
                    &tok.token,
                    1505,
                    MembershipResolution::LiveDb,
                )
                .is_err()
        );

        // Live membership revocation invalidates already-minted token.
        drop(conn);
        chat.hosted_set_member(&owner, &ch.channel_id, &member, "member", false)
            .unwrap();
        let conn = chat.lock().unwrap();
        assert!(
            store
                .verify_download_token_and_read(
                    &conn,
                    &blobs,
                    &tok.token,
                    1200,
                    MembershipResolution::LiveDb,
                )
                .is_err()
        );
    }

    #[test]
    fn soft_delete_invalidates_memory_and_orphan_gc_preserves_referenced_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = LocalDirBlobStore::open(dir.path().join("blobs")).unwrap();
        let mut conn = Connection::open_in_memory().unwrap();
        let store = FilesStore::new(test_config());
        let mem_store = ChannelMemoryStore::new(test_config().retention_ms);

        // Two files with IDENTICAL content -> shared blob_id.
        let f_keep = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "keep.txt",
                    content_type: "text/plain",
                    bytes: b"shared-bytes",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 100,
                },
            )
            .unwrap();
        let f_drop = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "drop.txt",
                    content_type: "text/plain",
                    bytes: b"shared-bytes",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 101,
                },
            )
            .unwrap();
        let f_unique = store
            .upload_file(
                &mut conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: "t1",
                    channel_id: "c1",
                    name: "unique.txt",
                    content_type: "text/plain",
                    bytes: b"unique-bytes",
                    uploader_kind: "user",
                    uploader_id: "alice",
                    now_ms: 102,
                },
            )
            .unwrap();

        let mem = mem_store
            .create_memory(
                &mut conn,
                &blobs,
                CreateMemoryRequest {
                    tenant_id: "t1".into(),
                    channel_id: "c1".into(),
                    memory_id: None,
                    scope: "channel".into(),
                    source_message_ids: vec!["m1".into()],
                    source_file_ids: vec![f_unique.file_id.clone()],
                    author_kind: "agent".into(),
                    author_id: "sa-1".into(),
                    inline_summary: "Summary".into(),
                    body: "Full memory body".into(),
                    expires_at: None,
                    now_ms: 103,
                },
            )
            .unwrap();

        // Mint signed token for f_unique before deletion.
        let tok = store
            .mint_download_token(
                &conn,
                "t1",
                "c1",
                &f_unique.file_id,
                None,
                "user",
                "alice",
                MembershipResolution::Explicit(true),
                104,
                10_000,
            )
            .unwrap();

        // Soft delete f_drop (shares blob with f_keep -> must NOT delete blob) and f_unique (revokes mem).
        let res_drop = store
            .delete_file(&mut conn, "t1", "c1", &f_drop.file_id, 200)
            .unwrap();
        assert_eq!(res_drop.enqueued_blobs, 0);

        let res_unique = store
            .delete_file(&mut conn, "t1", "c1", &f_unique.file_id, 200)
            .unwrap();
        assert_eq!(res_unique.revoked_memories, 1);
        assert_eq!(res_unique.enqueued_blobs, 1);

        // Signed URL for deleted file is immediately rejected.
        assert!(
            store
                .verify_download_token_and_read(
                    &conn,
                    &blobs,
                    &tok.token,
                    250,
                    MembershipResolution::Explicit(true),
                )
                .is_err()
        );
        // Derived memory is revoked.
        assert!(
            mem_store
                .get_memory(&conn, &blobs, "t1", "c1", &mem.memory_id, None, 250)
                .is_err()
        );

        // Sweep before retention expires -> skips.
        let early = store
            .sweep_orphan_blobs(&mut conn, &blobs, "t1", "c1", 1199)
            .unwrap();
        assert_eq!(early.deleted_blobs, 0);
        assert_eq!(early.skipped_unexpired_blobs, 2); // unique file blob + revoked memory blob

        // Sweep after retention expires -> reclaims unreferenced blobs while keeping shared f_keep blob!
        let scope = BlobScope::new("t1", "c1").unwrap();
        // Also put a crash-orphan directly into blob store.
        let crash_orphan = blobs.put(&scope, b"crash-orphan").unwrap();
        let after = store
            .sweep_orphan_blobs(&mut conn, &blobs, "t1", "c1", 1200)
            .unwrap();
        assert_eq!(after.deleted_blobs, 3); // unique file blob + revoked memory blob + crash-orphan
        assert!(blobs.exists(&scope, &BlobId::parse(&f_keep.blob_id).unwrap()).unwrap());
        assert!(!blobs.exists(&scope, &BlobId::parse(&f_unique.blob_id).unwrap()).unwrap());
        assert!(!blobs.exists(&scope, &crash_orphan.id).unwrap());
    }
}
