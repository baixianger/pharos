//! HTML-layer handlers for the rust/web-endpoints additions.
//!
//! Route registration lives in one block in [`crate::router::api_router`];
//! this module only contains the handlers. Every handler validates against the
//! real S1/S2 services before writing, and unsupported adapter capabilities
//! surface explicit errors (see [`crate::error::ApiError`]).
//!
//! Stores (bindings / member settings / attachments) are persisted by
//! [`crate::services`] under the Host data dir.

use crate::error::{ApiError, ApiResult};
use crate::services::{
    EnqueueSessionPromptRequest, MemberSettingsPatch, PatchSessionQueueItemRequest, StoreError,
};
use crate::state::{AppState, NodeState};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use pharos_api::{PharosApiError, SendSessionMessageRequest};
use serde::Deserialize;
use serde_json::{Value, json};

/// Hard cap for the JSON-encoded (base64) attachment payload: 10 MiB decoded.
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// Hard cap for a decoded avatar (512 KiB).
pub const MAX_AVATAR_BYTES: usize = 512 * 1024;
/// Maximum accepted JSON body (base64-encoded 10 MiB attachment + slack). The
/// handlers still enforce the decoded size limits; this only stops axum's
/// default 2 MiB extractor limit from answering 413 for valid uploads.
pub const MAX_ENCODED_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Upper bound for the encoded string itself, checked before decoding so a
/// hostile body cannot force a huge allocation.
fn max_encoded_len(decoded_max: usize) -> usize {
    // 4 encoded chars per 3 bytes, plus padding/slack.
    decoded_max / 3 * 4 + 8
}

/// `POST /api/v1/sessions/{id}/attachments` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAttachmentRequest {
    pub filename: String,
    pub content_type: String,
    pub data_base64: String,
}

/// `PUT /api/v1/members/{id}/avatar` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAvatarRequest {
    pub content_type: String,
    pub data_base64: String,
}

/// `POST /api/v1/sessions/{id}/messages` body: frozen request + optional
/// attachment references (superset; empty list is byte-identical to today).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendSessionMessageHttpRequest {
    pub text: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
}

/// Map a store error onto the HTTP contract: invalid input is a client error
/// (400), IO/corruption is an honest 502.
pub fn store_error(error: StoreError) -> ApiError {
    match error {
        StoreError::Invalid { message } => {
            ApiError::Contract(PharosApiError::InvalidRequest { message })
        }
        other => ApiError::Contract(PharosApiError::OperationFailed {
            message: other.to_string(),
        }),
    }
}

/// Strict standard base64 decoder (dependency-free).
///
/// Rejects a non-zero trailing bit count, characters outside the alphabet and
/// wrong/absent padding instead of returning silently truncated bytes.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err("base64 length must be a multiple of 4".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index + 1 == bytes.len() / 4;
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (position, &byte) in chunk.iter().enumerate() {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    // Padding is only valid at the end of the input.
                    if !last || position < 2 {
                        return Err("base64 padding in the middle of the input".to_string());
                    }
                    padding += 1;
                    continue;
                }
                _ => return Err(format!("invalid base64 character {:?}", byte as char)),
            };
            if padding > 0 {
                return Err("base64 padding must be trailing".to_string());
            }
            values[position] = value;
        }
        out.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            out.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding == 0 {
            out.push((values[2] << 6) | values[3]);
        }
    }
    Ok(out)
}

// --- scoped member validation ---------------------------------------------

/// Validate that `member` is acceptable as a chat member identity.
pub(crate) fn validate_member_name(member: &str) -> Result<(), ApiError> {
    let valid = !member.is_empty()
        && member.chars().count() <= 40
        && member
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '@' | '.'));
    if valid {
        Ok(())
    } else {
        Err(PharosApiError::InvalidRequest {
            message: format!("member name {member:?} must be 1..=40 chars of [A-Za-z0-9_@.-]"),
        }
        .into())
    }
}

