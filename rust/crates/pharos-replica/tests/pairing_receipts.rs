//! Real SQLite storage tests; these do not substitute for signed Mesh admission.
use pharos_replica::{DeviceIdentityRow, PairingRegistration, ReplicaStore};
use rusqlite::Connection;

fn claim() -> PairingRegistration {
    PairingRegistration {
        issuer_device_id: "issuer".into(),
        issuer_public_key_b64: "issuer-public-key".into(),
        trust_group_id: "group".into(),
        membership_epoch: 1,
        nonce_sha256: [1; 32],
        invitation_sha256: [2; 32],
        acceptance_sha256: [3; 32],
        peer: DeviceIdentityRow {
            device_id: "peer".into(),
            public_key_pem: "peer-public-key".into(),
            meta_json: "{\"roles\":[\"host\"]}".into(),
        },
        peer_endpoint_id: "peer-endpoint".into(),
        issued_at_ms: 100,
        expires_at_ms: 200,
        accepted_at_ms: 125,
    }
}

fn issuer(path: &std::path::Path) -> ReplicaStore {
    let store = ReplicaStore::open_mesh_dir(path).unwrap();
    store
        .upsert_trust_group("group", 1, "{\"retained\":true}")
        .unwrap();
    store
        .pin_device_identity("issuer", "issuer-public-key", "{}")
        .unwrap();
    store
}

fn rows(path: &std::path::Path) -> (i64, i64) {
    let c = Connection::open(path.join("replica.sqlite3")).unwrap();
    c.query_row(
        "SELECT (SELECT count(*) FROM pairing_receipts), (SELECT count(*) FROM device_identity)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

#[test]
fn exact_replay_survives_reopen_and_expiry_without_restoring_peer_metadata() {
    let root = tempfile::tempdir().unwrap();
    let c = claim();
    let store = issuer(root.path());
    let first = store.record_pairing(&c, 150).unwrap();
    assert!(!first.replayed);
    assert_eq!(first.recorded_at_ms, 150);
    store
        .pin_device_identity(&c.peer.device_id, &c.peer.public_key_pem, "{\"roles\":[]}")
        .unwrap();
    drop(store);
    let store = ReplicaStore::open_mesh_dir(root.path()).unwrap();
    let replay = store.record_pairing(&c, 300).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.recorded_at_ms, first.recorded_at_ms);
    assert_eq!(replay.peer_device_id, first.peer_device_id);
    assert_eq!(replay.acceptance_sha256, first.acceptance_sha256);
    let peer = store
        .list_device_identities()
        .unwrap()
        .into_iter()
        .find(|p| p.device_id == "peer")
        .unwrap();
    assert_eq!(peer.meta_json, "{\"roles\":[]}");
    assert_eq!(
        store.get_trust_group("group").unwrap().unwrap().meta_json,
        "{\"retained\":true}"
    );
    assert_eq!(rows(root.path()), (1, 2));
}

#[test]
fn one_nonce_cannot_authorize_another_acceptance_or_rewritten_invitation() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    store.record_pairing(&claim(), 150).unwrap();
    let mut changed = claim();
    changed.peer.device_id = "other-peer".into();
    changed.peer_endpoint_id = "other-endpoint".into();
    changed.acceptance_sha256 = [4; 32];
    assert!(store.record_pairing(&changed, 151).is_err());
    let mut changed = claim();
    changed.acceptance_sha256 = [4; 32];
    assert!(store.record_pairing(&changed, 151).is_err());
    let mut changed = claim();
    changed.invitation_sha256 = [5; 32];
    assert!(store.record_pairing(&changed, 151).is_err());
    assert_eq!(rows(root.path()), (1, 2));
}

#[test]
fn expiry_unknown_issuer_and_changed_epoch_refuse_without_registering_peer() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    assert!(store.record_pairing(&claim(), 200).is_err());
    assert!(store.record_pairing(&claim(), 99).is_err());
    let mut changed = claim();
    changed.accepted_at_ms = 175;
    assert!(store.record_pairing(&changed, 150).is_err());
    let mut changed = claim();
    changed.issuer_public_key_b64 = "unknown-issuer-key".into();
    assert!(store.record_pairing(&changed, 150).is_err());
    store.upsert_trust_group("group", 2, "{}").unwrap();
    assert!(store.record_pairing(&claim(), 150).is_err());
    assert_eq!(rows(root.path()), (0, 1));
}

