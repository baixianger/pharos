//! Target-11 only: real serve-mode child Server and CLI, isolated SQLite and owner HTTP.
use axum::{Json, Router, http::header, routing::post};
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::bootstrap::{BootstrapOwner, initialize_new};
use serde_json::{Value, json};
use std::{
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
#[ignore = "requires explicitly built PHAROS_WS_COMMAND_CLIENT_BINARY and PHAROS_WS_COMMAND_SERVER_BINARY"]
async fn websocket_commands_on_throwaway_serve_host() {
    let bin = std::env::var("PHAROS_WS_COMMAND_CLIENT_BINARY").expect("client binary required");
    let host_bin =
        std::env::var("PHAROS_WS_COMMAND_SERVER_BINARY").expect("server binary required");
    let parent = std::env::var("PHAROS_WS_COMMAND_EVIDENCE_PARENT")
        .expect("private evidence parent required");
    let tmp = tempfile::Builder::new()
        .prefix("serve-")
        .tempdir_in(parent)
        .unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let tmp = EvidenceDir(tmp.keep());
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "test").unwrap();
    let config = pharos_server_host::HostConfig::new("https://node.example.test").unwrap();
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
    let tenant = state.tenant_id.unwrap();
    let owner = state.owner_id.unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = port.local_addr().unwrap();
    assert!(![52256, 18790, 8787, 18791].contains(&addr.port()));
    drop(port);
    let base = format!("http://{addr}");
    let auth_base = base.clone();
    let secret_file = tmp.path().join("server-secret");
    private(&secret_file, secret);
    let host_log = std::fs::File::create(tmp.path().join("host.log")).unwrap();
    let mut server = OwnedChild(
        std::process::Command::new(&host_bin)
            .args(["serve"])
            .arg(&root)
            .arg(&web)
            .arg(&secret_file)
            .arg(addr.to_string())
            .env("PHAROS_PUBLIC_ORIGIN", "https://node.example.test")
            .env_remove("PHAROS_NATIVE_HUMAN_ENABLED")
            .env_remove("PHAROS_NATIVE_HUMAN_EPHEMERAL_ENABLED")
            .env_remove("PHAROS_HOST_POSTGRES_URL_FILE")
            .stdout(host_log.try_clone().unwrap())
            .stderr(host_log)
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if reqwest::Client::new()
            .get(&base)
            .header(header::HOST, "node.example.test")
            .send()
            .await
            .is_ok()
        {
            break;
        }
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "throwaway Server exited"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "throwaway Server readiness timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let http = reqwest::Client::new();
    let login = http
        .post(format!("{auth_base}/auth/sign-in/email"))
        .header(header::HOST, "node.example.test")
        .header(header::ORIGIN, "https://node.example.test")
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
    assert_eq!(
        http.get(&base).send().await.unwrap().status(),
        400,
        "wrong Host must fail"
    );
    let prefix = format!("{base}/api/v1/tenants/{tenant}");
    let user = |path: String| {
        http.post(path)
            .header(header::HOST, "node.example.test")
            .header(header::ORIGIN, "https://node.example.test")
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
        server_origin: "https://node.example.test".into(),
        tenant: tenant.clone(),
        principal: owner.clone(),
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
    let other_org = response_json(
        user(format!("{base}/auth/organization/create"))
            .json(&json!({"name":"Other","slug":"other"}))
            .send()
            .await
            .unwrap(),
        "other org",
    )
    .await;
    let opened = pharos_server::bootstrap::open_ready(&root).await.unwrap();
    let other_tenant = opened
        .tenants
        .provision(required_text(&other_org, "id", "other org"))
        .unwrap();
    let isolated = http
        .get(format!(
            "{base}/api/v1/tenants/{}/nodes/me/stream",
            other_tenant.as_str()
        ))
        .header(header::HOST, "node.example.test")
        .header(header::ORIGIN, "https://node.example.test")
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        isolated.status(),
        403,
        "cross-tenant credential must not open a stream"
    );
    drop(opened);
    // A real owner HTTP boundary with a bounded cancellable in-flight turn.
    let sends = Arc::new(AtomicUsize::new(0));
    let interrupts = Arc::new(AtomicUsize::new(0));
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (send_count, send_stopped) = (sends.clone(), stopped.clone());
    let (stop_count, stop_stopped) = (interrupts.clone(), stopped.clone());
    let owner_app=Router::new()
        .route("/api/v1/sessions/{id}/messages",post(move |Json(_body):Json<Value>| {let count=send_count.clone();let stopped=send_stopped.clone();async move {
            count.fetch_add(1,Ordering::SeqCst);
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(25);
            while !stopped.load(Ordering::Acquire) && std::time::Instant::now()<deadline {tokio::time::sleep(std::time::Duration::from_millis(20)).await;}
            assert!(stopped.load(Ordering::Acquire),"owner turn was not interrupted");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Json(json!({"sessionId":"session-1","turnId":"turn-1","status":"cancelled","assistantText":[]}))
        }}))
        .route("/api/v1/sessions/{id}/interrupt-request",post(move |Json(body):Json<Value>| {let count=stop_count.clone();let stopped=stop_stopped.clone();async move {
            count.fetch_add(1,Ordering::SeqCst);stopped.store(true,Ordering::Release);
            Json(json!({"sessionId":"session-1","operationId":body["interruptOperationId"],"requestId":body["requestId"],"state":"dispatched","turnId":"turn-1","terminalStatus":null}))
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
    private(&device,&json!({"base":format!("{base}/"),"origin":"https://node.example.test/","tenant":tenant,"nodeId":node,"credential":token}).to_string());
    private(&grant,&json!({"base":format!("{base}/"),"origin":"https://node.example.test/","tenant":tenant,"nodeId":node,"grantId":"g","channelId":channel,"sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":owner_token,"allowedOperations":["session.send","session.cancel"],"expiresAt":exp,"revision":1,"enabled":true}).to_string());
    let policy = tmp.path().join("policy");
    private(
        &policy,
        &json!({"roots":[],"enabled":["session.chat"]}).to_string(),
    );
    let node_url = format!("{prefix}/nodes/me");
    let published=http.put(format!("{node_url}/grants/g"))
        .header(header::HOST,"node.example.test").header(header::ORIGIN,"https://node.example.test")
        .bearer_auth(token).json(&json!({"channelId":channel,"sessionRef":"opaque","projectRef":null,"allowedOperations":["session.send"],"expiresAt":exp,"revision":1,"enabled":true})).send().await.unwrap();
    assert_eq!(published.status(), 200, "publish grant");
    // Offline enqueue must persist before any Node connection.
    let response = user(format!("{prefix}/tasks/{thread}/dispatch"))
        .header("idempotency-key", "dispatch")
        .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
        .send()
        .await
        .unwrap();
    let dispatched = response_json(response, "dispatch").await;
    let op = required_text(&dispatched, "operationId", "dispatch").to_owned();
    let task_get = || {
        http.get(format!("{prefix}/tasks/{thread}"))
            .header(header::HOST, "node.example.test")
            .header(header::COOKIE, &cookie)
    };
    assert_eq!(
        response_json(task_get().send().await.unwrap(), "offline").await["state"],
        "queued"
    );
    let start_node = || {
        let log = std::fs::File::create(tmp.path().join(
            format!("node-{}.log",SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()),
        ))
        .unwrap();
        OwnedChild(
            std::process::Command::new(&bin)
                .args([
                    "node",
                    "connect",
                    "--base-url",
                    &base,
                    "--origin",
                    "https://node.example.test",
                    "--tenant",
                    &tenant,
                    "--device-file",
                ])
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--policy-file")
                .arg(&policy)
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap(),
        )
    };
    let mut node_process = start_node();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sends.load(Ordering::SeqCst) == 0 {
        assert!(
            node_process.0.try_wait().unwrap().is_none(),
            "Node exited before dispatch"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "stream dispatch timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let running = response_json(task_get().send().await.unwrap(), "running").await;
    assert_eq!(running["state"], "running");
    assert_eq!(
        user(format!("{prefix}/tasks/{thread}/cancel"))
            .json(&json!({"expectedRevision":running["revision"]}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    loop {
        let task = response_json(task_get().send().await.unwrap(), "cancel result").await;
        if task["state"] == "cancelled" {
            assert_eq!(task["revision"], 5);
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "stream cancel timeout"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    node_process.stop();
    let mut reconnected = start_node();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(
        reconnected.0.try_wait().unwrap().is_none(),
        "reconnected Node exited"
    );
    assert_eq!(sends.load(Ordering::SeqCst), 1);
    assert_eq!(interrupts.load(Ordering::SeqCst), 1);
    let db = rusqlite::Connection::open(
        root.join("catalog/tenants")
            .join(&tenant)
            .join("collaboration.sqlite3"),
    )
    .unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM hosted_attempts WHERE operation_id=?1 AND state='cancelled'",
            [&op],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        response_json(task_get().send().await.unwrap(), "after reconnect").await["revision"],
        5
    );
    reconnected.stop();
    server.stop();
    owner_server.abort();
    let _ = owner_server.await;
    std::fs::write(tmp.path().join("verified.txt"),"offline queued; stream send; stream cancel; one terminal ledger transition; reconnect no replay; cross-tenant stream forbidden; wrong Host 400; child Server and Nodes stopped\n").unwrap();
}

struct OwnedChild(std::process::Child);
impl OwnedChild {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
            let _ = self.0.wait().unwrap();
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.stop();
    }
}

struct EvidenceDir(std::path::PathBuf);
impl EvidenceDir {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
