//! Explicit public-child reading never becomes participation or execution authority.
use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SqliteChatStore};

#[test]
fn child_read_grant_is_exact_nonparticipating_and_durably_revocable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("owned.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store
        .create_channel("public", &[], &["reader".into(), "other".into()], "c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let parent = ConversationRef::channel(&c.channel_id);
    let parent_token = store.issue_chat_member_token(&parent, "reader").unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &parent_token)
            .unwrap()
            .is_none()
    );
    let token = store
        .issue_child_read_capability(&scope, "reader", Some(&parent_token))
        .unwrap();
    assert_eq!(
        store
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .unwrap(),
        "reader"
    );
    assert!(
        store
            .authenticate_chat_token(&scope, &token)
            .unwrap()
            .is_none()
    );
    assert!(store.issue_chat_member_token(&scope, "reader").is_err());
    assert!(
        !store
            .chat_members(&scope)
            .unwrap()
            .iter()
            .any(|m| m["memberId"] == "reader")
    );
    assert!(store.chat_bindings(&scope).unwrap().is_empty());
    assert!(
        store
            .send_with_member_capability(
                &scope,
                &token,
                SendChatMessageRequest {
                    text: "no execution".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                }
            )
            .is_err()
    );
    assert!(
        store
            .ack_chat_messages(&scope, "reader", None, Some(&token))
            .is_err()
    );
    assert!(
        store
            .issue_child_read_capability(&scope, "other", Some(&parent_token))
            .is_err()
    );
    assert!(
        store
            .issue_child_read_capability(&scope, "reader", Some(&token))
            .is_err()
    );
    let foreign = store
        .create_channel("foreign", &[], &["reader".into()], "f")
        .unwrap();
    assert!(
        store
            .issue_child_read_capability(
                &ConversationRef::thread(&foreign.channel_id, &t.thread_id),
                "reader",
                None
            )
            .is_err()
    );
    assert!(
        store
            .authenticate_chat_read_token(&parent, &token)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .authenticate_chat_read_token(
                &ConversationRef::thread(&foreign.channel_id, &t.thread_id),
                &token
            )
            .unwrap()
            .is_none()
    );
    drop(store);
    let store = SqliteChatStore::open(&path).unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.revoke_chat_member_tokens(&scope, "reader").unwrap(),
        1
    );
    drop(store);
    let store = SqliteChatStore::open(&path).unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .is_none()
    );
    let next = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    store.revoke_chat_member_tokens(&parent, "reader").unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &next)
            .unwrap()
            .is_none()
    );
    let leave_token = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    store.leave_chat_member(&parent, "reader").unwrap();
    store
        .enroll_chat_member(&parent, "reader", "Reader", None)
        .unwrap();
    drop(store);
    let store = SqliteChatStore::open(&path).unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &leave_token)
            .unwrap()
            .is_none()
    );
    let expired = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE chat_child_read_capabilities SET expires_at=0", [])
        .unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &expired)
            .unwrap()
            .is_none()
    );
    assert!(store.list_messages(&scope, None, None).unwrap().is_empty());
}

#[test]
fn previous_v3_open_installs_read_capabilities_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("previous.sqlite3");
    drop(SqliteChatStore::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE IF EXISTS chat_child_read_capabilities;")
        .unwrap();
    drop(db);
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store
        .create_channel("old v3", &[], &["reader".into()], "c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(c.channel_id, t.thread_id);
    let token = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    drop(store);
    assert!(
        SqliteChatStore::open(&path)
            .unwrap()
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .is_some()
    );
}

#[test]
fn later_participation_and_binding_never_upgrade_a_read_grant() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store
        .create_channel("reader", &[], &["reader".into()], "c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let token = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    let target = pharos_chat::MemberSessionTarget {
        host_id: "local".into(),
        provider: "simulated".into(),
        session_id: "reader-session".into(),
    };
    let joined = store
        .enroll_chat_member(&scope, "reader", "Reader", Some(&target))
        .unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .authenticate_chat_token(&scope, &token)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .ack_chat_messages(&scope, "reader", None, Some(&token))
            .is_err()
    );
    let context = pharos_chat::ChatHookContext {
        conversation: &scope,
        member: "reader",
        binding_version: joined.binding.unwrap().version,
        token: Some(&token),
    };
    assert!(
        store
            .claim_chat_hook(context, &target.session_id, "forbidden", 1, "idle")
            .is_err()
    );
    assert!(
        store
            .latest_session_hook(&target.session_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .reply_with_member_capability(
                &scope,
                &token,
                pharos_chat::ReplyChatMessageRequest {
                    as_member: "reader".into(),
                    text: "denied".into(),
                    message_id: None,
                    idempotency_key: Some("denied".into()),
                    target_member_ids: vec![]
                }
            )
            .is_err()
    );
    store.leave_chat_member(&scope, "reader").unwrap();
    store
        .enroll_chat_member(&scope, "reader", "Reader", None)
        .unwrap();
    assert!(
        store
            .authenticate_chat_read_token(&scope, &token)
            .unwrap()
            .is_none()
    );
}
