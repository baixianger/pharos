//! Real identity, Node and Channel routers with an isolated owner HTTP fixture.
use axum::{Json, Router, http::header, routing::post};
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    identity::build_auth,
};
use pharos_server_http::connection_hub::{ConnectionHub, MemoryConnectionHub};
use pharos_server_http::node_stream::NodeStreamHub;
use pharos_server_http::server_identity::tenant_bridge::{
    BetterAuthSessions, IdentityTenantBridge,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    os::unix::fs::PermissionsExt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
fn private(p: &std::path::Path, s: &str) {
    std::fs::write(p, s).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
}
async fn response_json(response: reqwest::Response, label: &'static str) -> Value {
    assert_eq!(
        response.status(),
        reqwest::StatusCode::OK,
        "{label}: unexpected HTTP status"
    );
    response
        .json()
        .await
        .unwrap_or_else(|_| panic!("{label}: invalid JSON"))
}
fn required_text<'a>(value: &'a Value, key: &str, label: &'static str) -> &'a str {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{label}: missing or invalid field"))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_NODE_WORKER_BINARY pointing at an explicitly built client binary"]
async fn worker_executes_real_hosted_command_once() {
    let bin = std::env::var("PHAROS_NODE_WORKER_BINARY")
        .expect("set PHAROS_NODE_WORKER_BINARY to the explicitly built client");
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "test").unwrap();
    let config = pharos_server_host::HostConfig::new("https://pharos.constpi.com").unwrap();
    let secret = "synthetic-test-secret-32-bytes-long";
    let state = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "alice@example.test",
            name: "Alice",
            password: "SyntheticPassword123!",
            organization_name: "Example",
            organization_slug: "example",
        },
    )
    .await
    .unwrap();
    let h = open_ready(&root).await.unwrap();
    let tenant = state.tenant_id.unwrap();
    let owner = state.owner_id.unwrap();
    let (_, rt) = h
        .tenants
        .resolve(&owner, &TenantId::parse(&tenant).unwrap())
        .await
        .unwrap();
    rt.collaboration().unwrap();
    let auth = build_auth(
        pharos_server_host::auth_config(secret.into(), &config),
        &h.identity,
    )
    .await
    .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: BetterAuthSessions(auth),
        tenants: h.tenants,
    });
    let host_lease = Arc::new(pharos_server::maintenance::HostLease::acquire(&root).unwrap());
    let checked_local = pharos_server::identity::IdentityStore::open(root.join("identity.sqlite"))
        .await
        .unwrap();
    let local_authority = pharos_server::identity::LocalSessionAuthority::new(
        pharos_server_host::auth_config(secret.into(), &config),
        &checked_local,
    )
    .await
    .unwrap();
    let auth_app = pharos_server_host::router(root, web, secret.into(), config)
        .await
        .unwrap();
    let auth_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let auth_base = format!("http://{}", auth_listener.local_addr().unwrap());
    let auth_server =
        tokio::spawn(async move { axum::serve(auth_listener, auth_app).await.unwrap() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let allowed = HashSet::from([base.clone()]);
    let connections = Arc::new(MemoryConnectionHub::new());
    let streams = NodeStreamHub::new();
    let app = pharos_server_http::nodes::nodes_router_with_connections(
        bridge.clone(),
        h.nodes.clone(),
        base.clone(),
        allowed.clone(),
        connections.clone(),
        streams.clone(),
    )
    .merge(
        pharos_server_http::node_stream::node_stream_router_with_connections(
            bridge.clone(),
            h.nodes.clone(),
            streams,
            connections.clone(),
            allowed.clone(),
        ),
    )
    .merge(pharos_server_http::collaboration::collaboration_router(
        bridge,
        h.nodes,
        allowed,
        host_lease,
        local_authority,
    ));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::new();
    let login = http
        .post(format!("{auth_base}/auth/sign-in/email"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"alice@example.test","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200, "login: unexpected HTTP status");
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let prefix = format!("{base}/api/v1/tenants/{tenant}");
    let user = |path: String| {
        http.post(path)
            .header(header::ORIGIN, &base)
            .header(header::COOKIE, &cookie)
    };
    let response = user(format!("{prefix}/channels"))
        .header("idempotency-key", "channel")
        .json(&json!({"name":"Channel"}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("channel: request failed"));
    let channel = response_json(response, "channel").await;
    let channel = required_text(&channel, "id", "channel");
    let response = user(format!("{prefix}/channels/{channel}/threads"))
        .header("idempotency-key", "thread")
        .json(&json!({"title":"Thread"}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("thread: request failed"));
    let thread = response_json(response, "thread").await;
    let thread = required_text(&thread, "id", "thread");
    let task = user(format!("{prefix}/tasks/{thread}"))
        .header("idempotency-key", "task")
        .json(&json!({"objective":"bounded work","reviewPolicy":"required"}))
        .send()
        .await
        .unwrap();
    assert_eq!(task.status(), 200, "task: unexpected HTTP status");
    let response = user(format!("{prefix}/nodes/challenges"))
        .json(&json!({}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("challenge: request failed"));
    let challenge = response_json(response, "challenge").await;
    let key = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: base.clone(),
        tenant: tenant.clone(),
        principal: owner,
        challenge_id: required_text(&challenge, "challengeId", "challenge").into(),
        nonce: required_text(&challenge, "nonce", "challenge").into(),
        expires_at: challenge["expiresAt"]
            .as_i64()
            .expect("challenge: invalid expiration"),
        local_node_id: "fixture-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let response = user(format!("{prefix}/nodes/enrollments"))
        .json(&json!({"proof":proof,"signature":signature}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("enrollment: request failed"));
    let enrolled = response_json(response, "enrollment").await;
    let node = required_text(&enrolled, "nodeId", "enrollment");
    let token = required_text(&enrolled, "credential", "enrollment");
    let sends = Arc::new(AtomicUsize::new(0));
    let barriers = Arc::new(AtomicUsize::new(0));
    let s = sends.clone();
    let b = barriers.clone();
    let owner_app=Router::new().route("/api/v1/sessions/{id}/messages",post(move |headers:axum::http::HeaderMap,Json(body):Json<Value>|{let s=s.clone();let b=b.clone();async move{
        assert_eq!(headers[header::AUTHORIZATION],"Bearer synthetic-owner-token");
        match body["text"].as_str() {
            Some("bounded work") => { s.fetch_add(1,Ordering::SeqCst); },
            Some("reconnect barrier") => { b.fetch_add(1,Ordering::SeqCst); },
            _ => panic!("unexpected owner request"),
        }
        Json(json!({"sessionId":"session-1","status":"completed","assistantText":["bounded answer"]}))
    }}));
    let owner_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
    let owner_server =
        tokio::spawn(async move { axum::serve(owner_listener, owner_app).await.unwrap() });
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let device = tmp.path().join("device");
    let grant = tmp.path().join("grant");
    let owner_token = tmp.path().join("owner-token");
    let journal = tmp.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&owner_token, "synthetic-owner-token");
    private(&device,&json!({"base":format!("{base}/"),"origin":format!("{base}/"),"tenant":tenant,"nodeId":node,"credential":token}).to_string());
    private(&grant,&json!({"base":format!("{base}/"),"origin":format!("{base}/"),"tenant":tenant,"nodeId":node,"grantId":"g","channelId":channel,"sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":owner_token,"allowedOperations":["session.send"],"expiresAt":exp,"revision":1,"enabled":true}).to_string());
    let policy = tmp.path().join("policy");
    private(
        &policy,
        &json!({"roots":[],"enabled":["session.chat"]}).to_string(),
    );
    let published = http.put(format!("{prefix}/nodes/me/grants/g"))
        .header(header::ORIGIN, &base).bearer_auth(token)
        .json(&json!({"channelId":channel,"sessionRef":"opaque","projectRef":null,"allowedOperations":["session.send"],"expiresAt":exp,"revision":1,"enabled":true}))
        .send().await.unwrap();
    assert_eq!(published.status(), 200, "publish grant");
    let start_node = || {
        OwnedChild(
            std::process::Command::new(&bin)
                .args([
                    "node",
                    "connect",
                    "--base-url",
                    &base,
                    "--origin",
                    &base,
                    "--tenant",
                    &tenant,
                    "--device-file",
                ])
                .arg(&device)
                .arg("--policy-file")
                .arg(&policy)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--journal-dir")
                .arg(&journal)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("start Node connect"),
        )
    };
    let mut node_process = start_node();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while !connections.is_online(&tenant, node) {
        assert!(
            node_process.0.try_wait().unwrap().is_none(),
            "Node exited before connecting"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "Node connection timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let dispatch = user(format!("{prefix}/tasks/{thread}/dispatch"))
        .header("idempotency-key", "dispatch")
        .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(dispatch.status(), 200, "dispatch: unexpected HTTP status");
    loop {
        let response = http
            .get(format!("{prefix}/tasks/{thread}"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        let result = response_json(response, "result").await;
        if result["state"] == "awaiting_review" {
            assert_eq!(result["result"], "bounded answer");
            break;
        }
        assert!(
            node_process.0.try_wait().unwrap().is_none(),
            "Node exited before result"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "task result timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(sends.load(Ordering::SeqCst), 1);
    node_process.stop();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while connections.is_online(&tenant, node) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Node disconnect timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let mut reconnected = start_node();
    while !connections.is_online(&tenant, node) {
        assert!(
            reconnected.0.try_wait().unwrap().is_none(),
            "Node exited before reconnecting"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "Node reconnect timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // A second independent task is a processing barrier: its completed result
    // proves the reconnected worker consumed commands before checking replay.
    let response = user(format!("{prefix}/channels/{channel}/threads"))
        .header("idempotency-key", "barrier-thread")
        .json(&json!({"title":"Barrier"}))
        .send()
        .await
        .unwrap();
    let barrier = response_json(response, "barrier thread").await;
    let barrier = required_text(&barrier, "id", "barrier thread");
    let created = user(format!("{prefix}/tasks/{barrier}"))
        .header("idempotency-key", "barrier-task")
        .json(&json!({"objective":"reconnect barrier","reviewPolicy":"required"}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200, "barrier task");
    let dispatched = user(format!("{prefix}/tasks/{barrier}/dispatch"))
        .header("idempotency-key", "barrier-dispatch")
        .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(dispatched.status(), 200, "barrier dispatch");
    loop {
        let response = http
            .get(format!("{prefix}/tasks/{barrier}"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        let result = response_json(response, "barrier result").await;
        if result["state"] == "awaiting_review" {
            break;
        }
        assert!(
            reconnected.0.try_wait().unwrap().is_none(),
            "Node exited before barrier"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "barrier result timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(barriers.load(Ordering::SeqCst), 1);
    assert_eq!(sends.load(Ordering::SeqCst), 1, "original command replayed");
    let response = http
        .get(format!("{prefix}/tasks/{thread}"))
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let result = response_json(response, "result after reconnect").await;
    assert_eq!(result["state"], "awaiting_review");
    assert_eq!(result["result"], "bounded answer");
    reconnected.stop();
    server.abort();
    owner_server.abort();
    auth_server.abort();
}

struct OwnedChild(std::process::Child);
impl OwnedChild {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.stop();
    }
}
