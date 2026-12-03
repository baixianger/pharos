//! Real endpoint fixtures: live authority must not require an endpoint rebind.
//! Native one-host transport proof only; no physical/provider acceptance claim.
use pharos_iroh::TcpPeerAddress;
use pharos_mesh::{PeerDial, ReplicaHandle, ReplicaHandleConfig, ReplicaTrustState, init_node};
use pharos_replica::ReplicaRpcError;
use std::{path::Path, sync::Arc, time::Duration};

async fn node(root: &Path, name: &str) -> Arc<ReplicaHandle> {
    node_with_sessions(root, name, None).await
}

async fn node_with_sessions(
    root: &Path,
    name: &str,
    sessions: Option<Arc<dyn pharos_replica::HostSessionHandler>>,
) -> Arc<ReplicaHandle> {
    let directory = root.join(name);
    let (identity, _) = init_node(&directory, name).unwrap();
    ReplicaHandle::open_scoped(ReplicaHandleConfig {
        data_dir: directory,
        device_id: identity.device_id,
        trust_group_id: "fixture-group".into(),
        membership_epoch: 1,
        runtime_socket: None,
        relay_disabled: true,
        tcp_bind: Some("127.0.0.1:0".parse().unwrap()),
        host_session_handler: sessions,
        host_machine_handler: None,
        host_chat_handler: None,
        allowed_peer_endpoint_ids: Some(vec![]),
    })
    .await
    .unwrap()
}

