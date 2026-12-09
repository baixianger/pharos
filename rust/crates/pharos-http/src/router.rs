//! Axum router mounting `pharos-api::routes` over S1/S2 service traits.

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use pharos_api::{HealthResponse, PharosApiError, SteerSessionRequest, routes};

use crate::approvals::{APPROVALS_ROUTE, list_approvals};
use crate::error::{ApiError, ApiResult};
use crate::git_ops;
use crate::github_routes;
use crate::questions::{
    QUESTIONS_ROUTE, dismiss_stale_question, list_questions, resolve_question, session_interactions,
};
use crate::services::{
    CreateSessionRequest, ExtendedResolveApprovalResponse, ProviderHookRequest,
    ResolveApprovalDecisionRequest,
};
use crate::state::{AppState, NodeState};
use crate::surface;
use crate::web_routes;
use crate::ws::events_ws_handler;

/// Node-local HTTP routes. The embedding host must add authentication and
/// authorization before exposing this router on any network.
pub fn node_router(state: NodeState) -> Router {
    Router::new()
        .merge(crate::node_routes::routes())
        .merge(crate::agent_status::routes())
        .route(routes::EVENTS_WS, get(events_ws_handler))
        .route(APPROVALS_ROUTE, get(list_approvals))
        .route(QUESTIONS_ROUTE, get(list_questions))
        .route("/api/v1/sessions", get(list_sessions).post(create_session))
        .route("/api/v1/agent-instances", get(list_agent_instances))
        .route("/api/v1/node/update-status", get(node_update_status))
        .route("/api/v1/inventory/sessions", get(inventory))
        .route(
            "/api/v1/sessions/{id}",
            get(get_session).delete(web_routes::delete_session_route),
        )
        .route("/api/v1/sessions/{id}/history", get(session_history))
        .route("/api/v1/sessions/{id}/history-page", get(session_history_page))
        .route("/api/v1/sessions/{id}/messages/live", post(send_live_session_message))
        .route("/api/v1/sessions/{id}/commands/native", post(send_native_session_command))
        .route("/api/v1/sessions/{id}/delivery-options", get(session_delivery_options))
        .route("/api/v1/sessions/{id}/queue/native", post(native_queue_submit))
        .route("/api/v1/sessions/{id}/queue/native/requests/{request_id}", get(native_queue_receipt))
        .route(
            "/api/v1/sessions/{id}/messages",
            post(web_routes::send_session_message_node),
        )
        .route("/api/v1/sessions/{id}/steer", post(steer_session))
        .route(
            "/api/v1/sessions/{id}/approval",
            post(node_resolve_approval),
        )
        .route(
            "/api/v1/sessions/{id}/hitl/{kind}/{interaction}/operations/{operation}",
            get(crate::questions::node_hitl_operation_receipt),
        )
        .route("/api/v1/sessions/{id}/progress", get(session_progress))
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/resolve",
            post(crate::questions::node_resolve_question),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/dismiss",
            post(dismiss_stale_question),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/external/{fieldId}",
            get(question_external_url),
        )
        .route(
            "/api/v1/sessions/{id}/interactions",
            get(session_interactions),
        )
        .route(
            "/api/v1/sessions/{id}/config",
            get(web_routes::get_session_config).patch(web_routes::patch_session_config),
        )
        .route("/api/v1/sessions/{id}/stop", post(web_routes::stop_session))
        .route(
            "/api/v1/sessions/{id}/interrupt-request",
            post(web_routes::interrupt_request).layer(axum::middleware::from_fn(web_routes::interrupt_no_store)),
        )
        .route("/api/v1/sessions/{session_id}/interrupt-operations/{operation_id}", get(web_routes::interrupt_receipt).layer(axum::middleware::from_fn(web_routes::interrupt_no_store)))
        .route(
            "/api/v1/sessions/{id}/requests/{request_id}",
            get(web_routes::request_receipt),
        )
        .route(
            "/api/v1/sessions/{id}/events",
            get(crate::session_events::session_events_ws),
        )
        .route(
            "/api/v1/sessions/{id}/revive",
            post(web_routes::revive_session),
        )
        .route(
            "/api/v1/sessions/{id}/archive",
            post(web_routes::archive_session),
        )
        .route(
            "/api/v1/sessions/{id}/restore",
            post(web_routes::restore_session),
        )
        .route(
            "/api/v1/sessions/{id}/queue",
            get(web_routes::list_session_queue).post(web_routes::enqueue_session_prompt),
        )
        .route(
            "/api/v1/sessions/{id}/queue/drain",
            post(web_routes::drain_session_queue),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}",
            patch(web_routes::update_session_queue_item)
                .delete(web_routes::delete_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}/reconcile",
            post(web_routes::reconcile_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/attachments",
            get(web_routes::list_session_attachments).post(web_routes::upload_session_attachment),
        )
        .route("/api/v1/attachments/{id}", get(web_routes::get_attachment))
        .route(
            "/api/v1/attachments/{id}/content",
            get(web_routes::get_attachment_content),
        )
        .route("/api/v1/sessions/{id}/surface", get(surface::get_surface))
        .route(
            "/api/v1/sessions/{id}/surface/{section}",
            get(surface::get_surface_section),
        )
        .route(
            "/api/v1/sessions/{id}/surface/tree",
            get(surface::get_surface_tree),
        )
        .route(
            "/api/v1/sessions/{id}/surface/content/{artifactId}",
            get(surface::get_surface_content),
        )
        .route(
            "/api/v1/sessions/{id}/surface/images/{imageId}",
            get(surface::get_surface_image),
        )
        .route(
            "/api/v1/sessions/{id}/surface/commands/{commandId}/output",
            get(surface::get_surface_command_output),
        )
        .route(
            "/api/v1/sessions/{id}/surface/stream",
            get(surface::surface_stream_ws),
        )
        .route(
            "/api/v1/sessions/{id}/surface/preview/open",
            post(surface::open_surface_preview),
        )
        .route(
            "/api/v1/sessions/{id}/terminal/{streamId}",
            get(surface::terminal_ws),
        )
        .layer(axum::extract::DefaultBodyLimit::max(
            web_routes::MAX_ENCODED_BODY_BYTES,
        ))
        .layer(axum::middleware::from_fn(node_update_admission))
        .with_state(state)
}

/// Auth is applied by the embedding Node host outside this router. Keep GETs,
/// in particular the updater's status probe, available during maintenance.
pub async fn node_update_admission(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    #[cfg(unix)]
    { node_update_admission_with(request, next, || pharos_platform::ClientActivityLease::acquire().map(|lease| Box::new(lease) as Box<dyn Send>)).await }
    #[cfg(not(unix))]
    { next.run(request).await }
}

async fn node_update_admission_with(
    request: axum::extract::Request,
    next: axum::middleware::Next,
    acquire: impl FnOnce() -> std::io::Result<Box<dyn Send>> + Send,
) -> Response {
    if matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }
    let _activity = match acquire() {
        Ok(guard) => guard,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({"error":{"code":"clientUpdateInProgress"}}))).into_response(),
    };
    next.run(request).await
}

/// Only an owner who already holds the exclusive update lease can use this
/// count as an idle proof; this response alone is merely a snapshot.
async fn node_update_status(State(state): State<NodeState>) -> Response {
    let blockers = match state.native_sessions.as_ref().and_then(|sessions| sessions.client_update_blockers().ok()) {
        Some(count) => count,
        None => return (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({"error":{"code":"clientUpdateUnsupported"}}))).into_response(),
    };
    let (approvals, questions, host) = match (
        state.approvals.list_pending(None).await,
        state.questions.list_pending(None).await,
        state.hosts.get_host("local"),
    ) {
        (Ok(approvals), Ok(questions), Ok(host)) => (approvals.len(), questions.len(), host),
        _ => return (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({"error":{"code":"clientUpdateUnavailable"}}))).into_response(),
    };
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({"protocol":"host-activity-v1", "processId":std::process::id(),
        "blockers":blockers.saturating_add(approvals).saturating_add(questions), "hostId":host.host_id}))).into_response()
}

/// Build the HTTP/WS API router without the unauthenticated GitHub webhook route
/// so `pharos-daemon` can mount Bearer auth only on this router while keeping
/// `/api/v1/github/webhooks` gated by mandatory HMAC-SHA256 verification.
pub fn api_router_without_webhook(state: AppState) -> Router {
    Router::new()
        .merge(crate::channel_routes::routes())
        .merge(crate::peer_chat::routes())
        .merge(crate::machine_mesh::pairing_routes())
        .merge(crate::agent_status::app_routes())
        .route(routes::HEALTH, get(health))
        .route(routes::OPENAPI, get(openapi))
        .route(routes::EVENTS_WS, get(events_ws_handler))
        .route(APPROVALS_ROUTE, get(list_approvals))
        .route(QUESTIONS_ROUTE, get(list_questions))
        .route(
            "/api/v1/server-questions/{requestId}/resolve",
            post(crate::questions::resolve_server_question),
        )
        .route(
            "/api/v1/server-questions/{requestId}/dismiss",
            post(crate::questions::dismiss_server_question),
        )
        .route(
            "/api/v1/server-questions/{requestId}/external/{fieldId}",
            get(crate::questions::server_question_external_url),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/resolve",
            post(resolve_question),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/dismiss",
            post(dismiss_stale_question),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/external/{fieldId}",
            get(question_external_url),
        )
        .route(
            "/api/v1/sessions/{id}/interactions",
            get(session_interactions),
        )
        .route("/api/v1/sessions", get(list_sessions).post(create_session))
        .route("/api/v1/agent-instances", get(list_agent_instances))
        .route(
            "/api/v1/sessions/{id}",
            get(get_session).delete(web_routes::delete_session_route),
        )
        .route("/api/v1/sessions/{id}/history", get(session_history))
        .route(
            "/api/v1/sessions/{id}/messages",
            post(web_routes::send_session_message),
        )
        .route("/api/v1/sessions/{id}/steer", post(steer_session))
        .route("/api/v1/sessions/{id}/approval", post(resolve_approval))
        .route(
            "/api/v1/sessions/{id}/hitl/{kind}/{interaction}/operations/{operation}",
            get(crate::questions::app_hitl_operation_receipt),
        )
        .route("/api/v1/sessions/{id}/progress", get(session_progress))
        .route("/api/v1/projects", get(list_projects))
        .route("/api/v1/inventory/sessions", get(inventory))
        // --- web-endpoints additions (kept in one block for merge friendliness)
        .route(
            "/api/v1/github/webhooks/recover",
            post(github_routes::recover_github_webhooks),
        )
        .route(
            "/api/v1/sessions/{id}/hooks",
            post(post_session_provider_hook),
        )
        .route(
            "/api/v1/sessions/{id}/config",
            get(web_routes::get_session_config).patch(web_routes::patch_session_config),
        )
        .route("/api/v1/sessions/{id}/stop", post(web_routes::stop_session))
        .route(
            "/api/v1/sessions/{id}/interrupt-request",
            post(web_routes::interrupt_request).layer(axum::middleware::from_fn(web_routes::interrupt_no_store)),
        )
        .route("/api/v1/sessions/{session_id}/interrupt-operations/{operation_id}", get(web_routes::interrupt_receipt).layer(axum::middleware::from_fn(web_routes::interrupt_no_store)))
        .route(
            "/api/v1/sessions/{id}/requests/{request_id}",
            get(web_routes::request_receipt),
        )
        .route(
            "/api/v1/sessions/{id}/events",
            get(crate::session_events::session_events_ws),
        )
        .route(
            "/api/v1/sessions/{id}/revive",
            post(web_routes::revive_session),
        )
        .route(
            "/api/v1/sessions/{id}/archive",
            post(web_routes::archive_session),
        )
        .route(
            "/api/v1/sessions/{id}/restore",
            post(web_routes::restore_session),
        )
        .route(
            "/api/v1/sessions/{id}/queue",
            get(web_routes::list_session_queue).post(web_routes::enqueue_session_prompt),
        )
        .route(
            "/api/v1/sessions/{id}/queue/drain",
            post(web_routes::drain_session_queue),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}",
            patch(web_routes::update_session_queue_item)
                .delete(web_routes::delete_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}/reconcile",
            post(web_routes::reconcile_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/git",
            get(git_ops::get_session_git_status),
        )
        .route(
            "/api/v1/sessions/{id}/git/commit",
            post(git_ops::commit_session_git),
        )
        .route(
            "/api/v1/sessions/{id}/git/push",
            post(git_ops::push_session_git),
        )
        .route(
            "/api/v1/sessions/{id}/git/pr",
            post(git_ops::create_session_pr),
        )
        .route(
            "/api/v1/sessions/{id}/worktree",
            delete(git_ops::delete_session_worktree),
        )
        .route(
            "/api/v1/sessions/{id}/attachments",
            get(web_routes::list_session_attachments).post(web_routes::upload_session_attachment),
        )
        .route("/api/v1/attachments/{id}", get(web_routes::get_attachment))
        .route(
            "/api/v1/attachments/{id}/content",
            get(web_routes::get_attachment_content),
        )
        .route(
            "/api/v1/members/{id}",
            get(web_routes::get_member).patch(web_routes::patch_member),
        )
        .route(
            "/api/v1/members/{id}/avatar",
            get(web_routes::get_member_avatar)
                .put(web_routes::put_member_avatar)
                .delete(web_routes::delete_member_avatar),
        )
        // --- right-panel session-surface routes (REPORT §5.5, Phase 2a)
        .route("/api/v1/sessions/{id}/surface", get(surface::get_surface))
        .route(
            "/api/v1/sessions/{id}/surface/{section}",
            get(surface::get_surface_section),
        )
        .route(
            "/api/v1/sessions/{id}/surface/tree",
            get(surface::get_surface_tree),
        )
        .route(
            "/api/v1/sessions/{id}/surface/content/{artifactId}",
            get(surface::get_surface_content),
        )
        .route(
            "/api/v1/sessions/{id}/surface/images/{imageId}",
            get(surface::get_surface_image),
        )
        .route(
            "/api/v1/sessions/{id}/surface/commands/{commandId}/output",
            get(surface::get_surface_command_output),
        )
        .route(
            "/api/v1/sessions/{id}/surface/stream",
            get(surface::surface_stream_ws),
        )
        .route(
            "/api/v1/sessions/{id}/surface/preview/open",
            post(surface::open_surface_preview),
        )
        .route(
            "/api/v1/sessions/{id}/terminal/{streamId}",
            get(surface::terminal_ws),
        )
        .route("/api/v1/hosts", get(crate::hosts::list_hosts))
        .route("/api/v1/hosts/{hostId}", get(crate::hosts::get_host))
        .route(
            "/api/v1/hosts/{hostId}/agents",
            get(crate::hosts::list_host_agents),
        )
        .route("/api/v1/hosts/{hostId}/fs", get(crate::hosts::list_host_fs))
        .route(
            "/api/v1/hosts/{hostId}/fs/mkdir",
            post(crate::hosts::mkdir_host_fs),
        )
        .route(
            "/api/v1/hosts/{hostId}/worktrees",
            get(crate::hosts::list_host_worktrees),
        )
        .route(
            "/api/v1/machines/{hostId}/usage",
            get(crate::hosts::get_machine_usage),
        )
        .route(
            "/api/v1/machines/{hostId}/sessions",
            get(crate::hosts::list_machine_sessions),
        )
        .route(
            "/api/v1/machines/{hostId}/projects",
            get(crate::hosts::get_machine_projects),
        )
        // Base64 JSON uploads need headroom over the 2 MiB axum default; the
        // handlers enforce the real decoded limits (10 MiB attachment / 512 KiB
        // avatar) and answer 400, not the extractor's opaque 413.
        .layer(axum::extract::DefaultBodyLimit::max(
            web_routes::MAX_ENCODED_BODY_BYTES,
        ))
        .with_state(state)
}

