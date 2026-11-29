//! RFC-007 Phase 0 on-disk schema contracts.
//!
//! Declares schema version, path conventions, table names, and SQL DDL for the
//! tables every stream may assume. Streams must not invent alternate table
//! names; schema changes require a Phase 0.x bump.

use serde::{Deserialize, Serialize};

mod chat_migration;
pub mod node_local;
pub use chat_migration::{
    CHAT_CONTRACTS_VERSION, CHAT_SCHEMA_VERSION, CHAT_V3_DDL, LEGACY_CAPABILITY_REVOCATION,
    migrate_chat_v3,
};

/// Shared Node pairing receipt and redo tables.
pub const PAIRING_RECEIPTS_DDL: &str = include_str!("pairing_receipts.sql");

/// Additive Channel files, grants, memories, and orphan blob GC tables.
/// Initialized idempotently without bumping `SCHEMA_VERSION` or SQLite `user_version`.
pub const FILES_MEMORY_DDL: &str = include_str!("files_memory.sql");

/// Persistence contract freeze. RPC/API patches may advance independently;
/// typed Session controls add no tables or migration to this schema.
pub const CONTRACTS_VERSION: &str = "0.2.0";

/// Monotonic on-disk schema integer. Bump with every incompatible DDL change.
pub const SCHEMA_VERSION: u32 = 3;

/// Filename of the schema migrations bookkeeping table.
pub const MIGRATIONS_TABLE: &str = "schema_migrations";

// ---------------------------------------------------------------------------
// Path conventions (relative to a Host data-dir)
// ---------------------------------------------------------------------------

pub mod paths {
    /// Default relative Runtime registry directory.
    pub const RUNTIME_DIR: &str = "runtime";
    /// Default relative mesh/replica SQLite directory.
    pub const MESH_DIR: &str = "mesh";
    /// Replica SQLite file name inside `MESH_DIR`.
    pub const REPLICA_DB: &str = "replica.sqlite3";
    /// Runtime registry JSON (existing pharos-meshd layout).
    pub const RUNTIME_REGISTRY: &str = "runtime/registry.json";
    /// Static Web UI root served by S4.
    /// Production static root relative to the repo (Vite `apps/web` build output).
    pub const WEBUI_DIR: &str = "apps/web/dist";
    /// Human-proxy request drop directory (tests use pharos-msg-test mirror).
    pub const HUMAN_REQUESTS_DIR: &str = "human-requests";
    /// Right-panel session-surface store root inside the Host data dir
    /// (REPORT §5.6; a file tree — no SQL table, no schema migration).
    pub const SURFACES_DIR: &str = "surfaces";
    /// Durable session lifecycle SQLite DB inside `MESH_DIR` (schema v2, P13).
    pub const SESSION_LIFECYCLE_DB: &str = "session-lifecycle.sqlite3";
}

/// Right-panel `SurfaceStore` file-tree contract (REPORT §5.6).
///
/// Additive to [`SCHEMA_VERSION`] = 1: the surface store is a per-session file
/// tree under [`paths::SURFACES_DIR`], not a SQL table, so no DDL/migration bump
/// is required (the report explicitly allows this). Retention caps are part of the
/// contract because eviction must be visible (`truncated: true`), never silent.
pub mod surface_store {
    /// Layout/file-name version of `<surfaces>/index.json`.
    pub const INDEX_VERSION: u32 = 1;
    /// Layout version of `<surfaces>/<sessionId>/artifacts.json`.
    pub const ARTIFACTS_VERSION: u32 = 1;
    /// Layout version of `<surfaces>/<sessionId>/terminal/index.json`.
    pub const TERMINAL_INDEX_VERSION: u32 = 1;
    /// Layout version of `<surfaces>/<sessionId>/commands/commands.json`.
    pub const COMMANDS_INDEX_VERSION: u32 = 1;
    /// Snapshot schema version this store writes
    /// (`pharos_protocol::session_surface::SESSION_SURFACE_CONTRACT_VERSION`).
    pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

