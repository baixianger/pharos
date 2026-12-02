//! Real two-organization Host configuration and worker lifetime fixture.
#![cfg(feature = "worker")]
use axum::http::header;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
};
use pharos_server_host::{HostConfig, worker::WorkerConfig};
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
async fn real_two_tenant_product_feedback_host_starts_and_releases_lease() {
    tokio::time::timeout(Duration::from_secs(60), fixture())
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
        pharos_server_host::auth_config(secret.into(), &config),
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
    let first = pharos_server_host::router(root.clone(), web.clone(), secret.into(), config)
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
    let mut config = HostConfig::new(origin).unwrap();
    config.worker = Some(loaded);
    let cancel = config.worker_cancelled.clone();
    let task = config.product_feedback_task.clone();
    let owner = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&config);
    let host = pharos_server_host::router(root.clone(), web.clone(), secret.into(), config)
        .await
        .unwrap();
    assert!(task.lock().unwrap().is_some());
    assert!(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).is_err());
    let mut competing = HostConfig::new(origin).unwrap();
    competing.worker = Some(loaded_again.clone());
    let denied =
        pharos_server_host::router(root.clone(), web.clone(), secret.into(), competing).await;
    // Owner-operation exclusivity is checked before the separate worker lease.
    assert!(matches!(denied, Err(ref e) if e.to_string() == "owner operation store unavailable"));
    cancel.store(true, Ordering::Release);
    drop(host);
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
    restarted.worker = Some(loaded_again);
    let restart_cancel = restarted.worker_cancelled.clone();
    let restart_owner = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&restarted);
    let restarted = pharos_server_host::router(root.clone(), web, secret.into(), restarted)
        .await
        .unwrap();
    restart_cancel.store(true, Ordering::Release);
    drop(restarted);
    restart_owner.cancel_and_wait().await.unwrap();
}
