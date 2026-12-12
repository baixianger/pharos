-- Tenant model keys and usage. No cross-schema foreign keys; the app role
-- never gets DELETE, and revocation overwrites the ciphertext.
CREATE SCHEMA pharos_model_keys;
CREATE TABLE pharos_model_keys.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
 format_version integer NOT NULL CHECK (format_version=2),
 identity_nonce uuid NOT NULL,
 identity_database text NOT NULL,
 owner_role text NOT NULL,
 app_role text NOT NULL
);
CREATE TABLE pharos_model_keys.keys (
 tenant_id text NOT NULL,
 key_id text NOT NULL,
 provider text NOT NULL,
 label text NOT NULL,
 nonce bytea NOT NULL CHECK (length(nonce)=12),
 ciphertext bytea NOT NULL,
 created_by text NOT NULL,
 created_at bigint NOT NULL,
 revoked_at bigint,
 PRIMARY KEY (tenant_id,key_id)
);
CREATE INDEX keys_tenant_created ON pharos_model_keys.keys (tenant_id,created_at);
CREATE TABLE pharos_model_keys.usage (
 tenant_id text NOT NULL,
 month bigint NOT NULL,
 runs bigint NOT NULL DEFAULT 0,
 turns bigint NOT NULL DEFAULT 0,
 input_tokens bigint NOT NULL DEFAULT 0,
 output_tokens bigint NOT NULL DEFAULT 0,
 PRIMARY KEY (tenant_id,month)
);
CREATE TABLE pharos_model_keys.plans (
 tenant_id text PRIMARY KEY,
 plan text NOT NULL CHECK (plan IN ('free','paid')),
 updated_at bigint NOT NULL
);
CREATE TABLE pharos_model_keys.usage_events (
 tenant_id text NOT NULL,
 run text NOT NULL,
 turn text NOT NULL,
 input_tokens bigint,
 output_tokens bigint,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(tenant_id,run,turn)
);
