//! Durable acceptor admission and redo state, not a second machine registry.
use crate::{DeviceIdentityRow, ReplicaStoreError};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

/// Already verified by Mesh. Never use this as an HTTP admission DTO.
pub struct PairingJoinRegistration {
    pub invitation_sha256: [u8; 32],
    pub local: DeviceIdentityRow,
    pub peer: DeviceIdentityRow,
    pub previous_group_id: String,
    pub previous_epoch: i64,
    pub group_id: String,
    pub epoch: i64,
    pub plan_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingJoinRecord {
    pub invitation_sha256: [u8; 32],
    pub local_device_id: String,
    pub plan_json: String,
    pub complete: bool,
}

fn rejected(reason: &str) -> ReplicaStoreError {
    ReplicaStoreError::Schema(reason.into())
}

pub(super) fn get(
    conn: &Connection,
    digest: &[u8; 32],
) -> Result<Option<PairingJoinRecord>, ReplicaStoreError> {
    Ok(conn
        .query_row(
            "SELECT local_device_id,plan_json,state FROM pairing_joins WHERE invitation_sha256=?1",
            [digest.as_slice()],
            |row| {
                Ok(PairingJoinRecord {
                    invitation_sha256: *digest,
                    local_device_id: row.get(0)?,
                    plan_json: row.get(1)?,
                    complete: row.get::<_, String>(2)? == "complete",
                })
            },
        )
        .optional()?)
}

pub(super) fn pending(conn: &Connection) -> Result<Option<PairingJoinRecord>, ReplicaStoreError> {
    let mut stmt =
        conn.prepare("SELECT invitation_sha256 FROM pairing_joins WHERE state='pending'")?;
    let digests = stmt
        .query_map([], |row| row.get::<_, Vec<u8>>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if digests.len() > 1 {
        return Err(rejected(
            "multiple pending pairing joins require explicit recovery",
        ));
    }
    match digests.first() {
        None => Ok(None),
        Some(bytes) => get(
            conn,
            &bytes
                .as_slice()
                .try_into()
                .map_err(|_| rejected("invalid pairing join digest"))?,
        ),
    }
}

pub(super) fn prepare(
    conn: &Connection,
    claim: &PairingJoinRegistration,
) -> Result<(), ReplicaStoreError> {
    if claim.local.device_id.trim().is_empty()
        || claim.peer.device_id.trim().is_empty()
        || claim.local.device_id == claim.peer.device_id
        || claim.local.public_key_pem.trim().is_empty()
        || claim.peer.public_key_pem.trim().is_empty()
        || claim.previous_group_id.trim().is_empty()
        || claim.group_id.trim().is_empty()
        || claim.previous_epoch <= 0
        || claim.epoch <= 0
        || claim.plan_json.len() > 1_048_576
        || !serde_json::from_str::<serde_json::Value>(&claim.plan_json)
            .map_err(|_| rejected("invalid pairing join configuration JSON"))?
            .is_object()
    {
        return Err(rejected("invalid verified pairing join"));
    }
    // Require the redo record and pins durable before publishing JSON files.
    conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if get(&tx, &claim.invitation_sha256)?.is_some() || pending(&tx)?.is_some() {
        return Err(rejected(
            "pairing join already recorded; inspect its existing result",
        ));
    }
    let local_matches: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM device_identity d JOIN trust_groups g
         WHERE d.device_id=?1 AND d.public_key_pem=?2 AND g.id=?3 AND g.membership_epoch=?4)",
        params![
            claim.local.device_id,
            claim.local.public_key_pem,
            claim.previous_group_id,
            claim.previous_epoch
        ],
        |r| r.get(0),
    )?;
    if !local_matches {
        return Err(rejected("pairing join local authority changed"));
    }
    if claim.previous_group_id != claim.group_id {
        let other: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM device_identity WHERE device_id<>?1)",
            [&claim.local.device_id],
            |r| r.get(0),
        )?;
        if other {
            return Err(rejected("paired node cannot silently change trust groups"));
        }
    }
    let changed = tx.execute(
        "INSERT INTO trust_groups(id,membership_epoch,meta_json) VALUES (?1,?2,'{}')
         ON CONFLICT(id) DO UPDATE SET membership_epoch=excluded.membership_epoch
         WHERE membership_epoch=excluded.membership_epoch",
        params![claim.group_id, claim.epoch],
    )?;
    if changed != 1 {
        return Err(rejected("pairing join trust epoch conflicts"));
    }
    for device in [&claim.local, &claim.peer] {
        let changed = tx.execute(
            "INSERT INTO device_identity(device_id,public_key_pem,meta_json) VALUES (?1,?2,?3)
             ON CONFLICT(device_id) DO UPDATE SET meta_json=excluded.meta_json
             WHERE public_key_pem=excluded.public_key_pem",
            params![device.device_id, device.public_key_pem, device.meta_json],
        )?;
        if changed != 1 {
            return Err(rejected("pairing join pinned key conflicts"));
        }
    }
    tx.execute(
        "INSERT INTO pairing_joins VALUES (?1,?2,?3,'pending')",
        params![
            claim.invitation_sha256.as_slice(),
            claim.local.device_id,
            claim.plan_json
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn complete(conn: &Connection, digest: &[u8; 32]) -> Result<(), ReplicaStoreError> {
    conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
    if conn.execute(
        "UPDATE pairing_joins SET state='complete' WHERE invitation_sha256=?1",
        [digest.as_slice()],
    )? != 1
    {
        return Err(rejected("pairing join record missing"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Connection, PairingJoinRegistration) {
        let mut conn = Connection::open_in_memory().unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        conn.execute(
            "INSERT INTO trust_groups VALUES ('original-group',1,'{}')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO device_identity VALUES ('local','local-key','{\"roles\":[\"controller\"]}')",[]).unwrap();
        let claim = PairingJoinRegistration {
            invitation_sha256: [7; 32],
            local: DeviceIdentityRow {
                device_id: "local".into(),
                public_key_pem: "local-key".into(),
                meta_json: "{\"roles\":[\"host\"]}".into(),
            },
            peer: DeviceIdentityRow {
                device_id: "peer".into(),
                public_key_pem: "peer-key".into(),
                meta_json: "{}".into(),
            },
            previous_group_id: "original-group".into(),
            previous_epoch: 1,
            group_id: "target-group".into(),
            epoch: 2,
            plan_json: "{\"verifiedPublicPlan\":true}".into(),
        };
        (conn, claim)
    }
    #[test]
    fn group_pins_and_pending_join_commit_together_with_full_sync() {
        let (conn, claim) = fixture();
        conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA fullfsync=OFF;")
            .unwrap();
        prepare(&conn, &claim).unwrap();
        assert_eq!(
            conn.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            conn.query_row("PRAGMA fullfsync", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        let record = pending(&conn).unwrap().unwrap();
        assert!(!record.complete);
        assert_eq!(record.plan_json, claim.plan_json);
        assert_eq!(
            conn.query_row(
                "SELECT public_key_pem FROM device_identity WHERE device_id='peer'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "peer-key"
        );
        complete(&conn, &claim.invitation_sha256).unwrap();
        assert!(pending(&conn).unwrap().is_none());
        assert!(
            get(&conn, &claim.invitation_sha256)
                .unwrap()
                .unwrap()
                .complete
        );
        assert!(prepare(&conn, &claim).is_err());
    }
    #[test]
    fn late_join_insert_failure_rolls_back_group_key_and_role_changes() {
        let (conn, claim) = fixture();
        conn.execute_batch("CREATE TRIGGER reject_join BEFORE INSERT ON pairing_joins BEGIN SELECT RAISE(ABORT,'owned failure'); END;").unwrap();
        assert!(prepare(&conn, &claim).is_err());
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM trust_groups WHERE id='target-group'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM device_identity WHERE device_id='peer'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT meta_json FROM device_identity WHERE device_id='local'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "{\"roles\":[\"controller\"]}"
        );
        assert!(pending(&conn).unwrap().is_none());
        conn.execute_batch("DROP TRIGGER reject_join").unwrap();
        prepare(&conn, &claim).unwrap();
    }
    #[test]
    fn pinned_peer_key_conflict_rolls_back_other_admission_changes() {
        let (conn, mut claim) = fixture();
        claim.previous_group_id = claim.group_id.clone();
        conn.execute(
            "INSERT INTO trust_groups VALUES ('target-group',2,'{}')",
            [],
        )
        .unwrap();
        claim.previous_epoch = 2;
        conn.execute(
            "INSERT INTO device_identity VALUES ('peer','old-key','{}')",
            [],
        )
        .unwrap();
        assert!(prepare(&conn, &claim).is_err());
        assert_eq!(
            conn.query_row(
                "SELECT public_key_pem FROM device_identity WHERE device_id='peer'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "old-key"
        );
        assert_eq!(
            conn.query_row(
                "SELECT meta_json FROM device_identity WHERE device_id='local'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "{\"roles\":[\"controller\"]}"
        );
        assert!(pending(&conn).unwrap().is_none());
    }
    #[test]
    fn changed_local_key_epoch_or_prior_peer_prevents_group_migration() {
        for variant in ["key", "epoch", "peer"] {
            let (conn, mut claim) = fixture();
            match variant {
                "key" => claim.local.public_key_pem = "replacement-key".into(),
                "epoch" => claim.previous_epoch = 99,
                _ => {
                    conn.execute(
                        "INSERT INTO device_identity VALUES ('historic-peer','historic-key','{}')",
                        [],
                    )
                    .unwrap();
                }
            }
            assert!(prepare(&conn, &claim).is_err(), "{variant}");
            assert!(get(&conn, &claim.invitation_sha256).unwrap().is_none());
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM trust_groups WHERE id='target-group'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
        }
    }
    #[test]
    fn existing_v3_store_adds_join_table_without_replacing_pinned_identity() {
        let (mut conn, _) = fixture();
        conn.execute_batch("DROP TABLE pairing_joins;").unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        assert!(pending(&conn).unwrap().is_none());
        assert_eq!(
            conn.query_row(
                "SELECT schema_version FROM chat_schema_meta WHERE singleton=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            3
        );
        assert_eq!(
            conn.query_row(
                "SELECT public_key_pem FROM device_identity WHERE device_id='local'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "local-key"
        );
    }
}
