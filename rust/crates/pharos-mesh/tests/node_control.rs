//! Synthetic one-host fixtures; not physical cross-host or provider acceptance.
use pharos_mesh::{
    PeerDial, ReplicaHandle, ReplicaHandleConfig, ReplicaTrustState, TcpPeerAddress,
    issue_node_invitation, join_invitation, load_or_init_node_control, publish_acceptance,
};
use pharos_protocol::host_session::{
    HostSessionActionRequest, HostSessionActionResponse, HostSessionQueryData,
    HostSessionQueryRequest, HostSessionQueryResponse,
};
use pharos_replica::{HostSessionFault, HostSessionHandler, ReplicaSyncPullRequest};
use std::{path::Path, sync::Arc, time::Duration};

struct Sessions;
impl HostSessionHandler for Sessions {
    fn query(
        &self,
        request: HostSessionQueryRequest,
    ) -> Result<HostSessionQueryResponse, HostSessionFault> {
        Ok(HostSessionQueryResponse::new(
            request.host_device_id,
            request.query_kind,
            HostSessionQueryData::Sessions { sessions: vec![] },
        ))
    }
    fn action(
        &self,
        _: HostSessionActionRequest,
    ) -> Result<HostSessionActionResponse, HostSessionFault> {
        Err(HostSessionFault::Unsupported("fixture".into()))
    }
}
async fn open(root: &Path) -> Arc<ReplicaHandle> {
    let id = load_or_init_node_control(root, "fixture").unwrap();
    ReplicaHandle::open_node_control(ReplicaHandleConfig {
        data_dir: root.to_owned(),
        device_id: id.device_id,
        trust_group_id: id.trust_group_id,
        membership_epoch: id.membership_epoch,
        runtime_socket: None,
        relay_disabled: true,
        tcp_bind: Some("127.0.0.1:0".parse().unwrap()),
        host_session_handler: Some(Arc::new(Sessions)),
        host_machine_handler: None,
        host_chat_handler: None,
        allowed_peer_endpoint_ids: Some(vec![]),
    })
    .await
    .unwrap()
}
fn dial(handle: &ReplicaHandle, tcp: bool) -> PeerDial {
    PeerDial {
        endpoint_id: handle.endpoint_id(),
        addr: Some(handle.endpoint_addr()),
        tcp_address: tcp.then(|| TcpPeerAddress {
            host: "127.0.0.1".into(),
            port: handle.transport_status().tcp_local_address.unwrap().port(),
        }),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_pairing_and_control_use_real_isolated_stores() {
    let temp = tempfile::tempdir().unwrap();
    let a_dir = temp.path().join("a");
    let b_dir = temp.path().join("b");
    let a = open(&a_dir).await;
    let b = open(&b_dir).await;
    let address = serde_json::to_string(&a.endpoint_addr()).unwrap();
    let invitation = issue_node_invitation(
        &a_dir,
        &a.endpoint_id_string(),
        &address,
        vec!["host".into()],
        60_000,
    )
    .unwrap();
    let acceptance = join_invitation(&b_dir, &invitation, vec!["host".into()])
        .unwrap()
        .acceptance;
    publish_acceptance(&a_dir, &invitation, &acceptance).unwrap();
    let ai = load_or_init_node_control(&a_dir, "changed").unwrap();
    let bi = load_or_init_node_control(&b_dir, "changed").unwrap();
    assert_eq!(ai.trust_group_id, bi.trust_group_id);
    assert_eq!(ai.membership_epoch, bi.membership_epoch);
    for (node, id, peer) in [(&a, &ai, &b), (&b, &bi, &a)] {
        node.publish_verified_trust(
            ReplicaTrustState {
                trust_group_id: id.trust_group_id.clone(),
                membership_epoch: id.membership_epoch,
                paired_endpoint_ids: vec![peer.endpoint_id_string()],
                chat_handler: None,
            },
            || Ok(()),
        )
        .await
        .unwrap();
    }
    for tcp in [true, false] {
        let result = b
            .peer_host_session_query(
                dial(&a, tcp),
                HostSessionQueryRequest::list_sessions(&ai.device_id),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert!(matches!(result.data, HostSessionQueryData::Sessions { .. }));
        let sync = b
            .peer_sync_pull(
                dial(&a, tcp),
                ReplicaSyncPullRequest {
                    conversation: None,
                    cursor: None,
                    limit: 1,
                },
                Duration::from_secs(10),
            )
            .await;
        assert!(sync.is_err(), "node accepted chat sync");
    }
    assert!(a.transport_status().tcp_authenticated_requests > 0);
    for dir in [&a_dir, &b_dir] {
        assert!(!dir.join("replica.sqlite3").exists());
        assert!(dir.join(pharos_replica::NODE_AUTHORITY_DB).exists());
        assert!(dir.join("action-receipts.sqlite3").exists());
        assert!(pharos_mesh::load_or_init_node(dir, "legacy").is_err());
        assert!(pharos_replica::ReplicaStore::open_mesh_dir(dir).is_err());
    }
    let before = (
        bi.device_id.clone(),
        bi.signing_public_key_b64.clone(),
        b.endpoint_id_string(),
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    drop(a);
    drop(b);
    let reopened = open(&b_dir).await;
    let after = load_or_init_node_control(&b_dir, "different").unwrap();
    assert_eq!(
        before,
        (
            after.device_id,
            after.signing_public_key_b64,
            reopened.endpoint_id_string()
        )
    );
    reopened.shutdown().await.unwrap();
    if let Ok(path) = std::env::var("PHAROS_NODE_CONTROL_EVIDENCE") {
        std::fs::create_dir_all(&path).unwrap();
        for (name, dir) in [("issuer", &a_dir), ("joiner", &b_dir)] {
            for file in [pharos_replica::NODE_AUTHORITY_DB, "action-receipts.sqlite3"] {
                std::fs::copy(
                    dir.join(file),
                    Path::new(&path).join(format!("{name}-{file}")),
                )
                .unwrap();
            }
        }
    }
}
#[test]
fn legacy_and_invalid_roots_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    pharos_mesh::init_node(root.path(), "old").unwrap();
    assert!(load_or_init_node_control(root.path(), "new").is_err());
    assert!(!root.path().join(pharos_replica::NODE_AUTHORITY_DB).exists());
    let other = tempfile::tempdir().unwrap();
    let id = load_or_init_node_control(other.path(), "new").unwrap();
    let store =
        pharos_replica::NodeStore::open(&other.path().join(pharos_replica::NODE_AUTHORITY_DB))
            .unwrap();
    store
        .upsert_trust_group(&id.trust_group_id, 2, "{}")
        .unwrap();
    assert!(load_or_init_node_control(other.path(), "new").is_err());
    store
        .upsert_trust_group(&id.trust_group_id, 1, "{}")
        .unwrap();
    std::fs::write(other.path().join("signing.key"), [42; 32]).unwrap();
    assert!(load_or_init_node_control(other.path(), "new").is_err());
    std::fs::remove_file(other.path().join(pharos_replica::NODE_AUTHORITY_DB)).unwrap();
    assert!(load_or_init_node_control(other.path(), "new").is_err());
    assert!(pharos_mesh::load_or_init_node(other.path(), "legacy").is_err());
    assert!(pharos_replica::ReplicaStore::open_mesh_dir(other.path()).is_err());
}

#[test]
fn signed_pairing_persists_without_transport_start() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("issuer");
    let b = root.path().join("joiner");
    let issuer = load_or_init_node_control(&a, "issuer").unwrap();
    let joiner = load_or_init_node_control(&b, "joiner").unwrap();
    let ak = pharos_iroh::SecretKey::generate();
    let bk = pharos_iroh::SecretKey::generate();
    std::fs::write(a.join("iroh-secret.key"), ak.to_bytes()).unwrap();
    std::fs::write(b.join("iroh-secret.key"), bk.to_bytes()).unwrap();
    let addr = serde_json::to_string(&pharos_mesh::EndpointAddr::new(ak.public())).unwrap();
    let invite = issue_node_invitation(
        &a,
        &ak.public().to_string(),
        &addr,
        vec!["host".into()],
        60_000,
    )
    .unwrap();
    let acceptance = join_invitation(&b, &invite, vec!["host".into()])
        .unwrap()
        .acceptance;
    publish_acceptance(&a, &invite, &acceptance).unwrap();
    let recovered_a = load_or_init_node_control(&a, "rename").unwrap();
    let recovered_b = load_or_init_node_control(&b, "rename").unwrap();
    assert_eq!(recovered_a.device_id, issuer.device_id);
    assert_eq!(recovered_b.device_id, joiner.device_id);
    assert_eq!(
        recovered_b.signing_public_key_b64,
        joiner.signing_public_key_b64
    );
    assert_eq!(recovered_a.trust_group_id, recovered_b.trust_group_id);
    assert_eq!(recovered_a.membership_epoch, recovered_b.membership_epoch);
    assert_eq!(
        pharos_mesh::load_peers(&a).unwrap()[0].endpoint_id,
        bk.public().to_string()
    );
    assert_eq!(
        pharos_mesh::load_peers(&b).unwrap()[0].endpoint_id,
        ak.public().to_string()
    );
    assert!(
        join_invitation(&b, &invite, vec!["host".into()])
            .unwrap()
            .replayed
    );
    assert!(
        publish_acceptance(&a, &invite, &acceptance)
            .unwrap()
            .replayed
    );
    assert!(!a.join("replica.sqlite3").exists());
    assert!(!b.join("replica.sqlite3").exists());
    if let Ok(path) = std::env::var("PHAROS_NODE_CONTROL_EVIDENCE") {
        std::fs::create_dir_all(&path).unwrap();
        for (name, dir) in [("issuer", &a), ("joiner", &b)] {
            std::fs::copy(
                dir.join(pharos_replica::NODE_AUTHORITY_DB),
                Path::new(&path).join(format!("{name}-node-authority.sqlite3")),
            )
            .unwrap();
        }
    }
}

#[tokio::test]
async fn control_rejects_legacy_runtime_socket_before_opening_files() {
    let root = tempfile::tempdir().unwrap();
    let result = ReplicaHandle::open_node_control(ReplicaHandleConfig {
        data_dir: root.path().to_owned(),
        device_id: "fixture".into(),
        trust_group_id: "fixture".into(),
        membership_epoch: 1,
        runtime_socket: Some(root.path().join("runtime.sock")),
        relay_disabled: true,
        tcp_bind: None,
        host_session_handler: None,
        host_machine_handler: None,
        host_chat_handler: None,
        allowed_peer_endpoint_ids: Some(vec![]),
    })
    .await;
    assert!(result.is_err());
    assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn dangling_node_marker_cannot_be_reopened_as_legacy() {
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        root.path().join("lost-marker"),
        root.path().join(pharos_replica::NODE_MODE_MARKER),
    )
    .unwrap();
    assert!(pharos_mesh::load_or_init_node(root.path(), "legacy").is_err());
    assert!(pharos_replica::ReplicaStore::open_mesh_dir(root.path()).is_err());
    assert!(!root.path().join("replica.sqlite3").exists());
}
