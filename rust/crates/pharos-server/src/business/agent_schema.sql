-- Staging-only independent component. No cross-namespace FK: business v4 rejects external RI triggers.
CREATE SCHEMA pharos_agents;
REVOKE ALL ON SCHEMA pharos_agents FROM PUBLIC;
CREATE TABLE pharos_agents.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton), format_version integer NOT NULL CHECK(format_version=2),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL, owner_role text NOT NULL, app_role text NOT NULL,
 CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_agents.credentials (
 tenant_id text COLLATE "C" NOT NULL, agent_id text COLLATE "C" NOT NULL,
 principal_id text COLLATE "C" NOT NULL, membership_id text COLLATE "C" NOT NULL,
 digest bytea NOT NULL CHECK(octet_length(digest)=32), expires_at timestamptz NOT NULL,
 revoked boolean NOT NULL DEFAULT false, lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 PRIMARY KEY(tenant_id,agent_id), UNIQUE(digest)
);
CREATE TABLE pharos_agents.bindings (
 tenant_id text COLLATE "C" NOT NULL, agent_id text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL, model_ref text COLLATE "C" NOT NULL,
 config_revision bigint NOT NULL CHECK(config_revision>0), active boolean NOT NULL DEFAULT true,
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0), channel_post boolean NOT NULL DEFAULT false,
 PRIMARY KEY(tenant_id,agent_id,channel_id),
 FOREIGN KEY(tenant_id,agent_id) REFERENCES pharos_agents.credentials(tenant_id,agent_id)
);
