-- Tenant-scoped provider credentials. Identity is verified by the HTTP layer
-- before insertion; secrets are sealed with AES-256-GCM and backend-specific AAD.
CREATE SCHEMA pharos_connections;
REVOKE ALL ON SCHEMA pharos_connections FROM PUBLIC;
CREATE TABLE pharos_connections.manifest (
 format_version integer NOT NULL CHECK(format_version=1),
 identity_nonce uuid NOT NULL,
 identity_database text NOT NULL,
 owner_role text NOT NULL,
 app_role text NOT NULL
);
CREATE TABLE pharos_connections.connections (
 tenant text COLLATE "C" NOT NULL,
 id text COLLATE "C" NOT NULL,
 provider text COLLATE "C" NOT NULL CHECK(provider IN ('github','linear')),
 identity jsonb NOT NULL,
 nonce bytea NOT NULL,
 ciphertext bytea NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 revoked_at timestamptz,
 PRIMARY KEY(tenant,id),
 CHECK((revoked_at IS NULL AND octet_length(nonce)=12 AND octet_length(ciphertext)>0) OR (revoked_at IS NOT NULL AND octet_length(ciphertext)=0))
);
