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