// --- session configuration --------------------------------------------------

pub async fn get_session_config(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let view = state
        .sessions
        .session_config(&session_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(view)))
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PatchSessionConfigRequest {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

pub async fn patch_session_config(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Json(body): Json<PatchSessionConfigRequest>,
) -> ApiResult<Json<Value>> {
    let patch = crate::services::SessionConfigPatch {
        model: body.model,
        mode: body.mode,
        reasoning_effort: body.reasoning_effort,
    };
    if let Err(message) = patch.validate() {
        return Err(PharosApiError::InvalidRequest { message }.into());
    }
    let view = state
        .sessions
        .update_session_config(&session_id, patch)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(view)))
}

// --- stop / revive ----------------------------------------------------------

pub(crate) async fn interrupt_no_store(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(req).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}
pub async fn interrupt_request(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Json(body): Json<pharos_api::NodeInterruptRequest>,
) -> ApiResult<Json<Value>> {
    if session_id.is_empty()
        || session_id.len() > 128
        || session_id.chars().any(char::is_control)
        || !body.validate()
    {
        return Err(PharosApiError::InvalidRequest {
            message: "invalid request id".into(),
        }
        .into());
    }
    let result = state
        .sessions
        .interrupt_request(&session_id, &body.request_id, &body.interrupt_operation_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(result))
}
pub async fn interrupt_receipt(
    State(state): State<NodeState>,
    Path((session_id, operation_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    if [&session_id, &operation_id]
        .iter()
        .any(|v| v.is_empty() || v.len() > 128 || v.chars().any(char::is_control))
    {
        return Err(PharosApiError::InvalidRequest {
            message: "invalid operation id".into(),
        }
        .into());
    }
    Ok(Json(
        state
            .sessions
            .interrupt_receipt(&session_id, &operation_id)
            .await
            .map_err(ApiError::from_capability_error)?,
    ))
}
pub async fn request_receipt(
    State(state): State<NodeState>,
    Path((session_id, request_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    if request_id.is_empty() || request_id.len() > 128 {
        return Err(PharosApiError::InvalidRequest {
            message: "invalid request id".into(),
        }
        .into());
    }
    Ok(Json(
        state
            .sessions
            .request_receipt(&session_id, &request_id)
            .await
            .map_err(ApiError::from_capability_error)?,
    ))
}

pub async fn stop_session(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .stop_session(&session_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn revive_session(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .revive_session(&session_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleHttpBody {
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub stop_activity: bool,
    pub confirm_session_id: Option<String>,
}

fn resolve_lifecycle_idempotency_key(body: Option<&LifecycleHttpBody>) -> ApiResult<String> {
    static NEXT_KEY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    match body.and_then(|payload| payload.idempotency_key.as_deref()) {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Err(ApiError::invalid_request(
                    "idempotencyKey must be a non-empty string",
                ))
            } else {
                Ok(trimmed.to_string())
            }
        }
        None => {
            let seq = NEXT_KEY_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            Ok(format!("auto-{nanos}-{seq}"))
        }
    }
}

pub async fn archive_session(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    body: Option<Json<LifecycleHttpBody>>,
) -> ApiResult<Json<Value>> {
    let payload = body.map(|Json(inner)| inner).unwrap_or_default();
    let idempotency_key = resolve_lifecycle_idempotency_key(Some(&payload))?;
    let request = pharos_api::SessionLifecycleRequest {
        payload_version: pharos_api::LIFECYCLE_VERSION,
        session_id: session_id.clone(),
        action: pharos_api::SessionLifecycleAction::Archive,
        idempotency_key,
        stop_activity: payload.stop_activity,
        confirm_session_id: payload.confirm_session_id,
    };
    let response = state
        .sessions
        .archive_session(&session_id, request)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn restore_session(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    body: Option<Json<LifecycleHttpBody>>,
) -> ApiResult<Json<Value>> {
    let payload = body.map(|Json(inner)| inner).unwrap_or_default();
    let idempotency_key = resolve_lifecycle_idempotency_key(Some(&payload))?;
    let request = pharos_api::SessionLifecycleRequest {
        payload_version: pharos_api::LIFECYCLE_VERSION,
        session_id: session_id.clone(),
        action: pharos_api::SessionLifecycleAction::Restore,
        idempotency_key,
        stop_activity: false,
        confirm_session_id: payload.confirm_session_id,
    };
    let response = state
        .sessions
        .restore_session(&session_id, request)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn delete_session_route(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    body: Option<Json<LifecycleHttpBody>>,
) -> ApiResult<Json<Value>> {
    let payload = body.map(|Json(inner)| inner).unwrap_or_default();
    let idempotency_key = resolve_lifecycle_idempotency_key(Some(&payload))?;
    let confirmed = payload
        .confirm_session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::invalid_request(
                "confirmSessionId is required and must match the target sessionId",
            )
        })?;
    if confirmed != session_id {
        return Err(ApiError::invalid_request(
            "confirmSessionId does not match the target sessionId",
        ));
    }
    let request = pharos_api::SessionLifecycleRequest {
        payload_version: pharos_api::LIFECYCLE_VERSION,
        session_id: session_id.clone(),
        action: pharos_api::SessionLifecycleAction::Delete,
        idempotency_key,
        stop_activity: payload.stop_activity,
        confirm_session_id: Some(session_id.clone()),
    };
    let response = state
        .sessions
        .delete_session(&session_id, request)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

// --- attachments ------------------------------------------------------------

pub async fn list_session_attachments(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    state.sessions.get_session(&session_id).await?;
    let attachments = state
        .attachments
        .list_for_session(&session_id)
        .await
        .map_err(store_error)?;
    Ok(Json(json!({ "attachments": attachments })))
}

pub async fn upload_session_attachment(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Json(body): Json<UploadAttachmentRequest>,
) -> ApiResult<Json<Value>> {
    state.sessions.get_session(&session_id).await?;
    if body.data_base64.len() > max_encoded_len(MAX_ATTACHMENT_BYTES) {
        return Err(PharosApiError::InvalidRequest {
            message: format!("attachment exceeds the {MAX_ATTACHMENT_BYTES} byte limit"),
        }
        .into());
    }
    let bytes = decode_base64(&body.data_base64).map_err(|message| {
        ApiError::Contract(PharosApiError::InvalidRequest {
            message: format!("invalid base64 payload: {message}"),
        })
    })?;
    let metadata = state
        .attachments
        .create(
            &session_id,
            crate::services::UploadedAttachment {
                filename: body.filename,
                content_type: body.content_type,
                bytes,
            },
        )
        .await
        .map_err(store_error)?;
    Ok(Json(json!(metadata)))
}

pub async fn get_attachment(
    State(state): State<NodeState>,
    Path(attachment_id): Path<String>,
) -> ApiResult<Json<Value>> {
    match state
        .attachments
        .get(&attachment_id)
        .await
        .map_err(store_error)?
    {
        Some(metadata) => Ok(Json(json!(metadata))),
        None => Err(ApiError::attachment_not_found(&attachment_id)),
    }
}

pub async fn get_attachment_content(
    State(state): State<NodeState>,
    Path(attachment_id): Path<String>,
) -> ApiResult<Response> {
    let Some(metadata) = state
        .attachments
        .get(&attachment_id)
        .await
        .map_err(store_error)?
    else {
        return Err(ApiError::attachment_not_found(&attachment_id));
    };
    let Some(bytes) = state
        .attachments
        .read(&attachment_id)
        .await
        .map_err(store_error)?
    else {
        return Err(ApiError::attachment_not_found(&attachment_id));
    };
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, metadata.content_type)],
        bytes,
    )
        .into_response())
}

// --- member settings / avatars ---------------------------------------------

async fn settings_with_bindings(state: &AppState, member_id: &str) -> ApiResult<Value> {
    let settings = state.members.get(member_id).await.map_err(store_error)?;
    let mut value = json!(settings);
    value["bindings"] = json!(
        crate::services::chat::store(state)?
            .chat_bindings_for_member(member_id)
            .map_err(crate::services::chat::map_chat_error)?
    );
    Ok(value)
}

pub async fn get_member(
    State(state): State<AppState>,
    Path(member_id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(settings_with_bindings(&state, &member_id).await?))
}

pub async fn patch_member(
    State(state): State<AppState>,
    Path(member_id): Path<String>,
    Json(body): Json<MemberSettingsPatch>,
) -> ApiResult<Json<Value>> {
    state
        .members
        .patch(&member_id, body)
        .await
        .map_err(store_error)?;
    Ok(Json(settings_with_bindings(&state, &member_id).await?))
}

pub async fn put_member_avatar(
    State(state): State<AppState>,
    Path(member_id): Path<String>,
    Json(body): Json<UploadAvatarRequest>,
) -> ApiResult<Json<Value>> {
    if body.data_base64.len() > max_encoded_len(MAX_AVATAR_BYTES) {
        return Err(PharosApiError::InvalidRequest {
            message: format!("avatar exceeds the {MAX_AVATAR_BYTES} byte limit"),
        }
        .into());
    }
    let bytes = decode_base64(&body.data_base64).map_err(|message| {
        ApiError::Contract(PharosApiError::InvalidRequest {
            message: format!("invalid base64 payload: {message}"),
        })
    })?;
    state
        .members
        .put_avatar(&member_id, &body.content_type, bytes)
        .await
        .map_err(store_error)?;
    Ok(Json(settings_with_bindings(&state, &member_id).await?))
}

pub async fn get_member_avatar(
    State(state): State<AppState>,
    Path(member_id): Path<String>,
) -> ApiResult<Response> {
    let avatar = state
        .members
        .get_avatar(&member_id)
        .await
        .map_err(store_error)?;
    let Some(avatar) = avatar else {
        return Err(ApiError::attachment_not_found(&format!(
            "avatar of member {member_id}"
        )));
    };
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, avatar.content_type)],
        avatar.bytes,
    )
        .into_response())
}

