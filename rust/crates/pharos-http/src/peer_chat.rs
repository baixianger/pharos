//! Paired transport carries exact member capabilities; pairing grants no Chat rights.
use crate::{
    AppState,
    error::{ApiError, ApiResult},
    services::{chat, real_chat::RealChatService},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use pharos_chat::ChatService;
use pharos_mesh::{HostSessionFault, PeerChatFuture, PeerChatHandler, PeerDial, ReplicaHandle};
use pharos_protocol::peer_chat::{
    MemberCapability, PeerChatOperation, PeerChatRequest, PeerChatResponse,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock, Weak},
    time::Duration,
};

#[derive(Default)]
pub struct PeerChatHub {
    binding: OnceLock<(Arc<ReplicaHandle>, BTreeMap<String, PeerDial>)>,
}
impl PeerChatHub {
    pub(crate) fn install(
        &self,
        handle: Arc<ReplicaHandle>,
        peers: BTreeMap<String, PeerDial>,
    ) -> ApiResult<()> {
        self.binding
            .set((handle, peers))
            .map_err(|_| ApiError::backend_error("paired Chat transport already installed"))
    }
    async fn request(&self, request: PeerChatRequest) -> ApiResult<PeerChatResponse> {
        let (handle, peers) = self
            .binding
            .get()
            .ok_or_else(|| ApiError::backend_error("paired Chat transport unavailable"))?;
        let dial = peers.get(&request.host_device_id).ok_or_else(|| {
            ApiError::invalid_request("Chat owner is not a registered paired machine")
        })?;
        // A reply may have committed before a timeout: never retry here.
        handle.peer_chat_request(dial.clone(), request, Duration::from_secs(30)).await
            .map_err(|_| ApiError::backend_error("paired Chat request failed; outcome may be unknown; do not replay without a stable idempotency key"))
    }
}

pub struct ChatOwnerHandler {
    owner: String,
    state: Weak<AppState>,
}
impl ChatOwnerHandler {
    pub fn new(owner: String, state: &Arc<AppState>) -> Self {
        Self {
            owner,
            state: Arc::downgrade(state),
        }
    }
}
impl PeerChatHandler for ChatOwnerHandler {
    fn request(&self, request: PeerChatRequest) -> PeerChatFuture<'_> {
        Box::pin(async move {
            request
                .validate()
                .map_err(|e| HostSessionFault::InvalidRequest(e.into()))?;
            if request.host_device_id != self.owner {
                return Err(HostSessionFault::InvalidRequest(
                    "Chat request targets another owner".into(),
                ));
            }
            let state = self
                .state
                .upgrade()
                .ok_or_else(|| HostSessionFault::AdapterUnavailable("Chat owner closed".into()))?;
            let response = match execute_owner(&state, &request) {
                Ok(data) => (StatusCode::OK, Json(data)).into_response(),
                Err(error) => error.into_response(),
            };
            let status = response.status().as_u16();
            let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
                .await
                .map_err(|_| {
                    HostSessionFault::Internal("Chat response exceeds transport limit".into())
                })?;
            let data = serde_json::from_slice(&bytes)
                .map_err(|_| HostSessionFault::Internal("invalid Chat result".into()))?;
            Ok(PeerChatResponse {
                payload_version: 1,
                host_device_id: self.owner.clone(),
                conversation: request.conversation,
                status,
                data,
            })
        })
    }
}
fn execute_owner(state: &AppState, request: &PeerChatRequest) -> ApiResult<Value> {
    let store = chat::store(state)?;
    let scope = &request.conversation;
    // Unlike the local owner API, absence of a capability never means owner access.
    store
        .authenticate_chat_read_token(scope, request.capability.as_str())
        .map_err(chat::map_chat_error)?
        .ok_or_else(|| {
            chat::forbidden_member(
                "member capability is outside this conversation or no longer active",
            )
        })?;
    let encode = |value| {
        serde_json::to_value(value)
            .map_err(|_| ApiError::backend_error("Chat result encoding failed"))
    };
    match &request.operation {
        PeerChatOperation::Describe {} => match scope {
            pharos_api::ConversationRef::Channel { channel_id } => encode(json!(
                store
                    .get_channel(channel_id)
                    .map_err(chat::map_chat_error)?
            )),
            _ => encode(json!(
                store.get_thread(scope).map_err(chat::map_chat_error)?
            )),
        },
        PeerChatOperation::Messages { limit, since } => Ok(
            json!({"messages": store.list_messages(scope, limit.or(Some(200)), since.as_deref()).map_err(chat::map_chat_error)?}),
        ),
        PeerChatOperation::Context { query } => encode(json!(
            store
                .thread_context(scope, query.clone())
                .map_err(chat::map_chat_error)?
        )),
        PeerChatOperation::Reply { request: body } => {
            encode(json!(RealChatService::new(state).reply_member(
                scope,
                request.capability.as_str(),
                body.clone()
            )?))
        }
    }
}

