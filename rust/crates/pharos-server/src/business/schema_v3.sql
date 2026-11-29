-- Draft only. Owner-only, exclusive reviewed migration; do not execute automatically.
CREATE SCHEMA pharos_business;
REVOKE ALL ON SCHEMA pharos_business FROM PUBLIC;
CREATE TABLE pharos_business.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton), format_version integer NOT NULL CHECK(format_version=3),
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
 principal_id text COLLATE "C" NOT NULL, membership_id text COLLATE "C" NOT NULL, role text NOT NULL CHECK(role IN ('owner','member')),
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
 thread_id text COLLATE "C", body text NOT NULL, reply_id text COLLATE "C", author_principal text NOT NULL, author_membership text NOT NULL, commit_cursor bigint NOT NULL CHECK(commit_cursor>0),
 PRIMARY KEY(tenant_id,channel_id,message_id), UNIQUE(tenant_id,channel_id,commit_cursor), FOREIGN KEY(tenant_id,channel_id) REFERENCES pharos_business.channels(tenant_id,channel_id),
 FOREIGN KEY(tenant_id,channel_id,thread_id) REFERENCES pharos_business.threads(tenant_id,channel_id,thread_id),
 FOREIGN KEY(tenant_id,channel_id,reply_id) REFERENCES pharos_business.messages(tenant_id,channel_id,message_id)
);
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
