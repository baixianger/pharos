-- Frozen v2b schema, captured from the isolated 2026-11-24 browser synthetic fixture. No fixture rows copied.
PRAGMA application_id=1346913096;
PRAGMA user_version=2;
CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    applied_at TEXT NOT NULL
);
CREATE TABLE attachments (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    content_type TEXT,
    size_bytes INTEGER,
    blob_path TEXT NOT NULL,
    created_at REAL NOT NULL
);
CREATE TABLE trust_groups (
    id TEXT PRIMARY KEY NOT NULL,
    membership_epoch INTEGER NOT NULL DEFAULT 0,
    meta_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE device_identity (
    device_id TEXT PRIMARY KEY NOT NULL,
    public_key_pem TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE drivers (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    capabilities_json TEXT NOT NULL DEFAULT '[]',
    last_seen_at TEXT NOT NULL
);
CREATE TABLE conversations (
    id TEXT PRIMARY KEY NOT NULL,
    driver_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    member_id TEXT,
    vendor_session_id TEXT,
    state_json TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE session_goals (
    session_id TEXT PRIMARY KEY NOT NULL,
    objective TEXT NOT NULL,
    status TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE session_todos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    text TEXT NOT NULL,
    status TEXT NOT NULL,
    priority TEXT,
    position INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_session_todos_session ON session_todos(session_id, position);
CREATE TABLE approvals (
    approval_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    available_choices_json TEXT,
    raw_vendor_json TEXT,
    resolved INTEGER NOT NULL DEFAULT 0,
    decision TEXT,
    updated_at TEXT NOT NULL
);
CREATE TABLE projects (
    project_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    project_path TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE project_checkouts (
    host_device_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    checkout_path TEXT NOT NULL,
    PRIMARY KEY (host_device_id, project_id)
);
CREATE TABLE session_lifecycle (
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
CREATE INDEX idx_session_lifecycle_archived ON session_lifecycle(archived);
CREATE INDEX idx_session_lifecycle_deleted  ON session_lifecycle(deleted);
CREATE TABLE discovered_sessions (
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
CREATE INDEX idx_discovered_sessions_machine ON discovered_sessions(machine_id, updated_at);
CREATE TABLE session_metadata (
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
CREATE TABLE session_queue (
    item_id       TEXT PRIMARY KEY NOT NULL,
    session_id    TEXT NOT NULL,
    text          TEXT NOT NULL,
    position      INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_session_queue_session ON session_queue(session_id, position, created_at_ms);
CREATE TABLE chat_schema_meta (singleton INTEGER PRIMARY KEY CHECK(singleton=1),schema_version INTEGER NOT NULL,contracts_version TEXT NOT NULL);
CREATE TABLE channels (id TEXT PRIMARY KEY NOT NULL,title TEXT NOT NULL,created_at REAL NOT NULL,deleted INTEGER NOT NULL DEFAULT 0);
CREATE TABLE chat_legacy_channel_map (legacy_name TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL UNIQUE REFERENCES channels(id));
CREATE TABLE channel_memberships (id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),member_id TEXT NOT NULL,nick TEXT NOT NULL,kind TEXT,deleted INTEGER NOT NULL DEFAULT 0,UNIQUE(channel_id,member_id));
CREATE TABLE channel_projects (channel_id TEXT NOT NULL REFERENCES channels(id),project_id TEXT NOT NULL,PRIMARY KEY(channel_id,project_id));
CREATE TABLE chat_threads (
 id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),title TEXT NOT NULL,root_message_id TEXT,
 default_assignee_member_id TEXT,status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open','archived')),
 created_at REAL NOT NULL,updated_at REAL NOT NULL,
 UNIQUE(channel_id,id),UNIQUE(channel_id,root_message_id),
 FOREIGN KEY(channel_id,root_message_id) REFERENCES chat_messages(channel_id,id)
);
CREATE TABLE thread_participants (channel_id TEXT NOT NULL,thread_id TEXT NOT NULL,member_id TEXT NOT NULL,deleted INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(thread_id,member_id),FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id),FOREIGN KEY(channel_id,member_id) REFERENCES channel_memberships(channel_id,member_id));
CREATE TABLE thread_projects (channel_id TEXT NOT NULL,thread_id TEXT NOT NULL,project_id TEXT NOT NULL,PRIMARY KEY(thread_id,project_id),FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id));
CREATE TABLE chat_messages (
 id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),thread_id TEXT,
 conversation_id TEXT GENERATED ALWAYS AS (COALESCE(thread_id,channel_id)) STORED,
 author_member_id TEXT,author_nick TEXT NOT NULL,text TEXT NOT NULL,ts REAL NOT NULL,
 reply_to_message_id TEXT,target_member_ids_json TEXT NOT NULL DEFAULT '[]',attachments_json TEXT NOT NULL DEFAULT '[]',
 chain_id TEXT,automatic_delivery_reason TEXT,
 UNIQUE(channel_id,id),FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE INDEX chat_messages_by_scope ON chat_messages(channel_id,thread_id,ts);
CREATE TRIGGER chat_root_must_be_main BEFORE INSERT ON chat_threads WHEN NEW.root_message_id IS NOT NULL BEGIN
 SELECT CASE WHEN NOT EXISTS(SELECT 1 FROM chat_messages WHERE id=NEW.root_message_id AND channel_id=NEW.channel_id AND thread_id IS NULL) THEN RAISE(ABORT,'root message must be in parent main stream') END;
END;
CREATE TABLE chat_migrations (name TEXT PRIMARY KEY);
CREATE TABLE chat_session_bindings (conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),conversation_id TEXT NOT NULL,channel_id TEXT NOT NULL,thread_id TEXT,session_id TEXT NOT NULL,member_id TEXT NOT NULL,nickname TEXT NOT NULL,PRIMARY KEY(conversation_kind,conversation_id,session_id));
CREATE TABLE channel_kanban_cards (card_id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),title TEXT NOT NULL,status TEXT NOT NULL,assignee_member_id TEXT,session_id TEXT,blocker_reason TEXT,position INTEGER NOT NULL,created_at_ms INTEGER NOT NULL,updated_at_ms INTEGER NOT NULL);
CREATE TABLE chat_creation_idempotency (kind TEXT NOT NULL,channel_id TEXT NOT NULL,sender_id TEXT NOT NULL,idempotency_key TEXT NOT NULL,request_hash TEXT NOT NULL,entity_id TEXT NOT NULL,response_json TEXT NOT NULL,PRIMARY KEY(kind,channel_id,sender_id,idempotency_key));
CREATE TABLE chat_session_hook_events (
                session_id TEXT NOT NULL,
 conversation_kind TEXT,channel_id TEXT,thread_id TEXT,conversation_id TEXT,member_id TEXT,binding_version INTEGER,
                sequence INTEGER NOT NULL,
                event_id TEXT NOT NULL,
                payload_hash TEXT NOT NULL,
                application_state TEXT NOT NULL CHECK(application_state IN ('pending','applied','failed')),
                PRIMARY KEY(session_id,event_id),
                UNIQUE(session_id,sequence)
            
);
CREATE TABLE chat_wake_deliveries (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,

                conversation_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                host_id TEXT NOT NULL DEFAULT 'local',
                provider TEXT NOT NULL DEFAULT '',
                binding_version INTEGER NOT NULL DEFAULT 1,
                state TEXT NOT NULL CHECK (state IN ('stored', 'pending', 'in_flight', 'uncertain', 'consumed', 'failed', 'completed')),
                error TEXT,
                retry_token TEXT,
                chain_id TEXT,
                chain_depth INTEGER NOT NULL DEFAULT 0,
                updated_at REAL NOT NULL DEFAULT 0,
                consumed_at REAL,
                PRIMARY KEY (conversation_kind, conversation_id, message_id, member_id)
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_member_bindings (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,

                conversation_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                host_id TEXT NOT NULL DEFAULT 'local',
                provider TEXT NOT NULL DEFAULT '',
                session_id TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_at REAL NOT NULL,
                PRIMARY KEY (conversation_kind, conversation_id, member_id)
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_binding_epochs (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,

                conversation_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                version INTEGER NOT NULL,
                PRIMARY KEY(conversation_kind, conversation_id, member_id)
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_auto_chains (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,

                chain_id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                origin_message_id TEXT NOT NULL,
                max_hops INTEGER NOT NULL,
                used_hops INTEGER NOT NULL DEFAULT 0,
                exhausted_reason TEXT,
                created_at REAL NOT NULL,
                updated_at REAL NOT NULL
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_superagent_configs (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,

                conversation_id TEXT NOT NULL,
                mode TEXT NOT NULL DEFAULT 'none' CHECK (mode IN ('none', 'builtin', 'grokbot')),
                member_id TEXT,
                session_id TEXT,
                host_id TEXT,
                status TEXT NOT NULL DEFAULT 'unconfigured',
                updated_at REAL NOT NULL
            ,
 PRIMARY KEY(conversation_kind,conversation_id),
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE channel_github_repos (
                channel_id TEXT NOT NULL,
                github_host TEXT NOT NULL DEFAULT 'github.com',
                repo_id TEXT NOT NULL,
                full_name TEXT NOT NULL,
                installation_id TEXT,
                allowed_events TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at REAL NOT NULL,
                PRIMARY KEY (channel_id, github_host, repo_id)
            ,
 FOREIGN KEY(channel_id) REFERENCES channels(id)
);
CREATE TABLE github_webhook_channel_dispatches (
                delivery_id TEXT NOT NULL,
                channel_id TEXT NOT NULL,
                status TEXT NOT NULL,
                message_id TEXT,
                error TEXT,
                updated_at REAL NOT NULL,
                PRIMARY KEY (delivery_id, channel_id)
            ,
 FOREIGN KEY(channel_id) REFERENCES channels(id)
);
CREATE TABLE chat_member_tokens (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,
 revocation_reason TEXT,
 attempt_message_id TEXT,
 attempt_session_id TEXT,
 attempt_host_id TEXT,
 attempt_provider TEXT,
 attempt_retry_token TEXT,

                token_hash TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                binding_version INTEGER NOT NULL DEFAULT 0,
                issued_at REAL NOT NULL,
                expires_at REAL NOT NULL,
                revoked_at REAL
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_reply_idempotency (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,
 response_json TEXT,
 legacy_response_json TEXT,

                conversation_id TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                as_member TEXT NOT NULL DEFAULT '',
                text_hash TEXT NOT NULL DEFAULT '',
                request_hash TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,
                created_at REAL NOT NULL,
                PRIMARY KEY (conversation_kind, conversation_id, as_member, idempotency_key)
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE TABLE chat_send_idempotency (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,
 thread_id TEXT,
 response_json TEXT,
 legacy_response_json TEXT,

                conversation_id TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                sender_id TEXT NOT NULL DEFAULT '',
                text_hash TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,
                created_at REAL NOT NULL,
                PRIMARY KEY (conversation_kind, conversation_id, sender_id, idempotency_key)
            ,
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE INDEX chat_wake_by_session ON chat_wake_deliveries(session_id,state);
CREATE INDEX chat_tokens_by_scope ON chat_member_tokens(conversation_kind,conversation_id,member_id);
CREATE TABLE github_webhook_deliveries (delivery_id TEXT PRIMARY KEY,github_host TEXT NOT NULL,repo_id TEXT NOT NULL,event_name TEXT NOT NULL,payload_json TEXT,received_at REAL NOT NULL,status TEXT NOT NULL,error TEXT);
CREATE TRIGGER chat_channel_tombstone AFTER UPDATE OF deleted ON channels
WHEN OLD.deleted=0 AND NEW.deleted!=0 BEGIN
 UPDATE chat_wake_deliveries SET state='failed',error='channel_removed',updated_at=CAST(strftime('%s','now') AS REAL) WHERE channel_id=NEW.id AND state='pending';
 UPDATE chat_member_tokens SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='channel_removed' WHERE channel_id=NEW.id AND revoked_at IS NULL;
 DELETE FROM chat_member_bindings WHERE channel_id=NEW.id;
 UPDATE chat_threads SET default_assignee_member_id=NULL WHERE channel_id=NEW.id;
 UPDATE channel_memberships SET deleted=1 WHERE channel_id=NEW.id;
 UPDATE thread_participants SET deleted=1 WHERE channel_id=NEW.id;
 UPDATE chat_superagent_configs SET status='disconnected',updated_at=CAST(strftime('%s','now') AS REAL) WHERE channel_id=NEW.id;
END;
CREATE TABLE chat_read_cursors (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,thread_id TEXT,conversation_id TEXT NOT NULL,member_id TEXT NOT NULL,
 through_rowid INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(conversation_kind,conversation_id,member_id),
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
CREATE VIEW rooms AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS name,NULL AS created_at,NULL AS deleted;
CREATE VIEW memberships AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS room_id,NULL AS member_id,NULL AS nick,NULL AS kind,NULL AS deleted;
CREATE VIEW messages AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS room_id,NULL AS author_member_id,NULL AS author_nick,NULL AS text,NULL AS ts,NULL AS reply_to_message_id,NULL AS target_member_ids_json,NULL AS attachments_json;
CREATE TRIGGER chat_archive_cancels_pending
AFTER UPDATE OF status ON chat_threads WHEN NEW.status='archived'
BEGIN
 UPDATE chat_wake_deliveries
 SET state='failed',error='thread_archived',updated_at=CAST(strftime('%s','now') AS REAL)
 WHERE conversation_kind='thread' AND channel_id=NEW.channel_id
   AND conversation_id=NEW.id AND state='pending';
END;
CREATE TABLE chat_child_read_capabilities (
 token_hash TEXT PRIMARY KEY NOT NULL,
 channel_id TEXT NOT NULL,
 thread_id TEXT NOT NULL,
 member_id TEXT NOT NULL CHECK(member_id!='human'),
 issued_at REAL NOT NULL,
 expires_at REAL NOT NULL,
 revoked_at REAL,
 revocation_reason TEXT,
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id),
 FOREIGN KEY(channel_id,member_id) REFERENCES channel_memberships(channel_id,member_id)
);
CREATE INDEX chat_child_read_by_member
 ON chat_child_read_capabilities(channel_id,thread_id,member_id);
CREATE TRIGGER chat_child_read_membership_removed
AFTER UPDATE OF deleted ON channel_memberships WHEN NEW.deleted!=0
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='parent_membership_removed'
 WHERE channel_id=NEW.channel_id AND member_id=NEW.member_id AND revoked_at IS NULL;
END;
CREATE TRIGGER chat_child_read_channel_removed
AFTER UPDATE OF deleted ON channels WHEN NEW.deleted!=0
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='channel_removed'
 WHERE channel_id=NEW.id AND revoked_at IS NULL;
END;
CREATE TRIGGER chat_child_read_parent_token_revoked
AFTER UPDATE OF revoked_at ON chat_member_tokens
WHEN NEW.conversation_kind='channel' AND NEW.revoked_at IS NOT NULL AND OLD.revoked_at IS NULL
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,NEW.revoked_at),revocation_reason='parent_capability_revoked'
 WHERE channel_id=NEW.channel_id AND member_id=NEW.member_id AND revoked_at IS NULL;
END;
CREATE TABLE pairing_receipts (
    issuer_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    nonce_sha256 BLOB NOT NULL CHECK(length(nonce_sha256) = 32),
    invitation_sha256 BLOB NOT NULL CHECK(length(invitation_sha256) = 32),
    acceptance_sha256 BLOB NOT NULL CHECK(length(acceptance_sha256) = 32),
    trust_group_id TEXT NOT NULL REFERENCES trust_groups(id),
    membership_epoch INTEGER NOT NULL CHECK(membership_epoch > 0),
    peer_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    peer_endpoint_id TEXT NOT NULL,
    peer_public_key_b64 TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK(recorded_at_ms >= 0),
    PRIMARY KEY (issuer_device_id, nonce_sha256)
);
CREATE INDEX idx_pairing_receipts_peer ON pairing_receipts(peer_device_id);
CREATE INDEX idx_pairing_receipts_endpoint ON pairing_receipts(peer_endpoint_id);
CREATE TABLE pairing_joins (
    invitation_sha256 BLOB PRIMARY KEY CHECK(length(invitation_sha256) = 32),
    local_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    plan_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','complete'))
);
CREATE UNIQUE INDEX idx_pairing_join_pending
    ON pairing_joins(local_device_id) WHERE state='pending';
CREATE TABLE pairing_publications (
    issuer_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    invitation_sha256 BLOB NOT NULL CHECK(length(invitation_sha256)=32),
    plan_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','complete')),
    PRIMARY KEY(issuer_device_id,invitation_sha256)
);
CREATE UNIQUE INDEX idx_pairing_publication_pending
    ON pairing_publications(issuer_device_id) WHERE state='pending';
CREATE TABLE hosted_tenant_metadata (tenant_id TEXT PRIMARY KEY NOT NULL) STRICT;
CREATE TABLE hosted_actors (member_key TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, actor_id TEXT NOT NULL, owner_principal_id TEXT NOT NULL, membership_instance TEXT NOT NULL, session_ref TEXT) STRICT;
CREATE TABLE hosted_message_authors (message_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_messages(id),member_key TEXT NOT NULL REFERENCES hosted_actors(member_key),session_ref TEXT) STRICT;
CREATE TABLE hosted_roles (channel_id TEXT NOT NULL REFERENCES channels(id), member_key TEXT NOT NULL REFERENCES hosted_actors(member_key), role TEXT NOT NULL, PRIMARY KEY(channel_id,member_key)) STRICT;
CREATE TABLE hosted_channel_owners (channel_id TEXT PRIMARY KEY NOT NULL REFERENCES channels(id), member_id TEXT NOT NULL) STRICT;
CREATE TABLE hosted_tasks (thread_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_threads(id),channel_id TEXT NOT NULL REFERENCES channels(id),objective TEXT NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,result TEXT,review_policy TEXT NOT NULL) STRICT;
CREATE TABLE hosted_grants (id TEXT NOT NULL,node_id TEXT NOT NULL,owner_principal TEXT NOT NULL,member_key TEXT NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),session_ref TEXT NOT NULL,project_ref TEXT,expires INTEGER NOT NULL,revision INTEGER NOT NULL,enabled INTEGER NOT NULL,PRIMARY KEY(node_id,id)) STRICT;
CREATE TABLE hosted_attempts (operation_id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),channel_id TEXT NOT NULL REFERENCES channels(id),node_id TEXT NOT NULL,grant_id TEXT NOT NULL,grant_revision INTEGER NOT NULL,session_ref TEXT NOT NULL,project_ref TEXT,state TEXT NOT NULL,lease_epoch INTEGER NOT NULL,lease_expires INTEGER NOT NULL,result TEXT) STRICT;
CREATE TABLE hosted_operations (actor TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,result_id TEXT NOT NULL,PRIMARY KEY(actor,key)) STRICT;
CREATE TABLE hosted_reviews (id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),revision INTEGER NOT NULL,result_digest TEXT NOT NULL,actor TEXT NOT NULL,approved INTEGER NOT NULL) STRICT;
CREATE TABLE hosted_outbox_cursors (channel_id TEXT NOT NULL REFERENCES channels(id), consumer_key TEXT NOT NULL, sequence INTEGER NOT NULL, PRIMARY KEY(channel_id,consumer_key)) STRICT;
CREATE TABLE hosted_outbox (sequence INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT NOT NULL, event_kind TEXT NOT NULL, entity_id TEXT NOT NULL, origin_actor TEXT, created_at REAL NOT NULL, UNIQUE(event_kind,entity_id)) STRICT;
CREATE TABLE hosted_cancel_reports (operation_id TEXT PRIMARY KEY NOT NULL REFERENCES hosted_attempts(operation_id), lease_epoch INTEGER NOT NULL, cancel_revision INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('unsupported','uncertain','not_authorized'))) STRICT;
CREATE TABLE human_requests (id TEXT PRIMARY KEY NOT NULL, channel_id TEXT NOT NULL REFERENCES channels(id), thread_id TEXT NOT NULL REFERENCES chat_threads(id), creator TEXT NOT NULL, create_key TEXT NOT NULL, spec TEXT NOT NULL, source_kind TEXT NOT NULL, source_id TEXT NOT NULL, source_revision TEXT NOT NULL, source_hash TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(creator,create_key)) STRICT;
CREATE TABLE human_decisions (id TEXT PRIMARY KEY NOT NULL, request_id TEXT NOT NULL REFERENCES human_requests(id), revision INTEGER NOT NULL, actor TEXT NOT NULL, key TEXT NOT NULL, answer TEXT NOT NULL, delivery TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(actor,key), UNIQUE(request_id,revision)) STRICT;
INSERT INTO chat_schema_meta VALUES (1,3,'0.2.0');
INSERT INTO schema_migrations VALUES (3,'channel_thread_split','2026-11-24T00:00:00Z');
INSERT INTO hosted_tenant_metadata VALUES ('tenant-a');
INSERT INTO channels VALUES ('channel','Preserved',1,0);
INSERT INTO channel_memberships (id,channel_id,member_id,nick,kind) VALUES ('membership','channel','member','Human','human');
INSERT INTO hosted_actors VALUES ('actor','user','member','member','instance',NULL);
INSERT INTO hosted_roles VALUES ('channel','actor','owner');
INSERT INTO chat_threads (id,channel_id,title,created_at,updated_at) VALUES ('thread','channel','Old',1,1);
INSERT INTO chat_messages (id,channel_id,thread_id,author_nick,text,ts) VALUES ('message','channel','thread','Human','History',1);
INSERT INTO hosted_tasks VALUES ('thread','channel','objective','cancel_requested',7,NULL,'required');
INSERT INTO hosted_attempts VALUES ('operation','thread','channel','node','grant',1,'session',NULL,'started',3,42,NULL);
INSERT INTO hosted_cancel_reports VALUES ('operation',3,7,'uncertain');
