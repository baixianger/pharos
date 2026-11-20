//! Existing mesh profile supplies routing hints without granting identity authority.
use pharos_mesh::{MeshPeerRecord, TcpPeerAddress, load_tcp_listen};
#[test]
fn tcp_listen_defaults_and_explicit_config_are_not_silently_repaired() {
    let root = tempfile::tempdir().unwrap();
    let default = load_tcp_listen(root.path()).unwrap();
    assert!(default.ip().is_unspecified());
    assert_eq!(default.port(), 0);
    let config = root.path().join("tcp-listen.json");
    std::fs::write(&config, r#"{"listen":"127.0.0.1:43127"}"#).unwrap();
    assert_eq!(
        load_tcp_listen(root.path()).unwrap().to_string(),
        "127.0.0.1:43127"
    );
    for invalid in [
        r#"{"listen":"not-an-address"}"#,
        r#"{"listen":"127.0.0.1:0","unknown":true}"#,
        "{",
    ] {
        std::fs::write(&config, invalid).unwrap();
        assert!(load_tcp_listen(root.path()).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), invalid);
    }
}
#[test]
fn legacy_peer_records_select_iroh_and_invalid_tcp_does_not_change_registry() {
    let root = tempfile::tempdir().unwrap();
    let mut peer: MeshPeerRecord = serde_json::from_str(
        r#"{"deviceId":"owner","endpointId":"existing-endpoint","displayName":"Peer","roles":[]}"#,
    )
    .unwrap();
    peer.endpoint_id = pharos_iroh::SecretKey::generate().public().to_string();
    assert!(peer.tcp_address.is_none());
    pharos_mesh::save_peer(root.path(), &peer).unwrap();
    let original = std::fs::read(root.path().join("peers.json")).unwrap();
    peer.tcp_address = Some(TcpPeerAddress {
        host: "user@host".into(),
        port: 43127,
    });
    assert!(pharos_mesh::save_peer(root.path(), &peer).is_err());
    assert_eq!(
        std::fs::read(root.path().join("peers.json")).unwrap(),
        original
    );
    for host in ["Xiangs-Mac-mini.local", "100.123.131.117", "::1"] {
        peer.tcp_address = Some(TcpPeerAddress {
            host: host.into(),
            port: 43127,
        });
        pharos_mesh::save_peer(root.path(), &peer).unwrap();
        let loaded = pharos_mesh::load_peers(root.path()).unwrap();
        assert_eq!(loaded[0].tcp_address.as_ref().unwrap().host, host);
        assert_eq!(loaded[0].endpoint_id, peer.endpoint_id);
    }
}
