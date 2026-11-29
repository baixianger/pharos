//! Independent negative control for loss of both Node authority markers.
#[test]
fn lost_node_authority_must_not_become_legacy() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    pharos_mesh::load_or_init_node_control(root, "review").unwrap();
    let evidence = std::env::var_os("PHAROS_REVIEW_EVIDENCE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    std::fs::create_dir_all(&evidence).unwrap();
    for name in ["node-control.mode", "node-authority.sqlite3", "node-identity.json", "signing.key"] {
        std::fs::copy(root.join(name), evidence.join(name)).unwrap();
    }
    std::fs::remove_file(root.join("node-control.mode")).unwrap();
    std::fs::remove_file(root.join("node-authority.sqlite3")).unwrap();
    let legacy = pharos_mesh::load_or_init_node(root, "legacy");
    let store = pharos_replica::ReplicaStore::open_mesh_dir(root);
    let legacy_ok = legacy.is_ok();
    let store_ok = store.is_ok();
    let created_path = store.as_ref().ok().map(|store| store.path().to_owned());
    drop(store);
    if let Some(path) = created_path {
        std::fs::copy(path, evidence.join("unexpected-replica.sqlite3")).unwrap();
    }
    assert!(!legacy_ok && !store_ok, "lost Node authority accepted as legacy: legacy_ok={legacy_ok}, store_ok={store_ok}");
}

#[test]
fn initialized_legacy_identity_reopens_with_its_authority() {
    let temp = tempfile::tempdir().unwrap();
    let (original, _) = pharos_mesh::init_node(temp.path(), "legacy").unwrap();
    let reopened = pharos_mesh::load_or_init_node(temp.path(), "ignored").unwrap();
    assert_eq!(original.device_id, reopened.device_id);
    assert!(pharos_replica::ReplicaStore::open_mesh_dir(temp.path()).is_ok());
}
