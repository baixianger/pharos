//! Reply capabilities must belong to the exact durable claim and binding.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use pharos_api::SendChatMessageRequest;
use pharos_chat::{
    ChatError, SenderIdentity, SqliteChatStore, WakeDeliveryRecord, WakeDeliveryState,
};

fn claim(store: &SqliteChatStore) -> WakeDeliveryRecord {
    chat_fixture::enroll_scenario(store, "room", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(store, "room", "agent", "Agent").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(store, "room"),
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("original-session").into(),
            },
        )
        .unwrap();
    let sent = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(store, "room"),
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "scoped wake".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            6,
        )
        .unwrap();
    store
        .claim_chat_wake(
            &chat_fixture::channel_scope(store, "room"),
            &sent.message.id,
            "agent",
            Some(1),
        )
        .unwrap()
        .unwrap()
}

#[test]
fn claimed_wake_cannot_mint_a_token_for_a_replacement_binding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("threads.sqlite");
    let store = SqliteChatStore::open(&path).unwrap();
    let delivery = claim(&store);
    let original_token = store.issue_wake_member_token(&delivery, 300.0).unwrap();
    assert!(
        store
            .verify_chat_token(
                &chat_fixture::channel_scope(&store, "room"),
                "agent",
                &original_token
            )
            .unwrap()
    );

    // A separate handle changes durable identity while an old claimant exists.
    let other = SqliteChatStore::open(&path).unwrap();
    other
        .bind_chat_member(
            &chat_fixture::channel_scope(&other, "room"),
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("replacement-session").into(),
            },
        )
        .unwrap();
    assert!(
        !store
            .verify_chat_token(
                &chat_fixture::channel_scope(&store, "room"),
                "agent",
                &original_token
            )
            .unwrap()
    );
    let conn = rusqlite::Connection::open(&path).unwrap();
    let before: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_member_tokens", [], |r| r.get(0))
        .unwrap();
    assert!(
        matches!(
            store.issue_wake_member_token(&delivery, 300.0),
            Err(ChatError::Conflict(_))
        ),
        "old in-flight work must not mint the replacement binding's capability"
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_member_tokens", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        count, before,
        "rejected stale mint must not persist a token"
    );
    let wake_tokens: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chat_member_tokens WHERE attempt_message_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        wake_tokens, 1,
        "only the original claim minted a wake token"
    );
    let row = store
        .chat_deliveries(&chat_fixture::channel_scope(&store, "room"), None)
        .unwrap()
        .remove(0);
    assert_eq!(row.state, WakeDeliveryState::InFlight);
    assert_eq!(row.session_id, "original-session");
}

#[test]
fn wake_capability_requires_the_current_attempt_and_in_flight_state() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let delivery = claim(&store);
    let mut invalid = Vec::new();
    let mut wrong = delivery.clone();
    wrong.retry_token = None;
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.retry_token = Some("wrong-attempt".into());
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.session_id = "another-session".into();
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.host_id = "another-host".into();
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.provider = "another-provider".into();
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.binding_version += 1;
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.message_id = "another-message".into();
    invalid.push(wrong);
    let mut wrong = delivery.clone();
    wrong.state = WakeDeliveryState::Pending;
    invalid.push(wrong);
    for snapshot in invalid {
        assert!(
            matches!(
                store.issue_wake_member_token(&snapshot, 300.0),
                Err(ChatError::Conflict(_))
            ),
            "a mismatching claim must not authorize reply capability issuance"
        );
    }
    let token = store.issue_wake_member_token(&delivery, 300.0).unwrap();
    assert!(
        store
            .verify_chat_token(
                &chat_fixture::channel_scope(&store, "room"),
                "agent",
                &token
            )
            .unwrap()
    );
    assert!(
        store
            .complete_chat_wake(
                &chat_fixture::channel_scope(&store, "room"),
                &delivery.message_id,
                "agent",
                delivery.retry_token.as_deref().unwrap(),
                WakeDeliveryState::Stored,
                None
            )
            .unwrap()
    );
    assert!(
        matches!(
            store.issue_wake_member_token(&delivery, 300.0),
            Err(ChatError::Conflict(_))
        ),
        "a completed attempt cannot mint another token"
    );
}