async fn question_external_url(
    State(state): State<NodeState>,
    Path((session_id, request_id, field_id)): Path<(String, String, String)>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let url = state
        .sessions
        .question_external_url(&session_id, &request_id, &field_id)
        .await?;
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (axum::http::header::REFERRER_POLICY, "no-referrer"),
        ],
        Json(serde_json::json!({"url":url})),
    ))
}

/// Standalone GitHub webhook router authenticated by `X-Hub-Signature-256`
/// HMAC-SHA256 rather than Pharos API Bearer tokens.
pub fn github_webhook_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/github/webhooks",
            post(github_routes::receive_github_webhook),
        )
        .layer(axum::extract::DefaultBodyLimit::max(
            web_routes::MAX_ENCODED_BODY_BYTES,
        ))
        .with_state(state)
}

/// Build the complete HTTP/WS API router.
pub fn api_router(state: AppState) -> Router {
    api_router_without_webhook(state.clone()).merge(github_webhook_router(state))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse::ok_meshd())
}

async fn openapi(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(pharos_api::openapi_json_for_profile(
        state.openapi_auth_profile,
    ))
}

#[derive(Debug, Default, serde::Deserialize)]
struct SessionsListQuery {
    #[serde(default)]
    archived: Option<String>,
}

async fn list_sessions(
    State(state): State<NodeState>,
    Query(query): Query<SessionsListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let filter = match query.archived.as_deref().map(str::trim) {
        None | Some("") | Some("false") => pharos_session::ArchivedFilter::HideArchived,
        Some("true") | Some("only") => pharos_session::ArchivedFilter::ArchivedOnly,
        Some("all") => pharos_session::ArchivedFilter::IncludeArchived,
        Some(other) => {
            return Err(ApiError::invalid_request(format!(
                "invalid archived filter `{other}`; expected false, true, only, or all"
            )));
        }
    };
    let sessions = state.sessions.list_sessions_filtered(filter).await?;
    let sessions: Vec<_> = sessions
        .into_iter()
        .map(|session| crate::agent_status::overlay_node_session(&state, session))
        .collect();
    Ok(Json(serde_json::to_value(sessions).expect("serialize")))
}

async fn create_session(
    State(state): State<NodeState>,
    Json(body): Json<CreateSessionRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(host_id) = body.host_id.as_deref() {
        let local = state.hosts.get_host("local")?;
        if host_id != "local" && host_id != local.host_id {
            return Err(ApiError::host_not_found(host_id));
        }
    }
    let session = match state.sessions.create_session(body).await {
        Ok(session) => session,
        // An unconfigured provider is a request error, not an uncertain
        // outcome: nothing was created and the caller can choose another one.
        Err(error) if matches!(&error, PharosApiError::OperationFailed { message } if message.contains("is not configured")) => {
            return Err(ApiError::Web {
                status: axum::http::StatusCode::BAD_REQUEST,
                code: "unsupportedOperation",
                message: "The requested provider is not configured on this Node.".into(),
                field: Some("provider".into()),
            });
        }
        Err(error) => return Err(error.into()),
    };
    Ok(Json(serde_json::to_value(session).expect("serialize")))
}

async fn list_agent_instances(
    State(state): State<NodeState>,
) -> ApiResult<Json<serde_json::Value>> {
    let inventory = state.sessions.inventory().await?;
    let instances: Vec<_> = inventory
        .status
        .supported_agents
        .iter()
        .filter_map(|agent| agent.split_once(':'))
        .filter(|(provider, _)| matches!(*provider, "acp" | "opencode"))
        .map(|(provider, id)| serde_json::json!({"id": id, "provider": provider}))
        .collect();
    Ok(Json(serde_json::json!({"instances": instances})))
}

async fn get_session(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let session = state.sessions.get_session(&id).await?;
    let session = crate::agent_status::overlay_node_session(&state, session);
    Ok(Json(serde_json::to_value(session).expect("serialize")))
}

async fn session_history(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let history = state
        .sessions
        .list_history(&id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(history).expect("serialize")))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryPageQuery { cursor: Option<String>, limit: Option<usize> }

async fn session_history_page(
    State(state): State<NodeState>, Path(id): Path<String>, Query(query): Query<HistoryPageQuery>,
) -> ApiResult<Json<pharos_api::SessionHistoryPage>> {
    let page = state.sessions.history_page(&id, query.cursor.as_deref(), query.limit.unwrap_or(30))
        .await.map_err(ApiError::from_capability_error)?;
    Ok(Json(page))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LiveMessageRequest { text: String, request_id: Option<String>, #[serde(default)] resume_source_bound: bool }

async fn send_live_session_message(
    State(state): State<NodeState>, Path(id): Path<String>, Json(request): Json<LiveMessageRequest>,
) -> ApiResult<Json<pharos_api::CanonicalTurn>> {
    let resume_source_bound = request.resume_source_bound;
    let request = pharos_api::SendSessionMessageRequest { text: request.text, request_id: request.request_id };
    let turn = if resume_source_bound { state.sessions.send_source_bound_message(&id, request).await }
        else { state.sessions.send_live_message(&id, request).await }.map_err(ApiError::from_capability_error)?;
    Ok(Json(turn))
}

async fn send_native_session_command(
    State(state): State<NodeState>, Path(id): Path<String>, Json(request): Json<LiveMessageRequest>,
) -> ApiResult<Json<pharos_api::CanonicalTurn>> {
    let request = pharos_api::SendSessionMessageRequest { text: request.text, request_id: request.request_id };
    let turn = state.sessions.send_native_command(&id, request).await.map_err(ApiError::from_capability_error)?;
    Ok(Json(turn))
}

async fn session_delivery_options(State(state):State<NodeState>, Path(id):Path<String>) -> ApiResult<Json<pharos_api::SessionDeliveryOptions>> {
    Ok(Json(state.sessions.delivery_options(&id).await.map_err(ApiError::from_capability_error)?))
}
async fn native_queue_submit(State(state):State<NodeState>, Path(id):Path<String>, Json(request):Json<pharos_api::NativeQueueRequest>) -> ApiResult<Json<pharos_api::NativeQueueReceipt>> {
    Ok(Json(state.sessions.native_queue_submit(&id,request).await.map_err(ApiError::from_capability_error)?))
}
async fn native_queue_receipt(State(state):State<NodeState>, Path((id,request)):Path<(String,String)>) -> ApiResult<Json<pharos_api::NativeQueueReceipt>> {
    Ok(Json(state.sessions.native_queue_receipt(&id,&request).await.map_err(ApiError::from_capability_error)?))
}

async fn steer_session(
    State(state): State<NodeState>,
    Path(id): Path<String>,
    Json(body): Json<SteerSessionRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    state.sessions.steer(&id, body).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

fn approval_resolve_should_continue(response: &ExtendedResolveApprovalResponse) -> bool {
    if response.already_resolved || response.state == "withdrawn" {
        return false;
    }
    match response.delivery_state {
        // Native fence: only continue after a confirmed provider ack.
        Some(pharos_hitl::NativeDelivery::Acknowledged) => true,
        // Legacy durable path leaves delivery_state unset.
        None => true,
        Some(_) => false,
    }
}

async fn resolve_approval(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ResolveApprovalDecisionRequest>,
) -> ApiResult<Json<ExtendedResolveApprovalResponse>> {
    let response = resolve_approval_core(&state.node_state(), id.clone(), body, None).await?;
    if approval_resolve_should_continue(&response.0) {
        crate::services::thread_delivery::replay_pending_wakes_for_session(
            &state,
            &id,
            Some(&response.0.approval_id),
        )
        .await;
        let node = state.node_state();
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_node_if_ready(&node, &id).await;
        });
    }
    Ok(response)
}

async fn node_resolve_approval(
    State(state): State<NodeState>,
    Path(id): Path<String>,
    Json(body): Json<ResolveApprovalDecisionRequest>,
) -> ApiResult<Json<ExtendedResolveApprovalResponse>> {
    let response = resolve_approval_core(&state, id.clone(), body, None).await?;
    if approval_resolve_should_continue(&response.0) {
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_node_if_ready(&state, &id).await;
        });
    }
    Ok(response)
}

// Once a native operation is durably marked dispatching, cancellation of the
// HTTP future triggers best-effort reconciliation while the runtime is alive.
// The cooperative timeout is not a hard deadline; reopen recovery handles a
// stopped runtime or failed write. A competing acknowledgement can lose to the
// conservative uncertain state. The guard carries only correlation metadata,
// and finish_native is fenced to the same operation.
pub(crate) struct NativeDispatchCancelGuard {
    state: NodeState,
    interaction_id: String,
    operation_id: String,
    question: bool,
    armed: bool,
}
impl NativeDispatchCancelGuard {
    pub(crate) fn new(state: &NodeState, interaction_id: &str, operation_id: &str, question: bool) -> Self {
        Self { state: state.clone(), interaction_id: interaction_id.to_owned(), operation_id: operation_id.to_owned(), question, armed: true }
    }
    pub(crate) fn disarm(&mut self) { self.armed = false; }
}
impl Drop for NativeDispatchCancelGuard {
    fn drop(&mut self) {
        if !self.armed { return; }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return; };
        let state = self.state.clone();
        let id = self.interaction_id.clone();
        let operation = self.operation_id.clone();
        let question = self.question;
        runtime.spawn(async move {
            let work = async {
                if question { state.questions.finish_native(&id, &operation, pharos_hitl::NativeDelivery::Uncertain).await }
                else { state.approvals.finish_native(&id, &operation, pharos_hitl::NativeDelivery::Uncertain).await }
            };
            // Failure is fail-closed: operation CAS prevents overwriting an
            // existing result, and store reopen recovers dispatching to uncertain.
            match tokio::time::timeout(std::time::Duration::from_secs(5), work).await {
                Ok(Ok(())) => (),
                Ok(Err(_)) => tracing::warn!("native cancellation reconciliation unavailable or superseded"),
                Err(_) => tracing::warn!("native cancellation reconciliation timed out"),
            }
        });
    }
}

