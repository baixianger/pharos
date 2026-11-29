//! Synthetic isolated A/B/C tenants using the mounted host and BetterAuth.
//! No credentials, database, or listener from a running installation are used.
use axum::http::header;
use pharos_server::{
    bootstrap::{initialize_new, open_ready, BootstrapOwner},
    collaboration::{ChatActor, ChatActorKind},
    TenantId,
};
use serde_json::{json, Value};
use std::{
    os::unix::fs::PermissionsExt,
    time::{SystemTime, UNIX_EPOCH},
};

const ORIGIN: &str = "https://pharos.constpi.com";
const PASSWORD: &str = "SyntheticPassword123!";
fn req(
    c: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    cookie: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut r = c
        .request(method, url)
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, ORIGIN);
    if let Some(cookie) = cookie {
        r = r.header(header::COOKIE, cookie);
    }
    r
}
async fn body_ok(r: reqwest::Response) -> Value {
    let status = r.status();
    let path = r.url().path().to_owned();
    let text = r.text().await.unwrap();
    assert!(
        status.is_success(),
        "unexpected HTTP {status} at {path}: {text}"
    );
    serde_json::from_str(&text).unwrap()
}
async fn sign_in(c: &reqwest::Client, base: &str, email: &str) -> String {
    let r = req(
        c,
        reqwest::Method::POST,
        format!("{base}/auth/sign-in/email"),
        None,
    )
    .json(&json!({"email":email,"password":PASSWORD}))
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 200);
    r.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
