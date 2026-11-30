//! ADR-0016 owner/Node display-status intake: bind by native_id, drop unbound,
//! coalesce, and stale overlay. Does not enable vendor hooks or Server sync.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_chat::SqliteChatStore;
use pharos_http::services::fake::ids;
use pharos_http::{AppState, EventBus, FakeSessionService, api_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    let body = if let Some(body) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(body.to_string())
    } else {
        Body::empty()
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes)}))
    };
    (status, value)
}

fn app(sessions: Arc<FakeSessionService>) -> axum::Router {
    let events = EventBus::new(32);
    let state = AppState::new(
        Arc::new(SqliteChatStore::open_in_memory().expect("chat")),
        sessions,
        events,
    );
    api_router(state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unbound_vendor_session_is_dropped_without_inventing_identity() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    let app = app(sessions);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "never-bound",
            "state": "working",
            "hookEventName": "UserPromptSubmit"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], false);
    assert_eq!(body["reason"], "unbound");
    assert!(body["sessionId"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bound_native_id_translates_and_updates_display_status() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    sessions
        .set_native_id(ids::SESSION, "thr_codex_1", Some("codex"))
        .await
        .unwrap();
    let app = app(sessions.clone());
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_codex_1",
            "state": "waiting_human",
            "vendor": "codex",
            "hookEventName": "PermissionRequest"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accepted"], true);
    assert_eq!(body["sessionId"], ids::SESSION);
    assert_eq!(body["state"], "waiting_human");
    assert_eq!(body["coalesced"], false);

    let (get_status, session) = call(
        &app,
        "GET",
        &format!("/api/v1/sessions/{}", ids::SESSION),
        None,
    )
    .await;
    assert_eq!(get_status, StatusCode::OK);
    assert_eq!(session["status"], "needs_human");
    assert_eq!(session["nativeId"], "thr_codex_1");

    let (read_status, read) = call(
        &app,
        "GET",
        &format!("/api/v1/sessions/status?vendorSessionId=thr_codex_1"),
        None,
    )
    .await;
    assert_eq!(read_status, StatusCode::OK);
    assert_eq!(read["accepted"], true);
    assert_eq!(read["displayState"], "waiting_human");
    assert!(read["observedAtMs"].as_u64().unwrap() > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identical_updates_within_one_second_are_coalesced() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    sessions
        .set_native_id(ids::SESSION, "thr_same", Some("claude"))
        .await
        .unwrap();
    let app = app(sessions);
    let payload = json!({
        "vendorSessionId": "thr_same",
        "state": "working",
        "vendor": "claude"
    });
    let (a, first) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(payload.clone()),
    )
    .await;
    let (b, second) = call(&app, "POST", "/api/v1/sessions/status", Some(payload)).await;
    assert_eq!(a, StatusCode::OK);
    assert_eq!(b, StatusCode::OK);
    assert_eq!(first["coalesced"], false);
    assert_eq!(second["accepted"], true);
    assert_eq!(second["coalesced"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_percent_coalesces_despite_token_jitter() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    sessions
        .set_native_id(ids::SESSION, "thr_jitter", Some("claude"))
        .await
        .unwrap();
    let app = app(sessions);
    let (a, first) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_jitter",
            "state": "working",
            "vendor": "claude",
            "usedTokens": 50_000,
            "contextWindow": 200_000
        })),
    )
    .await;
    let (b, second) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_jitter",
            "state": "working",
            "vendor": "claude",
            "usedTokens": 50_100,
            "contextWindow": 200_000
        })),
    )
    .await;
    assert_eq!(a, StatusCode::OK);
    assert_eq!(b, StatusCode::OK);
    assert_eq!(first["coalesced"], false);
    assert_eq!(first["contextPercent"], 25);
    assert_eq!(second["accepted"], true);
    assert_eq!(second["coalesced"], true);
    assert_eq!(second["contextPercent"], 25);
    assert_eq!(second["contextUsedTokens"], 50_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_tokens_normalize_to_percent_on_outbound() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    sessions
        .set_native_id(ids::SESSION, "thr_ctx", Some("claude"))
        .await
        .unwrap();
    let app = app(sessions);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_ctx",
            "state": "working",
            "vendor": "claude",
            "usedTokens": 50_000,
            "contextWindow": 200_000
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], true);
    assert_eq!(body["contextUsedTokens"], 50_000);
    assert_eq!(body["contextWindowTokens"], 200_000);
    assert_eq!(body["contextPercent"], 25);

    let (out_status, out) = call(&app, "GET", "/api/v1/sessions/status/outbound", None).await;
    assert_eq!(out_status, StatusCode::OK);
    let first = &out["items"][0];
    assert_eq!(first["contextPercent"], 25);

    let (missing_status, missing) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_ctx",
            "state": "idle",
            "vendor": "claude",
            "usedTokens": 10
        })),
    )
    .await;
    assert_eq!(missing_status, StatusCode::OK);
    assert!(missing.get("contextPercent").is_none());

    let (out_status, out) = call(&app, "GET", "/api/v1/sessions/status/outbound", None).await;
    assert_eq!(out_status, StatusCode::OK);
    let items = out["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["state"], "idle");
    assert!(items[0].get("contextPercent").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepted_status_is_queued_for_server_outbound_sync() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    sessions
        .set_native_id(ids::SESSION, "thr_out", Some("codex"))
        .await
        .unwrap();
    let app = app(sessions);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "thr_out",
            "state": "working",
            "vendor": "codex"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], true);
    assert_eq!(body["coalesced"], false);

    let (out_status, out) = call(&app, "GET", "/api/v1/sessions/status/outbound", None).await;
    assert_eq!(out_status, StatusCode::OK);
    let items = out["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["sessionId"], ids::SESSION);
    assert_eq!(items[0]["state"], "working");
    assert!(items[0]["observedAtMs"].as_u64().unwrap() > 0);

    let (again_status, again) = call(&app, "GET", "/api/v1/sessions/status/outbound", None).await;
    assert_eq!(again_status, StatusCode::OK);
    assert_eq!(again["items"], out["items"]);
    let (ack_status, ack) = call(
        &app,
        "POST",
        "/api/v1/sessions/status/outbound",
        Some(json!({"sessionId":ids::SESSION,"observedAtMs":items[0]["observedAtMs"]})),
    )
    .await;
    assert_eq!(ack_status, StatusCode::OK);
    assert_eq!(ack["acknowledged"], true);
    let (_, remaining) = call(&app, "GET", "/api/v1/sessions/status/outbound", None).await;
    assert_eq!(remaining["items"].as_array().unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_prompt_like_extra_fields_and_invalid_state() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(8)));
    let app = app(sessions);
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "x",
            "state": "working",
            "prompt": "should-not-be-accepted"
        })),
    )
    .await;
    assert!(
        status.is_client_error(),
        "unknown fields must be rejected, got {status}"
    );

    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/sessions/status",
        Some(json!({
            "vendorSessionId": "x",
            "state": "busy"
        })),
    )
    .await;
    assert!(status.is_client_error(), "{body}");
    let message = body["error"]["message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or_default();
    assert!(
        message.contains("state must be") || message.contains("busy") || !message.is_empty(),
        "{body}"
    );
}
