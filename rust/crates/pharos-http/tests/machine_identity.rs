//! Real backend startup uses the paired device identity, including after restart.
use axum::{Router, body::Body, http::Request};
use http_body_util::BodyExt;
use pharos_http::{RealOptions, api_router, build_real_app_state};
use pharos_mesh::{MeshPeerRecord, init_node, load_identity, save_peer};
use serde_json::Value;
use tower::ServiceExt;

#[tokio::test]
async fn ordinary_backend_recovers_committed_join_before_publishing_machine_inventory() {
    let root = tempfile::tempdir().unwrap();
    let mesh = root.path().join("mesh");
    let (original, local_key) = init_node(&mesh, "Existing registered owner").unwrap();
    // Synthetic test-only transport key; no listener or provider is started.
    std::fs::write(mesh.join("iroh-secret.key"), local_key.to_bytes()).unwrap();
    let original_file = std::fs::read(mesh.join("node-identity.json")).unwrap();
    let (issuer, issuer_key) = init_node(&root.path().join("issuer"), "Issuer").unwrap();
    let endpoint = pharos_mesh::EndpointId::from_bytes(issuer_key.verifying_key().as_bytes())
        .unwrap()
        .to_string();
    let invitation = pharos_mesh::issue_invitation(
        &issuer_key,
        pharos_mesh::IssueInvitationArgs {
            trust_group_id: &issuer.trust_group_id,
            membership_epoch: issuer.membership_epoch,
            inviter_device_id: &issuer.device_id,
            inviter_endpoint_id: &endpoint,
            inviter_address_ticket: "",
            inviter_roles: issuer.roles.clone(),
            requested_roles: vec!["host".into(), "replica".into()],
            lifetime_ms: 60_000,
        },
    )
    .unwrap();
    pharos_mesh::join_invitation(&mesh, &invitation, vec!["host".into(), "replica".into()])
        .unwrap();
    // Materialize the same durable state as a crash after prepare: committed
    // admission/redo record, original identity, no published peer snapshot.
    let db = rusqlite::Connection::open(mesh.join("replica.sqlite3")).unwrap();
    assert_eq!(
        db.execute("UPDATE pairing_joins SET state='pending'", [])
            .unwrap(),
        1
    );
    drop(db);
    std::fs::write(mesh.join("node-identity.json"), original_file).unwrap();
    std::fs::remove_file(mesh.join("peers.json")).unwrap();
    let state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    state
        .hosts
        .set_discovery_root(root.path().join("empty-home"));
    assert_eq!(
        state.hosts.get_host("local").unwrap().host_id,
        original.device_id
    );
    assert!(!state.hosts.get_host(&issuer.device_id).unwrap().reachable);
    let saved = load_identity(&mesh).unwrap();
    assert_eq!(saved.trust_group_id, issuer.trust_group_id);
    assert_eq!(
        saved.signing_public_key_b64,
        original.signing_public_key_b64
    );
    assert_eq!(
        std::fs::read(mesh.join("signing.key")).unwrap(),
        local_key.to_bytes()
    );
    let inventory = get(&api_router(state), "/api/v1/hosts").await;
    assert!(inventory.to_string().contains(&issuer.device_id));
    assert!(
        pharos_mesh::join_invitation(&mesh, &invitation, vec!["host".into(), "replica".into()])
            .unwrap()
            .replayed
    );
}

