#![cfg(unix)]

use pharos_chat::{ChatActor, ChatActorKind, ConversationRef, SqliteChatStore};
use std::os::unix::fs::PermissionsExt;

#[test]
fn main_stream_is_durable_scoped_and_distinct_from_threads() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path().join("chat.db");
    let store = SqliteChatStore::initialize_tenant(&path, "tenant-a").unwrap();
    let user = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "alice".into(),
        owner_principal_id: "alice".into(),
        membership_instance: "m1".into(),
        session_ref: None,
    };
    let bob = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "bob".into(),
        owner_principal_id: "bob".into(),
        membership_instance: "m2".into(),
        session_ref: None,
    };
    let agent = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: "agent".into(),
        owner_principal_id: "alice".into(),
        membership_instance: "m1".into(),
        session_ref: Some("opaque".into()),
    };
    let c = store
        .hosted_create_channel(&user, "Main", "channel-key")
        .unwrap()
        .channel_id;
    let other = store
        .hosted_create_channel(&user, "Other", "other-key")
        .unwrap()
        .channel_id;
    store
        .hosted_set_member(&user, &c, &bob, "member", true)
        .unwrap();
    store
        .hosted_set_member(&user, &c, &agent, "member", true)
        .unwrap();
    let thread = store
        .hosted_create_thread(&user, &c, "Thread", "thread-key")
        .unwrap();
    let thread_msg = store
        .hosted_send(
            &user,
            &c,
            &thread.thread_id,
            "thread only",
            "thread-message",
        )
        .unwrap();
    let scope = ConversationRef::channel(&c);
    let a = store
        .hosted_send_scope(&user, &scope, "first", "one")
        .unwrap();
    assert_eq!(
        store
            .hosted_send_scope(&user, &scope, "first", "one")
            .unwrap()
            .id,
        a.id
    );
    assert!(store
        .hosted_send_scope(&user, &scope, "changed", "one")
        .is_err());
    let b = store
        .hosted_send_scope(&user, &scope, "second", "two")
        .unwrap();
    let reply = store
        .hosted_send_scope_reply(&agent, &scope, "reply", "op-1", Some(&a.id))
        .unwrap();
    assert_eq!(reply.reply_to.as_ref().unwrap().message_id, a.id);
    assert_eq!(
        store
            .hosted_send_scope_reply(&agent, &scope, "reply", "op-1", Some(&a.id))
            .unwrap()
            .id,
        reply.id
    );
    assert!(store
        .hosted_send_scope_reply(&agent, &scope, "reply", "op-2", Some(&thread_msg.id))
        .is_err());
    assert!(store
        .hosted_send_scope_reply(
            &agent,
            &ConversationRef::channel(&other),
            "reply",
            "op-3",
            Some(&a.id)
        )
        .is_err());
    assert!(store
        .hosted_channel_message(&user, &c, &thread_msg.id)
        .is_err());
    assert!(store.hosted_channel_message(&user, &other, &a.id).is_err());
    assert_eq!(
        store
            .hosted_channel_request(&user, &c, "one")
            .unwrap()
            .message
            .id,
        a.id
    );
    assert!(store.hosted_channel_request(&bob, &c, "one").is_err());
    let stale = ChatActor {
        membership_instance: "removed-instance".into(),
        ..user.clone()
    };
    assert!(store
        .hosted_channel_page(&stale, &c, None, None, 10)
        .is_err());
    let recent = store.hosted_channel_page(&user, &c, None, None, 2).unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|m| m.message.id.as_str())
            .collect::<Vec<_>>(),
        vec![b.id.as_str(), reply.id.as_str()]
    );
    let earlier = store
        .hosted_channel_page(&user, &c, Some(&b.id), None, 2)
        .unwrap();
    assert_eq!(earlier.len(), 1);
    assert_eq!(earlier[0].message.id, a.id);
    let forward = store
        .hosted_channel_page(&user, &c, None, Some(&a.id), 2)
        .unwrap();
    assert_eq!(forward.len(), 2);
    assert!(store
        .hosted_channel_page(&user, &c, Some(&thread_msg.id), None, 2)
        .is_err());
    let events = store.hosted_pending_events(&bob, &c, 100).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "channel_message_posted")
            .count(),
        3
    );
    assert!(events
        .iter()
        .any(|e| e.kind == "channel_message_posted" && e.entity_id == a.id));
    let agent_events = store.hosted_pending_events(&agent, &c, 100).unwrap();
    assert!(!agent_events.iter().any(|e| e.entity_id == reply.id));
    drop(store);
    let reopened = SqliteChatStore::open_tenant(&path, "tenant-a").unwrap();
    assert_eq!(
        reopened
            .hosted_channel_request(&user, &c, "one")
            .unwrap()
            .message
            .id,
        a.id
    );
    assert_eq!(
        reopened
            .hosted_pending_events(&bob, &c, 100)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "channel_message_posted")
            .count(),
        3
    );
    // Retry after reopen remains one event for both main and legacy Thread.
    assert_eq!(
        reopened
            .hosted_send_scope(&user, &scope, "first", "one")
            .unwrap()
            .id,
        a.id
    );
    assert_eq!(
        reopened
            .hosted_send(
                &user,
                &c,
                &thread.thread_id,
                "thread only",
                "thread-message"
            )
            .unwrap()
            .id,
        thread_msg.id
    );
    assert!(reopened
        .hosted_send_scope(&user, &scope, "different", "one")
        .is_err());
    assert!(reopened
        .hosted_send(&user, &c, &thread.thread_id, "different", "thread-message")
        .is_err());
    let events = reopened.hosted_pending_events(&bob, &c, 100).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "channel_message_posted" && e.entity_id == a.id)
            .count(),
        1
    );
    let thread_entity = format!("{}:{}", thread.thread_id, thread_msg.id);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "message_posted" && e.entity_id == thread_entity)
            .count(),
        1
    );
    drop(reopened);
    // Simulate future outbox retention: replay still must not resurrect events.
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute("DELETE FROM hosted_outbox WHERE (event_kind='channel_message_posted' AND entity_id=?1) OR (event_kind='message_posted' AND entity_id=?2)",rusqlite::params![a.id,thread_entity]).unwrap();
    drop(raw);
    let reopened = SqliteChatStore::open_tenant(&path, "tenant-a").unwrap();
    reopened
        .hosted_send_scope(&user, &scope, "first", "one")
        .unwrap();
    reopened
        .hosted_send(
            &user,
            &c,
            &thread.thread_id,
            "thread only",
            "thread-message",
        )
        .unwrap();
    let events = reopened.hosted_pending_events(&bob, &c, 100).unwrap();
    assert!(!events
        .iter()
        .any(|e| e.entity_id == a.id || e.entity_id == thread_entity));
}

