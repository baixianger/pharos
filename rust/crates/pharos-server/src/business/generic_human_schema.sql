-- Independent generic Thread HumanRequest schema; not the coordinator ledger.
CREATE SCHEMA pharos_human_thread;
CREATE TABLE pharos_human_thread.manifest (
 singleton boolean NOT NULL DEFAULT true CONSTRAINT gh_manifest_singleton CHECK(singleton),
 format_version integer NOT NULL CONSTRAINT gh_manifest_version CHECK(format_version=1),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL,
 CONSTRAINT gh_manifest_pk PRIMARY KEY(singleton)
);
CREATE TABLE pharos_human_thread.requests (
 tenant text COLLATE "C" NOT NULL, channel text COLLATE "C" NOT NULL,
 thread text COLLATE "C" NOT NULL, id text COLLATE "C" NOT NULL,
 creator_principal text COLLATE "C" NOT NULL, creator_membership text COLLATE "C" NOT NULL,
 create_key text COLLATE "C" NOT NULL, fingerprint text COLLATE "C" NOT NULL,
 spec jsonb NOT NULL, source_kind text COLLATE "C" NOT NULL CONSTRAINT gh_request_kind CHECK(source_kind='thread'),
 source_id text COLLATE "C" NOT NULL, source_revision text COLLATE "C" NOT NULL,
 source_hash text COLLATE "C" NOT NULL,
 revision bigint NOT NULL DEFAULT 1 CONSTRAINT gh_request_revision CHECK(revision>0),
 state text NOT NULL DEFAULT 'pending' CONSTRAINT gh_request_state CHECK(state IN ('pending','answered')),
 created_at bigint NOT NULL CONSTRAINT gh_request_created CHECK(created_at>0),
 CONSTRAINT gh_request_source_id CHECK(source_id=thread),
 CONSTRAINT gh_request_source_revision CHECK(source_revision='1'),
 CONSTRAINT gh_request_source_hash CHECK(source_hash='thread'),
 CONSTRAINT gh_requests_pk PRIMARY KEY(tenant,id),
 CONSTRAINT gh_requests_create_key UNIQUE(tenant,creator_principal,creator_membership,create_key)
);
CREATE TABLE pharos_human_thread.decisions (
 tenant text COLLATE "C" NOT NULL, request_id text COLLATE "C" NOT NULL,
 id text COLLATE "C" NOT NULL, actor_principal text COLLATE "C" NOT NULL,
 actor_membership text COLLATE "C" NOT NULL, operation_key text COLLATE "C" NOT NULL,
 request_revision bigint NOT NULL CONSTRAINT gh_decision_revision CHECK(request_revision>0),
 answer jsonb NOT NULL, delivery text NOT NULL CONSTRAINT gh_decision_delivery CHECK(delivery IN ('pending','acknowledged')),
 decided_at bigint NOT NULL CONSTRAINT gh_decision_time CHECK(decided_at>0),
 CONSTRAINT gh_decisions_pk PRIMARY KEY(tenant,id),
 CONSTRAINT gh_decisions_request UNIQUE(tenant,request_id),
 CONSTRAINT gh_decisions_operation UNIQUE(tenant,actor_principal,actor_membership,operation_key),
 CONSTRAINT gh_decisions_request_fk FOREIGN KEY(tenant,request_id) REFERENCES pharos_human_thread.requests(tenant,id)
);