/// Only these closed member operations defer authorization to the owning host.
pub fn is_scoped_relay_path(path: &str, method: &Method) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    let [
        "",
        "api",
        "v1",
        "peer-chat",
        owner,
        "channels",
        channel,
        rest @ ..,
    ] = parts.as_slice()
    else {
        return false;
    };
    if owner.is_empty() || channel.is_empty() {
        return false;
    }
    let suffix = match rest {
        ["threads", thread, suffix @ ..] if !thread.is_empty() => suffix,
        rest => rest,
    };
    match suffix {
        [] | ["messages"] => method == Method::GET,
        ["context"] => method == Method::GET && rest.len() == 3,
        ["reply"] => method == Method::POST,
        _ => false,
    }
}
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}",
            get(describe),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/messages",
            get(messages),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/reply",
            post(reply),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/threads/{threadId}",
            get(describe),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/threads/{threadId}/messages",
            get(messages),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/threads/{threadId}/context",
            get(context),
        )
        .route(
            "/api/v1/peer-chat/{ownerId}/channels/{channelId}/threads/{threadId}/reply",
            post(reply),
        )
}
async fn dispatch(
    state: AppState,
    path: HashMap<String, String>,
    headers: HeaderMap,
    operation: PeerChatOperation,
) -> ApiResult<impl IntoResponse> {
    let token = chat::member_token(&headers)?.ok_or_else(|| {
        chat::forbidden_member("scoped member capability required for paired Chat")
    })?;
    let capability = MemberCapability::new(token.to_owned()).map_err(chat::forbidden_member)?;
    let request = PeerChatRequest {
        payload_version: 1,
        host_device_id: path
            .get("ownerId")
            .cloned()
            .ok_or_else(|| ApiError::invalid_request("missing Chat owner"))?,
        conversation: crate::channel_routes::conversation(&path)?,
        capability,
        operation,
    };
    request.validate().map_err(ApiError::invalid_request)?;
    let response = state.peer_chat.request(request).await?;
    Ok((
        StatusCode::from_u16(response.status)
            .map_err(|_| ApiError::backend_error("invalid Chat status"))?,
        Json(response.data),
    ))
}
async fn describe(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    dispatch(state, path, headers, PeerChatOperation::Describe {}).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessagesQuery {
    limit: Option<u32>,
    since: Option<String>,
}
async fn messages(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    Query(query): Query<MessagesQuery>,
) -> ApiResult<impl IntoResponse> {
    dispatch(
        state,
        path,
        headers,
        PeerChatOperation::Messages {
            limit: query.limit,
            since: query.since,
        },
    )
    .await
}
async fn context(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    Query(query): Query<pharos_api::chat::ThreadContextQuery>,
) -> ApiResult<impl IntoResponse> {
    dispatch(state, path, headers, PeerChatOperation::Context { query }).await
}
async fn reply(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    headers: HeaderMap,
    chat::ChatJson(request): chat::ChatJson<pharos_api::ReplyChatMessageRequest>,
) -> ApiResult<impl IntoResponse> {
    dispatch(state, path, headers, PeerChatOperation::Reply { request }).await
}
