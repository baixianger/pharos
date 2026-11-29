-- Proposed independent namespace; must be installed only by a sealed initializer
-- after checked identity/role/rendezvous and strictly validated physical catalog.
CREATE SCHEMA pharos_agent_registry;
REVOKE ALL ON SCHEMA pharos_agent_registry FROM PUBLIC;
CREATE TABLE pharos_agent_registry.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
 format_version integer NOT NULL CHECK(format_version=1),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL, CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_agent_registry.agents (
 tenant_id text COLLATE "C" NOT NULL, agent_id text COLLATE "C" NOT NULL,
 owner_principal text COLLATE "C" NOT NULL, owner_membership text COLLATE "C" NOT NULL,
 name text NOT NULL, provider text, session_ref text,
 expires_at timestamptz NOT NULL, revoked boolean NOT NULL DEFAULT false,
 token_digest bytea NOT NULL CHECK(octet_length(token_digest)=32),
 lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 PRIMARY KEY(tenant_id,agent_id), UNIQUE(token_digest),
 CHECK(session_ref IS NULL OR provider IS NOT NULL)
);
CREATE TABLE pharos_agent_registry.capabilities (
 tenant_id text COLLATE "C" NOT NULL, agent_id text COLLATE "C" NOT NULL,
 capability text COLLATE "C" NOT NULL CHECK (capability IN ('channel.read','channel.post','task.create','task.dispatch','review.request','feedback.submit')),
 PRIMARY KEY(tenant_id,agent_id,capability),
 FOREIGN KEY(tenant_id,agent_id) REFERENCES pharos_agent_registry.agents(tenant_id,agent_id)
);
-- No cross-schema FK: tenant/channel existence is checked under the same transaction.
CREATE TABLE pharos_agent_registry.channel_memberships (
 tenant_id text COLLATE "C" NOT NULL, channel_id text COLLATE "C" NOT NULL,
 agent_id text COLLATE "C" NOT NULL,
 role text NOT NULL CHECK(role IN ('member','reviewer')),
 active boolean NOT NULL DEFAULT true, lock_marker integer NOT NULL DEFAULT 0 CHECK(lock_marker=0),
 PRIMARY KEY(tenant_id,channel_id,agent_id),
 FOREIGN KEY(tenant_id,agent_id) REFERENCES pharos_agent_registry.agents(tenant_id,agent_id)
);
