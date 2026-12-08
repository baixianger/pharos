#![cfg(feature = "superagent")]
use pharos_server::{
    superagent::{
        rig_adapter, BusinessPort, Call, Coordinator, ModelPort, Scope, ToolOutcome, Turn,
    },
    TenantCatalog, TenantId,
};
use rig_core::completion::message::{AssistantContent, AssistantMessage, Message};
use std::fs;
use uuid::Uuid;

struct Model {
    call: bool,
}
impl ModelPort for Model {
    fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
        for h in history {
            let _: Message = serde_json::from_str(h).map_err(|e| format!("{e}"))?;
        }
        let parts = if self.call {
            vec![AssistantContent::tool_call(
                "c1",
                "dispatch".try_into().unwrap(),
                serde_json::json!({"task":"t"}),
            )]
        } else {
            vec![AssistantContent::text("done")]
        };
        rig_adapter::completed_turn(AssistantMessage::new(parts))
    }
}
struct Port {
    outcome: ToolOutcome,
    count: usize,
}
impl BusinessPort for Port {
    fn execute(&mut self, scope: &Scope, _: &str, _: &Call) -> ToolOutcome {
        assert_eq!(scope.tenant, "tenant-a");
        self.count += 1;
        self.outcome.clone()
    }
}
fn fixture() -> (std::path::PathBuf, TenantCatalog) {
    let base = std::env::var_os("PHAROS_SA_EVIDENCE_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let p = base.join(format!("pharos-sa-{}", Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&p).unwrap();
    (p, cat)
}
#[test]
fn model_receives_durable_run_and_binding_failure_stops_turn() {
    struct BoundModel { seen: Vec<String>, fail: bool, turns: usize }
    impl ModelPort for BoundModel {
        fn set_run(&mut self, run: &str) -> Result<(), String> {
            self.seen.push(run.to_owned());
            if self.fail { Err("binding rejected".into()) } else { Ok(()) }
        }
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.turns += 1;
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
        }
    }
    let (p, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("same", "agent", "principal", "i", "go", 3, 2).unwrap();
    let lease = c.acquire(&run).unwrap();
    let mut model = BoundModel { seen: Vec::new(), fail: true, turns: 0 };
    c.run_turn(&lease, &mut model).unwrap();
    assert_eq!(model.seen, vec![run.clone()]);
    assert_eq!(model.turns, 0);
    assert_eq!(c.status(&run).unwrap(), "model_error");
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(p).unwrap(); }
}
#[test]
fn provider_usage_is_persisted_per_channel_and_survives_reopen() {
    struct Metered;
    impl ModelPort for Metered {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
        }
        fn take_usage(&mut self) -> Option<pharos_server::superagent::ModelUsage> {
            Some(pharos_server::superagent::ModelUsage { input_tokens: Some(23), output_tokens: Some(5), total_tokens: Some(28), context_window: None, ..Default::default() })
        }
    }
    let (path, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = coordinator.enqueue("channel", "agent", "principal", "wake", "go", 2, 0).unwrap();
    let lease = coordinator.acquire(&run).unwrap();
    coordinator.run_turn(&lease, &mut Metered).unwrap();
    drop(coordinator);
    let coordinator = Coordinator::open(&rt).unwrap();
    let usage = coordinator.context_usage("channel", "principal", "membership").unwrap().unwrap();
    assert_eq!(usage["runId"], run);
    assert_eq!(usage["usage"]["inputTokens"], 23);
    assert_eq!(usage["usage"]["totalTokens"], 28);
    assert!(coordinator.context_usage("other", "principal", "membership").unwrap().is_none());
    let db = rt.open_database().unwrap();
    db.execute("INSERT INTO sa_direct(run,channel,agent,owner,member_instance,request_id,body,consent) VALUES(?1,'channel','agent','principal','membership','key','private','{}')", [&run]).unwrap();
    assert!(coordinator.context_usage("channel", "other", "membership").unwrap().is_none());
    assert!(coordinator.context_usage("channel", "principal", "new-membership").unwrap().is_none());
    assert!(coordinator.context_usage("channel", "principal", "membership").unwrap().is_some());
    drop(db);
    assert!(coordinator.notes("channel").unwrap().is_empty());
    assert!(coordinator.put_note("channel", "internal:model-usage", "fake", "source").is_err());
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}
#[test]
fn coordinator_supplies_only_approved_channel_skill_versions() {
    use pharos_server::{collaboration::{ChatActor, ChatActorKind}, superagent_skills};
    #[derive(Default)]
    struct SkillsModel(Vec<String>);
    impl ModelPort for SkillsModel {
        fn set_approved_skills(&mut self, skills: &[String]) -> Result<(), String> {
            self.0 = skills.to_vec();
            Ok(())
        }
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
        }
    }
    let (path, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let store = rt.initialize_collaboration().unwrap();
    let owner = ChatActor { kind: ChatActorKind::User, actor_id: "owner".into(), owner_principal_id: "owner".into(), membership_instance: "member".into(), session_ref: None };
    let channel = store.create_channel(&owner, "channel-key", "Channel").unwrap().channel_id;
    let approved = superagent_skills::draft(&rt, &owner, &channel, "approved", None, "skill", "approved content").unwrap();
    superagent_skills::approve(&rt, &owner, &channel, &approved.id, approved.version, &approved.digest).unwrap();
    superagent_skills::draft(&rt, &owner, &channel, "draft", Some(&approved.id), "skill", "unapproved content").unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = coordinator.enqueue(&channel, "agent", "owner", "wake", "go", 2, 0).unwrap();
    let lease = coordinator.acquire(&run).unwrap();
    let mut model = SkillsModel::default();
    coordinator.run_turn(&lease, &mut model).unwrap();
    assert_eq!(model.0, vec!["approved content"]);
    drop(coordinator);
    drop(store);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}
