//! Isolated runner tests. No production identity, credentials, GitHub or daemons.
#![cfg(feature = "worker")]
pub use pharos_server_host::{feedback, feedback_runtime};
#[path = "../src/product_feedback_runtime.rs"]
mod product_feedback_runtime;
#[path = "../src/worker_lease.rs"]
mod worker_lease;
use pharos_server::{
    TenantCatalog, TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    feedback::{Actor, Authority, Candidate, Ledger, Target},
    product_feedback::{Config, FixedEvidenceFiles, Policy},
};
use product_feedback_runtime::{Binding, ProductFeedbackRuntime, Provider};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Clone)]
struct Fixture {
    root: std::path::PathBuf,
    live: bool,
}
impl Authority for Fixture {
    fn allowed(&self, _: &str, _: &Actor, _: &str, _: Option<&str>) -> bool {
        self.live
    }
}
impl Policy for Fixture {
    fn reviewer_current(&self, _: &str, _: &str, _: &str, _: &str) -> bool {
        self.live
    }
    fn binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        self.live
    }
    fn security_binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        self.live
    }
    fn return_agent_current(&self, _: &str, _: &str, _: &ChatActor) -> bool {
        self.live
    }
}
impl Provider for Fixture {
    fn tenant(&self, id: &str) -> Option<TenantRuntime> {
        TenantCatalog::open(&self.root)
            .ok()?
            .resolve(&TenantId::parse(id).ok()?)
            .ok()
    }
    fn approval_request(&self, _: &TenantRuntime, _: &Ledger, _: &Candidate) -> Option<String> {
        None
    }
    fn pending_reopen(
        &self,
        _: &TenantRuntime,
        _: &Ledger,
        _: &Candidate,
    ) -> Result<Option<(String, String)>, &'static str> {
        Ok(None)
    }
    fn complete_decision(
        &self,
        _: &TenantRuntime,
        _: &Candidate,
        _: &str,
        _: &str,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn pending_evidence(
        &self,
        _: &TenantRuntime,
        _: &Ledger,
        _: &Candidate,
    ) -> Result<
        Vec<(
            pharos_server::product_feedback::EvidenceKind,
            String,
            String,
        )>,
        &'static str,
    > {
        Ok(Vec::new())
    }
}
fn chat(id: &str, kind: ChatActorKind) -> ChatActor {
    ChatActor {
        kind,
        actor_id: id.into(),
        owner_principal_id: "pai".into(),
        membership_instance: "member".into(),
        session_ref: None,
    }
}
fn fixture() -> (tempfile::TempDir, Fixture, Binding) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("catalog");
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let source = catalog
        .bootstrap(&TenantId::parse("source").unwrap())
        .unwrap();
    let maintenance = catalog
        .bootstrap(&TenantId::parse("maintenance").unwrap())
        .unwrap();
    Ledger::initialize(&source).unwrap();
    pharos_server::product_feedback::initialize(&source).unwrap();
    let source_store = source.initialize_collaboration().unwrap();
    let source_owner = chat("pai", ChatActorKind::User);
    let source_channel = source_store
        .create_channel(&source_owner, "source", "Source")
        .unwrap()
        .channel_id;
    let return_agent = chat("agent", ChatActorKind::Agent);
    source_store
        .set_member(
            &source_owner,
            &source_channel,
            &return_agent,
            "member",
            true,
        )
        .unwrap();
    let store = maintenance.initialize_collaboration().unwrap();
    let maintainer = chat("pai", ChatActorKind::User);
    let channel = store
        .create_channel(&maintainer, "public", "Maintenance")
        .unwrap()
        .channel_id;
    let security = store
        .create_channel(&maintainer, "private", "Security")
        .unwrap()
        .channel_id;
    let config = Config {
        maintenance_tenant: "maintenance".into(),
        maintenance_channel: channel,
        security_channel: security,
        target: Target {
            owner: "fixed".into(),
            repo: "product".into(),
            repository_id: 7,
            revision: "v1".into(),
            review_required: true,
        },
        max_per_day: 10,
        max_bytes_per_day: 1024,
        evidence_files: FixedEvidenceFiles {
            release_receipt: tmp.path().join("release"),
            verification_receipt: tmp.path().join("verification"),
        },
    };
    let binding = Binding {
        source_tenant: "source".into(),
        source_channel,
        config,
        maintainer,
        return_agent: Some(return_agent),
    };
    (tmp, Fixture { root, live: true }, binding)
}
#[test]
fn explicit_configuration_preflight_and_cancellation_are_fail_closed() {
    let (_dir, provider, binding) = fixture();
    let disabled = ProductFeedbackRuntime::new(false, vec![], 1, 1, provider.clone()).unwrap();
    assert!(disabled.preflight().is_ok());
    assert_eq!(disabled.run_once(&AtomicBool::new(false)).unwrap(), 0);
    assert!(ProductFeedbackRuntime::new(true, vec![], 1, 1, provider.clone()).is_err());
    assert!(
        ProductFeedbackRuntime::new(
            true,
            vec![binding.clone(), binding.clone()],
            1,
            1,
            provider.clone()
        )
        .is_err()
    );
    let runtime =
        ProductFeedbackRuntime::new(true, vec![binding.clone()], 1, 1, provider.clone()).unwrap();
    runtime.preflight().unwrap();
    let cancelled = AtomicBool::new(true);
    assert_eq!(runtime.run_once(&cancelled).unwrap(), 0);
    let revoked = ProductFeedbackRuntime::new(
        true,
        vec![binding],
        1,
        1,
        Fixture {
            live: false,
            ..provider
        },
    )
    .unwrap();
    assert!(revoked.preflight().is_err());
    cancelled.store(false, Ordering::Release);
    assert_eq!(revoked.run_once(&cancelled).unwrap(), 0);
}
#[tokio::test]
async fn configured_runner_stops_and_retains_real_worker_lease() {
    let (dir, provider, binding) = fixture();
    let root = dir.path().join("lease");
    std::fs::create_dir(&root).unwrap();
    let lease = Arc::new(worker_lease::WorkerLease::acquire(&root).unwrap());
    let runtime = ProductFeedbackRuntime::new(true, vec![binding], 1, 1, provider).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = product_feedback_runtime::start(runtime, cancel.clone(), lease.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(worker_lease::WorkerLease::acquire(&root).is_err());
    cancel.store(true, Ordering::Release);
    handle.await.unwrap();
    drop(lease);
    assert!(worker_lease::WorkerLease::acquire(&root).is_ok());
}

#[derive(Clone)]
struct BlockingFixture {
    base: Fixture,
    entered: std::sync::mpsc::Sender<()>,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}
impl Authority for BlockingFixture {
    fn allowed(&self, t: &str, a: &Actor, c: &str, th: Option<&str>) -> bool {
        self.base.allowed(t, a, c, th)
    }
}
impl Policy for BlockingFixture {
    fn reviewer_current(&self, _: &str, _: &str, _: &str, _: &str) -> bool {
        true
    }
    fn binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        true
    }
    fn security_binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        true
    }
    fn return_agent_current(&self, _: &str, _: &str, _: &ChatActor) -> bool {
        true
    }
}
impl Provider for BlockingFixture {
    fn tenant(&self, id: &str) -> Option<TenantRuntime> {
        if self.calls.fetch_add(1, Ordering::SeqCst) >= 2 {
            let _ = self.entered.send(());
            let (lock, cv) = &*self.gate;
            let mut ready = lock.lock().unwrap();
            while !*ready {
                ready = cv.wait(ready).unwrap();
            }
        }
        self.base.tenant(id)
    }
    fn approval_request(&self, _: &TenantRuntime, _: &Ledger, _: &Candidate) -> Option<String> {
        None
    }
    fn pending_reopen(
        &self,
        _: &TenantRuntime,
        _: &Ledger,
        _: &Candidate,
    ) -> Result<Option<(String, String)>, &'static str> {
        Ok(None)
    }
    fn complete_decision(
        &self,
        _: &TenantRuntime,
        _: &Candidate,
        _: &str,
        _: &str,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn pending_evidence(
        &self,
        _: &TenantRuntime,
        _: &Ledger,
        _: &Candidate,
    ) -> Result<
        Vec<(
            pharos_server::product_feedback::EvidenceKind,
            String,
            String,
        )>,
        &'static str,
    > {
        Ok(Vec::new())
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn aborted_runner_keeps_lease_until_blocking_pass_finishes() {
    let (dir, provider, binding) = fixture();
    let root = dir.path().join("blocking-lease");
    std::fs::create_dir(&root).unwrap();
    let lease = Arc::new(worker_lease::WorkerLease::acquire(&root).unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let provider = BlockingFixture {
        base: provider,
        entered: tx,
        gate: gate.clone(),
        calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let runtime = ProductFeedbackRuntime::new(true, vec![binding], 1, 1, provider).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = product_feedback_runtime::start(runtime, cancel, lease.clone())
        .await
        .unwrap()
        .unwrap();
    tokio::task::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_secs(5)))
        .await
        .unwrap()
        .unwrap();
    handle.abort();
    let _ = handle.await;
    drop(lease);
    assert!(worker_lease::WorkerLease::acquire(&root).is_err());
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if worker_lease::WorkerLease::acquire(&root).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("blocking runner did not release worker lease");
}

#[test]
fn private_intake_and_return_run_idempotently_through_real_stores() {
    use pharos_server::feedback::{SecurityClass, Submission};
    let (_dir, provider, binding) = fixture();
    let source = provider.tenant("source").unwrap();
    let source_store = source.collaboration().unwrap();
    let actor = Actor {
        kind: "user".into(),
        id: "pai".into(),
        owner: "pai".into(),
        membership: "member".into(),
    };
    let source_chat = chat("pai", ChatActorKind::User);
    let thread = source_store
        .create_thread(
            &source_chat,
            "security-thread",
            &binding.source_channel,
            "Private",
        )
        .unwrap()
        .thread_id;
    let mut ledger = Ledger::open(&source).unwrap();
    let submitted = ledger
        .submit(
            &provider,
            &actor,
            &binding.source_channel,
            &binding.config.target,
            "security",
            &Submission {
                security_class: SecurityClass::PrivateSecurity,
                title: "Sensitive".into(),
                body: "Keep this private".into(),
                source_thread: Some(thread.clone()),
                review_thread: Some(thread.clone()),
                return_to_thread: true,
            },
        )
        .unwrap();
    let maintenance = provider
        .tenant("maintenance")
        .unwrap()
        .collaboration()
        .unwrap();
    let runtime =
        ProductFeedbackRuntime::new(true, vec![binding.clone()], 8, 1, provider.clone()).unwrap();
    runtime.preflight().unwrap();
    let cancel = AtomicBool::new(false);
    assert_eq!(runtime.run_once(&cancel).unwrap(), 1);
    assert_eq!(runtime.run_once(&cancel).unwrap(), 1);
    assert_eq!(
        maintenance
            .tasks(&binding.maintainer, &binding.config.security_channel)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        source_store
            .messages(&source_chat, &binding.source_channel, &thread)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        pharos_server::product_feedback::receipt(
            &source,
            &ledger,
            &provider,
            &actor,
            &binding.source_channel,
            &submitted.id,
            &binding.config,
            &maintenance,
            &binding.maintainer
        )
        .unwrap()
        .status,
        "triaged"
    );
}

/// Exercises the concrete operator adapter against real isolated identity and
/// Chat membership stores; this is not an HTTP/GitHub acceptance test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn operator_security_audience_rejects_extra_or_revoked_members() {
    use pharos_server::bootstrap::{BootstrapOwner, initialize_new, open_ready};
    use pharos_server::identity::build_auth;
    use pharos_server_host::{
        HostConfig, auth_config,
        feedback_runtime::{FeedbackBinding, FeedbackRuntime},
        worker::SecretRef,
    };
    use pharos_server_http::server_identity::tenant_bridge::{
        BetterAuthSessions, IdentityTenantBridge,
    };
    use product_feedback_runtime::{OperatorBinding, OperatorProvider, SecurityAudience};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("identity");
    let host = HostConfig::new("https://fixture.test").unwrap();
    let synthetic = "synthetic-secret-at-least-thirty-two-bytes";
    let status = initialize_new(
        &root,
        auth_config(synthetic.into(), &host),
        BootstrapOwner {
            email: "operator@example.test",
            name: "Operator",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let handles = open_ready(&root).await.unwrap();
    let tenant = status.tenant_id.unwrap();
    let principal = status.owner_id.unwrap();
    let tenant_id = TenantId::parse(&tenant).unwrap();
    let membership = handles
        .tenants
        .membership_id(&principal, &tenant_id)
        .await
        .unwrap();
    let (_, rt) = handles
        .tenants
        .resolve(&principal, &tenant_id)
        .await
        .unwrap();
    let chat = rt.collaboration().unwrap();
    let owner = ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let public = chat
        .create_channel(&owner, "public-adapter", "Public")
        .unwrap()
        .channel_id;
    let secure = chat
        .create_channel(&owner, "private-adapter", "Private")
        .unwrap()
        .channel_id;
    let auth = build_auth(auth_config(synthetic.into(), &host), &handles.identity)
        .await
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: BetterAuthSessions(auth),
        tenants: handles.tenants,
    });
    let secret_file = dir.path().join("fixture-token");
    std::fs::write(&secret_file, b"synthetic-token").unwrap();
    std::fs::set_permissions(&secret_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let feedback = FeedbackRuntime {
        entries: vec![FeedbackBinding {
            tenant: tenant.clone(),
            channel: public.clone(),
            repository_owner: "fixed".into(),
            repository_name: "product".into(),
            repository_id: 7,
            revision: "v1".into(),
            review_required: true,
            github_secret: SecretRef::File {
                path: secret_file.to_string_lossy().into_owned(),
            },
            return_agent_id: None,
            return_agent_secret: None,
        }],
        bridge,
    };
    let config = Config {
        maintenance_tenant: tenant.clone(),
        maintenance_channel: public.clone(),
        security_channel: secure.clone(),
        target: Target {
            owner: "fixed".into(),
            repo: "product".into(),
            repository_id: 7,
            revision: "v1".into(),
            review_required: true,
        },
        max_per_day: 10,
        max_bytes_per_day: 1024,
        evidence_files: FixedEvidenceFiles {
            release_receipt: dir.path().join("release"),
            verification_receipt: dir.path().join("verify"),
        },
    };
    let binding = Binding {
        source_tenant: tenant.clone(),
        source_channel: public.clone(),
        config: config.clone(),
        maintainer: owner.clone(),
        return_agent: None,
    };
    let provider = OperatorProvider::new(
        feedback,
        vec![OperatorBinding {
            binding,
            security_audience: vec![SecurityAudience {
                principal: principal.clone(),
                membership: membership.clone(),
                role: "owner".into(),
            }],
        }],
    )
    .unwrap();
    drop(chat);
    tokio::task::spawn_blocking(move || {
        let chat = rt.collaboration().unwrap();
        assert!(chat.threads(&owner, &public).is_ok());
        assert!(provider.binding_current(&tenant, &public, &config));
        assert!(provider.security_binding_current(&tenant, &public, &config));
        let extra = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "unexpected".into(),
            owner_principal_id: "unexpected".into(),
            membership_instance: "unknown".into(),
            session_ref: None,
        };
        chat.set_member(&owner, &secure, &extra, "member", true)
            .unwrap();
        assert!(!provider.security_binding_current(&tenant, &public, &config));
        chat.set_member(&owner, &secure, &extra, "member", false)
            .unwrap();
        assert!(provider.security_binding_current(&tenant, &public, &config));

        // Revoke the synthetic identity membership after preflight while leaving
        // the independent Chat membership untouched. This is the stale-cache case.
        let identity_db = rusqlite::Connection::open(root.join("identity.sqlite")).unwrap();
        assert_eq!(
            identity_db
                .execute("DELETE FROM member WHERE id = ?1", [&membership])
                .unwrap(),
            1
        );
        assert!(chat.threads(&owner, &public).is_ok());
        assert!(!provider.binding_current(&tenant, &public, &config));
    })
    .await
    .unwrap();
}