    /// File name of the store index inside [`super::paths::SURFACES_DIR`].
    pub const INDEX_FILE: &str = "index.json";
    /// Artifact manifest file name inside one session directory.
    pub const ARTIFACTS_FILE: &str = "artifacts.json";
    /// Content-addressed blob directory (sha256 file names).
    pub const BLOBS_DIR: &str = "blobs";
    /// Unified-diff directory (`<artifactId>.patch`).
    pub const DIFFS_DIR: &str = "diffs";
    /// Terminal ring-buffer directory (`<streamId>.bin` + `index.json`).
    pub const TERMINAL_DIR: &str = "terminal";
    /// Terminal stream index file name inside [`TERMINAL_DIR`].
    pub const TERMINAL_INDEX_FILE: &str = "index.json";
    /// Command-log directory (`<commandId>.log` + `commands.json`).
    pub const COMMANDS_DIR: &str = "commands";
    /// Command log index file name inside [`COMMANDS_DIR`].
    pub const COMMANDS_INDEX_FILE: &str = "commands.json";

    /// Retention cap: artifact blobs kept per session (128 MiB, REPORT §5.6).
    pub const MAX_ARTIFACT_BYTES_PER_SESSION: u64 = 128 * 1024 * 1024;
    /// Retention cap: retained terminal bytes per stream (2 MiB, REPORT §5.6).
    pub const MAX_TERMINAL_BYTES_PER_STREAM: u64 = 2 * 1024 * 1024;
    /// Retention cap: live terminal streams per session (REPORT §5.6: 50).
    pub const MAX_TERMINAL_STREAMS: usize = 50;
    /// Retention cap: command logs per session (REPORT §5.6: 2000).
    pub const MAX_COMMANDS: usize = 2000;
    /// Retention cap: retained output bytes per command log (host default, 1 MiB).
    pub const MAX_COMMAND_OUTPUT_BYTES: u64 = 1024 * 1024;
}

/// Well-known absolute config paths (Host-local, never logged with secrets).
pub mod host_config {
    pub const HUMAN_PROXY_WEBHOOK_ENV: &str = ".config/pharos/human-proxy-webhook.env";
}

// ---------------------------------------------------------------------------
// Table names (S1 Thread, S2 Session/HITL/Goals, S3 Replica, Runtime)
// ---------------------------------------------------------------------------

pub mod tables {
    pub const SCHEMA_MIGRATIONS: &str = "schema_migrations";
    // S3 / Thread durable mailbox
    pub const ROOMS: &str = "rooms";
    pub const MEMBERSHIPS: &str = "memberships";
    pub const MESSAGES: &str = "messages";
    pub const ATTACHMENTS: &str = "attachments";
    pub const TRUST_GROUPS: &str = "trust_groups";
    pub const DEVICE_IDENTITY: &str = "device_identity";
    // Runtime (may remain JSON initially; SQL names reserved for cutover)
    pub const DRIVERS: &str = "drivers";
    pub const CONVERSATIONS: &str = "conversations";
    pub const DELIVERIES: &str = "deliveries";
    // S2
    pub const SESSION_BINDINGS: &str = "session_bindings";
    pub const SESSION_GOALS: &str = "session_goals";
    pub const SESSION_TODOS: &str = "session_todos";
    pub const APPROVALS: &str = "approvals";
    pub const SESSION_LIFECYCLE: &str = "session_lifecycle";
    pub const DISCOVERED_SESSIONS: &str = "discovered_sessions";
    pub const SESSION_METADATA: &str = "session_metadata";
    pub const SESSION_QUEUE: &str = "session_queue";
    pub const THREAD_KANBAN_CARDS: &str = "thread_kanban_cards";
    pub const CHANNEL_KANBAN_CARDS: &str = "channel_kanban_cards";
    // Projects (daemon-owned per RFC-007 Q8 default)
    pub const PROJECTS: &str = "projects";
    pub const PROJECT_CHECKOUTS: &str = "project_checkouts";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaMeta {
    pub contracts_version: String,
    pub schema_version: u32,
}

impl SchemaMeta {
    pub fn phase0() -> Self {
        Self {
            contracts_version: CONTRACTS_VERSION.to_string(),
            schema_version: SCHEMA_VERSION,
        }
    }
}

/// Historical SQL migrations through v2. Schema v3 is procedural; shared
/// chat/replica consumers must call `migrate_chat_v3`, never replay this list.
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "phase0_core",
        sql: PHASE0_DDL,
    },
    Migration {
        version: 2,
        name: "session_lifecycle",
        sql: SESSION_LIFECYCLE_DDL,
    },
];

