//! Synthetic loopback HTTP evidence for the Server OpenAPI contract.
//! PHAROS_SCHEMA_EVIDENCE may name a project-local JSON output file; no credentials
//! or invitation tokens are written. A later validator checks these real responses.
#[path = "support/node_commands_ws.rs"]
mod node_commands_ws;
use axum::http::header;
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_protocol::node_stream::CommandAction;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
};
use serde_json::{Value, json};

async fn capture(
    out: &mut Vec<Value>,
    operation: &str,
    request: Option<Value>,
    response: reqwest::Response,
) -> Value {
    let status = response.status().as_u16();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut body: Value = response.json().await.expect("expected JSON response");
    let original = body.clone();
    // Accept links embed one-time credentials; preserve only their type.
    if body.get("acceptLink").is_some() {
        body["acceptLink"] = json!("redacted");
    }
    out.push(json!({"operationId":operation,"status":status,"cacheControl":cache,"request":request,"response":body}));
    original
}

#[tokio::test]
async fn capture_server_contract_http() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = temp.path().join("root");
    let web = temp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "test").unwrap();
    let config = pharos_server_host::HostConfig::new("https://pharos.constpi.com").unwrap();
    let secret = "synthetic-test-secret-32-bytes-long";
    let status = initialize_new(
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
    let tenant = status.tenant_id.unwrap();
    let owner = status.owner_id.unwrap();
    let h = open_ready(&root).await.unwrap();
    let (_, runtime) = h
        .tenants
        .resolve(&owner, &TenantId::parse(&tenant).unwrap())
        .await
        .unwrap();
    runtime.collaboration().unwrap();
    drop(h);
    let app = pharos_server_host::router(root, web, secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = reqwest::Client::new();
    let login = c
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"alice@example.test","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let prefix = format!("{base}/api/v1/tenants/{tenant}");
    let mut out = Vec::new();
    let get = |url: String| {
        c.get(url)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &cookie)
    };
    let post = |url: String| {
        c.post(url)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .header(header::COOKIE, &cookie)
    };
    let invite = json!({"email":"bob@example.test","role":"member"});
    let r = post(format!("{prefix}/invitations"))
        .json(&invite)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let created_invite = capture(&mut out, "createServerInvitation", Some(invite), r).await;
    let token = created_invite["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let r = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token,"name":"Bob","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    capture(
        &mut out,
        "acceptServerInvitation",
        Some(json!({"token":"redacted","name":"Bob","password":"redacted"})),
        r,
    )
    .await;
    let bad = json!({"email":"other@example.test","role":"owner"});
    let r = post(format!("{prefix}/invitations"))
        .json(&bad)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    capture(&mut out, "createServerInvitation", Some(bad), r).await;
    let r = get(format!("{prefix}/invitations")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "listServerInvitations", None, r).await;
    let r = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":"bad"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    capture(
        &mut out,
        "acceptServerInvitation",
        Some(json!({"token":"bad"})),
        r,
    )
    .await;
    let channel_request = json!({"name":"Contract","extra":"ignored"});
    let r = post(format!("{prefix}/channels"))
        .header("idempotency-key", "contract-channel")
        .json(&channel_request)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let channel = capture(&mut out, "createHostedChannel", Some(channel_request), r).await;
    let channel = channel["id"].as_str().unwrap();
    let r = get(format!("{prefix}/channels")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "listHostedChannels", None, r).await;
    let thread_request = json!({"title":"Contract thread"});
    let r = post(format!("{prefix}/channels/{channel}/threads"))
        .header("idempotency-key", "contract-thread")
        .json(&thread_request)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let thread = capture(&mut out, "createHostedThread", Some(thread_request), r).await;
    let thread = thread["id"].as_str().unwrap();
    let task_request = json!({"objective":"Investigate","reviewPolicy":"required"});
    let r = post(format!("{prefix}/tasks/{thread}"))
        .header("idempotency-key", "contract-task")
        .json(&task_request)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "createHostedTask", Some(task_request), r).await;
    let invalid_task = json!({"objective":"Investigate","reviewPolicy":"required","extra":true});
    let r = post(format!("{prefix}/tasks/{thread}"))
        .header("idempotency-key", "contract-invalid")
        .json(&invalid_task)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    capture(&mut out, "createHostedTask", Some(invalid_task), r).await;
    let r = get(format!("{prefix}/tasks/{thread}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "getHostedTask", None, r).await;
    let r = c
        .post(format!("{prefix}/nodes/me/commands/claim"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 410);
    assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let body = capture(&mut out, "claimHostedCommand", None, r).await;
    assert_eq!(body["error"]["code"], "nodeCommandsWebSocketOnly");
    let challenge: Value = post(format!("{prefix}/nodes/challenges"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: "https://pharos.constpi.com".into(),
        tenant: tenant.clone(),
        principal: owner,
        challenge_id: challenge["challengeId"].as_str().unwrap().into(),
        nonce: challenge["nonce"].as_str().unwrap().into(),
        expires_at: challenge["expiresAt"].as_i64().unwrap(),
        local_node_id: "contract-test-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let enrolled: Value = post(format!("{prefix}/nodes/enrollments"))
        .json(&json!({"proof":proof,"signature":signature}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let node = enrolled["nodeId"].as_str().unwrap();
    let token = enrolled["credential"].as_str().unwrap();
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1000;
    let grant = json!({"channelId":channel,"sessionRef":"opaque","projectRef":null,"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true});
    let r = c
        .put(format!("{prefix}/nodes/me/grants/g"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(token)
        .json(&grant)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "publishHostedGrant", Some(grant), r).await;
    let r = get(format!("{prefix}/channels/{channel}/execution-targets"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    capture(&mut out, "listHostedTargets", None, r).await;
    let dispatch = json!({"nodeId":node,"grantId":"g","expectedRevision":1});
    let r = post(format!("{prefix}/tasks/{thread}/dispatch"))
        .header("idempotency-key", "contract-dispatch")
        .json(&dispatch)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let operation = capture(&mut out, "dispatchHostedTask", Some(dispatch), r).await;
    let operation = operation["operationId"].as_str().unwrap();
    for (suffix, name) in [
        ("receipt", "receiptHostedCommand"),
        ("cancel-control", "getHostedCancelControl"),
        ("cancel-report", "reportHostedCancellation"),
    ] {
        let response = c
            .post(format!("{prefix}/nodes/me/commands/{operation}/{suffix}"))
            .header(header::HOST, "pharos.constpi.com")
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 410);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = capture(&mut out, name, None, response).await;
        assert_eq!(body["error"]["code"], "nodeCommandsWebSocketOnly");
    }
    let mut ws = node_commands_ws::NodeCommands::connect(&base, &tenant, node, token).await;
    let claimed = ws.command().await;
    assert_eq!(claimed["operationId"], operation);
    assert_eq!(claimed["channelId"], channel);
    let epoch = claimed["leaseEpoch"].as_i64().unwrap();
    let started = ws
        .request(
            operation,
            CommandAction::Receipt,
            json!({"attemptId":operation,"leaseEpoch":epoch,"kind":"started","result":null}),
        )
        .await
        .unwrap();
    let running: Value = get(format!("{prefix}/tasks/{thread}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(running["state"], "running");
    let cancel = json!({"expectedRevision":running["revision"]});
    let r = post(format!("{prefix}/tasks/{thread}/cancel"))
        .json(&cancel)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cancelled = capture(&mut out, "cancelHostedTask", Some(cancel), r).await;
    assert_eq!(cancelled["state"], "cancel_requested");
    let decision = ws
        .request(
            operation,
            CommandAction::CancelControl,
            json!({"attemptId":operation,"leaseEpoch":epoch}),
        )
        .await
        .unwrap();
    let revision = decision["cancelRevision"].as_i64().unwrap();
    let reported = ws.request(operation, CommandAction::CancelReport, json!({"attemptId":operation,"leaseEpoch":epoch,"cancelRevision":revision,"status":"unsupported"})).await.unwrap();
    let observed: Value = get(format!("{prefix}/tasks/{thread}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(observed["state"], "cancel_requested");
    assert_eq!(observed["cancelStatus"], "unsupported");
    let receipt = ws.request(operation, CommandAction::Receipt, json!({"attemptId":operation,"leaseEpoch":epoch,"kind":"cancelled","cancelRevision":revision})).await.unwrap();
    let terminal: Value = get(format!("{prefix}/tasks/{thread}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(terminal["state"], "cancelled");
    if let Ok(path) = std::env::var("PHAROS_WS_COMMAND_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&json!({"transport":"node-websocket","command":claimed,"started":started,"cancelControl":decision,"cancelReport":reported,"cancelReceipt":receipt,"terminalState":terminal["state"]})).unwrap()).unwrap();
    }
    server.abort();
    if let Ok(path) = std::env::var("PHAROS_SCHEMA_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&out).unwrap()).unwrap();
    }
}
