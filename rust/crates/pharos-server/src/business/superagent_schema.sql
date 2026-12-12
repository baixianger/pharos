-- Candidate fresh synthetic schema only. No migration/initializer/catalog/ACL proof.
CREATE SCHEMA pharos_superagent;
CREATE TABLE pharos_superagent.manifest(format_version integer NOT NULL CHECK(format_version=7),identity_nonce uuid NOT NULL,identity_database text NOT NULL,owner_role text NOT NULL,app_role text NOT NULL,PRIMARY KEY(format_version));
CREATE TABLE pharos_superagent.channel(tenant text NOT NULL,channel text NOT NULL,epoch bigint NOT NULL DEFAULT 0 CHECK(epoch>=0),active_run text,PRIMARY KEY(tenant,channel));
CREATE TABLE pharos_superagent.subscription_head(tenant text NOT NULL,id text NOT NULL,lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),PRIMARY KEY(tenant,id));
CREATE TABLE pharos_superagent.subscription(tenant text NOT NULL,id text NOT NULL,version bigint NOT NULL CHECK(version>0),config_revision text NOT NULL,model_config_digest text NOT NULL CHECK(model_config_digest ~ '^[0-9a-f]{64}$'),human_allow_members boolean NOT NULL,human_max_wait_seconds integer NOT NULL CHECK(human_max_wait_seconds BETWEEN 60 AND 604800),state text NOT NULL CHECK(state IN ('active','revoked')),max_steps integer NOT NULL,max_tools integer NOT NULL,budget_ms bigint NOT NULL,channel text NOT NULL,principal text NOT NULL,member text NOT NULL,agent text NOT NULL,model_ref text NOT NULL,PRIMARY KEY(tenant,id,version),FOREIGN KEY(tenant,id) REFERENCES pharos_superagent.subscription_head(tenant,id),FOREIGN KEY(tenant,channel) REFERENCES pharos_superagent.channel(tenant,channel));
CREATE TABLE pharos_superagent.run(tenant text NOT NULL,id text NOT NULL,channel text NOT NULL,subscription_id text NOT NULL,subscription_version bigint NOT NULL CHECK(subscription_version>0),principal text NOT NULL,member text NOT NULL,agent text NOT NULL,model_ref text NOT NULL,config_revision text NOT NULL,model_config_digest text NOT NULL CHECK(model_config_digest ~ '^[0-9a-f]{64}$'),human_allow_members boolean NOT NULL,human_max_wait_seconds integer NOT NULL CHECK(human_max_wait_seconds BETWEEN 60 AND 604800),source_kind text NOT NULL CHECK(source_kind IN ('webhook','channel_main','direct','cron')),source_message_id text,direct_owner text,direct_member text,direct_consent jsonb,CHECK ((source_kind='webhook' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='channel_main' AND source_message_id IS NOT NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='direct' AND source_message_id IS NULL AND direct_owner IS NOT NULL AND direct_member IS NOT NULL AND direct_consent IS NOT NULL AND jsonb_typeof(direct_consent)='object') OR (source_kind='cron' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL)),status text NOT NULL CHECK(status IN ('ready','running','modeling','waiting_human','expired','completed','unknown','failed')),max_steps integer NOT NULL CHECK(max_steps BETWEEN 1 AND 32),max_tools integer NOT NULL CHECK(max_tools BETWEEN 0 AND 64),steps integer NOT NULL DEFAULT 0 CHECK(steps>=0),tools integer NOT NULL DEFAULT 0 CHECK(tools>=0),budget_ms bigint NOT NULL CHECK(budget_ms BETWEEN 1 AND 3600000),created_at timestamptz NOT NULL DEFAULT clock_timestamp(),deadline_at timestamptz NOT NULL,PRIMARY KEY(tenant,id),UNIQUE(tenant,channel,id),FOREIGN KEY(tenant,channel) REFERENCES pharos_superagent.channel(tenant,channel),FOREIGN KEY(tenant,subscription_id,subscription_version) REFERENCES pharos_superagent.subscription(tenant,id,version));
ALTER TABLE pharos_superagent.channel ADD CONSTRAINT active_run_fk FOREIGN KEY(tenant,channel,active_run) REFERENCES pharos_superagent.run(tenant,channel,id);
CREATE TABLE pharos_superagent.run_origins (
 tenant text NOT NULL, run text NOT NULL,
 client_kind text NOT NULL CHECK(client_kind IN ('web','desktop','ios','android','node','unknown')),
 client_instance text, node_id text,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(tenant,run),
 FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id)
);
CREATE TABLE pharos_superagent.message_origins (
 tenant text NOT NULL, channel text NOT NULL, message_id text NOT NULL,
 client_kind text NOT NULL CHECK(client_kind IN ('web','desktop','ios','android','node','unknown')),
 client_instance text, node_id text,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(tenant,channel,message_id)
);
CREATE TABLE pharos_superagent.inbox(tenant text NOT NULL,run text NOT NULL,body text NOT NULL,PRIMARY KEY(tenant,run),FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id));
CREATE TABLE pharos_superagent.message(tenant text NOT NULL,run text NOT NULL,body text NOT NULL,PRIMARY KEY(tenant,run),FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id));
CREATE TABLE pharos_superagent.delivery(tenant text NOT NULL,subscription text NOT NULL,version bigint NOT NULL,delivery text NOT NULL,digest text NOT NULL,event text NOT NULL,fingerprint text NOT NULL,run text NOT NULL,PRIMARY KEY(tenant,subscription,delivery),UNIQUE(tenant,subscription,version,digest),FOREIGN KEY(tenant,subscription,version) REFERENCES pharos_superagent.subscription(tenant,id,version),FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id));

