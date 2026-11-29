//! Assembled Host configuration boundary; all stores and credentials are synthetic.
#![cfg(feature = "worker")]
use pharos_server::bootstrap::{BootstrapOwner, initialize_new};
use pharos_server_host::{HostConfig, worker::WorkerConfig};
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, path::Path};

fn write_config(path: &Path, value: &serde_json::Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn product_feedback_host_disabled_by_default_and_rejects_unbound_config() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "synthetic").unwrap();
    let path = dir.path().join("worker.json");
    let secret = "synthetic-test-secret-thirty-two-bytes";
    let mut host = HostConfig::new("https://fixture.test").unwrap();
    let status = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &host),
        BootstrapOwner {
            email: "owner@fixture.invalid",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    write_config(
        &path,
        &json!({"version":1,"enabled":false,"pollSeconds":1,"bindings":[]}),
    );
    let worker = WorkerConfig::load(&path).unwrap();
    assert!(worker.product_feedback_bindings.is_empty());
    host.worker = Some(worker);
    let product_task = host.product_feedback_task.clone();
    let app = pharos_server_host::router(root.clone(), web.clone(), secret.into(), host)
        .await
        .unwrap();
    assert!(product_task.lock().unwrap().is_none());
    drop(app);
    pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap();

    let bad = json!({"version":1,"enabled":false,"pollSeconds":1,"bindings":[],"productFeedbackBindings":[{"sourceTenant":"tenant-a","sourceChannel":"channel-a","maintenanceTenant":"tenant-b","maintenanceChannel":"public","securityChannel":"security","maintainerPrincipal":"person","maintainerMembership":"membership","maxPerDay":1,"maxBytesPerDay":100,"releaseReceipt":"/private/tmp/release-fixture","verificationReceipt":"/private/tmp/verification-fixture","securityAudience":[{"principal":"person","membership":"membership","role":"owner"}]}]});
    write_config(&path, &bad);
    let mut host = HostConfig::new("https://fixture.test").unwrap();
    host.worker = Some(WorkerConfig::load(&path).unwrap());
    assert!(
        pharos_server_host::router(root.clone(), web, secret.into(), host)
            .await
            .is_err()
    );
    pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap();
    let tenant = status.tenant_id.unwrap();
    let owner = status.owner_id.unwrap();
    let handles = pharos_server::bootstrap::open_ready(&root).await.unwrap();
    let membership = handles
        .tenants
        .membership_id(&owner, &pharos_server::TenantId::parse(&tenant).unwrap())
        .await
        .unwrap();
    let auth = pharos_server::identity::build_auth(
        pharos_server_host::auth_config(
            secret.into(),
            &HostConfig::new("https://fixture.test").unwrap(),
        ),
        &handles.identity,
    )
    .await
    .unwrap();
    let bridge = std::sync::Arc::new(
        pharos_server_http::server_identity::tenant_bridge::IdentityTenantBridge {
            sessions: pharos_server_http::server_identity::tenant_bridge::BetterAuthSessions(auth),
            tenants: handles.tenants,
        },
    );
    let binding = json!({"tenant":tenant,"channel":"channel-a","principal":owner,"memberInstance":membership,"agent":"agent-a","modelRef":"opencode-go","model":"synthetic","instructions":"fixture","maxSteps":1,"maxTools":0,"budgetMs":30000,"agentSecret":{"kind":"environment","name":"PHAROS_TEST_AGENT"},"modelSecret":{"kind":"environment","name":"PHAROS_TEST_MODEL"}});
    let feedback = json!({"tenant":tenant,"channel":"channel-a","repositoryOwner":"owner","repositoryName":"repo","repositoryId":42,"revision":"rev1","reviewRequired":true,"githubSecret":{"kind":"environment","name":"PHAROS_TEST_GITHUB"}});
    let subscription = json!({"id":"github","tenant":tenant,"channel":"channel-a","principal":owner,"provider":"github","repositoryId":42,"installationId":null,"organizationId":null,"teamId":null,"secret":{"kind":"environment","name":"PHAROS_TEST_WEBHOOK"}});
    let stale = json!({"sourceTenant":tenant,"sourceChannel":"channel-a","maintenanceTenant":tenant,"maintenanceChannel":"public","securityChannel":"security","maintainerPrincipal":owner,"maintainerMembership":"revoked-membership","maxPerDay":1,"maxBytesPerDay":100,"releaseReceipt":"/private/tmp/release-fixture","verificationReceipt":"/private/tmp/verification-fixture","securityAudience":[{"principal":owner,"membership":"revoked-membership","role":"owner"}]});
    write_config(
        &path,
        &json!({"version":1,"enabled":true,"pollSeconds":1,"bindings":[binding],"subscriptions":[subscription],"feedbackBindings":[feedback],"productFeedbackBindings":[stale]}),
    );
    let parsed = WorkerConfig::load(&path).unwrap();
    let feedback = pharos_server_host::feedback_runtime::FeedbackRuntime {
        entries: parsed.feedback_bindings.clone(),
        bridge,
    };
    let rejected = tokio::task::spawn_blocking(move || {
        pharos_server_host::product_feedback_config::build(&parsed, feedback)
    })
    .await
    .unwrap();
    assert!(rejected.is_err());
}
