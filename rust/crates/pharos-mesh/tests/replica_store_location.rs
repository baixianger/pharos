//! The paired transport and HTTP chat must share the database next to identity.
#[test]
fn initialized_mesh_uses_canonical_replica_beside_identity() {
    let root = tempfile::tempdir().unwrap();
    let mesh = root.path().join("mesh");
    let (identity, _) = pharos_mesh::init_node(&mesh, "location-regression").unwrap();
    let canonical = mesh.join("replica.sqlite3");
    assert!(
        canonical.is_file(),
        "pairing initialized a different replica database"
    );
    let replica = pharos_replica::ReplicaStore::open(root.path()).unwrap();
    assert_eq!(replica.path(), canonical);
    assert_eq!(
        replica
            .get_trust_group(&identity.trust_group_id)
            .unwrap()
            .unwrap()
            .id,
        identity.trust_group_id
    );
    assert!(
        !mesh.join("mesh").exists(),
        "nested mesh database splits the transport from chat"
    );
}

#[test]
fn populated_legacy_nested_replica_requires_explicit_reconciliation() {
    let root = tempfile::tempdir().unwrap();
    let mesh = root.path().join("mesh");
    let legacy = pharos_replica::ReplicaStore::open(&mesh).unwrap();
    legacy
        .upsert_channel(&pharos_replica::SyncedChannel {
            channel_id: "preserve-legacy".into(),
            title: "Legacy".into(),
            created_at: 1.0,
            deleted: false,
        })
        .unwrap();
    let legacy_path = legacy.path().to_owned();
    drop(legacy);
    let error = match pharos_replica::ReplicaStore::open(root.path()) {
        Ok(_) => panic!("silently ignored populated legacy nested database"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("reconciliation"), "{error}");
    assert!(legacy_path.is_file());
    assert!(!mesh.join("replica.sqlite3").exists());
}
