//! Configured web authentication around the real Kanban HTTP router.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use pharos_daemon::{AuthToken, api_router_with_token};
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore,
    services::LifecycleChannelKanbanService,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

static BINDINGS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    payload: Option<Value>,
    owner: bool,
    member: bool,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
    if owner {
        req = req.header("authorization", "Bearer fixture-owner");
    }
    if member {
        req = req.header("x-pharos-member-token", "fixture-member");
    }
    let body = match payload {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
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
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    let segments: Vec<_> = path.split('?').next().unwrap().split('/').collect();
    if segments.get(4).is_some() && segments.get(5) == Some(&"kanban") {
        let template = if segments.len() == 7 {
            "/api/v1/channels/{channelId}/kanban/{cardId}"
        } else {
            "/api/v1/channels/{channelId}/kanban"
        };
        BINDINGS.lock().unwrap().push(json!({"method":method.to_lowercase(),"pathTemplate":template,"status":status.as_u16(),"responseContentType":content_type,"responseBody":body}));
    }
    (status, body)
}

#[tokio::test]
async fn configured_web_owner_member_and_anonymous_boundaries() {
    let events = EventBus::new(32);
    let state = AppState::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        Arc::new(FakeSessionService::new(events.clone())),
        events,
    )
    .with_channel_kanban(Arc::new(
        LifecycleChannelKanbanService::in_memory().unwrap(),
    ));
    let token_free_app = api_router_with_token(state.clone(), None);
    let app = api_router_with_token(state, Some(AuthToken::new("fixture-owner").unwrap()));
    let (status, protected_doc) = call(&app, "GET", "/openapi.json", None, true, false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        protected_doc,
        pharos_api::openapi_json_for_profile(pharos_api::OpenApiAuthProfile::Protected)
    );
    let (status, bare_doc) =
        call(&token_free_app, "GET", "/openapi.json", None, false, false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        bare_doc,
        pharos_api::openapi_json_for_profile(pharos_api::OpenApiAuthProfile::Bare)
    );
    let (status, channel) = call(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"title":"Auth", "idempotencyKey":"auth"})),
        true,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let path = format!(
        "/api/v1/channels/{}/kanban",
        channel["channelId"].as_str().unwrap()
    );
    let mut samples = Vec::new();
    for (owner, member, expected, schema, code) in [
        (
            false,
            false,
            StatusCode::UNAUTHORIZED,
            "ChannelKanbanUnauthorized",
            "unauthorized",
        ),
        (
            false,
            true,
            StatusCode::UNAUTHORIZED,
            "ChannelKanbanUnauthorized",
            "unauthorized",
        ),
        (
            true,
            true,
            StatusCode::FORBIDDEN,
            "ChannelKanbanForbidden",
            "forbiddenAdminAction",
        ),
    ] {
        let (status, body) = call(&app, "GET", &path, None, owner, member).await;
        assert_eq!(status, expected);
        assert_eq!(body["error"]["code"], code);
        samples.push(json!({"schema":schema, "body":body, "status":status.as_u16()}));
    }
    let (status, board) = call(&app, "GET", &path, None, true, false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(board["cards"].as_array().unwrap().is_empty());
    samples.push(json!({"schema":"ChannelKanbanBoard", "body":board, "status":200}));
    let (status, board) = call(
        &app,
        "GET",
        &format!("{path}?token=fixture-owner"),
        None,
        false,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    samples.push(json!({"schema":"ChannelKanbanBoard", "body":board, "status":200}));
    let (status, board) = call(&token_free_app, "GET", &path, None, false, false).await;
    assert_eq!(status, StatusCode::OK);
    samples.push(json!({"schema":"ChannelKanbanBoard", "body":board, "status":200}));
    if let Ok(path) = std::env::var("PHAROS_KANBAN_AUTH_SAMPLES") {
        std::fs::write(path, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
    }
    if let Ok(path) = std::env::var("PHAROS_KANBAN_WEB_BINDINGS") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&*BINDINGS.lock().unwrap()).unwrap(),
        )
        .unwrap();
    }
}