#[test]
fn thread_pages_follow_commit_order_and_reject_foreign_cursors() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteChatStore::initialize_tenant(&dir.path().join("chat.db"), "tenant").unwrap();
    let user = ChatActor { kind: ChatActorKind::User, actor_id: "alice".into(), owner_principal_id: "alice".into(), membership_instance: "m1".into(), session_ref: None };
    let channel = store.hosted_create_channel(&user, "Channel", "channel").unwrap().channel_id;
    let thread = store.hosted_create_thread(&user, &channel, "Thread", "thread").unwrap().thread_id;
    let other = store.hosted_create_thread(&user, &channel, "Other", "other").unwrap().thread_id;
    let ids: Vec<_> = (0..5).map(|i| store.hosted_send(&user, &channel, &thread, &format!("message {i}"), &format!("key-{i}")).unwrap().id).collect();
    let foreign = store.hosted_send(&user, &channel, &other, "foreign", "foreign").unwrap().id;
    let scope = ConversationRef::thread(&channel, &thread);
    let page = |before, after| store.hosted_thread_page(&user, &scope, before, after, 2).unwrap().into_iter().map(|m| m.message.id).collect::<Vec<_>>();
    assert_eq!(page(None, None), ids[3..5]);
    assert_eq!(page(Some(&ids[3]), None), ids[1..3]);
    assert_eq!(page(None, Some(&ids[1])), ids[2..4]);
    assert!(store.hosted_thread_page(&user, &scope, Some(&foreign), None, 2).is_err());
}
