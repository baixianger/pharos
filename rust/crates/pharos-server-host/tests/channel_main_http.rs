//! Real Better Auth, host guard and shared Channel-main HTTP fixture.
use axum::http::header;
use pharos_server::{
    bootstrap::{initialize_new, open_ready, BootstrapOwner},
    collaboration::{ChatActor, ChatActorKind},
    TenantId,
};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;

async fn capture(
    out: &mut Vec<Value>,
    operation: &str,
    request: Option<Value>,
    response: reqwest::Response,
) -> (reqwest::StatusCode, Value) {
    let status = response.status();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    assert_eq!(cache.as_deref(), Some("no-store"));
    let body: Value = response.json().await.unwrap();
    let mut safe = body.clone();
    if safe.get("body").is_some() {
        safe["body"] = json!("synthetic message");
    }
    if let Some(messages) = safe.get_mut("messages").and_then(Value::as_array_mut) {
        for m in messages {
            if m.get("body").is_some() {
                m["body"] = json!("synthetic message");
            }
        }
    }
    out.push(json!({"operationId":operation,"status":status.as_u16(),"cacheControl":cache,"request":request,"response":safe}));
    (status, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_main_http_is_durable_scoped_and_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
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
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let tenant = status.tenant_id.unwrap();
    let owner = status.owner_id.unwrap();
    let tid = TenantId::parse(&tenant).unwrap();
    let h = open_ready(&root).await.unwrap();
    let member = h.tenants.membership_id(&owner, &tid).await.unwrap();
    let (_, rt) = h.tenants.resolve(&owner, &tid).await.unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: owner.clone(),
        owner_principal_id: owner,
        membership_instance: member,
        session_ref: None,
    };
    let chat = rt.collaboration().unwrap();
    let channel = chat
        .create_channel(&actor, "channel", "Fixture")
        .unwrap()
        .channel_id;
    let thread = chat
        .create_thread(&actor, "thread", &channel, "Thread")
        .unwrap();
    let child = chat
        .post_message(&actor, "child", &channel, &thread.thread_id, "child only")
        .unwrap();
    drop(chat);
    drop(h);
    let app = pharos_server_host::router(root, web, secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = reqwest::Client::new();
    async fn login(c: &reqwest::Client, base: &str, email: &str) -> (String, String) {
        let r = c
            .post(format!("{base}/auth/sign-in/email"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .json(&json!({"email":email,"password":"SyntheticPassword123!"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let cookie = r.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body: Value = r.json().await.unwrap();
        (cookie, body["user"]["id"].as_str().unwrap().into())
    }
    let (alice, _) = login(&c, &base, "alice@example.test").await;
    let prefix = format!("{base}/api/v1/tenants/{tenant}");
    let endpoint = format!("{prefix}/channels/{channel}/messages");
    let post = |key: &str, body: &str| {
        c.post(&endpoint)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .header(header::COOKIE, &alice)
            .header("idempotency-key", key)
            .json(&json!({"body":body}))
    };
    let mut receipts = Vec::new();
    let r = post("first", "one").send().await.unwrap();
    let (status, first) = capture(
        &mut receipts,
        "sendServerChannelMainMessage",
        Some(json!({"body":"synthetic message"})),
        r,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(first["channelId"], channel);
    assert_eq!(first["author"]["actorId"], actor.actor_id);
    assert_eq!(first["replyToMessageId"], Value::Null);
    let r = post("first", "one").send().await.unwrap();
    assert_eq!(r.status(), 200);
    let replay: Value = r.json().await.unwrap();
    assert_eq!(first["id"], replay["id"]);
    assert_eq!(
        post("first", "different").send().await.unwrap().status(),
        409
    );
    for (key, body) in [("second", "two"), ("third", "three")] {
        assert_eq!(post(key, body).send().await.unwrap().status(), 200)
    }
    let get = |url: String, cookie: &str| {
        c.get(url)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, cookie)
    };
    let r = get(format!("{endpoint}/requests/first"), &alice)
        .send()
        .await
        .unwrap();
    let (status, recovered) = capture(&mut receipts, "getServerChannelMainRequest", None, r).await;
    assert_eq!(status, 200);
    assert_eq!(recovered["id"], first["id"]);
    let r = get(format!("{endpoint}?window=latest&limit=2"), &alice)
        .send()
        .await
        .unwrap();
    let (status, latest) = capture(&mut receipts, "listServerChannelMainMessages", None, r).await;
    assert_eq!(status, 200);
    assert_eq!(latest["messages"].as_array().unwrap().len(), 2);
    let before = latest["previousCursor"].as_str().unwrap();
    let r = get(
        format!("{endpoint}?window=latest&limit=2&before={before}"),
        &alice,
    )
    .send()
    .await
    .unwrap();
    let (status, earlier) = capture(&mut receipts, "listServerChannelMainMessages", None, r).await;
    assert_eq!(status, 200);
    assert_eq!(earlier["messages"].as_array().unwrap().len(), 1);
    assert_eq!(earlier["messages"][0]["id"], first["id"]);
    assert_eq!(
        get(
            format!("{endpoint}?window=latest&before={}", child.id),
            &alice
        )
        .send()
        .await
        .unwrap()
        .status(),
        404
    );
    assert_eq!(
        get(format!("{endpoint}?limit=0"), &alice)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        get(format!("{endpoint}?window=latest&after=wrong"), &alice)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        get(format!("{endpoint}/requests/%21"), &alice)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let send_reply = |url: &str, key: &str, parent: &str| c.post(url)
        .header(header::HOST, "pharos.constpi.com").header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &alice).header("idempotency-key", key)
        .json(&json!({"body":"reply", "replyToMessageId":parent}));
    let first_id = first["id"].as_str().unwrap();
    let response = send_reply(&endpoint, "reply", first_id).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let reply: Value = response.json().await.unwrap();
    assert_eq!(reply["replyToMessageId"], first_id);
    assert_eq!(send_reply(&endpoint, "reply", reply["id"].as_str().unwrap()).send().await.unwrap().status(), 409);
    assert_eq!(send_reply(&endpoint, "wrong-parent", &child.id).send().await.unwrap().status(), 404);
    let listed: Value = get(endpoint.clone(), &alice).send().await.unwrap().json().await.unwrap();
    assert!(listed["messages"].as_array().unwrap().iter().any(|m|m["id"]==reply["id"] && m["replyToMessageId"]==first_id));
    let thread_endpoint = format!("{prefix}/threads/{}/messages", thread.thread_id);
    let response = send_reply(&thread_endpoint, "thread-reply", &child.id).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let thread_reply: Value = response.json().await.unwrap();
    assert_eq!(thread_reply["replyToMessageId"], child.id);
    assert_eq!(send_reply(&thread_endpoint, "thread-reply", thread_reply["id"].as_str().unwrap()).send().await.unwrap().status(), 409);
    assert_eq!(c.post(&thread_endpoint).header(header::HOST, "pharos.constpi.com").header(header::ORIGIN, "https://pharos.constpi.com").header(header::COOKIE, &alice).header("idempotency-key", "unknown").json(&json!({"body":"reply","unknown":true})).send().await.unwrap().status(),400);
    assert_eq!(send_reply(&thread_endpoint, "wrong-thread-parent", first_id).send().await.unwrap().status(), 404);
    let listed: Value = get(thread_endpoint.clone(), &alice).send().await.unwrap().json().await.unwrap();
    assert!(listed["messages"].as_array().unwrap().iter().any(|m|m["id"]==thread_reply["id"] && m["replyToMessageId"]==child.id));
    assert_eq!(post("bad/key", "bad").send().await.unwrap().status(), 400);
    let r = c
        .post(format!("{prefix}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .json(&json!({"email":"bob@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let invite: Value = r.json().await.unwrap();
    let token = invite["acceptLink"]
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
    let (bob, bob_id) = login(&c, &base, "bob@example.test").await;
    assert_eq!(
        get(endpoint.clone(), &bob).send().await.unwrap().status(),
        404
    );
    let r = c
        .put(format!("{prefix}/channels/{channel}/members/{bob_id}"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .json(&json!({"role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(
        get(endpoint.clone(), &bob).send().await.unwrap().status(),
        200
    );
    assert_eq!(
        get(format!("{endpoint}/requests/first"), &bob)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        c.post(&endpoint)
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://attacker.example")
            .header(header::COOKIE, &alice)
            .header("idempotency-key", "bad-origin")
            .json(&json!({"body":"bad"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    if let Some(path) = std::env::var_os("PHAROS_CHANNEL_MAIN_SCHEMA_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&receipts).unwrap()).unwrap();
    }
    server.abort();
}
