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
    publication: Option<&str>,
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
    if let Some(plan) = publication {
        if plan.len() > 1_048_576
            || !serde_json::from_str::<serde_json::Value>(plan)
                .map_err(|_| rejected("invalid pairing publication JSON"))?
                .is_object()
        {
            return Err(rejected("invalid pairing publication plan"));
        }
        conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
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
    // A completed or pending publication proves this invitation was already
    // admitted. Losing its receipt is corruption, never permission to redeem
    // anew through the older primitive and restore revoked peer metadata.
    let orphaned_publication: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pairing_publications WHERE issuer_device_id=?1 AND invitation_sha256=?2)",
        params![claim.issuer_device_id, claim.invitation_sha256.as_slice()], |r| r.get(0),
    )?;
    if orphaned_publication {
        return Err(rejected(
            "pairing publication is missing its receipt; explicit recovery required",
        ));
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
    if publication.is_some() {
        let meta: String = tx.query_row(
            "SELECT meta_json FROM device_identity WHERE device_id=?1",
            [&claim.issuer_device_id],
            |r| r.get(0),
        )?;
        let meta: serde_json::Value = serde_json::from_str(&meta)
            .map_err(|_| rejected("invalid issuer authority metadata"))?;
        if !meta
            .get("roles")
            .and_then(|r| r.as_array())
            .is_some_and(|roles| roles.iter().any(|r| r.as_str() == Some("controller")))
        {
            return Err(rejected("pairing issuer controller role was revoked"));
        }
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
    if let Some(plan) = publication {
        tx.execute(
            "INSERT INTO pairing_publications(issuer_device_id,invitation_sha256,plan_json,state) VALUES (?1,?2,?3,'pending')",
            params![claim.issuer_device_id, claim.invitation_sha256.as_slice(), plan],
        )?;
    }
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

/// Public redo state written in the same transaction as a fresh issuer receipt.
#[derive(Debug, Clone)]
pub struct PairingPublication {
    pub issuer_device_id: String,
    pub invitation_sha256: [u8; 32],
    pub plan_json: String,
    pub complete: bool,
}

pub(super) fn publications(
    conn: &Connection,
    pending_only: bool,
) -> Result<Vec<PairingPublication>, ReplicaStoreError> {
    let mut stmt = conn.prepare("SELECT issuer_device_id,invitation_sha256,plan_json,state FROM pairing_publications WHERE ?1=0 OR state='pending'")?;
    let rows = stmt
        .query_map([pending_only], |row| {
            let bytes: Vec<u8> = row.get(1)?;
            let digest: [u8; 32] = bytes
                .try_into()
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(PairingPublication {
                issuer_device_id: row.get(0)?,
                invitation_sha256: digest,
                plan_json: row.get(2)?,
                complete: row.get::<_, String>(3)? == "complete",
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(super) fn complete_publication(
    conn: &Connection,
    issuer: &str,
    digest: &[u8; 32],
) -> Result<(), ReplicaStoreError> {
    conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
    if conn.execute("UPDATE pairing_publications SET state='complete' WHERE issuer_device_id=?1 AND invitation_sha256=?2", params![issuer,digest.as_slice()])? != 1 {
        return Err(rejected("pairing publication missing"));
    }
    Ok(())
}

pub(super) fn for_invitation(
    conn: &Connection,
    issuer: &str,
    digest: &[u8; 32],
) -> Result<Option<PairingReceipt>, ReplicaStoreError> {
    Ok(conn.query_row("SELECT acceptance_sha256,peer_device_id,peer_endpoint_id,recorded_at_ms FROM pairing_receipts WHERE issuer_device_id=?1 AND invitation_sha256=?2", params![issuer,digest.as_slice()], |r| {
        let acceptance:Vec<u8>=r.get(0)?;
        Ok(PairingReceipt {invitation_sha256:*digest,acceptance_sha256:acceptance.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?,peer_device_id:r.get(1)?,peer_endpoint_id:r.get(2)?,recorded_at_ms:r.get(3)?,replayed:true})
    }).optional()?)
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    fn fixture() -> (Connection, PairingRegistration) {
        let mut conn = Connection::open_in_memory().unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        conn.execute("INSERT INTO trust_groups VALUES ('group',1,'{}')", [])
            .unwrap();
        conn.execute("INSERT INTO device_identity VALUES ('issuer','issuer-key','{\"roles\":[\"controller\"]}')",[]).unwrap();
        let claim = PairingRegistration {
            issuer_device_id: "issuer".into(),
            issuer_public_key_b64: "issuer-key".into(),
            trust_group_id: "group".into(),
            membership_epoch: 1,
            nonce_sha256: [1; 32],
            invitation_sha256: [2; 32],
            acceptance_sha256: [3; 32],
            peer: DeviceIdentityRow {
                device_id: "peer".into(),
                public_key_pem: "peer-key".into(),
                meta_json: "{\"roles\":[\"host\"]}".into(),
            },
            peer_endpoint_id: "endpoint".into(),
            issued_at_ms: 1,
            expires_at_ms: 100,
            accepted_at_ms: 5,
        };
        (conn, claim)
    }
    #[test]
    fn publication_and_receipt_are_atomic_and_replay_does_not_republish() {
        let (conn, claim) = fixture();
        let first = record(&conn, &claim, 10, Some("{\"public\":true}")).unwrap();
        assert!(!first.replayed);
        assert_eq!(publications(&conn, true).unwrap().len(), 1);
        assert_eq!(
            for_invitation(&conn, "issuer", &[2; 32])
                .unwrap()
                .unwrap()
                .acceptance_sha256,
            [3; 32]
        );
        complete_publication(&conn, "issuer", &[2; 32]).unwrap();
        assert!(publications(&conn, true).unwrap().is_empty());
        let replay = record(&conn, &claim, 101, Some("{\"changed\":true}")).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.recorded_at_ms, first.recorded_at_ms);
        let plans = publications(&conn, false).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].plan_json, "{\"public\":true}");
        assert!(plans[0].complete);
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 2);
    }
    #[test]
    fn existing_publication_without_receipt_is_corruption_not_a_fresh_redemption() {
        let (conn, claim) = fixture();
        record(&conn, &claim, 10, Some("{}")).unwrap();
        complete_publication(&conn, "issuer", &[2; 32]).unwrap();
        conn.execute("DELETE FROM pairing_receipts", []).unwrap();
        conn.execute(
            "UPDATE device_identity SET meta_json='{\"roles\":[]}' WHERE device_id='peer'",
            [],
        )
        .unwrap();
        assert!(record(&conn, &claim, 10, None).is_err());
        // A failed retry must not resurrect the missing receipt or old roles.
        assert!(for_invitation(&conn, "issuer", &[2; 32]).unwrap().is_none());
        let meta: String = conn
            .query_row(
                "SELECT meta_json FROM device_identity WHERE device_id='peer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(meta, "{\"roles\":[]}");
    }

    #[test]
    fn revoked_issuer_controller_cannot_prepare_fresh_publication() {
        let (conn, claim) = fixture();
        conn.execute(
            "UPDATE device_identity SET meta_json='{\"roles\":[]}' WHERE device_id='issuer'",
            [],
        )
        .unwrap();
        assert!(record(&conn, &claim, 10, Some("{}")).is_err());
        assert!(for_invitation(&conn, "issuer", &[2; 32]).unwrap().is_none());
        assert!(publications(&conn, false).unwrap().is_empty());
    }

    #[test]
    fn late_publication_failure_rolls_back_receipt_and_peer_pin() {
        let (conn, claim) = fixture();
        conn.execute_batch("CREATE TRIGGER reject_publication BEFORE INSERT ON pairing_publications BEGIN SELECT RAISE(ABORT,'owned failure'); END;").unwrap();
        assert!(record(&conn, &claim, 10, Some("{} ")).is_err());
        assert!(for_invitation(&conn, "issuer", &[2; 32]).unwrap().is_none());
        assert!(publications(&conn, false).unwrap().is_empty());
        let pins: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM device_identity WHERE device_id='peer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pins, 0);
    }
    #[test]
    fn second_pending_publication_rolls_back_competing_receipt_and_pin() {
        let (conn, mut claim) = fixture();
        record(&conn, &claim, 10, Some("{}")).unwrap();
        claim.nonce_sha256 = [4; 32];
        claim.invitation_sha256 = [5; 32];
        claim.peer.device_id = "other-peer".into();
        claim.peer_endpoint_id = "other-endpoint".into();
        assert!(record(&conn, &claim, 10, Some("{}")).is_err());
        assert!(for_invitation(&conn, "issuer", &[5; 32]).unwrap().is_none());
        let pins: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM device_identity WHERE device_id='other-peer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pins, 0);
        assert_eq!(publications(&conn, true).unwrap().len(), 1);
    }
    #[test]
    fn invalid_publication_plan_never_redeems_and_existing_v3_gains_table() {
        let (mut conn, claim) = fixture();
        conn.execute_batch("DROP TABLE pairing_publications;")
            .unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        for plan in ["[]", "garbage"] {
            assert!(record(&conn, &claim, 10, Some(plan)).is_err());
        }
        assert!(for_invitation(&conn, "issuer", &[2; 32]).unwrap().is_none());
        assert!(publications(&conn, false).unwrap().is_empty());
        assert!(record(&conn, &claim, 10, Some("{}")).is_ok());
    }
}
