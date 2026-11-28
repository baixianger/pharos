//! Real SQLite and router contracts with explicitly simulated Agent Sessions.
//! These checks do not claim autonomous real-provider or visual acceptance.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, EventBus, FakeSessionService, RealOptions, api_router, build_real_app_state,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    token: Option<&str>,
) -> (StatusCode, Value) {
    // Scenario labels are test convenience only. Resolve them in the fixture,
    // then call the canonical API with the returned immutable Channel ID.
    let mut path = path.to_owned();
    if let Some(tail) = path.strip_prefix("/api/v1/channels/") {
        let encoded = tail.split('/').next().unwrap().split('?').next().unwrap();
        let label = reqwest::Url::parse(&format!("http://fixture/?label={encoded}"))
            .unwrap()
            .query_pairs()
            .next()
            .unwrap()
            .1
            .into_owned();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let channels: Value = serde_json::from_slice(&bytes).unwrap();
        if let Some(c) = channels["channels"]
            .as_array()
            .and_then(|rows| rows.iter().find(|c| c["title"] == label))
        {
            let channel = c["channelId"].as_str().unwrap();
            path = path.replacen(
                &format!("/channels/{encoded}"),
                &format!("/channels/{channel}"),
                1,
            );
        }
    }
    let mut req = Request::builder().method(method).uri(&path);
    if let Some(token) = token {
        req = req.header("x-pharos-member-token", token);
    }
    let body = if method == "GET" {
        Body::empty()
    } else {
        req = req.header("content-type", "application/json");
        Body::from(body.to_string())
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn fixture(dir: &std::path::Path) -> (AppState, Router) {
    let mut state = build_real_app_state(RealOptions::new(dir)).unwrap();
    let events = EventBus::new(128);
    state.sessions = Arc::new(FakeSessionService::new(events.clone()));
    state.events = events;
    let app = api_router(state.clone());
    (state, app)
}

async fn session(app: &Router) -> String {
    let (status, session) = request(
        app,
        "POST",
        "/api/v1/sessions",
        json!({"provider":"codex","workspacePath":"/tmp"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    session["sessionId"].as_str().unwrap().into()
}

async fn thread(app: &Router, name: &str) {
    assert_eq!(
        request(
            app,
            "POST",
            "/api/v1/channels",
            json!({"title":name,"memberIds":[],"idempotencyKey":name}),
            None
        )
        .await
        .0,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn enrollment_binds_multiple_threads_and_preserves_credentials_on_put_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let sid = session(&app).await;
    let mut tokens = Vec::new();
    for name in ["alpha", "beta"] {
        thread(&app, name).await;
        let path = format!("/api/v1/channels/{name}/members/agent/join");
        let (status, joined) = request(
            &app,
            "POST",
            &path,
            json!({"nick":"Agent","sessionId":sid}),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(joined["deliveryStatus"], "bound");
        assert_eq!(joined["canReceiveDirectPush"], true);
        let token = joined["memberToken"].as_str().unwrap().to_owned();
        let version = joined["binding"]["version"].clone();
        assert_eq!(
            request(&app, "POST", &path, json!({}), None).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            request(
                &app,
                "PUT",
                &format!("/api/v1/channels/{name}/bindings/agent"),
                json!({"sessionId":sid}),
                None
            )
            .await
            .0,
            StatusCode::OK
        );
        let store = state.chat_store.as_ref().unwrap();
        assert_eq!(
            serde_json::json!(
                store
                    .chat_bindings(&chat_fixture::channel_scope(store, name))
                    .unwrap()[0]
                    .version
            ),
            version
        );
        assert!(
            store
                .verify_chat_token(&chat_fixture::channel_scope(store, name), "agent", &token)
                .unwrap()
        );
        let uuid = store
            .chat_bindings(&chat_fixture::channel_scope(store, name))
            .unwrap()[0]
            .conversation
            .channel_id()
            .to_owned();
        let (_, by_id) = request(
            &app,
            "GET",
            &format!("/api/v1/channels/{uuid}/bindings/agent"),
            Value::Null,
            None,
        )
        .await;
        assert_eq!(by_id["sessionId"], sid);
        tokens.push(token);
    }
    assert_eq!(
        state
            .chat_store
            .as_ref()
            .unwrap()
            .chat_bindings_for_member("agent")
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/beta/members/agent/messages",
            Value::Null,
            Some(&tokens[0])
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/alpha/members/bad/join",
            json!({"sessionId":"missing"}),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (_, members) = request(
        &app,
        "GET",
        "/api/v1/channels/alpha/members",
        Value::Null,
        None,
    )
    .await;
    assert!(
        !members["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["memberId"] == "bad")
    );
    // Reopening reads precisely the same SQLite bindings as the worker.
    let reopened = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    assert_eq!(
        reopened
            .chat_store
            .as_ref()
            .unwrap()
            .chat_bindings_for_member("agent")
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn simultaneous_join_has_one_winner_and_unbound_join_is_honest() {
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = fixture(dir.path());
    thread(&app, "join").await;
    let (a, b) = tokio::join!(
        request(
            &app,
            "POST",
            "/api/v1/channels/join/members/a/join",
            json!({}),
            None
        ),
        request(
            &app,
            "POST",
            "/api/v1/channels/join/members/a/join",
            json!({}),
            None
        )
    );
    assert_eq!(
        [a.0, b.0].iter().filter(|s| **s == StatusCode::OK).count(),
        1
    );
    let winner = if a.0 == StatusCode::OK { a.1 } else { b.1 };
    assert_eq!(winner["canReceiveDirectPush"], false);
    assert_eq!(winner["deliveryStatus"], "pending_binding");
    let token = winner["memberToken"].as_str().unwrap();
    assert_eq!(
        request(
            &app,
            "DELETE",
            "/api/v1/channels/join/bindings/a",
            Value::Null,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/join/members/a/messages",
            Value::Null,
            Some(token)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/join/members/human/join",
            json!({}),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn ordered_hook_identity_duplicates_and_stale_events_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let sid = session(&app).await;
    let path = format!("/api/v1/sessions/{sid}/hooks");
    let (_, current) = request(
        &app,
        "GET",
        &format!("/api/v1/sessions/{sid}"),
        Value::Null,
        None,
    )
    .await;
    let body = json!({"event":"Stop","eventId":"e2","sequence":2,"provider":current["agentType"]});
    let (status, result) = request(&app, "POST", &path, body.clone(), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["status"], "idle");
    assert_eq!(result["hookReceipt"]["applicationState"], "applied");
    assert_eq!(
        request(&app, "POST", &path, body, None).await.1["duplicate"],
        true
    );
    for body in [
        json!({"event":"working","eventId":"e1","sequence":1}),
        json!({"event":"SessionEnd","eventId":"e2","sequence":2}),
        json!({"event":"Stop"}),
        json!({"event":"working","provider":"wrong"}),
        json!({"event":"working","nativeId":"wrong"}),
    ] {
        assert_eq!(
            request(&app, "POST", &path, body, None).await.0,
            StatusCode::CONFLICT
        );
    }
    let (_, end) = request(
        &app,
        "POST",
        &path,
        json!({"event":"SessionEnd","eventId":"e3","sequence":3}),
        None,
    )
    .await;
    assert_eq!(end["status"], "stopped");
    assert_eq!(
        request(
            &app,
            "POST",
            &path,
            json!({"event":"Stop","eventId":"e2","sequence":2,"provider":current["agentType"]}),
            None
        )
        .await
        .1["duplicate"],
        true
    );
    assert!(
        state
            .chat_store
            .as_ref()
            .unwrap()
            .has_ordered_session_hooks(&sid)
            .unwrap()
    );
}

#[tokio::test]
async fn member_hooks_are_scoped_to_the_bound_identity_and_documented_in_openapi() {
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = fixture(dir.path());
    let sid = session(&app).await;
    thread(&app, "hooks").await;
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/hooks/members/agent/join",
        json!({"sessionId":sid}),
        None,
    )
    .await;
    let token = joined["memberToken"].as_str().unwrap();
    let version = joined["binding"]["version"].as_i64().unwrap();
    let path = "/api/v1/channels/hooks/members/agent/hooks";
    assert!(request(&app, "GET", path, Value::Null, Some(token)).await.1["lastReceipt"].is_null());
    assert_eq!(
        request(
            &app,
            "POST",
            path,
            json!({"bindingVersion":version,"event":"Stop","eventId":"stop-1","sequence":1}),
            Some(token)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        request(
            &app,
            "POST",
            path,
            json!({"bindingVersion":version+1,"event":"SessionEnd","eventId":"end-2","sequence":2}),
            Some(token)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        request(
            &app,
            "POST",
            path,
            json!({"bindingVersion":version,"event":"Stop"}),
            Some(token)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &app,
            "POST",
            path,
            json!({"bindingVersion":version,"event":"Stop","eventId":"stop-1","sequence":1}),
            Some("forged")
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, spec) = request(&app, "GET", "/openapi.json", Value::Null, None).await;
    for suffix in ["wake", "leave", "hooks"] {
        assert!(
            spec["paths"][format!("/api/v1/channels/{{channelId}}/members/{{memberId}}/{suffix}")]
                ["post"]
                .is_object()
        );
    }
    let (_, cursor) = request(&app, "GET", path, Value::Null, Some(token)).await;
    assert_eq!(cursor["lastReceipt"]["sequence"], 1);
    assert_eq!(cursor["lastReceipt"]["applicationState"], "applied");
}

#[tokio::test]
async fn rebind_waits_for_hook_application_across_thread_aliases() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let original = session(&app).await;
    let replacement = session(&app).await;
    thread(&app, "hook-race").await;
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/hook-race/members/agent/join",
        json!({"sessionId":original}),
        None,
    )
    .await;
    let store = state.chat_store.as_ref().unwrap();
    let room_id = chat_fixture::channel_scope(store, "hook-race")
        .channel_id()
        .to_owned();
    let token = joined["memberToken"].as_str().unwrap();
    let hook_lock = state.session_hook_locks.lock_for(&original);
    let hook_guard = hook_lock.lock().await;
    let hook_path = format!("/api/v1/channels/{room_id}/members/agent/hooks");
    let version = joined["binding"]["version"].clone();
    let mut hook = Box::pin(request(
        &app,
        "POST",
        &hook_path,
        json!({"bindingVersion":version,"event":"Stop","eventId":"before-rebind","sequence":1}),
        Some(token),
    ));
    // Poll the actual callback to its held Session hook lock. It has already
    // validated its binding, but has not applied the observation yet.
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut hook)
            .await
            .is_err()
    );
    let mut rebind = Box::pin(request(
        &app,
        "PUT",
        "/api/v1/channels/hook-race/bindings/agent",
        json!({"sessionId":replacement}),
        None,
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut rebind)
            .await
            .is_err()
    );
    assert_eq!(
        store
            .chat_bindings(&chat_fixture::channel_scope(store, "hook-race"))
            .unwrap()[0]
            .session_id,
        original
    );
    drop(hook_guard);
    assert_eq!(hook.await.0, StatusCode::OK);
    assert_eq!(rebind.await.0, StatusCode::OK);
    assert_eq!(
        store
            .chat_bindings(&chat_fixture::channel_scope(store, "hook-race"))
            .unwrap()[0]
            .session_id,
        replacement
    );
    assert_eq!(
        store
            .latest_session_hook(&original)
            .unwrap()
            .unwrap()
            .event_id,
        "before-rebind"
    );
    assert!(store.latest_session_hook(&replacement).unwrap().is_none());
    assert!(
        !store
            .verify_chat_token(
                &chat_fixture::channel_scope(store, "hook-race"),
                "agent",
                token
            )
            .unwrap()
    );
}

#[tokio::test]
async fn hook_progresses_during_dispatch_and_rechecks_revoked_waiter() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let original = session(&app).await;
    let replacement = session(&app).await;
    thread(&app, "hook-dispatch").await;
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/hook-dispatch/members/agent/join",
        json!({"sessionId":original}),
        None,
    )
    .await;
    let token = joined["memberToken"].as_str().unwrap();
    let version = joined["binding"]["version"].clone();
    let dispatch = state.session_dispatch_lock(&original);
    let dispatch_guard = dispatch.lock().await;
    let mut rebind = Box::pin(request(
        &app,
        "PUT",
        "/api/v1/channels/hook-dispatch/bindings/agent",
        json!({"sessionId":replacement}),
        None,
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut rebind)
            .await
            .is_err()
    );
    let report =
        json!({"bindingVersion":version,"event":"Stop","eventId":"during-turn","sequence":1});
    let path = "/api/v1/channels/hook-dispatch/members/agent/hooks";
    assert_eq!(
        tokio::time::timeout(
            Duration::from_secs(2),
            request(&app, "POST", path, report, Some(token))
        )
        .await
        .unwrap()
        .0,
        StatusCode::OK
    );

    let channel_id =
        chat_fixture::channel_scope(state.chat_store.as_ref().unwrap(), "hook-dispatch")
            .channel_id()
            .to_owned();
    let identity =
        state.chat_member_lock(&pharos_api::ConversationRef::channel(channel_id), "agent");
    let identity_guard = identity.lock().await;
    let mut stale_hook = Box::pin(request(
        &app,
        "POST",
        path,
        json!({"bindingVersion":version,"event":"SessionEnd","eventId":"revoked-waiter","sequence":2}),
        Some(token),
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut stale_hook)
            .await
            .is_err()
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/hook-dispatch/members/agent/revoke",
            json!({}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    drop(identity_guard);
    assert_eq!(stale_hook.await.0, StatusCode::FORBIDDEN);
    let store = state.chat_store.as_ref().unwrap();
    assert_eq!(
        store
            .latest_session_hook(&original)
            .unwrap()
            .unwrap()
            .sequence,
        1
    );
    drop(dispatch_guard);
    assert_eq!(rebind.await.0, StatusCode::OK);
}

#[tokio::test]
async fn native_human_interaction_is_projected_only_to_its_originating_thread() {
    use pharos_chat::{DEFAULT_MAX_AUTO_HOPS, SenderIdentity, WakeDeliveryState};
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let runtime = pharos_http::runtime::AppRuntime::start(&state).unwrap();
    let sid = session(&app).await;
    for name in ["origin", "other"] {
        thread(&app, name).await;
        request(
            &app,
            "POST",
            &format!("/api/v1/channels/{name}/members/agent/join"),
            json!({"sessionId":sid}),
            None,
        )
        .await;
    }
    let store = state.chat_store.as_ref().unwrap();
    let outcome = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(store, "origin"),
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            pharos_api::SendChatMessageRequest {
                text: "work".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap();
    let claimed = store
        .claim_chat_wake(
            &chat_fixture::channel_scope(store, "origin"),
            &outcome.message.id,
            "agent",
            None,
        )
        .unwrap()
        .unwrap();
    assert_eq!(claimed.state, WakeDeliveryState::InFlight);
    let approval = pharos_api::ApprovalRequest {
        approval_id: "native-approval".into(),
        session_id: sid.clone(),
        native: Default::default(),
        kind: pharos_api::ApprovalKind::ToolPermission {
            tool_name: "test tool".into(),
            params: json!({}),
            explanation: None,
        },
        available_choices: None,
    };
    state
        .approvals
        .apply_event(&pharos_api::ClientEvent::ApprovalRequired {
            approval: approval.clone(),
        })
        .await
        .unwrap();
    state
        .events
        .publish(pharos_api::ClientEvent::ApprovalRequired {
            approval: approval.clone(),
        });
    state
        .events
        .publish(pharos_api::ClientEvent::ApprovalRequired { approval });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if request(
                &app,
                "GET",
                "/api/v1/channels/origin/kanban",
                Value::Null,
                None,
            )
            .await
            .1["cards"]
                .as_array()
                .unwrap()
                .len()
                == 1
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    request(
        &app,
        "POST",
        "/api/v1/channels/other/messages",
        json!({"text":"waiting behind the same Session","targetMemberIds":["agent"]}),
        None,
    )
    .await;
    request(
        &app,
        "POST",
        "/api/v1/channels/other/members/agent/wake",
        json!({}),
        None,
    )
    .await;
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/other/kanban",
            Value::Null,
            None
        )
        .await
        .1["cards"],
        json!([])
    );
    let resolved = pharos_api::ClientEvent::ApprovalResolved {
        approval_id: "native-approval".into(),
        decision: pharos_api::ApprovalDecision::AllowedOnce,
    };
    state.approvals.apply_event(&resolved).await.unwrap();
    state.events.publish(resolved);
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if request(
                &app,
                "GET",
                "/api/v1/channels/origin/kanban",
                Value::Null,
                None,
            )
            .await
            .1["cards"][0]["status"]
                == "done"
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    runtime.shutdown().await;
}

#[tokio::test]
async fn automatic_limit_is_reported_and_retained_on_idempotent_reply() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    thread(&app, "loop-limit").await;
    let mut tokens = Vec::new();
    for member in ["a", "b"] {
        let sid = session(&app).await;
        request(
            &app,
            "POST",
            &format!("/api/v1/sessions/{sid}/hooks"),
            json!({"event":"needs_human"}),
            None,
        )
        .await;
        let (_, joined) = request(
            &app,
            "POST",
            &format!("/api/v1/channels/loop-limit/members/{member}/join"),
            json!({"sessionId":sid}),
            None,
        )
        .await;
        tokens.push(joined["memberToken"].as_str().unwrap().to_string());
    }
    request(
        &app,
        "PUT",
        "/api/v1/channels/loop-limit/superagent",
        json!({"mode":"builtin","memberId":"a"}),
        None,
    )
    .await;
    let (_, root) = request(
        &app,
        "POST",
        "/api/v1/channels/loop-limit/superagent/dispatch",
        json!({"objective":"one automatic follow-up","maxAutomaticDeliveries":1}),
        None,
    )
    .await;
    let store = state.chat_store.as_ref().unwrap();
    let accept = |message: &str, member: &str| {
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(store, "loop-limit"),
                message,
                member,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(
            store
                .complete_chat_wake(
                    &chat_fixture::channel_scope(store, "loop-limit"),
                    message,
                    member,
                    claimed.retry_token.as_deref().unwrap(),
                    pharos_chat::WakeDeliveryState::Stored,
                    Some("explicitly simulated provider acceptance")
                )
                .unwrap()
        );
    };
    accept(root["messageId"].as_str().unwrap(), "a");
    let reply_path = "/api/v1/channels/loop-limit/reply";
    let (_,first)=request(&app,"POST",reply_path,json!({"asMember":"a","text":"one hop","messageId":root["messageId"],"targetMemberIds":["b"]}),Some(&tokens[0])).await;
    accept(first["id"].as_str().unwrap(), "b");
    let stopped_body = json!({"asMember":"b","text":"stop this hop","messageId":first["id"],"targetMemberIds":["a"],"idempotencyKey":"stopped-hop"});
    let (status, stopped) = request(
        &app,
        "POST",
        reply_path,
        stopped_body.clone(),
        Some(&tokens[1]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, admission) = request(
        &app,
        "GET",
        &format!(
            "/api/v1/channels/loop-limit/messages/{}/admission",
            stopped["id"].as_str().unwrap()
        ),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(admission["admission"], "stopped");
    assert!(
        admission["reason"]
            .as_str()
            .unwrap()
            .starts_with("auto_hop_limit_reached")
    );
    assert_eq!(admission["chain"]["originMessageId"], root["messageId"]);
    assert_eq!(admission["queuedTargets"], json!([]));
    request(
        &app,
        "POST",
        "/api/v1/channels/loop-limit/messages",
        json!({"text":"independent new human chain","targetMemberIds":["a"]}),
        None,
    )
    .await;
    let (_, retry) = request(&app, "POST", reply_path, stopped_body, Some(&tokens[1])).await;
    assert_eq!(retry["id"], stopped["id"]);
    let (_, retry_admission) = request(
        &app,
        "GET",
        &format!(
            "/api/v1/channels/loop-limit/messages/{}/admission",
            retry["id"].as_str().unwrap()
        ),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(retry_admission, admission);
    let admission_path = format!(
        "/api/v1/channels/loop-limit/messages/{}/admission",
        stopped["id"].as_str().unwrap()
    );
    let (_, reopened_app) = fixture(dir.path());
    let (status, persisted) =
        request(&reopened_app, "GET", &admission_path, Value::Null, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(persisted, admission);
    assert_eq!(
        request(
            &reopened_app,
            "GET",
            &admission_path,
            Value::Null,
            Some(&tokens[1])
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &reopened_app,
            "GET",
            "/api/v1/channels/loop-limit/messages/not-a-message/admission",
            Value::Null,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let store = state.chat_store.as_ref().unwrap();
    let rows = store
        .chat_deliveries(&chat_fixture::channel_scope(store, "loop-limit"), None)
        .unwrap();
    assert_eq!(rows.len(), 3); // original human, first automatic, new human
    assert!(
        !rows
            .iter()
            .any(|d| Some(d.message_id.as_str()) == stopped["id"].as_str())
    );
    assert!(
        store
            .chat_message(
                &chat_fixture::channel_scope(store, "loop-limit"),
                stopped["id"].as_str().unwrap()
            )
            .is_ok()
    );
}

#[tokio::test]
async fn message_reply_reference_cannot_import_another_threads_preview() {
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = fixture(dir.path());
    for name in ["reference-source", "reference-destination"] {
        thread(&app, name).await;
    }
    let (_, source) = request(
        &app,
        "POST",
        "/api/v1/channels/reference-source/messages",
        json!({"text":"SOURCE_ONLY_CONTEXT","targetMemberIds":["human"]}),
        None,
    )
    .await;
    let path = "/api/v1/channels/reference-destination/messages";
    let (status, body) = request(
        &app,
        "POST",
        path,
        json!({"text":"destination","targetMemberIds":["human"],"replyToMessageId":source["id"]}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.to_string().contains("SOURCE_ONLY_CONTEXT"));
    assert_eq!(
        request(&app, "GET", path, Value::Null, None).await.1["messages"],
        json!([])
    );
    let (_, local) = request(
        &app,
        "POST",
        path,
        json!({"text":"local original","targetMemberIds":["human"]}),
        None,
    )
    .await;
    let (status, valid) = request(
        &app,
        "POST",
        path,
        json!({"text":"local reply","targetMemberIds":["human"],"replyToMessageId":local["id"]}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(valid["replyTo"]["preview"], "local original");
}

#[tokio::test]
async fn reply_idempotency_rejects_changed_parent_and_recipients() {
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = fixture(dir.path());
    thread(&app, "reply-identity").await;
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/reply-identity/members/agent/join",
        json!({}),
        None,
    )
    .await;
    request(
        &app,
        "POST",
        "/api/v1/channels/reply-identity/members/other/join",
        json!({}),
        None,
    )
    .await;
    let token = joined["memberToken"].as_str().unwrap();
    let messages = "/api/v1/channels/reply-identity/messages";
    let (_, first) = request(
        &app,
        "POST",
        messages,
        json!({"text":"first","targetMemberIds":["human"]}),
        None,
    )
    .await;
    let (_, second) = request(
        &app,
        "POST",
        messages,
        json!({"text":"second","targetMemberIds":["human"]}),
        None,
    )
    .await;
    let path = "/api/v1/channels/reply-identity/reply";
    let reply = json!({"asMember":"agent","text":"same text","messageId":first["id"],"targetMemberIds":["human"],"idempotencyKey":"stable-reply"});
    let (status, original) = request(&app, "POST", path, reply.clone(), Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    let mut changed = reply.clone();
    changed["messageId"] = second["id"].clone();
    assert_eq!(
        request(&app, "POST", path, changed, Some(token)).await.0,
        StatusCode::CONFLICT
    );
    let mut changed = reply.clone();
    changed["targetMemberIds"] = json!(["other"]);
    assert_eq!(
        request(&app, "POST", path, changed, Some(token)).await.0,
        StatusCode::CONFLICT
    );
    // Target ordering/duplicates and insignificant surrounding whitespace are
    // equivalent, and a later unrelated message must not break an exact retry.
    request(
        &app,
        "POST",
        messages,
        json!({"text":"later","targetMemberIds":["human"]}),
        None,
    )
    .await;
    let mut equivalent = reply;
    equivalent["targetMemberIds"] = json!(["human", " human "]);
    equivalent["text"] = json!(" same text ");
    let (status, repeated) = request(&app, "POST", path, equivalent, Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(original["id"], repeated["id"]);
    assert_eq!(
        request(&app, "GET", messages, Value::Null, None).await.1["messages"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let (_, spec) = request(&app, "GET", "/openapi.json", Value::Null, None).await;
    assert!(
        spec["paths"]["/api/v1/channels/{channelId}/reply"]["post"]["responses"]["409"].is_object()
    );
}

#[tokio::test]
async fn join_prompt_uses_published_address_and_rejects_credential_urls() {
    let dir = tempfile::tempdir().unwrap();
    let (_, app) = fixture(dir.path());
    std::fs::write(
        dir.path().join("public-base-url"),
        "http://127.0.0.1:24680\n",
    )
    .unwrap();
    thread(&app, "invite & review").await;
    let path = "/api/v1/channels/invite%20%26%20review/join-prompt?memberId=outside";
    let (status, invitation) = request(&app, "GET", path, Value::Null, None).await;
    assert_eq!(status, StatusCode::OK);
    let channel_id = invitation["conversation"]["channelId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(invitation["prompt"].as_str().unwrap().contains(&format!(
        "http://127.0.0.1:24680/api/v1/channels/{channel_id}/members/outside/join"
    )));
    assert_eq!(invitation["requiresAdminEnrollment"], true);
    let override_path = format!("{path}&baseUrl=https%3A%2F%2Fpharos.example%2Fprefix%2F");
    let (status, invitation) = request(&app, "GET", &override_path, Value::Null, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(invitation["prompt"].as_str().unwrap().contains(&format!(
        "https://pharos.example/prefix/api/v1/channels/{channel_id}/members/outside/join"
    )));
    for base in [
        "https://user:placeholder-secret@pharos.example",
        "file:///tmp",
        "https://pharos.example?token=placeholder-secret",
        "https://pharos.example/#fragment",
    ] {
        let query: String =
            reqwest::Url::parse_with_params("http://localhost", &[("baseUrl", base)])
                .unwrap()
                .query()
                .unwrap()
                .into();
        let (status, body) =
            request(&app, "GET", &format!("{path}&{query}"), Value::Null, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!body.to_string().contains("placeholder-secret"));
    }
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/invite%20%26%20review/join-prompt?memberId=human",
            Value::Null,
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn superagent_session_change_requires_reconciling_previous_uncertain_work() {
    use pharos_chat::{DEFAULT_MAX_AUTO_HOPS, SenderIdentity, WakeDeliveryState};
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let original = session(&app).await;
    let replacement = session(&app).await;
    thread(&app, "coordinator-switch").await;
    request(
        &app,
        "POST",
        "/api/v1/channels/coordinator-switch/members/manager/join",
        json!({"sessionId":original}),
        None,
    )
    .await;
    let config_path = "/api/v1/channels/coordinator-switch/superagent";
    assert_eq!(
        request(
            &app,
            "PUT",
            config_path,
            json!({"mode":"builtin","memberId":"manager"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let store = state.chat_store.as_ref().unwrap();
    let sent = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(store, "coordinator-switch"),
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            pharos_api::SendChatMessageRequest {
                text: "existing coordinator objective".into(),
                target_member_ids: vec!["manager".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap();
    let claimed = store
        .claim_chat_wake(
            &chat_fixture::channel_scope(store, "coordinator-switch"),
            &sent.message.id,
            "manager",
            None,
        )
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &chat_fixture::channel_scope(store, "coordinator-switch"),
            &sent.message.id,
            "manager",
            claimed.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("simulated post-send outcome unknown"),
        )
        .unwrap();
    // An unchanged identity remains idempotent even while its work is unknown.
    assert_eq!(
        request(
            &app,
            "PUT",
            config_path,
            json!({"mode":"builtin","memberId":"manager"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        request(
            &app,
            "PUT",
            "/api/v1/channels/coordinator-switch/bindings/manager",
            json!({"sessionId":replacement}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    // Same member name with another Session is still a coordinator switch.
    let (status, _) = request(
        &app,
        "PUT",
        config_path,
        json!({"mode":"builtin","memberId":"manager"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        store
            .get_chat_superagent_config(&chat_fixture::channel_scope(store, "coordinator-switch"))
            .unwrap()
            .session_id
            .as_deref(),
        Some(original.as_str())
    );
    assert_eq!(
        store
            .chat_deliveries(
                &chat_fixture::channel_scope(store, "coordinator-switch"),
                None
            )
            .unwrap()[0]
            .state,
        WakeDeliveryState::Uncertain
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/coordinator-switch/superagent/dispatch",
            json!({"objective":"do not duplicate old work"}),
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let reconcile_path = format!(
        "/api/v1/channels/coordinator-switch/deliveries/{}/manager/reconcile",
        sent.message.id
    );
    assert_eq!(
        request(
            &app,
            "POST",
            &reconcile_path,
            json!({"state":"consumed"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let (status, configured) = request(
        &app,
        "PUT",
        config_path,
        json!({"mode":"builtin","memberId":"manager"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(configured["sessionId"], replacement);
    assert_eq!(
        store
            .chat_deliveries(
                &chat_fixture::channel_scope(store, "coordinator-switch"),
                None
            )
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn superagent_is_a_bound_agent_and_dispatch_is_a_durable_message() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let sid = session(&app).await;
    thread(&app, "admin").await;
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/admin/superagent/dispatch",
            json!({"objective":"review"}),
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/admin/members/manager/join",
        json!({"sessionId":sid}),
        None,
    )
    .await;
    let token = joined["memberToken"].as_str().unwrap();
    let (status, cfg) = request(
        &app,
        "PUT",
        "/api/v1/channels/admin/superagent",
        json!({"mode":"builtin","memberId":"manager"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cfg["status"], "idle");
    assert_eq!(
        request(
            &app,
            "PUT",
            "/api/v1/channels/admin/superagent",
            json!({"mode":"none"}),
            Some(token)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    request(
        &app,
        "POST",
        &format!("/api/v1/sessions/{sid}/hooks"),
        json!({"event":"needs_human"}),
        None,
    )
    .await;
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/admin/superagent",
            Value::Null,
            None
        )
        .await
        .1["status"],
        "needs_human"
    );
    let (status, dispatch) = request(
        &app,
        "POST",
        "/api/v1/channels/admin/superagent/dispatch",
        json!({"objective":"Review this","tasks":["inspect","report"],"maxAutomaticDeliveries":2}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dispatch["memberId"], "manager");
    assert!(dispatch.get("summaryMessageId").is_none());
    let rows = state
        .chat_store
        .as_ref()
        .unwrap()
        .chat_deliveries(
            &chat_fixture::channel_scope(state.chat_store.as_ref().unwrap(), "admin"),
            None,
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, pharos_chat::WakeDeliveryState::Pending);
    assert_eq!(
        state
            .chat_store
            .as_ref()
            .unwrap()
            .get_auto_chain(rows[0].chain_id.as_deref().unwrap())
            .unwrap()
            .unwrap()
            .max_hops,
        2
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/admin/superagent/dispatch",
            json!({"objective":"legacy option","maxRounds":1}),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/admin/kanban",
            Value::Null,
            None
        )
        .await
        .1["cards"],
        json!([])
    );
}

#[tokio::test]
async fn leave_revokes_only_that_thread_and_retains_messages_and_monotonic_binding_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (state, app) = fixture(dir.path());
    let sid = session(&app).await;
    thread(&app, "leave").await;
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/leave/members/agent/join",
        json!({"sessionId":sid}),
        None,
    )
    .await;
    let token = joined["memberToken"].as_str().unwrap();
    let old = joined["binding"]["version"].as_i64().unwrap();
    request(
        &app,
        "POST",
        &format!("/api/v1/sessions/{sid}/hooks"),
        json!({"event":"working"}),
        None,
    )
    .await;
    request(
        &app,
        "POST",
        "/api/v1/channels/leave/messages",
        json!({"text":"saved","targetMemberIds":["agent"]}),
        None,
    )
    .await;
    assert_eq!(
        request(
            &app,
            "POST",
            "/api/v1/channels/leave/members/agent/leave",
            json!({}),
            Some(token)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/leave/members/agent/messages",
            Value::Null,
            Some(token)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            "GET",
            "/api/v1/channels/leave/messages",
            Value::Null,
            None
        )
        .await
        .1["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (_, joined) = request(
        &app,
        "POST",
        "/api/v1/channels/leave/members/agent/join",
        json!({"sessionId":sid}),
        None,
    )
    .await;
    assert!(joined["binding"]["version"].as_i64().unwrap() > old);
    let row = state
        .chat_store
        .as_ref()
        .unwrap()
        .chat_deliveries(
            &chat_fixture::channel_scope(state.chat_store.as_ref().unwrap(), "leave"),
            None,
        )
        .unwrap()
        .remove(0);
    assert_eq!(row.state, pharos_chat::WakeDeliveryState::Failed);
    assert_eq!(
        request(
            &app,
            "POST",
            &format!(
                "/api/v1/channels/leave/deliveries/{}/agent/reconcile",
                row.message_id
            ),
            json!({"state":"pending"}),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn ended_agent_recovers_same_native_id_and_uncertain_sends_require_reconciliation() {
    use pharos_codex_adapter::{
        AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
        StartedSession, StartedTurn, TurnOutcome, TurnStatus,
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;
    #[derive(Default)]
    struct Observed {
        resumed: Mutex<Vec<String>>,
        prompts: Mutex<Vec<String>>,
        fail_next: AtomicBool,
    }
    struct Adapter(Arc<Observed>);
    impl SessionAdapter for Adapter {
        fn kind(&self) -> pharos_protocol::AdapterKind {
            pharos_protocol::AdapterKind::Codex
        }
        fn manifest(&self) -> pharos_api::AdapterManifest {
            pharos_api::AdapterManifest {
                id: "test.threads".into(),
                kind: self.kind(),
                capabilities: vec!["session.resume".into()],
            }
        }
        fn supports_resume(&self) -> bool {
            true
        }
        fn start_session(
            &mut self,
            _: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "runtime-1".into(),
                vendor_thread_id: "original-native".into(),
            })
        }
        fn resume_session(
            &mut self,
            _: StartSessionRequest,
            native: &str,
        ) -> Result<StartedSession, AdapterError> {
            self.0.resumed.lock().unwrap().push(native.into());
            Ok(StartedSession {
                session_id: format!("runtime-{}", self.0.resumed.lock().unwrap().len() + 1),
                vendor_thread_id: native.into(),
            })
        }
        fn send_prompt(
            &mut self,
            sid: &str,
            text: &str,
            _: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            self.0.prompts.lock().unwrap().push(text.into());
            if self.0.fail_next.swap(false, Ordering::SeqCst) {
                return Err(AdapterError::new("post-send: not connected"));
            }
            Ok(StartedTurn {
                session_id: sid.into(),
                turn_id: format!("turn-{}", self.0.prompts.lock().unwrap().len()),
            })
        }
        fn wait_turn(
            &mut self,
            _: &str,
            turn: &str,
            _: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn.into(),
                status: TurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "SESSION_OUTPUT_MUST_NOT_AUTOPOST".into(),
                vendor_error: None,
                parts: vec![],
            })
        }
        fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(vec![])
        }
        fn interrupt(&mut self, sid: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: sid.into(),
                turn_id: None,
                turn_status: None,
            })
        }
        fn close(&mut self) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let events = EventBus::new(128);
    let observed = Arc::new(Observed::default());
    state.sessions = Arc::new(pharos_http::RealSessionService::with_live_adapter(
        Box::new(Adapter(observed.clone())),
        pharos_goals::open_goals_db(dir.path()).unwrap(),
        events.clone(),
        "codex",
    ));
    state.events = events;
    let app = api_router(state.clone());
    let sid = session(&app).await;
    for name in ["wake-a", "wake-b"] {
        thread(&app, name).await;
        assert_eq!(
            request(
                &app,
                "POST",
                &format!("/api/v1/channels/{name}/members/a/join"),
                json!({"sessionId":sid}),
                None
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    request(
        &app,
        "POST",
        &format!("/api/v1/sessions/{sid}/hooks"),
        json!({"event":"working"}),
        None,
    )
    .await;
    for name in ["wake-a", "wake-b"] {
        request(
            &app,
            "POST",
            &format!("/api/v1/channels/{name}/messages"),
            json!({"text":name,"targetMemberIds":["a"]}),
            None,
        )
        .await;
    }
    assert!(observed.prompts.lock().unwrap().is_empty());
    assert_eq!(
        request(
            &app,
            "POST",
            &format!("/api/v1/sessions/{sid}/hooks"),
            json!({"event":"SessionEnd"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if observed.prompts.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(*observed.resumed.lock().unwrap(), vec!["original-native"]);
    assert!(
        observed
            .prompts
            .lock()
            .unwrap()
            .iter()
            .all(|p| p.contains("pharos channel reply")
                && p.contains("from: Human")
                && p.contains("toMember: a"))
    );
    for name in ["wake-a", "wake-b"] {
        assert_eq!(
            request(
                &app,
                "GET",
                &format!("/api/v1/channels/{name}/messages"),
                Value::Null,
                None
            )
            .await
            .1["messages"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    observed.fail_next.store(true, Ordering::SeqCst);
    let (_, uncertain) = request(
        &app,
        "POST",
        "/api/v1/channels/wake-a/messages",
        json!({"text":"uncertain","targetMemberIds":["a"]}),
        None,
    )
    .await;
    let store = state.chat_store.as_ref().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if store
                .chat_deliveries(&chat_fixture::channel_scope(store, "wake-a"), None)
                .unwrap()
                .iter()
                .any(|d| {
                    d.message_id == uncertain["id"].as_str().unwrap()
                        && d.state == pharos_chat::WakeDeliveryState::Uncertain
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    request(
        &app,
        "POST",
        "/api/v1/channels/wake-b/messages",
        json!({"text":"after-uncertain","targetMemberIds":["a"]}),
        None,
    )
    .await;
    request(
        &app,
        "POST",
        "/api/v1/channels/wake-b/members/a/wake",
        json!({}),
        None,
    )
    .await;
    assert_eq!(observed.prompts.lock().unwrap().len(), 3);
    assert_eq!(
        request(
            &app,
            "POST",
            &format!(
                "/api/v1/channels/wake-a/deliveries/{}/a/reconcile",
                uncertain["id"].as_str().unwrap()
            ),
            json!({"state":"consumed"}),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if observed.prompts.lock().unwrap().len() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        observed
            .resumed
            .lock()
            .unwrap()
            .iter()
            .all(|id| id == "original-native")
    );
}