#[test]
fn wait_reopen_reconcile_and_resume() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c
        .enqueue("same", "agent", "principal", "i", "go", 3, 2)
        .unwrap();
    let lease = c.acquire(&run).unwrap();
    c.run_turn(&lease, &mut Model { call: true }).unwrap();
    assert!(c.run_turn(&lease, &mut Model { call: false }).is_err());
    let mut port = Port {
        outcome: ToolOutcome::Waiting("human-request".into()),
        count: 0,
    };
    c.execute_next(&lease, &mut port).unwrap();
    assert_eq!(c.status(&run).unwrap(), "waiting");
    let operation = c.operations(&run).unwrap()[0].0.clone();
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    assert!(c.acquire(&run).is_err());
    c.reconcile(&operation, "approved").unwrap();
    assert!(c.reconcile(&operation, "again").is_err());
    let l = c.acquire(&run).unwrap();
    c.run_turn(&l, &mut Model { call: false }).unwrap();
    assert_eq!(c.status(&run).unwrap(), "complete");
    assert_eq!(port.count, 1);
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}
#[test]
fn unknown_never_replayed_and_fenced() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut a = Coordinator::initialize(&rt).unwrap();
    let mut b = Coordinator::open(&rt).unwrap();
    let run = a
        .enqueue("c", "agent", "principal", "i", "go", 2, 1)
        .unwrap();
    let lease = a.acquire(&run).unwrap();
    assert!(b.acquire(&run).is_err());
    a.run_turn(&lease, &mut Model { call: true }).unwrap();
    let mut port = Port {
        outcome: ToolOutcome::Unknown,
        count: 0,
    };
    a.execute_next(&lease, &mut port).unwrap();
    assert!(a.execute_next(&lease, &mut port).is_err());
    let op = a.operations(&run).unwrap()[0].0.clone();
    drop(a);
    b.recover("c").unwrap();
    assert!(b.acquire(&run).is_err());
    b.reconcile(&op, "confirmed").unwrap();
    let next = b.acquire(&run).unwrap();
    assert!(b.run_turn(&lease, &mut Model { call: false }).is_err());
    b.run_turn(&next, &mut Model { call: false }).unwrap();
    assert_eq!(port.count, 1);
    drop(b);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}