#[test]
fn receipt_insert_failure_rolls_back_new_key_and_does_not_consume_ticket() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    let other = Connection::open(store.path()).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER fail_pairing BEFORE INSERT ON pairing_receipts
        BEGIN SELECT RAISE(ABORT,'owned fault: receipt unavailable'); END;",
        )
        .unwrap();
    let failure = store.record_pairing(&claim(), 150).unwrap_err();
    assert!(
        failure
            .to_string()
            .contains("owned fault: receipt unavailable")
    );
    assert_eq!(
        rows(root.path()),
        (0, 1),
        "failed receipt must roll back the preceding peer key pin"
    );
    drop(store);
    let store = ReplicaStore::open_mesh_dir(root.path()).unwrap();
    assert_eq!(rows(root.path()), (0, 1));
    other.execute_batch("DROP TRIGGER fail_pairing").unwrap();
    assert!(!store.record_pairing(&claim(), 151).unwrap().replayed);
    assert_eq!(rows(root.path()), (1, 2));
}

#[test]
fn existing_peer_key_mismatch_preserves_key_metadata_and_unused_ticket() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    store
        .pin_device_identity("peer", "already-pinned", "{\"retained\":true}")
        .unwrap();
    assert!(store.record_pairing(&claim(), 150).is_err());
    assert_eq!(rows(root.path()), (0, 2));
    let original = store
        .list_device_identities()
        .unwrap()
        .into_iter()
        .find(|p| p.device_id == "peer")
        .unwrap();
    assert_eq!(original.public_key_pem, "already-pinned");
    assert_eq!(original.meta_json, "{\"retained\":true}");
    let mut matched = claim();
    matched.peer.public_key_pem = "already-pinned".into();
    matched.acceptance_sha256 = [6; 32];
    assert!(!store.record_pairing(&matched, 150).unwrap().replayed);
}

#[test]
fn new_ticket_cannot_rekey_an_endpoint_or_alias_a_registered_endpoint() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    store.record_pairing(&claim(), 150).unwrap();
    let mut other = claim();
    other.nonce_sha256 = [7; 32];
    other.invitation_sha256 = [8; 32];
    other.acceptance_sha256 = [9; 32];
    other.peer.device_id = "alias".into();
    assert!(store.record_pairing(&other, 150).is_err());
    other.peer.device_id = "peer".into();
    other.peer_endpoint_id = "changed-endpoint".into();
    assert!(store.record_pairing(&other, 150).is_err());
    assert_eq!(rows(root.path()), (1, 2));
    other.peer_endpoint_id = "peer-endpoint".into();
    assert!(!store.record_pairing(&other, 150).unwrap().replayed);
    assert_eq!(rows(root.path()), (2, 2));
    store.upsert_trust_group("group", 2, "{}").unwrap();
    assert!(
        store.record_pairing(&claim(), 300).is_err(),
        "epoch changes invalidate even an exact replay"
    );
}

#[test]
fn concurrent_exact_replays_have_one_commit_and_competing_acceptances_have_one_winner() {
    for competing in [false, true] {
        let root = tempfile::tempdir().unwrap();
        drop(issuer(root.path()));
        let gate = std::sync::Arc::new(std::sync::Barrier::new(4));
        let outcomes = std::thread::scope(|scope| {
            let tasks: Vec<_> = (0..4)
                .map(|index| {
                    let path = root.path();
                    let gate = gate.clone();
                    scope.spawn(move || {
                        let store = ReplicaStore::open_mesh_dir(path).unwrap();
                        let mut c = claim();
                        if competing {
                            c.peer.device_id = format!("peer-{index}");
                            c.peer_endpoint_id = format!("endpoint-{index}");
                            c.acceptance_sha256 = [index + 10; 32];
                        }
                        gate.wait();
                        store.record_pairing(&c, 150)
                    })
                })
                .collect();
            tasks
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            outcomes
                .iter()
                .filter(|r| r.as_ref().is_ok_and(|r| !r.replayed))
                .count(),
            1
        );
        if competing {
            assert_eq!(outcomes.iter().filter(|r| r.is_err()).count(), 3);
        } else {
            assert!(outcomes.iter().all(Result::is_ok));
            assert_eq!(
                outcomes
                    .iter()
                    .filter(|r| r.as_ref().unwrap().replayed)
                    .count(),
                3
            );
        }
        assert_eq!(rows(root.path()), (1, 2));
        let store = ReplicaStore::open_mesh_dir(root.path()).unwrap();
        assert_eq!(store.list_device_identities().unwrap().len(), 2);
    }
}

#[test]
fn existing_v3_store_gets_additive_receipts_without_changing_its_contract_version() {
    let root = tempfile::tempdir().unwrap();
    let store = issuer(root.path());
    let c = Connection::open(store.path()).unwrap();
    c.execute_batch("DROP TABLE pairing_receipts").unwrap();
    drop(store);
    let store = ReplicaStore::open_mesh_dir(root.path()).unwrap();
    let version: i64 = c
        .query_row(
            "SELECT schema_version FROM chat_schema_meta WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 3);
    assert!(!store.record_pairing(&claim(), 150).unwrap().replayed);
    assert_eq!(
        store.get_trust_group("group").unwrap().unwrap().meta_json,
        "{\"retained\":true}"
    );
}