-- Proposal; full catalog and minimal ACL must independently account for it.
CREATE TABLE pharos_superagent.node_effect_intent(
 tenant text NOT NULL,run text NOT NULL,channel text NOT NULL,run_epoch bigint NOT NULL CHECK(run_epoch>0),call_id text NOT NULL,request_fingerprint text NOT NULL,
 operation_id text NOT NULL,node_id text NOT NULL,thread_id text NOT NULL,grant_id text NOT NULL,grant_revision bigint NOT NULL CHECK(grant_revision>0),session_ref text NOT NULL,
 state text NOT NULL CHECK(state IN ('queued','unknown','terminal')),worker_epoch bigint,result_digest text,review_required boolean,CHECK((state='terminal' AND worker_epoch IS NOT NULL AND result_digest IS NOT NULL AND review_required IS NOT NULL) OR (state IN ('queued','unknown') AND worker_epoch IS NULL AND result_digest IS NULL AND review_required IS NULL)),PRIMARY KEY(tenant,run,call_id),UNIQUE(tenant,operation_id),
 FOREIGN KEY(tenant,channel,run) REFERENCES pharos_superagent.run(tenant,channel,id));

CREATE TABLE pharos_superagent.model_turns(tenant text NOT NULL,run text NOT NULL,turn_id text NOT NULL,step integer NOT NULL CHECK(step>0),state text NOT NULL CHECK(state IN ('reserved','applied')),assistant text,PRIMARY KEY(tenant,run,turn_id),UNIQUE(tenant,run,step),FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id),CHECK((state='reserved' AND assistant IS NULL) OR (state='applied' AND assistant IS NOT NULL)));
CREATE TABLE pharos_superagent.model_tools(tenant text NOT NULL,run text NOT NULL,turn_id text NOT NULL,call_id text NOT NULL,ordinal integer NOT NULL CHECK(ordinal>=0),operation_id text NOT NULL,name text NOT NULL,arguments text NOT NULL,state text NOT NULL CHECK(state IN ('pending','dispatched','waiting','terminal','unknown')),result_message text,PRIMARY KEY(tenant,run,call_id),UNIQUE(tenant,operation_id),UNIQUE(tenant,run,call_id,operation_id),UNIQUE(tenant,run,turn_id,ordinal),FOREIGN KEY(tenant,run,turn_id) REFERENCES pharos_superagent.model_turns(tenant,run,turn_id),CHECK((state='terminal' AND result_message IS NOT NULL) OR (state IN ('pending','dispatched','waiting','unknown') AND result_message IS NULL)));

ALTER TABLE pharos_superagent.node_effect_intent ADD CONSTRAINT node_effect_model_call_fk FOREIGN KEY(tenant,run,call_id,operation_id) REFERENCES pharos_superagent.model_tools(tenant,run,call_id,operation_id);