#[test]
fn recovery_receipt_releases_only_confirmed_run_fence() {
    let (path, catalog) = fixture();
    let runtime = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&runtime).unwrap();
    let run = coordinator.enqueue("c", "agent", "principal", "i", "go", 2, 1).unwrap();
    let old = coordinator.acquire(&run).unwrap();
    coordinator.run_turn(&old, &mut Model { call: true }).unwrap();
    let mut port = Port { outcome: ToolOutcome::Unknown, count: 0 };
    coordinator.execute_next(&old, &mut port).unwrap();
    let operation = coordinator.operations(&run).unwrap()[0].0.clone();
    // Crash window after external dispatch was journalled but before outcome.
    let db = runtime.open_database().unwrap();
    db.execute("UPDATE sa_run SET status='running' WHERE id=?1", [&run]).unwrap();
    db.execute("UPDATE sa_channel SET active_run=?1 WHERE channel='c'", [&run]).unwrap();
    db.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state) VALUES('another-operation',?1,?2,'dispatch','{}','unknown')", rusqlite::params![run, serde_json::json!({"provider":"another-call"}).to_string()]).unwrap();
    drop(db);
    let scope = coordinator.run_scope(&run).unwrap();
    coordinator.recover_scoped(&scope).unwrap();
    assert_eq!(coordinator.active_run_id("c").unwrap().as_deref(), Some(run.as_str()));
    assert!(coordinator.acquire(&run).is_err());
    coordinator.reconcile(&operation, "confirmed").unwrap();
    assert_eq!(coordinator.active_run_id("c").unwrap().as_deref(), Some(run.as_str()));
    assert_eq!(coordinator.status(&run).unwrap(), "unknown");
    assert!(coordinator.reconcile(&operation, "again").is_err());
    coordinator.reconcile("another-operation", "confirmed").unwrap();
    assert!(coordinator.active_run_id("c").unwrap().is_none());
    let next = coordinator.acquire(&run).unwrap();
    assert!(coordinator.run_turn(&old, &mut Model { call: false }).is_err());
    coordinator.run_turn(&next, &mut Model { call: false }).unwrap();
    assert_eq!(coordinator.status(&run).unwrap(), "complete");
    assert_eq!(port.count, 1);
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}
#[test]
fn unscoped_recovery_keeps_interrupted_model_unknown_and_fenced() {
    let (path, catalog) = fixture();
    let runtime = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&runtime).unwrap();
    let run = coordinator.enqueue("c", "agent", "principal", "i", "go", 2, 1).unwrap();
    let old = coordinator.acquire(&run).unwrap();
    runtime.open_database().unwrap().execute("UPDATE sa_run SET status='modeling' WHERE id=?1", [&run]).unwrap();
    coordinator.recover("c").unwrap();
    assert_eq!(coordinator.status(&run).unwrap(), "unknown");
    assert_eq!(coordinator.active_run_id("c").unwrap().as_deref(), Some(run.as_str()));
    assert!(coordinator.acquire(&run).is_err());
    assert!(coordinator.run_turn(&old, &mut Model { call: false }).is_err());
    coordinator.recover("c").unwrap();
    assert_eq!(coordinator.active_run_id("c").unwrap().as_deref(), Some(run.as_str()));
    coordinator.cancel(&run).unwrap();
    assert_eq!(coordinator.status(&run).unwrap(), "cancelled");
    assert!(coordinator.active_run_id("c").unwrap().is_none());
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}
#[test]
fn tenant_and_channel_notes_isolated_and_budget_enforced() {
    let (p, cat) = fixture();
    let a = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let b = cat
        .bootstrap(&TenantId::parse("tenant-b").unwrap())
        .unwrap();
    let mut x = Coordinator::initialize(&a).unwrap();
    let y = Coordinator::initialize(&b).unwrap();
    x.put_note("same", "n", "secret", "source").unwrap();
    assert!(y.notes("same").unwrap().is_empty());
    assert!(x.notes("other").unwrap().is_empty());
    let run = x
        .enqueue("same", "agent", "principal", "i", "go", 2, 0)
        .unwrap();
    let l = x.acquire(&run).unwrap();
    x.run_turn(&l, &mut Model { call: true }).unwrap();
    assert_eq!(x.status(&run).unwrap(), "budget");
    assert!(x.operations(&run).unwrap().is_empty());
    drop(x);
    drop(y);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn reconcile_cannot_race_a_live_port() {
    use std::sync::mpsc;
    struct Blocking {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl BusinessPort for Blocking {
        fn execute(&mut self, _: &Scope, _: &str, _: &Call) -> ToolOutcome {
            self.entered.send(()).unwrap();
            self.release.recv().unwrap();
            ToolOutcome::Complete("port receipt".into())
        }
    }
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut a = Coordinator::initialize(&rt).unwrap();
    let mut b = Coordinator::open(&rt).unwrap();
    let run = a
        .enqueue("c", "agent", "principal", "race", "go", 2, 1)
        .unwrap();
    let lease = a.acquire(&run).unwrap();
    a.run_turn(&lease, &mut Model { call: true }).unwrap();
    let op = a.operations(&run).unwrap()[0].0.clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        a.execute_next(
            &lease,
            &mut Blocking {
                entered: entered_tx,
                release: release_rx,
            },
        )
    });
    entered_rx.recv().unwrap();
    let reconcile = b.reconcile(&op, "premature");
    release_tx.send(()).unwrap();
    let result = worker.join().unwrap();
    assert!(
        reconcile.is_err(),
        "cannot reconcile while live execution owns the lease"
    );
    assert!(result.is_ok());
    let db = rt.open_database().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sa_message WHERE run=?1 AND kind='tool'",
            [&run],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    drop(db);
    drop(b);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn unsupported_schema_does_not_mutate_database() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    drop(Coordinator::initialize(&rt).unwrap());
    let db = rt.open_database().unwrap();
    db.execute_batch("UPDATE sa_meta SET version=999; DROP TABLE sa_note;")
        .unwrap();
    drop(db);
    assert!(Coordinator::open(&rt).is_err());
    let db = rt.open_database().unwrap();
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sa_note')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!exists, "unsupported database must not be modified");
    drop(db);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[cfg(feature = "superagent-test")]
#[test]
fn rig_adapter_calls_model_and_replays_paired_tool_result() {
    use pharos_server::superagent::rig_adapter::RigModelPort;
    use rig_core::{
        message::UserContent,
        test_utils::{MockCompletionModel, MockTurn},
    };
    let mock = MockCompletionModel::from_turns([
        MockTurn::tool_call("call-1", "dispatch", serde_json::json!({"task":"t"})),
        MockTurn::text("done"),
    ]);
    let mut model = RigModelPort {
        model: mock.clone().erase(),
        tools: vec![rig_core::completion::ToolDefinition::new(
            "dispatch".try_into().unwrap(),
            "dispatch task",
            serde_json::json!({"type":"object"}),
        )],
        instructions: "coordinate".into(),
        max_tokens: 256,
        timeout: std::time::Duration::from_secs(5),
    };
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c
        .enqueue("c", "agent", "principal", "i", "go", 3, 2)
        .unwrap();
    let l = c.acquire(&run).unwrap();
    c.run_turn(&l, &mut model).unwrap();
    let mut port = Port {
        outcome: ToolOutcome::Complete("receipt".into()),
        count: 0,
    };
    c.execute_next(&l, &mut port).unwrap();
    c.run_turn(&l, &mut model).unwrap();
    assert_eq!(c.status(&run).unwrap(), "complete");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    let history = &requests[1].chat_history;
    assert_eq!(history.len(), 4);
    assert!(matches!(&history[0], Message::System { .. }));
    assert!(matches!(&history[1], Message::User { .. }));
    let call = match &history[2] {
        Message::Assistant(a) => a.tool_calls().next().unwrap(),
        _ => panic!("expected assistant"),
    };
    match &history[3] {
        Message::User { content } => match &content[0] {
            UserContent::ToolResult(result) => assert_eq!(result.call, call.id),
            _ => panic!("expected result"),
        },
        _ => panic!("expected user result"),
    };
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}
#[cfg(feature = "superagent-test")]
#[test]
fn rig_truncated_stream_does_not_produce_completed_turn() {
    use rig_core::{
        completion::CompletionRequest,
        test_utils::{MockCompletionModel, MockStreamEvent},
    };
    let model = MockCompletionModel::from_stream_turns([vec![MockStreamEvent::text("partial")]]);
    let stream = model.stream(CompletionRequest::new("go")).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(runtime.block_on(stream.finish()).is_err());
}

#[test]
fn rejected_aborted_or_tampered_rig_tool_call() {
    let call =
        AssistantContent::tool_call("id", "dispatch".try_into().unwrap(), serde_json::json!({}));
    let aborted = AssistantMessage::aborted(None, vec![call.clone()], "stream lost");
    assert!(rig_adapter::completed_turn(aborted).is_err());
    let mut turn = rig_adapter::completed_turn(AssistantMessage::new(vec![call])).unwrap();
    turn.calls[0].name = "other".into();
    assert!(rig_adapter::validate(&turn).is_err());
}

#[test]
fn cancellation_and_deadline_preserve_uncertain_effects() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let expired = c
        .enqueue("c", "agent", "principal", "expired", "go", 2, 1)
        .unwrap();
    c.set_deadline(&expired, 0).unwrap();
    assert!(c.acquire(&expired).is_err());
    assert_eq!(c.status(&expired).unwrap(), "expired");
    let run = c
        .enqueue("c", "agent", "principal", "unknown", "go", 2, 1)
        .unwrap();
    let l = c.acquire(&run).unwrap();
    c.run_turn(&l, &mut Model { call: true }).unwrap();
    let mut port = Port {
        outcome: ToolOutcome::Unknown,
        count: 0,
    };
    c.execute_next(&l, &mut port).unwrap();
    let op = c.operations(&run).unwrap()[0].0.clone();
    c.cancel(&run).unwrap();
    assert_eq!(c.status(&run).unwrap(), "cancelled_unknown");
    assert!(c.acquire(&run).is_err());
    c.reconcile(&op, "confirmed").unwrap();
    assert_eq!(c.status(&run).unwrap(), "cancelled");
    assert!(c.acquire(&run).is_err());
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}
#[test]
fn inbox_idempotence_includes_identity_and_budget() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let id = c.enqueue("c", "agent", "p", "i", "go", 2, 1).unwrap();
    assert_eq!(c.enqueue("c", "agent", "p", "i", "go", 2, 1).unwrap(), id);
    assert!(c.enqueue("c", "agent", "other", "i", "go", 2, 1).is_err());
    assert!(c.enqueue("c", "agent", "p", "i", "go", 3, 1).is_err());
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn missing_schema_marker_does_not_adopt_existing_tables() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let db = rt.open_database().unwrap();
    db.execute_batch("CREATE TABLE sa_run(sentinel TEXT); INSERT INTO sa_run VALUES('untouched');")
        .unwrap();
    drop(db);
    assert!(
        Coordinator::open(&rt).is_err(),
        "must not adopt unversioned existing state"
    );
    let db = rt.open_database().unwrap();
    let value: String = db
        .query_row("SELECT sentinel FROM sa_run", [], |r| r.get(0))
        .unwrap();
    assert_eq!(value, "untouched");
    let meta: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='sa_meta')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!meta);
    drop(db);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn cancellation_fences_model_and_waiting_run() {
    use std::sync::mpsc;
    struct BlockingModel {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl ModelPort for BlockingModel {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.entered.send(()).unwrap();
            self.release.recv().unwrap();
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("late")]))
        }
    }
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut a = Coordinator::initialize(&rt).unwrap();
    let mut b = Coordinator::open(&rt).unwrap();
    let run = a.enqueue("c", "agent", "p", "model", "go", 2, 1).unwrap();
    let l = a.acquire(&run).unwrap();
    let (et, er) = mpsc::channel();
    let (rtx, rr) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        a.run_turn(
            &l,
            &mut BlockingModel {
                entered: et,
                release: rr,
            },
        )
    });
    er.recv().unwrap();
    b.cancel(&run).unwrap();
    rtx.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    assert_eq!(b.status(&run).unwrap(), "cancelled");
    let run = b
        .enqueue("c", "agent", "principal", "wait", "go", 2, 1)
        .unwrap();
    let l = b.acquire(&run).unwrap();
    b.run_turn(&l, &mut Model { call: true }).unwrap();
    let mut port = Port {
        outcome: ToolOutcome::Waiting("human".into()),
        count: 0,
    };
    b.execute_next(&l, &mut port).unwrap();
    let op = b.operations(&run).unwrap()[0].0.clone();
    b.cancel(&run).unwrap();
    assert_eq!(b.status(&run).unwrap(), "cancelled_unknown");
    b.reconcile(&op, "late answer").unwrap();
    assert_eq!(b.status(&run).unwrap(), "cancelled");
    drop(b);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn missing_ledger_rejects_interrupted_side_effect_without_repair() {
    struct Interrupted;
    impl BusinessPort for Interrupted {
        fn execute(&mut self, _: &Scope, _: &str, _: &Call) -> ToolOutcome {
            panic!("simulated interruption after external send")
        }
    }
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = coordinator
        .enqueue("c", "agent", "p", "inbox", "go", 2, 1)
        .unwrap();
    let lease = coordinator.acquire(&run).unwrap();
    coordinator
        .run_turn(&lease, &mut Model { call: true })
        .unwrap();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || coordinator.execute_next(&lease, &mut Interrupted)
    ))
    .is_err());
    assert_eq!(coordinator.operations(&run).unwrap()[0].1, "unknown");
    drop(coordinator);
    let db = rt.open_database().unwrap();
    db.execute_batch("DROP TABLE sa_tool").unwrap();
    let before: Vec<(String, String)> = db
        .prepare(
            "SELECT type,name FROM sqlite_master WHERE substr(name,1,3)='sa_' ORDER BY type,name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let status: String = db
        .query_row("SELECT status FROM sa_run WHERE id=?1", [&run], |r| {
            r.get(0)
        })
        .unwrap();
    drop(db);
    let reopened = Coordinator::open(&rt);
    let denied = reopened.is_err();
    drop(reopened);
    let db = rt.open_database().unwrap();
    let after: Vec<(String, String)> = db
        .prepare(
            "SELECT type,name FROM sqlite_master WHERE substr(name,1,3)='sa_' ORDER BY type,name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let current: String = db
        .query_row("SELECT status FROM sa_run WHERE id=?1", [&run], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        denied,
        "must reject missing tool ledger instead of recreating it"
    );
    assert_eq!(before, after);
    assert_eq!(status, current);
    assert_eq!(current, "running");
    drop(db);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn existing_schema_rejects_missing_columns_constraints_and_extra_objects() {
    let cases = [
        "DROP TABLE sa_run",
        "ALTER TABLE sa_tool DROP COLUMN state",
        "DROP TABLE sa_tool; CREATE TABLE sa_tool(operation TEXT PRIMARY KEY, run TEXT NOT NULL, call_id TEXT NOT NULL, name TEXT NOT NULL, arguments TEXT NOT NULL, state TEXT NOT NULL, receipt TEXT)",
        "CREATE INDEX unexpected_tool_index ON sa_tool(state)",
        "CREATE TRIGGER unexpected_tool_trigger AFTER INSERT ON sa_tool BEGIN SELECT 1; END",
    ];
    for sql in cases {
        let (p, cat) = fixture();
        let rt = cat
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        drop(Coordinator::initialize(&rt).unwrap());
        let db = rt.open_database().unwrap();
        db.execute_batch(sql).unwrap();
        let objects = |db: &rusqlite::Connection| -> Vec<(String, String, String, Option<String>)> {
            db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='sa_' OR substr(tbl_name,1,3)='sa_' ORDER BY type,name").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap().collect::<Result<_,_>>().unwrap()
        };
        let before = objects(&db);
        drop(db);
        assert!(
            Coordinator::open(&rt).is_err(),
            "accepted changed schema: {sql}"
        );
        let db = rt.open_database().unwrap();
        assert_eq!(objects(&db), before);
        drop(db);
        if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
            fs::remove_dir_all(p).unwrap();
        }
    }
}
#[test]
fn initialization_is_explicit_and_cannot_replace_a_store() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    assert!(Coordinator::open(&rt).is_err());
    drop(Coordinator::initialize(&rt).unwrap());
    assert!(Coordinator::initialize(&rt).is_err());
    drop(Coordinator::open(&rt).unwrap());
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn scoped_atomic_enqueue_survives_reopen_and_rejects_other_membership() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let deadline = 4_000_000_000_000;
    let run = c
        .enqueue_with_deadline(
            "channel",
            "agent",
            "principal",
            "membership-a",
            "delivery",
            "go",
            3,
            2,
            Some(deadline),
        )
        .unwrap();
    assert_eq!(c.run_scope(&run).unwrap().member_instance, "membership-a");
    assert_eq!(
        c.enqueue_with_deadline(
            "channel",
            "agent",
            "principal",
            "membership-a",
            "delivery",
            "go",
            3,
            2,
            Some(deadline)
        )
        .unwrap(),
        run
    );
    assert!(c
        .enqueue_with_deadline(
            "channel",
            "agent",
            "principal",
            "membership-b",
            "delivery",
            "go",
            3,
            2,
            Some(deadline)
        )
        .is_err());
    assert!(c
        .enqueue_with_deadline(
            "channel",
            "agent",
            "principal",
            "membership-a",
            "delivery",
            "go",
            3,
            2,
            Some(deadline + 1)
        )
        .is_err());
    drop(c);
    let c = Coordinator::open(&rt).unwrap();
    let scope = c.run_scope(&run).unwrap();
    assert_eq!(
        (
            scope.tenant.as_str(),
            scope.channel.as_str(),
            scope.principal.as_str(),
            scope.member_instance.as_str(),
            scope.agent.as_str()
        ),
        ("tenant-a", "channel", "principal", "membership-a", "agent")
    );
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn wake_budget_retries_keep_run_and_distinct_wakes_get_new_deadlines() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let first = c
        .enqueue_with_budget(
            "channel",
            "agent",
            "principal",
            "member",
            "wake-1",
            "first",
            3,
            2,
            60_000,
            "model",
        )
        .unwrap();
    let db = rt.open_database().unwrap();
    let before: i64 = db
        .query_row(
            "SELECT deadline_ms FROM sa_run WHERE id=?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(
        first,
        c.enqueue_with_budget(
            "channel",
            "agent",
            "principal",
            "member",
            "wake-1",
            "first",
            3,
            2,
            60_000,
            "model"
        )
        .unwrap()
    );
    let after: i64 = db
        .query_row(
            "SELECT deadline_ms FROM sa_run WHERE id=?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
    let second = c
        .enqueue_with_budget(
            "channel",
            "agent",
            "principal",
            "member",
            "wake-2",
            "second",
            3,
            2,
            60_000,
            "model",
        )
        .unwrap();
    let later: i64 = db
        .query_row(
            "SELECT deadline_ms FROM sa_run WHERE id=?1",
            [&second],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(first, second);
    assert!(later > before);
    drop(db);
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[test]
fn ready_run_listing_is_channel_scoped_and_claim_is_fenced() {
    let (p, cat) = fixture();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut a = Coordinator::initialize(&rt).unwrap();
    let mut b = Coordinator::open(&rt).unwrap();
    let one = a
        .enqueue("channel-a", "agent", "principal", "wake-a", "a", 2, 1)
        .unwrap();
    let two = a
        .enqueue("channel-b", "agent", "principal", "wake-b", "b", 2, 1)
        .unwrap();
    assert_eq!(a.ready_runs("channel-a", 10).unwrap(), vec![one.clone()]);
    assert_eq!(a.ready_runs("channel-b", 10).unwrap(), vec![two]);
    let _lease = a.acquire(&one).unwrap();
    assert!(b.acquire(&one).is_err());
    assert!(a.ready_runs("channel-a", 10).unwrap().is_empty());
    drop(a);
    drop(b);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() {
        fs::remove_dir_all(p).unwrap();
    }
}

#[cfg(feature = "superagent-test")]
#[test]
fn cancelled_rig_turn_never_starts_model() {
    use pharos_server::superagent::rig_adapter::{CancellableRigModelPort, RigModelPort};
    use rig_core::test_utils::{MockCompletionModel, MockTurn};
    use std::sync::{atomic::AtomicBool, Arc};
    let mock = MockCompletionModel::from_turns([MockTurn::text("should not run")]);
    let mut model = CancellableRigModelPort {
        inner: RigModelPort {
            model: mock.clone().erase(),
            tools: vec![],
            instructions: "test".into(),
            max_tokens: 10,
            timeout: std::time::Duration::from_secs(5),
        },
        cancelled: Arc::new(AtomicBool::new(true)),
    };
    let scope = Scope {
        tenant: "t".into(),
        channel: "c".into(),
        principal: "p".into(),
        member_instance: "m".into(),
        model_ref: "ref".into(),
        agent: "a".into(),
    };
    assert!(model
        .turn(&scope, &[rig_adapter::user_message("hello").unwrap()])
        .is_err());
    assert!(mock.requests().is_empty());
}

#[test]
fn provider_diagnostics_preserve_only_safe_typed_metadata() {
    use pharos_server::superagent::rig_adapter::ProviderDiagnostic;
    use rig_core::{error::ProviderError, http_client};
    for status in [401, 403, 404, 429] {
        let error = ProviderError::from_http_response(
            reqwest::StatusCode::from_u16(status).unwrap(),
            "secret-body https://secret.invalid private-header",
        );
        let safe = ProviderDiagnostic::from_error(&error);
        assert_eq!(safe.kind, "provider_response");
        assert_eq!(safe.http_status, Some(status));
        assert!(safe.has_provider_response);
        let encoded = safe.encode();
        assert!(!encoded.contains("secret"));
        assert!(!encoded.contains("https"));
        assert_eq!(ProviderDiagnostic::parse(&encoded), Some(safe));
    }
    let transport = ProviderError::from_transport_error(http_client::Error::StreamEnded);
    let safe = ProviderDiagnostic::from_error(&transport);
    assert_eq!(safe.kind, "http");
    assert_eq!(safe.http_status, None);
    assert!(!safe.has_provider_response);
    assert_eq!(ProviderDiagnostic::parse(&safe.encode()), Some(safe));
    let bad_json = serde_json::from_str::<serde_json::Value>("not-json-secret").unwrap_err();
    let invalid = ProviderError::Json(std::sync::Arc::new(bad_json));
    let safe = ProviderDiagnostic::from_error(&invalid);
    assert_eq!(safe.kind, "json");
    assert_eq!(safe.http_status, None);
    assert!(!safe.has_provider_response);
    assert!(!safe.encode().contains("secret"));
    assert!(ProviderDiagnostic::parse(
        "provider_failure kind=http status=none has_response=false secret"
    )
    .is_none());
    assert!(ProviderDiagnostic::parse(
        "provider_failure kind=secret status=none has_response=false"
    )
    .is_none());
}

#[test]
fn rig_port_reports_provider_http_metadata_without_provider_secrets() {
    use pharos_server::superagent::rig_adapter::{self, ProviderDiagnostic, RigModelPort};
    use rig_core::test_utils::{MockCompletionModel, MockTurn};
    for code in [401, 403, 404, 429] {
        let mock = MockCompletionModel::from_turns([MockTurn::provider_response_error(
            reqwest::StatusCode::from_u16(code).unwrap(),
            "secret provider response",
            "secret-request-id",
        )]);
        let mut model = RigModelPort {
            model: mock.erase(),
            tools: vec![],
            instructions: "test".into(),
            max_tokens: 128,
            timeout: std::time::Duration::from_secs(3),
        };
        let scope = Scope {
            tenant: "tenant".into(),
            channel: "channel".into(),
            principal: "owner".into(),
            member_instance: "member".into(),
            agent: "agent".into(),
            model_ref: "model".into(),
        };
        let error = model
            .turn(&scope, &[rig_adapter::user_message("hello").unwrap()])
            .unwrap_err();
        let diagnostic = ProviderDiagnostic::parse(&error).unwrap();
        assert_eq!(diagnostic.kind, "provider_response");
        assert_eq!(diagnostic.http_status, Some(code));
        assert!(diagnostic.has_provider_response);
        assert!(!error.contains("secret"));
    }
}

#[test]
fn webhook_restart_scoped_recovery_fences_old_lease_and_deduplicates() {
    let (p, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let digest = "a".repeat(64);
    let (run, duplicate) = c.enqueue_delivery("c", "agent", "principal", "member", "subscription", "delivery", &digest, "push", "{}", 3, 1, 60_000, "model\0revision").unwrap();
    assert!(!duplicate);
    let old = c.acquire(&run).unwrap();
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    let mut scope = Scope { tenant: "tenant-a".into(), channel: "c".into(), principal: "wrong".into(), member_instance: "member".into(), model_ref: "model\0revision".into(), agent: "agent".into() };
    assert!(c.recover_scoped(&scope).is_err());
    assert!(c.acquire(&run).is_err());
    scope.principal = "principal".into();
    scope.member_instance = "different-membership".into();
    assert!(c.recover_scoped(&scope).is_err());
    scope.member_instance = "member".into();
    scope.model_ref = "model\0different-revision".into();
    assert!(c.recover_scoped(&scope).is_err());
    scope.model_ref = "model\0revision".into();
    assert!(c.recover_scoped(&scope).unwrap());
    assert!(!c.recover_scoped(&scope).unwrap());
    assert!(c.run_turn(&old, &mut Model { call: false }).is_err());
    let (same, duplicate) = c.enqueue_delivery("c", "agent", "principal", "member", "subscription", "delivery", &digest, "push", "{}", 3, 1, 60_000, "model\0revision").unwrap();
    assert!(duplicate);
    assert_eq!(same, run);
    let lease = c.acquire(&run).unwrap();
    c.run_turn(&lease, &mut Model { call: false }).unwrap();
    assert_eq!(c.status(&run).unwrap(), "complete");
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(p).unwrap(); }
}

#[test]
fn webhook_restart_unknown_effect_stays_fenced() {
    struct Interrupt;
    impl BusinessPort for Interrupt {
        fn execute(&mut self, _: &Scope, _: &str, _: &Call) -> ToolOutcome { panic!("synthetic interruption") }
    }
    let (p, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let (run, _) = c.enqueue_delivery("c", "agent", "principal", "member", "subscription", "delivery", &"b".repeat(64), "push", "{}", 3, 1, 60_000, "model\0revision").unwrap();
    let lease = c.acquire(&run).unwrap();
    c.run_turn(&lease, &mut Model { call: true }).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.execute_next(&lease, &mut Interrupt)));
    assert!(result.is_err());
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    let scope = Scope { tenant: "tenant-a".into(), channel: "c".into(), principal: "principal".into(), member_instance: "member".into(), model_ref: "model\0revision".into(), agent: "agent".into() };
    assert!(c.recover_scoped(&scope).unwrap());
    assert_eq!(c.status(&run).unwrap(), "unknown");
    assert!(c.acquire(&run).is_err());
    drop(c);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(p).unwrap(); }
}

#[test]
fn webhook_restart_expired_budget_is_not_renewed() {
    let (p, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let (run, _) = c.enqueue_delivery("c", "agent", "principal", "member", "subscription", "expired", &"c".repeat(64), "push", "{}", 3, 1, 60_000, "model\0revision").unwrap();
    let _old = c.acquire(&run).unwrap(); drop(c);
    // Synthetic clock-state control: do not wait or renew the original budget.
    rt.open_database().unwrap().execute("UPDATE sa_run SET deadline_ms=1 WHERE id=?1", [&run]).unwrap();
    let mut c = Coordinator::open(&rt).unwrap();
    let scope = Scope { tenant:"tenant-a".into(), channel:"c".into(), principal:"principal".into(), member_instance:"member".into(), model_ref:"model\0revision".into(), agent:"agent".into() };
    assert!(c.recover_scoped(&scope).unwrap());
    assert!(c.acquire(&run).is_err()); assert_eq!(c.status(&run).unwrap(),"expired");
    let deadline:i64=rt.open_database().unwrap().query_row("SELECT deadline_ms FROM sa_run WHERE id=?1",[&run],|r|r.get(0)).unwrap(); assert_eq!(deadline,1);
    drop(c); if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(p).unwrap(); }
}

#[test]
fn compact_snapshot_preserves_journal_and_replays_after_recovery() {
    use pharos_server::superagent::compact::Summarizer;
    struct Summary;
    impl Summarizer for Summary {
        fn summarize(&mut self, history: &[String]) -> Result<String, String> {
            assert_eq!(history.len(), 1);
            Ok("Original objective and pending decisions".into())
        }
    }
    struct Verify;
    impl ModelPort for Verify {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            assert_eq!(history.len(), 2);
            assert!(history[0].contains("Original objective and pending decisions"));
            assert!(history[1].contains("active request"));
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
        }
    }
    let (path, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = coordinator.enqueue("channel", "agent", "principal", "wake", &format!("original objective {}", "detail ".repeat(100)), 2, 0).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("active request").unwrap()]).unwrap();
    assert!(coordinator.request_compaction("channel", "someone-else", "").is_err());
    coordinator.request_compaction("channel", "principal", "").unwrap();
    assert_eq!(coordinator.compaction_status("channel", "principal", "").unwrap().as_deref(), Some("queued"));
    let lease = coordinator.acquire(&run).unwrap();
    coordinator.compact_requested(&lease, &mut Summary).unwrap();
    assert!(coordinator.context_usage("channel", "principal", "").unwrap().is_none());
    assert_eq!(coordinator.compaction_status("channel", "principal", "").unwrap().as_deref(), Some("complete"));
    assert!(coordinator.notes("channel").unwrap().is_empty());
    drop(coordinator);
    let db = rt.open_database().unwrap();
    let original: String = db.query_row("SELECT body FROM sa_message WHERE run=?1", [&run], |r| r.get(0)).unwrap();
    assert!(original.contains("original objective"));
    drop(db);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    coordinator.recover("channel").unwrap();
    assert!(coordinator.compact_run(&lease, &mut Summary).is_err());
    let next = coordinator.acquire(&run).unwrap();
    coordinator.run_turn(&next, &mut Verify).unwrap();
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}

