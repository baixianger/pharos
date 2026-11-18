//! Real subprocess/SQLite checks; no provider or Session adapter is involved.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use pharos_api::SendChatMessageRequest;
use pharos_chat::{SenderIdentity, SqliteChatStore, WakeDeliveryState};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const TEST_NAME: &str = "independent_processes_deduplicate_claim_and_preserve_unknown_outcome";
const WORKER_ENV: &str = "PHAROS_THREAD_TEST_PROCESS_ACTION";

struct Worker {
    child: Child,
    output: PathBuf,
    ready: PathBuf,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn spawn_worker(root: &Path, action: &str, index: usize, message: &str) -> Worker {
    let output = root.join(format!("{action}-{index}.json"));
    let ready = root.join(format!("{action}-{index}.ready"));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(WORKER_ENV, action)
        .env("PHAROS_THREAD_TEST_ROOT", root)
        .env("PHAROS_THREAD_TEST_OUTPUT", &output)
        .env("PHAROS_THREAD_TEST_READY", &ready)
        .env("PHAROS_THREAD_TEST_MESSAGE", message)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    Worker {
        child,
        output,
        ready,
    }
}

fn results(root: &Path, action: &str, workers: &mut [Worker]) -> Vec<Value> {
    for worker in workers.iter() {
        wait_for(&worker.ready);
    }
    fs::write(root.join(format!("{action}.go")), b"go").unwrap();
    workers
        .iter_mut()
        .map(|worker| {
            wait_for(&worker.output);
            serde_json::from_slice(&fs::read(&worker.output).unwrap()).unwrap()
        })
        .collect()
}

fn worker(action: &str) {
    let root = PathBuf::from(std::env::var_os("PHAROS_THREAD_TEST_ROOT").unwrap());
    let store = SqliteChatStore::open(&root.join("threads.sqlite")).unwrap();
    fs::write(
        std::env::var_os("PHAROS_THREAD_TEST_READY").unwrap(),
        b"ready",
    )
    .unwrap();
    wait_for(&root.join(format!("{action}.go")));
    let message = std::env::var("PHAROS_THREAD_TEST_MESSAGE").unwrap();
    let result = match action {
        "send" => {
            let sent = store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(&store, "process-room"),
                    &SenderIdentity {
                        member_id: "human".into(),
                        nick: "Human".into(),
                    },
                    SendChatMessageRequest {
                        text: "process-owned marker".into(),
                        target_member_ids: vec!["agent".into()],
                        reply_to_message_id: None,
                        idempotency_key: Some("shared-request".into()),
                    },
                    6,
                )
                .unwrap();
            json!({"messageId": sent.message.id, "newDeliveries": sent.deliveries.len()})
        }
        "claim" => json!({
            "claimed": store.claim_chat_wake(&chat_fixture::channel_scope(&store, "process-room"), &message, "agent", Some(1))
                .unwrap().is_some()
        }),
        "recover" => {
            let changed = store.recover_in_flight_on_startup().unwrap();
            let reclaimed = store
                .claim_chat_wake(
                    &chat_fixture::channel_scope(&store, "process-room"),
                    &message,
                    "agent",
                    Some(1),
                )
                .unwrap()
                .is_some();
            json!({"recovered": changed, "reclaimed": reclaimed})
        }
        other => panic!("unexpected worker action {other}"),
    };
    let output = PathBuf::from(std::env::var_os("PHAROS_THREAD_TEST_OUTPUT").unwrap());
    let staging = output.with_extension("staging");
    fs::write(&staging, serde_json::to_vec(&result).unwrap()).unwrap();
    fs::rename(staging, output).unwrap();
    if action == "claim" && result["claimed"] == true {
        // Parent kills the actual winning process after observing its durable claim.
        // No completion/cleanup callback is allowed to change the delivery state.
        loop {
            thread::park();
        }
    }
}

