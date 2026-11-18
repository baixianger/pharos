//! Owned SQLite + actual Axum handlers; provider adapters are disabled.
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_http::{AppState, RealOptions, api_router, build_real_app_state};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    body: Value,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("x-pharos-member-token", token);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
fn setup() -> (tempfile::TempDir, AppState, Router) {
    let root = tempfile::tempdir().unwrap();
    let state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    let app = api_router(state.clone());
    (root, state, app)
}
async fn channel(app: &Router, title: &str, key: &str) -> String {
    let (status, value) = call(
        app,
        Method::POST,
        "/api/v1/channels",
        json!({"title":title,"projectIds":[],"memberIds":[],"idempotencyKey":key}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{value}");
    value["channelId"].as_str().unwrap().to_owned()
}
async fn child(app: &Router, parent: &str, title: &str, key: &str) -> String {
    let (status, value) = call(
        app,
        Method::POST,
        &format!("/api/v1/channels/{parent}/threads"),
        json!({"title":title,"projectIds":[],"idempotencyKey":key}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{value}");
    value["threadId"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn state_constructor_uses_the_supplied_chat_store() {
    use pharos_chat::{ChatService, SqliteChatStore};
    use pharos_http::{EventBus, FakeSessionService};
    use std::sync::Arc;
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let saved = store
        .create_channel("Explicit store", &[], &[], "explicit-store")
        .unwrap();
    let events = EventBus::new(16);
    let state = AppState::new(
        store.clone(),
        Arc::new(FakeSessionService::new(events.clone())),
        events,
    );
    let (status, body) = call(
        &api_router(state),
        Method::GET,
        "/api/v1/channels",
        Value::Null,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["channels"][0]["channelId"], saved.channel_id);
}

#[tokio::test]
async fn main_and_children_have_separate_json_rows_and_events() {
    let (root, state, app) = setup();
    let mut events = state.events.subscribe();
    let parent = channel(&app, "Mutable title", "create").await;
    let a = child(&app, &parent, "A", "a").await;
    let b = child(&app, &parent, "B", "b").await;
    for (suffix, marker, scope) in [
        (
            String::new(),
            "MAIN_MARKER",
            json!({"kind":"channel","channelId":parent}),
        ),
        (
            format!("/threads/{a}"),
            "CHILD_A_MARKER",
            json!({"kind":"thread","channelId":parent,"threadId":a}),
        ),
        (
            format!("/threads/{b}"),
            "CHILD_B_MARKER",
            json!({"kind":"thread","channelId":parent,"threadId":b}),
        ),
    ] {
        let prefix = format!("/api/v1/channels/{parent}{suffix}");
        let (status, message) = call(
            &app,
            Method::POST,
            &format!("{prefix}/messages"),
            json!({"text":marker,"targetMemberIds":[],"idempotencyKey":"same-key"}),
            None,
        )
        .await;
        assert!(status.is_success(), "{message}");
        assert_eq!(message["conversation"], scope);
        assert!(message["timestamp"].as_str().unwrap().contains('T'));
        let (_, read) = call(
            &app,
            Method::GET,
            &format!("{prefix}/messages"),
            Value::Null,
            None,
        )
        .await;
        assert_eq!(read["messages"].as_array().unwrap().len(), 1);
        assert_eq!(read["messages"][0]["text"], marker);
    }
    let (status, renamed) = call(
        &app,
        Method::PATCH,
        &format!("/api/v1/channels/{parent}"),
        json!({"title":"New title"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renamed["channelId"], parent);
    let mut seen = vec![];
    while let Ok(Ok(event)) =
        tokio::time::timeout(std::time::Duration::from_millis(20), events.recv()).await
    {
        let event = serde_json::to_value(event).unwrap();
        if event["eventType"] == "chatMessageReceived" {
            seen.push(event["chatMessage"]["conversation"].clone());
        }
    }
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[1]["threadId"], a);
    assert_eq!(seen[2]["threadId"], b);
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM chat_messages WHERE channel_id=?1 AND thread_id IS NULL",
            [&parent],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    for id in [&a, &b] {
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM chat_messages WHERE channel_id=?1 AND thread_id=?2",
                rusqlite::params![parent, id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}

#[tokio::test]
async fn legacy_root_threads_is_410_and_never_writes() {
    let (root, _, app) = setup();
    for path in ["/api/v1/threads", "/api/v1/threads/old/messages"] {
        for method in [Method::GET, Method::POST] {
            let (status, error) = call(
                &app,
                method.clone(),
                path,
                json!({"text":"must not publish","threadId":"old"}),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::GONE, "{error}");
        }
    }
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM chat_messages", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn wrong_parent_foreign_reply_and_foreign_root_are_rejected() {
    let (_root, _state, app) = setup();
    let parent = channel(&app, "Parent", "p").await;
    let other = channel(&app, "Other", "o").await;
    let thread = child(&app, &parent, "Child", "c").await;
    let (status, _) = call(
        &app,
        Method::GET,
        &format!("/api/v1/channels/{other}/threads/{thread}"),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, message) = call(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{other}/messages"),
        json!({"text":"foreign","targetMemberIds":[]}),
        None,
    )
    .await;
    for path in [
        format!("/api/v1/channels/{parent}/messages"),
        format!("/api/v1/channels/{parent}/threads/{thread}/messages"),
    ] {
        let (status, _) = call(
            &app,
            Method::POST,
            &path,
            json!({"text":"must reject","replyToMessageId":message["id"],"targetMemberIds":[]}),
            None,
        )
        .await;
        assert!(!status.is_success());
    }
    let (status,_)=call(&app,Method::POST,&format!("/api/v1/channels/{parent}/threads"),json!({"title":"Bad root","rootMessageId":message["id"],"projectIds":[],"idempotencyKey":"bad-root"}),None).await;
    assert!(!status.is_success());
}

#[tokio::test]
async fn archived_child_requires_explicit_reopen() {
    let (_root, _state, app) = setup();
    let parent = channel(&app, "Parent", "p").await;
    let thread = child(&app, &parent, "Child", "c").await;
    let prefix = format!("/api/v1/channels/{parent}/threads/{thread}");
    assert_eq!(
        call(
            &app,
            Method::PATCH,
            &prefix,
            json!({"status":"archived"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            Method::POST,
            &format!("{prefix}/messages"),
            json!({"text":"blocked","targetMemberIds":[]}),
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, Method::PATCH, &prefix, json!({"status":"open"}), None)
            .await
            .0,
        StatusCode::OK
    );
    assert!(
        call(
            &app,
            Method::POST,
            &format!("{prefix}/messages"),
            json!({"text":"allowed","targetMemberIds":[]}),
            None
        )
        .await
        .0
        .is_success()
    );
}

#[tokio::test]
async fn invalid_assignment_patch_is_atomic() {
    let (_root, _state, app) = setup();
    let parent = channel(&app, "Parent", "p").await;
    let thread = child(&app, &parent, "Original title", "c").await;
    let prefix = format!("/api/v1/channels/{parent}/threads/{thread}");
    let (status, _) = call(
        &app,
        Method::PATCH,
        &prefix,
        json!({"title":"must roll back","defaultAssigneeMemberId":"missing"}),
        None,
    )
    .await;
    assert!(status.is_client_error());
    let (_, read) = call(&app, Method::GET, &prefix, Value::Null, None).await;
    assert_eq!(read["title"], "Original title");
}

#[tokio::test]
async fn scoped_binding_assignment_and_leave_use_the_same_session_service() {
    let root = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    state.sessions =
        std::sync::Arc::new(pharos_http::FakeSessionService::new(state.events.clone()));
    let session = state.sessions.list_sessions().await.unwrap()[0]
        .session_id
        .clone();
    let app = api_router(state.clone());
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/channels",
        json!({"title":"Scoped","memberIds":["agent"],"projectIds":[],"idempotencyKey":"scoped"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let parent = created["channelId"].as_str().unwrap();
    let thread = child(&app, parent, "Child", "child").await;
    let main = format!("/api/v1/channels/{parent}");
    let child = format!("{main}/threads/{thread}");
    for prefix in [&main, &child] {
        let (status, binding) = call(
            &app,
            Method::PUT,
            &format!("{prefix}/bindings/agent"),
            json!({"sessionId":session}),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(binding["sessionId"], session);
    }
    assert_eq!(
        call(
            &app,
            Method::PATCH,
            &child,
            json!({"defaultAssigneeMemberId":"agent"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, main_message) = call(
        &app,
        Method::POST,
        &format!("{main}/messages"),
        json!({"text":"transcript only","targetMemberIds":[]}),
        None,
    )
    .await;
    assert_eq!(main_message["targetMemberIds"], json!([]));
    let (_, child_message) = call(
        &app,
        Method::POST,
        &format!("{child}/messages"),
        json!({"text":"assigned","targetMemberIds":[]}),
        None,
    )
    .await;
    assert_eq!(child_message["targetMemberIds"], json!(["agent"]));
    assert_eq!(
        call(
            &app,
            Method::PATCH,
            &child,
            json!({"defaultAssigneeMemberId":null}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, cleared) = call(&app, Method::GET, &child, Value::Null, None).await;
    assert!(cleared["defaultAssigneeMemberId"].is_null());
    assert_eq!(
        call(
            &app,
            Method::POST,
            &format!("{child}/members/agent/leave"),
            json!({}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            Method::GET,
            &format!("{main}/bindings/agent"),
            Value::Null,
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM chat_member_bindings WHERE conversation_kind='thread' AND conversation_id=?1",[&thread],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[tokio::test]
async fn http_catch_up_pages_and_owner_read_cursors_do_not_cross_streams() {
    use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity};
    let (_root, state, app) = setup();
    let parent = channel(&app, "Paging", "p").await;
    let child = child(&app, &parent, "Child", "c").await;
    let main = ConversationRef::channel(&parent);
    let scope = ConversationRef::thread(&parent, &child);
    let store = state.chat_store.as_ref().unwrap();
    store
        .enroll_chat_member(&main, "agent", "Agent", None)
        .unwrap();
    store
        .bind_chat_member(
            &scope,
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "simulated".into(),
            },
        )
        .unwrap();
    let ids: Vec<_> = (0..452)
        .map(|n| {
            store
                .send_message(
                    &scope,
                    &SenderIdentity {
                        member_id: "agent".into(),
                        nick: "Agent".into(),
                    },
                    SendChatMessageRequest {
                        text: format!("message {n}"),
                        target_member_ids: vec![],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                )
                .unwrap()
                .id
        })
        .collect();
    let prefix = format!("/api/v1/channels/{parent}/threads/{child}");
    let (_, page) = call(
        &app,
        Method::GET,
        &format!("{prefix}/messages?limit=200&since={}", ids[0]),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(page["messages"][0]["id"], ids[1]);
    assert_eq!(page["messages"][199]["id"], ids[200]);
    let (_, summary) = call(&app, Method::GET, &prefix, Value::Null, None).await;
    assert_eq!(summary["unreadCount"], 452);
    let mut updates = state.events.subscribe();
    assert_eq!(
        call(
            &app,
            Method::POST,
            &format!("{prefix}/members/human/ack"),
            json!({"upToMessageId":ids[200]}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let event = tokio::time::timeout(std::time::Duration::from_secs(1), updates.recv())
        .await
        .unwrap()
        .unwrap();
    let event = serde_json::to_value(event).unwrap();
    assert_eq!(event["eventType"], "threadUpdated");
    assert_eq!(event["thread"]["threadId"], child);
    assert_eq!(event["thread"]["unreadCount"], 251);
    let (_, summary) = call(&app, Method::GET, &prefix, Value::Null, None).await;
    assert_eq!(summary["unreadCount"], 251);
    assert!(
        call(
            &app,
            Method::POST,
            &format!("/api/v1/channels/{parent}/members/human/ack"),
            json!({"upToMessageId":ids[200]}),
            None
        )
        .await
        .0
        .is_client_error()
    );
}

#[tokio::test]
async fn encoded_ids_are_decoded_once_and_titles_are_not_addresses() {
    let (root, _state, app) = setup();
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    let channel = "literal%2F / & 讨论";
    let thread = "child%2F / & 讨论";
    db.execute(
        "INSERT INTO channels VALUES(?1,'a display title',0,0)",
        [channel],
    )
    .unwrap();
    db.execute(
        "INSERT INTO channel_memberships VALUES('owner',?1,'human','Human','human',0)",
        [channel],
    )
    .unwrap();
    db.execute("INSERT INTO chat_threads(id,channel_id,title,status,created_at,updated_at) VALUES(?1,?2,'child display title','open',0,0)",rusqlite::params![thread,channel]).unwrap();
    let mut url = reqwest::Url::parse("http://localhost").unwrap();
    url.path_segments_mut().unwrap().extend([
        "api", "v1", "channels", channel, "threads", thread, "messages",
    ]);
    let (status, message) = call(
        &app,
        Method::POST,
        url.path(),
        json!({"text":"EXACT_ENCODED_MARKER"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        message["conversation"],
        json!({"kind":"thread","channelId":channel,"threadId":thread})
    );
    let (status, _) = call(
        &app,
        Method::GET,
        "/api/v1/channels/a%20display%20title/messages",
        Value::Null,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let double = url.path().replace("%252F", "%2F");
    assert_eq!(
        call(&app, Method::GET, &double, Value::Null, None).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn explicit_child_read_grant_reads_without_join_and_denies_every_mutation() {
    let (_root, state, app) = setup();
    let store = state.chat_store.as_ref().unwrap();
    use pharos_chat::{ChatService, ConversationRef};
    let c = store
        .create_channel(
            "public child",
            &[],
            &["reader".into(), "other".into()],
            "read-c",
        )
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "subject", None, &[], "read-t")
        .unwrap();
    let parent = ConversationRef::channel(&c.channel_id);
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let base = format!("/api/v1/channels/{}/threads/{}", c.channel_id, t.thread_id);
    let parent_token = store.issue_chat_member_token(&parent, "reader").unwrap();
    let (status, _) = call(&app, Method::GET, &base, Value::Null, Some(&parent_token)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, grant) = call(
        &app,
        Method::POST,
        &format!("{base}/read-capabilities"),
        json!({"memberId":"reader"}),
        Some(&parent_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(grant["permission"], "read");
    assert_eq!(grant["expiresInSeconds"], 3600);
    let token = grant["memberToken"].as_str().unwrap();
    for suffix in ["", "/messages", "/members"] {
        let (status, _) = call(
            &app,
            Method::GET,
            &format!("{base}{suffix}"),
            Value::Null,
            Some(token),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{suffix}");
    }
    for (method, suffix, body) in [
        (
            Method::POST,
            "/messages",
            json!({"text":"denied","targetMemberIds":[]}),
        ),
        (
            Method::POST,
            "/reply",
            json!({"text":"denied","asMember":"reader","idempotencyKey":"denied"}),
        ),
        (
            Method::PUT,
            "/bindings/reader",
            json!({"sessionId":"denied"}),
        ),
        (Method::POST, "/members/reader/wake", json!({})),
        (Method::POST, "/members/reader/ack", json!({})),
        (Method::POST, "/members/reader/hooks", json!({})),
        (Method::POST, "/members/reader/leave", json!({})),
        (
            Method::POST,
            "/read-capabilities",
            json!({"memberId":"reader"}),
        ),
        (
            Method::PATCH,
            "",
            json!({"defaultAssigneeMemberId":"reader"}),
        ),
    ] {
        let (status, _) = call(&app, method, &format!("{base}{suffix}"), body, Some(token)).await;
        assert!(status.is_client_error(), "{suffix}: {status}");
    }
    assert!(store.list_messages(&scope, None, None).unwrap().is_empty());
    assert!(store.chat_bindings(&scope).unwrap().is_empty());
    assert!(
        !store
            .chat_members(&scope)
            .unwrap()
            .iter()
            .any(|m| m["memberId"] == "reader")
    );
    let (status, _) = call(
        &app,
        Method::POST,
        &format!("{base}/read-capabilities"),
        json!({"memberId":"other"}),
        Some(&parent_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let foreign = store
        .create_channel("foreign", &[], &["reader".into()], "foreign-read")
        .unwrap();
    let wrong = format!(
        "/api/v1/channels/{}/threads/{}/read-capabilities",
        foreign.channel_id, t.thread_id
    );
    let (status, _) = call(
        &app,
        Method::POST,
        &wrong,
        json!({"memberId":"reader"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, owner_grant) = call(
        &app,
        Method::POST,
        &format!("{base}/read-capabilities"),
        json!({"memberId":"other"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(owner_grant["memberToken"].is_string());
    store.revoke_chat_member_tokens(&parent, "reader").unwrap();
    let (status, _) = call(&app, Method::GET, &base, Value::Null, Some(token)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn child_read_capability_openapi_matches_the_created_grant_and_authority() {
    let (_root, _state, app) = setup();
    let (status, spec) = call(&app, Method::GET, "/openapi.json", Value::Null, None).await;
    assert_eq!(status, StatusCode::OK);
    let operation =
        &spec["paths"]["/api/v1/channels/{channelId}/threads/{threadId}/read-capabilities"]["post"];
    assert!(operation["responses"]["201"].is_object());
    assert!(operation["responses"].get("200").is_none());
    assert_eq!(
        operation["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ChildReadCapabilityRequest"
    );
    assert_eq!(
        operation["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ChildReadCapability"
    );
    let properties = &spec["components"]["schemas"]["ChildReadCapability"]["properties"];
    assert_eq!(properties["permission"]["const"], "read");
    assert_eq!(properties["expiresInSeconds"]["const"], 3600);
}

#[tokio::test]
async fn context_windows_use_read_authority_and_a_stable_exact_child_snapshot() {
    use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity};
    let (_root, state, app) = setup();
    let store = state.chat_store.as_ref().unwrap();
    let c = store
        .create_channel("context", &[], &["reader".into()], "context-c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "child", None, &[], "context-t")
        .unwrap();
    let scope = ConversationRef::thread(&c.channel_id, &t.thread_id);
    let sender = SenderIdentity {
        member_id: "human".into(),
        nick: "Human".into(),
    };
    for text in ["one", "two", "three"] {
        store
            .send_message(
                &scope,
                &sender,
                SendChatMessageRequest {
                    text: text.into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
    }
    let token = store
        .issue_child_read_capability(&scope, "reader", None)
        .unwrap();
    let base = format!(
        "/api/v1/channels/{}/threads/{}/context",
        c.channel_id, t.thread_id
    );
    let (status, page) = call(
        &app,
        Method::GET,
        &format!("{base}?oldest=true&limit=2"),
        Value::Null,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 3);
    assert_eq!(page["messages"][0]["text"], "one");
    assert_eq!(page["nextOffset"], 2);
    store
        .send_message(
            &scope,
            &sender,
            SendChatMessageRequest {
                text: "late".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let (status, next) = call(
        &app,
        Method::GET,
        &format!(
            "{base}?oldest=true&limit=2&offset=2&snapshot={}",
            page["snapshotMessageId"].as_str().unwrap()
        ),
        Value::Null,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(next["total"], 3);
    assert_eq!(next["messages"].as_array().unwrap().len(), 1);
    assert_eq!(next["messages"][0]["text"], "three");
    assert_eq!(next["hasMore"], false);
    let parent_token = store
        .issue_chat_member_token(&ConversationRef::channel(&c.channel_id), "reader")
        .unwrap();
    assert_eq!(
        call(&app, Method::GET, &base, Value::Null, Some(&parent_token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let other = store
        .create_channel("other", &[], &[], "context-other")
        .unwrap();
    let wrong = format!(
        "/api/v1/channels/{}/threads/{}/context",
        other.channel_id, t.thread_id
    );
    assert_eq!(
        call(&app, Method::GET, &wrong, Value::Null, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(store.chat_bindings(&scope).unwrap().is_empty());
    assert!(store.chat_deliveries(&scope, None).unwrap().is_empty());
    store.revoke_chat_member_tokens(&scope, "reader").unwrap();
    assert_eq!(
        call(&app, Method::GET, &base, Value::Null, Some(&token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (_, spec) = call(&app, Method::GET, "/openapi.json", Value::Null, None).await;
    let operation =
        &spec["paths"]["/api/v1/channels/{channelId}/threads/{threadId}/context"]["get"];
    assert_eq!(
        operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ThreadContextPage"
    );
    for name in ["start", "offset", "limit", "oldest", "snapshot"] {
        assert!(
            operation["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == name)
        );
    }
}
