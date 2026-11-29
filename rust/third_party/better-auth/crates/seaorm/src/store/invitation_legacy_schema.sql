-- Legacy invitations retain their original digests and state.  They have no
-- request fingerprint or recoverable delivery secret and must never be turned
-- into synthetic idempotency receipts.
CREATE TABLE pharos_legacy_invitations (
    id TEXT PRIMARY KEY,
    token_digest BLOB NOT NULL UNIQUE CHECK(length(token_digest) = 32),
    tenant TEXT NOT NULL,
    organization TEXT NOT NULL,
    email TEXT NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('member', 'admin')),
    framework_id TEXT NOT NULL,
    expires INTEGER NOT NULL CHECK(expires BETWEEN 0 AND 9223372036854775),
    status TEXT NOT NULL CHECK(status IN ('pending', 'processing', 'accepted', 'revoked'))
) STRICT;