pub async fn delete_member_avatar(
    State(state): State<AppState>,
    Path(member_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let removed = state
        .members
        .delete_avatar(&member_id)
        .await
        .map_err(store_error)?;
    if !removed {
        return Err(ApiError::attachment_not_found(&format!(
            "avatar of member {member_id}"
        )));
    }
    Ok(Json(json!({ "ok": true, "memberId": member_id })))
}

// --- session message send with attachment references ------------------------

async fn send_session_message_inner(
    state: &NodeState,
    session_id: &str,
    body: SendSessionMessageHttpRequest,
) -> ApiResult<serde_json::Value> {
    let request = SendSessionMessageRequest {
        text: body.text,
        request_id: body.request_id,
    };
    let turn = if body.attachment_ids.is_empty() {
        state
            .sessions
            .send_message(session_id, request)
            .await
            .map_err(ApiError::from_capability_error)?
    } else {
        // Every referenced attachment must exist and belong to this session.
        for attachment_id in &body.attachment_ids {
            let Some(metadata) = state
                .attachments
                .get(attachment_id)
                .await
                .map_err(store_error)?
            else {
                return Err(ApiError::attachment_not_found(attachment_id));
            };
            if metadata.session_id != session_id {
                return Err(PharosApiError::InvalidRequest {
                    message: format!(
                        "attachment {attachment_id} belongs to session {}, not {session_id}",
                        metadata.session_id
                    ),
                }
                .into());
            }
        }
        state
            .sessions
            .send_message_with_attachments(session_id, request, body.attachment_ids)
            .await
            .map_err(ApiError::from_capability_error)?
    };
    Ok(json!(turn))
}

pub async fn send_session_message_node(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Json(body): Json<SendSessionMessageHttpRequest>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        send_session_message_inner(&state, &session_id, body).await?,
    ))
}