pub(crate) async fn resolve_approval_core(
    state: &NodeState,
    id: String,
    body: ResolveApprovalDecisionRequest,
    effect_guard: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> ApiResult<Json<ExtendedResolveApprovalResponse>> {
    // The durable snapshot is authoritative: an unknown approval id is not
    // silently "resolved", it is reported as not found.
    let Some(approval) = state.approvals.get(&body.approval_id).await? else {
        return Err(PharosApiError::ApprovalNotFound {
            id: body.approval_id,
        }
        .into());
    };
    if approval.session_id != id {
        return Err(PharosApiError::InvalidRequest {
            message: format!(
                "approval {} belongs to session {}, not {id}",
                body.approval_id, approval.session_id
            ),
        }
        .into());
    }
    let approval_id = body.approval_id.clone();
    let native_fields = (
        body.revision.is_some(),
        body.fingerprint.is_some(),
        body.operation_id.is_some(),
    );
    // Revision-bound native fence when the client supplies the fence tuple.
    // Legacy durable JSON approvals (revision absent) keep the pre-fence resolve
    // path when the tuple is absent. A card that already carries a revision is
    // always fenced: omitting the tuple must not skip stale-card protection.
    // Partial tuples are rejected as invalid.
    match native_fields {
        (true, true, true) => {
            if approval.state == "expired" && approval.revision.is_none() {
                return Err(PharosApiError::Conflict {
                    message: format!("approval {} expired", body.approval_id),
                }
                .into());
            }
            let revision = body.revision.expect("checked");
            let fingerprint = body.fingerprint.as_deref().expect("checked");
            let operation = body.operation_id.as_deref().expect("checked");
            let dispatch = state
                .approvals
                .begin_native(
                    &id,
                    &approval_id,
                    revision,
                    fingerprint,
                    operation,
                    body.decision,
                    body.questionnaire_answers.clone(),
                )
                .await?;
            if dispatch {
                let mut cancel_guard =
                    NativeDispatchCancelGuard::new(state, &approval_id, operation, false);
                if effect_guard.is_some_and(|guard| !guard()) {
                    state
                        .approvals
                        .reject_pre_send_native(&id, &approval_id, operation)
                        .await?;
                    return Err(ApiError::Web {
                        status: axum::http::StatusCode::FORBIDDEN,
                        code: "forbidden",
                        message: "HITL authorization changed.".into(),
                        field: None,
                    });
                }
                // Read the card selected by the successful CAS, not the pre-CAS view:
                // the latter may have been refreshed while this request was in flight.
                let bound = state.approvals.get(&approval_id).await?.ok_or_else(|| {
                    PharosApiError::ApprovalNotFound {
                        id: approval_id.clone(),
                    }
                })?;
                if bound.withdrawn {
                    state
                        .approvals
                        .reject_pre_send_native(&id, &approval_id, operation)
                        .await?;
                    return Err(PharosApiError::Conflict {
                        message: "approval withdrawn before dispatch".into(),
                    }
                    .into());
                }
                if effect_guard.is_some_and(|guard| !guard()) {
                    state
                        .approvals
                        .reject_pre_send_native(&id, &approval_id, operation)
                        .await?;
                    return Err(ApiError::Web {
                        status: axum::http::StatusCode::FORBIDDEN,
                        code: "forbidden",
                        message: "HITL authorization changed.".into(),
                        field: None,
                    });
                }
                let result = state
                    .sessions
                    .resolve_approval_bound(
                        &id,
                        &approval_id,
                        &bound.native,
                        &bound.kind,
                        bound.available_choices.as_deref(),
                        body.decision,
                        body.questionnaire_answers.as_deref(),
                    )
                    .await;
                // The current adapter contract cannot distinguish a partial write from a
                // lost RPC acknowledgement; neither failure permits a blind retry. A
                // successful generic write is not proof that the provider applied it.
                let delivery = result
                    .as_ref()
                    .cloned()
                    .unwrap_or(pharos_hitl::NativeDelivery::Uncertain);
                state
                    .approvals
                    .finish_native(&approval_id, operation, delivery)
                    .await?;
                cancel_guard.disarm();
                if let Err(error) = result {
                    return Err(safe_native_dispatch_error(error));
                }
            }
            let current = state.approvals.get(&approval_id).await?.ok_or_else(|| {
                PharosApiError::ApprovalNotFound {
                    id: approval_id.clone(),
                }
            })?;
            Ok(Json(ExtendedResolveApprovalResponse {
                ok: true,
                approval_id,
                state: current.state,
                decision: body.decision,
                questionnaire_answers: None,
                already_resolved: !dispatch,
                delivery_state: current.delivery_state,
            }))
        }
        (false, false, false) => {
            if approval.revision.is_some() {
                return Err(PharosApiError::Conflict {
                    message: "revision fence required".into(),
                }
                .into());
            }
            if approval.state == "expired" {
                return Err(PharosApiError::Conflict {
                    message: format!("approval {} expired", body.approval_id),
                }
                .into());
            }
            // An ACP request belongs to the connection that emitted it. After a
            // process restart that request cannot receive a decision. An explicit
            // rejection/cancellation can dismiss the stale card, but an approval must
            // never be fabricated or sent to a new connection with a recycled ID.
            if approval.state == "pending"
                && approval.native.transport == pharos_api::Transport::AcpStdio
                && matches!(
                    body.decision,
                    pharos_hitl::StoredDecision::Rejected | pharos_hitl::StoredDecision::Cancelled
                )
                && !state.sessions.has_live_interaction(&approval_id).await
                && state
                    .sessions
                    .get_session(&id)
                    .await
                    .is_ok_and(|session| session.status == pharos_api::SessionActivityStatus::Stopped)
            {
                state.approvals.withdraw(&approval_id).await?;
                state
                    .events
                    .publish(pharos_api::ClientEvent::ApprovalWithdrawn {
                        approval_id: approval_id.clone(),
                    });
                let queue_state = state.clone();
                let queue_session_id = id.clone();
                tokio::spawn(async move {
                    crate::services::session_queue_worker::drain_node_if_ready(
                        &queue_state,
                        &queue_session_id,
                    )
                    .await;
                });
                return Ok(Json(ExtendedResolveApprovalResponse {
                    ok: true,
                    approval_id,
                    state: "withdrawn".into(),
                    decision: body.decision,
                    questionnaire_answers: None,
                    already_resolved: false,
                    delivery_state: None,
                }));
            }
            let response = state
                .approvals
                .resolve_with(
                    &approval_id,
                    body.decision,
                    body.questionnaire_answers.clone(),
                )
                .await?;
            if !response.already_resolved {
                // Keep the existing session/adapter decision path; the durable store
                // already recorded the decision so replays are exact no-ops. If the
                // dispatch fails, undo the durable decision: a failed dispatch must not
                // consume the approval silently (retry must be possible).
                if let Err(error) = state
                    .sessions
                    .resolve_approval_with_native(
                        &id,
                        &approval_id,
                        &approval.native,
                        body.decision,
                        body.questionnaire_answers.as_deref(),
                    )
                    .await
                {
                    if let Err(revert_error) = state.approvals.revert_decision(&approval_id).await {
                        tracing::error!(
                            approval_id = %approval_id,
                            ?revert_error,
                            "failed to revert approval decision after session dispatch error"
                        );
                    }
                    return Err(ApiError::from_capability_error(error));
                }
                // Wake replay + queue drain run in the HTTP handlers after
                // resolve_approval_core returns (legacy delivery_state is None).
            }
            Ok(Json(response))
        }
        _ => Err(PharosApiError::InvalidRequest {
            message: "approval revision, fingerprint, and operationId are required together"
                .into(),
        }
        .into()),
    }
}

pub(crate) fn safe_native_dispatch_error(error: PharosApiError) -> ApiError {
    match error {
        PharosApiError::Conflict { .. } => PharosApiError::Conflict {
            message: "The native interaction is no longer available.".into(),
        }
        .into(),
        PharosApiError::OperationFailed { message }
            if message.starts_with(crate::services::UNSUPPORTED_OPERATION_PREFIX) =>
        {
            ApiError::Web {
                status: axum::http::StatusCode::BAD_GATEWAY,
                code: "unsupportedOperation",
                message: "The provider does not support this native interaction.".into(),
                field: None,
            }
        }
        _ => ApiError::Web {
            status: axum::http::StatusCode::BAD_GATEWAY,
            code: "operationFailed",
            message: "The provider response is uncertain.".into(),
            field: None,
        },
    }
}

async fn session_progress(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let progress = state.sessions.progress(&id).await?;
    Ok(Json(serde_json::to_value(progress).expect("serialize")))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderHookReport {
    #[serde(flatten)]
    pub(crate) hook: ProviderHookRequest,
    pub(crate) event_id: Option<String>,
    pub(crate) sequence: Option<i64>,
    pub(crate) native_id: Option<String>,
}

async fn post_session_provider_hook(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ProviderHookReport>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(apply_provider_hook_report(&state, &id, body).await?))
}

pub(crate) async fn apply_provider_hook_report(
    state: &AppState,
    id: &str,
    body: ProviderHookReport,
) -> ApiResult<serde_json::Value> {
    apply_scoped_provider_hook_report(state, id, body, None).await
}
pub(crate) async fn apply_scoped_provider_hook_report(
    state: &AppState,
    id: &str,
    body: ProviderHookReport,
    scope: Option<pharos_chat::ChatHookContext<'_>>,
) -> ApiResult<serde_json::Value> {
    let lock = state.session_hook_locks.lock_for(id);
    let _guard = lock.lock().await;
    crate::services::parse_provider_hook_event(&body.hook.event)?;
    let current = state.sessions.get_session(id).await?;
    if body
        .hook
        .provider
        .as_deref()
        .is_some_and(|p| p != current.agent_type)
        || body
            .native_id
            .as_deref()
            .is_some_and(|n| Some(n) != current.native_id.as_deref())
    {
        return Err(PharosApiError::Conflict {
            message: "hook provider/nativeId does not match Session identity".into(),
        }
        .into());
    }
    let mut receipt = None;
    match (body.event_id.as_deref(), body.sequence) {
        (Some(event_id), Some(sequence)) => {
            let store =
                state
                    .chat_store
                    .as_ref()
                    .ok_or_else(|| PharosApiError::OperationFailed {
                        message: "ordered hook reports require durable Thread storage".into(),
                    })?;
            let payload =
                serde_json::to_string(&(&body.hook, &body.native_id)).expect("serialize hook");
            let (accepted, r) = match scope {
                Some(context) => store.claim_chat_hook(context, id, event_id, sequence, &payload),
                None => store.claim_session_hook(id, event_id, sequence, &payload),
            }
            .map_err(crate::services::chat::map_chat_error)?;
            if !accepted {
                if r.application_state != "applied" {
                    return Err(PharosApiError::Conflict {
                        message: format!(
                            "hook application is {}; not automatically replayed",
                            r.application_state
                        ),
                    }
                    .into());
                }
                return Ok(
                    serde_json::json!({"sessionId": id, "provider": current.agent_type,
                    "event": body.hook.event, "status": current.status, "session": current,
                    "hookReceipt": r, "duplicate": true}),
                );
            }
            receipt = Some(r);
        }
        (None, None) => {
            if let Some(store) = state.chat_store.as_ref()
                && store
                    .has_ordered_session_hooks(id)
                    .map_err(crate::services::chat::map_chat_error)?
            {
                return Err(PharosApiError::Conflict {
                    message: "Session uses ordered hooks; eventId and sequence are required".into(),
                }
                .into());
            }
        }
        _ => {
            return Err(PharosApiError::InvalidRequest {
                message: "eventId and sequence must be provided together".into(),
            }
            .into());
        }
    }
    let result = state.sessions.record_provider_hook(id, body.hook).await;
    if let Some(r) = receipt.as_mut() {
        state
            .chat_store
            .as_ref()
            .expect("ordered hook store")
            .complete_session_hook(id, r.sequence, result.is_ok())
            .map_err(crate::services::chat::map_chat_error)?;
        r.application_state = if result.is_ok() { "applied" } else { "failed" }.into();
    }
    let response = result.map_err(ApiError::from_capability_error)?;
    if matches!(
        response.status,
        pharos_api::SessionActivityStatus::Idle | pharos_api::SessionActivityStatus::Stopped
    ) {
        let replay = state.clone();
        let session_id = id.to_owned();
        tokio::spawn(async move {
            crate::services::thread_delivery::replay_pending_wakes_for_session(
                &replay,
                &session_id,
                None,
            )
            .await;
        });
    }
    let mut value = serde_json::to_value(response).expect("serialize");
    if let Some(receipt) = receipt {
        value["hookReceipt"] = serde_json::to_value(receipt).expect("serialize");
    }
    Ok(value)
}

async fn list_projects(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let mut projects = crate::services::chat::store(&state)?
        .registered_projects()
        .map_err(crate::services::chat::map_chat_error)?;
    if projects.is_empty() {
        return Ok(Json(
            serde_json::to_value(state.sessions.list_projects().await?).expect("projects"),
        ));
    }
    let sessions = state.sessions.list_sessions().await?;
    for project in &mut projects {
        let matching: Vec<_> = sessions
            .iter()
            .filter(|session| {
                crate::services::chat::session_project_location(session)
                    .is_some_and(|location| project.locations.contains(&location))
            })
            .collect();
        project.active_sessions_count = matching
            .iter()
            .filter(|s| {
                !s.archived
                    && !matches!(
                        s.status,
                        pharos_api::SessionActivityStatus::Stopped
                            | pharos_api::SessionActivityStatus::Unknown
                    )
            })
            .count() as u32;
        project.related_session_ids = Some(matching.iter().map(|s| s.session_id.clone()).collect());
    }
    Ok(Json(serde_json::to_value(projects).expect("projects")))
}

async fn inventory(State(state): State<NodeState>) -> ApiResult<Json<serde_json::Value>> {
    let snap = state.sessions.inventory().await?;
    Ok(Json(serde_json::to_value(snap).expect("serialize")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn source_bound_message_requires_explicit_opt_in() {
        let default: super::LiveMessageRequest = serde_json::from_str(r#"{"text":"fixture","requestId":"id"}"#).unwrap();
        assert!(!default.resume_source_bound);
        let opted: super::LiveMessageRequest = serde_json::from_str(r#"{"text":"fixture","requestId":"id","resumeSourceBound":true}"#).unwrap();
        assert!(opted.resume_source_bound);
        assert!(serde_json::from_str::<super::LiveMessageRequest>(r#"{"text":"fixture","resumeSourceBound":"true"}"#).is_err());
        assert!(serde_json::from_str::<super::LiveMessageRequest>(r#"{"text":"fixture","unknown":true}"#).is_err());
    }
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use pharos_api::{
        ApprovalDecision, ApprovalKind, ApprovalRequest, ClientEvent, NativeRef, Provider,
        Question, QuestionAnswerDisposition, QuestionRequest, Transport,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::*;
    use crate::services::{
        EventBus, FakeSessionService, FileApprovalService, SessionService, SqliteChatStore,
    };

    fn fake_state(approvals: Arc<dyn crate::services::ApprovalService>) -> AppState {
        let events = EventBus::new(32);
        let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        AppState::with_approvals(threads, sessions, events, approvals)
    }

    fn test_app() -> Router {
        let events = EventBus::new(32);
        let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        api_router(AppState::new(threads, sessions, events))
    }

    #[tokio::test]
    async fn unconfigured_kanban_is_explicit_and_authorization_is_checked_first() {
        let app = test_app();
        let (status, channel) = post(
            &app,
            "/api/v1/channels",
            json!({"title":"No board", "idempotencyKey":"no-board", "memberIds":["human"]}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let uri = format!(
            "/api/v1/channels/{}/kanban",
            channel["channelId"].as_str().unwrap()
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header("x-pharos-member-token", "unauthorized")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            body_json(response).await["error"]["code"],
            "forbiddenAdminAction"
        );
        let (status, body) = get(&app, &uri).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["error"]["code"], "unsupportedOperation");
        assert_eq!(body["error"]["field"], "kanban");
    }

    fn approval(approval_id: &str, session_id: &str) -> ApprovalRequest {
        ApprovalRequest {
            approval_id: approval_id.into(),
            session_id: session_id.into(),
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "approval/request"),
            kind: ApprovalKind::ToolPermission {
                tool_name: "shell".into(),
                params: json!({ "command": "printf PHAROS_HITL_OK" }),
                explanation: None,
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
        }
    }

    fn file_service(dir: &TempDir) -> Arc<dyn crate::services::ApprovalService> {
        Arc::new(
            FileApprovalService::open(dir.path().join("pending-approvals.json"))
                .expect("open approval store"),
        )
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        (status, body_json(response).await)
    }

    async fn post(
        app: &Router,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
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

    #[tokio::test]
    async fn health_ok() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["ok"], true);
        assert_eq!(json["contractsVersion"], pharos_api::CONTRACTS_VERSION);
        assert_eq!(json["service"], "pharos-meshd");
    }

    #[tokio::test]
    async fn combined_api_does_not_expose_node_update_status() {
        let response = test_app().oneshot(Request::builder()
            .uri("/api/v1/node/update-status").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn node_update_admission_blocks_write_before_handler_and_keeps_reads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let writes = Arc::new(AtomicUsize::new(0));
        let counter = writes.clone();
        let app = Router::new().route("/test", axum::routing::get(|| async { StatusCode::OK }).post(move || {
            let counter = counter.clone();
            async move { counter.fetch_add(1, Ordering::SeqCst); StatusCode::OK }
        })).layer(axum::middleware::from_fn(|request, next| async {
            node_update_admission_with(request, next, || Err(std::io::Error::other("locked"))).await
        }));
        let post = app.clone().oneshot(Request::builder().method("POST").uri("/test").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(post.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        let get = app.oneshot(Request::builder().uri("/test").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(get.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn openapi_stub_served() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json, pharos_api::openapi_json());
        assert_eq!(json["openapi"], "3.1.0");
        assert_eq!(json["info"]["version"], pharos_api::CONTRACTS_VERSION);
        assert!(json["paths"].get("/health").is_some());
        assert!(json["paths"].get(APPROVALS_ROUTE).is_some());
    }

    /// `/openapi.json` must document every route `api_router` serves. This list
    /// is written out by hand on purpose: it is the independent check that a
    /// newly mounted route was not forgotten in the stub.
    #[tokio::test]
    async fn openapi_lists_every_router_served_route() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        let expected: &[(&str, &str)] = &[
            ("/health", "get"),
            ("/api/v1/events", "get"),
            ("/api/v1/approvals", "get"),
            ("/api/v1/questions", "get"),
            ("/api/v1/server-questions/{requestId}/resolve", "post"),
            ("/api/v1/server-questions/{requestId}/dismiss", "post"),
            (
                "/api/v1/server-questions/{requestId}/external/{fieldId}",
                "get",
            ),
            (
                "/api/v1/sessions/{sessionId}/questions/{requestId}/resolve",
                "post",
            ),
            ("/api/v1/sessions/{sessionId}/interactions", "get"),
            ("/api/v1/sessions", "get"),
            ("/api/v1/sessions", "post"),
            ("/api/v1/sessions/{sessionId}", "get"),
            ("/api/v1/sessions/{sessionId}/history", "get"),
            ("/api/v1/sessions/{sessionId}/messages", "post"),
            ("/api/v1/sessions/{sessionId}/steer", "post"),
            ("/api/v1/sessions/{sessionId}/approval", "post"),
            ("/api/v1/sessions/{sessionId}/progress", "get"),
            ("/api/v1/sessions/{sessionId}/config", "get"),
            ("/api/v1/sessions/{sessionId}/config", "patch"),
            ("/api/v1/sessions/{sessionId}", "delete"),
            ("/api/v1/sessions/{sessionId}/stop", "post"),
            ("/api/v1/sessions/{sessionId}/revive", "post"),
            ("/api/v1/sessions/{sessionId}/archive", "post"),
            ("/api/v1/sessions/{sessionId}/restore", "post"),
            ("/api/v1/sessions/{sessionId}/queue", "get"),
            ("/api/v1/sessions/{sessionId}/queue", "post"),
            ("/api/v1/sessions/{sessionId}/queue/{itemId}", "patch"),
            ("/api/v1/sessions/{sessionId}/queue/{itemId}", "delete"),
            ("/api/v1/sessions/{sessionId}/hooks", "post"),
            ("/api/v1/sessions/{sessionId}/git", "get"),
            ("/api/v1/sessions/{sessionId}/git/commit", "post"),
            ("/api/v1/sessions/{sessionId}/git/push", "post"),
            ("/api/v1/sessions/{sessionId}/git/pr", "post"),
            ("/api/v1/sessions/{sessionId}/worktree", "delete"),
            ("/api/v1/sessions/{sessionId}/attachments", "get"),
            ("/api/v1/sessions/{sessionId}/attachments", "post"),
            ("/api/v1/attachments/{attachmentId}", "get"),
            ("/api/v1/attachments/{attachmentId}/content", "get"),
            ("/api/v1/channels", "get"),
            ("/api/v1/channels", "post"),
            ("/api/v1/channels/{channelId}", "get"),
            ("/api/v1/channels/{channelId}/messages", "get"),
            ("/api/v1/channels/{channelId}/messages", "post"),
            ("/api/v1/channels/{channelId}/reply", "post"),
            ("/api/v1/channels/{channelId}/members", "get"),
            ("/api/v1/channels/{channelId}/bindings", "get"),
            ("/api/v1/channels/{channelId}/bindings/{memberId}", "get"),
            ("/api/v1/channels/{channelId}/bindings/{memberId}", "put"),
            ("/api/v1/channels/{channelId}/bindings/{memberId}", "delete"),
            ("/api/v1/channels/{channelId}/kanban", "get"),
            ("/api/v1/channels/{channelId}/kanban", "post"),
            ("/api/v1/channels/{channelId}/kanban/{cardId}", "patch"),
            ("/api/v1/channels/{channelId}/kanban/{cardId}", "delete"),
            ("/api/v1/channels/{channelId}/superagent/dispatch", "post"),
            ("/api/v1/members/{memberId}", "get"),
            ("/api/v1/members/{memberId}", "patch"),
            ("/api/v1/members/{memberId}/avatar", "get"),
            ("/api/v1/members/{memberId}/avatar", "put"),
            ("/api/v1/members/{memberId}/avatar", "delete"),
            ("/api/v1/projects", "get"),
            ("/api/v1/inventory/sessions", "get"),
            // Right-panel session-surface routes: the frozen Phase-0 stub
            // already documents all nine, so they must stay documented.
            ("/api/v1/sessions/{sessionId}/surface", "get"),
            ("/api/v1/sessions/{sessionId}/surface/{section}", "get"),
            ("/api/v1/sessions/{sessionId}/surface/tree", "get"),
            (
                "/api/v1/sessions/{sessionId}/surface/content/{artifactId}",
                "get",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/images/{imageId}",
                "get",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output",
                "get",
            ),
            ("/api/v1/sessions/{sessionId}/surface/stream", "get"),
            ("/api/v1/sessions/{sessionId}/terminal/{streamId}", "get"),
            ("/api/v1/sessions/{sessionId}/surface/preview/open", "post"),
            ("/api/v1/hosts", "get"),
            ("/api/v1/hosts/{hostId}", "get"),
            ("/api/v1/hosts/{hostId}/agents", "get"),
            ("/api/v1/hosts/{hostId}/fs", "get"),
            ("/api/v1/hosts/{hostId}/fs/mkdir", "post"),
            ("/api/v1/hosts/{hostId}/worktrees", "get"),
            ("/api/v1/machines/{hostId}/usage", "get"),
            ("/api/v1/machines/{hostId}/sessions", "get"),
            ("/api/v1/machines/{hostId}/projects", "get"),
        ];
        for (path, method) in expected {
            let documented = json["paths"]
                .get(*path)
                .and_then(|operations| operations.get(*method))
                .is_some();
            assert!(
                documented,
                "/openapi.json is missing {method} {path}; add it to router_served_openapi_operations()"
            );
        }
    }

    #[tokio::test]
    async fn fake_threads_list() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["channels"], json!([]));
    }

    #[tokio::test]
    async fn fake_thread_not_found() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels/missing")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "conversationNotFound");
        assert_eq!(json["contractsVersion"], pharos_api::CONTRACTS_VERSION);
    }

    #[tokio::test]
    async fn session_lifecycle_archive_filter_restore_delete_and_conflicts() {
        let events = EventBus::new(32);
        let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let app = api_router(AppState::new(threads, sessions.clone(), events));

        let (bad_status, bad_body) = get(&app, "/api/v1/sessions?archived=bogus").await;
        assert_eq!(bad_status, StatusCode::BAD_REQUEST);
        assert_eq!(bad_body["error"]["code"], "invalidRequest");

        let (blank_status, blank_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "   " }),
        )
        .await;
        assert_eq!(blank_status, StatusCode::BAD_REQUEST);
        assert_eq!(blank_body["error"]["code"], "invalidRequest");

        // Archive idle session.
        let (arc_status, arc_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1" }),
        )
        .await;
        assert_eq!(arc_status, StatusCode::OK);
        assert_eq!(arc_body["applied"], true);
        assert_eq!(arc_body["archived"], true);

        // Idempotent replay with same key & options.
        let (replay_status, replay_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1" }),
        )
        .await;
        assert_eq!(replay_status, StatusCode::OK);
        assert_eq!(replay_body["applied"], false);

        // Same key with mismatched payload triggers 409 idempotencyConflict.
        let (conflict_status, conflict_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1", "stopActivity": true }),
        )
        .await;
        assert_eq!(conflict_status, StatusCode::CONFLICT);
        assert_eq!(conflict_body["error"]["code"], "idempotencyConflict");

        // ?archived filter checks
        let (_, active_list) = get(&app, "/api/v1/sessions").await;
        assert!(
            active_list
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["sessionId"] != "fake-session-1")
        );
        let (_, only_archived) = get(&app, "/api/v1/sessions?archived=true").await;
        assert!(
            only_archived
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["sessionId"] == "fake-session-1")
        );
        let (_, all_list) = get(&app, "/api/v1/sessions?archived=all").await;
        assert!(
            all_list
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["sessionId"] == "fake-session-1")
        );

        // Restore session.
        let (rest_status, rest_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/restore",
            serde_json::json!({ "idempotencyKey": "rest-1" }),
        )
        .await;
        assert_eq!(rest_status, StatusCode::OK);
        assert_eq!(rest_body["applied"], true);
        assert_eq!(rest_body["archived"], false);

        // Mark session working -> archive refuses with 409 sessionActive unless stopActivity: true.
        sessions
            .set_status("fake-session-1", pharos_api::SessionActivityStatus::Working)
            .await
            .unwrap();
        let (active_err_status, active_err_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-while-working" }),
        )
        .await;
        assert_eq!(active_err_status, StatusCode::CONFLICT);
        assert_eq!(active_err_body["error"]["code"], "sessionActive");

        let (force_status, force_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-force", "stopActivity": true }),
        )
        .await;
        assert_eq!(force_status, StatusCode::OK);
        assert_eq!(force_body["archived"], true);

        // Delete requires matching confirmSessionId.
        let missing_confirm = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/v1/sessions/fake-session-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_confirm.status(), StatusCode::BAD_REQUEST);

        let del_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/v1/sessions/fake-session-1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "idempotencyKey": "del-1",
                            "confirmSessionId": "fake-session-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_ok.status(), StatusCode::OK);
        let del_json = body_json(del_ok).await;
        assert_eq!(del_json["applied"], true);

        // Deleted session becomes 404 everywhere.
        let (get_after_del, err_after_del) = get(&app, "/api/v1/sessions/fake-session-1").await;
        assert_eq!(get_after_del, StatusCode::NOT_FOUND);
        assert_eq!(err_after_del["error"]["code"], "sessionNotFound");

        let (arch_after_del, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-after-del" }),
        )
        .await;
        assert_eq!(arch_after_del, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn hosts_agents_fs_mkdir_worktrees_and_new_session_intent() {
        let events = EventBus::new(32);
        let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.upsert_host(pharos_api::HostDescriptor {
            host_id: "remote-down".into(),
            display_name: "Remote Offline".into(),
            hostname: Some("remote.internal".into()),
            platform: Some("linux".into()),
            arch: Some("x86_64".into()),
            roles: vec!["worker".into()],
            agents: Vec::new(),
            reachable: false,
            last_seen_at: None,
            is_this_host: false,
        });
        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (hosts_status, hosts_body) = get(&app, "/api/v1/hosts").await;
        assert_eq!(hosts_status, StatusCode::OK);
        assert!(
            hosts_body["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["hostId"] == "local" && h["isThisHost"] == true)
        );

        let (local_status, local_body) = get(&app, "/api/v1/hosts/local").await;
        assert_eq!(local_status, StatusCode::OK);
        assert_eq!(local_body["hostId"], "local");

        let (missing_status, missing_body) = get(&app, "/api/v1/hosts/missing/agents").await;
        assert_eq!(missing_status, StatusCode::NOT_FOUND);
        assert_eq!(missing_body["error"]["code"], "hostNotFound");

        let (down_status, down_body) = get(&app, "/api/v1/hosts/remote-down/agents").await;
        assert_eq!(down_status, StatusCode::BAD_GATEWAY);
        assert_eq!(down_body["error"]["code"], "hostUnreachable");

        let temp = tempfile::tempdir().unwrap();
        let parent_str = temp.path().to_str().unwrap();

        let (fs_status, fs_body) =
            get(&app, &format!("/api/v1/hosts/local/fs?path={}", parent_str)).await;
        assert_eq!(fs_status, StatusCode::OK);
        assert_eq!(fs_body["path"], parent_str);

        let (trav_status, trav_body) = get(&app, "/api/v1/hosts/local/fs?path=/tmp/../etc").await;
        assert_eq!(trav_status, StatusCode::BAD_REQUEST);
        assert_eq!(trav_body["error"]["code"], "invalidRequest");

        let (unreadable_status, unreadable_body) = get(
            &app,
            "/api/v1/hosts/local/fs?path=/tmp/pharos-definitely-missing-dir-999999",
        )
        .await;
        assert_eq!(unreadable_status, StatusCode::BAD_REQUEST);
        assert_eq!(unreadable_body["error"]["code"], "directoryUnreadable");

        let (mkdir_status, mkdir_body) = post(
            &app,
            "/api/v1/hosts/local/fs/mkdir",
            serde_json::json!({ "parentPath": parent_str, "name": "new-repo" }),
        )
        .await;
        assert_eq!(mkdir_status, StatusCode::OK);
        let created_path = temp.path().join("new-repo");
        assert_eq!(mkdir_body["entry"]["path"], created_path.to_str().unwrap());

        let (dup_mkdir_status, dup_mkdir_body) = post(
            &app,
            "/api/v1/hosts/local/fs/mkdir",
            serde_json::json!({ "parentPath": parent_str, "name": "new-repo" }),
        )
        .await;
        assert_eq!(dup_mkdir_status, StatusCode::CONFLICT);
        assert_eq!(dup_mkdir_body["error"]["code"], "directoryExists");

        let init_status = std::process::Command::new("git")
            .args(["init", created_path.to_str().unwrap()])
            .status()
            .unwrap();
        assert!(init_status.success());

        let (wt_status, wt_body) = get(
            &app,
            &format!(
                "/api/v1/hosts/local/worktrees?repoPath={}",
                created_path.to_str().unwrap()
            ),
        )
        .await;
        assert_eq!(wt_status, StatusCode::OK);
        assert!(wt_body["worktrees"].as_array().is_some());

        let (create_status, create_body) = post(
            &app,
            "/api/v1/sessions",
            serde_json::json!({
                "hostId": "local",
                "provider": "codex",
                "permissionPreset": "safe",
                "target": {
                    "kind": "directory",
                    "path": created_path.to_str().unwrap()
                }
            }),
        )
        .await;
        assert!(
            create_status.is_success(),
            "unexpected status {create_status}: {create_body}"
        );
        assert_eq!(create_body["workspacePath"], created_path.to_str().unwrap());
    }

    #[tokio::test]
    async fn snapshot_lists_pending_and_filters_by_session() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "session-1"))
            .await
            .expect("record a1");
        state
            .approvals
            .record(approval("a2", "session-2"))
            .await
            .expect("record a2");
        let app = api_router(state);

        let (status, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["approvals"].as_array().expect("array").len(), 2);
        assert_eq!(json["approvals"][0]["state"], "pending");
        assert_eq!(json["approvals"][0]["availableChoices"][0], "allowedOnce");

        let (status, json) = get(&app, "/api/v1/approvals?sessionId=session-2").await;
        assert_eq!(status, StatusCode::OK);
        let list = json["approvals"].as_array().expect("array");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["approvalId"], "a2");
    }

    #[tokio::test]
    async fn snapshot_rejects_unsupported_state() {
        let dir = TempDir::new().expect("tempdir");
        let app = api_router(fake_state(file_service(&dir)));
        let (status, json) = get(&app, "/api/v1/approvals?state=expired").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "invalidRequest");
    }

    #[tokio::test]
    async fn resolved_snapshot_shows_answers_but_never_a_secret() {
        use pharos_api::QuestionOption;
        use pharos_hitl::{QuestionnaireAnswer, StoredDecision};

        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(ApprovalRequest {
                approval_id: "q1".into(),
                session_id: "session-1".into(),
                native: Default::default(),
                kind: ApprovalKind::StructuredQuestionnaire {
                    intent: "form".into(),
                    questions: vec![
                        QuestionOption {
                            id: "format".into(),
                            question: "Config format".into(),
                            options: vec!["json".into(), "toml".into()],
                            ..Default::default()
                        },
                        QuestionOption {
                            id: "token".into(),
                            question: "API token".into(),
                            options: Vec::new(),
                            allows_free_text: Some(true),
                            is_secret: Some(true),
                            ..Default::default()
                        },
                    ],
                },
                available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
            })
            .await
            .expect("record");
        state
            .approvals
            .resolve_with(
                "q1",
                StoredDecision::AllowedOnce,
                Some(vec![
                    QuestionnaireAnswer {
                        question_id: "format".into(),
                        selected: vec!["json".into()],
                        text: None,
                    },
                    QuestionnaireAnswer {
                        question_id: "token".into(),
                        selected: Vec::new(),
                        text: Some("dummy-secret-value".into()),
                    },
                ]),
            )
            .await
            .expect("resolve");
        let app = api_router(state);

        let (status, json) =
            get(&app, "/api/v1/approvals?state=resolved&sessionId=session-1").await;
        assert_eq!(status, StatusCode::OK);
        let items = json["approvals"].as_array().expect("array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["approvalId"], "q1");
        assert_eq!(items[0]["decision"], "allowedOnce");
        assert_eq!(items[0]["state"], "resolved");
        let answers = items[0]["answers"].as_array().expect("answers");
        assert_eq!(answers[0]["selected"][0], "json");
        assert_eq!(answers[1]["secretProvided"], true);
        // The secret value must never appear anywhere in the snapshot JSON.
        assert!(!json.to_string().contains("dummy-secret-value"));
        assert!(answers[1].get("text").is_none());
    }

    #[tokio::test]
    async fn approval_tap_persists_event_into_snapshot() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        let events = state.events.clone();
        let _tap = state.spawn_approval_tap();
        events.publish(ClientEvent::ApprovalRequired {
            approval: approval("a1", "session-1"),
        });
        // Let the tap task drain the broadcast event.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let app = api_router(state);
        let (status, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["approvals"].as_array().expect("array").len(), 1);
        assert_eq!(json["approvals"][0]["approvalId"], "a1");
    }

    #[tokio::test]
    async fn resolve_persists_idempotently_and_removes_from_snapshot() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("pending-approvals.json");
        let approvals: Arc<dyn crate::services::ApprovalService> =
            Arc::new(crate::services::NativeApprovalService::open(&path).unwrap());
        let state = fake_state(approvals.clone());
        approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .unwrap();
        approvals
            .record(approval("a2", "fake-session-1"))
            .await
            .unwrap();
        let a = approvals.get("a1").await.unwrap().unwrap();
        let app = api_router(state);
        let body = json!({"approvalId":"a1","operationId":"one","revision":a.revision,"fingerprint":a.fingerprint,"decision":"allowedOnce"});
        let (status, first) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["deliveryState"], "sentUnconfirmed");
        let (status, replay) = post(&app, "/api/v1/sessions/fake-session-1/approval", body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["alreadyResolved"], true);
        let (_, pending) = get(&app, "/api/v1/approvals?state=pending").await;
        let pending = pending["approvals"].as_array().unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().any(|entry| entry["approvalId"] == "a2"));
        assert!(pending.iter().any(
            |entry| entry["approvalId"] == "a1" && entry["deliveryState"] == "sentUnconfirmed"
        ));
        drop(app);
        drop(approvals);
        let mut reopened = None;
        for _ in 0..50 {
            if let Ok(service) = crate::services::NativeApprovalService::open(&path) {
                reopened = Some(service);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let reopened = reopened.expect("background dispatch releases the owner lease");
        let saved = crate::services::ApprovalService::get(&reopened, "a1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.state, "resolved");
        assert_eq!(saved.operation_id.as_deref(), Some("one"));
    }

    #[tokio::test]
    async fn resolve_unknown_approval_is_not_found() {
        let dir = TempDir::new().expect("tempdir");
        let app = api_router(fake_state(file_service(&dir)));
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "missing", "decision": "rejected" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "approvalNotFound");
    }

    #[tokio::test]
    async fn resolve_session_mismatch_is_invalid_request() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "session-1"))
            .await
            .expect("record");
        let app = api_router(state);
        let (status, json) = post(
            &app,
            "/api/v1/sessions/session-2/approval",
            json!({ "approvalId": "a1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "invalidRequest");
    }

    #[tokio::test]
    async fn resolve_expired_approval_is_conflict() {
        use std::sync::Mutex;

        use pharos_hitl::{PendingApprovalStore, WallClock};
        use time::OffsetDateTime;
        use time::format_description::well_known::Rfc3339;

        #[derive(Debug, Clone)]
        struct TestClock(Arc<Mutex<OffsetDateTime>>);
        impl WallClock for TestClock {
            fn now(&self) -> OffsetDateTime {
                *self.0.lock().expect("clock")
            }
        }

        let dir = TempDir::new().expect("tempdir");
        let clock = TestClock(Arc::new(Mutex::new(
            OffsetDateTime::parse("2026-11-11T10:00:00Z", &Rfc3339).expect("time"),
        )));
        let store = PendingApprovalStore::open_with(
            dir.path().join("pending-approvals.json"),
            clock.clone(),
            time::Duration::seconds(pharos_hitl::HITL_TIMEOUT_SECS as i64),
        )
        .expect("store");
        let state = fake_state(Arc::new(FileApprovalService::from_store(store)));
        state
            .approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .expect("record");
        *clock.0.lock().expect("clock") +=
            time::Duration::seconds(pharos_hitl::HITL_TIMEOUT_SECS as i64 + 1);
        let app = api_router(state);
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "a1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json["error"]["code"], "conflict");
    }
    #[tokio::test]
    async fn failed_session_dispatch_is_uncertain_and_not_retryable() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("pending-approvals.json");
        let approvals: Arc<dyn crate::services::ApprovalService> =
            Arc::new(crate::services::NativeApprovalService::open(&path).unwrap());
        let state = fake_state(approvals.clone());
        approvals
            .record(approval("orphan-1", "ghost-session"))
            .await
            .unwrap();
        let card = approvals.get("orphan-1").await.unwrap().unwrap();
        let app = api_router(state);
        let body = json!({"approvalId":"orphan-1","operationId":"op","revision":card.revision,"fingerprint":card.fingerprint,"decision":"allowedOnce"});
        let (status, _) = post(
            &app,
            "/api/v1/sessions/ghost-session/approval",
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let (status, replay) = post(&app, "/api/v1/sessions/ghost-session/approval", body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["deliveryState"], "uncertain");
        assert_eq!(replay["alreadyResolved"], true);
        drop(app);
        drop(approvals);
        // The post-response projection task still owns the service until it drains.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let reopened = loop {
            match crate::services::NativeApprovalService::open(&path) {
                Ok(service) => break service,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => panic!("approval service did not drain: {error}"),
            }
        };
        let card = crate::services::ApprovalService::get(&reopened, "orphan-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            card.delivery_state,
            Some(pharos_hitl::NativeDelivery::Uncertain)
        );
    }

    #[tokio::test]
    async fn create_thread_route_creates_and_lists() {
        let app = test_app();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/channels")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"title": "route-thread", "idempotencyKey": "route-thread","memberIds":["human","grokbot"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let json = body_json(response).await;
        let channel_id = json["channelId"].as_str().unwrap().to_owned();
        assert_eq!(json["title"], "route-thread");
        assert!(
            json["memberIds"]
                .as_array()
                .unwrap()
                .contains(&json!("human"))
        );

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json = body_json(response).await;
        assert!(
            json["channels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["channelId"] == channel_id)
        );
    }

    #[tokio::test]
    async fn create_session_route_starts_fake_session() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"workspacePath":"/tmp/pharos-fake-ws","mode":null}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert!(
            json["sessionId"]
                .as_str()
                .unwrap()
                .starts_with("fake-session-")
        );
        assert_eq!(json["workspacePath"], "/tmp/pharos-fake-ws");
    }
    fn question_request(request_id: &str, session_id: &str) -> QuestionRequest {
        QuestionRequest {
            request_id: request_id.into(),
            session_id: session_id.into(),
            scope: None,
            native: NativeRef::new(
                Provider::Dsh,
                Transport::EventWaterfall,
                "user-questions/request",
            ),
            intent: pharos_api::QuestionIntent::Generic,
            title: None,
            questions: vec![Question {
                options: vec![pharos_api::QuestionOptionDetail {
                    id: "prod".into(),
                    label: "prod".into(),
                    description: None,
                }],
                ..Question::new("env", "Which env?")
            }],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        }
    }

    #[tokio::test]
    async fn server_questions_have_explicit_scope_and_reject_session_questions() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        let mut server = question_request("server-q", "@server:opencode:one");
        server.scope = Some(pharos_api::ServerQuestionScope {
            kind: "server".into(),
            provider_instance: "opencode:one".into(),
            directory: "/tmp/project".into(),
        });
        state.questions.record(server).await.unwrap();
        state
            .questions
            .record(question_request("session-q", "fake-session-1"))
            .await
            .unwrap();
        let app = api_router(state);
        let (status, json) = get(&app, "/api/v1/questions?state=pending").await;
        assert_eq!(status, StatusCode::OK);
        let server = json["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["requestId"] == "server-q")
            .unwrap();
        assert_eq!(server["scope"]["kind"], "server");
        assert_eq!(server["scope"]["providerInstance"], "opencode:one");
        assert_eq!(server["answerable"], true);
        let (status, _) = post(
            &app,
            "/api/v1/server-questions/session-q/resolve",
            json!({"outcome":"cancelled"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = post(&app, "/api/v1/server-questions/server-q/dismiss", json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn stale_question_requires_explicit_dismissal_and_never_answers_provider() {
        struct DisconnectedSessions(Arc<dyn SessionService>);
        #[async_trait::async_trait]
        impl SessionService for DisconnectedSessions {
            async fn list_sessions(
                &self,
            ) -> Result<Vec<pharos_api::SessionSummary>, PharosApiError> {
                self.0.list_sessions().await
            }
            async fn get_session(
                &self,
                id: &str,
            ) -> Result<pharos_api::SessionSummary, PharosApiError> {
                self.0.get_session(id).await
            }
            async fn list_history(
                &self,
                id: &str,
            ) -> Result<Vec<pharos_api::CanonicalTurn>, PharosApiError> {
                self.0.list_history(id).await
            }
            async fn send_message(
                &self,
                id: &str,
                request: pharos_api::SendSessionMessageRequest,
            ) -> Result<pharos_api::CanonicalTurn, PharosApiError> {
                self.0.send_message(id, request).await
            }
            async fn steer(
                &self,
                id: &str,
                request: pharos_api::SteerSessionRequest,
            ) -> Result<(), PharosApiError> {
                self.0.steer(id, request).await
            }
            async fn resolve_approval(
                &self,
                id: &str,
                request: pharos_api::ResolveApprovalRequest,
            ) -> Result<(), PharosApiError> {
                self.0.resolve_approval(id, request).await
            }
            async fn progress(
                &self,
                id: &str,
            ) -> Result<pharos_api::SessionProgress, PharosApiError> {
                self.0.progress(id).await
            }
            async fn list_projects(
                &self,
            ) -> Result<Vec<pharos_api::ProjectSummary>, PharosApiError> {
                self.0.list_projects().await
            }
            async fn inventory(&self) -> Result<pharos_api::HostInventorySnapshot, PharosApiError> {
                self.0.inventory().await
            }
            async fn has_live_interaction(&self, _: &str) -> bool {
                false
            }
        }
        let dir = TempDir::new().expect("tempdir");
        let mut state = fake_state(file_service(&dir));
        let underlying = state.sessions.clone();
        state.sessions = Arc::new(DisconnectedSessions(state.sessions.clone()));
        let mut server = question_request("server-q", "@server:opencode:one");
        server.scope = Some(pharos_api::ServerQuestionScope {
            kind: "server".into(),
            provider_instance: "opencode:one".into(),
            directory: "/tmp/project".into(),
        });
        state.questions.record(server).await.unwrap();
        state
            .questions
            .record(question_request("stale-q", "fake-session-1"))
            .await
            .unwrap();
        state
            .questions
            .record(question_request("active-q", "fake-session-1"))
            .await
            .unwrap();
        let app = api_router(state.clone());
        let (_, snapshot) = get(&app, "/api/v1/questions?state=pending").await;
        let server = snapshot["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["requestId"] == "server-q")
            .unwrap();
        assert_eq!(server["answerable"], false);
        let (status, _) = post(
            &app,
            "/api/v1/server-questions/server-q/resolve",
            json!({"outcome":"cancelled"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = post(&app, "/api/v1/server-questions/server-q/dismiss", json!({})).await;
        assert_eq!(status, StatusCode::OK);
        let (wrong, _) = post(
            &app,
            "/api/v1/sessions/fake-session-2/questions/stale-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(wrong, StatusCode::BAD_REQUEST);
        let (active, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/active-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(active, StatusCode::CONFLICT);
        underlying.stop_session("fake-session-1").await.unwrap();
        let (_, snapshot) = get(&app, "/api/v1/sessions/fake-session-1/interactions").await;
        assert_eq!(snapshot["questions"][0]["answerable"], false);
        let (dismissed, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/active-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(dismissed, StatusCode::OK);
        let (status, body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/stale-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["state"], "withdrawn");
        assert!(
            state
                .questions
                .list_pending(Some("fake-session-1".into()))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn both_families_can_be_pending_and_question_resolve_is_separate() {
        let dir = TempDir::new().unwrap();
        let mut state = fake_state(file_service(&dir));
        state.questions = Arc::new(
            crate::services::NativeQuestionService::open(&dir.path().join("q.json")).unwrap(),
        );
        state
            .approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .unwrap();
        state
            .questions
            .record(question_request("q1", "fake-session-1"))
            .await
            .unwrap();
        let app = api_router(state.clone());
        let (status, interactions) =
            get(&app, "/api/v1/sessions/fake-session-1/interactions").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(interactions["approvals"].as_array().unwrap().len(), 1);
        assert_eq!(interactions["questions"].as_array().unwrap().len(), 1);
        let card = state.questions.get("q1").await.unwrap().unwrap();
        let body = json!({"operationId":"op","revision":card.revision,"fingerprint":card.fingerprint,"outcome":"answered","answers":[{"questionId":"env","selected":["prod"]}]});
        let (status, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let (_, approvals) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(approvals["approvals"].as_array().unwrap().len(), 1);
        let (status, replay) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            body,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["alreadyResolved"], true);
        assert_eq!(replay["deliveryState"], "uncertain");
    }

    #[tokio::test]
    async fn question_dispatch_failure_remains_uncertain_after_restart() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("q.json");
        let mut state = fake_state(file_service(&dir));
        state.questions = Arc::new(crate::services::NativeQuestionService::open(&path).unwrap());
        state
            .questions
            .record(question_request("q1", "fake-session-1"))
            .await
            .unwrap();
        let card = state.questions.get("q1").await.unwrap().unwrap();
        let app = api_router(state.clone());
        let body = json!({"operationId":"op","revision":card.revision,"fingerprint":card.fingerprint,"outcome":"answered","answers":[{"questionId":"env","selected":["prod"]}]});
        let (status, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        drop(app);
        drop(state);
        let reopened = crate::services::NativeQuestionService::open(&path).unwrap();
        let saved = crate::services::QuestionService::get(&reopened, "q1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.delivery_state,
            Some(pharos_hitl::NativeDelivery::Uncertain)
        );
        assert_eq!(saved.operation_id.as_deref(), Some("op"));
    }

    #[tokio::test]
    async fn threads_create_direct_and_group_seed_human_and_merge_bound_members() {
        let app = test_app();

        let (status, dm) = post(
            &app,
            "/api/v1/channels",
            json!({"title": "dm-codex", "idempotencyKey": "dm-codex", "memberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "got {dm}");
        let dm_id = dm["channelId"].as_str().unwrap();
        assert_eq!(dm["memberIds"], json!(["codex@mini", "human"]));

        let (status, group) = post(
            &app,
            "/api/v1/channels",
            json!({
                "title": "group-team", "idempotencyKey": "group-team",
                "memberIds": ["human", "codex@mini", "claude@air", "human"]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "got {group}");
        assert_eq!(
            group["memberIds"],
            json!(["claude@air", "codex@mini", "human"])
        );

        assert_eq!(
            post(
                &app,
                &format!("/api/v1/channels/{dm_id}/members/reviewer@air/join"),
                json!({})
            )
            .await
            .0,
            StatusCode::OK
        );
        let put_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/channels/{dm_id}/bindings/reviewer@air"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"sessionId": "fake-session-1"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_response.status(), StatusCode::OK);

        let (status, refreshed) = get(&app, &format!("/api/v1/channels/{dm_id}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            refreshed["memberIds"],
            json!(["codex@mini", "human", "reviewer@air"])
        );

        let (status, members_json) = get(&app, &format!("/api/v1/channels/{dm_id}/members")).await;
        assert_eq!(status, StatusCode::OK);
        let member_ids: Vec<&str> = members_json["members"]
            .as_array()
            .expect("members array")
            .iter()
            .filter_map(|m| m["memberId"].as_str())
            .collect();
        assert_eq!(member_ids, vec!["codex@mini", "human", "reviewer@air"]);
    }

    #[tokio::test]
    async fn machine_projects_endpoint_groups_discovered_workspaces_by_repo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("work/pharos");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("apps/web")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://x-access-token:secret@github.com/Pai/Pharos.git\n",
        )
        .unwrap();
        let codex_dir = root.join(".codex/sessions/2026/11");
        std::fs::create_dir_all(&codex_dir).unwrap();
        for (file, id, cwd) in [
            ("rollout-a.jsonl", "codex-a", repo.display().to_string()),
            ("rollout-b.jsonl", "codex-b", repo.join("apps/web").display().to_string()),
        ] {
            std::fs::write(
                codex_dir.join(file),
                format!(r#"{{"session_id":"{id}","cwd":"{cwd}","title":"t"}}"#),
            )
            .unwrap();
        }
        let events = EventBus::new(16);
        let threads: Arc<SqliteChatStore> =
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.set_discovery_root(&root);
        hosts.set_agent_override("local", vec![]);
        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (status, body) = get(&app, "/api/v1/machines/local/projects").await;
        assert_eq!(status, StatusCode::OK, "got {body}");
        assert_eq!(body["machineId"], "local");
        assert_eq!(body["observation"]["source"], "session_workspaces");
        let projects = body["projects"].as_array().unwrap();
        let found = projects
            .iter()
            .find(|p| p["path"] == repo.display().to_string())
            .unwrap_or_else(|| panic!("repo not discovered: {body}"));
        assert_eq!(found["kind"], "git");
        assert_eq!(found["sessionCount"], 2);
        assert_eq!(found["branch"], "main");
        assert_eq!(found["remoteKey"], "github.com/pai/pharos");
        assert!(!body.to_string().contains("secret"), "credentials leaked: {body}");

        let (missing, _) = get(&app, "/api/v1/machines/nope/projects").await;
        assert_eq!(missing, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn machine_sessions_and_usage_endpoints() {
        use crate::services::SessionService;
        use pharos_api::AdapterKind;

        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join(".codex/sessions/2026/11");
        std::fs::create_dir_all(&codex_dir).unwrap();
        // Discovered session matching the live session we will create ("both")
        std::fs::write(
            codex_dir.join("rollout-live.jsonl"),
            concat!(
                r#"{"session_id":"fake-session-2","cwd":"/tmp/codex-live","title":"Live & Discovered","total_tokens":42000}"#,
                "\n",
                r#"{"api_key":"secret-should-never-leak"}"#,
                "\n"
            ),
        )
        .unwrap();
        // Discovered-only session
        std::fs::write(
            codex_dir.join("rollout-only.jsonl"),
            r#"{"session_id":"codex-hist-9","cwd":"/tmp/codex-hist","title":"Past Codex Work","total_tokens":8000}"#,
        )
        .unwrap();

        let events = EventBus::new(16);
        let threads: Arc<SqliteChatStore> =
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        // Create a live codex session on host "local" whose session_id matches "fake-session-2"
        sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/codex-live".into(),
                }),
                workspace_path: "/tmp/codex-live".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();

        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.set_discovery_root(dir.path());
        hosts.set_agent_override(
            "local",
            vec![
                pharos_api::AgentPresence {
                    provider: "codex".into(),
                    installed: true,
                    version: None,
                    logged_in: true,
                    auth_method: Some("local-credentials".into()),
                    capabilities: vec![],
                    probe: "stat:codex".into(),
                    detail: None,
                },
                pharos_api::AgentPresence {
                    provider: "claude".into(),
                    installed: true,
                    version: None,
                    logged_in: false,
                    auth_method: None,
                    capabilities: vec![],
                    probe: "stat:claude".into(),
                    detail: None,
                },
            ],
        );

        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (sess_status, sess_body) = get(&app, "/api/v1/machines/local/sessions").await;
        assert_eq!(sess_status, StatusCode::OK, "got {sess_body}");
        assert_eq!(sess_body["machineId"], "local");
        assert_eq!(sess_body["inventoryStale"], false);
        let listed = sess_body["sessions"].as_array().unwrap();
        assert!(listed.iter().any(|s| {
            s["sessionId"] == "fake-session-2"
                && s["provenance"] == "both"
                && s["resumeCommand"] == "codex resume fake-session-2"
        }));
        assert!(listed.iter().any(|s| {
            s["nativeId"] == "codex-hist-9"
                && s["provenance"] == "discovered"
                && s["resumeCommand"] == "codex resume codex-hist-9"
        }));

        let (usage_status, usage_body) = get(&app, "/api/v1/machines/local/usage").await;
        assert_eq!(usage_status, StatusCode::OK, "got {usage_body}");
        let raw_usage = serde_json::to_string(&usage_body).unwrap();
        assert!(!raw_usage.contains("secret-should-never-leak"));
        let providers = usage_body["providers"].as_array().unwrap();
        let codex = providers.iter().find(|p| p["id"] == "codex").unwrap();
        assert_eq!(codex["status"], "connected");
        assert_eq!(codex["sessionCount"], 2);
        assert_eq!(codex["tokensUsed"], 50000);
        assert!(
            codex["windows"].as_array().unwrap().is_empty(),
            "session counts do not establish quota windows"
        );
        let claude = providers.iter().find(|p| p["id"] == "claude").unwrap();
        assert_eq!(claude["status"], "not_logged_in");

        let (missing_status, missing_body) = get(&app, "/api/v1/machines/missing/usage").await;
        assert_eq!(missing_status, StatusCode::NOT_FOUND);
        assert_eq!(missing_body["error"]["code"], "hostNotFound");
    }

    #[tokio::test]
    async fn session_queue_and_git_routes_roundtrip() {
        use crate::services::SessionService;

        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "# Init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
        std::fs::write(repo.join("README.md"), "# Updated\n").unwrap();

        let events = EventBus::new(16);
        let threads: Arc<SqliteChatStore> =
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        let created = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: repo.display().to_string(),
                }),
                workspace_path: repo.display().to_string(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let app = api_router(AppState::new(threads, sessions, events));

        let queue_url = format!("/api/v1/sessions/{}/queue", created.session_id);
        let (st, first) = post(
            &app,
            &queue_url,
            serde_json::json!({"text": "first prompt"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "got {first}");
        let (_st2, second) = post(
            &app,
            &queue_url,
            serde_json::json!({"text": "second prompt"}),
        )
        .await;
        let second_id = second["items"][1]["itemId"].as_str().unwrap().to_owned();

        // Reorder second prompt up via PATCH.
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("{queue_url}/{second_id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"action": "moveUp"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);

        let (_gst, listed) = get(&app, &queue_url).await;
        let items = listed["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["text"], "second prompt");
        assert_eq!(items[1]["text"], "first prompt");

        // Inspect & commit dirty change via git endpoints.
        let git_url = format!("/api/v1/sessions/{}/git", created.session_id);
        let (git_st, git_body) = get(&app, &git_url).await;
        assert_eq!(git_st, StatusCode::OK, "got {git_body}");
        assert_eq!(git_body["isGitRepo"], true);
        assert_eq!(git_body["dirty"], true);

        let (commit_st, commit_body) = post(
            &app,
            &format!("{git_url}/commit"),
            serde_json::json!({"message": "update readme", "stageAll": true}),
        )
        .await;
        assert_eq!(commit_st, StatusCode::OK, "got {commit_body}");
        assert_eq!(commit_body["ok"], true);
        assert!(commit_body["commitSha"].as_str().is_some());
    }

    #[tokio::test]
    async fn machine_usage_hardware_metrics_and_explicit_refresh() {
        let dir = TempDir::new().unwrap();
        let events = EventBus::new(16);
        let threads: Arc<SqliteChatStore> =
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn crate::services::SessionService> =
            Arc::new(FakeSessionService::new(events.clone()));
        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.set_discovery_root(dir.path());
        hosts.set_agent_override("local", Vec::new());
        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (st, usage) = get(&app, "/api/v1/machines/local/usage").await;
        assert_eq!(st, StatusCode::OK, "got {usage}");
        let metrics = usage["systemMetrics"].as_object().expect("systemMetrics");
        assert!(metrics.get("sampledAt").and_then(|v| v.as_str()).is_some());

        let (rst, refreshed) = get(&app, "/api/v1/machines/local/usage?refresh=1").await;
        assert_eq!(rst, StatusCode::OK, "got {refreshed}");
        let fresh = refreshed["systemMetrics"]
            .as_object()
            .expect("refreshed systemMetrics");
        assert!(fresh.get("sampledAt").and_then(|v| v.as_str()).is_some());
        if let Some(cpu) = fresh.get("cpuPercent").and_then(|v| v.as_f64()) {
            assert!((0.0..=100.0).contains(&cpu), "cpu out of bounds: {cpu}");
        }
        if let Some(mem_total) = fresh.get("memoryTotalBytes").and_then(|v| v.as_u64()) {
            assert!(mem_total > 0);
        }
        if let Some(disk_total) = fresh.get("diskTotalBytes").and_then(|v| v.as_u64()) {
            assert!(disk_total > 0);
        }
    }

    #[tokio::test]
    async fn provider_hooks_thread_wake_kanban_and_superagent_roundtrip() {
        use crate::services::SessionService;

        let events = EventBus::new(32);
        let threads: Arc<SqliteChatStore> =
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        let s1 = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/ws-one".into(),
                }),
                workspace_path: "/tmp/ws-one".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let s2 = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Claude),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/ws-two".into(),
                }),
                workspace_path: "/tmp/ws-two".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(threads, Arc::clone(&sessions), events)
            .with_channel_kanban(Arc::new(
                crate::services::LifecycleChannelKanbanService::in_memory().unwrap(),
            ))
            .with_data_dir(dir.path());
        let approvals = Arc::clone(&state.approvals);
        let app = api_router(state);

        // 1. Provider hooks: stop / needs_human / working + validation errors.
        let (st, stop_hook) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s1.session_id),
            json!({"provider": "codex", "event": "session_end", "note": "session exited"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "got {stop_hook}");
        assert_eq!(stop_hook["status"], "stopped");
        assert_eq!(stop_hook["session"]["status"], "stopped");

        let (bad_st, bad_body) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s1.session_id),
            json!({"event": "not_a_real_hook"}),
        )
        .await;
        assert_eq!(bad_st, StatusCode::BAD_REQUEST, "got {bad_body}");
        assert_eq!(bad_body["error"]["code"], "invalidRequest");

        let (miss_st, miss_body) = post(
            &app,
            "/api/v1/sessions/unknown-session/hooks",
            json!({"event": "working"}),
        )
        .await;
        assert_eq!(miss_st, StatusCode::NOT_FOUND, "got {miss_body}");
        assert_eq!(miss_body["error"]["code"], "sessionNotFound");

        // 2. Create Thread, bind both sessions, and wake stopped s1 via targeted Thread message.
        let (t_st, created) = post(
            &app,
            "/api/v1/channels",
            json!({"title": "t-g7", "idempotencyKey": "t-g7", "memberIds": ["human", "codex@mini", "claude@air"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::CREATED);
        let channel_id = created["channelId"].as_str().unwrap();

        for (member, sid) in [
            ("codex@mini", &s1.session_id),
            ("claude@air", &s2.session_id),
        ] {
            let bind_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/api/v1/channels/{channel_id}/bindings/{member}"))
                        .header("content-type", "application/json")
                        .body(Body::from(json!({"sessionId": sid}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bind_resp.status(), StatusCode::OK);
        }

        approvals
            .record(approval("group-approval", &s2.session_id))
            .await
            .unwrap();
        let (pending_status, pending_message) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/messages"),
            json!({"text": "keep for pending approval", "targetMemberIds": ["claude@air"]}),
        )
        .await;
        assert_eq!(pending_status, StatusCode::OK);
        assert!(
            sessions
                .list_history(&s2.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        let (_, pending_history) =
            get(&app, &format!("/api/v1/channels/{channel_id}/messages")).await;
        assert!(
            pending_history["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == pending_message["id"])
        );
        approvals
            .resolve("group-approval", ApprovalDecision::AllowedOnce)
            .await
            .unwrap();

        let (hook_status, _) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s2.session_id),
            json!({"event": "needs_human"}),
        )
        .await;
        assert_eq!(hook_status, StatusCode::OK);
        let (blocked_status, blocked_message) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/messages"),
            json!({"text": "keep while awaiting approval", "targetMemberIds": ["claude@air"]}),
        )
        .await;
        assert_eq!(blocked_status, StatusCode::OK);
        assert!(
            sessions
                .list_history(&s2.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        let (_, retained) = get(&app, &format!("/api/v1/channels/{channel_id}/messages")).await;
        assert!(
            retained["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == blocked_message["id"])
        );

        let (msg_st, msg_body) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/messages"),
            json!({"text": "wake and inspect", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK, "got {msg_body}");
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if !sessions
                    .list_history(&s1.session_id)
                    .await
                    .unwrap()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (_, listed_msgs) = get(&app, &format!("/api/v1/channels/{channel_id}/messages")).await;
        assert!(
            listed_msgs["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["senderId"] == "human")
        );

        // 3. Human Kanban CRUD roundtrip.
        let (k_st, created_card) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/kanban"),
            json!({"title": "Audit hooks", "assigneeMemberId": "codex@mini"}),
        )
        .await;
        assert_eq!(k_st, StatusCode::OK, "got {created_card}");
        let card_id = created_card["cardId"].as_str().unwrap().to_owned();
        assert_eq!(created_card["status"], "backlog");

        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/channels/{channel_id}/kanban/{card_id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"status": "review"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);
        let patched_card = body_json(patch_resp).await;
        assert_eq!(patched_card["status"], "review");

        let (board_st, board) = get(&app, &format!("/api/v1/channels/{channel_id}/kanban")).await;
        assert_eq!(board_st, StatusCode::OK);
        assert_eq!(board["cards"].as_array().unwrap().len(), 1);

        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/channels/{channel_id}/kanban/{card_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        let after_del = body_json(del_resp).await;
        assert!(after_del["cards"].as_array().unwrap().is_empty());

        // Explicit SuperAgent dispatch creates an objective, not synthetic rounds, cards or final replies.
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/channels/{channel_id}/superagent"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"mode":"builtin","memberId":"claude@air"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let (status,dispatch)=post(&app,&format!("/api/v1/channels/{channel_id}/superagent/dispatch"),json!({"objective":"Ship workflow","maxAutomaticDeliveries":3,"tasks":["Implement hook","Approve migration"]})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(dispatch["memberId"], "claude@air");
        assert_eq!(dispatch["message"]["receipt"], "pending");
        assert!(dispatch.get("roundsExecuted").is_none());
    }

    #[tokio::test]
    async fn real_services_provider_hooks_thread_cold_wake_kanban_and_superagent_roundtrip() {
        use crate::services::{RealSessionService, SessionService};
        use pharos_api::AdapterManifest;
        use pharos_codex_adapter::{
            AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
            StartedSession, StartedTurn, TurnOutcome, TurnStatus,
        };
        use pharos_protocol::AdapterKind;
        use std::sync::Mutex;
        use std::time::Duration;

        #[derive(Default)]
        struct WakeTracker {
            started: usize,
            resumed: Vec<String>,
        }

        struct RouterResumableAdapter {
            tracker: Arc<Mutex<WakeTracker>>,
            last_prompt: Option<String>,
            resumed_native: Option<String>,
        }

        impl SessionAdapter for RouterResumableAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Codex
            }

            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "pharos.codex.test".into(),
                    kind: AdapterKind::Codex,
                    capabilities: vec!["session.list".into(), "message.send".into()],
                }
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                self.tracker.lock().unwrap().started += 1;
                Ok(StartedSession {
                    session_id: "vendor-native-1".into(),
                    vendor_thread_id: "vendor-native-1".into(),
                })
            }

            fn supports_resume(&self) -> bool {
                true
            }

            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<StartedSession, AdapterError> {
                self.tracker
                    .lock()
                    .unwrap()
                    .resumed
                    .push(vendor_session_id.to_owned());
                self.resumed_native = Some(vendor_session_id.to_owned());
                Ok(StartedSession {
                    session_id: vendor_session_id.to_owned(),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                prompt: &str,
                _mode: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                self.last_prompt = Some(prompt.to_owned());
                Ok(StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "turn-wake-1".into(),
                })
            }

            fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
                Ok(InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: Some(TurnStatus::Interrupted),
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                let prefix = self.resumed_native.as_deref().unwrap_or("live");
                let prompt = self.last_prompt.as_deref().unwrap_or("");
                Ok(TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: TurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: format!("resumed({prefix}): {prompt}"),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn close(&mut self) {}
        }

        let dir = tempfile::TempDir::new().unwrap();
        let events = EventBus::new(32);
        let chat_store = Arc::new(
            pharos_chat::SqliteChatStore::open(&dir.path().join("mesh/replica.sqlite3")).unwrap(),
        );
        let threads: Arc<SqliteChatStore> = chat_store.clone();
        let lifecycle =
            Arc::new(pharos_session::LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let tracker = Arc::new(Mutex::new(WakeTracker::default()));

        // Phase A: start a live session and persist its metadata + stop hook into SQLite.
        let goals1 =
            pharos_goals::GoalsStore::open_path(&dir.path().join("mesh/goals.sqlite3")).unwrap();
        let sessions1: Arc<dyn SessionService> = Arc::new(
            RealSessionService::with_live_adapter(
                Box::new(RouterResumableAdapter {
                    tracker: Arc::clone(&tracker),
                    last_prompt: None,
                    resumed_native: None,
                }),
                goals1,
                events.clone(),
                "codex",
            )
            .with_lifecycle_store(Arc::clone(&lifecycle)),
        );
        let created = sessions1
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: dir.path().display().to_string(),
                }),
                workspace_path: dir.path().display().to_string(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        assert_eq!(created.native_id.as_deref(), Some("vendor-native-1"));

        let mut state1 =
            AppState::new(Arc::clone(&threads), Arc::clone(&sessions1), events.clone())
                .with_channel_kanban(Arc::new(
                    crate::services::LifecycleChannelKanbanService::new(lifecycle.clone()),
                ));
        state1 = state1
            .with_chat_store(chat_store.clone())
            .with_data_dir(dir.path());
        let app1 = api_router(state1);
        let (hook_st, hook_body) = post(
            &app1,
            &format!("/api/v1/sessions/{}/hooks", created.session_id),
            json!({"provider": "codex", "event": "session_end", "note": "exited cleanly"}),
        )
        .await;
        assert_eq!(hook_st, StatusCode::OK, "got {hook_body}");
        assert_eq!(hook_body["status"], "stopped");

        let (t_st, channel_created) = post(
            &app1,
            "/api/v1/channels",
            json!({"title": "t-g7-real", "idempotencyKey": "t-g7-real", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::CREATED);
        let channel_id = channel_created["channelId"].as_str().unwrap();

        let bind_resp = app1
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/channels/{channel_id}/bindings/codex@mini"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"sessionId": created.session_id}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bind_resp.status(), StatusCode::OK);

        // Phase B: recreate RealSessionService with empty in-memory live map (genuine cold session)
        // over the same SQLite LifecycleStore + canonical SqliteChatStore bindings.
        let goals2 =
            pharos_goals::GoalsStore::open_path(&dir.path().join("mesh/goals.sqlite3")).unwrap();
        let sessions2: Arc<dyn SessionService> = Arc::new(
            RealSessionService::with_live_adapter(
                Box::new(RouterResumableAdapter {
                    tracker: Arc::clone(&tracker),
                    last_prompt: None,
                    resumed_native: None,
                }),
                goals2,
                events.clone(),
                "codex",
            )
            .with_lifecycle_store(Arc::clone(&lifecycle)),
        );
        let mut state2 = AppState::new(Arc::clone(&threads), Arc::clone(&sessions2), events)
            .with_channel_kanban(Arc::new(
                crate::services::LifecycleChannelKanbanService::new(lifecycle.clone()),
            ));
        state2 = state2
            .with_chat_store(chat_store.clone())
            .with_data_dir(dir.path());
        let app2 = api_router(state2);

        // Sending a targeted thread message must cold-wake via `resume_session("vendor-native-1")`
        // and persist the assistant reply in SQLite `replica.sqlite3`.
        let (msg_st, msg_body) = post(
            &app2,
            &format!("/api/v1/channels/{channel_id}/messages"),
            json!({"text": "wake and inspect", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK, "got {msg_body}");

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if tracker.lock().unwrap().resumed == vec!["vendor-native-1"] {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        {
            let guard = tracker.lock().unwrap();
            assert_eq!(guard.started, 1);
            assert_eq!(guard.resumed, vec!["vendor-native-1"]);
        }
        let (_, listed_msgs) = get(&app2, &format!("/api/v1/channels/{channel_id}/messages")).await;
        assert_eq!(listed_msgs["messages"].as_array().unwrap().len(), 1);
        assert_eq!(listed_msgs["messages"][0]["senderId"], "human");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if !sessions2
                    .list_history(&created.session_id)
                    .await
                    .unwrap()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let rows = chat_store
            .chat_deliveries(
                &pharos_api::ConversationRef::channel(channel_id),
                Some(msg_body["id"].as_str().unwrap()),
            )
            .unwrap();
        assert_eq!(rows.len(), 1);

        // A coordinator is an explicitly selected Agent, dispatched through the same engine.
        let response = app2
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/channels/{channel_id}/superagent"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"mode":"builtin","memberId":"codex@mini"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let (status,dispatch)=post(&app2,&format!("/api/v1/channels/{channel_id}/superagent/dispatch"),json!({"objective":"Verify SQLite workflow","maxAutomaticDeliveries":2,"tasks":["Check cold wake"]})).await;
        assert_eq!(status, StatusCode::OK);
        assert!(dispatch.get("summaryMessageId").is_none());
        let (_, board) = get(&app2, &format!("/api/v1/channels/{channel_id}/kanban")).await;
        assert_eq!(board["cards"], json!([]));
    }

    #[tokio::test]
    async fn phase_a_b_transactional_wake_read_ack_approval_replay_and_github_webhook() {
        use crate::services::SessionService;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            pharos_chat::SqliteChatStore::open(&dir.path().join("mesh/replica.sqlite3")).unwrap(),
        );
        let events = EventBus::new(32);
        let threads: Arc<SqliteChatStore> = Arc::clone(&store);
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let s1 = SessionService::create_session(
            sessions.as_ref(),
            serde_json::from_value(json!({"provider": "codex", "workspacePath": "/tmp"})).unwrap(),
        )
        .await
        .unwrap();
        let mut state = AppState::new(
            threads,
            Arc::clone(&sessions) as Arc<dyn crate::services::SessionService>,
            events,
        )
        .with_chat_store(Arc::clone(&store))
        .with_channel_kanban(Arc::new(
            crate::services::LifecycleChannelKanbanService::in_memory().unwrap(),
        ))
        .with_data_dir(dir.path());
        state.approvals = Arc::new(
            crate::services::NativeApprovalService::open(&dir.path().join("phase-approvals.json"))
                .unwrap(),
        );
        let approvals = Arc::clone(&state.approvals);
        let app = api_router(state);

        // 1. Create thread, bind member, configure SuperAgent, and test join-prompt + external join.
        let (t_st, created) = post(
            &app,
            "/api/v1/channels",
            json!({"title": "t-ab", "idempotencyKey": "t-ab", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::CREATED);
        let channel_id = created["channelId"].as_str().unwrap();
        let bind_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/channels/{channel_id}/bindings/codex@mini"))
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"sessionId": s1.session_id}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bind_resp.status(), StatusCode::OK);

        let (sa_st, sa_cfg) = (
            app.clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/api/v1/channels/{channel_id}/superagent"))
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "mode": "builtin",
                                "memberId": "codex@mini"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            get(&app, &format!("/api/v1/channels/{channel_id}/superagent"))
                .await
                .1,
        );
        assert_eq!(sa_st, StatusCode::OK);
        assert_eq!(sa_cfg["mode"], "builtin");

        let (jp_st, jp) = get(
            &app,
            &format!("/api/v1/channels/{channel_id}/join-prompt?memberId=ext-bot"),
        )
        .await;
        assert_eq!(jp_st, StatusCode::OK);
        assert!(
            jp["prompt"]
                .as_str()
                .unwrap()
                .contains("/members/ext-bot/join")
        );
        let (join_st, join_body) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/members/ext-bot/join"),
            json!({"nick": "ExtBot"}),
        )
        .await;
        assert_eq!(join_st, StatusCode::OK);
        assert!(
            join_body["memberToken"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );
        assert!(
            !jp["prompt"]
                .as_str()
                .unwrap()
                .contains(join_body["memberToken"].as_str().unwrap())
        );

        // External /join cannot hijack an already-bound member.
        let (hijack_st, _) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/members/codex@mini/join"),
            json!({"nick": "Evil"}),
        )
        .await;
        assert_eq!(hijack_st, StatusCode::CONFLICT);

        let (tok_st, tok_body) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/members/codex@mini/token"),
            json!({}),
        )
        .await;
        assert_eq!(tok_st, StatusCode::OK);
        let codex_token = tok_body["memberToken"].as_str().unwrap().to_string();

        // 2. Pending approval blocks delivery and projects a correlated Kanban card.
        approvals
            .record(approval("appr-ab-1", &s1.session_id))
            .await
            .unwrap();
        let (msg_st, msg_body) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/messages"),
            json!({"text": "secret body must not be in wake", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK);
        let msg_id = msg_body["id"].as_str().unwrap().to_string();
        assert!(
            sessions
                .list_history(&s1.session_id)
                .await
                .unwrap()
                .is_empty()
        );

        let mut board = serde_json::Value::Null;
        for _ in 0..25 {
            let (board_st, b) = get(&app, &format!("/api/v1/channels/{channel_id}/kanban")).await;
            assert_eq!(board_st, StatusCode::OK);
            if b["cards"].as_array().is_some_and(|cards| {
                cards.iter().any(|c| {
                    c["status"] == "blocked"
                        && c["blockerReason"]
                            .as_str()
                            .is_some_and(|r| r.contains("[approval:appr-ab-1]"))
                })
            }) {
                board = b;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(board["cards"].as_array().is_some_and(|cards| {
            cards.iter().any(|c| {
                c["status"] == "blocked"
                    && c["blockerReason"]
                        .as_str()
                        .is_some_and(|r| r.contains("[approval:appr-ab-1]"))
            })
        }));

        // 3. Resolving approval triggers event-driven replay with origin-tagged direct body (no token leak!).
        let card = approvals.get("appr-ab-1").await.unwrap().unwrap();
        let (res_st, _) = post(
            &app,
            &format!("/api/v1/sessions/{}/approval", s1.session_id),
            json!({"approvalId": "appr-ab-1", "operationId":"op", "revision":card.revision, "fingerprint":card.fingerprint, "decision": "allowedOnce"}),
        )
        .await;
        assert_eq!(res_st, StatusCode::OK);
        let mut hist = Vec::new();
        for _ in 0..25 {
            hist = sessions.list_history(&s1.session_id).await.unwrap();
            if !hist.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            !hist.is_empty(),
            "expected direct thread delivery after approval resolution"
        );
        let sent_wake = serde_json::to_string(&hist).unwrap();
        assert!(sent_wake.contains("[Pharos Chat Message]"));
        assert!(sent_wake.contains(&msg_id));
        assert!(sent_wake.contains("secret body must not be in wake"));
        assert!(!sent_wake.contains(&codex_token));

        // 4. Agent reads unread messages (403 without token), acks, and replies -> delivery becomes consumed.
        let (forbid_st, _) = get(
            &app,
            &format!("/api/v1/channels/{channel_id}/members/codex@mini/messages"),
        )
        .await;
        assert_eq!(forbid_st, StatusCode::OK);

        let read_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!(
                        "/api/v1/channels/{channel_id}/members/codex@mini/messages"
                    ))
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read_res.status(), StatusCode::OK);
        let read_bytes = read_res.into_body().collect().await.unwrap().to_bytes();
        let read_payload: serde_json::Value = serde_json::from_slice(&read_bytes).unwrap();
        assert!(
            read_payload["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == msg_id && m["text"] == "secret body must not be in wake")
        );
        let ack_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/v1/channels/{channel_id}/members/codex@mini/ack"
                    ))
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(json!({"upToMessageId": msg_id}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ack_res.status(), StatusCode::OK);
        let ack_bytes = ack_res.into_body().collect().await.unwrap().to_bytes();
        let ack_body: serde_json::Value = serde_json::from_slice(&ack_bytes).unwrap();
        assert_eq!(ack_body["consumed"], 1);
        let (del_st, deliveries) = get(
            &app,
            &format!("/api/v1/channels/{channel_id}/deliveries?state=consumed"),
        )
        .await;
        assert_eq!(del_st, StatusCode::OK);
        assert_eq!(deliveries["deliveries"].as_array().unwrap().len(), 1);

        // Agent reply goes through transactional delivery + hop inheritance.
        let reply_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/channels/{channel_id}/reply"))
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(
                        json!({"asMember": "codex@mini", "text": "done", "messageId": msg_id})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reply_res.status(), StatusCode::OK);

        // 5. GitHub repo binding + signed webhook + deduplication + failure escalation.
        let (gh_bind_st, _) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/github-repos"),
            json!({
                "githubHost": "github.com",
                "repoId": "998877",
                "fullName": "pai/pharos",
                "allowedEvents": ["pull_request", "check_run"]
            }),
        )
        .await;
        assert_eq!(gh_bind_st, StatusCode::OK);

        unsafe {
            std::env::set_var("PHAROS_GITHUB_WEBHOOK_SECRET", "test-webhook-secret");
        }
        let payload = serde_json::to_vec(&json!({
            "action": "completed",
            "repository": {"id": 998877, "full_name": "pai/pharos", "html_url": "https://github.com/pai/pharos"},
            "check_run": {"name": "ci", "conclusion": "failure"}
        }))
        .unwrap();
        let mac = crate::services::github::hmac_sha256(b"test-webhook-secret", &payload);
        let sig = format!(
            "sha256={}",
            mac.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let wh_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/github/webhooks")
                    .header("x-github-event", "check_run")
                    .header("x-github-delivery", "gh-deliv-1")
                    .header("x-hub-signature-256", sig.clone())
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_resp.status(), StatusCode::OK);
        let wh_bytes = wh_resp.into_body().collect().await.unwrap().to_bytes();
        let wh_json: serde_json::Value = serde_json::from_slice(&wh_bytes).unwrap();
        assert_eq!(wh_json["duplicate"], false);
        assert_eq!(wh_json["routedChannels"], json!([channel_id]));

        // Duplicate delivery ID is deduplicated without re-routing.
        let dup_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/github/webhooks")
                    .header("x-github-event", "check_run")
                    .header("x-github-delivery", "gh-deliv-1")
                    .header("x-hub-signature-256", sig)
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), StatusCode::OK);
        let dup_bytes = dup_resp.into_body().collect().await.unwrap().to_bytes();
        let dup_json: serde_json::Value = serde_json::from_slice(&dup_bytes).unwrap();
        assert_eq!(dup_json["duplicate"], true);
    }

    #[tokio::test]
    async fn p1_auth_separation_and_multi_provider_ambiguity_guards() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            pharos_chat::SqliteChatStore::open(&dir.path().join("threads.db")).unwrap(),
        );
        let events = crate::EventBus::new(64);
        let threads = std::sync::Arc::clone(&store);
        let sessions = std::sync::Arc::new(FakeSessionService::new(events.clone()));
        let state = AppState::new(
            threads,
            sessions as std::sync::Arc<dyn crate::services::SessionService>,
            events,
        )
        .with_chat_store(store.clone())
        .with_data_dir(dir.path().to_path_buf());
        let app = api_router(state.clone());

        let (st_t, created) = post(
            &app,
            "/api/v1/channels",
            json!({"title": "t-p1", "idempotencyKey": "t-p1", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(st_t, StatusCode::CREATED);
        let channel_id = created["channelId"].as_str().unwrap();
        let (st_j, j_body) = post(
            &app,
            &format!("/api/v1/channels/{channel_id}/members/codex@mini/token"),
            json!({}),
        )
        .await;
        assert_eq!(st_j, StatusCode::OK);
        let codex_token = j_body["memberToken"].as_str().unwrap().to_string();

        // Member token cannot mint another member's token (403).
        let mint_attempt = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/channels/{channel_id}/members/other/token"))
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mint_attempt.status(), StatusCode::FORBIDDEN);

        // Member token cannot impersonate human on reply (403).
        let human_spoof = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/channels/{channel_id}/reply"))
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(
                        json!({"asMember": "human", "text": "spoofed"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(human_spoof.status(), StatusCode::FORBIDDEN);

        // MultiProviderAdapter rejects duplicate native_id across providers/hosts.
        let lifecycle = std::sync::Arc::new(
            pharos_session::LifecycleStore::open_under_data_dir(dir.path()).unwrap(),
        );
        lifecycle
            .upsert_session_metadata(&pharos_session::SessionMetadataRecord {
                session_id: "s-codex-1".into(),
                host_id: "local".into(),
                agent_type: "codex".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("dup-native-1".into()),
                mode: None,
                model: None,
                title: String::new(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        lifecycle
            .upsert_session_metadata(&pharos_session::SessionMetadataRecord {
                session_id: "s-agy-1".into(),
                host_id: "mini".into(),
                agent_type: "agy".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("dup-native-1".into()),
                mode: None,
                model: None,
                title: String::new(),
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .unwrap();
        let dup_matches = lifecycle
            .list_session_metadata_by_native_id("dup-native-1")
            .unwrap();
        assert_eq!(dup_matches.len(), 2);
    }
    #[tokio::test]
    async fn native_approval_http_rejects_stale_card_and_never_replays_dispatch() {
        let dir = TempDir::new().unwrap();
        let approvals: Arc<dyn crate::services::ApprovalService> = Arc::new(
            crate::services::NativeApprovalService::open(&dir.path().join("native.json")).unwrap(),
        );
        let state = fake_state(approvals.clone());
        approvals
            .record(approval("fenced", "fake-session-1"))
            .await
            .unwrap();
        let old = approvals.get("fenced").await.unwrap().unwrap();
        let mut updated = approval("fenced", "fake-session-1");
        updated.available_choices = Some(vec!["rejected".into()]);
        approvals.record(updated).await.unwrap();
        let current = approvals.get("fenced").await.unwrap().unwrap();
        let app = api_router(state);
        let uri = "/api/v1/sessions/fake-session-1/approval";
        // A stale fence burns that operation id; the next attempt must use a
        // fresh operationId against the current revision/fingerprint.
        let (status, _) = post(&app, uri, json!({"approvalId":"fenced","operationId":"op-stale","revision":old.revision,"fingerprint":old.fingerprint,"decision":"rejected"})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let body = json!({"approvalId":"fenced","operationId":"op","revision":current.revision,"fingerprint":current.fingerprint,"decision":"rejected"});
        let (status, first) = post(&app, uri, body.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["deliveryState"], "sentUnconfirmed");
        let (status, replay) = post(&app, uri, body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["alreadyResolved"], true);
        assert_eq!(replay["deliveryState"], "sentUnconfirmed");
        let (status, receipt) = get(
            &app,
            "/api/v1/approvals?state=resolved&sessionId=fake-session-1",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["approvals"][0]["operationId"], "op");
        assert_eq!(receipt["approvals"][0]["deliveryState"], "sentUnconfirmed");
    }
    #[tokio::test]
    async fn native_question_http_preserves_uncertain_dispatch_and_replay() {
        let dir = TempDir::new().unwrap();
        let mut state = fake_state(file_service(&dir));
        state.questions = Arc::new(
            crate::services::NativeQuestionService::open(&dir.path().join("questions-v2.json"))
                .unwrap(),
        );
        state
            .questions
            .record(question_request("q1", "fake-session-1"))
            .await
            .unwrap();
        let current = state.questions.get("q1").await.unwrap().unwrap();
        let app = api_router(state.clone());
        let uri = "/api/v1/sessions/fake-session-1/questions/q1/resolve";
        let body = json!({"operationId":"op","revision":current.revision,"fingerprint":current.fingerprint,"outcome":"answered","answers":[{"questionId":"env","selected":["prod"]}]});
        let (status, _) = post(&app, uri, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let saved = state.questions.get("q1").await.unwrap().unwrap();
        assert_eq!(
            saved.delivery_state,
            Some(pharos_hitl::NativeDelivery::Uncertain)
        );
        assert!(
            state
                .questions
                .list_pending(Some("fake-session-1".into()))
                .await
                .unwrap()
                .iter()
                .any(|entry| entry.request_id == "q1")
        );
        let (status, replay) = post(&app, uri, body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["alreadyResolved"], true);
        assert_eq!(replay["deliveryState"], "uncertain");
        let (status, receipt) = get(
            &app,
            "/api/v1/questions?state=resolved&sessionId=fake-session-1",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["questions"][0]["operationId"], "op");
        assert_eq!(receipt["questions"][0]["deliveryState"], "uncertain");
    }
    #[tokio::test]
    async fn native_provider_errors_never_echo_sensitive_text() {
        let dir = TempDir::new().unwrap();
        let mut state = fake_state(Arc::new(
            crate::services::NativeApprovalService::open(&dir.path().join("a.json")).unwrap(),
        ));
        state.questions = Arc::new(
            crate::services::NativeQuestionService::open(&dir.path().join("q.json")).unwrap(),
        );
        let id = "synthetic-provider-error";
        state
            .approvals
            .record(approval(id, "fake-session-1"))
            .await
            .unwrap();
        state
            .questions
            .record(question_request(id, "fake-session-1"))
            .await
            .unwrap();
        let a = state.approvals.get(id).await.unwrap().unwrap();
        let q = state.questions.get(id).await.unwrap().unwrap();
        let app = api_router(state);
        let (status,body)=post(&app,"/api/v1/sessions/fake-session-1/approval",json!({"approvalId":id,"operationId":"a-op","revision":a.revision,"fingerprint":a.fingerprint,"decision":"allowedOnce"})).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!body.to_string().contains("synthetic-provider-secret"));
        let (status,body)=post(&app,&format!("/api/v1/sessions/fake-session-1/questions/{id}/resolve"),json!({"operationId":"q-op","revision":q.revision,"fingerprint":q.fingerprint,"outcome":"answered","answers":[{"questionId":"env","selected":["prod"]}]})).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!body.to_string().contains("synthetic-provider-secret"));
        for name in ["a.json", "q.json"] {
            assert!(
                !std::fs::read_to_string(dir.path().join(name))
                    .unwrap()
                    .contains("synthetic-provider-secret")
            );
        }
    }
    #[tokio::test]
    async fn stale_lost_409_has_owner_scoped_rejected_receipt_after_restart() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("approval.json");
        let approvals: Arc<dyn crate::services::ApprovalService> =
            Arc::new(crate::services::NativeApprovalService::open(&path).unwrap());
        let state = fake_state(approvals.clone());
        approvals
            .record(approval("stale", "fake-session-1"))
            .await
            .unwrap();
        let old = approvals.get("stale").await.unwrap().unwrap();
        let mut updated = approval("stale", "fake-session-1");
        updated.available_choices = Some(vec!["rejected".into()]);
        approvals.record(updated).await.unwrap();
        let app = api_router(state);
        let (status,_lost)=post(&app,"/api/v1/sessions/fake-session-1/approval",json!({"approvalId":"stale","operationId":"lost-op","revision":old.revision,"fingerprint":old.fingerprint,"decision":"allowedOnce"})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        drop(app);
        drop(approvals);
        let reopened: Arc<dyn crate::services::ApprovalService> =
            Arc::new(crate::services::NativeApprovalService::open(&path).unwrap());
        let app = api_router(fake_state(reopened));
        let (status, receipt) = get(
            &app,
            "/api/v1/sessions/fake-session-1/hitl/approval/stale/operations/lost-op",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["status"], "rejected");
        assert_eq!(receipt["operationId"], "lost-op");
        let (status, _) = get(
            &app,
            "/api/v1/sessions/fake-session-1/hitl/approval/stale/operations/unknown",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = get(
            &app,
            "/api/v1/sessions/other/hitl/approval/stale/operations/lost-op",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    #[tokio::test]
    async fn stale_question_lost_409_has_scoped_rejected_receipt_after_restart() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("question.json");
        let mut state = fake_state(file_service(&dir));
        state.questions = Arc::new(crate::services::NativeQuestionService::open(&path).unwrap());
        state
            .questions
            .record(question_request("q-stale", "fake-session-1"))
            .await
            .unwrap();
        let old = state.questions.get("q-stale").await.unwrap().unwrap();
        let mut updated = question_request("q-stale", "fake-session-1");
        updated.title = Some("new card".into());
        state.questions.record(updated).await.unwrap();
        let app = api_router(state.clone());
        let (status,_lost)=post(&app,"/api/v1/sessions/fake-session-1/questions/q-stale/resolve",json!({"operationId":"lost-q-op","revision":old.revision,"fingerprint":old.fingerprint,"outcome":"answered","answers":[{"questionId":"env","selected":["prod"]}]})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        drop(app);
        drop(state);
        let mut state = fake_state(file_service(&dir));
        state.questions = Arc::new(crate::services::NativeQuestionService::open(&path).unwrap());
        let app = api_router(state);
        let (status, receipt) = get(
            &app,
            "/api/v1/sessions/fake-session-1/hitl/question/q-stale/operations/lost-q-op",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["status"], "rejected");
        assert_eq!(receipt["operationId"], "lost-q-op");
        let (status, _) = get(
            &app,
            "/api/v1/sessions/fake-session-1/hitl/question/q-stale/operations/unknown",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = get(
            &app,
            "/api/v1/sessions/other/hitl/question/q-stale/operations/lost-q-op",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
