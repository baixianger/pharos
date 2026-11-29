-- Draft only: independently initialized owned schema, no cross-schema foreign keys.
CREATE SCHEMA pharos_human;
CREATE TABLE pharos_human.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
 format_version integer NOT NULL CHECK (format_version=1),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL, app_role text NOT NULL
);
CREATE TABLE pharos_human.requests (
 tenant text NOT NULL, channel text NOT NULL, thread text NOT NULL, id text NOT NULL,
 creator_principal text NOT NULL, creator_membership text NOT NULL,
 creator_agent text NOT NULL, run_id text NOT NULL, operation_id text NOT NULL,
 call_id text NOT NULL, source_hash text NOT NULL CHECK(source_hash ~ '^[0-9a-f]{64}$'),
 intent jsonb NOT NULL, expires_at bigint NOT NULL CHECK(expires_at>0),
 revision bigint NOT NULL DEFAULT 1 CHECK(revision>0),
 state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','decided','expired')),
 CHECK ((intent->>'version'='1') IS TRUE),
 CHECK ((intent->>'threadId'=thread) IS TRUE),
 CHECK ((intent #>> '{source,kind}'='coordinator') IS TRUE),
 CHECK ((intent #>> '{source,id}'=run_id) IS TRUE),
 CHECK ((intent #>> '{source,revision}'=operation_id) IS TRUE),
 CHECK ((intent #>> '{source,hash}'=source_hash) IS TRUE),
 CHECK ((intent #>> '{spec,expiresAt}'=expires_at::text) IS TRUE),
 PRIMARY KEY(tenant,id), UNIQUE(tenant,operation_id), UNIQUE(tenant,run_id,call_id)
);
CREATE TABLE pharos_human.views (
 tenant text NOT NULL, request_id text NOT NULL, reviewer_principal text NOT NULL,
 reviewer_membership text NOT NULL, request_revision bigint NOT NULL,
 source_hash text NOT NULL CHECK(source_hash ~ '^[0-9a-f]{64}$'),
 viewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker),
 PRIMARY KEY(tenant,request_id,reviewer_principal,reviewer_membership,request_revision,source_hash),
 FOREIGN KEY(tenant,request_id) REFERENCES pharos_human.requests(tenant,id)
);
CREATE TABLE pharos_human.decisions (
 tenant text NOT NULL, request_id text NOT NULL, decision_id text NOT NULL,
 reviewer_principal text NOT NULL, reviewer_membership text NOT NULL,
 operation_key text NOT NULL, request_revision bigint NOT NULL, answer jsonb NOT NULL,
 decided_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker),
 PRIMARY KEY(tenant,decision_id), UNIQUE(tenant,decision_id,request_id), UNIQUE(tenant,request_id),
 UNIQUE(tenant,reviewer_principal,operation_key),
 FOREIGN KEY(tenant,request_id) REFERENCES pharos_human.requests(tenant,id)
);
CREATE TABLE pharos_human.outbox (
 seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 tenant text NOT NULL, request_id text NOT NULL, decision_id text,
 event_kind text NOT NULL CHECK(event_kind IN ('request_created','decision_recorded')),
 run_id text NOT NULL, operation_id text NOT NULL, source_hash text NOT NULL,
 CHECK ((event_kind='request_created' AND decision_id IS NULL) OR (event_kind='decision_recorded' AND decision_id IS NOT NULL)),
 delivery text NOT NULL DEFAULT 'pending' CHECK(delivery IN ('pending','delivered')),
 UNIQUE(tenant,request_id,event_kind), UNIQUE(tenant,decision_id),
 FOREIGN KEY(tenant,request_id) REFERENCES pharos_human.requests(tenant,id),
 FOREIGN KEY(tenant,decision_id,request_id) REFERENCES pharos_human.decisions(tenant,decision_id,request_id)
);
