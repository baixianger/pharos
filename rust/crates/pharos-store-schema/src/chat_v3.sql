-- Schema v3. Applied only by migrate_chat_v3, in one transaction.
CREATE TABLE chat_schema_meta (singleton INTEGER PRIMARY KEY CHECK(singleton=1),schema_version INTEGER NOT NULL,contracts_version TEXT NOT NULL);
INSERT INTO chat_schema_meta VALUES (1,3,'0.2.0');
CREATE TABLE channels (id TEXT PRIMARY KEY NOT NULL,title TEXT NOT NULL,created_at REAL NOT NULL,deleted INTEGER NOT NULL DEFAULT 0);
-- Immutable historical lookup for companion lifecycle/JSON binding migrations.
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

CREATE TABLE IF NOT EXISTS github_webhook_deliveries (delivery_id TEXT PRIMARY KEY,github_host TEXT NOT NULL,repo_id TEXT NOT NULL,event_name TEXT NOT NULL,payload_json TEXT,received_at REAL NOT NULL,status TEXT NOT NULL,error TEXT);

-- Replica tombstones use the same authorization invalidation as local removal.
-- Provider-accepted, in-flight and uncertain rows retain their actual state.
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

-- Viewing history is separate from provider delivery/consumption.
CREATE TABLE chat_read_cursors (
 conversation_kind TEXT NOT NULL CHECK(conversation_kind IN ('channel','thread')),
 channel_id TEXT NOT NULL,thread_id TEXT,conversation_id TEXT NOT NULL,member_id TEXT NOT NULL,
 through_rowid INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(conversation_kind,conversation_id,member_id),
 CHECK((conversation_kind='channel' AND conversation_id=channel_id AND thread_id IS NULL) OR (conversation_kind='thread' AND conversation_id=thread_id AND thread_id IS NOT NULL)),
 FOREIGN KEY(channel_id) REFERENCES channels(id),
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id)
);
