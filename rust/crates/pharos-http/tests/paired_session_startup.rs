//! Exercise ordinary startup with real paired transport and controlled local Sessions.
//! Native bind environment required; no real provider or user profile is used.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, EventBus, FakeSessionService, RealOptions, SessionService, api_router,
    build_real_app_state,
};
use pharos_mesh::{MeshNodeIdentity, MeshPeerRecord};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn prepare(root: &std::path::Path, name: &str) -> (MeshNodeIdentity, String) {
    let mesh = root.join("mesh");
    let (identity, _) = pharos_mesh::init_node(&mesh, name).unwrap();
    let endpoint = pharos_mesh::open_handle(mesh, None, true).await.unwrap();
    let id = endpoint.endpoint_id_string();
    endpoint.shutdown().await.unwrap();
    drop(endpoint);
    (identity, id)
}
fn peer(mesh: &std::path::Path, other: &MeshNodeIdentity, endpoint: &str) {
    pharos_mesh::save_peer(
        mesh,
        &MeshPeerRecord {
            device_id: other.device_id.clone(),
            endpoint_id: endpoint.into(),
            display_name: "controlled paired owner".into(),
            roles: vec!["host".into(), "replica".into()],
            endpoint_addr_json: None,
            tcp_address: None,
        },
    )
    .unwrap();
}
async fn call(state: &AppState, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = api_router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    (status, value)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_startup_routes_to_paired_owner_without_local_fallback() {
    run_startup(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_tcp_startup_routes_to_paired_owner_without_local_fallback() {
    run_startup(true).await;
}
async fn run_startup(use_tcp: bool) {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    let (ia, ea) = prepare(&a, "A").await;
    let (mut ib, eb) = prepare(&b, "B").await;
    // Controlled pre-authorized roster, matching the existing peer bridge tests.
    // End-user signature/file pairing is verified separately.
    ib.trust_group_id = ia.trust_group_id.clone();
    std::fs::write(
        b.join("mesh/node-identity.json"),
        serde_json::to_vec_pretty(&ib).unwrap(),
    )
    .unwrap();
    peer(&a.join("mesh"), &ib, &eb);
    peer(&b.join("mesh"), &ia, &ea);
    let mut sa = build_real_app_state(RealOptions::new(&a)).unwrap();
    let mut sb = build_real_app_state(RealOptions::new(&b)).unwrap();
    let local_a = Arc::new(FakeSessionService::new(EventBus::new(32)));
    let local_b = Arc::new(FakeSessionService::new(EventBus::new(32)));
    let session = local_b
        .create_session(
            serde_json::from_value(
                json!({"workspacePath":b.to_str().unwrap(),"hostId":ib.device_id}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    sa.sessions = local_a.clone();
    sb.sessions = local_b.clone();
    let hb = pharos_http::machine_mesh::start_machine_mesh(&mut sb, &b.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    if use_tcp {
        let actual = hb
            .transport_status()
            .tcp_local_address
            .expect("ordinary startup must bind TCP");
        let mut registered = pharos_mesh::load_peers(&a.join("mesh")).unwrap().remove(0);
        registered.tcp_address = Some(pharos_mesh::TcpPeerAddress {
            host: "127.0.0.1".into(),
            port: actual.port(),
        });
        pharos_mesh::save_peer(&a.join("mesh"), &registered).unwrap();
    }
    let ha = pharos_http::machine_mesh::start_machine_mesh(&mut sa, &a.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    verify_scoped_chat(&sa, &sb, &ib.device_id, &a, &b).await;
    let id = format!("peer:{}:{}", ib.device_id, session.session_id);
    let path = format!("/api/v1/sessions/{id}");
    let (status, summary) = call(&sa, "GET", &path, Value::Null).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "normal startup must route to the paired Session owner: {summary}"
    );
    assert_eq!(summary["sessionId"], id);
    assert_eq!(summary["machineId"], ib.device_id);
    let (status, turn) = call(
        &sa,
        "POST",
        &format!("{path}/messages"),
        json!({"text":"PAIRED_ROUTING_MARKER","requestId":"paired-routing-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{turn}");
    assert_eq!(turn["sessionId"], id);
    assert!(
        turn["assistantText"]
            .to_string()
            .contains("PAIRED_ROUTING_MARKER")
    );
    let (status, history) = call(&sa, "GET", &format!("{path}/history"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(
        local_b
            .list_history(&session.session_id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(local_a.get_session(&session.session_id).await.is_err());
    let before_controls = local_b.list_sessions().await.unwrap();
    let (status, config) = call(&sa, "GET", &format!("{path}/config"), Value::Null).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "typed remote configuration must be routed: {config}"
    );
    assert_eq!(config["sessionId"], id);
    assert_eq!(config["readonly"], true);
    assert_eq!(config["capabilities"]["revive"], true);
    assert_eq!(config["capabilities"]["attachments"], false);
    for (action, expected) in [("stop", "stopped"), ("revive", "idle")] {
        let (status, result) = call(&sa, "POST", &format!("{path}/{action}"), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["sessionId"], id);
        assert_eq!(result["status"], expected);
    }
    let after_controls = local_b.list_sessions().await.unwrap();
    assert_eq!(
        before_controls
            .iter()
            .map(|s| &s.session_id)
            .collect::<Vec<_>>(),
        after_controls
            .iter()
            .map(|s| &s.session_id)
            .collect::<Vec<_>>(),
        "revive cannot create a replacement Session"
    );
    assert_eq!(
        local_b
            .get_session(&session.session_id)
            .await
            .unwrap()
            .status,
        pharos_api::SessionActivityStatus::Idle
    );
    assert!(local_a.get_session(&session.session_id).await.is_err());
    let (status, _) = call(
        &sa,
        "GET",
        "/api/v1/sessions/peer:unknown-owner:fake-session-1",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let caller_route = ha.transport_status();
    eprintln!(
        "transport proof: caller={}, owner={}",
        serde_json::to_string(&caller_route).unwrap(),
        serde_json::to_string(&hb.transport_status()).unwrap()
    );
    if use_tcp {
        assert!(caller_route.tcp_outbound_attempts >= 7, "{caller_route:?}");
        assert_eq!(
            caller_route.iroh_outbound_attempts, 0,
            "TCP must use the independent socket path"
        );
        assert!(
            caller_route.tcp_outbound_completions >= 7,
            "{caller_route:?}"
        );
        // Machine observations can start another concurrent read. Attempts
        // include in-flight requests and cannot equal the owner's receive count.
        assert!(
            hb.transport_status().tcp_authenticated_requests
                >= caller_route.tcp_outbound_completions
        );
    } else {
        assert!(caller_route.iroh_outbound_attempts >= 7);
        assert_eq!(caller_route.tcp_outbound_attempts, 0);
        assert_eq!(hb.transport_status().tcp_authenticated_requests, 0);
    }
    hb.shutdown().await.unwrap();
    let (status, error) = call(&sa, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{error}");
    assert_eq!(error["error"]["code"], "backendUnreachable");
    assert!(local_a.get_session(&session.session_id).await.is_err());
    if use_tcp {
        assert_eq!(
            ha.transport_status().iroh_outbound_attempts,
            0,
            "offline TCP must not replay through Iroh"
        );
    }
    ha.shutdown().await.unwrap();
    // New backend compositions reopen the same profile/endpoint identity. The
    // controlled provider retains its canonical Session; receipts must survive
    // both caller and owner transport restarts instead of relying on memory.
    let mut restarted_b = build_real_app_state(RealOptions::new(&b)).unwrap();
    restarted_b.sessions = local_b.clone();
    let new_b = pharos_http::machine_mesh::start_machine_mesh(&mut restarted_b, &b.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(new_b.endpoint_id_string(), eb);
    if use_tcp {
        let mut registered = pharos_mesh::load_peers(&a.join("mesh")).unwrap().remove(0);
        registered.tcp_address = Some(pharos_mesh::TcpPeerAddress {
            host: "127.0.0.1".into(),
            port: new_b.transport_status().tcp_local_address.unwrap().port(),
        });
        pharos_mesh::save_peer(&a.join("mesh"), &registered).unwrap();
    }
    let mut restarted_a = build_real_app_state(RealOptions::new(&a)).unwrap();
    restarted_a.sessions = local_a.clone();
    let new_a = pharos_http::machine_mesh::start_machine_mesh(&mut restarted_a, &a.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(new_a.endpoint_id_string(), ea);
    let (status, replay) = call(
        &restarted_a,
        "POST",
        &format!("{path}/messages"),
        json!({"text":"PAIRED_ROUTING_MARKER","requestId":"paired-routing-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(
        replay, turn,
        "restart must return the original effect, not a replacement turn"
    );
    assert_eq!(
        local_b
            .list_history(&session.session_id)
            .await
            .unwrap()
            .len(),
        1,
        "restart replay executed the provider twice"
    );
    assert!(local_a.get_session(&session.session_id).await.is_err());
    eprintln!(
        "durable restart replay proof: original turn preserved; owner history length=1; canonical endpoint identities unchanged"
    );
    new_a.shutdown().await.unwrap();
    new_b.shutdown().await.unwrap();
    if let Some(directory) = std::env::var_os("PHAROS_NATIVE_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let snapshot = directory.join("owner-action-receipts.sqlite3");
        let database = rusqlite::Connection::open(b.join("mesh/action-receipts.sqlite3")).unwrap();
        database
            .execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])
            .unwrap();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            options.mode(0o600);
            std::fs::set_permissions(&snapshot, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let observation = json!({"original":turn,"replay":replay,
            "ownerHistory":local_b.list_history(&session.session_id).await.unwrap(),
            "ownerSessionId":session.session_id,"ownerDeviceId":ib.device_id,
            "callerEndpointId":ea,"ownerEndpointId":eb,"transport":if use_tcp {"tcp"} else {"iroh"}});
        use std::io::Write;
        options
            .open(directory.join("http-replay.json"))
            .unwrap()
            .write_all(&serde_json::to_vec_pretty(&observation).unwrap())
            .unwrap();
    }
}

async fn member_call(
    state: &AppState,
    method: &str,
    path: &str,
    body: Value,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("x-pharos-member-token", token);
    }
    let response = api_router(state.clone())
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("non-JSON response: {status} at {path}"));
    (status, value)
}
async fn verify_scoped_chat(
    caller: &AppState,
    owner: &AppState,
    owner_id: &str,
    caller_dir: &std::path::Path,
    owner_dir: &std::path::Path,
) {
    use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity};
    let store = owner.chat_store.as_ref().unwrap();
    let channel = store
        .create_channel("origin room", &[], &["reader".into()], "remote-chat")
        .unwrap();
    let parent = ConversationRef::channel(&channel.channel_id);
    let thread = store
        .create_thread(
            &channel.channel_id,
            "origin child",
            None,
            &[],
            "remote-child",
        )
        .unwrap();
    let child = ConversationRef::thread(&channel.channel_id, &thread.thread_id);
    let sibling = store
        .create_thread(&channel.channel_id, "sibling", None, &[], "sibling")
        .unwrap();
    let sibling = ConversationRef::thread(&channel.channel_id, &sibling.thread_id);
    for (scope, text) in [
        (&parent, "MAIN_PRIVATE"),
        (&child, "CHILD_PRIVATE"),
        (&sibling, "SIBLING_PRIVATE"),
    ] {
        store
            .send_message(
                scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: text.into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
    }
    let parent_token = store.issue_chat_member_token(&parent, "reader").unwrap();
    let read = store
        .issue_child_read_capability(&child, "reader", Some(&parent_token))
        .unwrap();
    let sibling_token = store
        .issue_child_read_capability(&sibling, "reader", Some(&parent_token))
        .unwrap();
    let base = format!(
        "/api/v1/peer-chat/{owner_id}/channels/{}",
        channel.channel_id
    );
    let child_path = format!("{base}/threads/{}", thread.thread_id);
    for token in [
        None,
        Some(parent_token.as_str()),
        Some(sibling_token.as_str()),
        Some("forged"),
    ] {
        let (status, data) = member_call(
            caller,
            "GET",
            &format!("{child_path}/context"),
            Value::Null,
            token,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{data}");
        assert!(!data.to_string().contains("CHILD_PRIVATE"));
    }
    let (status, data) = member_call(
        caller,
        "GET",
        &format!("{child_path}/context?limit=1&offset=0"),
        Value::Null,
        Some(&read),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{data}");
    let content = data.to_string();
    assert!(content.contains("CHILD_PRIVATE"));
    assert!(!content.contains("MAIN_PRIVATE") && !content.contains("SIBLING_PRIVATE"));
    let body = json!({"asMember":"reader","text":"REMOTE_REPLY","idempotencyKey":"remote-stable"});
    let (status, _) = member_call(
        caller,
        "POST",
        &format!("{child_path}/reply"),
        body.clone(),
        Some(&read),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    store
        .enroll_chat_member(&child, "reader", "Reader", None)
        .unwrap();
    let write = store.issue_chat_member_token(&child, "reader").unwrap();
    let (status, first) = member_call(
        caller,
        "POST",
        &format!("{child_path}/reply"),
        body.clone(),
        Some(&write),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, second) = member_call(
        caller,
        "POST",
        &format!("{child_path}/reply"),
        body.clone(),
        Some(&write),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["id"], second["id"]);
    let mut changed = body;
    changed["text"] = json!("CHANGED");
    assert_eq!(
        member_call(
            caller,
            "POST",
            &format!("{child_path}/reply"),
            changed,
            Some(&write)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(store.list_messages(&child, None, None).unwrap().len(), 2);
    assert_eq!(store.list_messages(&parent, None, None).unwrap().len(), 1);
    assert_eq!(store.list_messages(&sibling, None, None).unwrap().len(), 1);
    assert!(
        caller
            .chat_store
            .as_ref()
            .unwrap()
            .list_channels()
            .unwrap()
            .is_empty(),
        "relay must never write a local Chat clone"
    );
    if let Some(directory) = std::env::var_os("PHAROS_NATIVE_EVIDENCE_DIR") {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        for (source, name) in [
            (owner_dir, "owner-chat.sqlite3"),
            (caller_dir, "caller-chat.sqlite3"),
        ] {
            let path = directory.join(name);
            let database = rusqlite::Connection::open(source.join("mesh/replica.sqlite3")).unwrap();
            database
                .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
                .unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .unwrap();
        }
        let observation = json!({"owner":owner_id,"parent":parent,"child":child,"sibling":sibling,"context":data,"first":first,"replay":second});
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join("chat-http-proof.json"))
            .unwrap()
            .write_all(&serde_json::to_vec_pretty(&observation).unwrap())
            .unwrap();
    }
    store.revoke_chat_member_tokens(&child, "reader").unwrap();
    assert_eq!(
        member_call(caller, "GET", &child_path, Value::Null, Some(&write))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    eprintln!(
        "paired Chat proof: exact-child reads, parent/sibling/forged rejection, read-only reply refusal, stable replay, changed-body conflict, owner-only storage, revoked refusal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_tcp_startup_wakes_paired_session_and_routes_scoped_reply() {
    run_chat_wake(true, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_iroh_startup_wakes_paired_session_and_routes_scoped_reply() {
    run_chat_wake(false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn known_iroh_endpoints_wake_paired_session_and_route_scoped_reply() {
    run_chat_wake(false, true).await;
}
async fn run_chat_wake(tcp: bool, explicit_endpoint_hints: bool) {
    use pharos_chat::{
        ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity, WakeDeliveryState,
    };
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("origin");
    let b = root.path().join("session-owner");
    let (ia, ea) = prepare(&a, "Chat origin").await;
    let (mut ib, eb) = prepare(&b, "Session owner").await;
    ib.trust_group_id = ia.trust_group_id.clone();
    std::fs::write(
        b.join("mesh/node-identity.json"),
        serde_json::to_vec_pretty(&ib).unwrap(),
    )
    .unwrap();
    peer(&a.join("mesh"), &ib, &eb);
    peer(&b.join("mesh"), &ia, &ea);
    if tcp {
        let la = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let lb = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let pa = la.local_addr().unwrap().port();
        let pb = lb.local_addr().unwrap().port();
        drop((la, lb));
        for (dir, listen, other) in [(&a, pa, pb), (&b, pb, pa)] {
            std::fs::write(
                dir.join("mesh/tcp-listen.json"),
                json!({"listen":format!("127.0.0.1:{listen}")}).to_string(),
            )
            .unwrap();
            let mut registered = pharos_mesh::load_peers(&dir.join("mesh"))
                .unwrap()
                .remove(0);
            registered.tcp_address = Some(pharos_mesh::TcpPeerAddress {
                host: "127.0.0.1".into(),
                port: other,
            });
            pharos_mesh::save_peer(&dir.join("mesh"), &registered).unwrap();
        }
    }
    let mut source = build_real_app_state(RealOptions::new(&a)).unwrap();
    let mut owner = build_real_app_state(RealOptions::new(&b)).unwrap();
    let provider = Arc::new(FakeSessionService::new(EventBus::new(16)));
    let session = provider
        .create_session(
            serde_json::from_value(json!({"workspacePath":b,"hostId":ib.device_id})).unwrap(),
        )
        .await
        .unwrap();
    owner.sessions = provider.clone();
    let ha = pharos_http::machine_mesh::start_machine_mesh(&mut source, &a.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    let hb = pharos_http::machine_mesh::start_machine_mesh(&mut owner, &b.join("mesh"))
        .await
        .unwrap()
        .unwrap();
    if explicit_endpoint_hints {
        // Separate known-route fixture: authenticate both current EndpointAddr
        // hints through the public Core hello operation. Do not silently repair
        // the original bare-ID discovery case or claim WAN discovery from this.
        for (caller, target) in [(&ha, &hb), (&hb, &ha)] {
            let hello = caller
                .peer_host_runtime_hello(
                    pharos_mesh::PeerDial {
                        endpoint_id: target.endpoint_id(),
                        addr: Some(target.endpoint_addr()),
                        tcp_address: None,
                    },
                    std::time::Duration::from_secs(10),
                )
                .await
                .unwrap();
            assert_eq!(hello.host_device_id, target.device_id());
        }
    }
    let store = source.chat_store.as_ref().unwrap();
    let c = store
        .create_channel("Source channel", &[], &["agent".into()], "wake-c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "A", None, &[], "wake-a")
        .unwrap();
    let sibling = store
        .create_thread(&c.channel_id, "B", None, &[], "wake-b")
        .unwrap();
    let parent = ConversationRef::channel(&c.channel_id);
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let sibling = ConversationRef::thread(&c.channel_id, &sibling.thread_id);
    let human = SenderIdentity {
        member_id: "human".into(),
        nick: "Human".into(),
    };
    for (destination, text) in [
        (&parent, "MAIN_HISTORY_PRIVATE"),
        (&scope, "A_HISTORY_ON_DEMAND"),
        (&sibling, "B_HISTORY_PRIVATE"),
    ] {
        store
            .send_message(
                destination,
                &human,
                SendChatMessageRequest {
                    text: text.into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
    }
    let remote_session =
        pharos_session::remote::remote_session_id(&ib.device_id, &session.session_id);
    let (status, joined) = call(
        &source,
        "POST",
        &format!(
            "/api/v1/channels/{}/threads/{}/members/agent/join",
            c.channel_id, t.thread_id
        ),
        json!({"sessionId":remote_session,"nick":"Agent"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{joined}");
    assert_eq!(joined["binding"]["hostId"], ib.device_id);
    assert_eq!(joined["binding"]["sessionId"], remote_session);
    assert_eq!(joined["deliveryStatus"], "remote_capability_unverified");
    assert_eq!(joined["canReceiveDirectPush"], false);
    let sent = store
        .send_chat_with_deliveries(
            &scope,
            &human,
            SendChatMessageRequest {
                text: "REMOTE_WAKE_TRIGGER".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: Some("stable-source-trigger".into()),
            },
            6,
        )
        .unwrap();
    let delivery = sent.deliveries.first().unwrap();
    provider.stop_session(&session.session_id).await.unwrap();
    let result =
        pharos_http::services::thread_delivery::deliver_single_wake(&source, delivery, false)
            .await
            .unwrap();
    assert_eq!(result.state, WakeDeliveryState::Stored, "{result:?}");
    let history = provider.list_history(&session.session_id).await.unwrap();
    assert_eq!(history.len(), 1);
    let text = serde_json::to_string(&history).unwrap();
    assert!(
        text.contains("REMOTE_WAKE_TRIGGER")
            && text.contains("--origin-machine")
            && text.contains(&ia.device_id)
    );
    assert!(
        !text.contains("A_HISTORY_ON_DEMAND")
            && !text.contains("MAIN_HISTORY_PRIVATE")
            && !text.contains("B_HISTORY_PRIVATE"),
        "only the triggering message is delivered"
    );
    let files: Vec<_> = std::fs::read_dir(b.join("member-tokens/remote-chat"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let token = std::fs::read_to_string(&files[0]).unwrap();
    let token = token.trim();
    assert!(!text.contains(token));
    // Exercise replay after the provider is idle; busy-state deferral would
    // otherwise make this duplicate check incapable of detecting a replay bug.
    provider.revive_session(&session.session_id).await.unwrap();
    assert!(
        pharos_http::services::thread_delivery::deliver_single_wake(&source, delivery, false)
            .await
            .is_none()
    );
    assert_eq!(
        provider
            .list_history(&session.session_id)
            .await
            .unwrap()
            .len(),
        1
    );
    let path = format!(
        "/api/v1/peer-chat/{}/channels/{}/threads/{}",
        ia.device_id, c.channel_id, t.thread_id
    );
    let (status, context) = member_call(
        &owner,
        "GET",
        &format!("{path}/context"),
        Value::Null,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert!(
        context.to_string().contains("A_HISTORY_ON_DEMAND")
            && !context.to_string().contains("B_HISTORY_PRIVATE")
            && !context.to_string().contains("MAIN_HISTORY_PRIVATE")
    );
    let wrong = format!(
        "/api/v1/peer-chat/{}/channels/{}/threads/{}",
        ia.device_id,
        c.channel_id,
        sibling.id()
    );
    assert_eq!(
        member_call(&owner, "GET", &wrong, Value::Null, Some(token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let body = json!({"asMember":"agent","text":"REMOTE_WORKER_REPLY","messageId":sent.message.id});
    let (status, reply) = member_call(
        &owner,
        "POST",
        &format!("{path}/reply"),
        body.clone(),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let (status, replay) =
        member_call(&owner, "POST", &format!("{path}/reply"), body, Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["id"], replay["id"]);
    assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 3);
    assert_eq!(store.list_messages(&parent, None, None).unwrap().len(), 1);
    assert_eq!(store.list_messages(&sibling, None, None).unwrap().len(), 1);
    assert!(
        owner
            .chat_store
            .as_ref()
            .unwrap()
            .get_channel(&c.channel_id)
            .is_err()
    );
    assert_eq!(
        store
            .chat_deliveries(&scope, Some(&sent.message.id))
            .unwrap()[0]
            .state,
        WakeDeliveryState::Consumed
    );
    let routes = [ha.transport_status(), hb.transport_status()];
    for route in &routes {
        if tcp {
            assert!(route.tcp_outbound_completions > 0);
            assert_eq!(route.iroh_outbound_attempts, 0);
        } else {
            assert!(route.iroh_outbound_attempts > 0);
            assert_eq!(route.tcp_outbound_attempts, 0);
        }
    }
    if let Some(directory) = std::env::var_os("PHAROS_NATIVE_EVIDENCE_DIR") {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let dir = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&dir).unwrap();
        for (profile, name) in [
            (&a, "wake-origin-chat.sqlite3"),
            (&b, "wake-owner-chat.sqlite3"),
        ] {
            let path = dir.join(name);
            rusqlite::Connection::open(profile.join("mesh/replica.sqlite3"))
                .unwrap()
                .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
                .unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let proof = json!({"sourceOwner":ia.device_id,"sessionOwner":ib.device_id,"sessionId":session.session_id,"explicitEndpointHints":explicit_endpoint_hints,"conversation":scope,"sibling":sibling,"context":context,"reply":reply,"replay":replay,"fakeProviderHistory":history,"routes":routes});
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join("wake-http-proof.json"))
            .unwrap()
            .write_all(&serde_json::to_vec_pretty(&proof).unwrap())
            .unwrap();
    }
    ha.shutdown().await.unwrap();
    hb.shutdown().await.unwrap();
}
