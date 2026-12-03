#![cfg(feature = "superagent")]
use pharos_server::{superagent::{compact::Summarizer, rig_adapter, Coordinator}, TenantCatalog, TenantId};

struct Summary(bool);
impl Summarizer for Summary {
    fn summarize(&mut self, _: &[String]) -> Result<String, String> {
        if self.0 { Ok("brief summary".into()) } else { Err("private provider error".into()) }
    }
}

#[test]
fn compaction_metadata_survives_restart_and_failures_are_private() {
    let path = std::env::temp_dir().join(format!("pharos-compact-event-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let original = format!("original secret {}", "detail ".repeat(100));
    let run = c.enqueue("channel", "agent", "alice", "event", &original, 3, 0).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("current request").unwrap()]).unwrap();
    drop(db);
    c.request_compaction("channel", "alice", "").unwrap();
    assert_eq!(c.compaction_details("channel", "alice", "").unwrap().unwrap()["state"], "queued");
    assert!(c.compaction_details("channel", "bob", "").unwrap().is_some());
    assert!(c.compaction_details("other-channel", "alice", "").unwrap().is_none());
    let lease = c.acquire(&run).unwrap();
    c.compact_requested(&lease, &mut Summary(true)).unwrap();
    let details = c.compaction_details("channel", "alice", "").unwrap().unwrap();
    assert_eq!(details["state"], "complete");
    assert_eq!(details["trigger"], "manual");
    assert_eq!(c.compaction_summary("channel", "alice", "").unwrap().as_deref(), Some("brief summary"));
    assert!(details["before"]["serializedBytes"].as_u64().unwrap() > details["after"]["serializedBytes"].as_u64().unwrap());
    assert!(!details.to_string().contains("original secret"));
    let db = rt.open_database().unwrap();
    let journal: Vec<String> = db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap().query_map([&run], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(journal[0].contains("original secret"));
    assert!(journal[1].contains("current request"));
    drop(db);
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    assert_eq!(c.compaction_details("channel", "alice", "").unwrap().unwrap(), details);
    c.recover("channel").unwrap();
    let lease = c.acquire(&run).unwrap();
    assert!(c.compact_automatic(&lease, &mut Summary(false)).is_err());
    let failed = c.compaction_details("channel", "alice", "").unwrap().unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["trigger"], "automatic");
    assert!(c.compaction_summary("channel", "alice", "").unwrap().is_none());
    assert_eq!(failed["errorCode"], "compact_failed");
    assert!(!failed.to_string().contains("private provider error"));
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn manual_failure_is_recorded() {
    let path = std::env::temp_dir().join(format!("pharos-compact-failure-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("channel", "agent", "alice", "event", &"detail ".repeat(100), 3, 0).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("current").unwrap()]).unwrap();
    c.request_compaction("channel", "alice", "").unwrap();
    let lease = c.acquire(&run).unwrap();
    c.compact_requested(&lease, &mut Summary(false)).unwrap();
    assert_eq!(c.compaction_status("channel", "alice", "").unwrap().as_deref(), Some("failed"));
    let details = c.compaction_details("channel", "alice", "").unwrap().unwrap();
    assert_eq!(details["state"], "failed");
    assert_eq!(details["trigger"], "manual");
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn interrupted_manual_compaction_does_not_repeat_after_recovery() {
    struct Crash;
    impl Summarizer for Crash {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> { panic!("simulated worker crash") }
    }
    struct NeverCall;
    impl Summarizer for NeverCall {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> { panic!("interrupted summary must not be repeated") }
    }
    let path = std::env::temp_dir().join(format!("pharos-compact-interrupt-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("channel", "agent", "alice", "event", &"detail ".repeat(100), 3, 0).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("current").unwrap()]).unwrap();
    c.request_compaction("channel", "alice", "").unwrap();
    let lease = c.acquire(&run).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.compact_requested(&lease, &mut Crash)));
    assert!(result.is_err());
    assert_eq!(c.compaction_details("channel", "alice", "").unwrap().unwrap()["state"], "running");
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    c.recover("channel").unwrap();
    let interrupted = c.compaction_details("channel", "alice", "").unwrap().unwrap();
    assert_eq!(interrupted["state"], "interrupted");
    assert_eq!(interrupted["errorCode"], "interrupted");
    assert!(interrupted["finishedAtMs"].is_null());
    let new_lease = c.acquire(&run).unwrap();
    assert_ne!(lease.epoch, new_lease.epoch);
    assert_eq!(c.compaction_details("channel", "alice", "").unwrap().unwrap()["state"], "interrupted");
    assert!(c.compact_requested(&new_lease, &mut NeverCall).unwrap());
    assert_eq!(c.compaction_status("channel", "alice", "").unwrap().as_deref(), Some("failed"));
    assert_eq!(c.compaction_details("channel", "alice", "").unwrap().unwrap()["state"], "interrupted");
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn channel_events_are_visible_to_authorized_members_but_direct_events_are_private() {
    use pharos_server::superagent::{DirectConsent, DirectOwner, Scope};
    let path = std::env::temp_dir().join(format!("pharos-compact-scope-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let other = catalog.bootstrap(&TenantId::parse("tenant-b").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("channel", "agent", "agent-principal", "event", &"detail ".repeat(100), 3, 0).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("current").unwrap()]).unwrap();
    let lease = c.acquire(&run).unwrap();
    assert!(c.compact_automatic(&lease, &mut Summary(false)).is_err());
    assert_eq!(c.compaction_details("channel", "human", "human-member").unwrap().unwrap()["state"], "failed");
    assert!(c.compaction_details("other-channel", "human", "human-member").unwrap().is_none());
    let other_c = Coordinator::initialize(&other).unwrap();
    assert!(other_c.compaction_details("channel", "human", "human-member").unwrap().is_none());
    drop(other_c);
    let scope = Scope { tenant:"tenant-a".into(), channel:"private".into(), agent:"agent".into(), principal:"agent-principal".into(), member_instance:"agent-member".into(), model_ref:"model".into() };
    let owner = DirectOwner { principal:"alice".into(), member_instance:"member".into() };
    let consent = DirectConsent { channel_id:"private".into(), actions:vec![], thread_ids:vec![] };
    let direct = c.enqueue_direct(&scope, &owner, "direct-event", "private request", 3, 0, 60_000, &consent).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![direct.run_id, rig_adapter::user_message("current").unwrap()]).unwrap();
    let direct_lease = c.acquire(&direct.run_id).unwrap();
    assert!(c.compact_automatic(&direct_lease, &mut Summary(false)).is_err());
    assert!(c.compaction_details("private", "alice", "member").unwrap().is_some());
    assert!(c.compaction_details("private", "bob", "member").unwrap().is_none());
    assert!(c.compaction_details("private", "alice", "other-member").unwrap().is_none());
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn direct_summary_is_only_visible_to_its_owner_membership() {
    use pharos_server::superagent::{DirectConsent, DirectOwner, Scope};
    let path = std::env::temp_dir().join(format!("pharos-compact-summary-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let scope = Scope { tenant:"tenant-a".into(), channel:"private".into(), agent:"agent".into(), principal:"agent-principal".into(), member_instance:"agent-member".into(), model_ref:"model".into() };
    let owner = DirectOwner { principal:"alice".into(), member_instance:"member".into() };
    let consent = DirectConsent { channel_id:"private".into(), actions:vec![], thread_ids:vec![] };
    let direct = c.enqueue_direct(&scope, &owner, "event", "current", 3, 0, 60_000, &consent).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("UPDATE sa_message SET seq=seq+1 WHERE run=?1", [&direct.run_id]).unwrap();
    db.execute("INSERT INTO sa_message(seq,run,kind,body) VALUES(1,?1,'user',?2)", rusqlite::params![direct.run_id, rig_adapter::user_message(&"original detail ".repeat(100)).unwrap()]).unwrap();
    drop(db);
    let lease = c.acquire(&direct.run_id).unwrap();
    c.compact_automatic(&lease, &mut Summary(true)).unwrap();
    assert_eq!(c.compaction_summary("private", "alice", "member").unwrap().as_deref(), Some("brief summary"));
    assert!(c.compaction_summary("private", "bob", "member").unwrap().is_none());
    assert!(c.compaction_summary("private", "alice", "other-member").unwrap().is_none());
    assert!(c.compaction_summary("other", "alice", "member").unwrap().is_none());
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn interrupted_automatic_summary_can_restart_only_with_a_new_lease() {
    struct Crash;
    impl Summarizer for Crash {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> { panic!("simulated summary crash") }
    }
    struct NeverCall;
    impl Summarizer for NeverCall {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> { panic!("same lease must not repeat") }
    }
    let path = std::env::temp_dir().join(format!("pharos-compact-auto-recovery-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("channel", "agent", "agent-principal", "event", &"original detail ".repeat(100), 3, 0).unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)", rusqlite::params![run, rig_adapter::user_message("current request").unwrap()]).unwrap();
    let lease = c.acquire(&run).unwrap();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.compact_automatic(&lease, &mut Crash))).is_err());
    assert!(c.compact_automatic(&lease, &mut NeverCall).is_err());
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    c.recover("channel").unwrap();
    assert_eq!(c.compaction_details("channel", "human", "member").unwrap().unwrap()["state"], "interrupted");
    let next = c.acquire(&run).unwrap();
    assert_ne!(lease.epoch, next.epoch);
    c.compact_automatic(&next, &mut Summary(true)).unwrap();
    assert_eq!(c.compaction_summary("channel", "human", "member").unwrap().as_deref(), Some("brief summary"));
    let db = rt.open_database().unwrap();
    let journal: Vec<String> = db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap().query_map([&run], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(journal[0].contains("original detail"));
    assert!(journal[1].contains("current request"));
    drop(db);
    drop(c);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn shared_run_without_history_skips_automatic_compaction_without_failure_event() {
    struct NeverCall;
    impl Summarizer for NeverCall {
        fn summarize(&mut self, _: &[String]) -> Result<String, String> { panic!("no prefix to summarize") }
    }
    let root = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = c.enqueue("channel", "agent", "alice", "event", "current request", 3, 0).unwrap();
    let lease = c.acquire(&run).unwrap();
    assert!(!c.compact_automatic(&lease, &mut NeverCall).unwrap());
    assert!(c.compaction_details("channel", "alice", "").unwrap().is_none());
    assert_eq!(c.status(&run).unwrap(), "running");
}