#[test]
fn independent_processes_deduplicate_claim_and_preserve_unknown_outcome() {
    if let Ok(action) = std::env::var(WORKER_ENV) {
        worker(&action);
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    // Optional retained artifact directory for the project evidence run.
    let root = std::env::var_os("PHAROS_THREAD_TEST_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().to_path_buf());
    fs::create_dir_all(&root).unwrap();
    let db = root.join("threads.sqlite");
    assert!(!db.exists(), "use a fresh, test-owned evidence directory");
    let store = SqliteChatStore::open(&db).unwrap();
    chat_fixture::enroll_scenario(&store, "process-room", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "process-room", "agent", "Agent").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "process-room"),
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("same-session").into(),
            },
        )
        .unwrap();

    let mut senders = vec![
        spawn_worker(&root, "send", 0, ""),
        spawn_worker(&root, "send", 1, ""),
    ];
    let sender_pids: Vec<_> = senders.iter().map(|w| w.child.id()).collect();
    assert_ne!(sender_pids[0], sender_pids[1]);
    let sends = results(&root, "send", &mut senders);
    for sender in &mut senders {
        assert!(sender.child.wait().unwrap().success());
    }
    assert_eq!(sends[0]["messageId"], sends[1]["messageId"]);
    assert_eq!(
        sends
            .iter()
            .map(|r| r["newDeliveries"].as_u64().unwrap())
            .sum::<u64>(),
        1
    );
    let message = sends[0]["messageId"].as_str().unwrap();

    let mut claimers = vec![
        spawn_worker(&root, "claim", 0, message),
        spawn_worker(&root, "claim", 1, message),
    ];
    let claimant_pids: Vec<_> = claimers.iter().map(|w| w.child.id()).collect();
    assert_ne!(claimant_pids[0], claimant_pids[1]);
    let claims = results(&root, "claim", &mut claimers);
    assert_eq!(claims.iter().filter(|r| r["claimed"] == true).count(), 1);
    for (claimer, result) in claimers.iter_mut().zip(&claims) {
        if result["claimed"] == true {
            claimer.child.kill().unwrap();
            assert!(!claimer.child.wait().unwrap().success());
        } else {
            assert!(claimer.child.wait().unwrap().success());
        }
    }
    assert_eq!(
        store
            .chat_deliveries(&chat_fixture::channel_scope(&store, "process-room"), None)
            .unwrap()[0]
            .state,
        WakeDeliveryState::InFlight
    );
    let mut recovery = vec![spawn_worker(&root, "recover", 0, message)];
    let recovery_pid = recovery[0].child.id();
    let recovered = results(&root, "recover", &mut recovery);
    assert!(recovery[0].child.wait().unwrap().success());
    assert_eq!(recovered[0], json!({"recovered": 1, "reclaimed": false}));
    let delivery = store
        .chat_deliveries(&chat_fixture::channel_scope(&store, "process-room"), None)
        .unwrap()
        .remove(0);
    assert_eq!(delivery.state, WakeDeliveryState::Uncertain);
    assert_eq!(delivery.session_id, "same-session");
    assert_eq!(delivery.binding_version, 1);
    assert_eq!(
        delivery.error.as_deref(),
        Some("process_restarted_in_flight")
    );
    assert!(
        !store
            .complete_chat_wake(
                &chat_fixture::channel_scope(&store, "process-room"),
                message,
                "agent",
                "wrong-attempt",
                WakeDeliveryState::Consumed,
                None
            )
            .unwrap()
    );

    // Independent raw SQL checks catch duplicate messages/chains/targets even if
    // the store's return values incorrectly hide them.
    let conn = rusqlite::Connection::open(&db).unwrap();
    for table in ["chat_messages", "chat_auto_chains", "chat_wake_deliveries"] {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "unexpected durable row count in {table}");
    }
    fs::write(
        root.join("result.json"),
        serde_json::to_vec_pretty(&json!({
            "senderPids": sender_pids,
            "newDeliveries": 1,
            "claimantPids": claimant_pids,
            "claimWinners": 1,
            "winnerKilledBeforeCompletion": true,
            "recoveryPid": recovery_pid,
            "finalState": "uncertain",
            "automaticReplay": false,
            "providerUsed": false
        }))
        .unwrap(),
    )
    .unwrap();
}
