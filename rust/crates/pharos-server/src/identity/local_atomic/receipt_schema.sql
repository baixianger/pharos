-- Proposed identity-DB component: NOT a migration or enabled runtime feature.
-- A receipt is inserted in the same IMMEDIATE transaction as the framework row.
CREATE TABLE pharos_invitation_receipts (
    tenant TEXT NOT NULL CHECK(length(tenant) BETWEEN 1 AND 512),
    principal TEXT NOT NULL CHECK(length(principal) BETWEEN 1 AND 512),
    request_key_digest BLOB NOT NULL CHECK(length(request_key_digest) = 32),
    membership TEXT NOT NULL CHECK(length(membership) BETWEEN 1 AND 512),
    organization TEXT NOT NULL CHECK(length(organization) BETWEEN 1 AND 512),
    fingerprint BLOB NOT NULL CHECK(length(fingerprint) = 32),
    token_digest BLOB NOT NULL CHECK(length(token_digest) = 32),
    email TEXT NOT NULL CHECK(length(email) BETWEEN 3 AND 254),
    role TEXT NOT NULL CHECK(role IN ('member', 'admin')),
    status TEXT NOT NULL CHECK(status IN ('pending','processing','accepted','revoked')),
    framework_id TEXT NOT NULL CHECK(length(framework_id) BETWEEN 1 AND 512),
    invitation_id TEXT NOT NULL CHECK(length(invitation_id) BETWEEN 1 AND 512),
    expires_ms INTEGER NOT NULL CHECK(expires_ms > 0),
    delivery_key_version TEXT NOT NULL CHECK(length(delivery_key_version) BETWEEN 1 AND 200),
    delivery_nonce BLOB NOT NULL CHECK(length(delivery_nonce) = 12),
    delivery_ciphertext BLOB NOT NULL CHECK(length(delivery_ciphertext) BETWEEN 16 AND 1024),
    PRIMARY KEY (tenant, principal, request_key_digest),
    UNIQUE (framework_id),
    UNIQUE (token_digest),
    UNIQUE (delivery_key_version, delivery_nonce)
) STRICT;