#[tokio::test]
async fn ordinary_backend_recovers_issuer_publication_before_exposing_peer_inventory() {
    let root = tempfile::tempdir().unwrap();
    let mesh = root.path().join("mesh");
    let (issuer, signing) = init_node(&mesh, "Permanent issuer").unwrap();
    // Persist a synthetic transport identity; this test starts no network listener.
    std::fs::write(mesh.join("iroh-secret.key"), signing.to_bytes()).unwrap();
    let endpoint = pharos_mesh::EndpointId::from_bytes(signing.verifying_key().as_bytes())
        .unwrap()
        .to_string();
    let invitation = pharos_mesh::issue_invitation(
        &signing,
        pharos_mesh::IssueInvitationArgs {
            trust_group_id: &issuer.trust_group_id,
            membership_epoch: issuer.membership_epoch,
            inviter_device_id: &issuer.device_id,
            inviter_endpoint_id: &endpoint,
            inviter_address_ticket: "",
            inviter_roles: issuer.roles.clone(),
            requested_roles: vec!["host".into()],
            lifetime_ms: 60_000,
        },
    )
    .unwrap();
    let peer_dir = root.path().join("acceptor");
    let (peer, peer_signing) = init_node(&peer_dir, "Peer").unwrap();
    std::fs::write(peer_dir.join("iroh-secret.key"), peer_signing.to_bytes()).unwrap();
    let acceptance = pharos_mesh::join_invitation(&peer_dir, &invitation, vec!["host".into()])
        .unwrap()
        .acceptance;
    let receipt = pharos_mesh::publish_acceptance(&mesh, &invitation, &acceptance).unwrap();
    let identity = std::fs::read(mesh.join("node-identity.json")).unwrap();
    let db = rusqlite::Connection::open(mesh.join("replica.sqlite3")).unwrap();
    assert_eq!(
        db.execute("UPDATE pairing_publications SET state='pending'", [])
            .unwrap(),
        1
    );
    drop(db);
    std::fs::remove_file(mesh.join("peers.json")).unwrap();
    let state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    state
        .hosts
        .set_discovery_root(root.path().join("empty-home"));
    assert_eq!(
        state.hosts.get_host("local").unwrap().host_id,
        issuer.device_id
    );
    assert!(!state.hosts.get_host(&peer.device_id).unwrap().reachable);
    assert_eq!(
        std::fs::read(mesh.join("node-identity.json")).unwrap(),
        identity
    );
    let inventory = get(&api_router(state), "/api/v1/hosts").await;
    assert!(inventory.to_string().contains(&peer.device_id));
    let replay = pharos_mesh::publish_acceptance(&mesh, &invitation, &acceptance).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.recorded_at_ms, receipt.recorded_at_ms);
    // A damaged completed journal must not manufacture a new receipt through
    // the primitive replay path or restore a subsequently revoked peer role.
    let db = rusqlite::Connection::open(mesh.join("replica.sqlite3")).unwrap();
    db.execute("DELETE FROM pairing_receipts", []).unwrap();
    db.execute(
        "UPDATE device_identity SET meta_json='{\"roles\":[]}' WHERE device_id=?1",
        [&peer.device_id],
    )
    .unwrap();
    assert!(pharos_mesh::publish_acceptance(&mesh, &invitation, &acceptance).is_err());
    let remaining: i64 = db
        .query_row("SELECT COUNT(*) FROM pairing_receipts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 0);
    let meta: String = db
        .query_row(
            "SELECT meta_json FROM device_identity WHERE device_id=?1",
            [&peer.device_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(meta, "{\"roles\":[]}");
}

#[test]
fn ordinary_backend_refuses_lost_identity_instead_of_reassigning_existing_sessions() {
    let root = tempfile::tempdir().unwrap();
    let mesh = root.path().join("mesh");
    init_node(&mesh, "registered owner").unwrap();
    std::fs::remove_file(mesh.join("node-identity.json")).unwrap();
    std::fs::remove_file(mesh.join("signing.key")).unwrap();
    let before = std::fs::read(mesh.join("replica.sqlite3")).unwrap();
    let error = match build_real_app_state(RealOptions::new(root.path())) {
        Ok(_) => panic!("backend silently assigned a new machine identity"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("identity recovery"), "{error}");
    assert!(!mesh.join("node-identity.json").exists());
    assert!(!mesh.join("signing.key").exists());
    assert_eq!(std::fs::read(mesh.join("replica.sqlite3")).unwrap(), before);
}

async fn get(app: &Router, path: &str) -> Value {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn real_backend_keeps_device_identity_on_restart_and_local_is_only_an_alias() {
    let dir = tempfile::tempdir().unwrap();
    let state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    state
        .hosts
        .set_discovery_root(dir.path().join("empty-home"));
    let local = state.hosts.get_host("local").unwrap();
    assert_ne!(
        local.host_id, "local",
        "local is not a globally unique device ID"
    );
    assert_eq!(
        load_identity(&dir.path().join("mesh")).unwrap().device_id,
        local.host_id
    );
    let app = api_router(state);
    let alias = get(&app, "/api/v1/hosts/local").await;
    let canonical = get(&app, &format!("/api/v1/hosts/{}", local.host_id)).await;
    assert_eq!(alias, canonical);
    let sessions = get(&app, "/api/v1/machines/local/sessions").await;
    assert_eq!(sessions["machineId"], local.host_id);
    assert!(sessions["sessions"].as_array().unwrap().is_empty());
    drop(app);
    let reopened = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    assert_eq!(
        reopened.hosts.get_host("local").unwrap().host_id,
        local.host_id
    );
    assert_eq!(reopened.hosts.list_hosts().len(), 1);
    let other = tempfile::tempdir().unwrap();
    let distinct = build_real_app_state(RealOptions::new(other.path())).unwrap();
    assert_ne!(
        distinct.hosts.get_host("local").unwrap().host_id,
        local.host_id
    );
}

#[tokio::test]
async fn real_backend_reuses_pairing_and_registers_peers_as_unreachable_until_connected() {
    let dir = tempfile::tempdir().unwrap();
    let mesh_dir = dir.path().join("mesh");
    let (mut owner, _) = init_node(&mesh_dir, "Paired Mac").unwrap();
    owner.trust_group_id = "already-paired-group".into();
    owner.membership_epoch = 4;
    std::fs::write(
        mesh_dir.join("node-identity.json"),
        serde_json::to_vec(&owner).unwrap(),
    )
    .unwrap();
    let (_, peer_signing) = init_node(&dir.path().join("peer-fixture"), "Other Mac").unwrap();
    save_peer(
        &mesh_dir,
        &MeshPeerRecord {
            device_id: "trusted-peer".into(),
            endpoint_id: pharos_mesh::EndpointId::from_bytes(
                peer_signing.verifying_key().as_bytes(),
            )
            .unwrap()
            .to_string(),
            display_name: "Other Mac".into(),
            roles: vec!["host".into()],
            endpoint_addr_json: None,
            tcp_address: None,
        },
    )
    .unwrap();
    for _ in 0..2 {
        let state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
        let local = state.hosts.get_host("local").unwrap();
        assert_eq!(local.host_id, owner.device_id);
        assert_eq!(local.display_name, "Paired Mac");
        let peer = state.hosts.get_host("trusted-peer").unwrap();
        assert!(!peer.reachable);
        assert!(!peer.is_this_host);
        assert!(peer.last_seen_at.is_none());
        assert_eq!(state.hosts.list_hosts().len(), 2);
        let saved = load_identity(&mesh_dir).unwrap();
        assert_eq!(saved.trust_group_id, "already-paired-group");
        assert_eq!(saved.membership_epoch, 4);
    }
}

#[tokio::test]
async fn enrolling_an_existing_local_inventory_preserves_session_ids_and_delete_tombstones() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("home/.codex/sessions");
    std::fs::create_dir_all(&source).unwrap();
    for id in ["keep", "deleted"] {
        std::fs::write(
            source.join(format!("{id}.jsonl")),
            format!(r#"{{"session_id":"{id}","title":"Fixture"}}"#),
        )
        .unwrap();
    }
    let store = std::sync::Arc::new(
        pharos_session::LifecycleStore::open_under_data_dir(dir.path()).unwrap(),
    );
    let old =
        pharos_http::hosts::HostRegistry::with_local_host().with_lifecycle_store(store.clone());
    old.set_discovery_root(dir.path().join("home"));
    assert_eq!(old.discover_local_sessions("local").records.len(), 2);
    store
        .mark_deleted(
            "discovered:codex:local:deleted",
            "local",
            "codex",
            None,
            None,
            None,
        )
        .unwrap();
    drop(old);
    drop(store);
    let state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    state.hosts.set_discovery_root(dir.path().join("home"));
    let id = state.hosts.get_host("local").unwrap().host_id;
    let sessions = get(&api_router(state), "/api/v1/machines/local/sessions").await;
    let rows = sessions["sessions"].as_array().unwrap();
    assert_eq!(
        rows.len(),
        1,
        "identity enrollment must not resurrect deleted Sessions"
    );
    assert_eq!(rows[0]["sessionId"], "discovered:codex:local:keep");
    assert_eq!(rows[0]["machineId"], id);
}
