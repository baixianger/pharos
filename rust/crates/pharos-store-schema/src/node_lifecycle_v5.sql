-- Node-local v4; changes require a versioned migration.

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

CREATE INDEX IF NOT EXISTS idx_session_lifecycle_deleted ON session_lifecycle(deleted);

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

ALTER TABLE session_queue ADD COLUMN state TEXT NOT NULL DEFAULT 'pending';

CREATE TABLE session_turn_history (sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, turn_json TEXT NOT NULL);

CREATE INDEX idx_session_turn_history_session ON session_turn_history(session_id, sequence);
CREATE TABLE session_request_receipts (session_id TEXT NOT NULL, request_id TEXT NOT NULL, fingerprint TEXT NOT NULL, state TEXT NOT NULL, turn_json TEXT, PRIMARY KEY(session_id, request_id));
CREATE TABLE session_interrupt_operations (
 operation_id TEXT PRIMARY KEY NOT NULL,
 session_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 request_fingerprint TEXT NOT NULL,
 body_fingerprint TEXT NOT NULL,
 turn_id TEXT,
 state TEXT NOT NULL CHECK(state IN ('pending','dispatching','dispatched','unknown','terminal')),
 terminal_status TEXT CHECK(terminal_status IN ('cancelled','completed','failed')),
 CHECK((state='pending' AND turn_id IS NULL AND terminal_status IS NULL) OR (state IN ('dispatching','dispatched','unknown') AND turn_id IS NOT NULL AND terminal_status IS NULL) OR (state='terminal' AND turn_id IS NOT NULL AND terminal_status IS NOT NULL)),
 FOREIGN KEY(session_id,request_id) REFERENCES session_request_receipts(session_id,request_id)
);
CREATE UNIQUE INDEX session_interrupt_claim ON session_interrupt_operations(session_id,request_id,turn_id) WHERE turn_id IS NOT NULL;

CREATE TABLE claude_unsubmitted_sessions (session_id TEXT PRIMARY KEY);
CREATE TABLE native_session_bindings (session_id TEXT PRIMARY KEY NOT NULL, provider TEXT NOT NULL, native_id TEXT NOT NULL, home TEXT NOT NULL, source_path TEXT NOT NULL, cwd TEXT NOT NULL);
CREATE TABLE native_queue_receipts (session_id TEXT NOT NULL, request_id TEXT NOT NULL, fingerprint TEXT NOT NULL, binding_hash TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('admitted','queued','unknown')), submission_id TEXT, PRIMARY KEY(session_id,request_id));