/// Additive schema v2 migration: durable session archive/tombstone/idempotency table.
pub const SESSION_LIFECYCLE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS session_lifecycle (
    session_id          TEXT PRIMARY KEY NOT NULL,
    machine_id          TEXT NOT NULL DEFAULT '',
    agent_type          TEXT NOT NULL DEFAULT '',
    archived            INTEGER NOT NULL DEFAULT 0,
    archived_at         TEXT,
    deleted             INTEGER NOT NULL DEFAULT 0,
    deleted_at          TEXT,
    origin              TEXT NOT NULL DEFAULT 'provider',
    provider_ref        TEXT,
    idempotency_key     TEXT,
    request_fingerprint TEXT,
    response_json       TEXT,
    updated_at          TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_lifecycle_archived ON session_lifecycle(archived);
CREATE INDEX IF NOT EXISTS idx_session_lifecycle_deleted  ON session_lifecycle(deleted);

CREATE TABLE IF NOT EXISTS discovered_sessions (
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
    resume_command TEXT,
    resume_command_known INTEGER NOT NULL DEFAULT 0 CHECK(resume_command_known IN (0,1)),
    PRIMARY KEY (agent, machine_id, native_id)
);

CREATE INDEX IF NOT EXISTS idx_discovered_sessions_machine ON discovered_sessions(machine_id, updated_at);

CREATE TABLE IF NOT EXISTS session_metadata (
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

CREATE TABLE IF NOT EXISTS session_queue (
    item_id       TEXT PRIMARY KEY NOT NULL,
    session_id    TEXT NOT NULL,
    text          TEXT NOT NULL,
    position      INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_queue_session ON session_queue(session_id, position, created_at_ms);

CREATE TABLE IF NOT EXISTS thread_kanban_cards (
    card_id            TEXT PRIMARY KEY NOT NULL,
    thread_id          TEXT NOT NULL,
    title              TEXT NOT NULL,
    status             TEXT NOT NULL,
    assignee_member_id TEXT,
    session_id         TEXT,
    blocker_reason     TEXT,
    position           INTEGER NOT NULL,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_thread_kanban_thread ON thread_kanban_cards(thread_id, status, position, created_at_ms);
"#;

/// Canonical DDL streams may apply. Implementations must not rename columns
/// without a schema_version bump.
pub const PHASE0_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS rooms (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    created_at REAL NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS memberships (
    id TEXT PRIMARY KEY NOT NULL,
    room_id TEXT NOT NULL,
    member_id TEXT NOT NULL,
    nick TEXT NOT NULL,
    kind TEXT,
    deleted INTEGER NOT NULL DEFAULT 0,
    UNIQUE(room_id, member_id)
);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY NOT NULL,
    room_id TEXT NOT NULL,
    author_member_id TEXT,
    author_nick TEXT NOT NULL,
    text TEXT NOT NULL,
    ts REAL NOT NULL,
    reply_to_message_id TEXT,
    target_member_ids_json TEXT NOT NULL DEFAULT '[]',
    attachments_json TEXT NOT NULL DEFAULT '[]'
);

CREATE INDEX IF NOT EXISTS idx_messages_room_ts ON messages(room_id, ts);

CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    content_type TEXT,
    size_bytes INTEGER,
    blob_path TEXT NOT NULL,
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS trust_groups (
    id TEXT PRIMARY KEY NOT NULL,
    membership_epoch INTEGER NOT NULL DEFAULT 0,
    meta_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS device_identity (
    device_id TEXT PRIMARY KEY NOT NULL,
    public_key_pem TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS drivers (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    capabilities_json TEXT NOT NULL DEFAULT '[]',
    last_seen_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY NOT NULL,
    driver_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    member_id TEXT,
    vendor_session_id TEXT,
    state_json TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS session_bindings (
    thread_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    member_id TEXT NOT NULL,
    nickname TEXT NOT NULL,
    PRIMARY KEY (thread_id, session_id)
);

CREATE TABLE IF NOT EXISTS session_goals (
    session_id TEXT PRIMARY KEY NOT NULL,
    objective TEXT NOT NULL,
    status TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS session_todos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    text TEXT NOT NULL,
    status TEXT NOT NULL,
    priority TEXT,
    position INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_session_todos_session ON session_todos(session_id, position);

CREATE TABLE IF NOT EXISTS approvals (
    approval_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    available_choices_json TEXT,
    raw_vendor_json TEXT,
    resolved INTEGER NOT NULL DEFAULT 0,
    decision TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    project_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    project_path TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS project_checkouts (
    host_device_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    checkout_path TEXT NOT NULL,
    PRIMARY KEY (host_device_id, project_id)
);
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_sqlite_contains_wal_reset_fix() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let (version, source_id): (String, String) = conn
            .query_row("SELECT sqlite_version(), sqlite_source_id()", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        println!("linked SQLite {version}; source id {source_id}");
        assert!(
            rusqlite::version_number() >= 3_051_003,
            "linked SQLite {version} predates the WAL-reset fix ({source_id})"
        );
    }

    #[test]
    fn phase0_meta() {
        let meta = SchemaMeta::phase0();
        assert_eq!(meta.contracts_version, "0.2.0");
        assert_eq!(meta.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn surface_store_contract_is_additive_file_tree() {
        // A file tree under the Host data dir: no migration needed for surfaces/.
        assert_eq!(paths::SURFACES_DIR, "surfaces");
        assert_eq!(paths::SESSION_LIFECYCLE_DB, "session-lifecycle.sqlite3");
        assert_eq!(surface_store::INDEX_FILE, "index.json");
        assert_eq!(
            surface_store::MAX_TERMINAL_BYTES_PER_STREAM,
            2 * 1024 * 1024
        );
        assert_eq!(
            surface_store::MAX_ARTIFACT_BYTES_PER_SESSION,
            128 * 1024 * 1024
        );
        assert_eq!(surface_store::MAX_TERMINAL_STREAMS, 50);
        assert_eq!(surface_store::MAX_COMMANDS, 2000);
        assert_eq!(surface_store::SNAPSHOT_SCHEMA_VERSION, 1);
    }

    #[test]
    fn migrations_cover_schema_version() {
        assert_eq!(SCHEMA_VERSION, 3);
        assert_eq!(MIGRATIONS.len(), 2);
        assert_eq!(MIGRATIONS[0].version, 1);
        assert_eq!(MIGRATIONS[1].version, 2);
        assert_eq!(CHAT_SCHEMA_VERSION, SCHEMA_VERSION);
        assert!(PHASE0_DDL.contains("CREATE TABLE IF NOT EXISTS messages"));
        assert!(PHASE0_DDL.contains("CREATE TABLE IF NOT EXISTS deliveries"));
        assert!(PHASE0_DDL.contains("CREATE TABLE IF NOT EXISTS session_goals"));
        assert!(SESSION_LIFECYCLE_DDL.contains("CREATE TABLE IF NOT EXISTS session_lifecycle"));
        assert!(SESSION_LIFECYCLE_DDL.contains("CREATE TABLE IF NOT EXISTS thread_kanban_cards"));
    }

    #[test]
    fn files_memory_ddl_is_additive_and_idempotent() {
        assert_eq!(SCHEMA_VERSION, 3);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(FILES_MEMORY_DDL).unwrap();
        conn.execute_batch(FILES_MEMORY_DDL).unwrap();
        for table in [
            "channel_files",
            "message_file_refs",
            "message_file_grants",
            "channel_memories",
            "deleted_blob_gc",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(exists, "missing table {table}");
        }
    }
}
