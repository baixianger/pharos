//! Device identity must never rotate merely because the backend restarts.
use pharos_mesh::{init_node, load_identity, load_or_init_node};

#[test]
fn initializing_an_existing_node_does_not_replace_its_identity_or_key() {
    let dir = tempfile::tempdir().unwrap();
    let (original, _) = init_node(dir.path(), "first name").unwrap();
    let key_before = std::fs::read(dir.path().join("signing.key")).unwrap();
    assert!(init_node(dir.path(), "new name").is_err());
    assert_eq!(
        load_identity(dir.path()).unwrap().device_id,
        original.device_id
    );
    assert_eq!(
        std::fs::read(dir.path().join("signing.key")).unwrap(),
        key_before
    );
}

#[test]
fn restart_reuses_paired_identity_and_ignores_a_changed_display_name() {
    let dir = tempfile::tempdir().unwrap();
    let first = load_or_init_node(dir.path(), "original").unwrap();
    let second = load_or_init_node(dir.path(), "renamed Mac").unwrap();
    assert_eq!(first.device_id, second.device_id);
    assert_eq!(first.trust_group_id, second.trust_group_id);
    assert_eq!(first.signing_public_key_b64, second.signing_public_key_b64);
    assert_eq!(second.display_name, "original");
    let other = tempfile::tempdir().unwrap();
    assert_ne!(
        first.device_id,
        load_or_init_node(other.path(), "original")
            .unwrap()
            .device_id
    );
}

#[test]
fn concurrent_backend_starts_share_one_identity() {
    let dir = tempfile::tempdir().unwrap();
    let ids = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..12)
            .map(|_| scope.spawn(|| load_or_init_node(dir.path(), "Mac").unwrap().device_id))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(ids.iter().all(|id| id == &ids[0]));
    assert_eq!(load_identity(dir.path()).unwrap().device_id, ids[0]);
}

#[test]
fn damaged_or_incomplete_identity_is_an_error_without_rotation() {
    for missing in ["signing.key", "node-identity.json"] {
        let dir = tempfile::tempdir().unwrap();
        init_node(dir.path(), "Mac").unwrap();
        std::fs::remove_file(dir.path().join(missing)).unwrap();
        assert!(load_or_init_node(dir.path(), "Mac").is_err());
        assert!(!dir.path().join(missing).exists());
    }
    let dir = tempfile::tempdir().unwrap();
    init_node(dir.path(), "Mac").unwrap();
    std::fs::write(dir.path().join("node-identity.json"), "broken").unwrap();
    assert!(load_or_init_node(dir.path(), "Mac").is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("node-identity.json")).unwrap(),
        "broken"
    );
}

#[test]
fn a_key_from_another_node_is_rejected() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    init_node(a.path(), "A").unwrap();
    init_node(b.path(), "B").unwrap();
    std::fs::copy(b.path().join("signing.key"), a.path().join("signing.key")).unwrap();
    assert!(load_or_init_node(a.path(), "A").is_err());
}

#[test]
fn losing_both_identity_files_does_not_mint_a_new_owner_over_the_old_store() {
    for startup in [load_or_init_node, initialize] {
        let root = tempfile::tempdir().unwrap();
        init_node(root.path(), "registered owner").unwrap();
        std::fs::remove_file(root.path().join("node-identity.json")).unwrap();
        std::fs::remove_file(root.path().join("signing.key")).unwrap();
        let database = root.path().join("replica.sqlite3");
        let before = std::fs::read(&database).unwrap();
        assert!(
            startup(root.path(), "replacement compute").is_err(),
            "old persistent store must require identity recovery, not a new machine ID"
        );
        assert!(!root.path().join("node-identity.json").exists());
        assert!(!root.path().join("signing.key").exists());
        assert_eq!(std::fs::read(database).unwrap(), before);
    }
}

#[test]
fn orphaned_durable_node_artifacts_require_recovery_before_initialization() {
    for artifact in [
        "iroh-secret.key",
        "replica.sqlite3",
        "replica.sqlite3-wal",
        "replica.sqlite3-shm",
        "replica.sqlite3-journal",
        "action-receipts.sqlite3",
        "action-receipts.sqlite3-wal",
        "action-receipts.sqlite3-shm",
        "action-receipts.sqlite3-journal",
        "mesh/replica.sqlite3",
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(artifact);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"retained node material").unwrap();
        for startup in [load_or_init_node, initialize] {
            assert!(
                startup(root.path(), "new").is_err(),
                "rotated over {artifact}"
            );
            assert!(!root.path().join("node-identity.json").exists());
            assert!(!root.path().join("signing.key").exists());
            assert_eq!(std::fs::read(&path).unwrap(), b"retained node material");
        }
    }
}

#[cfg(unix)]
#[test]
fn dangling_identity_material_links_are_not_treated_as_a_new_node() {
    for artifact in [
        "node-identity.json",
        "signing.key",
        "iroh-secret.key",
        "peers.json",
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(artifact);
        std::os::unix::fs::symlink("missing-original-volume", &path).unwrap();
        assert!(
            load_or_init_node(root.path(), "new").is_err(),
            "rotated over {artifact}"
        );
        assert!(init_node(root.path(), "new").is_err());
        assert_eq!(
            std::fs::read_link(path).unwrap(),
            std::path::Path::new("missing-original-volume")
        );
    }
}

fn initialize(
    path: &std::path::Path,
    name: &str,
) -> Result<pharos_mesh::MeshNodeIdentity, pharos_mesh::MeshError> {
    init_node(path, name).map(|(identity, _)| identity)
}
