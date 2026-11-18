//! Shared HTTP seams; handlers never reconstruct conversation identity from titles.
use crate::{
    AppState,
    error::{ApiError, ApiResult},
};
use axum::http::{HeaderMap, StatusCode};
use pharos_chat::{ChatError, ConversationRef, SqliteChatStore, WakeDeliveryState};
use std::sync::Arc;
pub fn store(state: &AppState) -> ApiResult<Arc<SqliteChatStore>> {
    state
        .chat_store
        .clone()
        .ok_or_else(|| ApiError::backend_error("chat store is unavailable"))
}
pub fn map_chat_error(error: ChatError) -> ApiError {
    match error {
        ChatError::CapabilityRejected(message) => ApiError::Web {
            status: StatusCode::FORBIDDEN,
            code: "forbiddenMemberToken",
            message,
            field: None,
        },
        ChatError::NotFound(_) => ApiError::Web {
            status: StatusCode::NOT_FOUND,
            code: "conversationNotFound",
            message: "conversation or reference not found in this destination".into(),
            field: None,
        },
        ChatError::MemberNotFound(member) => ApiError::Web {
            status: StatusCode::BAD_REQUEST,
            code: "invalidRecipient",
            message: format!("member {member} is unavailable in this conversation"),
            field: Some("targetMemberIds".into()),
        },
        ChatError::Conflict(message) | ChatError::ReplyConflict(message) => {
            pharos_api::PharosApiError::Conflict { message }.into()
        }
        ChatError::InvalidRequest(message) => ApiError::invalid_request(message),
        ChatError::EmptyReply | ChatError::ReplyTargetMismatch => {
            ApiError::invalid_request("reply must reference this conversation")
        }
        ChatError::Store(message) => ApiError::backend_error(message),
    }
}
pub fn require_owner(headers: &HeaderMap) -> ApiResult<()> {
    if headers.contains_key("x-pharos-member-token") {
        return Err(ApiError::Web {
            status: StatusCode::FORBIDDEN,
            code: "forbiddenAdminAction",
            message: "a scoped member capability cannot administer a Channel or Thread".into(),
            field: None,
        });
    }
    Ok(())
}
pub fn member_token(headers: &HeaderMap) -> ApiResult<Option<&str>> {
    match headers.get("x-pharos-member-token") {
        None => Ok(None),
        Some(value) => value
            .to_str()
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Some)
            .ok_or_else(|| forbidden_member("valid scoped member capability required")),
    }
}
pub fn forbidden_member(message: &str) -> ApiError {
    ApiError::Web {
        status: StatusCode::FORBIDDEN,
        code: "forbiddenMemberToken",
        message: message.into(),
        field: None,
    }
}
pub fn require_read(
    state: &AppState,
    headers: &HeaderMap,
    scope: &ConversationRef,
) -> ApiResult<()> {
    if let Some(token) = member_token(headers)? {
        store(state)?
            .authenticate_chat_read_token(scope, token)
            .map_err(map_chat_error)?
            .ok_or_else(|| {
                forbidden_member(
                    "member capability is outside this conversation or no longer active",
                )
            })?;
    }
    Ok(())
}
pub fn publish_message(state: &AppState, message: &pharos_api::ChatMessage) {
    state
        .events
        .publish(pharos_api::ClientEvent::ChatMessageReceived {
            chat_message: message.clone(),
        });
}
pub fn dispatch_pending(state: &AppState, scope: &ConversationRef, message: &str) {
    let Ok(store) = store(state) else {
        return;
    };
    let Ok(rows) = store.chat_deliveries(scope, Some(message)) else {
        return;
    };
    let sessions: std::collections::HashSet<_> = rows
        .into_iter()
        .filter(|d| d.state == WakeDeliveryState::Pending)
        .map(|d| d.session_id)
        .collect();
    for session in sessions {
        let state = state.clone();
        tokio::spawn(async move {
            super::thread_delivery::replay_pending_wakes_for_session(&state, &session, None).await;
        });
    }
}

/// Keep malformed chat requests in the same redacted API error envelope.
pub struct ChatJson<T>(pub T);
impl<S, T> axum::extract::FromRequest<S> for ChatJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned,
{
    type Rejection = ApiError;
    async fn from_request(
        request: axum::extract::Request,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let axum::Json(body) = axum::Json::<T>::from_request(request, state)
            .await
            .map_err(|_| ApiError::invalid_request("invalid chat request body"))?;
        Ok(Self(body))
    }
}

/// Snapshot events carry authoritative unread/assignment state to other clients.
pub fn publish_scope(state: &AppState, scope: &ConversationRef) {
    use pharos_chat::ChatService;
    let Ok(store) = store(state) else {
        return;
    };
    if scope.thread_id().is_some() {
        if let Ok(thread) = store.get_thread(scope) {
            state
                .events
                .publish(pharos_api::ClientEvent::ThreadUpdated { thread });
        }
    } else if let Ok(channel) = store.get_channel(scope.channel_id()) {
        state
            .events
            .publish(pharos_api::ClientEvent::ChannelUpdated { channel });
    }
}
pub fn publish_scope_tree(state: &AppState, scope: &ConversationRef) {
    use pharos_chat::ChatService;
    publish_scope(state, scope);
    crate::chat_operations::publish_receipts(state, scope);
    if scope.thread_id().is_none()
        && let Ok(store) = store(state)
        && let Ok(children) = store.list_threads(scope.channel_id())
    {
        for child in children {
            let child = ConversationRef::thread(child.channel_id, child.thread_id);
            publish_scope(state, &child);
            crate::chat_operations::publish_receipts(state, &child);
        }
    }
}

/// The route identifies a remote owner; local paths are never substituted for it.
pub fn session_project_location(
    session: &pharos_api::SessionSummary,
) -> Option<pharos_api::ProjectLocation> {
    let (routed_host, _) = super::thread_delivery::split_session_host(&session.session_id);
    let host = if routed_host != "local" {
        routed_host
    } else {
        session.machine_id.as_str()
    };
    if host.trim().is_empty()
        || session.workspace_path.trim().is_empty()
        || !std::path::Path::new(&session.workspace_path).is_absolute()
    {
        return None;
    }
    Some(pharos_api::ProjectLocation {
        host_id: host.into(),
        path: session.workspace_path.clone(),
    })
}
