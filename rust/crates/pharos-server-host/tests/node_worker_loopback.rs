//! Real identity, Node and Channel routers with an isolated owner HTTP fixture.
use axum::{Json, Router, http::header, routing::post};
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    identity::build_auth,
};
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
    assert_eq!(response.status(), reqwest::StatusCode::OK, "{label}: unexpected HTTP status");
    response.json().await.unwrap_or_else(|_| panic!("{label}: invalid JSON"))
}
fn required_text<'a>(value: &'a Value, key: &str, label: &'static str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_else(|| panic!("{label}: missing or invalid field"))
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
    let host_lease=Arc::new(pharos_server::maintenance::HostLease::acquire(&root).unwrap());
    let checked_local=pharos_server::identity::IdentityStore::open(root.join("identity.sqlite")).await.unwrap();
    let local_authority=pharos_server::identity::LocalSessionAuthority::new(pharos_server_host::auth_config(secret.into(), &config),&checked_local).await.unwrap();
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
    let app = pharos_server_http::nodes::nodes_router(
        bridge.clone(),
        h.nodes.clone(),
        base.clone(),
        allowed.clone(),
    )
    .merge(pharos_server_http::collaboration::collaboration_router(
        bridge, h.nodes, allowed, host_lease, local_authority,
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
        expires_at: challenge["expiresAt"].as_i64().expect("challenge: invalid expiration"),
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
    let s = sends.clone();
    let owner_app=Router::new().route("/api/v1/sessions/{id}/messages",post(move |headers:axum::http::HeaderMap,Json(body):Json<Value>|{let s=s.clone();async move{assert_eq!(headers[header::AUTHORIZATION],"Bearer synthetic-owner-token");assert_eq!(body["text"],"bounded work");s.fetch_add(1,Ordering::SeqCst);Json(json!({"sessionId":"session-1","status":"completed","assistantText":["bounded answer"]}))}}));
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
    // First worker publishes the grant and observes an empty queue.
    let run = || {
        let bin = bin.clone();
        let device = device.clone();
        let grant = grant.clone();
        let journal = journal.clone();
        tokio::task::spawn_blocking(move || {
            std::process::Command::new(bin)
                .arg("node-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .output()
                .unwrap()
        })
    };
    let first = run().await.unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let dispatch = user(format!("{prefix}/tasks/{thread}/dispatch"))
        .header("idempotency-key", "dispatch")
        .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(dispatch.status(), 200, "dispatch: unexpected HTTP status");
    let second = run().await.unwrap();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let third = run().await.unwrap();
    assert!(third.status.success());
    assert_eq!(sends.load(Ordering::SeqCst), 1);
    let response = http
        .get(format!("{prefix}/tasks/{thread}"))
        .header(header::COOKIE, cookie)
        .send()
        .await
        .unwrap_or_else(|_| panic!("result: request failed"));
    let result = response_json(response, "result").await;
    assert_eq!(result["state"], "awaiting_review");
    assert_eq!(result["result"], "bounded answer");
    server.abort();
    owner_server.abort();
    auth_server.abort();
}