fn trust(group: &str, epoch: u64, peers: &[&ReplicaHandle]) -> ReplicaTrustState {
    ReplicaTrustState {
        trust_group_id: group.into(),
        membership_epoch: epoch,
        paired_endpoint_ids: peers.iter().map(|p| p.endpoint_id().to_string()).collect(),
        chat_handler: None,
    }
}
async fn persist(node: &ReplicaHandle, group: &str, epoch: u64) {
    node.store()
        .await
        .upsert_trust_group(group, epoch as i64, "{}")
        .unwrap();
}
async fn publish(node: &ReplicaHandle, group: &str, epoch: u64, peers: &[&ReplicaHandle]) {
    persist(node, group, epoch).await;
    node.publish_verified_trust(trust(group, epoch, peers), || Ok(()))
        .await
        .unwrap();
}
fn dial(node: &ReplicaHandle, tcp: bool) -> PeerDial {
    PeerDial {
        endpoint_id: node.endpoint_id(),
        addr: Some(node.endpoint_addr()),
        tcp_address: tcp.then(|| TcpPeerAddress {
            host: "127.0.0.1".into(),
            port: node.transport_status().tcp_local_address.unwrap().port(),
        }),
    }
}
async fn hello(
    caller: &ReplicaHandle,
    owner: &ReplicaHandle,
    tcp: bool,
) -> Result<String, ReplicaRpcError> {
    caller
        .peer_host_runtime_hello(dial(owner, tcp), Duration::from_secs(5))
        .await
        .map(|h| h.host_device_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_updates_revoke_old_peers_and_keep_the_same_tcp_and_iroh_endpoints() {
    let root = tempfile::tempdir().unwrap();
    let host = node(root.path(), "host").await;
    let a = node(root.path(), "a").await;
    let b = node(root.path(), "b").await;
    let id = host.endpoint_id();
    let address = host.transport_status().tcp_local_address;
    publish(&host, "fixture-group", 1, &[&a]).await;
    publish(&a, "fixture-group", 1, &[&host]).await;
    publish(&b, "fixture-group", 1, &[&host]).await;
    for tcp in [true, false] {
        assert!(hello(&a, &host, tcp).await.is_ok());
        assert!(
            hello(&b, &host, tcp).await.is_err(),
            "unpaired incoming peer accepted"
        );
    }
    host.suspend_authority().await.unwrap();
    assert!(host.local_hello().is_err());
    for tcp in [true, false] {
        let before = host.transport_status();
        assert!(hello(&host, &a, tcp).await.is_err());
        let after = host.transport_status();
        assert_eq!(before.tcp_outbound_attempts, after.tcp_outbound_attempts);
        assert_eq!(before.iroh_outbound_attempts, after.iroh_outbound_attempts);
        assert!(
            hello(&a, &host, tcp).await.is_err(),
            "suspended host accepted new request"
        );
    }
    publish(&host, "fixture-group", 2, &[&b]).await;
    for tcp in [true, false] {
        assert!(
            hello(&a, &host, tcp).await.is_err(),
            "revoked peer accepted"
        );
        assert!(
            hello(&b, &host, tcp).await.is_err(),
            "old membership epoch accepted"
        );
    }
    publish(&b, "fixture-group", 2, &[&host]).await;
    for tcp in [true, false] {
        assert!(hello(&b, &host, tcp).await.is_ok());
    }
    // Joining another verified group changes RPC headers, not machine/transport identity.
    publish(&host, "joined-group", 1, &[&b]).await;
    for tcp in [true, false] {
        assert!(hello(&b, &host, tcp).await.is_err());
    }
    publish(&b, "joined-group", 1, &[&host]).await;
    for tcp in [true, false] {
        assert!(hello(&b, &host, tcp).await.is_ok());
    }
    assert_eq!(host.endpoint_id(), id);
    assert_eq!(host.transport_status().tcp_local_address, address);
    let status = host.transport_status();
    assert!(status.tcp_authenticated_requests > 0);
    assert!(b.transport_status().iroh_outbound_completions >= 2);
    eprintln!(
        "live policy: both TCP and Iroh passed grant/suspend/revoke/epoch/group gates; unchanged endpoint={id}, listener={address:?}"
    );
    for node in [&host, &a, &b] {
        node.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publication_failure_disables_authority_until_explicit_verified_recovery() {
    let root = tempfile::tempdir().unwrap();
    let host = node(root.path(), "host").await;
    let peer = node(root.path(), "peer").await;
    publish(&host, "fixture-group", 1, &[&peer]).await;
    publish(&peer, "fixture-group", 1, &[&host]).await;
    let id = host.endpoint_id();
    let address = host.transport_status().tcp_local_address;
    persist(&host, "fixture-group", 2).await;
    let callback_calls = std::sync::atomic::AtomicUsize::new(0);
    let result = host
        .publish_verified_trust(trust("fixture-group", 2, &[&peer]), || {
            callback_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(ReplicaRpcError::Runtime(
                "injected publication failure".into(),
            ))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(callback_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(host.local_hello().is_err());
    publish(&peer, "fixture-group", 2, &[&host]).await;
    for tcp in [true, false] {
        assert!(hello(&peer, &host, tcp).await.is_err());
        assert!(hello(&host, &peer, tcp).await.is_err());
    }
    // Validation cannot implicitly re-enable a disabled handle.
    for candidate in [
        trust("missing-group", 1, &[&peer]),
        trust("fixture-group", 1, &[&peer]),
        trust("fixture-group", 2, &[&host]),
    ] {
        assert!(
            host.publish_verified_trust(candidate, || panic!(
                "invalid candidate reached publisher"
            ))
            .await
            .is_err()
        );
        assert!(host.local_hello().is_err());
    }
    publish(&host, "fixture-group", 2, &[&peer]).await;
    for tcp in [true, false] {
        assert!(hello(&peer, &host, tcp).await.is_ok());
    }
    // Even if durable input is incorrectly rewound, the active epoch refuses rollback.
    persist(&host, "fixture-group", 1).await;
    assert!(
        host.publish_verified_trust(trust("fixture-group", 1, &[&peer]), || panic!(
            "rollback reached publisher"
        ))
        .await
        .is_err()
    );
    assert_eq!(host.membership_epoch().unwrap(), 2);
    persist(&host, "fixture-group", 2).await;
    assert_eq!(host.endpoint_id(), id);
    assert_eq!(host.transport_status().tcp_local_address, address);
    for node in [&host, &peer] {
        node.shutdown().await.unwrap();
    }
}

struct WaitingSessions {
    entered: tokio::sync::Notify,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    calls: std::sync::atomic::AtomicUsize,
}
impl pharos_replica::HostSessionHandler for WaitingSessions {
    fn query(
        &self,
        request: pharos_protocol::host_session::HostSessionQueryRequest,
    ) -> Result<
        pharos_protocol::host_session::HostSessionQueryResponse,
        pharos_replica::HostSessionFault,
    > {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.entered.notify_one();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .expect("release accepted query");
        Ok(
            pharos_protocol::host_session::HostSessionQueryResponse::new(
                request.host_device_id,
                request.query_kind,
                pharos_protocol::host_session::HostSessionQueryData::Sessions { sessions: vec![] },
            ),
        )
    }
    fn action(
        &self,
        _: pharos_protocol::host_session::HostSessionActionRequest,
    ) -> Result<
        pharos_protocol::host_session::HostSessionActionResponse,
        pharos_replica::HostSessionFault,
    > {
        panic!("read test must never dispatch a mutation")
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepted_query_finishes_once_while_new_requests_observe_revocation() {
    let root = tempfile::tempdir().unwrap();
    let (release, receiver) = std::sync::mpsc::channel();
    let handler = Arc::new(WaitingSessions {
        entered: tokio::sync::Notify::new(),
        release: std::sync::Mutex::new(receiver),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let host = node_with_sessions(root.path(), "host", Some(handler.clone())).await;
    let peer = node(root.path(), "peer").await;
    publish(&host, "fixture-group", 1, &[&peer]).await;
    publish(&peer, "fixture-group", 1, &[&host]).await;
    let caller = peer.clone();
    let target = dial(&host, true);
    let owner = host.device_id().to_string();
    let pending = tokio::spawn(async move {
        caller
            .peer_host_session_query(
                target,
                pharos_protocol::host_session::HostSessionQueryRequest::list_sessions(owner),
                Duration::from_secs(15),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), handler.entered.notified())
        .await
        .unwrap();
    publish(&host, "fixture-group", 2, &[]).await;
    for tcp in [true, false] {
        assert!(hello(&peer, &host, tcp).await.is_err());
    }
    release.send(()).unwrap();
    let result = pending.await.unwrap().unwrap();
    assert_eq!(result.host_device_id, host.device_id());
    assert_eq!(handler.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    for node in [&host, &peer] {
        node.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn paired_product_peer_cannot_pull_or_push_chat_replica() {
    use pharos_mesh::{ReplicaSyncPullRequest, ReplicaSyncPushRequest};
    let root = tempfile::tempdir().unwrap();
    let host = node(root.path(), "host").await;
    let peer = node(root.path(), "peer").await;
    publish(&host, "fixture-group", 1, &[&peer]).await;
    publish(&peer, "fixture-group", 1, &[&host]).await;
    host.upsert_local_channel(pharos_replica::SyncedChannel {channel_id:"private".into(),title:"private original".into(),created_at:1.0,deleted:false}).await.unwrap();
    let pull = || ReplicaSyncPullRequest { conversation: None, cursor: None, limit: 256 };
    let before = serde_json::to_value(host.store().await.sync_pull(&pull()).unwrap()).unwrap();
    for tcp in [true, false] {
        let dial = dial(&host, tcp);
        assert!(peer.peer_host_runtime_hello(dial.clone(), Duration::from_secs(10)).await.is_ok());
        let error = peer.peer_sync_pull(dial.clone(), pull(), Duration::from_secs(10)).await.unwrap_err();
        assert!(error.to_string().contains("unsupported-operation"), "{error}");
        let error = peer.peer_sync_push(dial, ReplicaSyncPushRequest {
            channels: vec![pharos_replica::SyncedChannel {channel_id:"injected".into(),title:"forged".into(),created_at:1.0,deleted:false}],
            threads: vec![],root_messages:vec![],messages:vec![]
        }, Duration::from_secs(10)).await.unwrap_err();
        assert!(error.to_string().contains("unsupported-operation"), "{error}");
    }
    let after = serde_json::to_value(host.store().await.sync_pull(&pull()).unwrap()).unwrap();
    assert_eq!(before, after);
    peer.shutdown().await.unwrap();
    host.shutdown().await.unwrap();
}
