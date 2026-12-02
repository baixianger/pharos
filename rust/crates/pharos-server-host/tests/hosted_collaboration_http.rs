//! Real Better Auth + tenant + Node credential over a loopback HTTP listener.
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

async fn json_ok(response: reqwest::Response) -> Value {
    assert_eq!(response.status(), 200);
    response.json().await.unwrap()
}

async fn task_wire(
    records: &mut Vec<Value>,
    operation: &str,
    request: Value,
    response: reqwest::Response,
    expected: u16,
) -> Value {
    assert_eq!(response.status().as_u16(), expected);
    let cache_control = response
        .headers()
        .get(header::CACHE_CONTROL)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(cache_control, "no-store");
    let body: Value = response.json().await.unwrap();
    records.push(json!({"operationId":operation,"status":expected,"cacheControl":cache_control,"request":request,"response":body}));
    body
}

#[tokio::test]
async fn identity_bound_channel_to_node_result_and_review() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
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
    let h = open_ready(&root).await.unwrap();
    let tenant = status.tenant_id.unwrap();
    let owner = status.owner_id.unwrap();
    let (_, runtime) = h
        .tenants
        .resolve(&owner, &TenantId::parse(&tenant).unwrap())
        .await
        .unwrap();
    runtime.collaboration().unwrap();
    let membership = h
        .tenants
        .membership_id(&owner, &TenantId::parse(&tenant).unwrap())
        .await
        .unwrap();
    struct TestAuthority {
        tenant: String,
        owner: String,
        membership: String,
    }
    impl pharos_server::agents::Authority for TestAuthority {
        fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
            t == self.tenant && p == self.owner && m == self.membership
        }
        fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
            self.membership_current(t, p, m)
        }
    }
    let authority = TestAuthority {
        tenant: tenant.clone(),
        owner: owner.clone(),
        membership: membership.clone(),
    };
    let mut registry = pharos_server::agents::Registry::open(&runtime).unwrap();
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 1000;
    let (agent, agent_token) = registry
        .register(
            &authority,
            &pharos_server::agents::User {
                principal: &owner,
                membership: &membership,
            },
            "Reader",
            None,
            None,
            expiry,
            &["channel.read".into()],
        )
        .unwrap();
    let (writer, writer_token) = registry
        .register(
            &authority,
            &pharos_server::agents::User {
                principal: &owner,
                membership: &membership,
            },
            "Writer",
            None,
            None,
            expiry,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let (post_only, post_only_token) = registry
        .register(
            &authority,
            &pharos_server::agents::User {
                principal: &owner,
                membership: &membership,
            },
            "Post only",
            None,
            None,
            expiry,
            &["channel.post".into()],
        )
        .unwrap();
    drop(registry);
    drop(h);
    let app = pharos_server_host::router(root.clone(), web, secret.into(), config)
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
    let wrong_host = c
        .get(format!("{prefix}/channels"))
        .header(header::HOST, "attacker.example")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_host.status(), 400);
    let bad_origin = c
        .post(format!("{prefix}/channels"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://attacker.example")
        .header(header::COOKIE, &cookie)
        .header("idempotency-key", "wrong-origin")
        .json(&json!({"name":"bad"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);
    let user = |url: String| {
        c.post(url)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .header(header::COOKIE, &cookie)
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1000;
    let forged=user(format!("{prefix}/agents")).json(&json!({"name":"bad","ownerPrincipalId":"forged","expiresAt":expiry,"capabilities":["channel.read"]})).send().await.unwrap();
    assert_eq!(forged.status(), 400);
    let expired = user(format!("{prefix}/agents"))
        .json(&json!({"name":"bad","expiresAt":1,"capabilities":["channel.read"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(expired.status(), 400);
    let registered = user(format!("{prefix}/agents"))
        .json(&json!({"name":"HTTP Agent","expiresAt":expiry,"capabilities":["channel.read"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(registered.status(), 201);
    assert_eq!(registered.headers()[header::CACHE_CONTROL], "no-store");
    let registered: Value = registered.json().await.unwrap();
    assert!(registered["token"].as_str().unwrap().starts_with("pha1_"));
    assert!(registered["agent"].get("membershipInstance").is_none());
    let listed: Value = c
        .get(format!("{prefix}/agents"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed.to_string().find("pha1_").is_none());
    assert!(listed.to_string().find("membershipInstance").is_none());
    let channel: Value = json_ok(
        user(format!("{prefix}/channels"))
            .header("idempotency-key", "c")
            .json(&json!({"name":"channel"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let channel = channel["id"].as_str().unwrap();
    let get_channels = c
        .get(format!("{prefix}/channels"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(get_channels.status(), 200);
    let post_only_added = c
        .put(format!(
            "{prefix}/channels/{channel}/agents/{}",
            post_only.id
        ))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .json(&json!({"role":"reviewer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(post_only_added.status(), 200);
    let denied_get = c
        .get(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(&post_only_token)
        .send()
        .await
        .unwrap();
    assert_eq!(denied_get.status(), 403);
    let writer_added = c
        .put(format!("{prefix}/channels/{channel}/agents/{}", writer.id))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .json(&json!({"role":"reviewer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(writer_added.status(), 200);
    let writer_post = c
        .post(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header("idempotency-key", "writer-thread")
        .bearer_auth(&writer_token)
        .json(&json!({"title":"allowed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(writer_post.status(), 200);
    let added = c
        .put(format!("{prefix}/channels/{channel}/agents/{}", agent.id))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .json(&json!({"role":"reviewer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(added.status(), 200);
    let agent_read = c
        .get(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(agent_read.status(), 200);
    let duplicate = c
        .get(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::AUTHORIZATION, format!("Bearer {agent_token}"))
        .header(header::AUTHORIZATION, format!("Bearer {agent_token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 401);
    let foreign_agent = c
        .get(format!("{base}/api/v1/tenants/foreign/channels"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert!(matches!(foreign_agent.status().as_u16(), 401 | 403));

    let mixed = c
        .get(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(mixed.status(), 401);
    let agent_post = c
        .post(format!("{prefix}/channels/{channel}/threads"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header("idempotency-key", "forbidden")
        .bearer_auth(&agent_token)
        .json(&json!({"title":"bad"}))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_post.status(), 403);
    let thread: Value = json_ok(
        user(format!("{prefix}/channels/{channel}/threads"))
            .header("idempotency-key", "t")
            .json(&json!({"title":"thread"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let thread = thread["id"].as_str().unwrap();
    let task: Value = json_ok(
        user(format!("{prefix}/tasks/{thread}"))
            .header("idempotency-key", "task")
            .json(&json!({"objective":"bounded work","reviewPolicy":"required"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(task["state"], "ready");
    let challenge: Value = json_ok(
        user(format!("{prefix}/nodes/challenges"))
            .json(&json!({}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let key = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: "https://pharos.constpi.com".into(),
        tenant: tenant.clone(),
        principal: owner,
        challenge_id: challenge["challengeId"].as_str().unwrap().into(),
        nonce: challenge["nonce"].as_str().unwrap().into(),
        expires_at: challenge["expiresAt"].as_i64().unwrap(),
        local_node_id: "test-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let enrolled: Value = json_ok(
        user(format!("{prefix}/nodes/enrollments"))
            .json(&json!({"proof":proof,"signature":signature}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let node = enrolled["nodeId"].as_str().unwrap();
    let token = enrolled["credential"].as_str().unwrap();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1000;
    let grant=c.put(format!("{prefix}/nodes/me/grants/g")).header(header::HOST,"pharos.constpi.com").bearer_auth(token).json(&json!({"channelId":channel,"sessionRef":"opaque","projectRef":null,"allowedOperations":["session.send"],"expiresAt":expires,"revision":1,"enabled":true})).send().await.unwrap();
    assert_eq!(grant.status(), 200);
    let targets: Value = json_ok(
        c.get(format!("{prefix}/channels/{channel}/execution-targets"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(targets["targets"][0]["nodeId"], node);
    let dispatch = || {
        user(format!("{prefix}/tasks/{thread}/dispatch"))
            .header("idempotency-key", "dispatch")
            .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
    };
    let lookup = |revision| {
        user(format!("{prefix}/tasks/{thread}/dispatch/receipt"))
            .header("idempotency-key", "dispatch")
            .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":revision}))
    };
    let anonymous_lookup = c
        .post(format!("{prefix}/tasks/{thread}/dispatch/receipt"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header("idempotency-key", "dispatch")
        .json(&json!({"nodeId":node,"grantId":"g","expectedRevision":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous_lookup.status(), reqwest::StatusCode::UNAUTHORIZED);
    let missing = lookup(1).send().await.unwrap();
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
    assert_eq!(missing.headers().get("cache-control").unwrap(), "no-store");
    let op: Value = dispatch().send().await.unwrap().json().await.unwrap();
    let recovered = lookup(1).send().await.unwrap();
    assert_eq!(recovered.status(), reqwest::StatusCode::OK);
    assert_eq!(recovered.json::<Value>().await.unwrap(), op);
    assert_eq!(
        lookup(2).send().await.unwrap().status(),
        reqwest::StatusCode::CONFLICT
    );
    assert_eq!(
        dispatch()
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        op
    );
    let operation = op["operationId"].as_str().unwrap();
    for path in [
        format!("{prefix}/nodes/me/commands/claim"),
        format!("{prefix}/nodes/me/commands/{operation}/receipt"),
        format!("{prefix}/nodes/me/commands/{operation}/cancel-control"),
        format!("{prefix}/nodes/me/commands/{operation}/cancel-report"),
    ] {
        let response = c
            .post(path)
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
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "nodeCommandsWebSocketOnly"
        );
    }
    let mut ws = node_commands_ws::NodeCommands::connect(&base, &tenant, node, token).await;
    let cmd = ws.command().await;
    assert_eq!(cmd["operationId"], operation);
    assert_eq!(cmd["channelId"], channel);
    let epoch = cmd["leaseEpoch"].as_i64().unwrap();
    let receipt = |kind: &str, epoch: i64, result: Value| json!({"attemptId":operation,"leaseEpoch":epoch,"kind":kind,"result":result});
    assert!(
        ws.request(
            operation,
            CommandAction::Receipt,
            receipt("started", epoch + 1, Value::Null)
        )
        .await
        .is_none()
    );
    assert!(
        ws.request(
            operation,
            CommandAction::Receipt,
            receipt("started", epoch, Value::Null)
        )
        .await
        .is_some()
    );
    let requested: Value = json_ok(
        user(format!("{prefix}/tasks/{thread}/cancel"))
            .json(&json!({"expectedRevision":3}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(requested["state"], "cancel_requested");
    let revision = requested["revision"].as_i64().unwrap();
    let control = ws
        .request(
            operation,
            CommandAction::CancelControl,
            json!({"attemptId":operation,"leaseEpoch":epoch}),
        )
        .await
        .unwrap();
    assert_eq!(control["cancelRevision"], revision);
    let report = |e| json!({"attemptId":operation,"leaseEpoch":e,"cancelRevision":revision,"status":"not_authorized"});
    assert!(
        ws.request(operation, CommandAction::CancelReport, report(epoch + 1))
            .await
            .is_none()
    );
    assert!(
        ws.request(operation, CommandAction::CancelReport, report(epoch))
            .await
            .is_some()
    );
    assert!(
        ws.request(operation, CommandAction::CancelReport, report(epoch))
            .await
            .is_some()
    );
    let pending: Value = json_ok(
        c.get(format!("{prefix}/tasks/{thread}"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(pending["state"], "cancel_requested");
    assert_eq!(pending["cancelStatus"], "not_authorized");
    assert_eq!(pending["revision"], revision);
    assert!(
        ws.request(
            operation,
            CommandAction::Receipt,
            receipt("completed", epoch, json!("result"))
        )
        .await
        .is_some()
    );
    assert!(
        ws.request(
            operation,
            CommandAction::Receipt,
            receipt("completed", epoch, json!("result"))
        )
        .await
        .is_some()
    );
    let mut task_records = Vec::new();
    let current_response = c
        .get(format!("{prefix}/tasks/{thread}"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let current = task_wire(
        &mut task_records,
        "getHostedTask",
        Value::Null,
        current_response,
        200,
    )
    .await;
    assert_eq!(current["state"], "awaiting_review");
    assert_eq!(current["result"], "result");
    let revision = current["revision"].as_i64().unwrap();
    let digest = current["resultDigest"].as_str().unwrap();
    assert_eq!(
        digest,
        "f6a214f7a5fcda0c2cee9660b7fc29f5649e3c68aad48e20e950137c98913a68"
    );
    let stale = json!({"revision":revision-1,"resultDigest":digest,"approve":true});
    let stale_response = user(format!("{prefix}/tasks/{thread}/review"))
        .json(&stale)
        .send()
        .await
        .unwrap();
    let stale_body = task_wire(
        &mut task_records,
        "reviewHostedTask",
        stale,
        stale_response,
        409,
    )
    .await;
    assert_eq!(stale_body["error"]["code"], "conflict");
    let agent_review = c
        .post(format!("{prefix}/tasks/{thread}/review"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(&agent_token)
        .json(&json!({"revision":revision,"resultDigest":digest,"approve":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_review.status(), 403);
    let approved = json!({"revision":revision,"resultDigest":digest,"approve":true});
    let approved_response = user(format!("{prefix}/tasks/{thread}/review"))
        .json(&approved)
        .send()
        .await
        .unwrap();
    task_wire(
        &mut task_records,
        "reviewHostedTask",
        approved,
        approved_response,
        200,
    )
    .await;
    let completed_response = c
        .get(format!("{prefix}/tasks/{thread}"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let completed = task_wire(
        &mut task_records,
        "getHostedTask",
        Value::Null,
        completed_response,
        200,
    )
    .await;
    assert_eq!(completed["state"], "completed");
    assert_eq!(completed["revision"], revision + 1);
    assert_eq!(completed["resultDigest"], digest);
    assert_eq!(completed["result"], "result");
    let mut registry = pharos_server::agents::Registry::open(&runtime).unwrap();
    registry
        .revoke(
            &authority,
            &pharos_server::agents::User {
                principal: &authority.owner,
                membership: &authority.membership,
            },
            &agent.id,
        )
        .unwrap();
    drop(registry);
    assert_eq!(
        c.get(format!("{prefix}/channels/{channel}/threads"))
            .header(header::HOST, "pharos.constpi.com")
            .bearer_auth(&agent_token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.get(format!("{base}/api/v1/tenants/foreign/channels"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        c.post(format!("{prefix}/nodes/me/commands/claim"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &cookie)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        410
    );
    server.abort();
    let ended = server.await;
    assert!(
        ended.is_err_and(|error| error.is_cancelled()),
        "fixture server did not stop as expected"
    );
    if let Some(path) = std::env::var_os("PHAROS_TEST_HOSTED_TASK_EVIDENCE") {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        assert_eq!(
            output.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        serde_json::to_writer_pretty(&mut output, &task_records).unwrap();
        output.write_all(b"\n").unwrap();
    }
}
