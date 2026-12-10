//! Author identity comes from verified admission, never a mutable profile label.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use pharos_chat::{
    ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity, SqliteChatStore,
};

#[test]
fn member_profile_kind_cannot_mint_human_chain_authority() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy-profiles.sqlite3");
    let store = SqliteChatStore::open(&db).unwrap();
    let id = chat_fixture::create_scenario(&store, "legacy profiles").unwrap();
    chat_fixture::enroll_scenario(&store, "legacy profiles", "one", "One").unwrap();
    chat_fixture::enroll_scenario(&store, "legacy profiles", "two", "Two").unwrap();
    // A retained/mutable profile is not sender authority. Seed the historical
    // misleading label directly instead of exposing a production kind setter.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE channel_memberships SET kind='human' WHERE channel_id=?1 AND member_id='one'",
            [&id],
        )
        .unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, &id),
            "one",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("one-session").into(),
            },
        )
        .unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, &id),
            "two",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("two-session").into(),
            },
        )
        .unwrap();
    let token = store
        .issue_chat_member_token(&chat_fixture::channel_scope(&store, &id), "one")
        .unwrap();
    let scope = ConversationRef::channel(&id);
    let message = store
        .send_with_member_capability(
            &scope,
            &token,
            SendChatMessageRequest {
                text: "cannot impersonate human authority".into(),
                target_member_ids: vec!["two".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    assert!(
        store
            .chat_deliveries(&scope, Some(&message.id))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        message.receipt,
        pharos_chat::ChatReceiptState::DeliveryRejected
    );
    assert_eq!(
        store.list_messages(&scope, None, None).unwrap()[0].sender_id,
        "one"
    );
    // The actual owner still creates an explicit human-origin objective.
    let owner = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "owner objective".into(),
                target_member_ids: vec!["two".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    assert_eq!(
        store
            .chat_deliveries(&scope, Some(&owner.id))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn same_session_rebind_cannot_relabel_an_old_hook_with_the_new_epoch() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store
        .create_channel("hook epochs", &[], &["agent".into()], "c")
        .unwrap();
    let scope = ConversationRef::channel(c.channel_id);
    let target = pharos_chat::MemberSessionTarget {
        host_id: "local".into(),
        provider: "simulated".into(),
        session_id: "same-session".into(),
    };
    let old = store.bind_chat_member(&scope, "agent", &target).unwrap();
    let token = store.issue_chat_member_token(&scope, "agent").unwrap();
    store.remove_chat_binding(&scope, "agent").unwrap();
    let current = store.bind_chat_member(&scope, "agent", &target).unwrap();
    assert!(current.version > old.version);
    let old_context = pharos_chat::ChatHookContext {
        conversation: &scope,
        member: "agent",
        binding_version: old.version,
        token: None,
    };
    assert!(
        store
            .claim_chat_hook(old_context, &target.session_id, "old-epoch", 1, "idle")
            .is_err()
    );
    let revoked = pharos_chat::ChatHookContext {
        conversation: &scope,
        member: "agent",
        binding_version: current.version,
        token: Some(&token),
    };
    assert!(
        store
            .claim_chat_hook(revoked, &target.session_id, "old-cap", 1, "idle")
            .is_err()
    );
    assert!(
        store
            .latest_session_hook(&target.session_id)
            .unwrap()
            .is_none()
    );
    let fresh = pharos_chat::ChatHookContext {
        conversation: &scope,
        member: "agent",
        binding_version: current.version,
        token: None,
    };
    assert!(
        store
            .claim_chat_hook(fresh, &target.session_id, "current", 1, "idle")
            .unwrap()
            .0
    );
}

#[test]
fn implicit_owner_is_materialized_atomically_for_migrated_rosters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("owned.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store
        .create_channel("historical roster", &[], &[], "c")
        .unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute(
        "DELETE FROM channel_memberships WHERE channel_id=?1 AND member_id='human'",
        [&c.channel_id],
    )
    .unwrap();
    let owner = SenderIdentity {
        member_id: "human".into(),
        nick: "Human".into(),
    };
    let request = |targets| SendChatMessageRequest {
        text: "owner marker".into(),
        target_member_ids: targets,
        reply_to_message_id: None,
        idempotency_key: None,
    };
    // An unknown recipient is a per-target delivery outcome, not a rejection:
    // the message is stored and the target is recorded as named.
    assert!(
        store
            .send_message(&scope, &owner, request(vec!["missing".into()]))
            .is_ok()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM channel_memberships WHERE channel_id=?1 AND member_id='human'",
            [&c.channel_id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let message = store.send_message(&scope, &owner, request(vec![])).unwrap();
    assert_eq!(message.sender_id, "human");
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM channel_memberships WHERE channel_id=?1 AND member_id='human'",
            [&c.channel_id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