-- Candidate only; requires new catalog/version/ACL measurement before use.
-- Issuance must be restricted to a fixed, authenticated human transaction.
CREATE TABLE pharos_superagent.source_consent (
 tenant text NOT NULL, channel text NOT NULL, id text NOT NULL, version bigint NOT NULL CHECK(version>0),
 agent text NOT NULL, owner_principal text NOT NULL, owner_member text NOT NULL,
 actions text[] NOT NULL, thread_ids text[] NOT NULL, expires_at timestamptz NOT NULL,
 revoked boolean NOT NULL DEFAULT false,
 PRIMARY KEY(tenant,channel,id,version),
 FOREIGN KEY(tenant,channel) REFERENCES pharos_superagent.channel(tenant,channel),
 CHECK(actions <@ ARRAY['publish_message','create_task','create_thread','dispatch_task']::text[]),
 CHECK(cardinality(actions)<=4 AND cardinality(thread_ids)<=32)
);
CREATE TABLE pharos_superagent.source_intent (
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 tenant text NOT NULL, channel text NOT NULL, id text NOT NULL, agent text NOT NULL,
 kind text NOT NULL CHECK(kind IN ('channel_main','direct')),
 actor_principal text NOT NULL, actor_member text NOT NULL,
 source_message text, direct_body text, consent_id text, consent_version bigint,
 PRIMARY KEY(tenant,channel,id),
 FOREIGN KEY(tenant,channel) REFERENCES pharos_superagent.channel(tenant,channel),
 FOREIGN KEY(tenant,channel,consent_id,consent_version) REFERENCES pharos_superagent.source_consent(tenant,channel,id,version),
 CHECK((kind='channel_main' AND source_message IS NOT NULL AND direct_body IS NULL AND consent_id IS NULL AND consent_version IS NULL) OR
       (kind='direct' AND source_message IS NULL AND direct_body IS NOT NULL AND length(direct_body) BETWEEN 1 AND 16384 AND consent_id IS NOT NULL AND consent_version IS NOT NULL))
);
CREATE TABLE pharos_superagent.run_source (
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 tenant text NOT NULL, channel text NOT NULL, run text NOT NULL, intent text NOT NULL,
 PRIMARY KEY(tenant,run), UNIQUE(tenant,channel,intent),
 FOREIGN KEY(tenant,channel,run) REFERENCES pharos_superagent.run(tenant,channel,id),
 FOREIGN KEY(tenant,channel,intent) REFERENCES pharos_superagent.source_intent(tenant,channel,id)
);
CREATE TABLE pharos_superagent.run_thread (
 tenant text NOT NULL, channel text NOT NULL, run text NOT NULL, thread text NOT NULL,
 PRIMARY KEY(tenant,run,thread),
 FOREIGN KEY(tenant,channel,run) REFERENCES pharos_superagent.run(tenant,channel,id)
);
-- No cross-schema FK. Explicit app ACL must forbid UPDATE/DELETE of intent,
-- run_source and run_thread; consent UPDATE is limited to revoked only.
-- Insert only by the authenticated local-human business message transaction,
-- never by a SuperAgent caller. Missing provenance means deny, including guest.
CREATE TABLE pharos_superagent.local_message_provenance (
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 tenant text NOT NULL, channel text NOT NULL, message text NOT NULL,
 principal text NOT NULL, member text NOT NULL,
 PRIMARY KEY(tenant,channel,message)
);
CREATE UNIQUE INDEX source_intent_channel_message_once ON pharos_superagent.source_intent(tenant,channel,agent,source_message) WHERE kind='channel_main';

CREATE TABLE pharos_superagent.memory(tenant text NOT NULL,channel text NOT NULL,key text NOT NULL CHECK(length(key) BETWEEN 1 AND 128),value text NOT NULL CHECK(length(value) BETWEEN 1 AND 8192),updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),updated_by text NOT NULL,PRIMARY KEY(tenant,channel,key),FOREIGN KEY(tenant,channel) REFERENCES pharos_superagent.channel(tenant,channel));
CREATE TABLE pharos_superagent.run_plan(tenant text NOT NULL,run text NOT NULL,ordinal integer NOT NULL CHECK(ordinal>=0),text text NOT NULL CHECK(length(text) BETWEEN 1 AND 512),state text NOT NULL CHECK(state IN ('pending','in_progress','completed')),PRIMARY KEY(tenant,run,ordinal),FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id));
CREATE TABLE pharos_superagent.user_setting(tenant text COLLATE "C" NOT NULL,principal text COLLATE "C" NOT NULL,key text COLLATE "C" NOT NULL CHECK(key IN ('context_compression_percent')),value text NOT NULL,updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),PRIMARY KEY(tenant,principal,key));
