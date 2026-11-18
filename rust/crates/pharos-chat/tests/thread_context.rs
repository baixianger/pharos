//! Context reads are exact, snapshot-stable and have no execution side effects.
use pharos_api::chat::ThreadContextQuery;
use pharos_chat::{
    ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity, SqliteChatStore,
};

fn fixture() -> (SqliteChatStore, ConversationRef, Vec<String>) {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store.create_channel("context", &[], &[], "c").unwrap();
    let t = store
        .create_thread(&c.channel_id, "subject", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(c.channel_id, t.thread_id);
    let ids = (0..7)
        .map(|i| {
            store
                .send_message(
                    &scope,
                    &SenderIdentity {
                        member_id: "human".into(),
                        nick: "Human".into(),
                    },
                    SendChatMessageRequest {
                        text: format!("message-{i}"),
                        target_member_ids: vec![],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                )
                .unwrap()
                .id
        })
        .collect();
    (store, scope, ids)
}
#[test]
fn recent_offsets_and_inclusive_start_select_chronological_windows() {
    let (store, scope, ids) = fixture();
    let p = store
        .thread_context(
            &scope,
            ThreadContextQuery {
                limit: Some(2),
                offset: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        p.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec![ids[4].as_str(), ids[5].as_str()]
    );
    assert_eq!(p.total, 7);
    assert_eq!(p.next_offset, Some(3));
    assert!(p.has_more);
    assert_eq!(p.snapshot_message_id.as_deref(), Some(ids[6].as_str()));
    let p = store
        .thread_context(
            &scope,
            ThreadContextQuery {
                limit: Some(2),
                start: Some(ids[2].clone()),
                offset: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        p.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec![ids[3].as_str(), ids[4].as_str()]
    );
    assert_eq!(p.total, 5);
    assert!(p.oldest);
    assert!(store.chat_bindings(&scope).unwrap().is_empty());
    assert!(store.chat_deliveries(&scope, None).unwrap().is_empty());
}
#[test]
fn captured_snapshot_excludes_later_appends_and_full_pagination_has_no_gaps() {
    let (store, scope, ids) = fixture();
    let first = store
        .thread_context(
            &scope,
            ThreadContextQuery {
                limit: Some(3),
                oldest: true,
                ..Default::default()
            },
        )
        .unwrap();
    store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "late".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let mut got = first
        .messages
        .iter()
        .map(|m| m.id.clone())
        .collect::<Vec<_>>();
    let mut offset = first.next_offset;
    while let Some(n) = offset {
        let p = store
            .thread_context(
                &scope,
                ThreadContextQuery {
                    limit: Some(3),
                    oldest: true,
                    offset: n,
                    snapshot: first.snapshot_message_id.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(p.total, 7);
        got.extend(p.messages.into_iter().map(|m| m.id));
        offset = p.next_offset;
    }
    assert_eq!(got, ids);
}
#[test]
fn missing_or_foreign_anchor_and_parent_scope_are_rejected() {
    let (store, scope, ids) = fixture();
    let parent = ConversationRef::channel(scope.channel_id());
    assert!(
        store
            .thread_context(&parent, ThreadContextQuery::default())
            .is_err()
    );
    let c = store.create_channel("foreign", &[], &[], "f").unwrap();
    let t = store
        .create_thread(&c.channel_id, "empty", None, &[], "t")
        .unwrap();
    let other = ConversationRef::thread(c.channel_id, t.thread_id);
    let p = store
        .thread_context(&other, ThreadContextQuery::default())
        .unwrap();
    assert_eq!(p.total, 0);
    assert!(!p.has_more);
    assert!(p.messages.is_empty());
    assert!(p.snapshot_message_id.is_none());
    for anchor in [ids[0].clone(), "missing".into()] {
        assert!(
            store
                .thread_context(
                    &other,
                    ThreadContextQuery {
                        start: Some(anchor.clone()),
                        ..Default::default()
                    }
                )
                .is_err()
        );
        assert!(
            store
                .thread_context(
                    &other,
                    ThreadContextQuery {
                        snapshot: Some(anchor),
                        ..Default::default()
                    }
                )
                .is_err()
        );
    }
    assert!(
        store
            .thread_context(
                &scope,
                ThreadContextQuery {
                    limit: Some(0),
                    ..Default::default()
                }
            )
            .is_err()
    );
}