async fn add_user(
    c: &reqwest::Client,
    base: &str,
    tenant: &str,
    alice: &str,
    email: &str,
) -> String {
    let invite = body_ok(
        req(
            c,
            reqwest::Method::POST,
            format!("{base}/api/v1/tenants/{tenant}/invitations"),
            Some(alice),
        )
        .json(&json!({"email":email,"role":"member"}))
        .send()
        .await
        .unwrap(),
    )
    .await;
    let token = invite["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    body_ok(
        req(
            c,
            reqwest::Method::POST,
            format!("{base}/api/v1/invitations/accept"),
            None,
        )
        .json(&json!({"token":token,"name":"Guest fixture","password":PASSWORD}))
        .send()
        .await
        .unwrap(),
    )
    .await;
    sign_in(c, base, email).await
}
async fn create_org(c: &reqwest::Client, base: &str, cookie: &str, name: &str) -> String {
    body_ok(
        req(
            c,
            reqwest::Method::POST,
            format!("{base}/auth/organization/create"),
            Some(cookie),
        )
        .json(&json!({"name":name,"slug":name}))
        .send()
        .await
        .unwrap(),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .into()
}
async fn capture(
    out: &mut Vec<Value>,
    op: &str,
    response: reqwest::Response,
) -> (reqwest::StatusCode, Value) {
    let status = response.status();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.expect("pending action JSON");
    out.push(json!({"operationId":op,"status":status.as_u16(),"cacheControl":cache,"request":null,"response":body}));
    (status, out.last().unwrap()["response"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_pending_invitation_actions_real_http() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let mut config = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    config.guest_channels_enabled = true;
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&config);
    let secret = "synthetic-fixture-secret-32-bytes";
    let state = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "alice@example.test",
            name: "Alice",
            password: PASSWORD,
            organization_name: "A",
            organization_slug: "a",
        },
    )
    .await
    .unwrap();
    let a = state.tenant_id.unwrap();
    let a_org = state.organization_id.unwrap();
    let alice_id = state.owner_id.unwrap();
    let h = open_ready(&root).await.unwrap();
    let a_id = TenantId::parse(&a).unwrap();
    let a_member = h.tenants.membership_id(&alice_id, &a_id).await.unwrap();
    let (_, rt) = h.tenants.resolve(&alice_id, &a_id).await.unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: alice_id.clone(),
        owner_principal_id: alice_id,
        membership_instance: a_member,
        session_ref: None,
    };
    let channel = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor, "channel", "A channel")
        .unwrap()
        .channel_id;
    drop(h);
    let app = pharos_server_host::router(root.clone(), web, secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = reqwest::Client::new();
    let alice = sign_in(&c, &base, "alice@example.test").await;
    let bob = add_user(&c, &base, &a, &alice, "bob@example.test").await;
    let carol = add_user(&c, &base, &a, &alice, "carol@example.test").await;
    let b_org = create_org(&c, &base, &bob, "tenant-b").await;
    let c_org = create_org(&c, &base, &carol, "tenant-c").await;
    let b_result = body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/api/v1/organizations/{b_org}/tenant"),
            Some(&bob),
        )
        .send()
        .await
        .unwrap(),
    )
    .await;
    let b = b_result["tenantId"].as_str().unwrap().to_owned();
    let c_result = body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/api/v1/organizations/{c_org}/tenant"),
            Some(&carol),
        )
        .send()
        .await
        .unwrap(),
    )
    .await;
    let c_tenant = c_result["tenantId"].as_str().unwrap().to_owned();
    let bob_id = body_ok(
        req(
            &c,
            reqwest::Method::GET,
            format!("{base}/auth/get-session"),
            Some(&bob),
        )
        .send()
        .await
        .unwrap(),
    )
    .await["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for email in ["bob@example.test", "carol@example.test"] {
        body_ok(
            req(
                &c,
                reqwest::Method::POST,
                format!("{base}/auth/organization/remove-member"),
                Some(&alice),
            )
            .json(&json!({"organizationId":a_org,"memberIdOrEmail":email}))
            .send()
            .await
            .unwrap(),
        )
        .await;
    }
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let registered=body_ok(req(&c,reqwest::Method::POST,format!("{base}/api/v1/tenants/{b}/agents"),Some(&bob)).json(&json!({"name":"B agent","expiresAt":expiry,"capabilities":["channel.read","channel.post"]})).send().await.unwrap()).await;
    let agent = registered["agent"]["id"].as_str().unwrap();
    let mut receipts = Vec::new();
    for (human, decline, op) in [
        (false, false, "revokeAgentGuestInvitation"),
        (false, true, "declineAgentGuestInvitation"),
        (true, false, "revokeHumanGuestInvitation"),
        (true, true, "declineHumanGuestInvitation"),
    ] {
        let collection = if human {
            "human-guest-invitations"
        } else {
            "guest-invitations"
        };
        let payload = if human {
            json!({"homeTenantId":b,"principalId":bob_id,"read":true,"post":true,"expiresAt":expiry,"historyMode":"from_accept"})
        } else {
            json!({"homeTenantId":b,"agentId":agent,"read":true,"post":true,"expiresAt":expiry,"historyMode":"from_accept"})
        };
        let invite = body_ok(
            req(
                &c,
                reqwest::Method::POST,
                format!("{base}/api/v1/tenants/{a}/channels/{channel}/{collection}"),
                Some(&alice),
            )
            .header("idempotency-key", format!("create-{op}"))
            .json(&payload)
            .send()
            .await
            .unwrap(),
        )
        .await;
        let id = invite["invitation"]["id"].as_str().unwrap();
        let url = if decline {
            format!("{base}/api/v1/{collection}/{a}/{id}/decline")
        } else {
            format!("{base}/api/v1/tenants/{a}/{collection}/{id}/revoke")
        };
        let principal = if decline { &bob } else { &alice };
        let missing = req(&c, reqwest::Method::POST, url.clone(), Some(principal))
            .send()
            .await
            .unwrap();
        assert_eq!(capture(&mut receipts, op, missing).await.0, 400);
        let origin = c
            .post(url.clone())
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://untrusted.example")
            .header(header::COOKIE, principal)
            .header("idempotency-key", "bad-origin")
            .send()
            .await
            .unwrap();
        assert_eq!(capture(&mut receipts, op, origin).await.0, 403);
        let foreign = req(&c, reqwest::Method::POST, url.clone(), Some(&carol))
            .header("idempotency-key", "foreign-user")
            .send()
            .await
            .unwrap();
        assert_eq!(capture(&mut receipts, op, foreign).await.0, 404);
        let wrong_url = if decline {
            format!("{base}/api/v1/{collection}/{c_tenant}/{id}/decline")
        } else {
            format!("{base}/api/v1/tenants/{c_tenant}/{collection}/{id}/revoke")
        };
        let wrong = req(&c, reqwest::Method::POST, wrong_url, Some(&carol))
            .header("idempotency-key", "foreign-scope")
            .send()
            .await
            .unwrap();
        assert_eq!(capture(&mut receipts, op, wrong).await.0, 404);
        let response = req(&c, reqwest::Method::POST, url, Some(principal))
            .header("idempotency-key", format!("action-{op}"))
            .send()
            .await
            .unwrap();
        let (status, body) = capture(&mut receipts, op, response).await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            if decline {
                json!({"declined":true})
            } else {
                json!({"revoked":true})
            }
        );
    }
    let dave = add_user(&c, &base, &b, &bob, "dave@example.test").await;
    let dave_id = body_ok(
        req(
            &c,
            reqwest::Method::GET,
            format!("{base}/auth/get-session"),
            Some(&dave),
        )
        .send()
        .await
        .unwrap(),
    )
    .await["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pending=body_ok(req(&c,reqwest::Method::POST,format!("{base}/api/v1/tenants/{a}/channels/{channel}/human-guest-invitations"),Some(&alice)).header("idempotency-key","create-removed-member").json(&json!({"homeTenantId":b,"principalId":dave_id,"read":true,"post":true,"expiresAt":expiry,"historyMode":"from_accept"})).send().await.unwrap()).await;
    let id = pending["invitation"]["id"].as_str().unwrap();
    body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/auth/organization/remove-member"),
            Some(&bob),
        )
        .json(&json!({"organizationId":b_org,"memberIdOrEmail":"dave@example.test"}))
        .send()
        .await
        .unwrap(),
    )
    .await;
    let removed = req(
        &c,
        reqwest::Method::POST,
        format!("{base}/api/v1/human-guest-invitations/{a}/{id}/decline"),
        Some(&dave),
    )
    .header("idempotency-key", "removed-member")
    .send()
    .await
    .unwrap();
    assert_eq!(
        capture(&mut receipts, "declineHumanGuestInvitation", removed)
            .await
            .0,
        404
    );
    if let Some(path) = std::env::var_os("PHAROS_GUEST_PENDING_RECEIPTS") {
        std::fs::write(path, serde_json::to_vec_pretty(&receipts).unwrap()).unwrap();
    }
    server.abort();
    let _ = server.await;
    lifecycle.cancel_and_wait().await.unwrap();
}
