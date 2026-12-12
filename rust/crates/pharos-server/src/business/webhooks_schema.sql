-- Channel webhooks, usage windows, audit, delivery events and cron routines.
CREATE SCHEMA pharos_webhooks;
REVOKE ALL ON SCHEMA pharos_webhooks FROM PUBLIC;
CREATE TABLE pharos_webhooks.manifest (
 format_version integer NOT NULL CHECK(format_version=2),
 identity_nonce uuid NOT NULL,
 identity_database text NOT NULL,
 owner_role text NOT NULL,
 app_role text NOT NULL
);
CREATE TABLE pharos_webhooks.channel_webhooks (
 tenant_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL,
 hook_id text COLLATE "C" PRIMARY KEY NOT NULL,
 name text NOT NULL,
 auth_mode text NOT NULL,
 secret_nonce bytea NOT NULL,
 secret_ciphertext bytea NOT NULL,
 max_body_bytes bigint NOT NULL,
 rate_per_minute bigint NOT NULL,
 daily_limit bigint NOT NULL,
 enabled boolean NOT NULL,
 created_by text COLLATE "C" NOT NULL,
 revoked_at bigint,
 created_at bigint NOT NULL
);
CREATE INDEX idx_pharos_webhooks_tc ON pharos_webhooks.channel_webhooks (tenant_id, channel_id, created_at);
CREATE TABLE pharos_webhooks.webhook_usage_windows (
 tenant_id text COLLATE "C" NOT NULL,
 hook_id text COLLATE "C" NOT NULL,
 window_minute bigint NOT NULL,
 minute_count bigint NOT NULL,
 day_utc bigint NOT NULL,
 day_count bigint NOT NULL,
 PRIMARY KEY (tenant_id, hook_id)
);
CREATE TABLE pharos_webhooks.webhook_audit (
 seq bigserial PRIMARY KEY,
 tenant_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL,
 hook_id text COLLATE "C" NOT NULL,
 actor_principal text COLLATE "C",
 event_type text NOT NULL,
 event_id text COLLATE "C",
 created_at bigint NOT NULL
);
CREATE INDEX idx_pharos_webhooks_audit_tch ON pharos_webhooks.webhook_audit (tenant_id, channel_id, hook_id, seq);
CREATE TABLE pharos_webhooks.webhook_events (
 tenant_id text COLLATE "C" NOT NULL,
 hook_id text COLLATE "C" NOT NULL,
 event_id text COLLATE "C" NOT NULL,
 delivery_id text COLLATE "C" NOT NULL,
 status text NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY (tenant_id, hook_id, event_id)
);
CREATE INDEX idx_pharos_webhooks_events_delivery ON pharos_webhooks.webhook_events (tenant_id, hook_id, delivery_id, created_at);
CREATE TABLE pharos_webhooks.channel_routines (
 tenant_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL,
 routine_id text COLLATE "C" PRIMARY KEY NOT NULL,
 name text NOT NULL,
 trigger_kind text NOT NULL,
 trigger_ref text COLLATE "C",
 cron_expr text,
 timezone text NOT NULL,
 instruction text NOT NULL,
 enabled boolean NOT NULL,
 next_run_at_ms bigint,
 last_run_at_ms bigint,
 created_by text COLLATE "C" NOT NULL,
 created_at bigint NOT NULL
);
CREATE INDEX idx_pharos_webhooks_routines_due ON pharos_webhooks.channel_routines (tenant_id, trigger_kind, enabled, next_run_at_ms);
CREATE TABLE pharos_webhooks.routine_claims (
 tenant_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL,
 routine_id text COLLATE "C" NOT NULL,
 slot_ms bigint NOT NULL CHECK(slot_ms>0),
 payload text NOT NULL,
 digest text NOT NULL CHECK(digest ~ '^[0-9a-f]{64}$'),
 state text NOT NULL CHECK(state IN ('pending','admitted','cancelled')),
 created_at bigint NOT NULL,
 admitted_at bigint,
 PRIMARY KEY(tenant_id,routine_id,slot_ms),
 CHECK((state IN ('pending','cancelled') AND admitted_at IS NULL) OR (state='admitted' AND admitted_at IS NOT NULL))
);
CREATE INDEX idx_pharos_webhooks_claims_due ON pharos_webhooks.routine_claims (tenant_id,channel_id,state,slot_ms);
