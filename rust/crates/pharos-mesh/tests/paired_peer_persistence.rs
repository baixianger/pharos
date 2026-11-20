//! The existing paired directory pins endpoint identity; no daemon/provider runs.
use pharos_mesh::{MeshPeerRecord, load_peers, save_peer};

fn peer(device: &str, endpoint: &str) -> MeshPeerRecord {
    MeshPeerRecord {
        device_id: device.into(),
        endpoint_id: endpoint.into(),
        display_name: device.into(),
        roles: vec!["host".into()],
        endpoint_addr_json: None,
        tcp_address: None,
    }
}
fn endpoint() -> String {
    pharos_iroh::SecretKey::generate().public().to_string()
}

#[test]
fn registered_peer_endpoint_cannot_be_silently_replaced() {
    let root = tempfile::tempdir().unwrap();
    let original = peer("registered-node", &endpoint());
    save_peer(root.path(), &original).unwrap();
    let before = std::fs::read(root.path().join("peers.json")).unwrap();
    assert!(save_peer(root.path(), &peer("registered-node", &endpoint())).is_err());
    assert_eq!(
        std::fs::read(root.path().join("peers.json")).unwrap(),
        before
    );
    let mut updated = original;
    updated.display_name = "new display label".into();
    updated.tcp_address = Some(pharos_mesh::TcpPeerAddress {
        host: "100.123.131.117".into(),
        port: 43127,
    });
    save_peer(root.path(), &updated).unwrap();
    let values = load_peers(root.path()).unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].endpoint_id, updated.endpoint_id);
    assert_eq!(values[0].tcp_address.as_ref().unwrap().port, 43127);
}

#[test]
fn one_endpoint_cannot_be_registered_under_a_second_device_id() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = endpoint();
    save_peer(root.path(), &peer("first-node", &endpoint)).unwrap();
    let before = std::fs::read(root.path().join("peers.json")).unwrap();
    assert!(save_peer(root.path(), &peer("second-node", &endpoint)).is_err());
    assert_eq!(
        std::fs::read(root.path().join("peers.json")).unwrap(),
        before
    );
}

#[test]
fn invalid_peer_does_not_create_identity_or_configuration() {
    let root = tempfile::tempdir().unwrap();
    assert!(save_peer(root.path(), &peer("node", "not-an-endpoint")).is_err());
    assert!(!root.path().join("peers.json").exists());
    let target = root.path().join("must-not-create");
    assert!(save_peer(&target, &peer("node", "not-an-endpoint")).is_err());
    assert!(!target.exists());
}

#[test]
fn concurrent_peer_saves_preserve_every_registered_owner_in_a_private_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let peers: Vec<_> = (0..8)
        .map(|index| peer(&format!("peer-{index}"), &endpoint()))
        .collect();
    let gate = std::sync::Arc::new(std::sync::Barrier::new(peers.len()));
    std::thread::scope(|scope| {
        let tasks: Vec<_> = peers
            .iter()
            .map(|peer| {
                let gate = gate.clone();
                let path = root.path();
                scope.spawn(move || {
                    gate.wait();
                    save_peer(path, peer)
                })
            })
            .collect();
        for task in tasks {
            task.join().unwrap().unwrap();
        }
    });
    let registered = load_peers(root.path()).unwrap();
    assert_eq!(registered.len(), peers.len());
    for original in peers {
        let stored = registered
            .iter()
            .find(|p| p.device_id == original.device_id)
            .unwrap();
        assert_eq!(stored.endpoint_id, original.endpoint_id);
    }
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(root.path().join("peers.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!std::fs::read_dir(root.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}
