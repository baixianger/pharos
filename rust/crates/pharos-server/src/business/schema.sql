-- Draft only. Owner-only, exclusive reviewed migration; do not execute automatically.
CREATE SCHEMA pharos_business;
REVOKE ALL ON SCHEMA pharos_business FROM PUBLIC;
CREATE TABLE pharos_business.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton), format_version integer NOT NULL CHECK(format_version=10),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL, owner_role text NOT NULL, app_role text NOT NULL,
 CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_business.tenant_lifecycle (
 tenant_id text COLLATE "C" PRIMARY KEY, organization_id text COLLATE "C" NOT NULL UNIQUE,
 identity_nonce text NOT NULL, lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0), state text NOT NULL CHECK(state IN ('provisioning','ready','disabled'))
);
CREATE TABLE pharos_business.channels (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL,
 title text NOT NULL, deleted boolean NOT NULL DEFAULT false, next_event bigint NOT NULL DEFAULT 0 CHECK(next_event>=0), created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(tenant_id,channel_id), FOREIGN KEY(tenant_id) REFERENCES pharos_business.tenant_lifecycle(tenant_id)
);
CREATE TABLE pharos_business.channel_members (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL,
 principal_id text COLLATE "C" NOT NULL, membership_id text COLLATE "C" NOT NULL, role text NOT NULL CHECK(role IN ('owner','member','reviewer')),
 active boolean NOT NULL DEFAULT true, lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0), PRIMARY KEY(tenant_id,channel_id,principal_id,membership_id),
 FOREIGN KEY(tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id)
);
CREATE TABLE pharos_business.threads (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL, thread_id text COLLATE "C" NOT NULL,
 title text NOT NULL, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), status text NOT NULL DEFAULT 'open' CHECK(status IN ('open','archived')), lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0), PRIMARY KEY(tenant_id,channel_id,thread_id), FOREIGN KEY(tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id)
);
CREATE TABLE pharos_business.tasks (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL, thread_id text COLLATE "C" NOT NULL,
 objective text NOT NULL, state text NOT NULL CHECK(state IN ('ready','queued','running','awaiting_review','completed','failed','cancel_requested','cancelled','uncertain')),
 revision bigint NOT NULL CHECK(revision>0), result text, review_policy text NOT NULL CHECK(review_policy IN ('required','none')),
 created_cursor bigint NOT NULL CHECK(created_cursor>0), PRIMARY KEY(tenant_id,channel_id,thread_id), UNIQUE(tenant_id,channel_id,created_cursor),
 FOREIGN KEY(tenant_id,channel_id,thread_id) REFERENCES pharos_business.threads(tenant_id,channel_id,thread_id)
);
CREATE TABLE pharos_business.messages (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL, message_id text COLLATE "C" NOT NULL,
 thread_id text COLLATE "C", body text NOT NULL, reply_id text COLLATE "C", author_principal text NOT NULL, author_membership text NOT NULL, author_kind text NOT NULL CHECK(author_kind IN ('human','agent')), author_actor_id text NOT NULL, author_session_ref text, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), CHECK(author_kind='agent' OR (author_kind='human' AND author_actor_id=author_principal)), commit_cursor bigint NOT NULL CHECK(commit_cursor>0),
 client_kind text, client_instance text, node_id text,
 CONSTRAINT messages_origin_check CHECK ((client_kind IS NULL OR client_kind IN ('web','desktop','ios','android','node','unknown')) AND (client_instance IS NULL OR char_length(client_instance) BETWEEN 1 AND 128) AND (node_id IS NULL OR char_length(node_id) BETWEEN 1 AND 256)),
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 PRIMARY KEY(tenant_id,channel_id,message_id), UNIQUE(tenant_id,channel_id,commit_cursor), FOREIGN KEY(tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id),
 FOREIGN KEY(tenant_id,channel_id,thread_id) REFERENCES pharos_business.threads(tenant_id,channel_id,thread_id),
 FOREIGN KEY(tenant_id,channel_id,reply_id) REFERENCES pharos_business.messages(tenant_id,channel_id,message_id)
);
-- A root is an existing message in this exact Channel; the write path also
-- requires it to belong to the Channel main stream, never another Thread.
ALTER TABLE pharos_business.threads ADD COLUMN root_message_id text COLLATE "C";
ALTER TABLE pharos_business.threads ADD CONSTRAINT threads_root_message_fk FOREIGN KEY (tenant_id,channel_id,root_message_id) REFERENCES pharos_business.messages(tenant_id,channel_id,message_id);
ALTER TABLE pharos_business.threads ADD CONSTRAINT threads_root_message_unique UNIQUE (tenant_id,channel_id,root_message_id);
CREATE TABLE pharos_business.receipts (
 tenant_id text COLLATE "C" NOT NULL, principal_id text COLLATE "C" NOT NULL, membership_id text COLLATE "C" NOT NULL,
 operation text COLLATE "C" NOT NULL, scope text COLLATE "C" NOT NULL, request_key text COLLATE "C" NOT NULL,
 fingerprint text NOT NULL, object_id text COLLATE "C" NOT NULL,
 PRIMARY KEY(tenant_id,principal_id,membership_id,operation,scope,request_key),
 FOREIGN KEY(tenant_id) REFERENCES pharos_business.tenant_lifecycle(tenant_id)
);
CREATE TABLE pharos_business.outbox (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL, cursor bigint NOT NULL CHECK(cursor>0),
 kind text NOT NULL, entity_id text COLLATE "C" NOT NULL, origin_principal text COLLATE "C" NOT NULL, origin_membership text COLLATE "C" NOT NULL,
 PRIMARY KEY(tenant_id,channel_id,cursor), FOREIGN KEY(tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id)
);
CREATE INDEX business_messages_thread ON pharos_business.messages(tenant_id,channel_id,thread_id);
CREATE INDEX business_messages_reply ON pharos_business.messages(tenant_id,channel_id,reply_id);

