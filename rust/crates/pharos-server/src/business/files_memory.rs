//! Companion PostgreSQL store for Channel files, grants, signed download URLs,
//! Channel memories, and orphan blob GC in dedicated non-sealed schema `pharos_files`.
//!
//! Uses `Arc<dyn BlobStore>` (`LocalDirBlobStore` or `S3BlobStore`) so PostgreSQL
//! and SQLite share identical blob invariants (ADR-0005 revision, items 6-8).

use crate::files_memory::{
    BlobId, BlobScope, BlobStore, ChannelFileRecord, ChannelMemoryRecord, CreateMemoryRequest,
    DeleteFileResult, FileGrantee, FileVersionRef, FilesConfig, FilesMemoryError, FilesStore,
    MembershipResolution, SignedDownloadToken, SweepResult, UploadFileRequest,
    VerifiedFileDownload, validate_actor_kind, validate_content_type, validate_file_name,
    validate_id,
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

pub const DEFAULT_APP_ROLE: &str = "pharos_identity_app";

pub const PG_FILES_SCHEMA_DDL: &str = r#"
CREATE SCHEMA IF NOT EXISTS pharos_files;

CREATE TABLE IF NOT EXISTS pharos_files.channel_files (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    file_id TEXT COLLATE "C" NOT NULL,
    name TEXT NOT NULL,
    version BIGINT NOT NULL,
    blob_id TEXT COLLATE "C" NOT NULL,
    size_bytes BIGINT NOT NULL,
    content_type TEXT NOT NULL,
    sha256 TEXT COLLATE "C" NOT NULL,
    uploader_kind TEXT NOT NULL,
    uploader_id TEXT COLLATE "C" NOT NULL,
    deleted_at BIGINT,
    retention_until BIGINT,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, file_id, version),
    UNIQUE (tenant_id, channel_id, name, version)
);

CREATE INDEX IF NOT EXISTS idx_pharos_files_channel_files_blob
    ON pharos_files.channel_files (tenant_id, channel_id, blob_id);

CREATE TABLE IF NOT EXISTS pharos_files.message_file_refs (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    message_id TEXT COLLATE "C" NOT NULL,
    file_id TEXT COLLATE "C" NOT NULL,
    version BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, message_id, file_id, version)
);

CREATE TABLE IF NOT EXISTS pharos_files.message_file_grants (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    message_id TEXT COLLATE "C" NOT NULL,
    file_id TEXT COLLATE "C" NOT NULL,
    version BIGINT NOT NULL,
    grantee_kind TEXT NOT NULL,
    grantee_id TEXT COLLATE "C" NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, message_id, file_id, version, grantee_kind, grantee_id)
);

CREATE INDEX IF NOT EXISTS idx_pharos_files_grants_lookup
    ON pharos_files.message_file_grants (tenant_id, channel_id, file_id, version, grantee_kind, grantee_id);

CREATE TABLE IF NOT EXISTS pharos_files.channel_memories (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    memory_id TEXT COLLATE "C" NOT NULL,
    version BIGINT NOT NULL,
    scope TEXT NOT NULL,
    source_message_ids_json TEXT NOT NULL,
    source_file_ids_json TEXT NOT NULL,
    author_kind TEXT NOT NULL,
    author_id TEXT COLLATE "C" NOT NULL,
    blob_id TEXT COLLATE "C" NOT NULL,
    inline_summary TEXT NOT NULL,
    expires_at BIGINT,
    revoked_at BIGINT,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, memory_id, version)
);

CREATE INDEX IF NOT EXISTS idx_pharos_files_memories_blob
    ON pharos_files.channel_memories (tenant_id, channel_id, blob_id);

CREATE TABLE IF NOT EXISTS pharos_files.deleted_blob_gc (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    blob_id TEXT COLLATE "C" NOT NULL,
    retention_until BIGINT NOT NULL,
    deleted_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, blob_id)
);
"#;

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

pub fn grants_ddl(app_role: &str) -> String {
    let role = quote_ident(app_role);
    format!(
        "GRANT USAGE ON SCHEMA pharos_files TO {role};\n\
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA pharos_files TO {role};"
    )
}

