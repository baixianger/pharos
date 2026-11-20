//! Issuer-side single-use redemption, atomic with the existing device key pin.
//! The Mesh boundary verifies signatures; storage serializes competing claims.
use crate::{DeviceIdentityRow, ReplicaStoreError};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Already verified by the Mesh pairing boundary, never deserialize this from
/// an unauthenticated API request in place of signed invitation/acceptance.
pub struct PairingRegistration {
    pub issuer_device_id: String,
    pub issuer_public_key_b64: String,
    pub trust_group_id: String,
    pub membership_epoch: i64,
    pub nonce_sha256: [u8; 32],
    pub invitation_sha256: [u8; 32],
    pub acceptance_sha256: [u8; 32],
    pub peer: DeviceIdentityRow,
    pub peer_endpoint_id: String,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub accepted_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PairingReceipt {
    pub invitation_sha256: [u8; 32],
    pub acceptance_sha256: [u8; 32],
    pub peer_device_id: String,
    pub peer_endpoint_id: String,
    pub recorded_at_ms: i64,
    pub replayed: bool,
}

fn rejected(reason: &str) -> ReplicaStoreError {
    ReplicaStoreError::Schema(reason.into())
}

pub(super) fn record(
    conn: &Connection,
    claim: &PairingRegistration,
    observed_at_ms: i64,
) -> Result<PairingReceipt, ReplicaStoreError> {
    if claim.issuer_device_id.trim().is_empty()
        || claim.issuer_public_key_b64.trim().is_empty()
        || claim.peer.device_id.trim().is_empty()
        || claim.peer.public_key_pem.trim().is_empty()
        || claim.peer.device_id == claim.issuer_device_id
        || claim.peer_endpoint_id.trim().is_empty()
        || claim.membership_epoch <= 0
        || observed_at_ms < 0
    {
        return Err(rejected("invalid verified pairing registration"));
    }
    // The write lock precedes lookup, so concurrent claimants cannot both see
    // an unused ticket. Dropping an uncommitted transaction rolls back key pins.
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let authority: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM trust_groups g JOIN device_identity d
         WHERE g.id=?1 AND g.membership_epoch=?2 AND d.device_id=?3 AND d.public_key_pem=?4)",
        params![
            claim.trust_group_id,
            claim.membership_epoch,
            claim.issuer_device_id,
            claim.issuer_public_key_b64
        ],
        |r| r.get(0),
    )?;
    if !authority {
        return Err(rejected(
            "pairing issuer key or current trust epoch does not match",
        ));
    }
    type Stored = (Vec<u8>, Vec<u8>, String, String, String, String, i64, i64);
    let stored: Option<Stored> = tx
        .query_row(
            "SELECT invitation_sha256,acceptance_sha256,peer_device_id,peer_endpoint_id,
                peer_public_key_b64,trust_group_id,membership_epoch,recorded_at_ms
         FROM pairing_receipts WHERE issuer_device_id=?1 AND nonce_sha256=?2",
            params![claim.issuer_device_id, claim.nonce_sha256.as_slice()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    if let Some((invitation, acceptance, peer, endpoint, key, group, epoch, recorded_at_ms)) =
        stored
    {
        if invitation != claim.invitation_sha256
            || acceptance != claim.acceptance_sha256
            || peer != claim.peer.device_id
            || endpoint != claim.peer_endpoint_id
            || key != claim.peer.public_key_pem
            || group != claim.trust_group_id
            || epoch != claim.membership_epoch
        {
            return Err(rejected(
                "pairing invitation was already redeemed by a different acceptance",
            ));
        }
        let pinned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM device_identity WHERE device_id=?1 AND public_key_pem=?2)",
            params![peer, key],
            |r| r.get(0),
        )?;
        if !pinned {
            return Err(rejected(
                "pairing receipt no longer matches the pinned peer identity",
            ));
        }
        // An exact replay is a read of a committed result, even after expiry.
        // It never restores old metadata, roles or an invalidated trust epoch.
        tx.commit()?;
        return Ok(PairingReceipt {
            invitation_sha256: claim.invitation_sha256,
            acceptance_sha256: claim.acceptance_sha256,
            peer_device_id: peer,
            peer_endpoint_id: endpoint,
            recorded_at_ms,
            replayed: true,
        });
    }
    if claim.issued_at_ms < 0
        || claim.issued_at_ms > observed_at_ms
        || claim.expires_at_ms <= observed_at_ms
        || claim.accepted_at_ms < claim.issued_at_ms
        || claim.accepted_at_ms >= claim.expires_at_ms
        || claim.accepted_at_ms > observed_at_ms
    {
        return Err(rejected(
            "pairing invitation or acceptance is outside its validity interval",
        ));
    }
    let conflicts: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pairing_receipts
         WHERE (peer_device_id=?1 AND peer_endpoint_id<>?2)
            OR (peer_endpoint_id=?2 AND peer_device_id<>?1))",
        params![claim.peer.device_id, claim.peer_endpoint_id],
        |r| r.get(0),
    )?;
    if conflicts {
        return Err(rejected(
            "pairing endpoint identity conflicts with a recorded peer",
        ));
    }
    let pinned = tx.execute(
        "INSERT INTO device_identity(device_id,public_key_pem,meta_json) VALUES (?1,?2,?3)
         ON CONFLICT(device_id) DO UPDATE SET meta_json=excluded.meta_json
         WHERE public_key_pem=excluded.public_key_pem",
        params![
            claim.peer.device_id,
            claim.peer.public_key_pem,
            claim.peer.meta_json
        ],
    )?;
    if pinned != 1 {
        return Err(rejected(
            "pairing peer key differs from its pinned identity; explicit recovery required",
        ));
    }
    tx.execute(
        "INSERT INTO pairing_receipts(issuer_device_id,nonce_sha256,invitation_sha256,acceptance_sha256,
         trust_group_id,membership_epoch,peer_device_id,peer_endpoint_id,peer_public_key_b64,recorded_at_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![claim.issuer_device_id, claim.nonce_sha256.as_slice(), claim.invitation_sha256.as_slice(),
            claim.acceptance_sha256.as_slice(), claim.trust_group_id, claim.membership_epoch,
            claim.peer.device_id, claim.peer_endpoint_id, claim.peer.public_key_pem, observed_at_ms],
    )?;
    tx.commit()?;
    Ok(PairingReceipt {
        invitation_sha256: claim.invitation_sha256,
        acceptance_sha256: claim.acceptance_sha256,
        peer_device_id: claim.peer.device_id.clone(),
        peer_endpoint_id: claim.peer_endpoint_id.clone(),
        recorded_at_ms: observed_at_ms,
        replayed: false,
    })
}
