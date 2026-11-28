//! Exercise the actual service-error mapping and Axum extraction boundary.
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pharos_api::{
    ChannelKanbanBoardResponse, ChannelKanbanCardView, CreateChannelKanbanCardRequest,
    PharosApiError, UpdateChannelKanbanCardRequest,
};
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore, api_router,
    services::{
        ChannelKanbanService, LifecycleChannelKanbanService, idempotency_conflict_error,
        session_active_error, unsupported_field, unsupported_operation,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct Failing(PharosApiError);
#[async_trait]
impl ChannelKanbanService for Failing {
    async fn list_channel_kanban_cards(
        &self,
        _: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        Err(self.0.clone())
    }
    async fn create_channel_kanban_card(
        &self,
        _: &str,
        _: CreateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        Err(self.0.clone())
    }
    async fn update_channel_kanban_card(
        &self,
        _: &str,
        _: &str,
        _: UpdateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        Err(self.0.clone())
    }
    async fn delete_channel_kanban_card(
        &self,
        _: &str,
        _: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        Err(self.0.clone())
    }
}
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, String, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(content_type) = content_type {
        req = req.header("content-type", content_type);
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let media = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    (
        status,
        media,
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
}
#[tokio::test]
async fn service_errors_and_extractor_wire_evidence() {
    let events = EventBus::new(32);
    let state = AppState::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        Arc::new(FakeSessionService::new(events.clone())),
        events,
    );
    let real = api_router(state.clone().with_channel_kanban(Arc::new(
        LifecycleChannelKanbanService::in_memory().unwrap(),
    )));
    let (st, _, body) = call(
        &real,
        "POST",
        "/api/v1/channels",
        Some("application/json"),
        br#"{"title":"Boundary","idempotencyKey":"boundary"}"#.to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let channel: Value = serde_json::from_slice(&body).unwrap();
    let root = format!(
        "/api/v1/channels/{}/kanban",
        channel["channelId"].as_str().unwrap()
    );
    let (st, _, body) = call(
        &real,
        "POST",
        &root,
        Some("application/json"),
        br#"{"title":"card"}"#.to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let card: Value = serde_json::from_slice(&body).unwrap();
    let item = format!("{}/{}", root, card["cardId"].as_str().unwrap());
    let errors = vec![
        PharosApiError::InvalidRequest {
            message: "invalid".into(),
        },
        PharosApiError::InvalidRequest {
            message: "directoryUnreadable:/x: unreadable".into(),
        },
        PharosApiError::SessionNotFound {
            id: "missing".into(),
        },
        PharosApiError::ThreadNotFound {
            id: "missing".into(),
        },
        PharosApiError::ApprovalNotFound {
            id: "missing".into(),
        },
        PharosApiError::Conflict {
            message: "conflict".into(),
        },
        idempotency_conflict_error("conflict"),
        session_active_error("s", "active", vec![]),
        PharosApiError::BackendUnreachable {
            backend: "fixture".into(),
            reason: "unavailable".into(),
        },
        PharosApiError::ConnectionFailed {
            message: "failed".into(),
        },
        PharosApiError::OperationFailed {
            message: "failed".into(),
        },
        unsupported_field("fixture", "unavailable"),
        unsupported_operation("fixture", "unavailable"),
    ];
    let mut samples = Vec::new();
    for error in errors {
        let app = api_router(state.clone().with_channel_kanban(Arc::new(Failing(error))));
        for (method, path, template, payload) in [
            (
                "GET",
                root.clone(),
                "/api/v1/channels/{channelId}/kanban",
                None,
            ),
            (
                "POST",
                root.clone(),
                "/api/v1/channels/{channelId}/kanban",
                Some(br#"{"title":"card"}"#.as_slice()),
            ),
            (
                "PATCH",
                item.clone(),
                "/api/v1/channels/{channelId}/kanban/{cardId}",
                Some(br#"{}"#.as_slice()),
            ),
            (
                "DELETE",
                item.clone(),
                "/api/v1/channels/{channelId}/kanban/{cardId}",
                None,
            ),
        ] {
            let (status, media, body) = call(
                &app,
                method,
                &path,
                payload.map(|_| "application/json"),
                payload.unwrap_or_default().to_vec(),
            )
            .await;
            assert!(status.is_client_error() || status.is_server_error());
            assert_eq!(media, "application/json");
            let response: Value = serde_json::from_slice(&body).unwrap();
            samples.push(json!({"method":method.to_lowercase(),"pathTemplate":template,"status":status.as_u16(),"responseContentType":media,"responseBody":response}));
        }
    }
    for (name, method, path, content_type, body) in [
        (
            "channel-invalid-utf8",
            "GET",
            "/api/v1/channels/%FF/kanban".to_string(),
            None,
            vec![],
        ),
        (
            "card-invalid-utf8",
            "DELETE",
            format!("{root}/%FF"),
            None,
            vec![],
        ),
        (
            "invalid-json",
            "POST",
            root.clone(),
            Some("application/json"),
            b"{".to_vec(),
        ),
        (
            "wrong-content-type",
            "POST",
            root.clone(),
            Some("text/plain"),
            br#"{"title":"x"}"#.to_vec(),
        ),
        (
            "too-large",
            "POST",
            root.clone(),
            Some("application/json"),
            vec![b' '; 16 * 1024 * 1024 + 1],
        ),
        (
            "float-position",
            "PATCH",
            item.clone(),
            Some("application/json"),
            br#"{"position":1.0}"#.to_vec(),
        ),
        (
            "exponent-position",
            "PATCH",
            item.clone(),
            Some("application/json"),
            br#"{"position":1e0}"#.to_vec(),
        ),
    ] {
        let (status, media, body) = call(&real, method, &path, content_type, body).await;
        assert!(status.is_client_error(), "{name}: {status}");
        samples.push(json!({"case":name,"method":method.to_lowercase(),"pathTemplate":if method=="DELETE"||method=="PATCH" {"/api/v1/channels/{channelId}/kanban/{cardId}"}else{"/api/v1/channels/{channelId}/kanban"},"status":status.as_u16(),"responseContentType":media,"responseText":String::from_utf8(body).unwrap()}));
    }
    let (status, media, body) = call(
        &real,
        "POST",
        &root,
        Some("application/vnd.pharos+json"),
        br#"{"title":"vendor JSON"}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    samples.push(json!({"case":"vendor-json","method":"post","pathTemplate":"/api/v1/channels/{channelId}/kanban","status":status.as_u16(),"requestContentType":"application/vnd.pharos+json","responseContentType":media,"responseBody":serde_json::from_slice::<Value>(&body).unwrap()}));
    if let Ok(path) = std::env::var("PHAROS_KANBAN_ERROR_SAMPLES") {
        std::fs::write(path, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
    }
}
