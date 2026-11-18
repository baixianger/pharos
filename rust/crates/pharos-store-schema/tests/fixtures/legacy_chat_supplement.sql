CREATE TABLE IF NOT EXISTS thread_migrations (name TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS thread_session_hook_events (
                session_id TEXT NOT NULL,
                sequence INTEGER NOT NULL,
                event_id TEXT NOT NULL,
                payload_hash TEXT NOT NULL,
                application_state TEXT NOT NULL CHECK(application_state IN ('pending','applied','failed')),
                PRIMARY KEY(session_id,event_id),
                UNIQUE(session_id,sequence)
            );
            CREATE TABLE IF NOT EXISTS thread_wake_deliveries (
                thread_id TEXT NOT NULL,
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
                PRIMARY KEY (thread_id, message_id, member_id)
            );
            CREATE INDEX IF NOT EXISTS thread_wake_by_session
                ON thread_wake_deliveries(session_id, state);
            CREATE TABLE IF NOT EXISTS thread_member_bindings (
                thread_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                host_id TEXT NOT NULL DEFAULT 'local',
                provider TEXT NOT NULL DEFAULT '',
                session_id TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_at REAL NOT NULL,
                PRIMARY KEY (thread_id, member_id)
            );
            CREATE TABLE IF NOT EXISTS thread_binding_epochs (
                thread_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                version INTEGER NOT NULL,
                PRIMARY KEY(thread_id, member_id)
            );
            CREATE TABLE IF NOT EXISTS thread_auto_chains (
                chain_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                origin_message_id TEXT NOT NULL,
                max_hops INTEGER NOT NULL,
                used_hops INTEGER NOT NULL DEFAULT 0,
                exhausted_reason TEXT,
                created_at REAL NOT NULL,
                updated_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS thread_superagent_configs (
                thread_id TEXT PRIMARY KEY,
                mode TEXT NOT NULL DEFAULT 'none' CHECK (mode IN ('none', 'builtin', 'grokbot')),
                member_id TEXT,
                session_id TEXT,
                host_id TEXT,
                status TEXT NOT NULL DEFAULT 'unconfigured',
                updated_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS thread_github_repos (
                thread_id TEXT NOT NULL,
                github_host TEXT NOT NULL DEFAULT 'github.com',
                repo_id TEXT NOT NULL,
                full_name TEXT NOT NULL,
                installation_id TEXT,
                allowed_events TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at REAL NOT NULL,
                PRIMARY KEY (thread_id, github_host, repo_id)
            );
            CREATE TABLE IF NOT EXISTS github_webhook_deliveries (
                delivery_id TEXT PRIMARY KEY,
                github_host TEXT NOT NULL,
                repo_id TEXT NOT NULL,
                event_name TEXT NOT NULL,
                payload_json TEXT,
                received_at REAL NOT NULL,
                status TEXT NOT NULL,
                error TEXT
            );
            CREATE TABLE IF NOT EXISTS github_webhook_thread_dispatches (
                delivery_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                status TEXT NOT NULL,
                message_id TEXT,
                error TEXT,
                updated_at REAL NOT NULL,
                PRIMARY KEY (delivery_id, thread_id)
            );
            CREATE TABLE IF NOT EXISTS thread_member_tokens (
                token_hash TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                binding_version INTEGER NOT NULL DEFAULT 0,
                issued_at REAL NOT NULL,
                expires_at REAL NOT NULL,
                revoked_at REAL
            );
            CREATE INDEX IF NOT EXISTS thread_member_tokens_by_member
                ON thread_member_tokens(thread_id, member_id);
            CREATE TABLE IF NOT EXISTS thread_reply_idempotency (
                thread_id TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                as_member TEXT NOT NULL DEFAULT '',
                text_hash TEXT NOT NULL DEFAULT '',
                request_hash TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,
                created_at REAL NOT NULL,
                PRIMARY KEY (thread_id, idempotency_key)
            );
            CREATE TABLE IF NOT EXISTS thread_send_idempotency (
                thread_id TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                sender_id TEXT NOT NULL DEFAULT '',
                text_hash TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,
                created_at REAL NOT NULL,
                PRIMARY KEY (thread_id, idempotency_key)
            );
INSERT INTO thread_member_bindings VALUES ('room-uuid','agent','owner-host','codex','native-session',7,3.0);
INSERT INTO thread_binding_epochs VALUES ('room-uuid','agent',7);
INSERT INTO thread_session_hook_events VALUES ('native-session',19,'event-id','hash','applied');
INSERT INTO thread_auto_chains VALUES ('chain-id','room-uuid','m1',8,3,'approval_required',2.0,3.0);
INSERT INTO thread_wake_deliveries (thread_id,message_id,member_id,session_id,host_id,provider,binding_version,state,error,chain_id,chain_depth,updated_at)
VALUES ('room-uuid','m1','agent','native-session','owner-host','codex',7,'uncertain','submission_unknown','chain-id',3,3.0),
       ('room-uuid','m2','agent','native-session','owner-host','codex',7,'in_flight',NULL,'chain-id',3,4.0);
INSERT INTO thread_member_tokens VALUES ('fixture-hash','room-uuid','agent',7,2.0,9999999999.0,NULL);
INSERT INTO thread_reply_idempotency VALUES ('room-uuid','reply-key','agent','text-hash','request-hash','m2',3.0);
ALTER TABLE thread_send_idempotency ADD COLUMN response_json TEXT;
INSERT INTO thread_send_idempotency VALUES ('room-uuid','send-key','human','text-hash','m1',2.0,'{"message":{"id":"m1","threadId":"A room","text":"main marker"}}');
INSERT INTO thread_github_repos VALUES ('room-uuid','github.com','repo-id','owner/repo',NULL,'[]',1,1.0);
INSERT INTO github_webhook_deliveries VALUES ('delivery-id','github.com','repo-id','issues','{}',2.0,'uncertain','unknown');
INSERT INTO github_webhook_thread_dispatches VALUES ('delivery-id','room-uuid','uncertain','m1','unknown',2.0);
CREATE TABLE IF NOT EXISTS thread_kanban_cards (card_id TEXT PRIMARY KEY,thread_id TEXT NOT NULL,title TEXT NOT NULL,status TEXT NOT NULL,assignee_member_id TEXT,session_id TEXT,blocker_reason TEXT,position INTEGER NOT NULL,created_at_ms INTEGER NOT NULL,updated_at_ms INTEGER NOT NULL);
INSERT INTO thread_kanban_cards VALUES ('card-id','room-uuid','Title','blocked','agent','native-session','approval',0,1,2);

