-- Additive to the shared v3 store. Only verified issuer-side redemptions belong
-- here; no ticket/nonce/private key or separate Session registry is retained.
CREATE TABLE IF NOT EXISTS pairing_receipts (
    issuer_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    nonce_sha256 BLOB NOT NULL CHECK(length(nonce_sha256) = 32),
    invitation_sha256 BLOB NOT NULL CHECK(length(invitation_sha256) = 32),
    acceptance_sha256 BLOB NOT NULL CHECK(length(acceptance_sha256) = 32),
    trust_group_id TEXT NOT NULL REFERENCES trust_groups(id),
    membership_epoch INTEGER NOT NULL CHECK(membership_epoch > 0),
    peer_device_id TEXT NOT NULL REFERENCES device_identity(device_id),
    peer_endpoint_id TEXT NOT NULL,
    peer_public_key_b64 TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK(recorded_at_ms >= 0),
    PRIMARY KEY (issuer_device_id, nonce_sha256)
);
CREATE INDEX IF NOT EXISTS idx_pairing_receipts_peer ON pairing_receipts(peer_device_id);
CREATE INDEX IF NOT EXISTS idx_pairing_receipts_endpoint ON pairing_receipts(peer_endpoint_id);
