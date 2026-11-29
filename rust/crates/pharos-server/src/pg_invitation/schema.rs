//! Proposed DDL; independent physical catalog and ACL validation still required.
pub(crate) const DDL: &str = r#"
CREATE SCHEMA pharos_invitations;
REVOKE ALL ON SCHEMA pharos_invitations FROM PUBLIC;
CREATE TABLE pharos_invitations.manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
 format_version integer NOT NULL CHECK(format_version=2),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_invitations.tenant_quota_guard (
 tenant text COLLATE "C" PRIMARY KEY CHECK(octet_length(tenant) BETWEEN 1 AND 512),
 lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker)
);
CREATE TABLE pharos_invitations.invitations (
 id text COLLATE "C" PRIMARY KEY,
 token_digest bytea NOT NULL UNIQUE CHECK(octet_length(token_digest)=32),
 tenant text COLLATE "C" NOT NULL REFERENCES pharos_invitations.tenant_quota_guard(tenant),
 organization text COLLATE "C" NOT NULL, email text COLLATE "C" NOT NULL,
 role text NOT NULL CHECK(role IN ('member','admin')),
 framework_id text COLLATE "C" NOT NULL, expires bigint NOT NULL,
 status text NOT NULL CHECK(status IN ('pending','processing','accepted','revoked'))
);
CREATE INDEX invitations_tenant_expiry_idx ON pharos_invitations.invitations(tenant,expires,id);
-- Candidate only: requires offline component version/ACL/catalog review.
-- Never automatically migrate an existing v1 installation.
CREATE TABLE pharos_invitations.create_intents (
 tenant text COLLATE "C" NOT NULL,
 principal text COLLATE "C" NOT NULL,
 membership text COLLATE "C" NOT NULL,
 request_key text COLLATE "C" NOT NULL,
 fingerprint bytea NOT NULL CHECK(octet_length(fingerprint)=32),
 organization text COLLATE "C" NOT NULL,
 email text COLLATE "C" NOT NULL,
 role text NOT NULL CHECK(role IN ('member','admin')),
 framework_id text COLLATE "C" NOT NULL UNIQUE,
 state text NOT NULL CHECK(state IN ('unknown','issued')),
 invitation_id text COLLATE "C" UNIQUE,
 PRIMARY KEY (tenant,principal,request_key),
 CHECK ((state='unknown' AND invitation_id IS NULL) OR (state='issued' AND invitation_id IS NOT NULL))
);
-- Application role: SELECT, INSERT; UPDATE only (state,invitation_id).
-- DELETE and key/fingerprint/framework_id updates denied. Full physical
-- catalog, ACL and schema version validation are prerequisites, not supplied.

-- Access only through checked invitation journal. Unique nonce per key version;
-- a collision fails closed and does not trigger an automatic retry.
CREATE TABLE pharos_invitations.token_deliveries (
 tenant text COLLATE "C" NOT NULL,
 principal text COLLATE "C" NOT NULL,
 request_key text COLLATE "C" NOT NULL,
 key_id text COLLATE "C" NOT NULL,
 nonce bytea NOT NULL CHECK(octet_length(nonce)=12),
 ciphertext bytea NOT NULL CHECK(octet_length(ciphertext)=85),
 expires bigint NOT NULL,
 lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker),
 PRIMARY KEY (tenant,principal,request_key),
 UNIQUE (key_id,nonce),
 CONSTRAINT token_deliveries_intent_fkey FOREIGN KEY (tenant,principal,request_key) REFERENCES pharos_invitations.create_intents(tenant,principal,request_key)
);
-- Only SELECT/INSERT/DELETE and UPDATE(lock_marker) for app; DELETE used by bounded expiry or revoke.
-- No plaintext tokens, key bytes, or inherited PUBLIC ACLs.

"#;
