//! Native caller + real mutual TLS/TCP peer: older/misidentified owners execute no mutation.
//! The peer is a protocol fixture, not real provider/durability acceptance.
use pharos_iroh::{MeshTcpEndpoint, MeshTransportExchange, SecretKey, TcpPeerAddress};
use pharos_mesh::{PeerDial, ReplicaHandle, ReplicaHandleConfig, init_node};
use pharos_protocol::{
    ReplicaRpcOperation,
    host_session::{
        ACTION_CAPABILITY, DURABLE_ACTION_CAPABILITY, HostSessionActionPayload,
        HostSessionActionRequest, HostSessionActionResponse, HostSessionErrorCode,
    },
};
use pharos_replica::{HostRuntimeHello, ReplicaRpcError, ReplicaRpcHeader};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_and_misidentified_peers_cannot_execute_actions() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("caller");
    let (identity, _) = init_node(&directory, "caller").unwrap();
    let server_key = SecretKey::generate();
    let server_id = server_key.public();
    let caller = ReplicaHandle::open(ReplicaHandleConfig {
        data_dir: directory,
        device_id: identity.device_id,
        trust_group_id: identity.trust_group_id,
        membership_epoch: identity.membership_epoch,
        runtime_socket: None,
        relay_disabled: true,
        tcp_bind: Some("127.0.0.1:0".parse().unwrap()),
        host_session_handler: None,
        host_machine_handler: None,
        host_chat_handler: None,
        allowed_peer_endpoint_ids: Some(vec![server_id.to_string()]),
    })
    .await
    .unwrap();
    assert!(
        !caller
            .local_hello()
            .unwrap()
            .capabilities
            .iter()
            .any(|value| value == DURABLE_ACTION_CAPABILITY),
        "no Session service must not advertise Session action durability"
    );
    let caller_id = caller.endpoint_id();
    let server = MeshTcpEndpoint::bind("127.0.0.1:0".parse().unwrap(), server_key, vec![caller_id])
        .await
        .unwrap();
    let mut old = HostRuntimeHello::local("owner");
    old.capabilities = vec![
        "host-session-action-v1".into(),
        pharos_protocol::host_session::CONTROL_CAPABILITY.into(),
    ];
    let advertised = Arc::new(Mutex::new(old.clone()));
    let actions = Arc::new(AtomicUsize::new(0));
    let hellos = Arc::new(AtomicUsize::new(0));
    let downgrade = Arc::new(AtomicBool::new(false));
    let legacy_only = Arc::new(AtomicBool::new(false));
    let (switch_on_hello, receiver_legacy) = (downgrade.clone(), legacy_only.clone());
    let (view, seen_actions, seen_hellos) = (advertised.clone(), actions.clone(), hellos.clone());
    server
        .set_handler(Arc::new(move |request, remote| {
            assert_eq!(remote, caller_id);
            let (view, seen_actions, seen_hellos) =
                (view.clone(), seen_actions.clone(), seen_hellos.clone());
            let (switch_on_hello, receiver_legacy) = (switch_on_hello.clone(), receiver_legacy.clone());
            Box::pin(async move {
                let header = ReplicaRpcHeader::decode(&request.header).unwrap();
                let body = match header.operation {
                    ReplicaRpcOperation::HostRuntimeHello => {
                        seen_hellos.fetch_add(1, Ordering::SeqCst);
                        let response = serde_json::to_vec(&*view.lock().unwrap()).unwrap();
                        // Simulate a downgrade after a successful capability reply.
                        if switch_on_hello.swap(false,Ordering::SeqCst) {
                            receiver_legacy.store(true,Ordering::SeqCst);
                        }
                        response
                    }
                    ReplicaRpcOperation::HostSessionQuery => {
                        let query:pharos_protocol::host_session::HostSessionQueryRequest=serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
                        let mut config=pharos_protocol::session_config::SessionConfigView::unsupported("canonical-session");
                        config.capabilities.stop=true;config.capabilities.revive=true;
                        serde_json::to_vec(&pharos_protocol::host_session::HostSessionQueryResponse::new("owner",query.query_kind,pharos_protocol::host_session::HostSessionQueryData::Config{config})).unwrap()
                    }
                    ReplicaRpcOperation::HostSessionAction => {
                        let action: HostSessionActionRequest =
                            serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
                        if receiver_legacy.load(Ordering::SeqCst) && action.payload_version != 1 {
                            return MeshTransportExchange {
                                header:header.error_for("invalid-request").encode().unwrap(),
                                body:Some(serde_json::to_vec(&pharos_protocol::host_session::HostSessionErrorBody::invalid("legacy owner requires action payloadVersion1; no mutation executed")).unwrap()),
                            };
                        }
                        seen_actions.fetch_add(1, Ordering::SeqCst);
                        serde_json::to_vec(&HostSessionActionResponse::new(
                            action.action_id,
                            action.host_device_id,
                            action.session_id,
                        ))
                        .unwrap()
                    }
                    other => panic!("unexpected fixture operation: {other:?}"),
                };
                MeshTransportExchange {
                    header: header.response_for().encode().unwrap(),
                    body: Some(body),
                }
            })
        }))
        .await;
    let peer = PeerDial {
        endpoint_id: server_id,
        addr: None,
        tcp_address: Some(TcpPeerAddress {
            host: "127.0.0.1".into(),
            port: server.local_addr().port(),
        }),
    };
    let request = HostSessionActionRequest::new(
        "correlation",
        "owner",
        "canonical-session",
        "stable-key",
        HostSessionActionPayload::SendMessage {
            text: "MUST_NOT_REACH_OLD_OWNER".into(),
            request_id: None,
        },
    );
    let legacy = caller
        .peer_host_session_action(peer.clone(), request.clone(), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(
        matches!(
            legacy,
            ReplicaRpcError::HostSession {
                code: HostSessionErrorCode::UnsupportedOperation,
                ..
            }
        ),
        "{legacy}"
    );
    assert_eq!(
        actions.load(Ordering::SeqCst),
        0,
        "generic action support must not receive an unsafe mutation"
    );
    let source = pharos_session::MeshRemoteHostSessionSource::new(
        caller.clone(),
        peer.clone(),
        "owner",
        Duration::from_secs(5),
    );
    use pharos_session::RemoteSessionSource;
    let legacy_config = source.session_config("canonical-session").await.unwrap();
    assert!(legacy_config.readonly);
    assert!(
        !legacy_config.capabilities.stop && !legacy_config.capabilities.revive,
        "older owner must not project unusable mutation controls"
    );
    assert_eq!(actions.load(Ordering::SeqCst), 0);
    let mut modern = old.clone();
    modern.capabilities = vec![ACTION_CAPABILITY.into(), DURABLE_ACTION_CAPABILITY.into()];
    for invalid in [0, 1, 2, 3] {
        let mut wrong = modern.clone();
        match invalid {
            0 => wrong.host_device_id = "another-owner".into(),
            1 => wrong.service = "another-runtime".into(),
            2 => wrong.protocol_version += 1,
            _ => wrong
                .capabilities
                .retain(|value| value != ACTION_CAPABILITY),
        }
        *advertised.lock().unwrap() = wrong;
        assert!(
            caller
                .peer_host_session_action(peer.clone(), request.clone(), Duration::from_secs(5))
                .await
                .is_err()
        );
        assert_eq!(
            actions.load(Ordering::SeqCst),
            0,
            "misidentified/unsupported owner received an action"
        );
    }
    // A hello alone cannot promise the next connection still runs that binary.
    *advertised.lock().unwrap() = modern.clone();
    downgrade.store(true, Ordering::SeqCst);
    let raced = caller
        .peer_host_session_action(peer.clone(), request.clone(), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(
        matches!(
            raced,
            ReplicaRpcError::HostSession {
                code: HostSessionErrorCode::InvalidRequest,
                ..
            }
        ),
        "{raced}"
    );
    assert_eq!(
        actions.load(Ordering::SeqCst),
        0,
        "downgraded receiver executed a durable request as legacy work"
    );
    legacy_only.store(false, Ordering::SeqCst);
    // Positive barrier proves the refusal checks can reach a functioning peer.
    *advertised.lock().unwrap() = modern;
    let response = caller
        .peer_host_session_action(peer, request, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(response.session_id, "canonical-session");
    assert_eq!(hellos.load(Ordering::SeqCst), 8);
    assert_eq!(actions.load(Ordering::SeqCst), 1);
    eprintln!(
        "negotiation proof: 6 refused mutation attempts including downgrade, 8 authenticated hello exchanges, exactly1 positive action; no old-peer mutations"
    );
    caller.shutdown().await.unwrap();
    server.close().await;
}
