//! Real two-organization Host configuration and worker lifetime fixture.

use super::{Dispatch, GithubPublisher};
use crate::{HostConfig, worker::WorkerConfig};
use axum::http::header;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    sync::atomic::Ordering,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn private(path: &std::path::Path, value: &str) {
    std::fs::write(path, value).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
async fn ok(response: reqwest::Response) -> Value {
    assert!(
        response.status().is_success(),
        "fixture HTTP status {}",
        response.status()
    );
    response.json().await.unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_two_tenant_host_webhook_automatically_creates_maintenance_task() {
    tokio::time::timeout(Duration::from_secs(90), fixture())
        .await
        .expect("fixture timed out");
}
async fn fixture() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let origin = "https://fixture.test";
    let secret = "synthetic-test-secret-thirty-two-bytes";
    let config = HostConfig::new(origin).unwrap();
    let status = initialize_new(
        &root,
        crate::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@fixture.invalid",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Source",
            organization_slug: "source",
        },
    )
    .await
    .unwrap();
    let source = status.tenant_id.unwrap();
    let principal = status.owner_id.unwrap();
    let h = open_ready(&root).await.unwrap();
    let source_id = TenantId::parse(&source).unwrap();
    let source_member = h
        .tenants
        .membership_id(&principal, &source_id)
        .await
        .unwrap();
    let (_, source_rt) = h.tenants.resolve(&principal, &source_id).await.unwrap();
    let source_actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: source_member.clone(),
        session_ref: None,
    };
    let source_channel = source_rt
        .collaboration()
        .unwrap()
        .create_channel(&source_actor, "product-source", "Source")
        .unwrap()
        .channel_id;
    drop(h);
    let first = crate::router(root.clone(), web.clone(), secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, first).await.unwrap() });
    let c = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let login = c
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .json(&json!({"email":"owner@fixture.invalid","password":"SyntheticPassword123!"}))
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
    let org = ok(c
        .post(format!("{base}/auth/organization/create"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({"name":"Maintenance","slug":"maintenance"}))
        .send()
        .await
        .unwrap())
    .await;
    let organization = org["id"].as_str().unwrap();
    let tenant = ok(c
        .post(format!("{base}/api/v1/organizations/{organization}/tenant"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap())
    .await;
    let maintenance = tenant["tenantId"].as_str().unwrap().to_owned();
    assert_ne!(source, maintenance);
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let agent = ok(c.post(format!("{base}/api/v1/tenants/{source}/agents")).header(header::HOST,"fixture.test").header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&json!({"name":"Fixture coordinator","expiresAt":expiry,"capabilities":["channel.read","channel.post","task.create","task.dispatch"]})).send().await.unwrap()).await;
    let agent_id = agent["agent"]["id"]
        .as_str()
        .or_else(|| agent["id"].as_str())
        .unwrap()
        .to_owned();
    let agent_token = agent["token"].as_str().unwrap();
    let agent_file = dir.path().join("agent");
    private(&agent_file, agent_token);
    let model_file = dir.path().join("model");
    private(&model_file, "synthetic-model-key");
    let github_file = dir.path().join("github");
    private(&github_file, "synthetic-github-key");
    let webhook_file = dir.path().join("webhook");
    private(&webhook_file, "synthetic-webhook-key");
    let h = open_ready(&root).await.unwrap();
    let maintenance_id = TenantId::parse(&maintenance).unwrap();
    let maint_member = h
        .tenants
        .membership_id(&principal, &maintenance_id)
        .await
        .unwrap();
    let (_, maint_rt) = h
        .tenants
        .resolve(&principal, &maintenance_id)
        .await
        .unwrap();
    let maint_actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: maint_member.clone(),
        session_ref: None,
    };
    let maint_chat = maint_rt.collaboration().unwrap();
    let public = maint_chat
        .create_channel(&maint_actor, "product-public", "Public")
        .unwrap()
        .channel_id;
    let security = maint_chat
        .create_channel(&maint_actor, "product-security", "Security")
        .unwrap()
        .channel_id;
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent_id.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: source_member.clone(),
        session_ref: None,
    };
    source_rt
        .collaboration()
        .unwrap()
        .set_member(&source_actor, &source_channel, &agent_actor, "member", true)
        .unwrap();
    drop(h);
    server.abort();
    let _ = server.await;
    let json_config = json!({"version":1,"enabled":true,"pollSeconds":1,
        "bindings":[{"tenant":source,"channel":source_channel,"principal":principal,"memberInstance":source_member,"agent":agent_id,"modelRef":"opencode-go","model":"synthetic","instructions":"fixture","maxSteps":1,"maxTools":0,"budgetMs":30000,"agentSecret":{"kind":"file","path":agent_file},"modelSecret":{"kind":"file","path":model_file}}],
        "subscriptions":[{"id":"github","tenant":source,"channel":source_channel,"principal":principal,"provider":"github","repositoryId":42,"installationId":null,"organizationId":null,"teamId":null,"secret":{"kind":"file","path":webhook_file}}],
        "feedbackBindings":[{"tenant":source,"channel":source_channel,"repositoryOwner":"fixture-owner","repositoryName":"fixture-repo","repositoryId":42,"revision":"revision-1","reviewRequired":true,"githubSecret":{"kind":"file","path":github_file}}],
        "productFeedbackBindings":[{"sourceTenant":source,"sourceChannel":source_channel,"maintenanceTenant":maintenance,"maintenanceChannel":public,"securityChannel":security,"maintainerPrincipal":principal,"maintainerMembership":maint_member,"maxPerDay":3,"maxBytesPerDay":10000,"releaseReceipt":dir.path().join("release.json"),"verificationReceipt":dir.path().join("verification.json"),"securityAudience":[{"principal":principal,"membership":maint_member,"role":"owner"}]}]});
    let path = dir.path().join("worker.json");
    private(&path, &json_config.to_string());
    let loaded = WorkerConfig::load(&path).unwrap();
    let loaded_again = loaded.clone();
    let target = loaded.feedback_bindings[0].publication_binding().target;
    assert_eq!(
        (
            target.owner.as_str(),
            target.repo.as_str(),
            target.repository_id,
            target.revision.as_str()
        ),
        ("fixture-owner", "fixture-repo", 42, "revision-1")
    );
    // Create a real source receipt and exact human approval before starting the
    // production dispatcher; only the publisher transport is replaced locally.
    use pharos_server::{
        feedback::{Actor, Ledger, SecurityClass, Submission},
        human_requests::{Answer, OptionItem, Source, Spec},
    };
    use pharos_server_http::server_identity::tenant_bridge::{
        BetterAuthSessions, IdentityTenantBridge,
    };
    let handles = open_ready(&root).await.unwrap();
    let auth = pharos_server::identity::build_auth(
        crate::auth_config(secret.into(), &HostConfig::new(origin).unwrap()),
        &handles.identity,
    )
    .await
    .unwrap();
    let policy = crate::feedback_runtime::FeedbackRuntime {
        entries: loaded.feedback_bindings.clone(),
        bridge: std::sync::Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth),
            tenants: handles.tenants,
        }),
    };
    let source_thread = source_rt
        .collaboration()
        .unwrap()
        .create_thread(&source_actor, "review", &source_channel, "Review")
        .unwrap()
        .thread_id;
    let feedback_actor = Actor {
        kind: "user".into(),
        id: principal.clone(),
        owner: principal.clone(),
        membership: source_member.clone(),
    };
    let mut ledger = Ledger::open(&source_rt).unwrap();
    let receipt = ledger
        .submit(
            &policy,
            &feedback_actor,
            &source_channel,
            &target,
            "fixture-submit",
            &Submission {
                security_class: SecurityClass::PublicFeedback,
                title: "Synthetic issue".into(),
                body: "Synthetic details".into(),
                source_thread: None,
                review_thread: Some(source_thread.clone()),
                return_to_thread: false,
            },
        )
        .unwrap();
    let payload = ledger.review_payload(&source_channel, &receipt.id).unwrap();
    let source_ref = Source {
        kind: "feedback".into(),
        id: receipt.id.clone(),
        revision: target.revision.clone(),
        hash: hex::encode(&payload.payload_hash),
    };
    let spec = Spec {
        kind: "approval".into(),
        question: "Review the complete feedback and publication target before deciding.".into(),
        options: vec![
            OptionItem {
                id: "approve".into(),
                label: "Approve".into(),
            },
            OptionItem {
                id: "reject".into(),
                label: "Reject".into(),
            },
        ],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    let request = source_rt
        .create_human_request(
            &source_actor,
            &source_channel,
            &source_thread,
            &format!(
                "feedback-review-{}-{}",
                receipt.id,
                hex::encode(&payload.payload_hash)
            ),
            &spec,
            &source_ref,
        )
        .unwrap();
    ledger
        .record_review_view(
            &receipt.id,
            &request.id,
            &principal,
            &source_member,
            &payload.payload_hash,
        )
        .unwrap();
    source_rt
        .decide_human_request(
            &source_actor,
            &source_channel,
            &request.id,
            request.revision,
            "approve",
            &Answer {
                option_id: Some("approve".into()),
                text: None,
            },
        )
        .unwrap();
    drop(ledger);
    let (publisher_url, publisher_calls, publisher_thread) = local_publisher();
    let publisher = GithubPublisher::test_endpoint(publisher_url);
    let result = publisher
        .dispatch_ready(&source_rt, &policy, 1)
        .await
        .unwrap();
    assert_eq!(result[0].1, Dispatch::Published);
    publisher_thread.join().unwrap();
    assert_eq!(publisher_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        Ledger::open(&source_rt)
            .unwrap()
            .get(&policy, &feedback_actor, &source_channel, &receipt.id)
            .unwrap()
            .issue_number,
        Some(4)
    );
    let mut config = HostConfig::new(origin).unwrap();
    config.scripted_worker = true;
    config.worker = Some(loaded);
    let cancel = config.worker_cancelled.clone();
    let task = config.product_feedback_task.clone();
    let owner = crate::host_lifecycle::HostLifecycle::from_config(&config);
    let host = crate::router(root.clone(), web.clone(), secret.into(), config)
        .await
        .unwrap();
    assert!(task.lock().unwrap().is_some());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_base = format!("http://{}", listener.local_addr().unwrap());
    let host_server = tokio::spawn(async move { axum::serve(listener, host).await.unwrap() });
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let raw = br#"{"action":"opened","repository":{"id":42},"issue":{"number":4}}"#;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-key").unwrap();
    mac.update(raw);
    let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    let webhook = format!("{host_base}/webhooks/github/github");
    let bad = c
        .post(&webhook)
        .header(header::HOST, "fixture.test")
        .header("x-github-delivery", "bad-signature")
        .header("x-github-event", "issues")
        .header("x-hub-signature-256", format!("sha256={}", "00".repeat(32)))
        .body(raw.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 403);
    let foreign = br#"{"action":"opened","repository":{"id":99},"issue":{"number":4}}"#;
    let mut foreign_mac = Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-key").unwrap();
    foreign_mac.update(foreign);
    let rejected = c
        .post(&webhook)
        .header(header::HOST, "fixture.test")
        .header("x-github-delivery", "foreign-repository")
        .header("x-github-event", "issues")
        .header(
            "x-hub-signature-256",
            format!(
                "sha256={}",
                hex::encode(foreign_mac.finalize().into_bytes())
            ),
        )
        .body(foreign.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), 403);
    assert!(maint_chat.tasks(&maint_actor, &public).unwrap().is_empty());
    let send = || {
        c.post(format!("{host_base}/webhooks/github/github"))
            .header(header::HOST, "fixture.test")
            .header("x-github-delivery", "fixture-delivery")
            .header("x-github-event", "issues")
            .header("x-hub-signature-256", &signature)
            .body(raw.as_slice())
    };
    assert_eq!(send().send().await.unwrap().status(), 200);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if !maint_chat.tasks(&maint_actor, &public).unwrap().is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "background product task not created"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(maint_chat.tasks(&maint_actor, &public).unwrap().len(), 1);
    let product_config = pharos_server::product_feedback::Config {
        maintenance_tenant: maintenance.clone(),
        maintenance_channel: public.clone(),
        security_channel: security.clone(),
        target: target.clone(),
        max_per_day: 3,
        max_bytes_per_day: 10000,
        evidence_files: pharos_server::product_feedback::FixedEvidenceFiles {
            release_receipt: dir.path().join("release.json"),
            verification_receipt: dir.path().join("verification.json"),
        },
    };
    let (task_channel, task_thread) = pharos_server::product_feedback::current_task_ref(
        &source_rt,
        &source_channel,
        &receipt.id,
        &product_config,
    )
    .unwrap()
    .expect("receipt must correlate to a canonical task");
    assert_eq!(task_channel, public);
    maint_chat
        .task(&maint_actor, &task_channel, &task_thread)
        .unwrap();
    assert_eq!(send().send().await.unwrap().status(), 200);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(maint_chat.tasks(&maint_actor, &public).unwrap().len(), 1);
    assert_eq!(publisher_calls.load(Ordering::SeqCst), 2);
    assert!(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).is_err());
    let mut competing = HostConfig::new(origin).unwrap();
    competing.worker = Some(loaded_again.clone());
    competing.scripted_worker = true;
    let denied = crate::router(root.clone(), web.clone(), secret.into(), competing).await;
    assert!(matches!(denied, Err(ref e) if e.to_string() == "owner operation store unavailable"), "unexpected competing-host result: {}", denied.as_ref().err().map(|e| e.to_string()).unwrap_or_else(|| "started successfully".into()));
    assert_eq!(crate::worker_lease::WorkerLease::acquire(&root).err(), Some("configured worker already running"));
    cancel.store(true, Ordering::Release);
    host_server.abort();
    let _ = host_server.await;
    owner.cancel_and_wait().await.unwrap();
    let mut acquired = false;
    for _ in 0..50 {
        if pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).is_ok() {
            acquired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(acquired, "worker lease did not release after shutdown");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let mut restarted = HostConfig::new(origin).unwrap();
    restarted.scripted_worker = true;
    restarted.worker = Some(loaded_again);
    let restart_cancel = restarted.worker_cancelled.clone();
    let restart_owner = crate::host_lifecycle::HostLifecycle::from_config(&restarted);
    let restarted = crate::router(root.clone(), web, secret.into(), restarted)
        .await
        .unwrap();
    restart_cancel.store(true, Ordering::Release);
    drop(restarted);
    restart_owner.cancel_and_wait().await.unwrap();
}

// Stub accepts exactly repository lookup and issue creation; it retains no body.
fn local_publisher() -> (
    String,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = count.clone();
    let handle = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        for phase in 0..2 {
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "local publisher timed out"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("local publisher accept failed: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let n = stream.read(&mut buffer).unwrap_or(0);
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(i) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&bytes[..i]);
                    let len = h
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|n| n.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= i + 4 + len {
                        break;
                    }
                }
            }
            let line = bytes.split(|b| *b == b'\n').next().unwrap();
            if phase == 0 {
                assert!(line.starts_with(b"GET /repos/fixture-owner/fixture-repo "));
            } else {
                assert!(line.starts_with(b"POST /repos/fixture-owner/fixture-repo/issues "));
            }
            observed.fetch_add(1, Ordering::SeqCst);
            let body = if phase == 0 {
                r#"{"id":42}"#
            } else {
                r#"{"number":4,"html_url":"https://github.com/fixture-owner/fixture-repo/issues/4","node_id":"node"}"#
            };
            write!(stream,"HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", if phase == 0 { "200 OK" } else { "201 Created" }, body.len(), body).unwrap();
        }
    });
    (format!("http://{address}"), count, handle)
}
