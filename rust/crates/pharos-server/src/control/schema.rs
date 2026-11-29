//! Independently specified control schema. This staging draft is not ready for use.
// Validator implemented; physical parity unverified.
pub(super) const DDL: &str = r#"
CREATE SCHEMA pharos_control;
REVOKE ALL ON SCHEMA pharos_control FROM PUBLIC;
CREATE TABLE pharos_control.control_manifest (
 singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
 format_version integer NOT NULL CHECK (format_version = 1),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL CHECK (owner_role <> app_role)
);
CREATE TABLE pharos_control.tenant_mappings (
 organization_id text COLLATE "C" PRIMARY KEY CHECK (octet_length(organization_id) BETWEEN 1 AND 512),
 tenant_id text COLLATE "C" NOT NULL UNIQUE CHECK (octet_length(tenant_id) BETWEEN 1 AND 512),
 created_at timestamptz NOT NULL DEFAULT transaction_timestamp()
);
CREATE TABLE pharos_control.mapping_receipts (
 principal_id text COLLATE "C" NOT NULL CHECK (octet_length(principal_id) BETWEEN 1 AND 512),
 request_key text COLLATE "C" NOT NULL CHECK (octet_length(request_key) BETWEEN 1 AND 200),
 membership_id text COLLATE "C" NOT NULL CHECK (octet_length(membership_id) BETWEEN 1 AND 512),
 organization_id text COLLATE "C" NOT NULL REFERENCES pharos_control.tenant_mappings(organization_id) DEFERRABLE INITIALLY DEFERRED,
 created_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
 PRIMARY KEY (principal_id, request_key)
);
CREATE INDEX mapping_receipts_org_idx ON pharos_control.mapping_receipts(organization_id);
"#;
