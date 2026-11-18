//! Owned registry rows; host-qualified locations are metadata, never mounts.
use pharos_api::ProjectLocation;
use pharos_chat::{ChatService, ConversationRef, MemberSessionTarget, SqliteChatStore};
fn seed(db: &rusqlite::Connection) {
    for id in ["manual-one", "manual-two", "known-repo"] {
        db.execute("INSERT INTO projects VALUES(?1,?1,'','{}')", [id])
            .unwrap();
    }
    db.execute(
        "UPDATE projects SET meta_json=?1 WHERE project_id='known-repo'",
        [r#"{"repositoryUrl":"https://github.com/pai/known"}"#],
    )
    .unwrap();
    for (host, path) in [
        ("host-a", "/work/local-known"),
        ("host-b", "/work/remote-known"),
    ] {
        db.execute(
            "INSERT INTO project_checkouts VALUES(?1,'known-repo',?2)",
            rusqlite::params![host, path],
        )
        .unwrap();
    }
}
#[test]
fn child_enrollment_reuses_registry_and_retains_manual_and_prior_links() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("registry.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    seed(&db);
    let c = store
        .create_channel(
            "Resources",
            &["manual-one".into(), "manual-two".into()],
            &["agent".into()],
            "c",
        )
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "Child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let target = MemberSessionTarget {
        host_id: "host-b".into(),
        provider: "simulation".into(),
        session_id: "peer:host-b:one".into(),
    };
    let location = ProjectLocation {
        host_id: "host-b".into(),
        path: "/work/remote-known".into(),
    };
    let joined = store
        .enroll_chat_member_with_project(&scope, "agent", "Agent", Some(&target), Some(&location))
        .unwrap();
    assert_eq!(joined.associated_project_id.as_deref(), Some("known-repo"));
    assert_eq!(
        store.get_thread(&scope).unwrap().project_ids,
        vec!["known-repo", "manual-one", "manual-two"]
    );
    assert_eq!(
        store.get_channel(&c.channel_id).unwrap().project_ids,
        vec!["manual-one", "manual-two"]
    );
    let first = joined.binding.unwrap();
    let same = store
        .bind_chat_member_with_project(&scope, "agent", &target, Some(&location))
        .unwrap();
    assert_eq!(first.version, same.version);
    assert_eq!(
        db.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    let next = MemberSessionTarget {
        session_id: "peer:host-b:two".into(),
        ..target
    };
    let next_location = ProjectLocation {
        path: "/work/another".into(),
        ..location
    };
    store
        .bind_chat_member_with_project(&scope, "agent", &next, Some(&next_location))
        .unwrap();
    let links = store.get_thread(&scope).unwrap().project_ids;
    assert_eq!(links.len(), 4);
    for id in ["known-repo", "manual-one", "manual-two"] {
        assert!(links.iter().any(|p| p == id));
    }
    store.leave_chat_member(&scope, "agent").unwrap();
    assert_eq!(store.get_thread(&scope).unwrap().project_ids, links);
    let projects = store.registered_projects().unwrap();
    let repo = projects
        .iter()
        .find(|p| p.project_id.as_deref() == Some("known-repo"))
        .unwrap();
    assert_eq!(repo.locations.len(), 2);
    assert_eq!(
        repo.repository_url.as_deref(),
        Some("https://github.com/pai/known")
    );
}
#[test]
fn ambiguous_location_rolls_back_enrollment_and_no_cwd_remains_unknown() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("registry.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    seed(&db);
    db.execute(
        "INSERT INTO project_checkouts VALUES('host-b','manual-one','/work/remote-known')",
        [],
    )
    .unwrap();
    let c = store.create_channel("Resources", &[], &[], "c").unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    let target = MemberSessionTarget {
        host_id: "host-b".into(),
        provider: "simulation".into(),
        session_id: "peer:host-b:one".into(),
    };
    let location = ProjectLocation {
        host_id: "host-b".into(),
        path: "/work/remote-known".into(),
    };
    assert!(
        store
            .enroll_chat_member_with_project(
                &scope,
                "agent",
                "Agent",
                Some(&target),
                Some(&location)
            )
            .is_err()
    );
    assert!(
        !store
            .get_channel(&c.channel_id)
            .unwrap()
            .member_ids
            .contains(&"agent".into())
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM chat_member_tokens", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        store
            .get_channel(&c.channel_id)
            .unwrap()
            .project_ids
            .is_empty()
    );
    let unknown = ProjectLocation {
        path: String::new(),
        ..location
    };
    let joined = store
        .enroll_chat_member_with_project(&scope, "agent", "Agent", Some(&target), Some(&unknown))
        .unwrap();
    assert!(joined.associated_project_id.is_none());
    assert!(
        store
            .get_channel(&c.channel_id)
            .unwrap()
            .project_ids
            .is_empty()
    );
}
