//! Isolated Owner HTTP surface for ADR-0016 E2E (no HostDaemonLease / mesh lock).
//!
//! Prints `BASE_URL=http://127.0.0.1:<port>` and serves until SIGTERM.
//! Test-only admin routes under `/__e2e/*` bind Fake sessions by native_id.
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use pharos_chat::SqliteChatStore;
use pharos_http::{
    AppState, CreateSessionRequest, EventBus, FakeSessionService, SessionService, api_router,
};
use pharos_protocol::AdapterKind;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::signal;

#[derive(Clone)]
struct E2eState {
    sessions: Arc<FakeSessionService>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindBody {
    session_id: String,
    vendor_session_id: String,
    #[serde(default)]
    vendor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateBody {
    #[serde(default)]
    vendor: Option<String>,
    #[serde(default)]
    workspace_path: Option<String>,
}

#[tokio::main]
async fn main() {
    let sessions = Arc::new(FakeSessionService::new(EventBus::new(64)));
    let events = EventBus::new(64);
    let chat = Arc::new(SqliteChatStore::open_in_memory().expect("chat"));
    let app_state = AppState::new(chat, sessions.clone(), events);
    let e2e = E2eState {
        sessions: sessions.clone(),
    };
    let app = api_router(app_state).merge(
        Router::new()
            .route("/__e2e/health", get(|| async { "ok" }))
            .route("/__e2e/create", post(e2e_create))
            .route("/__e2e/bind", post(e2e_bind))
            .with_state(e2e),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    println!("BASE_URL=http://{addr}");
    println!("E2E_HARNESS=1");
    let _ = std::io::Write::flush(&mut std::io::stdout());

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = signal::ctrl_c().await;
        })
        .await
        .expect("serve");
}

async fn e2e_create(
    State(state): State<E2eState>,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let provider = match body.vendor.as_deref().map(str::trim).unwrap_or("claude") {
        "codex" => AdapterKind::Codex,
        "cursor" => AdapterKind::Cursor,
        "agy" | "gemini" | "antigravity" => AdapterKind::Agy,
        _ => AdapterKind::Claude,
    };
    let workspace = body
        .workspace_path
        .unwrap_or_else(|| "/tmp/pharos-p5-e2e".into());
    let summary = state
        .sessions
        .create_session(CreateSessionRequest {
            workspace_path: workspace,
            mode: None,
            host_id: Some("e2e-host".into()),
            provider: Some(provider),
            provider_instance_id: None,
            agent_preset: None,
            permission_preset: None,
            model: None,
            target: None,
        })
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("{e:?}")))?;
    Ok(Json(json!({
        "sessionId": summary.session_id,
        "agentType": summary.agent_type,
        "nativeId": summary.native_id,
    })))
}

async fn e2e_bind(
    State(state): State<E2eState>,
    Json(body): Json<BindBody>,
) -> Result<Json<Value>, (StatusCode, String)> {
    state
        .sessions
        .set_native_id(
            &body.session_id,
            body.vendor_session_id.trim(),
            body.vendor.as_deref(),
        )
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("{e:?}")))?;
    Ok(Json(json!({
        "sessionId": body.session_id,
        "vendorSessionId": body.vendor_session_id,
        "bound": true,
    })))
}
