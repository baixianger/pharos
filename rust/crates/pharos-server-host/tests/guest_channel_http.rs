//! Synthetic isolated A/B/C tenants using the mounted host and BetterAuth.
//! No credentials, database, or listener from a running installation are used.
use axum::http::header;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
};
use serde_json::{Value, json};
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
    assert!(status.is_success(), "unexpected HTTP {status} at {path}");
    r.json()
        .await
        .unwrap_or_else(|_| panic!("invalid fixture response JSON"))
}
async fn capture_provision(
    out: &mut Vec<Value>,
    response: reqwest::Response,
) -> (reqwest::StatusCode, Value) {
    let status = response.status();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.expect("provision JSON");
    out.push(json!({"operationId":"provisionOrganizationTenant","status":status.as_u16(),"cacheControl":cache,"request":null,"response":body}));
    (status, out.last().unwrap()["response"].clone())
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
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_http_real_abc_human_and_agent_grants_are_independent() {
    guest_http_abc_fixture(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn human_guest_revoke_blocks_main_thread_without_revoking_agent() {
    guest_http_abc_fixture(true).await;
}

async fn guest_http_abc_fixture(check_human_revoke: bool) {
    type Cleanup = std::sync::Arc<
        std::sync::Mutex<
            Option<(
                pharos_server_host::host_lifecycle::HostLifecycle,
                Option<tokio::task::JoinHandle<()>>,
            )>,
        >,
    >;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let fixture_path = dir.path().to_path_buf();
    let cleanup: Cleanup = Default::default();
    let saved = cleanup.clone();
    let mut task =
        tokio::spawn(
            async move { guest_http_abc_inner(check_human_revoke, saved, fixture_path).await },
        );
    let result = match tokio::time::timeout(std::time::Duration::from_secs(120), &mut task).await {
        Ok(result) => result,
        Err(_) => {
            task.abort();
            let _ = task.await;
            panic_after_cleanup(&cleanup).await;
            panic!("guest fixture deadline")
        }
    };
    panic_after_cleanup(&cleanup).await;
    if let Err(error) = result {
        if error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
        panic!("guest fixture task cancelled");
    }
}

async fn panic_after_cleanup(
    cleanup: &std::sync::Arc<
        std::sync::Mutex<
            Option<(
                pharos_server_host::host_lifecycle::HostLifecycle,
                Option<tokio::task::JoinHandle<()>>,
            )>,
        >,
    >,
) {
    let handles = cleanup.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((lifecycle, server)) = handles {
        let server_done = if let Some(mut server) = server {
            server.abort();
            matches!(tokio::time::timeout(std::time::Duration::from_secs(10), &mut server).await,
                Ok(Err(error)) if error.is_cancelled())
        } else {
            true
        };
        let drained = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            lifecycle.cancel_and_wait(),
        )
        .await;
        assert!(
            server_done,
            "guest server did not terminate by expected cancellation"
        );
        drained
            .expect("guest lifecycle deadline")
            .expect("guest lifecycle cleanup");
    }
}

async fn guest_http_abc_inner(
    check_human_revoke: bool,
    cleanup: std::sync::Arc<
        std::sync::Mutex<
            Option<(
                pharos_server_host::host_lifecycle::HostLifecycle,
                Option<tokio::task::JoinHandle<()>>,
            )>,
        >,
    >,
    fixture_path: std::path::PathBuf,
) {
    let root = fixture_path.join("root");
    let web = fixture_path.join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let mut config = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    config.guest_channels_enabled = true;
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&config);
    *cleanup.lock().unwrap() = Some((lifecycle.clone(), None));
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
    let (_, a_rt) = h.tenants.resolve(&alice_id, &a_id).await.unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: alice_id.clone(),
        owner_principal_id: alice_id,
        membership_instance: a_member,
        session_ref: None,
    };
    let chat = a_rt.collaboration().unwrap();
    let channel = chat
        .create_channel(&actor, "channel", "A channel")
        .unwrap()
        .channel_id;
    chat.post_channel_message(&actor, "old", &channel, "before invite")
        .unwrap();
    drop(chat);
    drop(h);
    let app = pharos_server_host::router(root.clone(), web, secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    cleanup.lock().unwrap().as_mut().unwrap().1 = Some(server);
    let c = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .expect("fixture client");
    let alice = sign_in(&c, &base, "alice@example.test").await;
    let bob = add_user(&c, &base, &a, &alice, "bob@example.test").await;
    let carol = add_user(&c, &base, &a, &alice, "carol@example.test").await;
    let b_org = create_org(&c, &base, &bob, "tenant-b").await;
    let c_org = create_org(&c, &base, &carol, "tenant-c").await;
    let mut provision_receipts = Vec::new();
    let b_provision_url = format!("{base}/api/v1/organizations/{b_org}/tenant");
    let denied = req(
        &c,
        reqwest::Method::POST,
        b_provision_url.clone(),
        Some(&carol),
    )
    .send()
    .await
    .unwrap();
    let (denied_status, _) = capture_provision(&mut provision_receipts, denied).await;
    assert_eq!(denied_status, 403);
    let bad_origin = c
        .post(b_provision_url.clone())
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://untrusted.example")
        .send()
        .await
        .unwrap();
    let (bad_origin_status, _) = capture_provision(&mut provision_receipts, bad_origin).await;
    assert_eq!(bad_origin_status, 403);
    let (provision_status, b_result) = capture_provision(
        &mut provision_receipts,
        req(
            &c,
            reqwest::Method::POST,
            b_provision_url.clone(),
            Some(&bob),
        )
        .send()
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(provision_status, 200);
    let b = TenantId::parse(b_result["tenantId"].as_str().unwrap()).unwrap();
    let (replay_status, replay) = capture_provision(
        &mut provision_receipts,
        req(&c, reqwest::Method::POST, b_provision_url, Some(&bob))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(replay_status, 200);
    assert_eq!(replay["tenantId"], b.as_str());
    if let Some(path) = std::env::var_os("PHAROS_ORG_RECEIPTS") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&provision_receipts).unwrap(),
        )
        .unwrap();
    }
    body_ok(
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
    let bob_session = body_ok(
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
    .await;
    let bob_id = bob_session["user"]["id"].as_str().unwrap().to_owned();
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
    let registered=body_ok(req(&c,reqwest::Method::POST,format!("{base}/api/v1/tenants/{}/agents",b.as_str()),Some(&bob)).json(&json!({"name":"B agent","expiresAt":expiry,"capabilities":["channel.read","channel.post"]})).send().await.unwrap()).await;
    let agent = registered["agent"]["id"].as_str().unwrap();
    let bearer = registered["token"].as_str().unwrap();
    let invite=body_ok(req(&c,reqwest::Method::POST,format!("{base}/api/v1/tenants/{a}/channels/{channel}/guest-invitations"),Some(&alice)).header("idempotency-key","agent-invite").json(&json!({"homeTenantId":b.as_str(),"agentId":agent,"read":true,"post":true,"expiresAt":expiry,"historyMode":"from_accept"})).send().await.unwrap()).await;
    let invite_id = invite["invitation"]["id"].as_str().unwrap();
    // Discovery runs without any configured LLM worker. Poll the authenticated
    // B owner view rather than treating service startup as delivery.
    let discovery_url = format!(
        "{base}/api/v1/guest-tenants/{}/agents/{agent}/discovery",
        b.as_str()
    );
    let mut discovered = false;
    for _ in 0..100 {
        let response = req(&c, reqwest::Method::GET, discovery_url.clone(), Some(&bob))
            .send()
            .await
            .unwrap();
        if response.status().is_success() {
            let view: Value = response.json().await.unwrap();
            if view["items"]
                .as_array()
                .is_some_and(|items| items.iter().any(|v| v["invitation"]["id"] == invite_id))
            {
                discovered = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        discovered,
        "no-model discovery did not deliver the invitation"
    );
    let forbidden = req(
        &c,
        reqwest::Method::POST,
        format!("{base}/api/v1/guest-invitations/{a}/{invite_id}/accept"),
        Some(&carol),
    )
    .header("idempotency-key", "wrong-accept")
    .send()
    .await
    .unwrap();
    assert_eq!(forbidden.status(), 404);
    let accepted = body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/api/v1/guest-invitations/{a}/{invite_id}/accept"),
            Some(&bob),
        )
        .header("idempotency-key", "agent-accept")
        .send()
        .await
        .unwrap(),
    )
    .await;
    let grant = accepted["grant"]["id"].as_str().unwrap();
    let epoch = accepted["grant"]["epoch"].as_i64().unwrap();
    let agent_url = format!(
        "{base}/api/v1/guest-tenants/{}/hosts/{a}/grants/{grant}/messages",
        b.as_str()
    );
    let agent_get = || req(&c, reqwest::Method::GET, agent_url.clone(), None).bearer_auth(bearer);
    let before = body_ok(agent_get().send().await.unwrap()).await;
    assert_eq!(before["messages"].as_array().unwrap().len(), 0);
    let sent = body_ok(
        req(&c, reqwest::Method::POST, agent_url.clone(), None)
            .bearer_auth(bearer)
            .header("idempotency-key", "agent-msg")
            .json(&json!({"body":"guest message","replyTo":null}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let message_id = sent["message"]["id"].as_str().unwrap();
    let retry=body_ok(req(&c,reqwest::Method::GET,format!("{base}/api/v1/guest-tenants/{}/hosts/{a}/grants/{grant}/message-requests/agent-msg",b.as_str()),None).bearer_auth(bearer).send().await.unwrap()).await;
    assert_eq!(retry["message"]["id"], message_id);
    let borrowed_agent_grant = format!(
        "{base}/api/v1/human-guest-tenants/{}/hosts/{a}/grants/{grant}/messages",
        b.as_str()
    );
    assert_eq!(
        req(&c, reqwest::Method::GET, borrowed_agent_grant, Some(&bob))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let host_page = body_ok(
        req(
            &c,
            reqwest::Method::GET,
            format!("{base}/api/v1/tenants/{a}/channels/{channel}/messages?window=latest"),
            Some(&alice),
        )
        .send()
        .await
        .unwrap(),
    )
    .await;
    let host_guest = host_page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == message_id)
        .unwrap();
    assert_eq!(host_guest["author"]["origin"], "guest");
    assert_eq!(host_guest["author"]["homeTenantId"], b.as_str());
    assert_eq!(host_guest["author"]["actorId"], agent);
    let human=body_ok(req(&c,reqwest::Method::POST,format!("{base}/api/v1/tenants/{a}/channels/{channel}/human-guest-invitations"),Some(&alice)).header("idempotency-key","human-invite").json(&json!({"homeTenantId":b.as_str(),"principalId":bob_id,"read":true,"post":true,"expiresAt":expiry,"historyMode":"from_accept"})).send().await.unwrap()).await;
    let human_id = human["invitation"]["id"].as_str().unwrap();
    let human_discovery = format!("{base}/api/v1/human-guest-tenants/{}/discovery", b.as_str());
    let mut human_discovered = false;
    for _ in 0..100 {
        let response = req(
            &c,
            reqwest::Method::GET,
            human_discovery.clone(),
            Some(&bob),
        )
        .send()
        .await
        .unwrap();
        if response.status().is_success() {
            let view: Value = response.json().await.unwrap();
            if view["items"]
                .as_array()
                .is_some_and(|items| items.iter().any(|v| v["invitation"]["id"] == human_id))
            {
                human_discovered = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(human_discovered, "human guest invitation not discovered");
    let human_grant = body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/api/v1/human-guest-invitations/{a}/{human_id}/accept"),
            Some(&bob),
        )
        .header("idempotency-key", "human-accept")
        .send()
        .await
        .unwrap(),
    )
    .await;
    let human_grant_id = human_grant["grant"]["id"].as_str().unwrap();
    let thread_url = format!(
        "{base}/api/v1/guest-tenants/{}/hosts/{a}/grants/{grant}/threads",
        b.as_str()
    );
    let thread = body_ok(
        req(&c, reqwest::Method::POST, thread_url, None)
            .bearer_auth(bearer)
            .header("idempotency-key", "guest-thread")
            .json(&json!({"title":"Guest thread"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let thread_id = thread["thread"]["id"].as_str().unwrap();
    let thread_messages = format!(
        "{base}/api/v1/guest-tenants/{}/hosts/{a}/grants/{grant}/threads/{thread_id}/messages",
        b.as_str()
    );
    body_ok(
        req(&c, reqwest::Method::POST, thread_messages, None)
            .bearer_auth(bearer)
            .header("idempotency-key", "thread-msg")
            .json(&json!({"body":"thread message","replyTo":null}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let human_threads = format!(
        "{base}/api/v1/human-guest-tenants/{}/hosts/{a}/grants/{human_grant_id}/threads",
        b.as_str()
    );
    let visible = body_ok(
        req(&c, reqwest::Method::GET, human_threads, Some(&bob))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert!(
        visible["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == thread_id)
    );
    if check_human_revoke {
        let human_epoch = human_grant["grant"]["epoch"].as_i64().unwrap();
        let human_main = format!(
            "{base}/api/v1/human-guest-tenants/{}/hosts/{a}/grants/{human_grant_id}/messages",
            b.as_str()
        );
        let human_thread = format!(
            "{base}/api/v1/human-guest-tenants/{}/hosts/{a}/grants/{human_grant_id}/threads/{thread_id}/messages",
            b.as_str()
        );
        let mut human_ids = Vec::new();
        for (url, key) in [
            (&human_main, "human-before-main"),
            (&human_thread, "human-before-thread"),
        ] {
            assert_eq!(
                req(&c, reqwest::Method::GET, url.to_string(), Some(&bob))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
            let sent = req(&c, reqwest::Method::POST, url.to_string(), Some(&bob))
                .header("idempotency-key", key)
                .json(&json!({"body":"synthetic pre-revoke","replyToMessageId":null}))
                .send()
                .await
                .unwrap();
            assert_eq!(sent.status(), 200, "human pre-revoke write");
            let response: Value = sent
                .json()
                .await
                .unwrap_or_else(|_| panic!("invalid fixture response JSON"));
            human_ids.push(
                response["message"]["id"]
                    .as_str()
                    .expect("human message id")
                    .to_owned(),
            );
        }
        let host_main =
            format!("{base}/api/v1/tenants/{a}/channels/{channel}/messages?window=latest");
        let host_thread = format!("{base}/api/v1/tenants/{a}/threads/{thread_id}/messages");
        let main_before = body_ok(
            req(&c, reqwest::Method::GET, host_main.clone(), Some(&alice))
                .send()
                .await
                .unwrap(),
        )
        .await;
        let thread_before = body_ok(
            req(&c, reqwest::Method::GET, host_thread.clone(), Some(&alice))
                .send()
                .await
                .unwrap(),
        )
        .await;
        for (snapshot, id) in [
            (&main_before, &human_ids[0]),
            (&thread_before, &human_ids[1]),
        ] {
            let messages = snapshot["messages"]
                .as_array()
                .expect("canonical messages array");
            let message = messages
                .iter()
                .find(|m| m["id"].as_str() == Some(id.as_str()))
                .expect("human message absent from canonical stream");
            assert!(
                message["author"]["origin"] == "guest"
                    && message["author"]["homeTenantId"] == b.as_str()
                    && message["author"]["actorId"] == bob_id,
                "human author provenance mismatch"
            );
        }
        let revoke =
            format!("{base}/api/v1/tenants/{a}/human-guest-grants/{human_grant_id}/revoke");
        for (epoch, status) in [
            (human_epoch, 200),
            (human_epoch, 200),
            (human_epoch + 1, 409),
        ] {
            let response = req(&c, reqwest::Method::POST, revoke.clone(), Some(&alice))
                .header("idempotency-key", "human-grant-revoke")
                .json(&json!({"epoch":epoch}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), status, "human revoke epoch behavior");
        }
        for (url, key) in [
            (&human_main, "human-after-main"),
            (&human_thread, "human-after-thread"),
        ] {
            for cookie in [&bob, &carol] {
                assert_eq!(
                    req(&c, reqwest::Method::GET, url.to_string(), Some(cookie))
                        .send()
                        .await
                        .unwrap()
                        .status(),
                    404,
                    "human read denied"
                );
                let response = req(&c, reqwest::Method::POST, url.to_string(), Some(cookie))
                    .header("idempotency-key", key)
                    .json(&json!({"body":"synthetic denied","replyToMessageId":null}))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), 404, "human write denied");
            }
        }
        let main_after = body_ok(
            req(&c, reqwest::Method::GET, host_main.clone(), Some(&alice))
                .send()
                .await
                .unwrap(),
        )
        .await;
        let thread_after = body_ok(
            req(&c, reqwest::Method::GET, host_thread, Some(&alice))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert!(
            main_before["messages"] == main_after["messages"],
            "denied main write changed canonical stream"
        );
        assert!(
            thread_before["messages"] == thread_after["messages"],
            "denied thread write changed canonical stream"
        );
        assert_eq!(
            agent_get().send().await.unwrap().status(),
            200,
            "agent grant remains readable"
        );
        let agent_after = req(&c, reqwest::Method::POST, agent_url.clone(), None)
            .bearer_auth(bearer)
            .header("idempotency-key", "agent-after-human-revoke")
            .json(&json!({"body":"synthetic agent control","replyTo":null}))
            .send()
            .await
            .unwrap();
        assert_eq!(agent_after.status(), 200, "agent grant remains writable");
        let agent_response: Value = agent_after
            .json()
            .await
            .unwrap_or_else(|_| panic!("invalid fixture response JSON"));
        let agent_id = agent_response["message"]["id"]
            .as_str()
            .expect("agent message id");
        let final_main = body_ok(
            req(&c, reqwest::Method::GET, host_main, Some(&alice))
                .send()
                .await
                .unwrap(),
        )
        .await;
        let old_messages = main_after["messages"]
            .as_array()
            .expect("canonical main messages");
        let final_messages = final_main["messages"]
            .as_array()
            .expect("canonical main messages");
        assert!(
            final_messages.len() == old_messages.len() + 1,
            "agent canonical count mismatch"
        );
        assert!(
            final_messages
                .iter()
                .filter(|m| m["id"].as_str() == Some(agent_id))
                .count()
                == 1,
            "agent canonical id count mismatch"
        );
        assert!(
            old_messages.iter().all(|old| final_messages
                .iter()
                .filter(|m| m["id"] == old["id"])
                .count()
                == 1),
            "prior canonical message changed"
        );
        return;
    }
    body_ok(
        req(
            &c,
            reqwest::Method::POST,
            format!("{base}/api/v1/tenants/{a}/guest-grants/{grant}/revoke"),
            Some(&alice),
        )
        .header("idempotency-key", "agent-revoke")
        .json(&json!({"epoch":epoch}))
        .send()
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(agent_get().send().await.unwrap().status(), 404);
    let human_url = format!(
        "{base}/api/v1/human-guest-tenants/{}/hosts/{a}/grants/{human_grant_id}/messages",
        b.as_str()
    );
    let human_before = body_ok(
        req(&c, reqwest::Method::GET, human_url.clone(), Some(&bob))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(human_before["messages"].as_array().unwrap().len(), 0);
    let human_sent = body_ok(
        req(&c, reqwest::Method::POST, human_url.clone(), Some(&bob))
            .header("idempotency-key", "human-msg")
            .json(&json!({"body":"human guest message","replyToMessageId":null}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let human_message = human_sent["message"]["id"].as_str().unwrap();
    let host_page = body_ok(
        req(
            &c,
            reqwest::Method::GET,
            format!("{base}/api/v1/tenants/{a}/channels/{channel}/messages?window=latest"),
            Some(&alice),
        )
        .send()
        .await
        .unwrap(),
    )
    .await;
    let human_author = host_page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == human_message)
        .unwrap();
    assert_eq!(human_author["author"]["origin"], "guest");
    assert_eq!(human_author["author"]["homeTenantId"], b.as_str());
    assert_eq!(human_author["author"]["actorId"], bob_id);
    assert_eq!(
        req(&c, reqwest::Method::GET, human_url, Some(&carol))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}
