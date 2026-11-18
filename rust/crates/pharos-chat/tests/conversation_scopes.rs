use pharos_chat::{
    ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity, SqliteChatStore,
};
use serde_json::json;

fn human() -> SenderIdentity {
    SenderIdentity {
        member_id: "human".into(),
        nick: "Human".into(),
    }
}
fn send(text: &str, key: &str) -> SendChatMessageRequest {
    SendChatMessageRequest {
        text: text.into(),
        target_member_ids: vec![],
        reply_to_message_id: None,
        idempotency_key: Some(key.into()),
    }
}
fn setup() -> (SqliteChatStore, ConversationRef, ConversationRef) {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let channel = store
        .create_channel("Development", &[], &[], "channel-create")
        .unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Login", None, &[], "child-create")
        .unwrap();
    (
        store,
        ConversationRef::channel(channel.channel_id.clone()),
        ConversationRef::thread(channel.channel_id, child.thread_id),
    )
}

#[test]
fn channel_and_child_have_disjoint_streams() {
    let (store, main, child) = setup();
    let first = store
        .send_message(&main, &human(), send("main marker", "main"))
        .unwrap();
    let second = store
        .send_message(&child, &human(), send("child marker", "child"))
        .unwrap();
    assert_eq!(store.list_messages(&main, None, None).unwrap(), vec![first]);
    assert_eq!(
        store.list_messages(&child, None, None).unwrap(),
        vec![second]
    );
    assert_eq!(
        serde_json::to_value(&child).unwrap(),
        json!({"kind":"thread","channelId":main.channel_id(),"threadId":child.id()})
    );
    assert!(
        store
            .list_messages(
                &ConversationRef::thread("wrong-parent", child.id()),
                None,
                None
            )
            .is_err()
    );
}

