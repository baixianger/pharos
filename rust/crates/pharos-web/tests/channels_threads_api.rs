//! Actual authenticated loopback HTTP over an owned SQLite fixture. No provider
//! adapter executes: capabilities are admitted through a simulated Session seam.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use pharos_chat::{
    ChatService, ConversationRef, MemberSessionTarget, SendChatMessageRequest, SenderIdentity,
    SqliteChatStore,
};
use pharos_http::{RealOptions, build_real_app_state};
use pharos_web::{AuthToken, serve_ephemeral_with_token};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;

const OWNER: &str = "non-secret-owned-test-owner";
struct Fixture {
    _root: tempfile::TempDir,
    state: pharos_http::AppState,
    store: Arc<SqliteChatStore>,
    url: String,
    server: tokio::task::JoinHandle<()>,
    main: ConversationRef,
    child: ConversationRef,
    other: String,
    origin: String,
    parent_token: String,
    child_token: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let channel = store
        .create_channel("Private fixture", &[], &["agent".into()], "parent")
        .unwrap();
    let other = store.create_channel("Other", &[], &[], "other").unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Subject", None, &[], "child")
        .unwrap();
    let main = ConversationRef::channel(&channel.channel_id);
    let child = ConversationRef::thread(&channel.channel_id, child.thread_id);
    for scope in [&main, &child] {
        store
            .bind_chat_member(
                scope,
                "agent",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulated".into(),
                    session_id: "same-test-session".into(),
                },
            )
            .unwrap();
    }
    let parent_token = store
        .issue_chat_member_token(&chat_fixture::channel_scope(&store, main.id()), "agent")
        .unwrap();
    let origin = store
        .send_message(
            &child,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "origin marker".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &origin.id, "agent", Some(1))
        .unwrap()
        .unwrap();
    let child_token = store.issue_chat_wake_token(&child, &claim, 600.0).unwrap();
    let (addr, server) = serve_ephemeral_with_token(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/static"),
        state.clone(),
        Some(AuthToken::new(OWNER).unwrap()),
    )
    .await
    .unwrap();
    Fixture {
        _root: root,
        state,
        store,
        url: format!("http://{addr}"),
        server,
        main,
        child,
        other: other.channel_id,
        origin: origin.id,
        parent_token,
        child_token,
    }
}
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap()
}

