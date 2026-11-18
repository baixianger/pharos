use pharos_chat::{
    ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity, SqliteChatStore,
};
fn send(store: &SqliteChatStore, scope: &ConversationRef, n: usize) -> String {
    store
        .send_message(
            scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: format!("marker {n}"),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap()
        .id
}
#[test]
fn catch_up_pages_are_gap_free_and_reject_foreign_cursors() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store.create_channel("paging", &[], &[], "c").unwrap();
    let main = ConversationRef::channel(&c.channel_id);
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "t")
        .unwrap();
    let child = ConversationRef::thread(&c.channel_id, t.thread_id);
    let ids: Vec<_> = (0..452).map(|n| send(&store, &main, n)).collect();
    let foreign = send(&store, &child, 0);
    let page1 = store
        .list_messages(&main, Some(200), Some(&ids[0]))
        .unwrap();
    assert_eq!(page1[0].id, ids[1]);
    assert_eq!(page1.last().unwrap().id, ids[200]);
    let page2 = store
        .list_messages(&main, Some(200), Some(&ids[200]))
        .unwrap();
    assert_eq!(page2[0].id, ids[201]);
    assert_eq!(page2.last().unwrap().id, ids[400]);
    let page3 = store
        .list_messages(&main, Some(200), Some(&ids[400]))
        .unwrap();
    assert_eq!(page3.len(), 51);
    assert!(
        store
            .list_messages(&main, Some(200), Some(&foreign))
            .is_err()
    );
    assert_eq!(
        store.list_messages(&main, Some(40), None).unwrap()[0].id,
        ids[412]
    );
}
#[test]
fn owner_read_markers_are_scoped_monotonic_and_persist_without_consuming_delivery() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("chat.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store
        .create_channel("unread", &[], &["agent".into()], "c")
        .unwrap();
    let main = ConversationRef::channel(&c.channel_id);
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "t")
        .unwrap();
    let child = ConversationRef::thread(&c.channel_id, &t.thread_id);
    // Agent transcript entries are unread for the owner; own messages never are.
    let sender = SenderIdentity {
        member_id: "agent".into(),
        nick: "Agent".into(),
    };
    let request = |text: &str| SendChatMessageRequest {
        text: text.into(),
        target_member_ids: vec![],
        reply_to_message_id: None,
        idempotency_key: None,
    };
    let m = store.send_message(&main, &sender, request("main")).unwrap();
    let a = store
        .send_message(&child, &sender, request("child 1"))
        .unwrap();
    let b = store
        .send_message(&child, &sender, request("child 2"))
        .unwrap();
    assert_eq!(store.get_channel(&c.channel_id).unwrap().unread_count, 1);
    assert_eq!(store.get_thread(&child).unwrap().unread_count, 2);
    store
        .ack_chat_messages(&child, "human", Some(&b.id), None)
        .unwrap();
    store
        .ack_chat_messages(&child, "human", Some(&a.id), None)
        .unwrap();
    assert_eq!(store.get_thread(&child).unwrap().unread_count, 0);
    assert_eq!(store.get_channel(&c.channel_id).unwrap().unread_count, 1);
    assert!(
        store
            .ack_chat_messages(&main, "human", Some(&b.id), None)
            .is_err()
    );
    drop(store);
    let store = SqliteChatStore::open(&path).unwrap();
    assert_eq!(store.get_thread(&child).unwrap().unread_count, 0);
    assert_eq!(store.get_channel(&c.channel_id).unwrap().unread_count, 1);
    store
        .bind_chat_member(
            &main,
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "session".into(),
            },
        )
        .unwrap();
    let queued = store
        .send_message(
            &main,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                target_member_ids: vec!["agent".into()],
                ..request("work")
            },
        )
        .unwrap();
    store.ack_chat_messages(&main, "human", None, None).unwrap();
    assert_eq!(
        store.chat_deliveries(&main, Some(&queued.id)).unwrap()[0].state,
        pharos_chat::WakeDeliveryState::Pending
    );
    assert_eq!(store.get_channel(&c.channel_id).unwrap().unread_count, 0);
    assert!(!m.id.is_empty());
}
