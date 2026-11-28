//! Capture real router/DTO wire samples for independent JSON Schema validation.
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore, api_router,
    services::LifecycleChannelKanbanService,
};
use pharos_session::LifecycleStore;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

static BINDINGS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    member: bool,
) -> (StatusCode, Value) {
    let captured_body = body.clone();
    let mut request = Request::builder().method(method).uri(path);
    if member {
        request = request.header("x-pharos-member-token", "fixture");
    }
    let payload = match body {
        Some(value) => {
            request = request.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(payload).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let response_body: Value = serde_json::from_slice(&bytes).unwrap();
    let segments: Vec<_> = path.split('?').next().unwrap().split('/').collect();
    if segments.get(4).is_some() && segments.get(5) == Some(&"kanban") {
        let template = if segments.len() == 7 {
            "/api/v1/channels/{channelId}/kanban/{cardId}"
        } else {
            "/api/v1/channels/{channelId}/kanban"
        };
        let mut sample = json!({"method":method.to_lowercase(),"pathTemplate":template,"status":status.as_u16(),"responseContentType":content_type,"responseBody":response_body});
        if let Some(body) = captured_body {
            sample["requestBody"] = body;
            sample["requestContentType"] = json!("application/json");
            // These fixture 400s are deliberately invalid title/status requests.
            sample["expectedRequestValid"] = json!(status != StatusCode::BAD_REQUEST);
        }
        BINDINGS.lock().unwrap().push(sample);
    }
    (status, response_body)
}

#[tokio::test]
async fn real_kanban_wire_samples_and_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let events = EventBus::new(32);
    let state = AppState::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        Arc::new(FakeSessionService::new(events.clone())),
        events,
    );
    let without = api_router(state.clone());
    let mut no_chat_state = state.clone();
    no_chat_state.chat_store = None;
    let without_chat = api_router(no_chat_state);
    let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
    let app = api_router(
        state.with_channel_kanban(Arc::new(LifecycleChannelKanbanService::new(lifecycle))),
    );
    let (status, channel) = call(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"title":"Contract", "idempotencyKey":"contract"})),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let root = format!(
        "/api/v1/channels/{}/kanban",
        channel["channelId"].as_str().unwrap()
    );
    let mut samples = Vec::new();
    let mut boundary_samples = Vec::new();
    let (_, boundary_channel) = call(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"title":"Boundary", "idempotencyKey":"boundary"})),
        false,
    )
    .await;
    let boundary_root = format!(
        "/api/v1/channels/{}/kanban",
        boundary_channel["channelId"].as_str().unwrap()
    );
    // Unicode White_Space used by Rust str::trim, plus lookalikes that are not trimmed.
    for cp in [
        0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003,
        0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f,
        0x3000, 0x1c, 0x200b, 0xfeff,
    ] {
        let ch = char::from_u32(cp).unwrap();
        for (kind, body) in [
            ("title", json!({"title":ch.to_string()})),
            (
                "status",
                json!({"title":"Boundary", "status":format!("{ch}done{ch}")}),
            ),
        ] {
            let (status, _) = call(&app, "POST", &boundary_root, Some(body.clone()), false).await;
            let expected = if kind == "title" {
                !ch.is_whitespace()
            } else {
                ch.is_whitespace()
            };
            assert_eq!(status == StatusCode::OK, expected, "{kind} U+{cp:04X}");
            boundary_samples.push(json!({"schema":"CreateChannelKanbanCardRequest","body":body,"accepted":expected,"codepoint":format!("U+{cp:04X}"),"kind":kind}));
        }
    }
    for status in ["done\nX", "done\n", "invalid", ""] {
        let body = json!({"title":"Boundary", "status":status});
        let (code, _) = call(&app, "POST", &boundary_root, Some(body.clone()), false).await;
        let accepted = status.trim() == "done";
        assert_eq!(code == StatusCode::OK, accepted);
        boundary_samples.push(json!({"schema":"CreateChannelKanbanCardRequest","body":body,"accepted":accepted,"kind":"status-exact"}));
    }
    if let Ok(path) = std::env::var("PHAROS_KANBAN_BOUNDARY_SAMPLES") {
        std::fs::write(path, serde_json::to_vec_pretty(&boundary_samples).unwrap()).unwrap();
    }
    let create = json!({"title":"  Decision  ","assigneeMemberId":" human ","sessionId":"session", "blockerReason":"blocked"});
    samples.push(json!({"schema":"CreateChannelKanbanCardRequest", "body": create}));
    let (status, card) = call(&app, "POST", &root, Some(create), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(card["title"], "Decision");
    assert_eq!(card["status"], "backlog");
    assert_eq!(card["assigneeMemberId"], "human");
    samples.push(json!({"schema":"ChannelKanbanCard", "body":card}));
    let item = format!("{}/{}", root, card["cardId"].as_str().unwrap());
    let null_patch = json!({"assigneeMemberId":null,"sessionId":null,"blockerReason":null});
    samples.push(json!({"schema":"UpdateChannelKanbanCardRequest", "body":null_patch}));
    let (status, untouched) = call(&app, "PATCH", &item, Some(null_patch), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(untouched["assigneeMemberId"], "human");
    assert_eq!(untouched["sessionId"], "session");
    assert_eq!(untouched["blockerReason"], "blocked");
    samples.push(json!({"schema":"ChannelKanbanCard", "body":untouched}));
    let clear =
        json!({"assigneeMemberId":"  ", "sessionId":"", "blockerReason":"\t", "position":-5});
    samples.push(json!({"schema":"UpdateChannelKanbanCardRequest", "body":clear}));
    let (status, cleared) = call(&app, "PATCH", &item, Some(clear), false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared.get("assigneeMemberId").is_none());
    assert!(cleared.get("sessionId").is_none());
    assert!(cleared.get("blockerReason").is_none());
    assert_eq!(cleared["position"], 0);
    samples.push(json!({"schema":"ChannelKanbanCard", "body":cleared}));
    let (status, board) = call(&app, "GET", &root, None, false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["cards"].as_array().unwrap().len(), 1);
    samples.push(json!({"schema":"ChannelKanbanBoard", "body":board}));
    for (method, path, payload, expected, code, target) in [
        (
            "GET",
            root.clone(),
            None,
            StatusCode::FORBIDDEN,
            "forbiddenAdminAction",
            &app,
        ),
        (
            "GET",
            "/api/v1/channels/not-a-channel/kanban".into(),
            None,
            StatusCode::NOT_FOUND,
            "conversationNotFound",
            &app,
        ),
        (
            "PATCH",
            format!("{root}/missing"),
            Some(json!({})),
            StatusCode::NOT_FOUND,
            "sessionNotFound",
            &app,
        ),
        (
            "POST",
            root.clone(),
            Some(json!({"title":" "})),
            StatusCode::BAD_REQUEST,
            "invalidRequest",
            &app,
        ),
        (
            "GET",
            root.clone(),
            None,
            StatusCode::BAD_GATEWAY,
            "unsupportedOperation",
            &without,
        ),
        (
            "GET",
            root.clone(),
            None,
            StatusCode::INTERNAL_SERVER_ERROR,
            "backendError",
            &without_chat,
        ),
    ] {
        let member = code == "forbiddenAdminAction";
        let (status, body) = call(target, method, &path, payload, member).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["error"]["code"], code);
        if code == "unsupportedOperation" {
            assert_eq!(body["error"]["field"], "kanban");
        }
        samples.push(json!({"schema":"ChannelKanbanError", "body":body}));
    }
    let (status, after) = call(&app, "DELETE", &item, None, false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(after["cards"].as_array().unwrap().is_empty());
    samples.push(json!({"schema":"ChannelKanbanBoard", "body":after}));
    let (status, missing) = call(&app, "DELETE", &item, None, false).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"]["code"], "sessionNotFound");
    samples.push(json!({"schema":"ChannelKanbanError", "body":missing}));
    if let Ok(path) = std::env::var("PHAROS_KANBAN_CONTRACT_SAMPLES") {
        std::fs::write(path, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
    }
    if let Ok(path) = std::env::var("PHAROS_KANBAN_HTTP_BINDINGS") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&*BINDINGS.lock().unwrap()).unwrap(),
        )
        .unwrap();
    }
}
