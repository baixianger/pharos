//! Channel and child adapters construct exact typed destinations at the boundary.
use crate::{
    AppState,
    error::{ApiError, ApiResult},
    services::{chat, real_chat::RealChatService},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{any, get, post},
};
use pharos_api::{
    ChannelSummary, ChatMessage, ConversationRef, CreateChannelRequest, CreateThreadRequest,
    ReplyChatMessageRequest, SendChatMessageRequest, ThreadSummary, UpdateChannelRequest,
    UpdateThreadRequest,
};
use pharos_chat::ChatService;
use serde_json::{Value, json};
use std::collections::HashMap;
pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(crate::chat_operations::routes())
        .route("/api/v1/threads", any(legacy_gone))
        .route("/api/v1/threads/{*legacy}", any(legacy_gone))
        .route("/api/v1/channels", get(list_channels).post(create_channel))
        .route(
            "/api/v1/channels/{channelId}",
            get(get_channel).patch(update_channel),
        )
        .route(
            "/api/v1/channels/{channelId}/messages",
            get(messages).post(send_message),
        )
        .route("/api/v1/channels/{channelId}/reply", post(reply_message))
        .route(
            "/api/v1/channels/{channelId}/threads",
            get(list_threads).post(create_thread),
        )
        .route(
            "/api/v1/channels/{channelId}/threads/{threadId}",
            get(get_thread).patch(update_thread),
        )
        .route(
            "/api/v1/channels/{channelId}/threads/{threadId}/messages",
            get(messages).post(send_message),
        )
        .route(
            "/api/v1/channels/{channelId}/threads/{threadId}/context",
            get(thread_context),
        )
        .route(
            "/api/v1/channels/{channelId}/threads/{threadId}/read-capabilities",
            post(read_capability),
        )
        .route(
            "/api/v1/channels/{channelId}/threads/{threadId}/reply",
            post(reply_message),
        )
}
pub async fn legacy_gone() -> (StatusCode, Json<Value>) {
    (
        StatusCode::GONE,
        Json(
            json!({"error":{"code":"legacyThreadsRouteRetired","message":"Upgrade clients: group conversations are Channels at /api/v1/channels; child Threads require both Channel and Thread IDs."},"contractsVersion":pharos_api::CONTRACTS_VERSION}),
        ),
    )
}
pub(crate) fn conversation(path: &HashMap<String, String>) -> ApiResult<ConversationRef> {
    let channel = path
        .get("channelId")
        .ok_or_else(|| ApiError::invalid_request("missing Channel ID"))?;
    Ok(match path.get("threadId") {
        Some(thread) => ConversationRef::thread(channel, thread),
        None => ConversationRef::channel(channel),
    })
}
async fn list_channels(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    Ok(Json(
        json!({"channels":chat::store(&state)?.list_channels().map_err(chat::map_chat_error)?}),
    ))
}
async fn create_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<CreateChannelRequest>,
) -> ApiResult<(StatusCode, Json<ChannelSummary>)> {
    chat::require_owner(&headers)?;
    let channel = chat::store(&state)?
        .create_channel(
            &body.title,
            &body.project_ids,
            &body.member_ids,
            &body.idempotency_key,
        )
        .map_err(chat::map_chat_error)?;
    state
        .events
        .publish(pharos_api::ClientEvent::ChannelUpdated {
            channel: channel.clone(),
        });
    Ok((StatusCode::CREATED, Json(channel)))
}
async fn get_channel(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
) -> ApiResult<Json<ChannelSummary>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    Ok(Json(
        chat::store(&state)?
            .get_channel(scope.channel_id())
            .map_err(chat::map_chat_error)?,
    ))
}
async fn update_channel(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<UpdateChannelRequest>,
) -> ApiResult<Json<ChannelSummary>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let channel = chat::store(&state)?
        .update_channel(
            scope.channel_id(),
            body.title.as_deref(),
            body.project_ids.as_deref(),
        )
        .map_err(chat::map_chat_error)?;
    state
        .events
        .publish(pharos_api::ClientEvent::ChannelUpdated {
            channel: channel.clone(),
        });
    Ok(Json(channel))
}
async fn list_threads(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    Ok(Json(
        json!({"threads":chat::store(&state)?.list_threads(scope.channel_id()).map_err(chat::map_chat_error)?}),
    ))
}
async fn create_thread(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<CreateThreadRequest>,
) -> ApiResult<(StatusCode, Json<ThreadSummary>)> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let thread = chat::store(&state)?
        .create_thread(
            scope.channel_id(),
            &body.title,
            body.root_message_id.as_deref(),
            &body.project_ids,
            &body.idempotency_key,
        )
        .map_err(chat::map_chat_error)?;
    state
        .events
        .publish(pharos_api::ClientEvent::ThreadUpdated {
            thread: thread.clone(),
        });
    Ok((StatusCode::CREATED, Json(thread)))
}
async fn get_thread(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
) -> ApiResult<Json<ThreadSummary>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    Ok(Json(
        chat::store(&state)?
            .get_thread(&scope)
            .map_err(chat::map_chat_error)?,
    ))
}
async fn update_thread(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<UpdateThreadRequest>,
) -> ApiResult<Json<ThreadSummary>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let store = chat::store(&state)?;
    store
        .patch_chat_thread(
            &scope,
            body.title.as_deref(),
            body.project_ids.as_deref(),
            body.status.as_deref(),
            body.default_assignee_member_id
                .as_ref()
                .map(|value| value.as_deref()),
        )
        .map_err(chat::map_chat_error)?;
    crate::chat_operations::publish_receipts(&state, &scope);
    let thread = store.get_thread(&scope).map_err(chat::map_chat_error)?;
    state
        .events
        .publish(pharos_api::ClientEvent::ThreadUpdated {
            thread: thread.clone(),
        });
    Ok(Json(thread))
}
async fn messages(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    Query(query): Query<crate::chat_operations::MessagesQuery>,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    Ok(Json(
        json!({"messages":chat::store(&state)?.list_messages(&scope,query.limit.or(Some(200)),query.since.as_deref()).map_err(chat::map_chat_error)?}),
    ))
}
async fn send_message(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<SendChatMessageRequest>,
) -> ApiResult<Json<ChatMessage>> {
    let scope = conversation(&path)?;
    let service = RealChatService::new(&state);
    Ok(Json(match chat::member_token(&headers)? {
        Some(token) => service.send_member(&scope, token, body)?,
        None => service.send_owner(&scope, body)?,
    }))
}
async fn reply_message(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<ReplyChatMessageRequest>,
) -> ApiResult<Json<ChatMessage>> {
    let scope = conversation(&path)?;
    let service = RealChatService::new(&state);
    Ok(Json(match chat::member_token(&headers)? {
        Some(token) => service.reply_member(&scope, token, body)?,
        None => service.reply_owner(&scope, body)?,
    }))
}

async fn read_capability(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<pharos_api::chat::ChildReadCapabilityRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let scope = conversation(&path)?;
    let token = chat::store(&state)?
        .issue_child_read_capability(&scope, &body.member_id, chat::member_token(&headers)?)
        .map_err(chat::map_chat_error)?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"conversation":scope,"memberId":body.member_id,"memberToken":token,"permission":"read","expiresInSeconds":3600}),
        ),
    ))
}

async fn thread_context(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    Query(query): Query<pharos_api::chat::ThreadContextQuery>,
) -> ApiResult<Json<pharos_api::chat::ThreadContextPage>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    Ok(Json(
        chat::store(&state)?
            .thread_context(&scope, query)
            .map_err(chat::map_chat_error)?,
    ))
}