#[test]
fn compact_rejects_pending_tool_calls() {
    use pharos_server::superagent::compact::Summarizer;
    struct MustNotCall;
    impl Summarizer for MustNotCall {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> {
            panic!("pending tool call must prevent compaction")
        }
    }
    let (path, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = coordinator.enqueue("channel", "agent", "principal", "wake", "go", 2, 1).unwrap();
    let lease = coordinator.acquire(&run).unwrap();
    coordinator.run_turn(&lease, &mut Model { call: true }).unwrap();
    assert!(coordinator.compact_run(&lease, &mut MustNotCall).is_err());
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}

#[test]
fn direct_compaction_summary_survives_restart_and_later_turns() {
    use pharos_server::superagent::{compact::Summarizer, DirectConsent, DirectOwner};
    struct Summary;
    impl Summarizer for Summary {
        fn summarize(&mut self, history: &[String]) -> Result<String, String> {
            assert!(history.iter().any(|message| message.contains("first objective")));
            Ok("The first objective is preserved".into())
        }
    }
    struct Check;
    impl ModelPort for Check {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            let input = history.join(" ");
            assert!(input.contains("The first objective is preserved"));
            assert!(!input.contains("first objective detail"));
            assert!(input.contains("later question"));
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("later answer")]))
        }
    }
    let (path, cat) = fixture();
    let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let scope = Scope { tenant: "tenant-a".into(), channel: "channel".into(), agent: "agent".into(), principal: "agent-principal".into(), member_instance: "agent-member".into(), model_ref: "model".into() };
    let owner = DirectOwner { principal: "alice".into(), member_instance: "member".into() };
    let consent = DirectConsent { channel_id: "channel".into(), actions: vec![], thread_ids: vec![] };
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let original = format!("first objective detail {}", "detail ".repeat(100));
    let first = coordinator.enqueue_direct(&scope, &owner, "one", &original, 4, 0, 60_000, &consent).unwrap();
    let lease = coordinator.acquire(&first.run_id).unwrap();
    coordinator.run_turn(&lease, &mut Model { call: false }).unwrap();
    let second = coordinator.enqueue_direct(&scope, &owner, "two", "later question", 4, 0, 60_000, &consent).unwrap();
    coordinator.request_compaction("channel", "alice", "member").unwrap();
    let lease = coordinator.acquire(&second.run_id).unwrap();
    coordinator.compact_requested(&lease, &mut Summary).unwrap();
    coordinator.run_turn(&lease, &mut Check).unwrap();
    assert!(coordinator.request_compaction("channel", "alice", "member").is_err());
    drop(coordinator);
    let db = rt.open_database().unwrap();
    let stored: String = db.query_row("SELECT body FROM sa_message WHERE run=?1 AND kind='user' ORDER BY seq LIMIT 1", [&first.run_id], |r| r.get(0)).unwrap();
    assert!(stored.contains("first objective detail"));
    drop(db);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    let third = coordinator.enqueue_direct(&scope, &owner, "three", "third question", 4, 0, 60_000, &consent).unwrap();
    let db = rt.open_database().unwrap();
    let mut query = db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap();
    let history: Vec<String> = query.query_map([&third.run_id], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    let history = history.join(" ");
    assert!(history.contains("The first objective is preserved"));
    assert!(history.contains("later question"));
    assert!(history.contains("later answer"));
    assert!(!history.contains("first objective detail"));
    drop(query);
    drop(db);
    let lease = coordinator.acquire(&third.run_id).unwrap();
    coordinator.run_turn(&lease, &mut Model { call: false }).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("UPDATE sa_note SET body=json_remove(body,'$.completeHistory') WHERE channel='channel' AND id=?1", [format!("internal-compact:{}", second.run_id)]).unwrap();
    drop(db);
    let fourth = coordinator.enqueue_direct(&scope, &owner, "four", "fourth question", 4, 0, 60_000, &consent).unwrap();
    let db = rt.open_database().unwrap();
    let mut query = db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap();
    let history: Vec<String> = query.query_map([&fourth.run_id], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    let history = history.join(" ");
    assert!(history.contains("first objective detail"));
    assert!(history.contains("later question"));
    assert!(!history.contains("The first objective is preserved"));
    drop(query);
    drop(db);
    drop(coordinator);
    if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
}

#[test]
fn direct_history_projects_each_original_turn_and_confirmed_effects() {
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    struct Fail;
    impl ModelPort for Fail {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> { Err("fixture model failure".into()) }
    }
    let (path,cat)=fixture(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let scope=Scope{tenant:"tenant-a".into(),channel:"channel".into(),agent:"agent".into(),principal:"agent-principal".into(),member_instance:"agent-member".into(),model_ref:"model\0v1".into()};
    let owner=DirectOwner{principal:"alice".into(),member_instance:"member".into()};
    let consent=DirectConsent{channel_id:"channel".into(),actions:vec![],thread_ids:vec![]};
    let mut c=Coordinator::initialize(&rt).unwrap();
    let one=c.enqueue_direct(&scope,&owner,"one","first unique",4,4,60_000,&consent).unwrap();
    let l=c.acquire(&one.run_id).unwrap(); c.run_turn(&l,&mut Model{call:true}).unwrap();
    c.execute_next(&l,&mut Port{outcome:ToolOutcome::Complete("confirmed receipt".into()),count:0}).unwrap();
    c.run_turn(&l,&mut Fail).unwrap(); assert_eq!(c.status(&one.run_id).unwrap(),"model_error");
    let two=c.enqueue_direct(&scope,&owner,"two","second unique",4,0,60_000,&consent).unwrap();
    let db=rt.open_database().unwrap();
    let history=|run: &str| -> Vec<String> { let mut q=db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap(); let rows=q.query_map([run],|r|r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap(); rows };
    let second_rows=history(&two.run_id);
    let second=second_rows.join(" "); assert_eq!(second.matches("first unique").count(),1); assert!(second.contains("confirmed receipt")); assert!(second.contains("model_error"));
    // The test's `dispatch` tool is not in the current production tool set.
    // Keep its confirmed receipt with provenance, not an unavailable tool call.
    assert!(second.contains("confirmed_tool_receipt") && second.contains("operationId"));
    assert!(!second_rows.iter().any(|m| matches!(serde_json::from_str::<Message>(m), Ok(Message::Assistant(ref a)) if a.tool_calls().any(|c| c.function.name.as_str()=="dispatch"))));
    let l=c.acquire(&two.run_id).unwrap(); c.run_turn(&l,&mut Model{call:false}).unwrap();
    let three=c.enqueue_direct(&scope,&owner,"three","third unique",4,0,60_000,&consent).unwrap();
    let third=history(&three.run_id).join(" "); assert_eq!(third.matches("first unique").count(),1); assert_eq!(third.matches("second unique").count(),1); assert_eq!(third.matches("confirmed receipt").count(),1);
    let l=c.acquire(&three.run_id).unwrap(); c.run_turn(&l,&mut Model{call:false}).unwrap();
    let mut other=scope.clone(); other.model_ref="model\0v2".into();
    let switched=c.enqueue_direct(&other,&owner,"switched","switched",4,0,60_000,&consent).unwrap();
    assert!(history(&switched.run_id).join(" ").contains("confirmed receipt"));
    let different_owner=DirectOwner{principal:"bob".into(),member_instance:"member-b".into()};
    let isolated=c.enqueue_direct(&other,&different_owner,"isolated","isolated",4,0,60_000,&consent).unwrap();
    assert!(!history(&isolated.run_id).join(" ").contains("confirmed receipt"));
    let replaced_member=DirectOwner{principal:"alice".into(),member_instance:"member-new".into()};
    let isolated_member=c.enqueue_direct(&other,&replaced_member,"isolated-member","isolated member",4,0,60_000,&consent).unwrap();
    assert!(!history(&isolated_member.run_id).join(" ").contains("confirmed receipt"));
    let mut other_agent=other.clone(); other_agent.agent="agent-other".into();
    let isolated_agent=c.enqueue_direct(&other_agent,&owner,"isolated-agent","isolated agent",4,0,60_000,&consent).unwrap();
    assert!(!history(&isolated_agent.run_id).join(" ").contains("confirmed receipt"));
    let mut other_channel=other.clone(); other_channel.channel="channel-other".into();
    let other_consent=DirectConsent{channel_id:"channel-other".into(),actions:vec![],thread_ids:vec![]};
    let isolated_channel=c.enqueue_direct(&other_channel,&owner,"isolated-channel","isolated channel",4,0,60_000,&other_consent).unwrap();
    assert!(!history(&isolated_channel.run_id).join(" ").contains("confirmed receipt"));
    drop(db); drop(c); if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none(){fs::remove_dir_all(path).unwrap();}
}

#[test]
fn direct_history_does_not_replay_incomplete_tool_batch() {
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    struct Multi;
    impl ModelPort for Multi {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            rig_adapter::completed_turn(AssistantMessage::new(vec![
                AssistantContent::tool_call("call-a", "create_task".try_into().unwrap(), serde_json::json!({"task":"a"})),
                AssistantContent::tool_call("call-b", "create_task".try_into().unwrap(), serde_json::json!({"task":"b"})),
            ]))
        }
    }
    let (path,cat)=fixture(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let scope=Scope{tenant:"tenant-a".into(),channel:"channel".into(),agent:"agent".into(),principal:"agent-principal".into(),member_instance:"agent-member".into(),model_ref:"model".into()};
    let owner=DirectOwner{principal:"alice".into(),member_instance:"member".into()}; let consent=DirectConsent{channel_id:"channel".into(),actions:vec![],thread_ids:vec![]};
    let mut c=Coordinator::initialize(&rt).unwrap();
    let first=c.enqueue_direct(&scope,&owner,"one","batch objective",4,4,60_000,&consent).unwrap();
    let l=c.acquire(&first.run_id).unwrap(); c.run_turn(&l,&mut Multi).unwrap();
    c.execute_next(&l,&mut Port{outcome:ToolOutcome::Complete("effect A".into()),count:0}).unwrap();
    c.cancel(&first.run_id).unwrap(); assert_eq!(c.status(&first.run_id).unwrap(),"cancelled");
    let next=c.enqueue_direct(&scope,&owner,"two","next",4,4,60_000,&consent).unwrap();
    let db=rt.open_database().unwrap(); let mut q=db.prepare("SELECT kind,body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap();
    let rows: Vec<(String,String)>=q.query_map([&next.run_id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    let joined=rows.iter().map(|(_,b)|b.as_str()).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("effect A")); assert!(joined.contains("cancelled")); assert!(!joined.contains("call-b"));
    assert!(!rows.iter().any(|(kind,_)|kind=="tool"));
    drop(q); drop(db);
    let l=c.acquire(&next.run_id).unwrap(); c.run_turn(&l,&mut Multi).unwrap();
    c.execute_next(&l,&mut Port{outcome:ToolOutcome::Complete("receipt A".into()),count:0}).unwrap();
    c.execute_next(&l,&mut Port{outcome:ToolOutcome::Complete("receipt B".into()),count:0}).unwrap();
    c.run_turn(&l,&mut Model{call:false}).unwrap();
    let third=c.enqueue_direct(&scope,&owner,"three","third",4,0,60_000,&consent).unwrap();
    let db=rt.open_database().unwrap(); let mut q=db.prepare("SELECT kind,body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap();
    let rows: Vec<(String,String)>=q.query_map([&third.run_id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(rows.iter().filter(|(kind,_)|kind=="tool").count(),2);
    let joined=rows.iter().map(|(_,b)|b.as_str()).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("call-a") && joined.contains("call-b") && joined.contains("receipt A") && joined.contains("receipt B"));
    drop(q); drop(db); drop(c); if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none(){fs::remove_dir_all(path).unwrap();}
}

#[test]
fn direct_history_rejects_missing_completed_tool_receipts_and_rolls_back() {
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    struct CurrentTool;
    impl ModelPort for CurrentTool {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::tool_call(
                "call-a", "create_task".try_into().unwrap(), serde_json::json!({"task":"a"}),
            )]))
        }
    }
    for missing_row in [true, false] {
        let (path, cat) = fixture();
        let rt = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
        let scope = Scope { tenant:"tenant-a".into(), channel:"channel".into(), agent:"agent".into(), principal:"agent-principal".into(), member_instance:"agent-member".into(), model_ref:"model\0v1".into() };
        let owner = DirectOwner { principal:"alice".into(), member_instance:"member".into() };
        let consent = DirectConsent { channel_id:"channel".into(), actions:vec![], thread_ids:vec![] };
        let mut c = Coordinator::initialize(&rt).unwrap();
        let first = c.enqueue_direct(&scope, &owner, "one", "objective", 4, 4, 60_000, &consent).unwrap();
        let lease = c.acquire(&first.run_id).unwrap();
        c.run_turn(&lease, &mut CurrentTool).unwrap();
        let mut port = Port { outcome:ToolOutcome::Complete("receipt".into()), count:0 };
        c.execute_next(&lease, &mut port).unwrap();
        c.run_turn(&lease, &mut Model { call:false }).unwrap();
        assert_eq!(c.status(&first.run_id).unwrap(), "complete");
        assert_eq!(port.count, 1);
        let db = rt.open_database().unwrap();
        let sql = if missing_row { "DELETE FROM sa_tool WHERE run=?1" } else { "UPDATE sa_tool SET receipt=NULL WHERE run=?1" };
        assert_eq!(db.execute(sql, [&first.run_id]).unwrap(), 1);
        let counts = || -> Vec<i64> {
            ["sa_run", "sa_inbox", "sa_direct", "sa_direct_message", "sa_message", "sa_tool"]
                .iter().map(|table| db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()).collect()
        };
        let before = counts();
        assert!(matches!(c.enqueue_direct(&scope, &owner, "two", "next", 4, 0, 60_000, &consent), Err(pharos_server::Error::UnsupportedDatabase)));
        assert_eq!(counts(), before);
        assert_eq!(c.status(&first.run_id).unwrap(), "complete");
        assert_eq!(port.count, 1);
        drop(db); drop(c);
        if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none() { fs::remove_dir_all(path).unwrap(); }
    }
}

#[test]
fn direct_history_does_not_bypass_unknown_busy_fence() {
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    let (path,cat)=fixture(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let scope=Scope{tenant:"tenant-a".into(),channel:"channel".into(),agent:"agent".into(),principal:"agent-principal".into(),member_instance:"agent-member".into(),model_ref:"model".into()};
    let owner=DirectOwner{principal:"alice".into(),member_instance:"member".into()}; let consent=DirectConsent{channel_id:"channel".into(),actions:vec![],thread_ids:vec![]};
    let mut c=Coordinator::initialize(&rt).unwrap();
    let first=c.enqueue_direct(&scope,&owner,"one","unknown",4,4,60_000,&consent).unwrap();
    let l=c.acquire(&first.run_id).unwrap(); c.run_turn(&l,&mut Model{call:true}).unwrap();
    c.execute_next(&l,&mut Port{outcome:ToolOutcome::Unknown,count:0}).unwrap();
    assert_eq!(c.status(&first.run_id).unwrap(),"unknown");
    assert!(c.enqueue_direct(&scope,&owner,"two","must wait",4,0,60_000,&consent).is_err());
    drop(c); if std::env::var_os("PHAROS_SA_EVIDENCE_ROOT").is_none(){fs::remove_dir_all(path).unwrap();}
}
