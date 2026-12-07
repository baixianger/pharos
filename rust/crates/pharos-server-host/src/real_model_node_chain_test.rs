//! Ignored, synthetic full chain; the provider is real and usage is bounded.
use super::*;
use crate::worker::{RealModelBudget, SecretRef, WorkerBinding};
use pharos_server::agents::{Authority, Registry, User};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicUsize},
};

const EXPECTED_OBJECTIVE: &str = "Synthetic details";

struct FixtureAuthority {
    tenant: String,
    owner: String,
    membership: String,
}
impl Authority for FixtureAuthority {
    fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
        t == self.tenant && p == self.owner && m == self.membership
    }
    fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
}
fn file(path: &Path, data: &[u8]) {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    f.write_all(data).unwrap();
    f.sync_all().unwrap();
}
fn digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
}
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
async fn node_once(binary: &Path, device: &Path, grant: &Path, journal: &Path) {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(binary);
    cmd.arg("node-worker")
        .arg("--device-file")
        .arg(device)
        .arg("--grant-file")
        .arg(grant)
        .arg("--journal-dir")
        .arg(journal)
        .arg("--once")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    let mut child = Child(cmd.spawn().expect("spawn actual node worker"));
    let until = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success(), "node worker failed");
            break;
        }
        assert!(std::time::Instant::now() < until, "node worker deadline");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
fn wake_check(
    runtime: Arc<pharos_server::TenantRuntime>,
    channel: String,
    agent: String,
    thread: String,
    message: String,
    sequence: i64,
) -> Arc<dyn Fn(&str) -> bool + Send + Sync> {
    Arc::new(move |run| {
        let verify = || -> Option<bool> {
            let db = runtime.open_database().ok()?;
            let (id, ic, body, rc, ra): (String,String,String,String,String) = db.query_row("SELECT i.id,i.channel,i.body,r.channel,r.agent FROM sa_inbox i JOIN sa_run r ON r.id=i.run WHERE r.id=?1", [run], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).ok()?;
            let v: Value = serde_json::from_str(&body).ok()?;
            Some(
                id == format!("channel-event:{agent}:{sequence}")
                    && ic == channel
                    && rc == channel
                    && ra == agent
                    && v["source"] == "channel"
                    && v["kind"] == "message_posted"
                    && v["entity"] == format!("{thread}:{message}")
                    && v["threadId"] == thread,
            )
        };
        verify().unwrap_or(false)
    })
}