#[tokio::test]
async fn authenticated_child_read_and_reply_have_the_exact_scope() {
    let f = fixture().await;
    let c = client();
    let prefix = format!(
        "{}/api/v1/channels/{}/threads/{}",
        f.url,
        f.main.id(),
        f.child.id()
    );
    assert_eq!(
        c.get(format!("{prefix}/messages"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = c
        .get(format!("{prefix}/messages"))
        .header("x-pharos-member-token", &f.child_token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let read: Value = response.json().await.unwrap();
    assert_eq!(
        read["messages"][0]["conversation"],
        serde_json::to_value(&f.child).unwrap()
    );
    let response=c.post(format!("{prefix}/reply")).header("x-pharos-member-token",&f.child_token).json(&json!({"asMember":"agent","text":"verified reply marker","messageId":f.origin,"idempotencyKey":"reply-once"})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let message: Value = response.json().await.unwrap();
    assert_eq!(
        message["conversation"],
        serde_json::to_value(&f.child).unwrap()
    );
    assert_eq!(
        f.store.list_messages(&f.child, None, None).unwrap().len(),
        2
    );
    assert!(
        f.store
            .list_messages(&f.main, None, None)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn parent_token_does_not_implicitly_authorize_child() {
    let f = fixture().await;
    let c = client();
    let main = format!("{}/api/v1/channels/{}", f.url, f.main.id());
    assert_eq!(
        c.get(format!("{main}/messages"))
            .header("x-pharos-member-token", &f.parent_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        c.get(format!("{main}/threads/{}/messages", f.child.id()))
            .header("x-pharos-member-token", &f.parent_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn child_token_cannot_write_main_or_administer_parent() {
    let f = fixture().await;
    let c = client();
    let main = format!("{}/api/v1/channels/{}", f.url, f.main.id());
    assert!(
        c.post(format!("{main}/messages"))
            .header("x-pharos-member-token", &f.child_token)
            .json(&json!({"text":"must reject","targetMemberIds":[]}))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    assert!(
        c.patch(&main)
            .header("x-pharos-member-token", &f.child_token)
            .json(&json!({"title":"must reject"}))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    assert_eq!(
        f.store.get_channel(f.main.id()).unwrap().title,
        "Private fixture"
    );
    assert!(
        f.store
            .list_messages(&f.main, None, None)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn wrong_parent_and_revoked_parent_capabilities_fail() {
    let f = fixture().await;
    let c = client();
    let wrong = format!(
        "{}/api/v1/channels/{}/threads/{}/messages",
        f.url,
        f.other,
        f.child.id()
    );
    assert_eq!(
        c.get(wrong)
            .header("x-pharos-member-token", &f.child_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    f.store.leave_chat_member(&f.main, "agent").unwrap();
    let target = format!(
        "{}/api/v1/channels/{}/threads/{}/messages",
        f.url,
        f.main.id(),
        f.child.id()
    );
    assert_eq!(
        c.get(target)
            .header("x-pharos-member-token", &f.child_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn old_route_returns_upgrade_even_without_credentials() {
    let f = fixture().await;
    let c = client();
    let response = c
        .post(format!("{}/api/v1/threads", f.url))
        .json(&json!({"threadId":"old","text":"must not publish"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::GONE);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "legacyThreadsRouteRetired");
}

#[tokio::test]
async fn rebind_while_reply_body_is_awaited_rechecks_capability_inside_write() {
    use axum::{
        body::{Body, Bytes},
        http::Request,
    };
    use tower::ServiceExt;
    let f = fixture().await;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let started_body = started.clone();
    let release_body = release.clone();
    let payload=json!({"asMember":"agent","text":"late reply must reject","messageId":f.origin,"idempotencyKey":"late"}).to_string();
    let body = Body::from_stream(futures_util::stream::once(async move {
        started_body.notify_one();
        release_body.notified().await;
        Ok::<Bytes, std::convert::Infallible>(Bytes::from(payload))
    }));
    let app = pharos_web::app_router_with_token(
        f.state.clone(),
        &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/static"),
        Some(AuthToken::new(OWNER).unwrap()),
    );
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/channels/{}/threads/{}/reply",
            f.main.id(),
            f.child.id()
        ))
        .header("content-type", "application/json")
        .header("x-pharos-member-token", &f.child_token)
        .body(body)
        .unwrap();
    let response = tokio::spawn(async move { app.oneshot(request).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    f.store
        .bind_chat_member(
            &f.child,
            "agent",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "simulated".into(),
                session_id: "new-session".into(),
            },
        )
        .unwrap();
    release.notify_one();
    assert_eq!(response.await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(
        f.store.list_messages(&f.child, None, None).unwrap().len(),
        1
    );
}

#[tokio::test]
async fn parent_can_acquire_an_exact_read_grant_but_cannot_use_it_to_execute() {
    let f = fixture().await;
    let reader = f
        .store
        .enroll_chat_member(&f.main, "reader", "Reader", None)
        .unwrap();
    let c = client();
    let base = format!(
        "{}/api/v1/channels/{}/threads/{}",
        f.url,
        f.main.id(),
        f.child.id()
    );
    assert_eq!(
        c.get(&base)
            .header("x-pharos-member-token", &reader.token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = c
        .post(format!("{base}/read-capabilities"))
        .header("x-pharos-member-token", &reader.token)
        .json(&json!({"memberId":"reader"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let grant: Value = response.json().await.unwrap();
    let token = grant["memberToken"].as_str().unwrap();
    for suffix in ["", "/messages", "/members", "/context"] {
        let response = c
            .get(format!("{base}{suffix}"))
            .header("x-pharos-member-token", token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{suffix}");
        let value: Value = response.json().await.unwrap();
        if suffix == "/messages" {
            assert_eq!(value["messages"][0]["text"], "origin marker");
        }
    }
    for (method, suffix) in [
        (reqwest::Method::POST, "/messages"),
        (reqwest::Method::POST, "/reply"),
        (reqwest::Method::POST, "/read-capabilities"),
        (reqwest::Method::PATCH, ""),
        (reqwest::Method::PUT, "/bindings/reader"),
        (reqwest::Method::POST, "/members/reader/ack"),
        (reqwest::Method::POST, "/members/reader/wake"),
        (reqwest::Method::POST, "/members/reader/hooks"),
        (reqwest::Method::GET, "/members/reader/hooks"),
        (reqwest::Method::POST, "/members/reader/leave"),
    ] {
        assert_eq!(
            c.request(method, format!("{base}{suffix}"))
                .header("x-pharos-member-token", token)
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED,
            "{suffix}"
        );
    }
    assert!(
        !f.store
            .chat_members(&f.child)
            .unwrap()
            .iter()
            .any(|m| m["memberId"] == "reader")
    );
    assert_eq!(
        f.store.list_messages(&f.child, None, None).unwrap().len(),
        1
    );
    let foreign = format!(
        "{}/api/v1/channels/{}/threads/{}/read-capabilities",
        f.url,
        f.other,
        f.child.id()
    );
    assert_eq!(
        c.post(&foreign)
            .header("x-pharos-member-token", &reader.token)
            .json(&json!({"memberId":"reader"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    f.store
        .revoke_chat_member_tokens(&f.main, "reader")
        .unwrap();
    assert_eq!(
        c.get(&base)
            .header("x-pharos-member-token", token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}
