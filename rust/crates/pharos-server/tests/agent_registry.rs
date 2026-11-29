use pharos_server::{
    agents::{Authority, Registry, User},
    TenantCatalog, TenantId,
};
use std::{
    collections::HashSet,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
struct Auth(Mutex<HashSet<(String, String, String)>>);
impl Authority for Auth {
    fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .contains(&(t.into(), p.into(), m.into()))
    }
    fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
}
#[test]
fn tokens_are_scoped_revocable_and_pinned_to_membership() {
    let dir = std::env::temp_dir().join(format!("pharos-agents-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&dir).unwrap();
    let a = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let b = cat
        .bootstrap(&TenantId::parse("tenant-b").unwrap())
        .unwrap();
    let mut ra = Registry::initialize(&a).unwrap();
    let rb = Registry::initialize(&b).unwrap();
    let auth = Auth(Mutex::new(HashSet::from([
        ("tenant-a".into(), "user-a".into(), "member-a".into()),
        ("tenant-a".into(), "user-b".into(), "member-b".into()),
        ("tenant-b".into(), "user-a".into(), "member-a".into()),
    ])));
    let owner = User {
        principal: "user-a",
        membership: "member-a",
    };
    let other = User {
        principal: "user-b",
        membership: "member-b",
    };
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = ra
        .register(
            &auth,
            &owner,
            "Helper",
            Some("codex"),
            Some("opaque"),
            expiry,
            &["channel.read".into(), "task.dispatch".into()],
        )
        .unwrap();
    assert_eq!(ra.resolve(&auth, &token).unwrap(), agent);
    assert!(!agent.capabilities.iter().any(|cap| cap == "feedback.submit"));
    let (feedback_agent, feedback_token) = ra
        .register(&auth, &owner, "Feedback", None, None, expiry,
            &["feedback.submit".into()])
        .unwrap();
    let resolved_feedback = ra.resolve(&auth, &feedback_token).unwrap();
    assert_eq!(resolved_feedback, feedback_agent);
    assert_eq!(resolved_feedback.capabilities, vec!["feedback.submit"]);
    let (posting_agent, posting_token) = ra
        .register(&auth, &owner, "Poster", None, None, expiry,
            &["channel.post".into()])
        .unwrap();
    assert_eq!(ra.resolve(&auth, &posting_token).unwrap(), posting_agent);
    assert!(!posting_agent.capabilities.iter().any(|cap| cap == "feedback.submit"));
    let db = a.open_database().unwrap();
    let stored: Vec<u8> = db
        .query_row(
            "SELECT digest FROM ag_agent WHERE id=?1",
            [&agent.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert_ne!(stored, token.as_bytes());
    drop(db);
    assert!(rb.resolve(&auth, &token).is_err());
    assert!(ra.list(&auth, &other).unwrap().is_empty());
    assert!(ra.revoke(&auth, &other, &agent.id).is_err());
    assert!(ra
        .register(
            &auth,
            &owner,
            "bad",
            None,
            None,
            expiry,
            &["review.approve".into()]
        )
        .is_err());
    assert!(ra
        .register(
            &auth,
            &owner,
            "expired",
            None,
            None,
            expiry - 1200,
            &["channel.read".into()]
        )
        .is_err());
    auth.0
        .lock()
        .unwrap()
        .remove(&("tenant-a".into(), "user-a".into(), "member-a".into()));
    auth.0
        .lock()
        .unwrap()
        .insert(("tenant-a".into(), "user-a".into(), "new-member".into()));
    assert!(ra.resolve(&auth, &token).is_err());
    let new_owner = User {
        principal: "user-a",
        membership: "new-member",
    };
    ra.revoke(&auth, &new_owner, &agent.id).unwrap();
    assert!(ra.resolve(&auth, &token).is_err());
    drop(ra);
    drop(rb);
    std::fs::remove_dir_all(dir).unwrap();
}
