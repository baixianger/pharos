//! Offline fixture: configuration fencing does not start a listener or provider.
use pharos_mesh::{
    issue_node_invitation, join_invitation, load_identity, load_or_init_node_control,
    load_or_init_node_control_fenced, load_peers, publish_acceptance,
};

#[test]
fn active_node_blocks_mutation_until_fence_is_released() {
    let dir = tempfile::tempdir().unwrap();
    let issuer = dir.path().join("issuer");
    let joiner = dir.path().join("joiner");
    let issuing_identity = load_or_init_node_control(&issuer, "issuer").unwrap();
    let old = load_or_init_node_control(&joiner, "joiner").unwrap();
    let ak = pharos_iroh::SecretKey::generate();
    let bk = pharos_iroh::SecretKey::generate();
    std::fs::write(issuer.join("iroh-secret.key"), ak.to_bytes()).unwrap();
    std::fs::write(joiner.join("iroh-secret.key"), bk.to_bytes()).unwrap();
    let addr = serde_json::to_string(&pharos_mesh::EndpointAddr::new(ak.public())).unwrap();
    let invitation = issue_node_invitation(
        &issuer,
        &ak.public().to_string(),
        &addr,
        vec!["host".into()],
        60_000,
    )
    .unwrap();
    let (_, fence) = load_or_init_node_control_fenced(&joiner, "joiner").unwrap();
    let before_identity = std::fs::read(joiner.join("node-identity.json")).unwrap();
    let before_db = std::fs::read(joiner.join("node-authority.sqlite3")).unwrap();
    let error = join_invitation(&joiner, &invitation, vec!["host".into()])
        .unwrap_err()
        .to_string();
    assert!(error.contains("busy"), "{error}");
    assert_eq!(
        std::fs::read(joiner.join("node-identity.json")).unwrap(),
        before_identity
    );
    assert_eq!(
        std::fs::read(joiner.join("node-authority.sqlite3")).unwrap(),
        before_db
    );
    assert_eq!(load_identity(&joiner).unwrap().device_id, old.device_id);
    assert!(load_peers(&joiner).unwrap().is_empty());
    assert!(load_or_init_node_control_fenced(&joiner, "second").is_err());
    drop(fence);
    let accepted = join_invitation(&joiner, &invitation, vec!["host".into()]).unwrap();
    publish_acceptance(&issuer, &invitation, &accepted.acceptance).unwrap();
    let (current, fence) = load_or_init_node_control_fenced(&joiner, "joiner").unwrap();
    assert_eq!(current.trust_group_id, issuing_identity.trust_group_id);
    assert_eq!(current.membership_epoch, issuing_identity.membership_epoch);
    assert_eq!(
        load_peers(&joiner).unwrap()[0].endpoint_id,
        ak.public().to_string()
    );
    assert_ne!(current.trust_group_id, old.trust_group_id);
    drop(fence);
    // Synthetic offline epoch update checks restart consumption; it is not a
    // claim that an online epoch/revocation API exists.
    let store = pharos_replica::NodeStore::open(&joiner.join("node-authority.sqlite3")).unwrap();
    store
        .upsert_trust_group(&current.trust_group_id, 2, "{}")
        .unwrap();
    drop(store);
    let path = joiner.join("node-identity.json");
    let mut identity: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    identity["membershipEpoch"] = 2.into();
    std::fs::write(path, serde_json::to_vec(&identity).unwrap()).unwrap();
    let (updated, _fence) = load_or_init_node_control_fenced(&joiner, "joiner").unwrap();
    assert_eq!(updated.membership_epoch, 2);
}

#[test]
fn lone_fence_is_durable_node_material_and_cannot_be_reinitialized() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(pharos_replica::NODE_CONFIGURATION_FENCE);
    std::fs::write(&path, b"").unwrap();
    assert!(load_or_init_node_control_fenced(root.path(), "must-fail").is_err());
    assert!(pharos_mesh::load_or_init_node(root.path(), "legacy").is_err());
    assert!(pharos_replica::ReplicaStore::open_mesh_dir(root.path()).is_err());
    assert!(path.is_file());
    assert!(!root.path().join("node-identity.json").exists());
    assert!(!root.path().join("replica.sqlite3").exists());
}
