//! Real two-organization Host configuration and worker lifetime fixture.
#[path = "combined_web_native_security_fixture.rs"]
mod combined_web_native_security_fixture;
#[path = "product_feedback_second_reviewer_test.rs"]
mod second_reviewer;
#[path = "real_model_node_chain_test.rs"]
mod real_model_node_chain_test;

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
struct FixtureNode(std::process::Child);
impl FixtureNode {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }
}
impl Drop for FixtureNode {
    fn drop(&mut self) { self.stop(); }
}
struct BrowserCleanup {
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    tasks: Vec<tokio::task::AbortHandle>,
}
impl Drop for BrowserCleanup {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel { cancel.store(true, Ordering::Release); }
        for task in &self.tasks { task.abort(); }
    }
}

struct LifecycleCleanup {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    gates: Vec<std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
    stub: Option<tokio::task::AbortHandle>,
}
impl Drop for LifecycleCleanup {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        for gate in &self.gates {
            let (lock, cv) = &**gate;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }
        if let Some(stub) = &self.stub { stub.abort(); }
    }
}

// JSON array of {"path": absolute path, "sha256": lowercase hex}; generated
// externally with private mode. Dist must enumerate every file and no symlinks.
fn verify_browser_manifest(path: &std::path::Path, dist: Option<&std::path::Path>) -> String {
    use sha2::Digest;
    use std::os::unix::fs::PermissionsExt;
    fn walk(dir: &std::path::Path, found: &mut std::collections::HashSet<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap(); let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            assert!(!meta.file_type().is_symlink());
            if meta.is_dir() { walk(&path, found); }
            else { assert!(meta.is_file()); assert!(found.insert(path.canonicalize().unwrap())); }
        }
    }
    let meta = std::fs::symlink_metadata(path).unwrap();
    assert!(path.is_absolute() && meta.is_file() && !meta.file_type().is_symlink());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let bytes = std::fs::read(path).unwrap();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
    assert!(!rows.is_empty());
    let mut listed = std::collections::HashSet::new();
    for row in rows {
        let file = std::path::PathBuf::from(row["path"].as_str().unwrap());
        assert!(file.is_absolute());
        let meta = std::fs::symlink_metadata(&file).unwrap();
        assert!(meta.is_file() && !meta.file_type().is_symlink());
        let canonical = file.canonicalize().unwrap();
        if let Some(root) = dist { assert!(canonical.starts_with(root)); }
        assert!(listed.insert(canonical));
        let actual = format!("{:x}", sha2::Sha256::digest(std::fs::read(file).unwrap()));
        assert_eq!(Some(actual.as_str()), row["sha256"].as_str());
    }
    if let Some(root) = dist { let mut actual = std::collections::HashSet::new(); walk(root, &mut actual); assert_eq!(listed, actual); }
    format!("{:x}", sha2::Sha256::digest(bytes))
}
async fn ok(response: reqwest::Response) -> Value {
    assert!(
        response.status().is_success(),
        "fixture HTTP status {}",
        response.status()
    );
    response.json().await.unwrap()
}
async fn record_wire(records: &mut Vec<Value>, operation: &str, request: Value, response: reqwest::Response) -> Value {
    let status=response.status().as_u16();
    let cache=response.headers().get(header::CACHE_CONTROL).and_then(|v|v.to_str().ok()).map(str::to_owned);
    assert_eq!(cache.as_deref(), Some("no-store"));
    let body:Value=response.json().await.unwrap();
    assert!(body["error"]["code"].is_string());
    records.push(json!({"operationId":operation,"status":status,"cacheControl":cache,"request":request,"response":body}));
    body
}
#[test]
fn fixture_future_size_diagnostic() {
    let future = fixture(false, false, false, 1);
    let bytes = std::mem::size_of_val(&future);
    assert!(bytes > 0);
    eprintln!("FIXTURE_FUTURE_BYTES={bytes}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_configured_host_feedback_runs_node_and_returns_fix_ready() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 0))
        .await
        .expect("fixture timed out");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit isolated browser evidence fixture"]
async fn browser_pending_product_feedback_evidence() {
    fixture(true, false, false, 0).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit isolated browser feedback fixture"]
async fn browser_feedback_review_thread_fixture() {
    fixture(true, false, true, 0).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn release_ack_write_failure_retries_in_same_runtime() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, true, false, 0))
        .await.expect("fixture timed out");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_shutdown_waits_for_real_worker_and_feedback_passes() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 1)).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_start_recovers_interrupted_approved_publication_without_resend() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 2)).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_startup_failure_joins_inflight_real_workers() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 3)).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_feedback_store_failure_prevents_publisher_start() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 4)).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_feedback_recovery_busy_fails_closed_then_recovers() {
    tokio::time::timeout(Duration::from_secs(180), fixture(false, false, false, 6)).await.unwrap();
}
async fn fixture(browser: bool, ack_fault: bool, feedback_browser: bool, lifecycle: u8) {
    let browser_parent = if browser {
        let path = std::path::PathBuf::from(std::env::var_os("PHAROS_BROWSER_FIXTURE_ROOT").expect("fixture root required"));
        assert!(path.is_absolute() && path.is_dir());
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.file_type().is_symlink() && metadata.permissions().mode() & 0o077 == 0);
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0, "fixture root must be empty");
        Some(path.canonicalize().unwrap())
    } else { None };
    let dir = match browser_parent.as_ref() {
        Some(parent) => tempfile::Builder::new().prefix("host-").tempdir_in(parent).unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = if browser {
        let dist = std::path::PathBuf::from(std::env::var_os("PHAROS_BROWSER_DIST").expect("dist required")).canonicalize().unwrap();
        assert!(dist.join("index.html").is_file());
        dist
    } else {
        let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "fixture").unwrap();
        web
    };
    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_authority = host_listener.local_addr().unwrap().to_string();
    let host_origin = format!("http://{host_authority}");
    let origin = host_origin.as_str();
    use std::io::Read as _;
    let random = || { let mut bytes = [0u8; 32]; std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut bytes).unwrap(); hex::encode(bytes) };
    let secret_value = if browser { random() } else { "synthetic-test-secret-thirty-two-bytes".into() };
    let password_value = if browser { random() } else { "SyntheticPassword123!".into() };
    let reviewer_password = if browser { random() } else { "Synthetic-reviewer-password-42!".into() };
    let secret = secret_value.as_str();
    if browser { private(&dir.path().join("owner-password"), &password_value); private(&dir.path().join("reviewer-password"), &reviewer_password); }
    let config = HostConfig::local_loopback(origin).unwrap();
    let status = initialize_new(
        &root,
        crate::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@fixture.invalid",
            name: "Owner",
            password: &password_value,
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
        .header(header::HOST, &host_authority)
        .header(header::ORIGIN, origin)
        .json(&json!({"email":"owner@fixture.invalid","password":password_value}))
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
        .header(header::HOST, &host_authority)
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
        .header(header::HOST, &host_authority)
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
    let agent = ok(c.post(format!("{base}/api/v1/tenants/{source}/agents")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&json!({"name":"Fixture coordinator","expiresAt":expiry,"capabilities":["channel.read","channel.post","task.create","task.dispatch"]})).send().await.unwrap()).await;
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
    let maint_agent = ok(c.post(format!("{base}/api/v1/tenants/{maintenance}/agents")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&json!({"name":"Maintenance coordinator","expiresAt":expiry,"capabilities":["channel.read","task.dispatch"]})).send().await.unwrap()).await;
    let maint_agent_id = maint_agent["agent"]["id"]
        .as_str()
        .or_else(|| maint_agent["id"].as_str())
        .unwrap()
        .to_owned();
    let maint_agent_file = dir.path().join("maintenance-agent");
    private(&maint_agent_file, maint_agent["token"].as_str().unwrap());
    let maint_agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: maint_agent_id.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: maint_member.clone(),
        session_ref: None,
    };
    maint_chat
        .set_member(&maint_actor, &public, &maint_agent_actor, "member", true)
        .unwrap();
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
        "bindings":[{"tenant":source,"channel":source_channel,"principal":principal,"memberInstance":source_member,"agent":agent_id,"modelRef":"opencode-go","model":"synthetic","instructions":"fixture","maxSteps":1,"maxTools":0,"budgetMs":30000,"agentSecret":{"kind":"file","path":agent_file},"modelSecret":{"kind":"file","path":model_file}},
        {"tenant":maintenance,"channel":public,"principal":principal,"memberInstance":maint_member,"agent":maint_agent_id,"modelRef":"opencode-go","model":"synthetic","instructions":"fixture","maxSteps":8,"maxTools":5,"budgetMs":30000,"agentSecret":{"kind":"file","path":maint_agent_file},"modelSecret":{"kind":"file","path":model_file}}],
        "subscriptions":[{"id":"github","tenant":source,"channel":source_channel,"principal":principal,"provider":"github","repositoryId":42,"installationId":null,"organizationId":null,"teamId":null,"secret":{"kind":"file","path":webhook_file}}],
        "feedbackBindings":[{"tenant":source,"channel":source_channel,"repositoryOwner":"fixture-owner","repositoryName":"fixture-repo","repositoryId":42,"revision":"revision-1","reviewRequired":true,"githubSecret":{"kind":"file","path":github_file},"returnAgentId":agent_id,"returnAgentSecret":{"kind":"file","path":agent_file}}],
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
    if feedback_browser {
        Box::pin(async {
        assert!(source_rt.collaboration().unwrap().threads(&source_actor, &source_channel).unwrap().is_empty());
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        let observed_probes = probes.clone();
        let stub = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let observed = observed.clone();
            let observed_probes = observed_probes.clone();
            async move {
                if uri.path() == "/fixture-probe" { observed_probes.fetch_add(1, Ordering::SeqCst); }
                else { observed.fetch_add(1, Ordering::SeqCst); }
                axum::http::StatusCode::FORBIDDEN
            }
        });
        let stub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub_url = format!("http://{}", stub_listener.local_addr().unwrap());
        let stub_task = tokio::spawn(async move { axum::serve(stub_listener, stub).await.unwrap() });
        let mut cleanup = BrowserCleanup { cancel: None, tasks: vec![stub_task.abort_handle()] };
        let publisher = std::sync::Arc::new(GithubPublisher::test_endpoint(stub_url));
        publisher.probe_transport().await.unwrap();
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let polls = publisher.poll_counter();
        let before = polls.load(Ordering::SeqCst);
        let mut browser_config = HostConfig::local_loopback(origin).unwrap();
        browser_config.worker = Some(loaded);
        browser_config.test_model_factory = Some(std::sync::Arc::new(|_, _| {
            Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
        }));
        browser_config.test_feedback_publisher = Some(publisher);
        let cancel = browser_config.worker_cancelled.clone();
        cleanup.cancel = Some(cancel.clone());
        let browser_owner = crate::host_lifecycle::HostLifecycle::from_config(&browser_config);
        let browser_host = crate::router(root.clone(), web.clone(), secret.into(), browser_config).await.unwrap();
        let browser_server = tokio::spawn(async move { axum::serve(host_listener, browser_host).await.unwrap() });
        cleanup.tasks.push(browser_server.abort_handle());
        // This counter belongs to the exact publisher installed in this Host.
        let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while polls.load(Ordering::SeqCst) <= before {
            assert!(tokio::time::Instant::now() < poll_deadline, "feedback scheduler did not poll injected publisher");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // Readiness is backed by actual authenticated config and empty thread reads.
        let prefix = format!("{host_origin}/api/v1/tenants/{source}/channels/{source_channel}");
        let config_response = c.get(format!("{prefix}/feedback/config")).header(header::COOKIE, &cookie).send().await.unwrap();
        assert_eq!(config_response.status(), 200);
        let configured: Value = config_response.json().await.unwrap();
        assert_eq!(configured["configured"]["reviewRequired"], true);
        assert_eq!(configured["configured"]["revision"], "revision-1");
        let browser_parent = browser_parent.as_ref().unwrap();
        use sha2::Digest;
        let executable = std::env::current_exe().unwrap();
        let source_manifest = std::path::PathBuf::from(std::env::var_os("PHAROS_BROWSER_SOURCE_MANIFEST").expect("source manifest required"));
        let dist_manifest = std::path::PathBuf::from(std::env::var_os("PHAROS_BROWSER_DIST_MANIFEST").expect("dist manifest required"));
        let source_manifest_hash = verify_browser_manifest(&source_manifest, None);
        let dist_manifest_hash = verify_browser_manifest(&dist_manifest, Some(&web));
        let manifest = json!({"origin":host_origin,"pid":std::process::id(),"tenantId":source,
            "channelId":source_channel,"ownerEmail":"owner@fixture.invalid",
            "ownerPasswordFile":dir.path().join("owner-password"),"stopFile":browser_parent.join("stop"),
            "expiresAfterSeconds":900,"testBinarySha256":format!("{:x}", sha2::Sha256::digest(std::fs::read(executable).unwrap())),
            "sourceManifest":source_manifest,"sourceManifestSha256":source_manifest_hash,
            "distManifest":dist_manifest,"distManifestSha256":dist_manifest_hash,
            "publisherStubPositiveControl":true,"syntheticUpstream":true});
        private(&browser_parent.join("fixture.json"), &manifest.to_string());
        println!("BROWSER_FIXTURE_READY");
        let until = tokio::time::Instant::now() + Duration::from_secs(900);
        while !browser_parent.join("stop").exists() && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert!(browser_parent.join("stop").exists(), "fixture timed out without stop signal");
        // Include a completed scheduler pass after the browser's stop signal.
        let after_stop = polls.load(Ordering::SeqCst);
        let post_stop_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while polls.load(Ordering::SeqCst) <= after_stop {
            assert!(tokio::time::Instant::now() < post_stop_deadline, "no completed feedback pass after stop signal");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        cancel.store(true, Ordering::Release);
        browser_server.abort();
        let _ = browser_server.await;
        browser_owner.cancel_and_wait().await.unwrap();
        // Lease reacquisition is an additional check after joining all workers.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(lease) = crate::worker_lease::WorkerLease::acquire(&root) { drop(lease); break; }
            assert!(tokio::time::Instant::now() < deadline, "worker lease not released");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "unexpected publisher network call");
        assert_eq!(probes.load(Ordering::SeqCst), 1, "unexpected publisher probe count");
        assert_eq!(verify_browser_manifest(&source_manifest, None), source_manifest_hash);
        assert_eq!(verify_browser_manifest(&dist_manifest, Some(&web)), dist_manifest_hash);
        stub_task.abort();
        let _ = stub_task.await;
        }).await;
        return;
    }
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
        crate::auth_config(secret.into(), &HostConfig::local_loopback(origin).unwrap()),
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
                source_thread: Some(source_thread.clone()),
                review_thread: Some(source_thread.clone()),
                return_to_thread: true,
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
    if lifecycle == 5 {
        Box::pin(async {
        use std::sync::{Arc, atomic::AtomicUsize};
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let control = std::path::PathBuf::from(std::env::var_os("PHAROS_TEST_SIGTERM_CONTROL").unwrap());
        let mut cfg = HostConfig::local_loopback(origin).unwrap();
        cfg.worker = Some(loaded_again.clone());
        cfg.test_feedback_publisher = Some(Arc::new(GithubPublisher::test_endpoint("http://127.0.0.1:1".into())));
        let count = Arc::new(AtomicUsize::new(0));
        let worker_control = control.clone();
        cfg.test_model_factory = Some(Arc::new(move |_, _| {
            let index = count.fetch_add(1, Ordering::SeqCst);
            assert!(index < 2, "unexpected model factory invocation");
            file_gate(&worker_control, &format!("model-{index}"), "release-model");
            Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
        }));
        let feedback_control = control.clone();
        cfg.test_feedback_pass_gate = Some(Arc::new(move || {
            file_gate(&feedback_control, "feedback", "release-feedback");
        }));
        let lifecycle_owner = crate::host_lifecycle::HostLifecycle::from_config(&cfg);
        let host = crate::router(root.clone(), web.clone(), secret.into(), cfg).await.unwrap();
        // Marker means address is known, NOT that handlers are installed. Parent
        // additionally requires HTTP 200 from /health before sending SIGTERM.
        let mut origin_file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(control.join("origin.tmp")).unwrap();
        origin_file.write_all(host_origin.as_bytes()).unwrap();
        drop(origin_file);
        std::fs::rename(control.join("origin.tmp"), control.join("origin")).unwrap();
        crate::host_lifecycle::serve_host(host_listener, host, lifecycle_owner).await.unwrap();
        let row = Ledger::open(&source_rt).unwrap().get(&policy, &feedback_actor, &source_channel, &receipt.id).unwrap();
        // Feedback never passed the dispatch gate, so no external effect was begun.
        assert_eq!(row.state, "accepted");
        let result = json!({"receiptId": receipt.id, "state": row.state});
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(control.join("receipt.json")).unwrap();
        f.write_all(serde_json::to_string(&result).unwrap().as_bytes()).unwrap();
        }).await;
        return;
    }
    if lifecycle == 4 {
        Box::pin(async {
        use std::sync::Arc;
        // Corrupt only the temporary feedback schema; no approval or result is fabricated.
        source_rt.open_database().unwrap().execute_batch("CREATE TABLE fb_test_foreign(value INTEGER)").unwrap();
        let publisher = Arc::new(GithubPublisher::test_endpoint("http://127.0.0.1:1".into()));
        let polls = publisher.poll_counter();
        let mut cfg = HostConfig::local_loopback(origin).unwrap();
        let mut broken = loaded_again.clone();
        broken.product_feedback_bindings.clear();
        cfg.worker = Some(broken);
        cfg.test_feedback_publisher = Some(publisher);
        cfg.test_model_factory = Some(Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
        let tasks = cfg.worker_tasks.clone();
        let result = crate::router(root.clone(), web.clone(), secret.into(), cfg).await;
        assert!(matches!(result, Err(ref e) if e.to_string() == "feedback store unavailable"));
        assert_eq!(polls.load(Ordering::SeqCst), 0);
        assert!(tasks.lock().unwrap().is_empty());
        crate::worker_lease::WorkerLease::acquire(&root).unwrap();
        println!("HOST_FEEDBACK_FAIL_CLOSED: invalid temporary store prevented publisher start");
        }).await;
        return;
    }
    if lifecycle == 3 {
        Box::pin(async {
        use std::sync::{Arc, Mutex, Condvar, atomic::AtomicUsize};
        let worker_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let preflight_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_entered = Arc::new(AtomicUsize::new(0));
        let preflight_entered = Arc::new(AtomicUsize::new(0));
        let mut cfg = HostConfig::local_loopback(origin).unwrap();
        let mut invalid = loaded_again.clone();
        invalid.feedback_bindings[0].github_secret = crate::worker::SecretRef::File { path: dir.path().join("missing-feedback-token").to_string_lossy().into_owned() };
        cfg.worker = Some(invalid);
        cfg.test_feedback_publisher = Some(Arc::new(GithubPublisher::test_endpoint("http://127.0.0.1:1".into())));
        let _cleanup = LifecycleCleanup { cancel: cfg.worker_cancelled.clone(), gates: vec![worker_gate.clone(), preflight_gate.clone()], stub: None };
        let wg = worker_gate.clone(); let we = worker_entered.clone();
        cfg.test_model_factory = Some(Arc::new(move |_, _| {
            we.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*wg;
            let (ready, timeout) = cv.wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(30), |v| !*v).unwrap();
            assert!(*ready && !timeout.timed_out());
            Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
        }));
        let pg = preflight_gate.clone(); let pe = preflight_entered.clone();
        cfg.test_feedback_preflight_gate = Some(Arc::new(move || {
            pe.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*pg;
            let (ready, timeout) = cv.wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(30), |v| !*v).unwrap();
            assert!(*ready && !timeout.timed_out());
        }));
        let cancel = cfg.worker_cancelled.clone(); let tasks = cfg.worker_tasks.clone();
        let root_for_start = root.clone(); let web_for_start = web.clone(); let secret_for_start = secret.to_owned();
        let startup = tokio::spawn(async move { crate::router(root_for_start, web_for_start, secret_for_start, cfg).await });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while worker_entered.load(Ordering::SeqCst) < 2 || preflight_entered.load(Ordering::SeqCst) < 1 {
            assert!(tokio::time::Instant::now() < deadline, "real workers or feedback preflight did not enter");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        { let (lock, cv) = &*preflight_gate; *lock.lock().unwrap() = true; cv.notify_all(); }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !cancel.load(Ordering::Acquire) { assert!(tokio::time::Instant::now() < deadline, "failure did not cancel workers"); tokio::time::sleep(Duration::from_millis(20)).await; }
        assert!(!startup.is_finished(), "startup returned while worker passes were gated");
        { let (lock, cv) = &*worker_gate; *lock.lock().unwrap() = true; cv.notify_all(); }
        let failure = tokio::time::timeout(Duration::from_secs(10), startup).await.unwrap().unwrap();
        assert!(matches!(failure, Err(ref e) if e.to_string() == "private file unavailable"));
        assert!(tasks.lock().unwrap().is_empty());
        crate::worker_lease::WorkerLease::acquire(&root).unwrap();
        println!("HOST_STARTUP_FAILURE_VERIFIED: real preflight failure cancelled and joined both gated workers");
        }).await;
        return;
    }
    if lifecycle == 1 {
        Box::pin(async {
        use std::sync::{Arc, Mutex, Condvar, atomic::AtomicUsize};
        let worker_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let feedback_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_entered = Arc::new(AtomicUsize::new(0));
        let feedback_entered = Arc::new(AtomicUsize::new(0));
        let mut cfg = HostConfig::local_loopback(origin).unwrap();
        cfg.worker = Some(loaded_again.clone());
        cfg.test_feedback_publisher = Some(Arc::new(GithubPublisher::test_endpoint("http://127.0.0.1:1".into())));
        let _cleanup = LifecycleCleanup { cancel: cfg.worker_cancelled.clone(), gates: vec![worker_gate.clone(), feedback_gate.clone()], stub: None };
        let wg = worker_gate.clone(); let we = worker_entered.clone();
        cfg.test_model_factory = Some(Arc::new(move |_, _| {
            we.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*wg;
            let ready = lock.lock().unwrap();
            let (ready, timeout) = cv.wait_timeout_while(ready, Duration::from_secs(30), |v| !*v).unwrap();
            assert!(*ready && !timeout.timed_out(), "worker test gate timed out");
            Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
        }));
        let fg = feedback_gate.clone(); let fe = feedback_entered.clone();
        cfg.test_feedback_pass_gate = Some(Arc::new(move || {
            fe.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*fg;
            let ready = lock.lock().unwrap();
            let (ready, timeout) = cv.wait_timeout_while(ready, Duration::from_secs(30), |v| !*v).unwrap();
            assert!(*ready && !timeout.timed_out(), "feedback test gate timed out");
        }));
        let cancel = cfg.worker_cancelled.clone(); let tasks = cfg.worker_tasks.clone();
        let owner = crate::host_lifecycle::HostLifecycle::from_config(&cfg);
        let host = crate::router(root.clone(), web.clone(), secret.into(), cfg).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while worker_entered.load(Ordering::SeqCst) < 2 || feedback_entered.load(Ordering::SeqCst) < 1 {
            assert!(tokio::time::Instant::now() < deadline, "actual worker passes did not enter");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.store(true, Ordering::Release);
        drop(host);
        assert_eq!(tasks.lock().unwrap().len(), 3, "two SuperAgent bindings plus feedback");
        let joining = tokio::spawn(async move { owner.cancel_and_wait().await.unwrap(); });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!joining.is_finished());
        { let (lock, cv) = &*worker_gate; *lock.lock().unwrap() = true; cv.notify_all(); }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!joining.is_finished(), "feedback pass still gated");
        { let (lock, cv) = &*feedback_gate; *lock.lock().unwrap() = true; cv.notify_all(); }
        tokio::time::timeout(Duration::from_secs(10), joining).await.unwrap().unwrap();
        crate::worker_lease::WorkerLease::acquire(&root).unwrap();
        println!("HOST_GATES_VERIFIED: two model passes and feedback pass joined after gates released");
        }).await;
        return;
    }
    if lifecycle == 2 || lifecycle == 6 {
        Box::pin(async {
        use std::sync::{Arc, atomic::AtomicUsize};
        let posts = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let count = posts.clone(); let signal = entered.clone(); let gate = release.clone();
        let stub = axum::Router::new()
            .route("/repos/fixture-owner/fixture-repo", axum::routing::get(|| async { axum::Json(json!({"id":42})) }))
            .route("/repos/fixture-owner/fixture-repo/issues", axum::routing::post(move || {
                let count = count.clone(); let signal = signal.clone(); let gate = gate.clone();
                async move { count.fetch_add(1, Ordering::SeqCst); signal.notify_one(); gate.notified().await; (axum::http::StatusCode::CREATED, axum::Json(json!({"number":4,"html_url":"https://github.com/fixture-owner/fixture-repo/issues/4","node_id":"node"}))) }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stub_task = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
        let publisher = Arc::new(GithubPublisher::test_endpoint(endpoint));
        assert_eq!(loaded_again.feedback_bindings.len(), 1);
        assert_eq!(loaded_again.feedback_bindings[0].tenant, source);
        let mut cfg = HostConfig::local_loopback(origin).unwrap();
        cfg.worker = Some(loaded_again.clone()); cfg.test_feedback_publisher = Some(publisher.clone());
        cfg.test_model_factory = Some(Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
        let stop = cfg.worker_cancelled.clone();
        let owner = crate::host_lifecycle::HostLifecycle::from_config(&cfg);
        let mut cleanup = LifecycleCleanup { cancel: stop.clone(), gates: vec![], stub: Some(stub_task.abort_handle()) };
        let host = crate::router(root.clone(), web.clone(), secret.into(), cfg).await.unwrap();
        tokio::time::timeout(Duration::from_secs(20), entered.notified()).await.unwrap();
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        assert_eq!(Ledger::open(&source_rt).unwrap().get(&policy, &feedback_actor, &source_channel, &receipt.id).unwrap().state, "external_start");
        let mut competing = HostConfig::local_loopback(origin).unwrap(); competing.worker = Some(loaded_again.clone());
        competing.test_model_factory = Some(Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
        let denied = crate::router(root.clone(), web.clone(), secret.into(), competing).await;
        assert!(matches!(denied, Err(ref e) if e.to_string() == "owner operation store unavailable"), "unexpected competing-host result: {}", denied.as_ref().err().map(|e| e.to_string()).unwrap_or_else(|| "started successfully".into()));
    assert_eq!(crate::worker_lease::WorkerLease::acquire(&root).err(), Some("configured worker already running"));
        stop.store(true, Ordering::Release); drop(host);
        owner.cancel_and_wait().await.unwrap();
        assert_eq!(Ledger::open(&source_rt).unwrap().get(&policy, &feedback_actor, &source_channel, &receipt.id).unwrap().state, "external_start");
        release.notify_one();
        if lifecycle == 6 {
            use std::sync::{Mutex, Condvar, atomic::AtomicBool};
            let recovery_gate = Arc::new((Mutex::new(false), Condvar::new()));
            let reached = Arc::new(AtomicBool::new(false));
            let busy = Arc::new(AtomicBool::new(false));
            let poll_before = publisher.poll_counter().load(Ordering::SeqCst);
            let mut broken = HostConfig::local_loopback(origin).unwrap();
            broken.worker = Some(loaded_again.clone());
            broken.test_feedback_publisher = Some(publisher.clone());
            broken.test_model_factory = Some(Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
            broken.test_feedback_busy_observer = Some(busy.clone());
            let flag = reached.clone(); let gate = recovery_gate.clone(); let expected = source.clone();
            broken.test_feedback_recovery_gate = Some(Arc::new(move |tenant| {
                assert_eq!(tenant, expected);
                flag.store(true, Ordering::Release);
                let (lock, cv) = &*gate;
                let (open, timed) = cv.wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(30), |v| !*v).unwrap();
                assert!(*open && !timed.timed_out());
            }));
            let broken_cancel = broken.worker_cancelled.clone();
            let broken_tasks = broken.worker_tasks.clone();
            cleanup.cancel = broken_cancel.clone(); cleanup.gates.push(recovery_gate.clone());
            let rr = root.clone(); let ww = web.clone(); let ss = secret.to_owned();
            let starting = tokio::spawn(async move { crate::router(rr, ww, ss, broken).await });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            while !reached.load(Ordering::Acquire) { assert!(tokio::time::Instant::now() < deadline, "recovery boundary not reached"); tokio::time::sleep(Duration::from_millis(20)).await; }
            let tenant_db = source_rt.open_database().unwrap();
            let blocker = rusqlite::Connection::open_with_flags(tenant_db.path().unwrap(), rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
            { let (lock, cv) = &*recovery_gate; *lock.lock().unwrap() = true; cv.notify_all(); }
            let result = tokio::time::timeout(Duration::from_secs(25), starting).await.unwrap().unwrap();
            assert!(matches!(result, Err(ref e) if e.to_string() == "feedback recovery unavailable"));
            assert!(busy.load(Ordering::Acquire), "actual recovery did not return SQLITE_BUSY");
            assert!(broken_cancel.load(Ordering::Acquire));
            assert!(broken_tasks.lock().unwrap().is_empty());
            assert_eq!(publisher.poll_counter().load(Ordering::SeqCst), poll_before);
            blocker.execute_batch("ROLLBACK").unwrap();
            assert_eq!(Ledger::open(&source_rt).unwrap().get(&policy, &feedback_actor, &source_channel, &receipt.id).unwrap().state, "external_start");
            assert_eq!(posts.load(Ordering::SeqCst), 1);
            println!("HOST_RECOVERY_BUSY_VERIFIED: actual SQLITE_BUSY failed startup without replay");
        }
        let mut restarted = HostConfig::local_loopback(origin).unwrap();
        restarted.worker = Some(loaded_again.clone()); restarted.test_feedback_publisher = Some(publisher.clone());
        restarted.test_model_factory = Some(Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
        let stop = restarted.worker_cancelled.clone();
        let restarted_owner = crate::host_lifecycle::HostLifecycle::from_config(&restarted);
        cleanup.cancel = stop.clone();
        let polls = publisher.poll_counter(); let before = polls.load(Ordering::SeqCst);
        let restarted_host = crate::router(root.clone(), web.clone(), secret.into(), restarted).await.unwrap();
        assert_eq!(Ledger::open(&source_rt).unwrap().get(&policy, &feedback_actor, &source_channel, &receipt.id).unwrap().state, "uncertain");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while polls.load(Ordering::SeqCst) <= before { assert!(tokio::time::Instant::now() < deadline, "publisher did not complete a poll"); tokio::time::sleep(Duration::from_millis(20)).await; }
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        stop.store(true, Ordering::Release); drop(restarted_host);
        restarted_owner.cancel_and_wait().await.unwrap();
        stub_task.abort(); let _ = stub_task.await;
        println!("HOST_RECOVERY_VERIFIED: one approved POST, external_start recovered to uncertain, next poll sent no POST");
        }).await;
        return;
    }
    Box::pin(async {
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
    let mut config = HostConfig::local_loopback(origin).unwrap();
    config.test_model_factory = Some(std::sync::Arc::new(|_, _| {
        Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
    }));
    config.worker = Some(loaded);
    let cancel = config.worker_cancelled.clone();
    let task = config.product_feedback_task.clone();
    let host_owner = crate::host_lifecycle::HostLifecycle::from_config(&config);
    let same_config = config.clone();
    let host = crate::router(root.clone(), web.clone(), secret.into(), config)
        .await
        .unwrap();
    assert!(task.lock().unwrap().is_some());
    let registered = same_config.worker_tasks.lock().unwrap().len();
    assert!(registered > 0);
    for other_root in [root.clone(), dir.path().join("different-root")] {
        let rejected = crate::router(other_root, web.clone(), secret.into(), same_config.clone()).await;
        assert!(matches!(rejected, Err(ref e) if e.to_string() == "HostConfig lifecycle already claimed"));
        assert!(!cancel.load(Ordering::Acquire));
        assert_eq!(same_config.worker_tasks.lock().unwrap().len(), registered);
        assert!(task.lock().unwrap().is_some());
    }
    let mut disabled_clone = same_config.clone();
    disabled_clone.worker = None;
    let rejected = crate::router(root.clone(), web.clone(), secret.into(), disabled_clone).await;
    assert!(matches!(rejected, Err(ref e) if e.to_string() == "HostConfig lifecycle already claimed"));
    assert!(!cancel.load(Ordering::Acquire));
    assert_eq!(same_config.worker_tasks.lock().unwrap().len(), registered);
    assert!(task.lock().unwrap().is_some());
    let host_base = host_origin.clone();
    let host_server = tokio::spawn(async move { axum::serve(host_listener, host).await.unwrap() });
    // Enroll a real Node, then let its actual CLI publish the scoped grant.
    use ed25519_dalek::{Signer, SigningKey};
    use pharos_protocol::node_enrollment::EnrollmentProof;
    let binary =
        std::env::var("PHAROS_NODE_WORKER_BINARY").expect("explicit synthetic Node worker binary");
    let prefix = format!("{host_base}/api/v1/tenants/{maintenance}");
    let challenge = ok(c
        .post(format!("{prefix}/nodes/challenges"))
        .header(header::HOST, &host_authority)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap())
    .await;
    let signing = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: origin.into(),
        tenant: maintenance.clone(),
        principal: principal.clone(),
        challenge_id: challenge["challengeId"].as_str().unwrap().into(),
        nonce: challenge["nonce"].as_str().unwrap().into(),
        expires_at: challenge["expiresAt"].as_i64().unwrap(),
        local_node_id: "fixture-node".into(),
        public_key: hex::encode(signing.verifying_key().as_bytes()),
    };
    let signature = hex::encode(signing.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let enrolled = ok(c
        .post(format!("{prefix}/nodes/enrollments"))
        .header(header::HOST, &host_authority)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({"proof":proof,"signature":signature}))
        .send()
        .await
        .unwrap())
    .await;
    let node = enrolled["nodeId"].as_str().unwrap().to_owned();
    let owner_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = owner_count.clone();
    let owner_router = axum::Router::new().route("/api/v1/sessions/{id}/messages", axum::routing::post(move |headers:axum::http::HeaderMap, axum::Json(body):axum::Json<Value>| { let observed=observed.clone(); async move { assert_eq!(headers[header::AUTHORIZATION], "Bearer synthetic-owner-token"); assert_eq!(body["text"], "Synthetic details"); observed.fetch_add(1,Ordering::SeqCst); axum::Json(json!({"sessionId":"session-1","status":"completed","assistantText":["bounded answer"]})) }}));
    let owner_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
    let owner_server =
        tokio::spawn(async move { axum::serve(owner_listener, owner_router).await.unwrap() });
    let device = dir.path().join("node-device");
    let grant = dir.path().join("node-grant");
    let owner_token = dir.path().join("node-owner-token");
    let journal = dir.path().join("node-journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&owner_token, "synthetic-owner-token");
    private(&device,&json!({"base":format!("{host_base}/"),"origin":origin,"tenant":maintenance,"nodeId":node,"credential":enrolled["credential"]}).to_string());
    private(&grant,&json!({"base":format!("{host_base}/"),"origin":origin,"tenant":maintenance,"nodeId":node,"grantId":"fixture-grant","channelId":public,"sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":owner_token,"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true}).to_string());
    let node_policy = dir.path().join("node-policy");
    let audit = dir.path().join("node-audit");
    private(&node_policy, &json!({"roots":[],"enabled":["session.chat"]}).to_string());
    let published_grant = c.put(format!("{prefix}/nodes/me/grants/fixture-grant"))
        .header(header::HOST, &host_authority).header(header::ORIGIN, origin)
        .bearer_auth(enrolled["credential"].as_str().unwrap())
        .json(&json!({"channelId":public,"sessionRef":"opaque","projectRef":null,"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true}))
        .send().await.unwrap();
    assert_eq!(published_grant.status(), 200);
    let start_node = || {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.path().join("node-connect.log")).unwrap();
        FixtureNode(std::process::Command::new(&binary)
            .args(["node", "connect", "--base-url", &host_base, "--origin", origin, "--tenant", &maintenance, "--device-file"])
            .arg(&device).arg("--grant-file").arg(&grant).arg("--journal-dir").arg(&journal)
            .arg("--policy-file").arg(&node_policy).arg("--audit-log").arg(&audit)
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap())
    };
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let raw = br#"{"action":"opened","repository":{"id":42},"issue":{"number":4}}"#;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-key").unwrap();
    mac.update(raw);
    let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    let webhook = format!("{host_base}/webhooks/github/github");
    let bad = c
        .post(&webhook)
        .header(header::HOST, &host_authority)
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
        .header(header::HOST, &host_authority)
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
            .header(header::HOST, &host_authority)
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let current = maint_chat
            .task(&maint_actor, &task_channel, &task_thread)
            .unwrap();
        if current.state == "queued" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "script never dispatched canonical task: {}",
            current.state
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut node_process = start_node();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let result = loop {
        let current = maint_chat.task(&maint_actor, &task_channel, &task_thread).unwrap();
        if current.state == "awaiting_review" { break current; }
        assert!(node_process.0.try_wait().unwrap().is_none(), "Node connect exited before task receipt");
        assert!(tokio::time::Instant::now() < deadline, "Node stream did not complete task: {}", current.state);
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(result.result.as_deref(), Some("bounded answer"));
    assert_eq!(owner_count.load(Ordering::SeqCst), 1);
    node_process.stop();
    let capabilities = format!("{prefix}/nodes/{node}/capabilities");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let response = c.get(&capabilities).header(header::HOST, &host_authority).header(header::ORIGIN, origin).header(header::COOKIE, &cookie).send().await.unwrap();
        let state = ok(response).await;
        if state["online"] == false { break; }
        assert!(tokio::time::Instant::now() < deadline, "Node did not disconnect");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut reconnected = start_node();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let response = c.get(&capabilities).header(header::HOST, &host_authority).header(header::ORIGIN, origin).header(header::COOKIE, &cookie).send().await.unwrap();
        let state = ok(response).await;
        if state["online"] == true { break; }
        assert!(reconnected.0.try_wait().unwrap().is_none(), "Node reconnect exited");
        assert!(tokio::time::Instant::now() < deadline, "Node reconnect timeout");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(reconnected.0.try_wait().unwrap().is_none(), "Node exited after reconnect");
    assert_eq!(owner_count.load(Ordering::SeqCst), 1, "reconnect replayed owner effect");
    reconnected.stop();
    let review = c.post(format!("{prefix}/tasks/{task_thread}/review")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&json!({"revision":result.revision,"resultDigest":result.result_digest().unwrap(),"approve":true})).send().await.unwrap();
    assert_eq!(review.status(), 200);
    assert_eq!(
        maint_chat
            .task(&maint_actor, &task_channel, &task_thread)
            .unwrap()
            .state,
        "completed"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let posts = source_rt
            .collaboration()
            .unwrap()
            .messages(&source_actor, &source_channel, &source_thread)
            .unwrap();
        if posts.iter().any(|p| {
            p.message
                .text
                .contains("Product feedback status: fix_ready")
        }) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "source did not receive fix_ready"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Real mounted evidence routes use fixed private evidence files and the
    // task created by the signed event, with no client-selected source.
    use sha2::Digest;
    let completed = maint_chat.task(&maint_actor, &task_channel, &task_thread).unwrap();
    let release = format!("kind=release\ntask_revision={}\ntask_result_sha256={}\noutcome=passed\nrelease_receipt=none\nrelease_version=1.2.3\ncommit_sha=0123456789012345678901234567890123456789\n", completed.revision, completed.result_digest().unwrap());
    std::fs::write(dir.path().join("release.json"), &release).unwrap();
    let release_hash = format!("sha256:{:x}", Sha256::digest(release.as_bytes()));
    let verification = format!("kind=verification\ntask_revision={}\ntask_result_sha256={}\noutcome=passed\nrelease_receipt={}\nrelease_version=1.2.3\ncommit_sha=0123456789012345678901234567890123456789\n", completed.revision, completed.result_digest().unwrap(), release_hash);
    std::fs::write(dir.path().join("verification.json"), verification).unwrap();
    let evidence_url = format!("{prefix}/channels/{task_channel}/threads/{task_thread}/product-feedback/evidence-requests");
    let mut evidence_records = Vec::new();
    let reviewer = second_reviewer::create_second_reviewer(&c, &host_base, &host_authority, origin, &root, &maintenance, &task_channel, &cookie, "reviewer@fixture.invalid", &reviewer_password).await;
    for kind in ["release", "verification"] {
        let body = json!({"kind":kind});
        if kind == "release" {
            let forbidden = c.post(&evidence_url).header(header::HOST,&host_authority).header(header::ORIGIN,"https://untrusted.invalid").header(header::COOKIE,&cookie).header("idempotency-key","bad-origin").json(&body).send().await.unwrap();
            assert_eq!(forbidden.status(),403);
            record_wire(&mut evidence_records,"issueProductFeedbackEvidence",body.clone(),forbidden).await;
            let unauthenticated = c.post(&evidence_url).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header("idempotency-key","no-session").json(&body).send().await.unwrap();
            assert_eq!(unauthenticated.status(),401);
            record_wire(&mut evidence_records,"issueProductFeedbackEvidence",body.clone(),unauthenticated).await;
            let forged = c.post(&evidence_url).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).header("idempotency-key","forged").json(&json!({"kind":"release","receipt":"forged"})).send().await.unwrap();
            assert_eq!(forged.status(),400);
            record_wire(&mut evidence_records,"issueProductFeedbackEvidence",json!({"kind":"release","receipt":"forged"}),forged).await;
        }
        let issued = c.post(&evidence_url).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&reviewer.cookie).header("idempotency-key",format!("issue-{kind}")).json(&body).send().await.unwrap();
        assert_eq!(issued.status(), 200);
        assert_eq!(issued.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        let iv: Value = issued.json().await.unwrap();
        evidence_records.push(json!({"operationId":"issueProductFeedbackEvidence","status":200,"cacheControl":"no-store","request":body,"response":iv}));
        let id = iv["requestId"].as_str().unwrap();
        let url = format!("{evidence_url}/{id}");
        if browser {
            assert_eq!(kind, "release");
            let listing = c.get(format!("{prefix}/channels/{task_channel}/human-requests"))
                .header(header::HOST, &host_authority).header(header::COOKIE, &cookie).send().await.unwrap();
            assert_eq!(listing.status(), 200);
            assert_eq!(listing.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
            let listing: Value = listing.json().await.unwrap();
            assert!(listing["requests"].as_array().unwrap().iter().any(|r| r["id"] == id && r["state"] == "pending"));
            let browser_parent = browser_parent.as_ref().unwrap();
            let executable = std::env::current_exe().unwrap();
            let executable_sha = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
            let manifest = json!({"origin":host_origin,"pid":std::process::id(),"requestId":id,
                "tenantId":maintenance,"channelId":task_channel,"threadId":task_thread,
                "ownerEmail":"owner@fixture.invalid","ownerPasswordFile":dir.path().join("owner-password"),
                "reviewerEmail":"reviewer@fixture.invalid","reviewerPasswordFile":dir.path().join("reviewer-password"),
                "stopFile":browser_parent.join("stop"),"expiresAfterSeconds":900,
                "testBinarySha256":executable_sha,"sourceManifest":std::env::var("PHAROS_BROWSER_SOURCE_MANIFEST").expect("source manifest required"),
                "distManifest":std::env::var("PHAROS_BROWSER_DIST_MANIFEST").expect("dist manifest required"),
                "syntheticUpstream":true,"evidenceUnviewed":true});
            private(&browser_parent.join("fixture.json"), &manifest.to_string());
            println!("BROWSER_FIXTURE_READY");
            let until = tokio::time::Instant::now() + Duration::from_secs(900);
            while !browser_parent.join("stop").exists() && tokio::time::Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            cancel.store(true, Ordering::Release);
            owner_server.abort(); host_server.abort();
            let _ = owner_server.await; let _ = host_server.await;
            host_owner.cancel_and_wait().await.unwrap();
            return;
        }
        let preview = c.get(&url).header(header::HOST,&host_authority).header(header::COOKIE,&cookie).send().await.unwrap();
        assert_eq!(preview.status(),200); assert_eq!(preview.headers().get(header::CACHE_CONTROL).unwrap(),"no-store");
        let pv: Value = preview.json().await.unwrap();
        assert_eq!(pv["evidence"]["initiatorPrincipalId"], reviewer.actor.actor_id);
        assert_eq!(pv["evidence"]["initiatorMembershipId"], reviewer.actor.membership_instance);
        assert_ne!(reviewer.actor.actor_id, maint_actor.actor_id);
        evidence_records.push(json!({"operationId":"previewProductFeedbackEvidence","status":200,"cacheControl":"no-store","request":null,"response":pv}));
        if kind == "release" {
            let before=c.get(&url).header(header::HOST,&host_authority).header(header::COOKIE,&reviewer.cookie).send().await.unwrap();
            assert_eq!(before.status(),200);
            second_reviewer::set_reviewer_membership(&c,&host_base,&host_authority,origin,&maintenance,&task_channel,&cookie,&reviewer.actor.actor_id,false).await;
            let denied=c.get(&url).header(header::HOST,&host_authority).header(header::COOKIE,&reviewer.cookie).send().await.unwrap();
            assert_eq!(denied.status(),404);
            let value=record_wire(&mut evidence_records,"previewProductFeedbackEvidence",Value::Null,denied).await;
            assert_eq!(value["error"]["code"],"notFound");
            second_reviewer::set_reviewer_membership(&c,&host_base,&host_authority,origin,&maintenance,&task_channel,&cookie,&reviewer.actor.actor_id,true).await;
            let restored=c.get(&url).header(header::HOST,&host_authority).header(header::COOKIE,&reviewer.cookie).send().await.unwrap();
            assert_eq!(restored.status(),200);
        }
        let view_body=json!({"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":pv["evidence"]["sourceRevision"]});
        if kind == "release" {
            let answer=json!({"optionId":"approve","text":null});
            let unviewed=json!({"revision":iv["revision"],"answer":answer,"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":pv["evidence"]["sourceRevision"]});
            let denied=c.post(format!("{url}/decision")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).header("idempotency-key","before-view").json(&unviewed).send().await.unwrap();
            assert_eq!(denied.status(),404);
            let response=record_wire(&mut evidence_records,"decideProductFeedbackEvidence",unviewed,denied).await;
            assert_eq!(response["error"]["code"],"notFound");
            let generic=c.post(format!("{prefix}/channels/{task_channel}/human-requests/{id}/decisions")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).header("idempotency-key","generic-denied").json(&json!({"revision":iv["revision"],"answer":answer})).send().await.unwrap();
            assert_eq!(generic.status(),404);
            assert_eq!(generic.headers().get(header::CACHE_CONTROL).unwrap(),"no-store");
            let generic_body: Value = generic.json().await.unwrap();
            assert_eq!(generic_body["error"]["code"],"notFound");
            for invalid in [json!({"sourceHash":"wrong","sourceRevision":pv["evidence"]["sourceRevision"]}),json!({"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":"wrong"})] {
                let denied=c.post(format!("{url}/view")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&invalid).send().await.unwrap();
                assert_eq!(denied.status(),409);
                let response=record_wire(&mut evidence_records,"viewProductFeedbackEvidence",invalid,denied).await;
                assert_eq!(response["error"]["code"],"conflict");
            }
        }
        if kind == "release" {
            let reviewer_view=c.post(format!("{url}/view")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&reviewer.cookie).json(&view_body).send().await.unwrap();
            assert_eq!(reviewer_view.status(),200);
            second_reviewer::set_reviewer_membership(&c,&host_base,&host_authority,origin,&maintenance,&task_channel,&cookie,&reviewer.actor.actor_id,false).await;
            let attempted=json!({"revision":iv["revision"],"answer":{"optionId":"approve","text":null},"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":pv["evidence"]["sourceRevision"]});
            let denied=c.post(format!("{url}/decision")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&reviewer.cookie).header("idempotency-key","revoked-after-view").json(&attempted).send().await.unwrap();
            assert_eq!(denied.status(),404);
            let response=record_wire(&mut evidence_records,"decideProductFeedbackEvidence",attempted,denied).await; assert_eq!(response["error"]["code"],"notFound");
            second_reviewer::set_reviewer_membership(&c,&host_base,&host_authority,origin,&maintenance,&task_channel,&cookie,&reviewer.actor.actor_id,true).await;
        }
        let viewed=c.post(format!("{url}/view")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).json(&view_body).send().await.unwrap();
        assert_eq!(viewed.status(),200); assert_eq!(viewed.headers().get(header::CACHE_CONTROL).unwrap(),"no-store");
        let vv:Value=viewed.json().await.unwrap();
        evidence_records.push(json!({"operationId":"viewProductFeedbackEvidence","status":200,"cacheControl":"no-store","request":view_body,"response":vv}));
        if kind == "release" {
            std::fs::write(dir.path().join("release.json"),b"changed-after-view").unwrap();
            let attempted=json!({"revision":iv["revision"],"answer":{"optionId":"approve","text":null},"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":pv["evidence"]["sourceRevision"]});
            let denied=c.post(format!("{url}/decision")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).header("idempotency-key","changed-after-view").json(&attempted).send().await.unwrap();
            assert_eq!(denied.status(),404);
            let response=record_wire(&mut evidence_records,"decideProductFeedbackEvidence",attempted,denied).await; assert_eq!(response["error"]["code"],"notFound");
            std::fs::write(dir.path().join("release.json"),&release).unwrap();
        }
        // Stop the original worker before the decision exists. The replacement
        // runtime below owns every subsequent effect and retry in this test.
        let retry_runtime = if ack_fault {
            assert_eq!(kind, "release");
            cancel.store(true, Ordering::Release);
            host_owner.cancel_and_wait().await.unwrap();
            let cfg = loaded_again.clone();
            let feedback = policy.clone();
            Some(tokio::task::spawn_blocking(move ||
                { let runtime = crate::product_feedback_config::build(&cfg, feedback).unwrap().unwrap(); runtime.preflight().unwrap(); runtime }
            ).await.unwrap())
        } else { None };
        let decision_body=json!({"revision":iv["revision"],"answer":{"optionId":"approve","text":null},"sourceHash":pv["evidence"]["sourceHash"],"sourceRevision":pv["evidence"]["sourceRevision"]});
        let decided=c.post(format!("{url}/decision")).header(header::HOST,&host_authority).header(header::ORIGIN,origin).header(header::COOKIE,&cookie).header("idempotency-key",format!("decide-{kind}")).json(&decision_body).send().await.unwrap();
        assert_eq!(decided.status(),200); assert_eq!(decided.headers().get(header::CACHE_CONTROL).unwrap(),"no-store");
        let dv:Value=decided.json().await.unwrap();
        evidence_records.push(json!({"operationId":"decideProductFeedbackEvidence","status":200,"cacheControl":"no-store","request":decision_body,"response":dv}));
        if let Some(runtime) = retry_runtime {
            let tenant_db = maint_rt.open_database().unwrap();
            let db_path = std::path::Path::new(tenant_db.path().unwrap()).parent().unwrap().join("collaboration.sqlite3");
            assert!(db_path.is_file());
            let outbox_db = rusqlite::Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            let position: (i64, i64) = outbox_db.query_row("SELECT (SELECT count(*) FROM hosted_outbox), (SELECT count(*) FROM hosted_outbox WHERE sequence <= (SELECT o.sequence FROM hosted_outbox o JOIN human_decisions d ON d.id=o.entity_id WHERE o.event_kind='human_request_decided' AND d.request_id=?1))", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert!(position.1 > 0 && position.1 <= position.0 && position.0 <= 500);
            eprintln!("test diagnostic: outbox_total={}, target_position={}", position.0, position.1);
            runtime.test_ack_fault(Some((id.to_owned(), db_path)));
            let mut ack_failed = false;
            for _ in 0..(position.1 + 2) {
                let pass = runtime.clone();
                let result = tokio::task::spawn_blocking(move || pass.run_once(&std::sync::atomic::AtomicBool::new(false))).await.unwrap();
                match result {
                    Err("decision acknowledgement unavailable") => { ack_failed = true; break; }
                    Ok(_) => (),
                    Err(other) => panic!("unexpected iteration error: {other}"),
                }
            }
            let db = source_rt.open_database().unwrap();
            let diagnostic: (i64, i64) = db.query_row("SELECT (SELECT count(*) FROM pf_evidence WHERE receipt=?1), (SELECT count(*) FROM pf_decision_retry WHERE receipt=?1)", [&receipt.id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            eprintln!("test diagnostic: evidence={}, retries={}, delivery={:?}", diagnostic.0, diagnostic.1, maint_chat.human_request(&maint_actor, &task_channel, id).unwrap().delivery);
            assert!(ack_failed, "real ACK did not encounter the temporary write lock");
            let effects = || db.query_row("SELECT count(*) FROM pf_evidence WHERE receipt=?1 AND kind='release'", [&receipt.id], |r| r.get::<_, i64>(0)).unwrap();
            assert_eq!(effects(), 1, "source effect must persist before failed ACK");
            assert_eq!(maint_chat.human_request(&maint_actor, &task_channel, id).unwrap().delivery.as_deref(), Some("pending"));
            let (_, retry) = pharos_server::product_feedback::decision_retry_exact(&source_rt, &receipt.id, "product_feedback_evidence", id).unwrap();
            assert_eq!(retry.source_hash, pv["evidence"]["sourceHash"].as_str().unwrap());
            assert_eq!(retry.source_revision, pv["evidence"]["sourceRevision"].as_str().unwrap());
            runtime.test_ack_fault(None);
            let mut acknowledged = false;
            for _ in 0..5 {
                let pass = runtime.clone();
                tokio::task::spawn_blocking(move || pass.run_once(&std::sync::atomic::AtomicBool::new(false))).await.unwrap().unwrap();
                if maint_chat.human_request(&maint_actor, &task_channel, id).unwrap().delivery.as_deref() == Some("acknowledged") { acknowledged = true; break; }
            }
            assert!(acknowledged, "same runtime did not retry ACK");
            let retries: i64 = db.query_row("SELECT count(*) FROM pf_decision_retry WHERE receipt=?1 AND kind=?2 AND request_id=?3", rusqlite::params![receipt.id, "product_feedback_evidence", id], |r| r.get(0)).unwrap();
            assert_eq!(retries, 0, "exact retry must be deleted after ACK");
            assert_eq!(effects(), 1);
            let pass = runtime.clone();
            tokio::task::spawn_blocking(move || pass.run_once(&std::sync::atomic::AtomicBool::new(false))).await.unwrap().unwrap();
            assert_eq!(effects(), 1);
            assert_eq!(maint_chat.human_request(&maint_actor, &task_channel, id).unwrap().delivery.as_deref(), Some("acknowledged"));
            println!("ACK_RETRY_VERIFIED: failed real ACK; pending and exact retry retained; same runtime acknowledged; retry removed; release effect count remained 1");
            owner_server.abort(); host_server.abort();
            let _ = owner_server.await; let _ = host_server.await;
            return;
        }
        let target_status=if kind=="release" {"released"} else {"verified"};
        let deadline=tokio::time::Instant::now()+Duration::from_secs(25);
        loop { if source_rt.collaboration().unwrap().messages(&source_actor,&source_channel,&source_thread).unwrap().iter().any(|p|p.message.text.contains(&format!("Product feedback status: {target_status}"))) { break; } assert!(tokio::time::Instant::now()<deadline,"source status not returned: {target_status}"); tokio::time::sleep(Duration::from_millis(100)).await; }
        let deadline=tokio::time::Instant::now()+Duration::from_secs(25);
        loop {
            let hr=maint_chat.human_request(&maint_actor,&task_channel,id).unwrap();
            if hr.delivery.as_deref()==Some("acknowledged") { break; }
            assert!(tokio::time::Instant::now()<deadline,"evidence decision acknowledgement missing");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if let Some(path)=std::env::var_os("PHAROS_EVIDENCE_RECEIPTS") { use std::io::Write; use std::os::unix::fs::OpenOptionsExt; let mut file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap(); file.write_all(serde_json::to_string_pretty(&evidence_records).unwrap().as_bytes()).unwrap(); }
    assert_eq!(send().send().await.unwrap().status(), 200);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(maint_chat.tasks(&maint_actor, &public).unwrap().len(), 1);
    assert_eq!(publisher_calls.load(Ordering::SeqCst), 2);
    assert!(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).is_err());
    let mut competing = HostConfig::local_loopback(origin).unwrap();
    competing.worker = Some(loaded_again.clone());
    competing.test_model_factory = Some(std::sync::Arc::new(|_, _| Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))));
    let denied = crate::router(root.clone(), web.clone(), secret.into(), competing).await;
    assert!(matches!(denied, Err(ref e) if e.to_string() == "owner operation store unavailable"), "unexpected competing-host result: {}", denied.as_ref().err().map(|e| e.to_string()).unwrap_or_else(|| "started successfully".into()));
    assert_eq!(crate::worker_lease::WorkerLease::acquire(&root).err(), Some("configured worker already running"));
    cancel.store(true, Ordering::Release);
    owner_server.abort();
    host_server.abort();
    let _ = owner_server.await;
    let _ = host_server.await;
    host_owner.cancel_and_wait().await.unwrap();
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
    let mut restarted = HostConfig::local_loopback(origin).unwrap();
    restarted.test_model_factory = Some(std::sync::Arc::new(|_, _| {
        Ok(crate::worker::TestModel(Box::new(CanonicalTaskScript)))
    }));
    restarted.worker = Some(loaded_again);
    let restart_cancel = restarted.worker_cancelled.clone();
    let restart_owner = crate::host_lifecycle::HostLifecycle::from_config(&restarted);
    let restarted = crate::router(root.clone(), web, secret.into(), restarted)
        .await
        .unwrap();
    restart_cancel.store(true, Ordering::Release);
    drop(restarted);
    restart_owner.cancel_and_wait().await.unwrap();
    }).await;
}

// The local HTTP parser counts completed requests, not accepted TCP sockets.
// Only method/path/phase are logged; credentials and bodies are never logged.
struct LocalPublisherThread {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl LocalPublisherThread {
    fn join(mut self) -> std::thread::Result<()> {
        let result = self.thread.take().unwrap().join();
        self.stop.take();
        result
    }
}
impl Drop for LocalPublisherThread {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() { let _ = stop.send(()); }
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}
fn local_publisher() -> (
    String,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    LocalPublisherThread,
) {
    use std::sync::{Arc, Mutex, atomic::AtomicUsize};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async move {
            let done = Arc::new(tokio::sync::Notify::new());
            let unexpected = Arc::new(Mutex::new(None::<String>));
            let sequence = Arc::new(Mutex::new(0usize));
            let handler_done = done.clone();
            let handler_unexpected = unexpected.clone();
            let handler_count = observed.clone();
            let handler_sequence = sequence.clone();
            let app = axum::Router::new().fallback(move |request: axum::http::Request<axum::body::Body>| {
                let done = handler_done.clone(); let unexpected = handler_unexpected.clone();
                let count = handler_count.clone(); let sequence = handler_sequence.clone();
                async move {
                    let method = request.method().clone();
                    let path = request.uri().path().to_owned();
                    let query = request.uri().query().is_some();
                    let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await;
                    let mut phase = sequence.lock().unwrap();
                    let expected = match *phase {
                        0 => method == axum::http::Method::GET && path == "/repos/fixture-owner/fixture-repo",
                        1 => method == axum::http::Method::POST && path == "/repos/fixture-owner/fixture-repo/issues",
                        _ => false,
                    };
                    if !expected || query || body.is_err() {
                        *unexpected.lock().unwrap() = Some(format!("phase={} method={} path={} query={} body_read_ok={}", *phase, method, path, query, body.is_ok()));
                        done.notify_one();
                        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            [(axum::http::header::CONNECTION, "close")], axum::Json(json!({"error":"unexpected fixture request"})));
                    }
                    let current = *phase;
                    *phase += 1;
                    count.fetch_add(1, Ordering::SeqCst);
                    eprintln!("fixture publisher phase={} method={} path={} count={}", current, method, path, *phase);
                    if current == 1 { done.notify_one(); }
                    let body = if current == 0 { json!({"id":42}) }
                        else { json!({"number":4,"html_url":"https://github.com/fixture-owner/fixture-repo/issues/4","node_id":"node"}) };
                    let status = if current == 0 { axum::http::StatusCode::OK } else { axum::http::StatusCode::CREATED };
                    (status, [(axum::http::header::CONNECTION, "close")], axum::Json(body))
                }
            });
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let result = tokio::time::timeout(Duration::from_secs(15), async move {
                axum::serve(listener, app).with_graceful_shutdown(async move {
                    tokio::select! { _ = done.notified() => (), _ = stop_rx => () }
                }).await
            }).await;
            assert!(result.is_ok(), "local publisher timed out");
            result.unwrap().unwrap();
            let unexpected = unexpected.lock().unwrap().take();
            assert!(unexpected.is_none(), "unexpected local publisher HTTP request: {:?}", unexpected);
            assert_eq!(observed.load(Ordering::SeqCst), 2, "local publisher must receive exactly two valid requests");
        });
    });
    (format!("http://{address}"), count, LocalPublisherThread { stop: Some(stop_tx), thread: Some(thread) })
}

#[tokio::test]
async fn local_publisher_counts_requests_with_idle_connection() {
    let (url, count, server) = local_publisher();
    let idle = std::net::TcpStream::connect(url.trim_start_matches("http://")).unwrap();
    let client = reqwest::Client::new();
    let repo = format!("{url}/repos/fixture-owner/fixture-repo");
    assert_eq!(client.get(&repo).send().await.unwrap().status(), reqwest::StatusCode::OK);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(client.post(format!("{repo}/issues")).send().await.unwrap().status(), reqwest::StatusCode::CREATED);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    drop(idle);
    assert!(server.join().is_ok());
}

#[tokio::test]
async fn local_publisher_rejects_wrong_first_request() {
    let (url, count, server) = local_publisher();
    let response = reqwest::Client::new().post(format!("{url}/repos/fixture-owner/fixture-repo/issues"))
        .send().await.unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::INTERNAL_SERVER_ERROR);
    assert!(server.join().is_err(), "server must reject an out-of-order request");
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

/// The only synthetic component is the model. It reads the actual wake and
/// tool results; no task ID, grant, or dispatch is injected into the run.
struct CanonicalTaskScript;
impl pharos_server::superagent::ModelPort for CanonicalTaskScript {
    fn turn(
        &mut self,
        _: &pharos_server::superagent::Scope,
        history: &[String],
    ) -> Result<pharos_server::superagent::Turn, String> {
        use rig_core::completion::message::{AssistantContent, AssistantMessage};
        fn walk(v: &Value, predicate: &impl Fn(&Value) -> bool) -> Option<Value> {
            if predicate(v) {
                return Some(v.clone());
            }
            match v {
                Value::Object(o) => o.values().find_map(|x| walk(x, predicate)),
                Value::Array(a) => a.iter().find_map(|x| walk(x, predicate)),
                Value::String(s) => serde_json::from_str::<Value>(s)
                    .ok()
                    .and_then(|x| walk(&x, predicate)),
                _ => None,
            }
        }
        let values: Vec<Value> = history
            .iter()
            .filter_map(|h| serde_json::from_str(h).ok())
            .collect();
        let event = values
            .iter()
            .find_map(|v| walk(v, &|x| x["kind"] == "task_created"));
        let Some(event) = event else {
            return pharos_server::superagent::rig_adapter::completed_turn(AssistantMessage::new(
                vec![AssistantContent::text("No task dispatch.")],
            ));
        };
        let thread = event["threadId"].as_str().ok_or("missing task thread")?;
        let all = history.join("\n");
        let part = if !all.contains("read_thread") {
            AssistantContent::tool_call(
                "read",
                "read_thread".try_into().unwrap(),
                json!({"threadId":thread}),
            )
        } else if !all.contains("list_execution_targets") {
            AssistantContent::tool_call(
                "targets",
                "list_execution_targets".try_into().unwrap(),
                json!({}),
            )
        } else if !all.contains("dispatch_task") {
            let task = values
                .iter()
                .find_map(|v| walk(v, &|x| x.get("task").is_some_and(|t| t["state"] == "ready")))
                .ok_or("missing ready canonical task")?;
            let targets = values
                .iter()
                .find_map(|v| {
                    walk(v, &|x| {
                        x.get("targets")
                            .and_then(Value::as_array)
                            .is_some_and(|a| a.len() == 1)
                    })
                })
                .ok_or("missing unique authorized target")?;
            let target = &targets["targets"][0];
            AssistantContent::tool_call(
                "dispatch",
                "dispatch_task".try_into().unwrap(),
                json!({"threadId":thread,"nodeId":target["nodeId"],"grantId":target["grantId"],"revision":task["task"]["revision"]}),
            )
        } else {
            AssistantContent::text("Dispatch recorded.")
        };
        pharos_server::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
    }
}

// Helper lives in the existing lib test binary, never the production executable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "only spawned by owned-child SIGTERM test"]
async fn sigterm_child_fixture() {
    let control = std::path::PathBuf::from(std::env::var_os("PHAROS_TEST_SIGTERM_CONTROL").expect("private test control"));
    assert!(control.is_absolute() && control.is_dir());
    // Mode 5 uses the same production serve_host path as the standalone binary.
    fixture(false, false, false, 5).await;
}

// Call from the actual blocking test gate. Existing fixture has two model
// bindings; use separate unique positive-entry files model-0 / model-1 from an
// instance-local atomic sequence, and one feedback file `feedback`.
fn file_gate(control: &std::path::Path, entered: &str, release: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut marker = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600)
        .open(control.join(entered)).unwrap();
    marker.write_all(b"entered\n").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !control.join(release).is_file() {
        assert!(std::time::Instant::now() < deadline, "test gate timed out");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owned_child_real_sigterm_waits_for_host_passes() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use sha2::Digest;

    struct OwnedChild { child: std::process::Child, control: std::path::PathBuf }
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            // Only this test's own child. Do not kill if already exited.
            for name in ["release-model", "release-feedback"] {
                use std::os::unix::fs::OpenOptionsExt;
                let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(self.control.join(name));
            }
            if self.child.try_wait().ok().flatten().is_none() { let _ = self.child.kill(); }
            let _ = self.child.wait();
        }
    }
    fn marker(path: &std::path::Path, value: &[u8]) {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap();
        f.write_all(value).unwrap();
    }
    async fn wait_file(path: &std::path::Path) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !path.is_file() {
            assert!(tokio::time::Instant::now() < deadline, "child readiness or gate entry timed out");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let exe = std::env::current_exe().unwrap();
    let evidence = match std::env::var_os("PHAROS_TEST_SIGTERM_EVIDENCE") {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../internal/evidence/review-remediation/r01-host-lifecycle-current");
            std::fs::create_dir_all(&root).unwrap();
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            root.join(format!("sigterm-{}-{nonce}.json", std::process::id()))
        }
    };
    assert!(evidence.is_absolute());
    let log_path = evidence.with_extension("child.log");
    let log = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(log_path).unwrap();
    let started_at = std::time::Instant::now();
    let executable_sha256 = format!("{:x}", sha2::Sha256::digest(std::fs::read(&exe).unwrap()));
    // Avoid inheriting a user's provider environment; child config uses only
    // explicit synthetic credentials and local publisher in private temp root.
    let mut child = OwnedChild { child: Command::new(&exe)
        .env_clear()
        .arg("--exact")
        .arg("feedback::product_feedback_fullchain_test::sigterm_child_fixture")
        .arg("--ignored").arg("--nocapture")
        .env("PHAROS_TEST_SIGTERM_CONTROL", dir.path())
        .stdout(Stdio::from(log.try_clone().unwrap())).stderr(Stdio::from(log)).spawn().unwrap(), control: dir.path().to_owned() };
    let pid = child.child.id();
    wait_file(&dir.path().join("origin")).await;
    for entry in ["model-0", "model-1", "feedback"] { wait_file(&dir.path().join(entry)).await; }
    let origin = std::fs::read_to_string(dir.path().join("origin")).unwrap();
    let uri: axum::http::Uri = origin.parse().unwrap();
    let authority = uri.authority().unwrap().as_str();
    // The only place serving is shared serve_host; it synchronously registers
    // SIGTERM/SIGINT streams before constructing Axum serve. This 200 therefore
    // proves the production listener accepts after handler registration.
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(r) = client.get(format!("{origin}/health")).header("host", authority).send().await {
            if r.status() == 200 { break; }
        }
        assert!(tokio::time::Instant::now() < deadline, "real Host /health never accepted");
        assert!(child.child.try_wait().unwrap().is_none());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // pid came solely from this Command::spawn. Never signal a discovered PID.
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) }, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(child.child.try_wait().unwrap().is_none(), "exited with both gates held");
    marker(&dir.path().join("release-model"), b"release\n");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(child.child.try_wait().unwrap().is_none(), "exited with feedback gate held");
    marker(&dir.path().join("release-feedback"), b"release\n");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.child.try_wait().unwrap() { break status; }
        assert!(tokio::time::Instant::now() < deadline, "child failed to drain");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(status.success());
    let receipt: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join("receipt.json")).unwrap()).unwrap();
    assert_eq!(receipt["state"], "accepted");
    let record = serde_json::json!({"childPid":pid,"testBinarySha256":executable_sha256,
        "healthStatus":200,"signal":"SIGTERM","killResult":0,"bothGatesHeldAlive":true,
        "feedbackGateHeldAlive":true,"exitSuccess":status.success(),"exitCode":status.code(),
        "elapsedMs":started_at.elapsed().as_millis(),"receipt":receipt});
    marker(&evidence, serde_json::to_string_pretty(&record).unwrap().as_bytes());
    println!("SIGTERM_RESULT persisted");
}
