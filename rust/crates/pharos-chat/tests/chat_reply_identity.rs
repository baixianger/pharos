use pharos_chat::{
    ChatService, ConversationRef, ReplyChatMessageRequest, SendChatMessageRequest, SenderIdentity,
    SqliteChatStore,
};
#[test]
fn canonical_reply_reuses_historical_reply_once_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.sqlite3");
    let store = SqliteChatStore::open(&path)
        .unwrap()
        .with_scope("owned-trust-group");
    let c = store
        .create_channel("stable replies", &[], &["agent".into()], "c")
        .unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    store
        .bind_chat_member(
            &scope,
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: "local".into(),
                provider: "simulated".into(),
                session_id: "session".into(),
            },
        )
        .unwrap();
    let original = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "original".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let legacy_id =
        pharos_chat::reply_once_id("owned-trust-group", &c.channel_id, "agent", &original.id);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO chat_messages (id,channel_id,author_member_id,author_nick,text,ts,reply_to_message_id,target_member_ids_json) VALUES (?1,?2,'agent','Agent','retained reply',1,?3,'[]')", rusqlite::params![legacy_id,c.channel_id,original.id]).unwrap();
    let request = ReplyChatMessageRequest {
        as_member: "agent".into(),
        text: "retained reply".into(),
        message_id: Some(original.id.clone()),
        target_member_ids: vec![],
        idempotency_key: None,
    };
    let result = store.reply_once(&scope, request.clone()).unwrap();
    assert_eq!(result.id, legacy_id);
    assert_eq!(
        result.id,
        pharos_chat::reply_once_id("owned-trust-group", &c.channel_id, "agent", &original.id)
    );
    assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 2);
    assert_eq!(
        store.reply_once(&scope, request.clone()).unwrap().id,
        result.id
    );
    let mut changed = request;
    changed.text = "must conflict".into();
    assert!(store.reply_once(&scope, changed).is_err());
    assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 2);
}
#[test]
fn newly_created_default_reply_has_the_same_stable_entity_hash() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store.create_channel("stable new", &[], &[], "c").unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    let original = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "original".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let reply = store
        .reply_once(
            &scope,
            ReplyChatMessageRequest {
                as_member: "human".into(),
                text: "new reply".into(),
                message_id: Some(original.id.clone()),
                target_member_ids: vec![],
                idempotency_key: None,
            },
        )
        .unwrap();
    assert_eq!(
        reply.id,
        pharos_chat::reply_once_id("local", &c.channel_id, "human", &original.id)
    );
}

#[test]
fn migrated_blank_actor_receipts_reconstruct_from_the_saved_message() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("receipts.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store
        .create_channel("Retained receipts", &[], &["agent".into()], "c")
        .unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute("INSERT INTO chat_messages(id,channel_id,author_member_id,author_nick,text,ts,target_member_ids_json) VALUES('old-send',?1,'human','Human','retained send',1,'[]')",[&c.channel_id]).unwrap();
    db.execute("INSERT INTO chat_send_idempotency(conversation_kind,channel_id,conversation_id,idempotency_key,sender_id,text_hash,message_id,created_at) VALUES('channel',?1,?1,'retained-send','','','old-send',1)",[&c.channel_id]).unwrap();
    let request = SendChatMessageRequest {
        text: "retained send".into(),
        target_member_ids: vec![],
        reply_to_message_id: None,
        idempotency_key: Some("retained-send".into()),
    };
    let sent = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            request.clone(),
        )
        .unwrap();
    assert_eq!(sent.id, "old-send");
    let mut wrong = request;
    wrong.text = "must reject".into();
    assert!(
        store
            .send_message(
                &scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into()
                },
                wrong
            )
            .is_err()
    );
    db.execute("INSERT INTO chat_messages(id,channel_id,author_member_id,author_nick,text,ts,reply_to_message_id,target_member_ids_json) VALUES('old-reply',?1,'agent','Agent','retained reply',2,'old-send','[]')",[&c.channel_id]).unwrap();
    db.execute("INSERT INTO chat_reply_idempotency(conversation_kind,channel_id,conversation_id,idempotency_key,as_member,text_hash,request_hash,message_id,created_at) VALUES('channel',?1,?1,'retained-reply','','','','old-reply',2)",[&c.channel_id]).unwrap();
    let reply = ReplyChatMessageRequest {
        as_member: "agent".into(),
        text: "retained reply".into(),
        message_id: Some("old-send".into()),
        target_member_ids: vec![],
        idempotency_key: Some("retained-reply".into()),
    };
    assert_eq!(
        store.reply_once(&scope, reply.clone()).unwrap().id,
        "old-reply"
    );
    let mut wrong = reply;
    wrong.target_member_ids = vec!["human".into()];
    assert!(store.reply_once(&scope, wrong).is_err());
    assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 2);
}

#[test]
fn owner_default_reply_retry_does_not_spend_again_or_follow_a_changed_assignment() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store
        .create_channel("Default reply", &[], &["a".into(), "b".into()], "c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "Child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(&c.channel_id, t.thread_id);
    for member in ["a", "b"] {
        store
            .bind_chat_member(
                &scope,
                member,
                &pharos_chat::MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulated".into(),
                    session_id: format!("session-{member}"),
                },
            )
            .unwrap();
    }
    let original = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "original".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    store.set_thread_assignee(&scope, Some("a")).unwrap();
    let request = ReplyChatMessageRequest {
        as_member: "human".into(),
        text: "reply work".into(),
        message_id: Some(original.id),
        target_member_ids: vec![],
        idempotency_key: None,
    };
    let first = store.reply_once(&scope, request.clone()).unwrap();
    assert_eq!(first.target_member_ids, vec!["a"]);
    store.set_thread_assignee(&scope, Some("b")).unwrap();
    let retry = store.reply_once(&scope, request).unwrap();
    assert_eq!(first.id, retry.id);
    assert_eq!(retry.target_member_ids, vec!["a"]);
    assert_eq!(
        store
            .chat_deliveries(&scope, Some(&first.id))
            .unwrap()
            .len(),
        1
    );
}