#[test]
fn root_message_stays_in_main_stream() {
    let (store, main, child) = setup();
    let root = store
        .send_message(&main, &human(), send("root", "root"))
        .unwrap();
    let rooted = store
        .create_thread(
            main.channel_id(),
            "Rooted",
            Some(&root.id),
            &[],
            "root-create",
        )
        .unwrap();
    assert!(
        store
            .list_messages(
                &ConversationRef::thread(main.channel_id(), &rooted.thread_id),
                None,
                None
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.list_messages(&main, None, None).unwrap().len(), 1);
    let foreign = store
        .send_message(&child, &human(), send("foreign root", "foreign"))
        .unwrap();
    assert!(
        store
            .create_thread(
                main.channel_id(),
                "Invalid",
                Some(&foreign.id),
                &[],
                "bad-root"
            )
            .is_err()
    );
    assert_eq!(
        store
            .create_thread(
                main.channel_id(),
                "Rooted",
                Some(&root.id),
                &[],
                "root-create"
            )
            .unwrap(),
        rooted
    );
    assert!(
        store
            .create_thread(
                main.channel_id(),
                "Different",
                Some(&root.id),
                &[],
                "different-root"
            )
            .is_err()
    );
}

#[test]
fn same_key_in_different_conversations_is_independent() {
    let (store, main, child) = setup();
    let a = store
        .send_message(&main, &human(), send("main", "shared"))
        .unwrap();
    let b = store
        .send_message(&child, &human(), send("child", "shared"))
        .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(
        store
            .send_message(&child, &human(), send("child", "shared"))
            .unwrap(),
        b
    );
}

#[test]
fn same_key_different_payload_conflicts() {
    let (store, main, child) = setup();
    store
        .send_message(&main, &human(), send("original", "key"))
        .unwrap();
    assert!(
        store
            .send_message(&main, &human(), send("changed", "key"))
            .is_err()
    );
    let source = store
        .send_message(&child, &human(), send("child", "child-key"))
        .unwrap();
    let mut wrong = send("wrong reply", "bad");
    wrong.reply_to_message_id = Some(source.id);
    assert!(store.send_message(&main, &human(), wrong).is_err());
    assert_eq!(store.list_messages(&main, None, None).unwrap().len(), 1);
}

#[test]
fn title_change_keeps_id() {
    let (store, main, child) = setup();
    let changed = store
        .update_channel(main.channel_id(), Some("Renamed"), None)
        .unwrap();
    assert_eq!(changed.channel_id, main.id());
    let changed = store
        .update_thread(&child, Some("Renamed child"), None, None)
        .unwrap();
    assert_eq!(changed.thread_id, child.id());
    assert_eq!(store.get_thread(&child).unwrap().title, "Renamed child");
}

#[test]
fn archived_thread_requires_reopen() {
    let (store, _, child) = setup();
    store
        .update_thread(&child, None, None, Some("archived"))
        .unwrap();
    assert!(
        store
            .send_message(&child, &human(), send("blocked", "key"))
            .is_err()
    );
    assert!(store.list_messages(&child, None, None).unwrap().is_empty());
    store
        .update_thread(&child, None, None, Some("open"))
        .unwrap();
    assert!(
        store
            .send_message(&child, &human(), send("allowed", "key"))
            .is_ok()
    );
}

#[test]
fn project_links_do_not_grant_execution() {
    let (store, main, child) = setup();
    store
        .update_channel(main.id(), None, Some(&["project-a".into()]))
        .unwrap();
    store
        .update_thread(&child, None, Some(&["project-b".into()]), None)
        .unwrap();
    let sent = store
        .send_message(&child, &human(), send("transcript only", "key"))
        .unwrap();
    assert!(sent.target_member_ids.is_empty());
    let invalid = SenderIdentity {
        member_id: "project-b".into(),
        nick: "Intruder".into(),
    };
    assert!(
        store
            .send_message(&child, &invalid, send("unauthorized", "bad"))
            .is_err()
    );
}

#[test]
fn store_open_order_is_equivalent() {
    let root = tempfile::tempdir().unwrap();
    let mut snapshots = vec![];
    for chat_first in [true, false] {
        let data = root.path().join(if chat_first {
            "chat-first"
        } else {
            "replica-first"
        });
        std::fs::create_dir_all(data.join("mesh")).unwrap();
        let path = data.join("mesh/replica.sqlite3");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(pharos_store_schema::PHASE0_DDL).unwrap();
        db.execute_batch("INSERT INTO schema_migrations VALUES (1,'legacy','before'); INSERT INTO rooms VALUES ('stable-uuid','Old channel',1.0,0); INSERT INTO messages VALUES ('legacy-id','stable-uuid','human','Human','retained',2.0,NULL,'[]','[]');").unwrap();
        db.execute_batch("INSERT INTO rooms VALUES ('room-uuid','Supplement',0.0,0);INSERT INTO messages VALUES ('m1','room-uuid','human','Human','main marker',2.5,NULL,'[\"agent\"]','[]');INSERT INTO messages VALUES ('m2','room-uuid','agent','Builder','reply marker',2.5,'m1','[]','[]');").unwrap();
        db.execute_batch(include_str!(
            "../../pharos-store-schema/tests/fixtures/legacy_chat_supplement.sql"
        ))
        .unwrap();
        drop(db);
        if chat_first {
            drop(SqliteChatStore::open(&path).unwrap());
            drop(pharos_replica::ReplicaStore::open(&data).unwrap());
        } else {
            drop(pharos_replica::ReplicaStore::open(&data).unwrap());
            drop(SqliteChatStore::open(&path).unwrap());
        }
        drop(SqliteChatStore::open(&path).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        snapshots.push(db.query_row("SELECT c.id||'|'||c.title||'|'||m.id||'|'||m.text FROM channels c JOIN chat_messages m ON m.channel_id=c.id WHERE m.id='legacy-id' AND m.thread_id IS NULL",[],|r|r.get::<_,String>(0)).unwrap());
        assert_eq!(db.query_row("SELECT state||'|'||session_id||'|'||binding_version FROM chat_wake_deliveries WHERE message_id='m1'",[],|r|r.get::<_,String>(0)).unwrap(),"uncertain|native-session|7");
        assert_eq!(
            db.query_row(
                "SELECT revocation_reason FROM chat_member_tokens WHERE revoked_at IS NOT NULL",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "schema_v3_conversation_scope_migration"
        );
        assert_eq!(db.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('rooms','messages','thread_wake_deliveries')",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    assert_eq!(
        snapshots,
        vec!["stable-uuid|Old channel|legacy-id|retained"; 2]
    );
}

#[test]
fn reply_once_without_key_is_stable_and_scope_exact() {
    let (store, main, child) = setup();
    let root = store
        .send_message(&child, &human(), send("source", "source"))
        .unwrap();
    let request = pharos_chat::ReplyChatMessageRequest {
        as_member: "human".into(),
        text: "reply".into(),
        message_id: Some(root.id),
        target_member_ids: vec![],
        idempotency_key: None,
    };
    let a = store.reply_once(&child, request.clone()).unwrap();
    let b = store.reply_once(&child, request.clone()).unwrap();
    assert_eq!(a.id, b.id);
    assert!(store.reply_once(&main, request).is_err());
    assert_eq!(store.list_messages(&child, None, None).unwrap().len(), 2);
}

#[test]
fn send_key_cannot_alias_reply_once_history() {
    let (store, _, child) = setup();
    let root = store
        .send_message(&child, &human(), send("source", "source"))
        .unwrap();
    let mut normal = send("reply", "reply:chosen");
    normal.reply_to_message_id = Some(root.id.clone());
    let normal = store.send_message(&child, &human(), normal).unwrap();
    let reply = store
        .reply_once(
            &child,
            pharos_chat::ReplyChatMessageRequest {
                as_member: "human".into(),
                text: "reply".into(),
                message_id: Some(root.id),
                target_member_ids: vec![],
                idempotency_key: Some("chosen".into()),
            },
        )
        .unwrap();
    assert_ne!(normal.id, reply.id);
}

#[test]
fn stored_scope_and_receipt_rows_match_the_destination() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("scopes.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let channel = store
        .create_channel("Main", &[], &[], "main-create")
        .unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Child", None, &[], "child-create")
        .unwrap();
    let main = ConversationRef::channel(&channel.channel_id);
    let child = ConversationRef::thread(&channel.channel_id, &child.thread_id);
    let a = store
        .send_message(&main, &human(), send("main marker", "same"))
        .unwrap();
    let b = store
        .send_message(&child, &human(), send("child marker", "same"))
        .unwrap();
    drop(store);
    let db = rusqlite::Connection::open(&path).unwrap();
    let rows: Vec<(String, Option<String>, String)> = db
        .prepare("SELECT channel_id,thread_id,text FROM chat_messages ORDER BY rowid")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            (main.id().into(), None, "main marker".into()),
            (
                main.id().into(),
                Some(child.id().into()),
                "child marker".into()
            )
        ]
    );
    let receipts: Vec<String> = db
        .prepare("SELECT response_json FROM chat_send_idempotency ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&receipts[0]).unwrap(),
        serde_json::to_value(a).unwrap()
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&receipts[1]).unwrap(),
        serde_json::to_value(b).unwrap()
    );
    drop(db);
    if let Some(evidence) = std::env::var_os("PHAROS_CHAT_SCOPE_FIXTURE_PATH") {
        std::fs::copy(path, evidence).unwrap();
    }
}
