//! Explicit live-provider smoke: synthetic tenant and local task, no external issue.
use crate::{
    HostConfig,
    worker::{SecretRef, WorkerBinding, WorkerConfig},
};
use pharos_server::{
    TenantId,
    agents::{Authority, Registry, User},
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
};
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Cancel even if provider polling times out or an assertion unwinds.
struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

// Only fixed, synthetic metadata and whitelisted state may be written here.
fn evidence(path: &Path, value: &serde_json::Value) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(serde_json::to_string(value).unwrap().as_bytes())
        .unwrap();
    file.sync_all().unwrap();
}

struct FixtureAuthority {
    tenant: String,
    owner: String,
    membership: String,
}
impl Authority for FixtureAuthority {
    fn membership_current(&self, tenant: &str, owner: &str, membership: &str) -> bool {
        tenant == self.tenant && owner == self.owner && membership == self.membership
    }
    fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit OpenCode Go provider smoke; consumes live model usage"]
async fn opencode_go_real_model_creates_synthetic_task() {
    let evidence_parent = std::path::PathBuf::from(
        std::env::var_os("PHAROS_SUPERAGENT_EVIDENCE_PARENT")
            .expect("private evidence parent required"),
    );
    assert!(evidence_parent.is_absolute());
    let meta = std::fs::symlink_metadata(&evidence_parent).unwrap();
    assert!(
        meta.is_dir() && meta.permissions().mode() & 0o777 == 0o700,
        "private evidence parent required"
    );
    let evidence_dir = tempfile::Builder::new()
        .prefix("superagent-real-model-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&evidence_parent)
        .unwrap();
    assert_eq!(
        std::fs::metadata(evidence_dir.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let evidence_root = evidence_dir.keep();
    evidence(
        &evidence_root.join("started.json"),
        &serde_json::json!({"provider":"opencode-go","model":"glm-5.3-flash","phase":"started","synthetic":true}),
    );
    assert!(
        std::env::var_os("PHAROS_REAL_MODEL_SMOKE").is_none(),
        "PHAROS_REAL_MODEL_SMOKE must be unset: it removes create_task from the provider tools"
    );
    assert!(
        std::env::var_os("OPENCODE_API_KEY").is_some(),
        "registry-injected model credential required"
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let secret = "synthetic-test-secret-thirty-two-bytes";
    let mut config = HostConfig::new("https://pharos.constpi.com").unwrap();
    let init = initialize_new(
        &root,
        crate::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "smoke@example.test",
            name: "Smoke",
            password: "SyntheticPassword123!",
            organization_name: "Smoke",
            organization_slug: "smoke",
        },
    )
    .await
    .unwrap();
    let tenant = init.tenant_id.unwrap();
    let owner = init.owner_id.unwrap();
    let handles = open_ready(&root).await.unwrap();
    let tid = TenantId::parse(&tenant).unwrap();
    let membership = handles.tenants.membership_id(&owner, &tid).await.unwrap();
    let (_, runtime) = handles.tenants.resolve(&owner, &tid).await.unwrap();
    let store = runtime.collaboration().unwrap();
    let mut registry = Registry::open(&runtime).unwrap();
    let authority = FixtureAuthority {
        tenant: tenant.clone(),
        owner: owner.clone(),
        membership: membership.clone(),
    };
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &authority,
            &User {
                principal: &owner,
                membership: &membership,
            },
            "Smoke Agent",
            None,
            None,
            expires,
            &["channel.read".into(), "task.create".into()],
        )
        .unwrap();
    let user = ChatActor {
        kind: ChatActorKind::User,
        actor_id: owner.clone(),
        owner_principal_id: owner.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let member = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: owner.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let channel = store
        .create_channel(&user, "smoke-channel", "Synthetic")
        .unwrap()
        .channel_id;
    let thread = store
        .create_thread(&user, "smoke-thread", &channel, "Synthetic task")
        .unwrap()
        .thread_id;
    store
        .set_member(&user, &channel, &member, "member", true)
        .unwrap();
    let token_file = dir.path().join("agent");
    std::fs::write(&token_file, token).unwrap();
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let evidence_tenant = tenant.clone();
    let evidence_owner = owner.clone();
    let evidence_membership = membership.clone();
    let evidence_channel = channel.clone();
    let evidence_thread = thread.clone();
    let binding = WorkerBinding { allowed_models: Vec::new(),
        tenant: tenant.clone(),
        channel: channel.clone(),
        principal: owner,
        member_instance: membership,
        agent: agent.id,
        model_ref: "opencode-go".into(),
        model: "glm-5.3-flash".into(),
        instructions: format!(
            "Use the create_task tool exactly once with threadId {thread} and objective Inspect synthetic issue. Then respond done. This is a local test."
        ),
        max_steps: 3,
        max_tools: 1,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
        agent_secret: SecretRef::File {
            path: token_file.to_str().unwrap().into(),
        },
        model_secret: SecretRef::Environment {
            name: "OPENCODE_API_KEY".into(),
        },
    };
    // Mirror orchestration::model_pin exactly, including the NUL separator.
    let selected = binding.binding();
    let expected_model_pin = format!("{}\0{}", selected.model_ref, selected.model_config_revision);
    let task_model_pin = expected_model_pin.clone();
    config.worker = Some(WorkerConfig {
        version: 1,
        enabled: true,
        poll_seconds: 1,
        bindings: vec![binding],
        subscriptions: vec![],
        feedback_bindings: vec![],
        product_feedback_bindings: vec![],
    });
    assert!(
        !config.scripted_worker && config.test_model_factory.is_none(),
        "real model factory required"
    );
    let stop = CancelOnDrop(config.worker_cancelled.clone());
    let lifecycle = crate::host_lifecycle::HostLifecycle::from_config(&config);
    drop(registry);
    drop(handles);
    let router_result = crate::router(root.clone(), web, secret.into(), config).await;
    let router = match router_result {
        Ok(router) => router,
        Err(_) => {
            let drained = matches!(
                tokio::time::timeout(Duration::from_secs(20), lifecycle.cancel_and_wait()).await,
                Ok(Ok(()))
            );
            evidence(
                &evidence_root.join("result.json"),
                &serde_json::json!({"outcome":"router_failed","drained":drained}),
            );
            panic!("synthetic host router failed");
        }
    };
    // A test-task panic is observed as JoinError, so the owner can still drain
    // the Host and export safe evidence before failing the test.
    let task = tokio::spawn(async move {
        store.post_message(&user, "smoke-wake", &channel, &thread, "Create the synthetic task as instructed.").map_err(|_| "wake_failed")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(100);
        loop {
            let db = runtime.open_database().map_err(|_| "db_unavailable")?;
            let receipt: i64 = db.query_row("SELECT count(*) FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE r.id=(SELECT id FROM sa_run WHERE channel=?1 ORDER BY rowid DESC LIMIT 1) AND r.model_ref=?2 AND t.name='create_task' AND t.state='complete' AND r.status='complete'", [&channel, &task_model_pin], |r| r.get(0)).map_err(|_| "query_failed")?;
            let task = store.task(&user, &channel, &thread).ok();
            if receipt == 1 && task.as_ref().is_some_and(|t| t.objective == "Inspect synthetic issue" && t.state == "ready" && t.review_policy == "required") { return Ok::<(), &'static str>(()); }
            if tokio::time::Instant::now() >= deadline { return Err("deadline"); }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }).await;
    let outcome = match task {
        Ok(Ok(())) => "complete",
        Ok(Err(reason)) => reason,
        Err(_) => "test_task_panicked",
    };
    drop(router);
    let drained = matches!(
        tokio::time::timeout(Duration::from_secs(20), lifecycle.cancel_and_wait()).await,
        Ok(Ok(()))
    );
    drop(stop);
    // Reopen the local fixture solely to export a strict whitelist; never copy
    // its BetterAuth DB, agent token, model response, raw arguments or receipt.
    let summary = async {
        let h = open_ready(&root).await.ok()?;
        let tid = TenantId::parse(&evidence_tenant).ok()?;
        let (_, runtime) = h.tenants.resolve(&evidence_owner, &tid).await.ok()?;
        let db = runtime.open_database().ok()?;
        let run: Option<(String, String, i64, i64)> = db.query_row("SELECT status, model_ref, steps, tools FROM sa_run WHERE channel=?1 ORDER BY rowid DESC LIMIT 1", [&evidence_channel], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).ok();
        let complete_tools: i64 = db.query_row("SELECT count(*) FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE r.id=(SELECT id FROM sa_run WHERE channel=?1 ORDER BY rowid DESC LIMIT 1) AND r.model_ref=?2 AND t.name='create_task' AND t.state='complete' AND r.status='complete'", [&evidence_channel, &expected_model_pin], |r| r.get(0)).ok()?;
        let actor = ChatActor { kind: ChatActorKind::User, actor_id: evidence_owner.clone(), owner_principal_id: evidence_owner.clone(), membership_instance: evidence_membership.clone(), session_ref: None };
        let store = runtime.collaboration().ok()?;
        let task = store.task(&actor, &evidence_channel, &evidence_thread).ok();
        let run = run.map(|(status, model_ref, steps, tools)| serde_json::json!({"status":match status.as_str() { "complete"=>"complete", "running"=>"running", "model_error"=>"model_error", "budget"=>"budget", "unknown"=>"unknown", _=>"other" },"model_ref":if model_ref.split_once('\0').is_some_and(|(name, _)| name == "opencode-go") { "opencode-go" } else { "other" },"model_revision_matches":model_ref == expected_model_pin,"steps":steps,"tools":tools}));
        let task = task.map(|t| serde_json::json!({"objective":if t.objective == "Inspect synthetic issue" { "Inspect synthetic issue" } else { "other" },"state":if t.state == "ready" { "ready" } else { "other" },"review_policy":if t.review_policy == "required" { "required" } else { "other" }}));
        Some(serde_json::json!({"run":run,"create_task_complete_count":complete_tools,"task":task}))
    }.await;
    evidence(
        &evidence_root.join("result.json"),
        &serde_json::json!({"outcome":outcome,"drained":drained,"summary":summary}),
    );
    assert!(drained, "synthetic host did not drain");
    assert!(summary.is_some(), "whitelisted evidence unavailable");
    assert_eq!(
        outcome, "complete",
        "synthetic real-provider task did not complete"
    );
    eprintln!(
        "real_provider=opencode-go model=glm-5.3-flash task_created=true tool_receipts=1 evidence_retained=true"
    );
}
