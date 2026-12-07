//! HTTP-level integration for the **real** S1/S2 wiring (no fake services).
//!
//! Exercises the frozen router over [`build_real_app_state`]: durable Thread
//! create/read/message/reply, persistence across a state rebuild from the same
//! data dir, and honest session responses when no vendor adapter is configured.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, EventBus, RealOptions, SessionAdapterChoice, api_router, build_real_app_state,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

fn app_for(data_dir: &std::path::Path) -> Router {
    let state = build_real_app_state(RealOptions::new(data_dir)).expect("real state");
    api_router(state)
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn send_json(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn real_threads_create_read_message_reply_and_persist() {
    let dir = TempDir::new().unwrap();
    let app = app_for(dir.path());

    // No fake seed data.
    let (status, threads) = get(&app, "/api/v1/channels").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(threads["channels"], json!([]));

    // Create a durable Thread through HTTP.
    let (status, thread) = send_json(
        &app,
        "POST",
        "/api/v1/channels",
        json!({"title":"http-thread-1","idempotencyKey":"create-http","memberIds":["grokbot"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let channel_id = thread["channelId"].as_str().unwrap().to_owned();
    assert_eq!(thread["title"], "http-thread-1");
    let members = thread["memberIds"].as_array().unwrap();
    assert!(members.iter().any(|m| m == "human"));
    assert!(members.iter().any(|m| m == "grokbot"));

    let (status, _) = get(&app, &format!("/api/v1/channels/{channel_id}")).await;
    assert_eq!(status, StatusCode::OK);

    // Send a directed message.
    let (status, message) = send_json(
        &app,
        "POST",
        &format!("/api/v1/channels/{channel_id}/messages"),
        json!({"text": "hello", "targetMemberIds": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(message["conversation"]["channelId"], channel_id);
    assert_eq!(message["senderId"], "human");
    assert_eq!(message["text"], "hello");
    let message_id = message["id"].as_str().unwrap().to_string();

    // Obtain a member capability token for grokbot; unauthenticated /reply without it is 403.
    let (tok_st, tok_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/channels/{channel_id}/members/grokbot/token"),
        json!({}),
    )
    .await;
    assert_eq!(tok_st, StatusCode::OK);
    let member_token = tok_body["memberToken"].as_str().unwrap().to_string();

    let reply_body = json!({
        "asMember": "grokbot",
        "text": "ack",
        "messageId": message_id,
        "idempotencyKey": "idem-1"
    });
    let (forbid_st, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/channels/{channel_id}/reply"),
        reply_body.clone(),
    )
    .await;
    assert_eq!(forbid_st, StatusCode::FORBIDDEN);

    let req1 = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/channels/{channel_id}/reply"))
        .header("content-type", "application/json")
        .header("x-pharos-member-token", &member_token)
        .body(Body::from(reply_body.to_string()))
        .unwrap();
    let res1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(res1.status(), StatusCode::OK);
    let bytes1 = res1.into_body().collect().await.unwrap().to_bytes();
    let reply: serde_json::Value = serde_json::from_slice(&bytes1).unwrap();
    assert_eq!(reply["replyTo"]["messageId"], message_id);
    let reply_id = reply["id"].as_str().unwrap().to_string();

    let req2 = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/channels/{channel_id}/reply"))
        .header("content-type", "application/json")
        .header("x-pharos-member-token", &member_token)
        .body(Body::from(reply_body.to_string()))
        .unwrap();
    let res2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    let bytes2 = res2.into_body().collect().await.unwrap().to_bytes();
    let again: serde_json::Value = serde_json::from_slice(&bytes2).unwrap();
    assert_eq!(again["id"], reply_id);

    let (status, messages) = get(&app, &format!("/api/v1/channels/{channel_id}/messages")).await;
    assert_eq!(status, StatusCode::OK);
    let messages = messages["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["replyTo"]["messageId"], message_id);

    // Missing Thread is a 404, and a send never creates one implicitly.
    let (status, error) = get(&app, "/api/v1/channels/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["error"]["code"], "conversationNotFound");

    // --- restart: rebuild state from the SAME data dir ---
    drop(app);
    let app = app_for(dir.path());
    let (status, threads) = get(&app, "/api/v1/channels").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        threads["channels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["channelId"] == channel_id),
        "thread must survive state rebuild: {threads}"
    );
    let (status, messages) = get(&app, &format!("/api/v1/channels/{channel_id}/messages")).await;
    assert_eq!(status, StatusCode::OK);
    let texts: Vec<&str> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, vec!["hello", "ack"]);
}

#[tokio::test]
async fn real_sessions_are_empty_and_live_actions_unavailable() {
    let dir = TempDir::new().unwrap();
    let app = app_for(dir.path());

    // Unconfigured real Session service: no fake-session-1.
    let (status, sessions) = get(&app, "/api/v1/sessions").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sessions, json!([]));

    let (status, error) = get(&app, "/api/v1/sessions/fake-session-1").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["error"]["code"], "sessionNotFound");

    let (status, error) = send_json(
        &app,
        "POST",
        "/api/v1/sessions/fake-session-1/messages",
        json!({"text": "hi"}),
    )
    .await;
    // The existing no-adapter contract is a confirmed pre-dispatch failure,
    // not an ambiguous upstream execution failure (error.rs, since 601434e7).
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{error}");
    assert_eq!(error["error"]["code"], "notDispatched");
    assert_eq!(error["error"]["message"], "Session adapter unavailable");
    let (status, sessions_after) = get(&app, "/api/v1/sessions").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sessions_after, json!([]), "a rejected send must not create a session");

    let (status, error) = send_json(
        &app,
        "POST",
        "/api/v1/sessions",
        json!({"workspacePath": "/tmp/pharos-ws"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(error["error"]["code"], "operationFailed");

    let (status, inventory) = get(&app, "/api/v1/inventory/sessions").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inventory["sessions"], json!([]));
    assert_eq!(inventory["status"]["supportedAgents"], json!([]));
}

#[tokio::test]
async fn real_inventory_and_projects_never_fabricate_data() {
    let dir = TempDir::new().unwrap();
    let state: AppState = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    // Unused state construction guard: events bus stays available for WS.
    let _ = EventBus::new(4);
    let app = api_router(state);
    let (status, projects) = get(&app, "/api/v1/projects").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(projects, json!([]));
}

#[test]
fn real_options_can_select_codex_adapter_without_connecting() {
    // Only exercises option plumbing; connecting a live adapter is opt-in at
    // runtime and intentionally not done in unit tests.
    let options = RealOptions::new("/tmp/pharos-daemon-test")
        .with_session_adapter(SessionAdapterChoice::parse("codex").unwrap());
    assert_eq!(options.session_adapter, SessionAdapterChoice::Codex);
}

#[tokio::test]
async fn thread_send_idempotency_http_retries_concurrent_and_conflict_checks() {
    let dir = TempDir::new().unwrap();
    let state: AppState = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let store = state.chat_store.as_ref().expect("chat_store").clone();
    chat_fixture::enroll_scenario(&store, "t-idem-http", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "t-idem-http", "m1", "M1").unwrap();
    chat_fixture::enroll_scenario(&store, "t-idem-http", "m2", "M2").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "t-idem-http"),
            "m1",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("dsh").into(),
                session_id: ("sess-m1").into(),
            },
        )
        .unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "t-idem-http"),
            "m2",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("codex").into(),
                session_id: ("sess-m2").into(),
            },
        )
        .unwrap();

    let channel_id = chat_fixture::channel_scope(&store, "t-idem-http")
        .channel_id()
        .to_owned();
    let app = api_router(state);

    // 1. Concurrent requests with the exact same idempotencyKey converge to 1 message & 1 delivery set.
    let req_body = json!({
        "text": "@M1 hello idempotent world",
        "targetMemberIds": ["m1"],
        "idempotencyKey": "idem-http-1"
    });
    let messages_path = format!("/api/v1/channels/{channel_id}/messages");
    let (r1, r2) = tokio::join!(
        send_json(&app, "POST", &messages_path, req_body.clone()),
        send_json(&app, "POST", &messages_path, req_body.clone()),
    );
    assert_eq!(r1.0, StatusCode::OK);
    assert_eq!(r2.0, StatusCode::OK);
    assert_eq!(r1.1["id"], r2.1["id"]);

    // 2. Retry after lost response returns identical message ID.
    let (r3_st, r3_body) = send_json(&app, "POST", &messages_path, req_body).await;
    assert_eq!(r3_st, StatusCode::OK);
    assert_eq!(r3_body["id"], r1.1["id"]);

    // Verify DB has exactly 1 message and 1 delivery row.
    let (_, msgs) = get(&app, &messages_path).await;
    assert_eq!(msgs["messages"].as_array().unwrap().len(), 1);
    let deliveries = store
        .chat_deliveries(&chat_fixture::channel_scope(&store, "t-idem-http"), None)
        .unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].member_id, "m1");

    // 3. Same key with different targetMemberIds -> 400 conflict.
    let (c1_st, _) = send_json(
        &app,
        "POST",
        &messages_path,
        json!({
            "text": "@M1 hello idempotent world",
            "targetMemberIds": ["m2"],
            "idempotencyKey": "idem-http-1"
        }),
    )
    .await;
    assert_eq!(c1_st, StatusCode::CONFLICT);

    // 4. Same key with different replyToMessageId -> 400 conflict.
    let (c2_st, _) = send_json(
        &app,
        "POST",
        &messages_path,
        json!({
            "text": "@M1 hello idempotent world",
            "targetMemberIds": ["m1"],
            "replyToMessageId": r1.1["id"],
            "idempotencyKey": "idem-http-1"
        }),
    )
    .await;
    assert_eq!(c2_st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn gate_c_session_serialization_cross_thread_uncertain_and_non_blocking_steer() {
    use pharos_codex_adapter::{
        AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
        StartedSession, StartedTurn, TurnOutcome, TurnStatus as AdapterTurnStatus,
    };
    use pharos_http::RealSessionService;
    use pharos_http::services::thread_delivery;
    use pharos_protocol::AdapterKind;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct SlowRecordingAdapter {
        in_flight: Arc<AtomicUsize>,
        max_overlap: Arc<AtomicUsize>,
        calls: Arc<Mutex<Vec<String>>>,
        steers: Arc<AtomicUsize>,
    }

    impl SessionAdapter for SlowRecordingAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Codex
        }
        fn manifest(&self) -> pharos_api::AdapterManifest {
            pharos_api::AdapterManifest {
                id: "fake.slow.serial".into(),
                kind: AdapterKind::Codex,
                capabilities: vec!["session.steer".into()],
            }
        }
        fn start_session(
            &mut self,
            _req: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "sess-serial-1".into(),
                vendor_thread_id: "native-serial-1".into(),
            })
        }
        fn send_prompt(
            &mut self,
            session_id: &str,
            text: &str,
            mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            if matches!(mode, PromptMode::Steer) {
                self.steers.fetch_add(1, Ordering::SeqCst);
                return Ok(StartedTurn {
                    session_id: session_id.into(),
                    turn_id: "steer-1".into(),
                });
            }
            let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_overlap.fetch_max(cur, Ordering::SeqCst);
            self.calls.lock().unwrap().push(text.to_owned());
            Ok(StartedTurn {
                session_id: session_id.into(),
                turn_id: format!("turn-{}", self.calls.lock().unwrap().len()),
            })
        }
        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.into(),
                turn_id: None,
                turn_status: Some(AdapterTurnStatus::Interrupted),
            })
        }
        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            std::thread::sleep(Duration::from_millis(120));
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok(TurnOutcome {
                turn_id: turn_id.into(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "ok".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }
        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }
        fn close(&mut self) {}
    }

    let dir = TempDir::new().unwrap();
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_overlap = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let steers = Arc::new(AtomicUsize::new(0));

    let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
    let events = EventBus::new(16);
    let session_svc = Arc::new(RealSessionService::with_live_adapter(
        Box::new(SlowRecordingAdapter {
            in_flight: in_flight.clone(),
            max_overlap: max_overlap.clone(),
            calls: calls.clone(),
            steers: steers.clone(),
        }),
        goals,
        events.clone(),
        "codex",
    ));
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    state.sessions = session_svc;
    state.events = events;
    let store = state.chat_store.as_ref().expect("chat_store").clone();

    let app = api_router(state.clone());
    let (st, sess) = send_json(
        &app,
        "POST",
        "/api/v1/sessions",
        json!({"workspacePath": dir.path().to_str().unwrap()}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sid = sess["sessionId"].as_str().unwrap().to_string();

    // Bind two different threads to the SAME session_id.
    chat_fixture::enroll_scenario(&store, "t1", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "t1", "m1", "M1").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "t1"),
            "m1",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("codex").into(),
                session_id: (&sid).into(),
            },
        )
        .unwrap();
    chat_fixture::enroll_scenario(&store, "t2", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "t2", "m1", "M1").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "t2"),
            "m1",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("codex").into(),
                session_id: (&sid).into(),
            },
        )
        .unwrap();

    let human = pharos_chat::SenderIdentity {
        member_id: "human".into(),
        nick: "Human".into(),
    };
    let d1 = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "t1"),
            &human,
            pharos_api::SendChatMessageRequest {
                text: "@M1 cross-thread-1".into(),
                target_member_ids: vec!["m1".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            pharos_chat::DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap();

    // Concurrent human session send + thread wake + steer (steer must NOT deadlock).
    let t0 = Instant::now();
    let app_c = app.clone();
    let sid_c = sid.clone();
    let human_fut = tokio::spawn(async move {
        send_json(
            &app_c,
            "POST",
            &format!("/api/v1/sessions/{sid_c}/messages"),
            json!({"text": "human-msg-1"}),
        )
        .await
    });
    let state_c = state.clone();
    let del1 = d1.deliveries[0].clone();
    let wake_fut =
        tokio::spawn(
            async move { thread_delivery::deliver_single_wake(&state_c, &del1, false).await },
        );
    tokio::time::sleep(Duration::from_millis(15)).await;
    let approval_t0 = Instant::now();
    let (steer_st, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{sid}/steer"),
        json!({"text": "steer-fast"}),
    )
    .await;
    let steer_elapsed = approval_t0.elapsed();
    assert_eq!(steer_st, StatusCode::OK);
    // Two serialized turns take ~240ms; steer must not wait behind the 2nd turn's submission gate.
    assert!(
        steer_elapsed < Duration::from_millis(180),
        "steer blocked behind serialized submission queue: {steer_elapsed:?}"
    );

    let (human_res, _wake_res) = tokio::join!(human_fut, wake_fut);
    assert_eq!(human_res.unwrap().0, StatusCode::OK);
    // The wake may have deferred while the human turn was Working. Its
    // event-driven replay runs independently of the original request.
    let deadline = Instant::now() + Duration::from_secs(3);
    while (calls.lock().unwrap().len() < 2 || in_flight.load(Ordering::SeqCst) != 0)
        && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(t0.elapsed() >= Duration::from_millis(120));
    assert_eq!(
        max_overlap.load(Ordering::SeqCst),
        1,
        "concurrent sends must serialize"
    );
    assert_eq!(calls.lock().unwrap().len(), 2);

    // The fake adapter returns before the delivery worker persists its result.
    // Wait for that transition before testing the next independent claim.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let first = store
            .chat_deliveries(&chat_fixture::channel_scope(&store, "t1"), None)
            .unwrap();
        if first.iter().any(|row| {
            row.message_id == d1.message.id && row.state == pharos_chat::WakeDeliveryState::Stored
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "first wake did not finish: {first:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Cross-thread uncertain check: mark d1 uncertain -> t2 delivery for same sid MUST block.
    let d2 = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "t2"),
            &human,
            pharos_api::SendChatMessageRequest {
                text: "@M1 cross-thread-2".into(),
                target_member_ids: vec!["m1".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            pharos_chat::DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap();
    // Claim & mark d2's sibling? Wait: mark a fresh t1 delivery uncertain, then verify t2 cannot claim.
    let d1_b = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "t1"),
            &human,
            pharos_api::SendChatMessageRequest {
                text: "@M1 cross-thread-uncertain".into(),
                target_member_ids: vec!["m1".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            pharos_chat::DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap();
    // FIFO check: d1_b (newer) cannot jump ahead of d2 (older pending) on the same session_id.
    assert!(
        store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t1"),
                &d1_b.message.id,
                "m1",
                None
            )
            .unwrap()
            .is_none(),
        "newer pending in t1 must not jump ahead of older pending d2 in t2"
    );
    let c = store
        .claim_chat_wake(
            &chat_fixture::channel_scope(&store, "t2"),
            &d2.message.id,
            "m1",
            None,
        )
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &chat_fixture::channel_scope(&store, "t2"),
            &d2.message.id,
            "m1",
            c.retry_token.as_deref().unwrap(),
            pharos_chat::WakeDeliveryState::Uncertain,
            Some("mid_write_drop"),
        )
        .unwrap();
    assert!(
        store
            .claim_chat_wake(
                &chat_fixture::channel_scope(&store, "t1"),
                &d1_b.message.id,
                "m1",
                None
            )
            .unwrap()
            .is_none(),
        "uncertain in t2 must block t1 on same session_id"
    );
    assert!(
        store
            .reconcile_chat_wake(
                &chat_fixture::channel_scope(&store, "t2"),
                &d2.message.id,
                "m1",
                pharos_chat::WakeDeliveryState::Failed,
                Some("test reconciliation")
            )
            .unwrap()
    );

    // No UI drain request: the server must advance the Session queue after
    // the current turn finishes, even when the client does nothing else.
    let app_c = app.clone();
    let sid_c = sid.clone();
    let first_turn = tokio::spawn(async move {
        send_json(
            &app_c,
            "POST",
            &format!("/api/v1/sessions/{sid_c}/messages"),
            json!({"text": "automatic-queue-trigger"}),
        )
        .await
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while in_flight.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_ne!(in_flight.load(Ordering::SeqCst), 0, "turn did not start");
    let (queued_status, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{sid}/queue"),
        json!({"text": "automatic-queued-message"}),
    )
    .await;
    assert_eq!(queued_status, StatusCode::OK);
    assert_eq!(first_turn.await.unwrap().0, StatusCode::OK);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, queue) = get(&app, &format!("/api/v1/sessions/{sid}/queue")).await;
        let was_sent = calls
            .lock()
            .unwrap()
            .iter()
            .any(|text| text == "automatic-queued-message");
        if was_sent && queue["items"].as_array().is_some_and(Vec::is_empty) {
            break;
        }
        assert!(Instant::now() < deadline, "queue did not drain: {queue}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
