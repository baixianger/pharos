#![cfg(feature = "superagent")]
use pharos_server::{superagent::{rig_adapter, Coordinator, ModelPort, ModelUsage, Scope, Turn}, TenantCatalog, TenantId};
use rig_core::completion::message::{AssistantContent, AssistantMessage};
use uuid::Uuid;

struct Meter(u64);
impl ModelPort for Meter {
    fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
        rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
    }
    fn take_usage(&mut self) -> Option<ModelUsage> {
        Some(ModelUsage { total_tokens: Some(self.0), ..Default::default() })
    }
}

#[test]
fn interleaved_usage_remains_scoped_and_survives_restart() {
    let path = std::env::temp_dir().join(format!("pharos-usage-scopes-{}", Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    let mut make = |owner: Option<(&str, &str)>, agent: &str, model: &str, tokens: Option<u64>| {
        let key = Uuid::new_v4().to_string();
        let run = c.enqueue("channel", agent, owner.map_or("public", |o| o.0), &key, "private input", 2, 0).unwrap();
        db.execute("UPDATE sa_run SET model_ref=?2 WHERE id=?1", rusqlite::params![run, model]).unwrap();
        if let Some((principal, member)) = owner {
            db.execute("INSERT INTO sa_direct(run,channel,agent,owner,member_instance,request_id,body,consent) VALUES(?1,'channel',?2,?3,?4,?5,'private','{}')", rusqlite::params![run, agent, principal, member, key]).unwrap();
        }
        if let Some(tokens) = tokens {
            let lease = c.acquire(&run).unwrap();
            c.run_turn(&lease, &mut Meter(tokens)).unwrap();
        }
        run
    };
    let alice = make(Some(("alice", "m1")), "agent", "model\0rev1", Some(10));
    let bob = make(Some(("bob", "m2")), "agent", "model\0rev1", Some(20));
    let public = make(None, "agent", "model\0rev1", Some(30));
    let next = make(Some(("alice", "m1")), "agent", "model\0rev1", None);
    let other_agent = make(Some(("alice", "m1")), "other", "model\0rev1", None);
    let other_revision = make(Some(("alice", "m1")), "agent", "model\0rev2", None);
    let other_member = make(Some(("alice", "new")), "agent", "model\0rev1", None);
    let other_public = make(None, "agent", "model\0rev1", None);
    drop(make);
    assert_eq!(c.context_usage("channel", "alice", "m1").unwrap().unwrap()["runId"], alice);
    assert_eq!(c.context_usage("channel", "bob", "m2").unwrap().unwrap()["runId"], bob);
    assert_eq!(c.context_usage("channel", "someone", "x").unwrap().unwrap()["runId"], public);
    assert_eq!(c.context_usage_for_run(&next).unwrap().unwrap()["runId"], alice);
    for run in [&other_agent, &other_revision, &other_member, &other_public] { assert!(c.context_usage_for_run(run).unwrap().is_none()); }
    assert!(c.put_note("channel", "internal:model-usage:forged", "x", "user").is_err());
    assert!(c.notes("channel").unwrap().is_empty());
    drop(c);
    let c = Coordinator::open(&rt).unwrap();
    assert_eq!(c.context_usage("channel", "alice", "m1").unwrap().unwrap()["runId"], alice);
    assert_eq!(c.context_usage_for_run(&next).unwrap().unwrap()["runId"], alice);
    // Legacy singleton remains eligible only when its referenced run matches scope.
    db.execute("DELETE FROM sa_note WHERE id LIKE 'internal:model-usage:%'", []).unwrap();
    assert_eq!(c.context_usage("channel", "someone", "x").unwrap().unwrap()["runId"], public);
    assert!(c.context_usage_for_run(&next).unwrap().is_none());
    drop(c); drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn public_usage_order_follows_observation_time_not_run_creation() {
    let path = std::env::temp_dir().join(format!("pharos-usage-order-{}", Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&path).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    let mut run = |key: &str, owner: Option<(&str, &str)>| {
        let id = c.enqueue("channel", "agent", owner.map_or("public", |o| o.0), key, "input", 2, 0).unwrap();
        if let Some((principal, member)) = owner {
            db.execute("INSERT INTO sa_direct(run,channel,agent,owner,member_instance,request_id,body,consent) VALUES(?1,'channel','agent',?2,?3,?4,'private','{}')", rusqlite::params![id, principal, member, key]).unwrap();
        }
        let lease = c.acquire(&id).unwrap();
        c.run_turn(&lease, &mut Meter(10)).unwrap();
        id
    };
    let a = run("a", None);
    let b = run("b", None);
    let private = run("private", Some(("alice", "m1")));
    drop(run);
    for (id, time) in [(&a, 200), (&b, 100), (&private, 50)] {
        db.execute("UPDATE sa_note SET body=json_set(body,'$.observedAtMs',?2) WHERE channel='channel' AND id=?1", rusqlite::params![format!("internal:model-usage:{id}"), time]).unwrap();
    }
    assert_eq!(c.context_usage("channel", "other", "m1").unwrap().unwrap()["runId"], a);
    assert_eq!(c.context_usage("channel", "alice", "wrong").unwrap().unwrap()["runId"], a);
    assert_eq!(c.context_usage("channel", "alice", "m1").unwrap().unwrap()["runId"], private);
    drop(c); drop(db);
    std::fs::remove_dir_all(path).unwrap();
}