fn safe_summary(
    runtime: &pharos_server::TenantRuntime,
    budget: &RealModelBudget,
    pin: &str,
) -> Option<Value> {
    let run_id = budget.first_run.lock().ok()?.clone()?;
    let db = runtime.open_database().ok()?;
    let (status, actual_pin, steps, tools): (String, String, i64, i64) = db
        .query_row(
            "SELECT status,model_ref,steps,tools FROM sa_run WHERE id=?1",
            [&run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()?;
    let status = match status.as_str() {
        "ready" => "ready",
        "running" => "running",
        "modeling" => "modeling",
        "complete" => "complete",
        "model_error" => "model_error",
        "budget" => "budget",
        "waiting" => "waiting",
        "unknown" => "unknown",
        _ => "other",
    };
    let mut tool_summary = Vec::new();
    for name in [
        "create_task",
        "list_execution_targets",
        "dispatch_task",
        "read_thread",
    ] {
        let counts:(i64,i64,i64,i64)=db.query_row("SELECT count(*),coalesce(sum(state='complete'),0),coalesce(sum(state='pending'),0),coalesce(sum(state='unknown'),0) FROM sa_tool WHERE run=?1 AND name=?2",[&run_id,name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).ok()?;
        tool_summary.push(json!({"name":name,"total":counts.0,"complete":counts.1,"pending":counts.2,"unknown":counts.3}));
    }
    let other:i64=db.query_row("SELECT count(*) FROM sa_tool WHERE run=?1 AND name NOT IN ('create_task','list_execution_targets','dispatch_task','read_thread')",[&run_id],|r|r.get(0)).ok()?;
    Some(
        json!({"status":status,"model_pin_matches":actual_pin==pin,"steps":steps,"tools":tools,"tool_counts":tool_summary,"other_tool_count":other}),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit real OpenCode model and actual CLI synthetic full chain"]
async fn real_model_dispatches_actual_node_and_human_reviews() {
    assert!(std::env::var_os("PHAROS_REAL_MODEL_SMOKE").is_none());
    assert!(std::env::var_os("OPENCODE_API_KEY").is_some());
    let binary =
        PathBuf::from(std::env::var_os("PHAROS_NODE_WORKER_BINARY").expect("actual node binary"));
    assert!(binary.is_absolute());
    let binary_hash = digest(&binary);
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let source_paths = [
        src.join("worker.rs"),
        src.join("product_feedback_fullchain_test.rs"),
        src.join("real_model_node_chain_test.rs"),
    ];
    let source_hashes: Vec<_> = source_paths.iter().map(|path| digest(path)).collect();
    let evidence_parent = PathBuf::from(
        std::env::var_os("PHAROS_SUPERAGENT_EVIDENCE_PARENT").expect("private evidence parent"),
    );
    let evidence_meta = std::fs::symlink_metadata(&evidence_parent).unwrap();
    assert!(
        evidence_parent.is_absolute()
            && evidence_meta.is_dir()
            && !evidence_meta.file_type().is_symlink()
            && evidence_meta.permissions().mode() & 0o777 == 0o700
    );
    let evidence = tempfile::Builder::new()
        .prefix("real-node-chain-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&evidence_parent)
        .unwrap()
        .keep();
    file(&evidence.join("started.json"),json!({"phase":"started","provider":"opencode-go","model":"glm-5.3-flash","synthetic":true}).to_string().as_bytes());
    let dir = tempfile::Builder::new()
        .prefix("real-node-work-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    file(&web.join("index.html"), b"fixture");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}");
    let secret = "synthetic-test-secret-thirty-two-bytes";
    let config = HostConfig::local_loopback(&origin).unwrap();
    let init = initialize_new(
        &root,
        crate::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "chain@example.test",
            name: "Chain",
            password: "SyntheticPassword123!",
            organization_name: "Chain",
            organization_slug: "chain",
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
    let runtime = Arc::new(runtime);
    let store = runtime.collaboration().unwrap();
    let user = ChatActor {
        kind: ChatActorKind::User,
        actor_id: owner.clone(),
        owner_principal_id: owner.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let mut registry = Registry::open(&runtime).unwrap();
    let auth = FixtureAuthority {
        tenant: tenant.clone(),
        owner: owner.clone(),
        membership: membership.clone(),
    };
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &auth,
            &User {
                principal: &owner,
                membership: &membership,
            },
            "Synthetic Agent",
            None,
            None,
            expiry,
            &[
                "channel.read".into(),
                "task.create".into(),
                "task.dispatch".into(),
            ],
        )
        .unwrap();
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: owner.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let channel = store
        .create_channel(&user, "chain-channel", "Synthetic")
        .unwrap()
        .channel_id;
    let thread = store
        .create_thread(&user, "chain-thread", &channel, "Synthetic")
        .unwrap()
        .thread_id;
    store
        .set_member(&user, &channel, &agent_actor, "member", true)
        .unwrap();
    let token_file = dir.path().join("agent");
    file(&token_file, token.as_bytes());
    drop(registry);
    drop(handles);
    // Bootstrap the actual HTTP routes without starting a model worker.
    let bootstrap_lifecycle = crate::host_lifecycle::HostLifecycle::from_config(&config);
    let bootstrap = crate::router(root.clone(), web.clone(), secret.into(), config)
        .await
        .unwrap();
    let bootstrap_task =
        tokio::spawn(async move { axum::serve(listener, bootstrap).await.unwrap() });
    let bootstrap_guard = AbortOnDrop(bootstrap_task.abort_handle());
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let login = client
        .post(format!("{origin}/auth/sign-in/email"))
        .header(header::HOST, address.to_string())
        .header(header::ORIGIN, &origin)
        .json(&json!({"email":"chain@example.test","password":"SyntheticPassword123!"}))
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
    let prefix = format!("{origin}/api/v1/tenants/{tenant}");
    let challenge = ok(client
        .post(format!("{prefix}/nodes/challenges"))
        .header(header::HOST, address.to_string())
        .header(header::ORIGIN, &origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap())
    .await;
    use ed25519_dalek::{Signer, SigningKey};
    use pharos_protocol::node_enrollment::EnrollmentProof;
    let signing = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: origin.clone(),
        tenant: tenant.clone(),
        principal: owner.clone(),
        challenge_id: challenge["challengeId"].as_str().unwrap().into(),
        nonce: challenge["nonce"].as_str().unwrap().into(),
        expires_at: challenge["expiresAt"].as_i64().unwrap(),
        local_node_id: "fixture-node".into(),
        public_key: hex::encode(signing.verifying_key().as_bytes()),
    };
    let signature = hex::encode(signing.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let enrolled = ok(client
        .post(format!("{prefix}/nodes/enrollments"))
        .header(header::HOST, address.to_string())
        .header(header::ORIGIN, &origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({"proof":proof,"signature":signature}))
        .send()
        .await
        .unwrap())
    .await;
    let node = enrolled["nodeId"].as_str().unwrap().to_owned();
    let effects = Arc::new(AtomicUsize::new(0));
    let request_ids = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let observed = effects.clone();
    let observed_ids = request_ids.clone();
    let owner_router = axum::Router::new().route("/api/v1/sessions/{id}/messages", axum::routing::post(move |headers:axum::http::HeaderMap, axum::Json(body):axum::Json<Value>| {
        let observed=observed.clone();
        let observed_ids=observed_ids.clone();
        async move {
            assert!(headers.get(header::AUTHORIZATION).is_some_and(|value| value == "Bearer synthetic-owner-token"), "owner authorization rejected");
            assert!(body["text"] == EXPECTED_OBJECTIVE, "unexpected synthetic owner text");
            let request_id = body["requestId"].as_str().filter(|id| !id.is_empty()).expect("missing owner request ID");
            observed_ids.lock().unwrap().push(request_id.to_owned());
            observed.fetch_add(1,Ordering::SeqCst);
            axum::Json(json!({"sessionId":"session-1","status":"completed","assistantText":["bounded answer"]}))
        }
    }));
    let owner_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
    let owner_task =
        tokio::spawn(async move { axum::serve(owner_listener, owner_router).await.unwrap() });
    let owner_guard = AbortOnDrop(owner_task.abort_handle());
    let device = dir.path().join("device");
    let grant = dir.path().join("grant");
    let owner_token = dir.path().join("owner-token");
    let journal = dir.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    file(&owner_token, b"synthetic-owner-token");
    file(&device,json!({"base":format!("{origin}/"),"origin":origin,"tenant":tenant,"nodeId":node,"credential":enrolled["credential"]}).to_string().as_bytes());
    file(&grant,json!({"base":format!("{origin}/"),"origin":origin,"tenant":tenant,"nodeId":node,"grantId":"fixture-grant","channelId":channel,"sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":owner_token,"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true}).to_string().as_bytes());
    node_once(&binary, &device, &grant, &journal).await;
    assert_eq!(
        store
            .execution_targets(&agent_actor, &channel)
            .unwrap()
            .len(),
        1
    );
    assert!(store.tasks(&user, &channel).unwrap().is_empty());
    bootstrap_task.abort();
    let _ = bootstrap_task.await;
    drop(bootstrap_guard);
    tokio::time::timeout(
        Duration::from_secs(20),
        bootstrap_lifecycle.cancel_and_wait(),
    )
    .await
    .unwrap()
    .unwrap();
    // Establish the expected durable event before any model worker starts.
    let message = store
        .post_message(
            &user,
            "chain-wake",
            &channel,
            &thread,
            "Create and dispatch the synthetic task as instructed.",
        )
        .unwrap();
    let entity = format!("{thread}:{}", message.id);
    let events = store.pending_events(&agent_actor, &channel, 100).unwrap();
    let matching: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "message_posted" && event.entity_id == entity)
        .collect();
    assert_eq!(matching.len(), 1);
    let verifier = wake_check(
        runtime.clone(),
        channel.clone(),
        agent.id.clone(),
        thread.clone(),
        message.id,
        matching[0].sequence,
    );
    let budget = RealModelBudget::new(6, verifier);
    let mut config = HostConfig::local_loopback(&origin).unwrap();
    let binding = WorkerBinding { allowed_models: Vec::new(),
        tenant: tenant.clone(),
        channel: channel.clone(),
        principal: owner.clone(),
        member_instance: membership.clone(),
        agent: agent.id.clone(),
        model_ref: "opencode-go".into(),
        model: "glm-5.3-flash".into(),
        instructions: format!(
            "Call create_task exactly once with precisely the JSON arguments between BEGIN_ARGS and END_ARGS; copy the objective string exactly without punctuation changes.\nBEGIN_ARGS\n{}\nEND_ARGS\nThen call list_execution_targets and dispatch_task once using its sole target and the task revision from create_task. Stop after dispatch.",
            json!({"threadId": thread, "objective": EXPECTED_OBJECTIVE})
        ),
        max_steps: 6,
        max_tools: 4,
        budget_ms: 120000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
        agent_secret: SecretRef::File {
            path: token_file.to_str().unwrap().into(),
        },
        model_secret: SecretRef::Environment {
            name: "OPENCODE_API_KEY".into(),
        },
    };
    let selected = binding.binding();
    let pin = format!("{}\0{}", selected.model_ref, selected.model_config_revision);
    config.worker = Some(WorkerConfig {
        version: 1,
        enabled: true,
        poll_seconds: 1,
        bindings: vec![binding],
        subscriptions: vec![],
        feedback_bindings: vec![],
        product_feedback_bindings: vec![],
    });
    assert!(!config.scripted_worker);
    config.test_model_factory = Some(budget.factory());
    let lifecycle = crate::host_lifecycle::HostLifecycle::from_config(&config);
    let cancel_guard = CancelOnDrop(config.worker_cancelled.clone());
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let worker_router = crate::router(root.clone(), web, secret.into(), config).await;
    if worker_router.is_err() {
        let drained = matches!(
            tokio::time::timeout(Duration::from_secs(20), lifecycle.cancel_and_wait()).await,
            Ok(Ok(()))
        );
        file(&evidence.join("result.json"), json!({"outcome":"router_failed","drained":drained,"admitted_run":safe_summary(&runtime,&budget,&pin),"model_turns":budget.admitted.load(Ordering::SeqCst),"denied_runs":budget.denied_runs.load(Ordering::SeqCst),"owner_effects":effects.load(Ordering::SeqCst)}).to_string().as_bytes());
        panic!("worker router failed");
    }
    let worker_task =
        tokio::spawn(async move { axum::serve(listener, worker_router.unwrap()).await.unwrap() });
    let worker_guard = AbortOnDrop(worker_task.abort_handle());
    // Keep assertions inside an owned task so a panic still reaches host drain.
    let result_budget = budget.clone();
    let result_effects = effects.clone();
    let result_request_ids = request_ids.clone();
    let result_runtime = runtime.clone();
    let result_user = user.clone();
    let result_channel = channel.clone();
    let result_thread = thread.clone();
    let result_bin = binary.clone();
    let result_device = device.clone();
    let result_grant = grant.clone();
    let result_journal = journal.clone();
    let result_node = node.clone();
    let result_client = client.clone();
    let result_cookie = cookie.clone();
    let result_origin = origin.clone();
    let result_prefix = prefix.clone();
    let result_pin = pin.clone();
    let mut test_task = tokio::spawn(async move {
        let store = result_runtime.collaboration().unwrap();
        let until = tokio::time::Instant::now() + Duration::from_secs(130);
        let run_id = loop {
            if let Some(id) = result_budget.first_run.lock().unwrap().clone() {
                let db = result_runtime.open_database().unwrap();
                let status: Option<String> = db
                    .query_row(
                        "SELECT status FROM sa_run WHERE id=?1 AND model_ref=?2",
                        [&id, &result_pin],
                        |r| r.get(0),
                    )
                    .ok();
                if status.as_deref() == Some("complete")
                    && store
                        .task(&result_user, &result_channel, &result_thread)
                        .ok()
                        .is_some_and(|task| task.state == "queued")
                {
                    break id;
                }
            }
            assert!(
                tokio::time::Instant::now() < until,
                "model did not create and dispatch task"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let (steps, tools, operation) = {
            let db = result_runtime.open_database().unwrap();
            let (status, steps, tools): (String, i64, i64) = db
                .query_row(
                    "SELECT status,steps,tools FROM sa_run WHERE id=?1 AND model_ref=?2",
                    [&run_id, &result_pin],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(status, "complete");
            assert!((1..=6).contains(&steps));
            assert!((3..=4).contains(&tools));
            for name in ["create_task", "list_execution_targets", "dispatch_task"] {
                let count:i64=db.query_row("SELECT count(*) FROM sa_tool WHERE run=?1 AND name=?2 AND state='complete' AND receipt IS NOT NULL",[&run_id,name],|r|r.get(0)).unwrap();
                assert_eq!(count, 1, "missing canonical tool receipt");
            }
            let receipt = |name: &str| -> (Value, Value) {
                let (args,receipt):(String,String)=db.query_row("SELECT arguments,receipt FROM sa_tool WHERE run=?1 AND name=?2 AND state='complete'",[&run_id,name],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
                (
                    serde_json::from_str(&args).unwrap(),
                    serde_json::from_str(&receipt).unwrap(),
                )
            };
            let (create_args, create_receipt) = receipt("create_task");
            assert!(
                create_args["threadId"] == result_thread,
                "create task thread mismatch"
            );
            assert!(
                create_args["objective"] == EXPECTED_OBJECTIVE,
                "create task objective mismatch"
            );
            assert!(create_receipt["ok"] == true, "create task receipt rejected");
            assert!(
                create_receipt["result"]["threadId"] == result_thread,
                "created thread mismatch"
            );
            assert!(
                create_receipt["result"]["state"] == "ready",
                "created task not ready"
            );
            let (_, targets) = receipt("list_execution_targets");
            assert!(targets["ok"] == true, "target listing rejected");
            let target = targets["result"]["targets"].as_array().unwrap();
            assert_eq!(target.len(), 1);
            assert!(target[0]["nodeId"] == result_node, "target node mismatch");
            assert!(
                target[0]["grantId"] == "fixture-grant",
                "target grant mismatch"
            );
            let (dispatch, dispatch_receipt) = receipt("dispatch_task");
            assert!(
                dispatch["threadId"] == result_thread,
                "dispatch thread mismatch"
            );
            assert!(dispatch["nodeId"] == result_node, "dispatch node mismatch");
            assert!(
                dispatch["grantId"] == "fixture-grant",
                "dispatch grant mismatch"
            );
            assert!(
                dispatch["revision"] == create_receipt["result"]["revision"],
                "dispatch revision mismatch"
            );
            assert!(dispatch_receipt["ok"] == true, "dispatch receipt rejected");
            let operation = dispatch_receipt["result"]["operationId"]
                .as_str()
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                })
                .expect("invalid dispatch operation ID")
                .to_owned();
            let other:i64=db.query_row("SELECT count(*) FROM sa_tool WHERE run=?1 AND name NOT IN ('create_task','list_execution_targets','dispatch_task','read_thread')",[&run_id],|r|r.get(0)).unwrap();
            assert_eq!(other, 0);
            (steps, tools, operation)
        };
        let queued = store
            .task(&result_user, &result_channel, &result_thread)
            .unwrap();
        assert!(
            queued.objective == EXPECTED_OBJECTIVE,
            "canonical objective mismatch"
        );
        assert_eq!(queued.review_policy, "required");
        node_once(&result_bin, &result_device, &result_grant, &result_journal).await;
        node_once(&result_bin, &result_device, &result_grant, &result_journal).await;
        assert_eq!(result_effects.load(Ordering::SeqCst), 1);
        {
            let ids = result_request_ids.lock().unwrap();
            assert!(
                ids.len() == 1 && ids[0] == operation,
                "owner request did not match dispatch"
            );
        }
        let journal_file = result_journal.join(format!("{operation}.json"));
        let journal: Value =
            serde_json::from_slice(&std::fs::read(journal_file).expect("node journal unavailable"))
                .expect("node journal invalid");
        assert!(
            journal["command"]["operationId"] == operation && journal["state"] == "done",
            "node journal did not confirm dispatch"
        );
        let result = store
            .task(&result_user, &result_channel, &result_thread)
            .unwrap();
        assert_eq!(result.state, "awaiting_review");
        assert!(
            result.result.as_deref() == Some("bounded answer"),
            "canonical result mismatch"
        );
        let digest = result.result_digest().unwrap();
        let url = format!("{result_prefix}/tasks/{result_thread}/review");
        let stale = result_client
            .post(&url)
            .header(header::HOST, address.to_string())
            .header(header::ORIGIN, &result_origin)
            .header(header::COOKIE, &result_cookie)
            .json(&json!({"revision":result.revision-1,"resultDigest":digest,"approve":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(stale.status(), 409);
        assert_eq!(
            store
                .task(&result_user, &result_channel, &result_thread)
                .unwrap()
                .state,
            "awaiting_review"
        );
        let review = result_client
            .post(&url)
            .header(header::HOST, address.to_string())
            .header(header::ORIGIN, &result_origin)
            .header(header::COOKIE, &result_cookie)
            .json(&json!({"revision":result.revision,"resultDigest":digest,"approve":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(review.status(), 200);
        let reviewed = store
            .task(&result_user, &result_channel, &result_thread)
            .unwrap();
        assert_eq!(reviewed.state, "completed");
        assert_eq!(reviewed.revision, result.revision + 1);
        assert_eq!(result_effects.load(Ordering::SeqCst), 1);
        assert!((1..=6).contains(&result_budget.admitted.load(Ordering::SeqCst)));
        (steps, tools)
    });
    let outcome = tokio::time::timeout(Duration::from_secs(200), &mut test_task).await;
    if outcome.is_err() {
        test_task.abort();
        let _ = test_task.await;
    }
    worker_task.abort();
    let _ = worker_task.await;
    drop(worker_guard);
    let drained = matches!(
        tokio::time::timeout(Duration::from_secs(20), lifecycle.cancel_and_wait()).await,
        Ok(Ok(()))
    );
    drop(cancel_guard);
    owner_task.abort();
    let _ = owner_task.await;
    drop(owner_guard);
    let source_unchanged = source_paths
        .iter()
        .map(|path| digest(path))
        .collect::<Vec<_>>()
        == source_hashes;
    let outcome_name = match &outcome {
        Ok(Ok(_)) => "verification_failed",
        Ok(Err(_)) => "assertion_failed",
        Err(_) => "deadline",
    };
    let summary = safe_summary(&runtime, &budget, &pin);
    let passed = matches!(outcome, Ok(Ok(_)))
        && drained
        && digest(&binary) == binary_hash
        && source_unchanged;
    file(&evidence.join("result.json"),json!({"outcome":if passed {"complete"} else {outcome_name},"drained":drained,"admitted_run":summary,"binary_sha256":binary_hash,"source_sha256":source_hashes,"source_unchanged":source_unchanged,"model_turns":budget.admitted.load(Ordering::SeqCst),"denied_runs":budget.denied_runs.load(Ordering::SeqCst),"owner_effects":effects.load(Ordering::SeqCst)}).to_string().as_bytes());
    assert!(
        passed,
        "real model full chain failed; sanitized evidence retained"
    );
}