pub async fn send_session_message(
    State(state): State<crate::AppState>,
    Path(session_id): Path<String>,
    Json(body): Json<SendSessionMessageHttpRequest>,
) -> ApiResult<Json<Value>> {
    let turn = send_session_message_inner(&state.node_state(), &session_id, body).await?;
    let replay = state.clone();
    let sid = session_id.clone();
    let node = state.node_state();
    tokio::spawn(async move {
        crate::services::thread_delivery::replay_pending_wakes_for_session(&replay, &sid, None)
            .await;
        crate::services::session_queue_worker::drain_node_if_ready(&node, &sid).await;
    });
    Ok(Json(turn))
}

// --- durable session follow-up queue (G6) -----------------------------------

pub async fn list_session_queue(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .list_session_queue(&session_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn enqueue_session_prompt(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Json(body): Json<EnqueueSessionPromptRequest>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .enqueue_session_prompt(&session_id, body)
        .await
        .map_err(ApiError::from_capability_error)?;
    let queue_state = state.clone();
    tokio::spawn(async move {
        crate::services::session_queue_worker::drain_node_if_ready(&queue_state, &session_id).await;
    });
    Ok(Json(json!(response)))
}

pub async fn update_session_queue_item(
    State(state): State<NodeState>,
    Path((session_id, item_id)): Path<(String, String)>,
    Json(body): Json<PatchSessionQueueItemRequest>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .update_session_queue_item(&session_id, &item_id, body)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn delete_session_queue_item(
    State(state): State<NodeState>,
    Path((session_id, item_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let response = state
        .sessions
        .delete_session_queue_item(&session_id, &item_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn drain_session_queue(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let lock = state.session_dispatch_lock(&session_id);
    let _guard = lock.lock().await;
    let response = state
        .sessions
        .drain_session_queue(&session_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(json!(response)))
}

pub async fn reconcile_session_queue_item(
    State(state): State<NodeState>,
    Path((session_id, item_id)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<Json<Value>> {
    let retry = match body.get("resolution").and_then(Value::as_str) {
        Some("retry") => true,
        Some("discard") => false,
        _ => {
            return Err(PharosApiError::InvalidRequest {
                message: "resolution must be retry or discard".into(),
            }
            .into());
        }
    };
    let response = state
        .sessions
        .reconcile_session_queue_item(&session_id, &item_id, retry)
        .await
        .map_err(ApiError::from_capability_error)?;
    let queue_state = state.clone();
    tokio::spawn(async move {
        if retry {
            crate::services::session_queue_worker::drain_node_after_explicit_retry(
                &queue_state,
                &session_id,
            )
            .await;
        } else {
            crate::services::session_queue_worker::drain_node_if_ready(&queue_state, &session_id)
                .await;
        }
    });
    Ok(Json(json!(response)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_known_vectors() {
        assert_eq!(decode_base64("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8h").unwrap(), b"hello!");
        assert_eq!(decode_base64("AAEC").unwrap(), vec![0u8, 1, 2]);
    }

    #[test]
    fn base64_rejects_invalid_input() {
        assert!(decode_base64("a").is_err());
        assert!(decode_base64("aGVsbG8").is_err(), "missing padding");
        assert!(decode_base64("aGVsbG8*").is_err(), "bad char");
        assert!(decode_base64("aG=sbG8=").is_err(), "padding in the middle");
        assert!(decode_base64("====").is_err());
    }

    #[test]
    fn encoded_size_guard_allows_limits() {
        let encoded = max_encoded_len(MAX_ATTACHMENT_BYTES);
        assert!(encoded >= MAX_ATTACHMENT_BYTES);
        assert!(max_encoded_len(MAX_AVATAR_BYTES) >= MAX_AVATAR_BYTES);
    }
}
