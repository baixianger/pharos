//! Proposed node ledger DDL; installation requires the independently validated component initializer.
pub(crate) const DDL: &str = r#"
CREATE SCHEMA pharos_nodes;
REVOKE ALL ON SCHEMA pharos_nodes FROM PUBLIC;
CREATE TABLE pharos_nodes.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
 format_version integer NOT NULL CHECK(format_version=2),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_nodes.guards (
 tenant text COLLATE "C" NOT NULL,
 principal text COLLATE "C" NOT NULL,
 lock_marker boolean NOT NULL DEFAULT true CHECK (lock_marker),
 PRIMARY KEY (tenant, principal)
);
CREATE TABLE pharos_nodes.challenges (
 id text COLLATE "C" PRIMARY KEY, tenant text COLLATE "C" NOT NULL,
 principal text COLLATE "C" NOT NULL, origin text COLLATE "C" NOT NULL,
 nonce text COLLATE "C" NOT NULL, expires bigint NOT NULL, consumed boolean NOT NULL DEFAULT false, membership_id text NOT NULL,
 FOREIGN KEY (tenant, principal) REFERENCES pharos_nodes.guards(tenant, principal)
);
CREATE INDEX challenges_scope_idx ON pharos_nodes.challenges(tenant, principal);
CREATE TABLE pharos_nodes.credentials (
 digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
 tenant text COLLATE "C" NOT NULL, principal text COLLATE "C" NOT NULL,
 node_id text COLLATE "C" NOT NULL, local_id text NOT NULL, public_key text NOT NULL,
 revoked boolean NOT NULL DEFAULT false, membership_id text NOT NULL,
 UNIQUE (tenant, principal, node_id),
 FOREIGN KEY (tenant, principal) REFERENCES pharos_nodes.guards(tenant, principal)
);
CREATE INDEX credentials_tenant_node_idx ON pharos_nodes.credentials(tenant,node_id);
"#;
