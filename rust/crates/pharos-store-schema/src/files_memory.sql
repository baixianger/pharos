CREATE TABLE IF NOT EXISTS channel_files (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    file_id TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    blob_id TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    content_type TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    uploader_kind TEXT NOT NULL,
    uploader_id TEXT NOT NULL,
    deleted_at INTEGER,
    retention_until INTEGER,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, file_id, version),
    UNIQUE (tenant_id, channel_id, name, version)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_channel_files_blob
    ON channel_files (tenant_id, channel_id, blob_id);

CREATE TABLE IF NOT EXISTS message_file_refs (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    file_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, message_id, file_id, version)
) STRICT;

CREATE TABLE IF NOT EXISTS message_file_grants (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    file_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    grantee_kind TEXT NOT NULL,
    grantee_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, message_id, file_id, version, grantee_kind, grantee_id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_message_file_grants_lookup
    ON message_file_grants (tenant_id, channel_id, file_id, version, grantee_kind, grantee_id);

CREATE TABLE IF NOT EXISTS channel_memories (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    scope TEXT NOT NULL,
    source_message_ids_json TEXT NOT NULL,
    source_file_ids_json TEXT NOT NULL,
    author_kind TEXT NOT NULL,
    author_id TEXT NOT NULL,
    blob_id TEXT NOT NULL,
    inline_summary TEXT NOT NULL,
    expires_at INTEGER,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, memory_id, version)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_channel_memories_blob
    ON channel_memories (tenant_id, channel_id, blob_id);

CREATE TABLE IF NOT EXISTS deleted_blob_gc (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    blob_id TEXT NOT NULL,
    retention_until INTEGER NOT NULL,
    deleted_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, channel_id, blob_id)
) STRICT;