fn stmt(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn scope_lock_key(tenant_id: &str, channel_id: &str) -> i64 {
    let mut h = Sha256::new();
    h.update(b"pharos-files-lock\0");
    h.update(tenant_id.as_bytes());
    h.update(b"\0");
    h.update(channel_id.as_bytes());
    let digest = h.finalize();
    i64::from_be_bytes(digest[..8].try_into().unwrap())
}

pub struct PgFilesMemoryStore {
    db: DatabaseConnection,
    blobs: Arc<dyn BlobStore>,
    config: FilesConfig,
}

impl PgFilesMemoryStore {
    pub fn new(db: DatabaseConnection, blobs: Arc<dyn BlobStore>, config: FilesConfig) -> Self {
        Self { db, blobs, config }
    }

    pub fn blobs(&self) -> &Arc<dyn BlobStore> {
        &self.blobs
    }

    pub fn config(&self) -> &FilesConfig {
        &self.config
    }

    /// Ensures the dedicated `pharos_files` schema and tables exist and grants
    /// least-privilege DML access to `app_role` (defaults to `pharos_identity_app`).
    pub async fn ensure_schema(&self, app_role: Option<&str>) -> Result<(), FilesMemoryError> {
        let role = app_role.unwrap_or(DEFAULT_APP_ROLE);
        if role.trim().is_empty() || role.chars().any(char::is_control) {
            return Err(FilesMemoryError::Invalid("invalid app role".into()));
        }
        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        for chunk in PG_FILES_SCHEMA_DDL.split(';') {
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                tx.execute_unprepared(trimmed)
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
            }
        }
        for chunk in grants_ddl(role).split(';') {
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                tx.execute_unprepared(trimmed)
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
            }
        }
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;
        Ok(())
    }

    pub async fn upload_file(
        &self,
        req: UploadFileRequest<'_>,
    ) -> Result<ChannelFileRecord, FilesMemoryError> {
        validate_id(req.tenant_id, "tenant_id")?;
        validate_id(req.channel_id, "channel_id")?;
        let name = validate_file_name(req.name)?;
        let content_type = validate_content_type(req.content_type, self.config.allow_octet_stream)?;
        let uploader_kind = validate_actor_kind(req.uploader_kind)?;
        validate_id(req.uploader_id, "uploader_id")?;

        let size = req.bytes.len() as u64;
        if size > self.config.max_file_bytes || size > i64::MAX as u64 {
            return Err(FilesMemoryError::Invalid(
                "file exceeds maximum allowed size".into(),
            ));
        }

        // Pre-check quota before writing blob.
        self.check_tenant_quota(&self.db, req.tenant_id, size).await?;

        let scope = BlobScope::new(req.tenant_id, req.channel_id)?;
        let blob_ref = self.blobs.put(&scope, req.bytes)?;
        let blob_id = blob_ref.id.as_str().to_owned();

        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        tx.execute_raw(stmt(
            "SELECT pg_catalog.pg_advisory_xact_lock($1::bigint)",
            vec![scope_lock_key(req.tenant_id, "").into()],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?;

        self.check_tenant_quota(&tx, req.tenant_id, size).await?;

        let existing = tx
            .query_one_raw(stmt(
                "SELECT file_id, COALESCE(MAX(version), 0)::bigint AS max_v
                 FROM pharos_files.channel_files
                 WHERE tenant_id = $1 AND channel_id = $2 AND name = $3
                 GROUP BY file_id",
                vec![
                    req.tenant_id.to_owned().into(),
                    req.channel_id.to_owned().into(),
                    name.to_owned().into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;

        let (file_id, version) = match existing {
            Some(row) => {
                let fid: String = row.try_get("", "file_id").map_err(|_| FilesMemoryError::Unavailable)?;
                let max_v: i64 = row.try_get("", "max_v").map_err(|_| FilesMemoryError::Unavailable)?;
                (fid, max_v + 1)
            }
            None => (Uuid::new_v4().to_string(), 1),
        };

        let size_i64 = size as i64;
        tx.execute_raw(stmt(
            "INSERT INTO pharos_files.channel_files (
                tenant_id, channel_id, file_id, name, version, blob_id, size_bytes,
                content_type, sha256, uploader_kind, uploader_id, deleted_at, retention_until, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULL, NULL, $12)",
            vec![
                req.tenant_id.to_owned().into(),
                req.channel_id.to_owned().into(),
                file_id.clone().into(),
                name.to_owned().into(),
                version.into(),
                blob_id.clone().into(),
                size_i64.into(),
                content_type.clone().into(),
                blob_id.clone().into(),
                uploader_kind.to_owned().into(),
                req.uploader_id.to_owned().into(),
                req.now_ms.into(),
            ],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?;
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;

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

    async fn check_tenant_quota<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: &str,
        new_bytes: u64,
    ) -> Result<(), FilesMemoryError> {
        let row = conn
            .query_one_raw(stmt(
                "SELECT COALESCE(SUM(size_bytes), 0)::bigint AS used_bytes, COUNT(*)::bigint AS used_files
                 FROM pharos_files.channel_files
                 WHERE tenant_id = $1 AND deleted_at IS NULL",
                vec![tenant_id.to_owned().into()],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?
            .ok_or(FilesMemoryError::Unavailable)?;
        let used_bytes: i64 = row.try_get("", "used_bytes").map_err(|_| FilesMemoryError::Unavailable)?;
        let used_files: i64 = row.try_get("", "used_files").map_err(|_| FilesMemoryError::Unavailable)?;
        let used_bytes_u64 = u64::try_from(used_bytes).unwrap_or(u64::MAX);
        let used_files_u64 = u64::try_from(used_files).unwrap_or(u64::MAX);
        if used_files_u64 >= self.config.tenant_max_files {
            return Err(FilesMemoryError::Invalid("tenant file count quota exceeded".into()));
        }
        if used_bytes_u64.saturating_add(new_bytes) > self.config.tenant_quota_bytes {
            return Err(FilesMemoryError::Invalid("tenant storage quota exceeded".into()));
        }
        Ok(())
    }

    pub async fn list_files(
        &self,
        tenant_id: &str,
        channel_id: &str,
    ) -> Result<Vec<ChannelFileRecord>, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let rows = self
            .db
            .query_all_raw(stmt(
                "SELECT f.tenant_id, f.channel_id, f.file_id, f.name, f.version, f.blob_id,
                        f.size_bytes, f.content_type, f.sha256, f.uploader_kind, f.uploader_id,
                        f.deleted_at, f.retention_until, f.created_at
                 FROM pharos_files.channel_files f
                 WHERE f.tenant_id = $1 AND f.channel_id = $2 AND f.deleted_at IS NULL
                   AND f.version = (
                       SELECT MAX(f2.version) FROM pharos_files.channel_files f2
                       WHERE f2.tenant_id = f.tenant_id AND f2.channel_id = f.channel_id
                         AND f2.file_id = f.file_id AND f2.deleted_at IS NULL
                   )
                 ORDER BY f.created_at ASC, f.name ASC",
                vec![tenant_id.to_owned().into(), channel_id.to_owned().into()],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        rows.iter().map(pg_row_to_file_record).collect()
    }

    pub async fn list_file_versions(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
    ) -> Result<Vec<ChannelFileRecord>, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let rows = self
            .db
            .query_all_raw(stmt(
                "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                        size_bytes, content_type, sha256, uploader_kind, uploader_id,
                        deleted_at, retention_until, created_at
                 FROM pharos_files.channel_files
                 WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND deleted_at IS NULL
                 ORDER BY version ASC",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    file_id.to_owned().into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        if rows.is_empty() {
            return Err(FilesMemoryError::NotFound);
        }
        rows.iter().map(pg_row_to_file_record).collect()
    }

    pub async fn resolve_active_version(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: Option<i64>,
    ) -> Result<ChannelFileRecord, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let row = match version {
            Some(v) => self
                .db
                .query_one_raw(stmt(
                    "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                            size_bytes, content_type, sha256, uploader_kind, uploader_id,
                            deleted_at, retention_until, created_at
                     FROM pharos_files.channel_files
                     WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND version = $4 AND deleted_at IS NULL",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        file_id.to_owned().into(),
                        v.into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?,
            None => self
                .db
                .query_one_raw(stmt(
                    "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                            size_bytes, content_type, sha256, uploader_kind, uploader_id,
                            deleted_at, retention_until, created_at
                     FROM pharos_files.channel_files
                     WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND deleted_at IS NULL
                     ORDER BY version DESC LIMIT 1",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        file_id.to_owned().into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?,
        }
        .ok_or(FilesMemoryError::NotFound)?;
        pg_row_to_file_record(&row)
    }

    pub async fn attach_message_files_and_grants(
        &self,
        tenant_id: &str,
        channel_id: &str,
        message_id: &str,
        refs: &[FileVersionRef],
        grantees: &[FileGrantee],
        now_ms: i64,
    ) -> Result<(), FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(message_id, "message_id")?;
        for g in grantees {
            validate_actor_kind(&g.kind)?;
            validate_id(&g.id, "grantee_id")?;
        }
        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        for r in refs {
            validate_id(&r.file_id, "file_id")?;
            let exists_row = tx
                .query_one_raw(stmt(
                    "SELECT EXISTS(
                        SELECT 1 FROM pharos_files.channel_files
                        WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND version = $4 AND deleted_at IS NULL
                    ) AS ok",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        r.file_id.clone().into(),
                        r.version.into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?
                .ok_or(FilesMemoryError::Unavailable)?;
            let exists: bool = exists_row.try_get("", "ok").map_err(|_| FilesMemoryError::Unavailable)?;
            if !exists {
                return Err(FilesMemoryError::NotFound);
            }
            tx.execute_raw(stmt(
                "INSERT INTO pharos_files.message_file_refs (tenant_id, channel_id, message_id, file_id, version, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT DO NOTHING",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    message_id.to_owned().into(),
                    r.file_id.clone().into(),
                    r.version.into(),
                    now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
            for g in grantees {
                tx.execute_raw(stmt(
                    "INSERT INTO pharos_files.message_file_grants (
                        tenant_id, channel_id, message_id, file_id, version, grantee_kind, grantee_id, created_at
                    ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                    ON CONFLICT DO NOTHING",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        message_id.to_owned().into(),
                        r.file_id.clone().into(),
                        r.version.into(),
                        g.kind.clone().into(),
                        g.id.clone().into(),
                        now_ms.into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?;
            }
        }
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;
        Ok(())
    }

    pub async fn authorize_file_read(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: i64,
        actor_kind: &str,
        actor_id: &str,
        is_channel_member: bool,
    ) -> Result<ChannelFileRecord, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        validate_actor_kind(actor_kind)?;
        validate_id(actor_id, "actor_id")?;
        let row = self
            .db
            .query_one_raw(stmt(
                "SELECT tenant_id, channel_id, file_id, name, version, blob_id,
                        size_bytes, content_type, sha256, uploader_kind, uploader_id,
                        deleted_at, retention_until, created_at
                 FROM pharos_files.channel_files
                 WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND version = $4",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    file_id.to_owned().into(),
                    version.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?
            .ok_or(FilesMemoryError::NotFound)?;
        let record = pg_row_to_file_record(&row)?;
        if record.deleted_at.is_some() {
            return Err(FilesMemoryError::NotFound);
        }
        if is_channel_member {
            return Ok(record);
        }
        let grant_row = self
            .db
            .query_one_raw(stmt(
                "SELECT EXISTS(
                    SELECT 1 FROM pharos_files.message_file_grants
                    WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3 AND version = $4
                      AND grantee_kind = $5 AND grantee_id = $6
                ) AS ok",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    file_id.to_owned().into(),
                    version.into(),
                    actor_kind.to_owned().into(),
                    actor_id.to_owned().into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?
            .ok_or(FilesMemoryError::Unavailable)?;
        let has_grant: bool = grant_row.try_get("", "ok").map_err(|_| FilesMemoryError::Unavailable)?;
        if has_grant {
            Ok(record)
        } else {
            Err(FilesMemoryError::Denied)
        }
    }

    pub async fn mint_download_token(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        version: Option<i64>,
        actor_kind: &str,
        actor_id: &str,
        is_channel_member: bool,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<SignedDownloadToken, FilesMemoryError> {
        let target = self
            .resolve_active_version(tenant_id, channel_id, file_id, version)
            .await?;
        self.authorize_file_read(
            tenant_id,
            channel_id,
            &target.file_id,
            target.version,
            actor_kind,
            actor_id,
            is_channel_member,
        )
        .await?;
        let mem = rusqlite::Connection::open_in_memory().map_err(|_| FilesMemoryError::Unavailable)?;
        let helper = FilesStore::new(self.config.clone());
        // Reuse exact token format and signing invariants from FilesStore.
        pharos_chat::files_store::ensure_files_memory_schema(&mem)?;
        let _ = mem.execute(
            "INSERT INTO channel_files VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,NULL,NULL,?12)",
            rusqlite::params![
                target.tenant_id,
                target.channel_id,
                target.file_id,
                target.name,
                target.version,
                target.blob_id,
                target.size_bytes,
                target.content_type,
                target.sha256,
                target.uploader_kind,
                target.uploader_id,
                target.created_at
            ],
        );
        helper
            .mint_download_token(
                &mem,
                tenant_id,
                channel_id,
                &target.file_id,
                Some(target.version),
                actor_kind,
                actor_id,
                MembershipResolution::Explicit(true),
                now_ms,
                ttl_ms,
            )
            .map_err(FilesMemoryError::from)
    }

    pub async fn verify_download_token_and_read(
        &self,
        token: &str,
        now_ms: i64,
        is_channel_member: bool,
    ) -> Result<VerifiedFileDownload, FilesMemoryError> {
        let helper = FilesStore::new(self.config.clone());
        let claims = helper.verify_token(token, now_ms)?;
        let record = self
            .authorize_file_read(
                &claims.tenant_id,
                &claims.channel_id,
                &claims.file_id,
                claims.version,
                &claims.actor_kind,
                &claims.actor_id,
                is_channel_member,
            )
            .await?;
        let scope = BlobScope::new(&claims.tenant_id, &claims.channel_id)?;
        let blob_id = BlobId::parse(&record.blob_id)?;
        let bytes = self.blobs.get(&scope, &blob_id)?;
        Ok(VerifiedFileDownload { record, bytes })
    }

    pub async fn delete_file(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
    ) -> Result<DeleteFileResult, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let retention_until = now_ms.saturating_add(self.config.retention_ms);

        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        let rows = tx
            .query_all_raw(stmt(
                "SELECT blob_id FROM pharos_files.channel_files
                 WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    file_id.to_owned().into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        if rows.is_empty() {
            return Err(FilesMemoryError::NotFound);
        }
        let mut unique_blobs = BTreeSet::new();
        for r in &rows {
            let b: String = r.try_get("", "blob_id").map_err(|_| FilesMemoryError::Unavailable)?;
            unique_blobs.insert(b);
        }

        let res = tx
            .execute_raw(stmt(
                "UPDATE pharos_files.channel_files
                 SET deleted_at = COALESCE(deleted_at, $4),
                     retention_until = COALESCE(retention_until, $5)
                 WHERE tenant_id = $1 AND channel_id = $2 AND file_id = $3",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    file_id.to_owned().into(),
                    now_ms.into(),
                    retention_until.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        let deleted_versions = res.rows_affected() as usize;

        let revoked_memories = self
            .revoke_memories_for_file_tx(&tx, tenant_id, channel_id, file_id, now_ms, retention_until)
            .await?;

        let mut enqueued_blobs = 0usize;
        for blob_id in unique_blobs {
            if !pg_blob_has_active_refs(&tx, tenant_id, channel_id, &blob_id).await? {
                let inserted = tx
                    .execute_raw(stmt(
                        "INSERT INTO pharos_files.deleted_blob_gc (tenant_id, channel_id, blob_id, retention_until, deleted_at)
                         VALUES ($1, $2, $3, $4, $5)
                         ON CONFLICT (tenant_id, channel_id, blob_id) DO UPDATE SET
                            retention_until = GREATEST(pharos_files.deleted_blob_gc.retention_until, EXCLUDED.retention_until)",
                        vec![
                            tenant_id.to_owned().into(),
                            channel_id.to_owned().into(),
                            blob_id.into(),
                            retention_until.into(),
                            now_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
                enqueued_blobs += inserted.rows_affected() as usize;
            }
        }
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;
        Ok(DeleteFileResult {
            file_id: file_id.to_owned(),
            deleted_versions,
            revoked_memories,
            enqueued_blobs,
        })
    }

    pub async fn sweep_orphan_blobs(
        &self,
        tenant_id: &str,
        channel_id: &str,
        now_ms: i64,
    ) -> Result<SweepResult, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let scope = BlobScope::new(tenant_id, channel_id)?;

        let gc_rows = self
            .db
            .query_all_raw(stmt(
                "SELECT blob_id, retention_until FROM pharos_files.deleted_blob_gc
                 WHERE tenant_id = $1 AND channel_id = $2",
                vec![tenant_id.to_owned().into(), channel_id.to_owned().into()],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;

        let mut deleted_blobs = 0usize;
        let mut retained_referenced_blobs = 0usize;
        let mut skipped_unexpired_blobs = 0usize;
        let mut handled = BTreeSet::new();

        for row in gc_rows {
            let blob_id_str: String = row.try_get("", "blob_id").map_err(|_| FilesMemoryError::Unavailable)?;
            let retention_until: i64 = row.try_get("", "retention_until").map_err(|_| FilesMemoryError::Unavailable)?;
            handled.insert(blob_id_str.clone());
            if pg_blob_has_active_refs(&self.db, tenant_id, channel_id, &blob_id_str).await? {
                retained_referenced_blobs += 1;
                self.db
                    .execute_raw(stmt(
                        "DELETE FROM pharos_files.deleted_blob_gc
                         WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3",
                        vec![
                            tenant_id.to_owned().into(),
                            channel_id.to_owned().into(),
                            blob_id_str.into(),
                        ],
                    ))
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
                continue;
            }
            if retention_until > now_ms {
                skipped_unexpired_blobs += 1;
                continue;
            }
            let blob_id = BlobId::parse(&blob_id_str)?;
            if !pg_blob_has_active_refs(&self.db, tenant_id, channel_id, &blob_id_str).await? {
                if self.blobs.delete(&scope, &blob_id)? {
                    deleted_blobs += 1;
                }
                self.db
                    .execute_raw(stmt(
                        "DELETE FROM pharos_files.deleted_blob_gc
                         WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3",
                        vec![
                            tenant_id.to_owned().into(),
                            channel_id.to_owned().into(),
                            blob_id_str.into(),
                        ],
                    ))
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
            } else {
                retained_referenced_blobs += 1;
            }
        }

        for blob_id in self.blobs.list_scope(&scope)? {
            let id_str = blob_id.as_str();
            if handled.contains(id_str) {
                continue;
            }
            if pg_blob_has_any_retained_ref(&self.db, tenant_id, channel_id, id_str, now_ms).await? {
                retained_referenced_blobs += 1;
                continue;
            }
            if self.blobs.delete(&scope, &blob_id)? {
                deleted_blobs += 1;
            }
        }

        Ok(SweepResult {
            deleted_blobs,
            retained_referenced_blobs,
            skipped_unexpired_blobs,
        })
    }

    pub async fn create_memory(
        &self,
        req: CreateMemoryRequest,
    ) -> Result<ChannelMemoryRecord, FilesMemoryError> {
        validate_id(&req.tenant_id, "tenant_id")?;
        validate_id(&req.channel_id, "channel_id")?;
        validate_id(&req.scope, "scope")?;
        validate_actor_kind(&req.author_kind)?;
        validate_id(&req.author_id, "author_id")?;
        if let Some(ref mid) = req.memory_id {
            validate_id(mid, "memory_id")?;
        }
        if req.inline_summary.trim().is_empty() || req.inline_summary.len() > 4096 {
            return Err(FilesMemoryError::Invalid("invalid inline summary".into()));
        }
        if req.body.trim().is_empty() {
            return Err(FilesMemoryError::Invalid("empty memory body".into()));
        }
        let source_msgs_json = serde_json::to_string(&req.source_message_ids)
            .map_err(|_| FilesMemoryError::Invalid("invalid source messages".into()))?;
        let source_files_json = serde_json::to_string(&req.source_file_ids)
            .map_err(|_| FilesMemoryError::Invalid("invalid source files".into()))?;

        let blob_scope = BlobScope::new(&req.tenant_id, &req.channel_id)?;
        let blob_ref = self.blobs.put(&blob_scope, req.body.as_bytes())?;
        let blob_id = blob_ref.id.as_str().to_owned();

        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        tx.execute_raw(stmt(
            "SELECT pg_catalog.pg_advisory_xact_lock($1::bigint)",
            vec![scope_lock_key(&req.tenant_id, &req.channel_id).into()],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?;

        let (memory_id, version) = match req.memory_id {
            Some(mid) => {
                let row = tx
                    .query_one_raw(stmt(
                        "SELECT COALESCE(MAX(version), 0)::bigint AS max_v
                         FROM pharos_files.channel_memories
                         WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3",
                        vec![
                            req.tenant_id.clone().into(),
                            req.channel_id.clone().into(),
                            mid.clone().into(),
                        ],
                    ))
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?
                    .ok_or(FilesMemoryError::Unavailable)?;
                let max_v: i64 = row.try_get("", "max_v").map_err(|_| FilesMemoryError::Unavailable)?;
                (mid, max_v + 1)
            }
            None => (Uuid::new_v4().to_string(), 1),
        };

        tx.execute_raw(stmt(
            "INSERT INTO pharos_files.channel_memories (
                tenant_id, channel_id, memory_id, version, scope,
                source_message_ids_json, source_file_ids_json,
                author_kind, author_id, blob_id, inline_summary,
                expires_at, revoked_at, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NULL, $13)",
            vec![
                req.tenant_id.clone().into(),
                req.channel_id.clone().into(),
                memory_id.clone().into(),
                version.into(),
                req.scope.clone().into(),
                source_msgs_json.into(),
                source_files_json.into(),
                req.author_kind.clone().into(),
                req.author_id.clone().into(),
                blob_id.clone().into(),
                req.inline_summary.clone().into(),
                req.expires_at.into(),
                req.now_ms.into(),
            ],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?;
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;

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

    pub async fn list_memories(
        &self,
        tenant_id: &str,
        channel_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ChannelMemoryRecord>, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        let rows = self
            .db
            .query_all_raw(stmt(
                "SELECT m.tenant_id, m.channel_id, m.memory_id, m.version, m.scope,
                        m.source_message_ids_json, m.source_file_ids_json,
                        m.author_kind, m.author_id, m.blob_id, m.inline_summary,
                        m.expires_at, m.revoked_at, m.created_at
                 FROM pharos_files.channel_memories m
                 WHERE m.tenant_id = $1 AND m.channel_id = $2
                   AND m.revoked_at IS NULL
                   AND (m.expires_at IS NULL OR m.expires_at > $3)
                   AND m.version = (
                       SELECT MAX(m2.version) FROM pharos_files.channel_memories m2
                       WHERE m2.tenant_id = m.tenant_id AND m2.channel_id = m.channel_id
                         AND m2.memory_id = m.memory_id AND m2.revoked_at IS NULL
                         AND (m2.expires_at IS NULL OR m2.expires_at > $3)
                   )
                 ORDER BY m.created_at ASC, m.memory_id ASC",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        rows.iter().map(pg_row_to_memory_record).collect()
    }

    pub async fn get_memory(
        &self,
        tenant_id: &str,
        channel_id: &str,
        memory_id: &str,
        version: Option<i64>,
        now_ms: i64,
    ) -> Result<ChannelMemoryRecord, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(memory_id, "memory_id")?;
        let row = match version {
            Some(v) => self
                .db
                .query_one_raw(stmt(
                    "SELECT tenant_id, channel_id, memory_id, version, scope,
                            source_message_ids_json, source_file_ids_json,
                            author_kind, author_id, blob_id, inline_summary,
                            expires_at, revoked_at, created_at
                     FROM pharos_files.channel_memories
                     WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3 AND version = $4
                       AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $5)",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        memory_id.to_owned().into(),
                        v.into(),
                        now_ms.into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?,
            None => self
                .db
                .query_one_raw(stmt(
                    "SELECT tenant_id, channel_id, memory_id, version, scope,
                            source_message_ids_json, source_file_ids_json,
                            author_kind, author_id, blob_id, inline_summary,
                            expires_at, revoked_at, created_at
                     FROM pharos_files.channel_memories
                     WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3
                       AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $4)
                     ORDER BY version DESC LIMIT 1",
                    vec![
                        tenant_id.to_owned().into(),
                        channel_id.to_owned().into(),
                        memory_id.to_owned().into(),
                        now_ms.into(),
                    ],
                ))
                .await
                .map_err(|_| FilesMemoryError::Unavailable)?,
        }
        .ok_or(FilesMemoryError::NotFound)?;

        let mut record = pg_row_to_memory_record(&row)?;
        let blob_scope = BlobScope::new(tenant_id, channel_id)?;
        let blob_id = BlobId::parse(&record.blob_id)?;
        let bytes = self.blobs.get(&blob_scope, &blob_id)?;
        let body = String::from_utf8(bytes)
            .map_err(|_| FilesMemoryError::Unavailable)?;
        record.body = Some(body);
        Ok(record)
    }

    pub async fn revoke_memory(
        &self,
        tenant_id: &str,
        channel_id: &str,
        memory_id: &str,
        now_ms: i64,
    ) -> Result<usize, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(memory_id, "memory_id")?;
        let retention_until = now_ms.saturating_add(self.config.retention_ms);

        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        let rows = tx
            .query_all_raw(stmt(
                "SELECT blob_id FROM pharos_files.channel_memories
                 WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    memory_id.to_owned().into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        if rows.is_empty() {
            return Err(FilesMemoryError::NotFound);
        }
        let mut blobs = Vec::with_capacity(rows.len());
        for r in &rows {
            let b: String = r.try_get("", "blob_id").map_err(|_| FilesMemoryError::Unavailable)?;
            blobs.push(b);
        }
        let updated = tx
            .execute_raw(stmt(
                "UPDATE pharos_files.channel_memories
                 SET revoked_at = COALESCE(revoked_at, $4)
                 WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3 AND revoked_at IS NULL",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    memory_id.to_owned().into(),
                    now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        enqueue_pg_blobs(&tx, tenant_id, channel_id, &blobs, now_ms, retention_until).await?;
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;
        Ok(updated.rows_affected() as usize)
    }

    pub async fn revoke_memories_for_file(
        &self,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
    ) -> Result<usize, FilesMemoryError> {
        validate_id(tenant_id, "tenant_id")?;
        validate_id(channel_id, "channel_id")?;
        validate_id(file_id, "file_id")?;
        let retention_until = now_ms.saturating_add(self.config.retention_ms);
        let tx = self.db.begin().await.map_err(|_| FilesMemoryError::Unavailable)?;
        let count = self
            .revoke_memories_for_file_tx(&tx, tenant_id, channel_id, file_id, now_ms, retention_until)
            .await?;
        tx.commit().await.map_err(|_| FilesMemoryError::Unavailable)?;
        Ok(count)
    }

    async fn revoke_memories_for_file_tx(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: &str,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
        retention_until: i64,
    ) -> Result<usize, FilesMemoryError> {
        let rows = tx
            .query_all_raw(stmt(
                "SELECT memory_id, version, source_file_ids_json, blob_id
                 FROM pharos_files.channel_memories
                 WHERE tenant_id = $1 AND channel_id = $2 AND revoked_at IS NULL",
                vec![tenant_id.to_owned().into(), channel_id.to_owned().into()],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        let mut revoked = 0usize;
        let mut blobs = Vec::new();
        for r in rows {
            let mid: String = r.try_get("", "memory_id").map_err(|_| FilesMemoryError::Unavailable)?;
            let version: i64 = r.try_get("", "version").map_err(|_| FilesMemoryError::Unavailable)?;
            let files_json: String = r.try_get("", "source_file_ids_json").map_err(|_| FilesMemoryError::Unavailable)?;
            let blob_id: String = r.try_get("", "blob_id").map_err(|_| FilesMemoryError::Unavailable)?;
            let file_ids: Vec<String> = serde_json::from_str(&files_json).unwrap_or_default();
            if file_ids.iter().any(|id| id == file_id) {
                let res = tx
                    .execute_raw(stmt(
                        "UPDATE pharos_files.channel_memories
                         SET revoked_at = $5
                         WHERE tenant_id = $1 AND channel_id = $2 AND memory_id = $3 AND version = $4 AND revoked_at IS NULL",
                        vec![
                            tenant_id.to_owned().into(),
                            channel_id.to_owned().into(),
                            mid.into(),
                            version.into(),
                            now_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|_| FilesMemoryError::Unavailable)?;
                revoked += res.rows_affected() as usize;
                blobs.push(blob_id);
            }
        }
        enqueue_pg_blobs(tx, tenant_id, channel_id, &blobs, now_ms, retention_until).await?;
        Ok(revoked)
    }
}

async fn pg_blob_has_active_refs<C: ConnectionTrait>(
    conn: &C,
    tenant_id: &str,
    channel_id: &str,
    blob_id: &str,
) -> Result<bool, FilesMemoryError> {
    let row = conn
        .query_one_raw(stmt(
            "SELECT (
                EXISTS(SELECT 1 FROM pharos_files.channel_files WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3 AND deleted_at IS NULL)
                OR
                EXISTS(SELECT 1 FROM pharos_files.channel_memories WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3 AND revoked_at IS NULL)
            ) AS active",
            vec![
                tenant_id.to_owned().into(),
                channel_id.to_owned().into(),
                blob_id.to_owned().into(),
            ],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?
        .ok_or(FilesMemoryError::Unavailable)?;
    row.try_get("", "active").map_err(|_| FilesMemoryError::Unavailable)
}

async fn pg_blob_has_any_retained_ref<C: ConnectionTrait>(
    conn: &C,
    tenant_id: &str,
    channel_id: &str,
    blob_id: &str,
    now_ms: i64,
) -> Result<bool, FilesMemoryError> {
    if pg_blob_has_active_refs(conn, tenant_id, channel_id, blob_id).await? {
        return Ok(true);
    }
    let row = conn
        .query_one_raw(stmt(
            "SELECT (
                EXISTS(SELECT 1 FROM pharos_files.channel_files WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3 AND (retention_until IS NULL OR retention_until > $4))
                OR
                EXISTS(SELECT 1 FROM pharos_files.deleted_blob_gc WHERE tenant_id = $1 AND channel_id = $2 AND blob_id = $3 AND retention_until > $4)
            ) AS retained",
            vec![
                tenant_id.to_owned().into(),
                channel_id.to_owned().into(),
                blob_id.to_owned().into(),
                now_ms.into(),
            ],
        ))
        .await
        .map_err(|_| FilesMemoryError::Unavailable)?
        .ok_or(FilesMemoryError::Unavailable)?;
    row.try_get("", "retained").map_err(|_| FilesMemoryError::Unavailable)
}

async fn enqueue_pg_blobs(
    tx: &DatabaseTransaction,
    tenant_id: &str,
    channel_id: &str,
    blob_ids: &[String],
    now_ms: i64,
    retention_until: i64,
) -> Result<(), FilesMemoryError> {
    let unique: BTreeSet<&str> = blob_ids.iter().map(String::as_str).collect();
    for blob_id in unique {
        if !pg_blob_has_active_refs(tx, tenant_id, channel_id, blob_id).await? {
            tx.execute_raw(stmt(
                "INSERT INTO pharos_files.deleted_blob_gc (tenant_id, channel_id, blob_id, retention_until, deleted_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (tenant_id, channel_id, blob_id) DO UPDATE SET
                    retention_until = GREATEST(pharos_files.deleted_blob_gc.retention_until, EXCLUDED.retention_until)",
                vec![
                    tenant_id.to_owned().into(),
                    channel_id.to_owned().into(),
                    blob_id.to_owned().into(),
                    retention_until.into(),
                    now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| FilesMemoryError::Unavailable)?;
        }
    }
    Ok(())
}

fn pg_row_to_file_record(
    row: &better_auth::seaorm::sea_orm::QueryResult,
) -> Result<ChannelFileRecord, FilesMemoryError> {
    let e = |_| FilesMemoryError::Unavailable;
    Ok(ChannelFileRecord {
        tenant_id: row.try_get("", "tenant_id").map_err(e)?,
        channel_id: row.try_get("", "channel_id").map_err(e)?,
        file_id: row.try_get("", "file_id").map_err(e)?,
        name: row.try_get("", "name").map_err(e)?,
        version: row.try_get("", "version").map_err(e)?,
        blob_id: row.try_get("", "blob_id").map_err(e)?,
        size_bytes: row.try_get("", "size_bytes").map_err(e)?,
        content_type: row.try_get("", "content_type").map_err(e)?,
        sha256: row.try_get("", "sha256").map_err(e)?,
        uploader_kind: row.try_get("", "uploader_kind").map_err(e)?,
        uploader_id: row.try_get("", "uploader_id").map_err(e)?,
        deleted_at: row.try_get("", "deleted_at").map_err(e)?,
        retention_until: row.try_get("", "retention_until").map_err(e)?,
        created_at: row.try_get("", "created_at").map_err(e)?,
    })
}

fn pg_row_to_memory_record(
    row: &better_auth::seaorm::sea_orm::QueryResult,
) -> Result<ChannelMemoryRecord, FilesMemoryError> {
    let e = |_| FilesMemoryError::Unavailable;
    let src_msgs_raw: String = row.try_get("", "source_message_ids_json").map_err(e)?;
    let src_files_raw: String = row.try_get("", "source_file_ids_json").map_err(e)?;
    Ok(ChannelMemoryRecord {
        tenant_id: row.try_get("", "tenant_id").map_err(e)?,
        channel_id: row.try_get("", "channel_id").map_err(e)?,
        memory_id: row.try_get("", "memory_id").map_err(e)?,
        version: row.try_get("", "version").map_err(e)?,
        scope: row.try_get("", "scope").map_err(e)?,
        source_message_ids: serde_json::from_str(&src_msgs_raw).unwrap_or_default(),
        source_file_ids: serde_json::from_str(&src_files_raw).unwrap_or_default(),
        author_kind: row.try_get("", "author_kind").map_err(e)?,
        author_id: row.try_get("", "author_id").map_err(e)?,
        blob_id: row.try_get("", "blob_id").map_err(e)?,
        inline_summary: row.try_get("", "inline_summary").map_err(e)?,
        expires_at: row.try_get("", "expires_at").map_err(e)?,
        revoked_at: row.try_get("", "revoked_at").map_err(e)?,
        created_at: row.try_get("", "created_at").map_err(e)?,
        body: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_files_schema_ddl_and_grants_cover_all_tables() {
        for table in [
            "pharos_files.channel_files",
            "pharos_files.message_file_refs",
            "pharos_files.message_file_grants",
            "pharos_files.channel_memories",
            "pharos_files.deleted_blob_gc",
        ] {
            assert!(PG_FILES_SCHEMA_DDL.contains(table), "missing {table}");
        }
        let grants = grants_ddl(DEFAULT_APP_ROLE);
        assert!(grants.contains("GRANT USAGE ON SCHEMA pharos_files TO \"pharos_identity_app\""));
        assert!(grants.contains(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA pharos_files TO \"pharos_identity_app\""
        ));
    }
}