-- Worker candidate: fresh version 4 only. No implicit conversion from version 3.
CREATE TABLE pharos_business.worker_grants (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL,
 grant_id text COLLATE "C" NOT NULL, node_id text COLLATE "C" NOT NULL,
 owner_principal text COLLATE "C" NOT NULL, owner_membership text COLLATE "C" NOT NULL,
 session_ref text COLLATE "C" NOT NULL, project_ref text, expires_at timestamptz NOT NULL,
 revision bigint NOT NULL CHECK(revision>0), enabled boolean NOT NULL, lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 PRIMARY KEY (tenant_id,channel_id,grant_id),
 FOREIGN KEY (tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id)
);
CREATE TABLE pharos_business.worker_attempts (
 tenant_id text COLLATE "C" NOT NULL, operation_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL, thread_id text COLLATE "C" NOT NULL,
 grant_id text COLLATE "C" NOT NULL, node_id text COLLATE "C" NOT NULL, grant_revision bigint NOT NULL CHECK(grant_revision>0),
 session_ref text COLLATE "C" NOT NULL, project_ref text,
 state text NOT NULL CHECK(state IN ('queued','leased','started','completed','failed','uncertain')),
 lease_epoch bigint NOT NULL DEFAULT 0 CHECK(lease_epoch>=0), lease_expires timestamptz,
 result text,
 CHECK ((state='queued' AND lease_epoch=0 AND lease_expires IS NULL) OR (state<>'queued' AND lease_epoch>0 AND lease_expires IS NOT NULL)),
 CHECK ((state IN ('completed','failed') AND result IS NOT NULL) OR state='uncertain' OR (state IN ('queued','leased','started') AND result IS NULL)),
 PRIMARY KEY (tenant_id,operation_id),
 FOREIGN KEY (tenant_id,channel_id,thread_id) REFERENCES pharos_business.tasks(tenant_id,channel_id,thread_id),
 FOREIGN KEY (tenant_id,channel_id,grant_id) REFERENCES pharos_business.worker_grants(tenant_id,channel_id,grant_id)
);
CREATE INDEX business_worker_claim ON pharos_business.worker_attempts(tenant_id,node_id,state);
CREATE TABLE pharos_business.worker_reviews (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL, thread_id text COLLATE "C" NOT NULL,
 revision bigint NOT NULL CHECK(revision>0), result_digest text COLLATE "C" NOT NULL CHECK(result_digest ~ '^[0-9a-f]{64}$'),
 principal_id text COLLATE "C" NOT NULL, membership_id text COLLATE "C" NOT NULL, approved boolean NOT NULL,
 PRIMARY KEY(tenant_id,channel_id,thread_id,revision),
 FOREIGN KEY(tenant_id,channel_id,thread_id) REFERENCES pharos_business.tasks(tenant_id,channel_id,thread_id)
);
