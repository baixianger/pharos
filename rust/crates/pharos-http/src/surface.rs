//! Right-panel session-surface HTTP + WebSocket routes (REPORT §5.5, Phase 2a).
//!
//! These routes are additive: the existing `/api/v1/events` pump, HITL routes and
//! session routes are untouched. Every handler delegates to
//! [`pharos_session::SurfaceHub`] (projection + durable [`SurfaceStore`] +
//! broadcasts); no vendor/adapter types appear here.
//!
//! Capability honesty is enforced by the hub and preserved in the HTTP mapping:
//! a hidden section is `404 sectionUnsupported` (or `404 previewUnsupported`),
//! never a fabricated body; a durable/projection failure is `500 backendError`.
//!
//! [`SurfaceStore`]: pharos_session::SurfaceStore

use std::collections::BTreeSet;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use pharos_api::{
    CommandOutputPage, FileTreePage, PharosApiError, PreviewOpenRequest, SurfaceSectionKind,
    SurfaceStreamFrame, TerminalStreamFrame,
};
use pharos_protocol::session_surface::{PreviewSection, SurfaceSections};
use pharos_session::SurfaceUpdateNotice;
use serde::Deserialize;
use tokio::sync::broadcast;

use crate::error::{ApiError, ApiResult};
use crate::services::encode_base64;
use crate::state::NodeState;

/// Maximum retained-terminal bytes carried by one `terminal.output` frame.
const TERMINAL_OUTPUT_CHUNK_BYTES: usize = 16 * 1024;

/// Optional host-provided authentication for a browser WebSocket upgrade.
/// The callback consumes the first-frame credential and must reject replay.
#[derive(Clone)]
pub struct StreamFirstFrameAuth(pub std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>);

pub(crate) async fn authenticate_stream(
    socket: &mut WebSocket,
    auth: Option<StreamFirstFrameAuth>,
) -> bool {
    let Some(auth) = auth else { return true };
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), socket.recv()).await;
    let Ok(Some(Ok(Message::Text(text)))) = frame else {
        return false;
    };
    if text.len() > 512 {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.len() != 2 || object.get("type").and_then(|v| v.as_str()) != Some("authenticate") {
        return false;
    }
    object
        .get("ticket")
        .and_then(|v| v.as_str())
        .is_some_and(|ticket| (auth.0)(ticket))
}

// ---------------------------------------------------------------------------
// Query strings
// ---------------------------------------------------------------------------

/// `GET …/surface?sections=terminal,plan` (comma list of wire section names).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceSnapshotQuery {
    #[serde(default)]
    pub sections: Option<String>,
}

/// `GET …/surface/tree?path=&depth=`.
///
/// Numbers are parsed by hand so malformed values answer the frozen
/// `400 invalidRequest` JSON envelope instead of an extractor rejection.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceTreeQuery {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub depth: Option<String>,
}

/// `GET …/surface/content/{artifactId}?as=content|diff`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SurfaceContentQuery {
    #[serde(default, rename = "as")]
    pub as_: Option<String>,
}

/// `GET …/surface/commands/{commandId}/output?offset=&limit=`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceCommandOutputQuery {
    #[serde(default)]
    pub offset: Option<String>,
    #[serde(default)]
    pub limit: Option<String>,
}

/// `WS …/surface/stream?sinceRevision=`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceStreamQuery {
    #[serde(default)]
    pub since_revision: Option<String>,
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

/// `GET /api/v1/sessions/{id}/surface` — union snapshot.
///
/// `?sections=` filters only the *payloads* (the capability list always stays
/// complete). `ETag: "surface-<revision>"`; a matching `If-None-Match` (quoted
/// value or bare revision) answers `304` with an empty body regardless of the
/// section filter.
pub async fn get_surface(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Query(query): Query<SurfaceSnapshotQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let requested = parse_sections_query(query.sections.as_deref())?;
    let Some(mut surface) = state
        .surfaces
        .snapshot(&session_id)
        .map_err(ApiError::from)?
    else {
        return Err(ApiError::surface_not_found(&session_id));
    };
    let etag = etag_for(surface.revision);
    if if_none_match_matches(&headers, surface.revision, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(
            ETAG,
            etag.parse::<HeaderValue>()
                .unwrap_or_else(|_| fallback_etag()),
        );
        return Ok(response);
    }
    if let Some(requested) = requested {
        retain_requested_sections(&mut surface.sections, &requested);
    }
    let mut response = Json(surface).into_response();
    response.headers_mut().insert(
        ETAG,
        etag.parse::<HeaderValue>()
            .unwrap_or_else(|_| fallback_etag()),
    );
    Ok(response)
}

/// `GET /api/v1/sessions/{id}/surface/{section}` — one section payload.
pub async fn get_surface_section(
    State(state): State<NodeState>,
    Path((session_id, section_name)): Path<(String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let kind = section_kind_by_name(&section_name)
        .ok_or_else(|| ApiError::unknown_section(&section_name, &all_section_names()))?;
    let payload = state
        .surfaces
        .section(&session_id, kind)
        .map_err(ApiError::from)?;
    Ok(Json(payload))
}

/// `GET /api/v1/sessions/{id}/surface/tree?path=&depth=` — lazy tree page.
pub async fn get_surface_tree(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Query(query): Query<SurfaceTreeQuery>,
) -> ApiResult<Json<FileTreePage>> {
    let depth = parse_u8_param(query.depth.as_deref(), "depth")?;
    let path = query
        .path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let page = state
        .surfaces
        .query_tree(&session_id, path, depth)
        .map_err(ApiError::from)?;
    Ok(Json(page))
}

/// `GET …/surface/content/{artifactId}?as=content|diff` — raw bytes / diff.
pub async fn get_surface_content(
    State(state): State<NodeState>,
    Path((session_id, artifact_id)): Path<(String, String)>,
    Query(query): Query<SurfaceContentQuery>,
) -> ApiResult<Response> {
    let as_diff = match query.as_.as_deref().map(str::trim) {
        None | Some("") | Some("content") => false,
        Some("diff") => true,
        Some(other) => {
            return Err(invalid_request(format!(
                "unsupported as={other:?} (expected content|diff)"
            )));
        }
    };
    let content = state
        .surfaces
        .content(&session_id, &artifact_id, as_diff)
        .map_err(ApiError::from)?;
    let disposition = format!(
        "inline; filename=\"{}\"",
        header_safe_basename(&content.path)
    );
    raw_bytes_response(content.bytes, &content.content_type, Some(disposition))
}

/// `GET …/surface/images/{imageId}` — raw image bytes with the captured MIME.
pub async fn get_surface_image(
    State(state): State<NodeState>,
    Path((session_id, image_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let image = state
        .surfaces
        .image(&session_id, &image_id)
        .map_err(ApiError::from)?;
    raw_bytes_response(image.bytes, &image.mime, None)
}

/// `GET …/surface/commands/{commandId}/output?offset=&limit=` — paged output.
pub async fn get_surface_command_output(
    State(state): State<NodeState>,
    Path((session_id, command_id)): Path<(String, String)>,
    Query(query): Query<SurfaceCommandOutputQuery>,
) -> ApiResult<Json<CommandOutputPage>> {
    let offset = parse_u64_param(query.offset.as_deref(), "offset")?;
    let limit = parse_u64_param(query.limit.as_deref(), "limit")?;
    let page = state
        .surfaces
        .command_output(&session_id, &command_id, offset, limit)
        .map_err(ApiError::from)?;
    Ok(Json(page))
}

/// `POST …/surface/preview/open` — open/read the provider preview section.
///
/// The body is optional (`PreviewOpenRequest::default()`); providers without a
/// preview channel answer `404 previewUnsupported`.
pub async fn open_surface_preview(
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<PreviewSection>> {
    let _request: PreviewOpenRequest = if body.is_empty() {
        PreviewOpenRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|error| invalid_request(format!("invalid preview request body: {error}")))?
    };
    let preview = state
        .surfaces
        .preview(&session_id)
        .map_err(ApiError::from)?;
    Ok(Json(preview))
}

// ---------------------------------------------------------------------------
// WebSocket handlers
// ---------------------------------------------------------------------------

/// `WS …/surface/stream?sinceRevision=` — ready + snapshot replay + deltas.
pub async fn surface_stream_ws(
    ws: WebSocketUpgrade,
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    Query(query): Query<SurfaceStreamQuery>,
    auth: Option<Extension<StreamFirstFrameAuth>>,
) -> ApiResult<Response> {
    let since_revision = parse_u64_param(query.since_revision.as_deref(), "sinceRevision")?;
    let ws = if auth.is_some() {
        ws.max_message_size(512)
    } else {
        ws
    };
    Ok(ws.on_upgrade(move |mut socket| async move {
        if authenticate_stream(&mut socket, auth.map(|Extension(auth)| auth)).await {
            surface_stream_loop(socket, state, session_id, since_revision).await;
        } else {
            let _ = socket
                .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                    code: 1008,
                    reason: "authentication failed".into(),
                })))
                .await;
        }
    }))
}

async fn surface_stream_loop(
    socket: WebSocket,
    state: NodeState,
    session_id: String,
    since_revision: Option<u64>,
) {
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE capturing the snapshot so no update can fall in between.
    let Ok(mut updates) = state.surfaces.subscribe_updates() else {
        send_surface_error(
            &mut sink,
            "backendError",
            "surface update channel unavailable",
        )
        .await;
        return;
    };
    let snapshot = match state.surfaces.snapshot(&session_id) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            send_surface_error(
                &mut sink,
                "surfaceNotFound",
                &format!("session {session_id} has no right-panel surface"),
            )
            .await;
            return;
        }
        Err(error) => {
            send_surface_error(&mut sink, "backendError", &error.to_string()).await;
            return;
        }
    };
    let revision = snapshot.revision;
    let ready = SurfaceStreamFrame::Ready {
        session_id: session_id.clone(),
        revision,
    };
    if !send_frame(&mut sink, &ready).await {
        return;
    }
    let replay = since_revision.is_none_or(|since| revision > since);
    if replay {
        let snapshot = SurfaceStreamFrame::Snapshot { surface: snapshot };
        if !send_frame(&mut sink, &snapshot).await {
            return;
        }
    }
    loop {
        tokio::select! {
            biased;
            client = stream.next() => {
                match client {
                    None | Some(Err(_)) => break,
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(Message::Ping(data))) => {
                        if sink.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    // Server→client pump only: client text is ignored.
                    Some(Ok(_)) => {}
                }
            }
            notice = updates.recv() => {
                match notice {
                    Ok(notice) if notice.session_id == session_id => {
                        let frame = updated_frame(notice);
                        if !send_frame(&mut sink, &frame).await {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            skipped,
                            "surface stream subscriber lagged; resending snapshot"
                        );
                        match state.surfaces.snapshot(&session_id) {
                            Ok(Some(surface)) => {
                                let frame = SurfaceStreamFrame::Snapshot { surface };
                                if !send_frame(&mut sink, &frame).await {
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

/// `WS …/terminal/{streamId}` — attach + retained replay + live output.
///
/// There is no PTY control channel in the adapters yet, so `input`/`resize`
/// client messages get an explicit `terminal.controlUnsupported` frame (and the
/// connection stays open); no bytes are ever echoed back as if accepted.
pub async fn terminal_ws(
    ws: WebSocketUpgrade,
    State(state): State<NodeState>,
    Path((session_id, stream_id)): Path<(String, String)>,
    auth: Option<Extension<StreamFirstFrameAuth>>,
) -> Response {
    let ws = if auth.is_some() {
        ws.max_message_size(512)
    } else {
        ws
    };
    ws.on_upgrade(move |mut socket| async move {
        if authenticate_stream(&mut socket, auth.map(|Extension(auth)| auth)).await {
            terminal_loop(socket, state, session_id, stream_id).await;
        } else {
            let _ = socket
                .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                    code: 1008,
                    reason: "authentication failed".into(),
                })))
                .await;
        }
    })
}

async fn terminal_loop(socket: WebSocket, state: NodeState, session_id: String, stream_id: String) {
    let (mut sink, mut stream) = socket.split();
    let snapshot = match state.surfaces.snapshot(&session_id) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            send_terminal_error(
                &mut sink,
                "surfaceNotFound",
                &format!("session {session_id} has no right-panel surface"),
            )
            .await;
            return;
        }
        Err(error) => {
            send_terminal_error(&mut sink, "backendError", &error.to_string()).await;
            return;
        }
    };
    // Subscribe BEFORE reading/replaying the retained ring buffer: bytes appended
    // between the read and the subscribe would otherwise be silently lost on
    // attach (never silently truncate).
    let Ok(mut terminal_updates) = state.surfaces.subscribe_terminal() else {
        send_terminal_error(
            &mut sink,
            "backendError",
            "terminal update channel unavailable",
        )
        .await;
        return;
    };
    let stored = match state.surfaces.store() {
        Some(store) => match store.read_terminal(&session_id, &stream_id) {
            Ok(stream) => stream,
            Err(error) => {
                send_terminal_error(&mut sink, "backendError", &error.to_string()).await;
                return;
            }
        },
        None => None,
    };
    let listed_in_section = snapshot.sections.terminal.as_ref().is_some_and(|terminal| {
        terminal
            .sessions
            .iter()
            .any(|session| session.id == stream_id)
    });
    if stored.is_none() && !listed_in_section {
        send_terminal_error(
            &mut sink,
            "surfaceNotFound",
            &format!("session {session_id} has no terminal stream {stream_id:?}"),
        )
        .await;
        return;
    }
    let (window_start, total_bytes, truncated) = match stored.as_ref() {
        Some(stored) => (stored.window_start, stored.total_bytes, stored.truncated),
        None => (0, 0, false),
    };
    let attached = TerminalStreamFrame::Attached {
        session_id: session_id.clone(),
        stream_id: stream_id.clone(),
        window_start,
        total_bytes,
        truncated,
    };
    if !send_frame(&mut sink, &attached).await {
        return;
    }
    if let Some(stored) = stored {
        let mut offset = stored.window_start;
        for chunk in stored.bytes.chunks(TERMINAL_OUTPUT_CHUNK_BYTES) {
            let frame = TerminalStreamFrame::Output {
                session_id: session_id.clone(),
                stream_id: stream_id.clone(),
                offset,
                chunk_base64: encode_base64(chunk),
            };
            if !send_frame(&mut sink, &frame).await {
                return;
            }
            offset = offset.saturating_add(chunk.len() as u64);
        }
    }
    loop {
        tokio::select! {
            biased;
            client = stream.next() => {
                match client {
                    None | Some(Err(_)) => break,
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(Message::Ping(data))) => {
                        if sink.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Some(frame) = control_unsupported_frame(
                            &session_id,
                            &stream_id,
                            text.as_str(),
                        ) && !send_frame(&mut sink, &frame).await
                        {
                            break;
                        }
                    }
                    Some(Ok(_)) => {}
                }
            }
            notice = terminal_updates.recv() => {
                match notice {
                    Ok(notice)
                        if notice.session_id == session_id
                            && notice.stream_id == stream_id =>
                    {
                        // `window_start` is the first *retained* byte; the logical
                        // offset of this chunk is `total_bytes - chunk.len()`
                        // (total_bytes is updated by the append before broadcast).
                        let offset = notice
                            .total_bytes
                            .saturating_sub(notice.chunk.len() as u64);
                        let frame = TerminalStreamFrame::Output {
                            session_id: notice.session_id,
                            stream_id: notice.stream_id,
                            offset,
                            chunk_base64: encode_base64(&notice.chunk),
                        };
                        if !send_frame(&mut sink, &frame).await {
                            break;
                        }
                    }
                    Ok(_) => {}
                    // Dropped notifications are continuation-safe: the client
                    // can re-attach and read the retained ring buffer.
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn updated_frame(notice: SurfaceUpdateNotice) -> SurfaceStreamFrame {
    SurfaceStreamFrame::Updated {
        session_id: notice.session_id,
        revision: notice.revision,
        sections: vec![notice.section],
    }
}

fn control_unsupported_frame(
    session_id: &str,
    stream_id: &str,
    text: &str,
) -> Option<TerminalStreamFrame> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let action = value.get("action")?.as_str()?;
    if !matches!(action, "input" | "resize") {
        return None;
    }
    Some(TerminalStreamFrame::ControlUnsupported {
        session_id: session_id.to_string(),
        stream_id: stream_id.to_string(),
        action: action.to_string(),
        message: "no PTY control channel is wired for this provider yet; \
                  input/resize are not forwarded"
            .to_string(),
    })
}

async fn send_frame(
    sink: &mut SplitSink<WebSocket, Message>,
    frame: &impl serde::Serialize,
) -> bool {
    match serde_json::to_string(frame) {
        Ok(payload) => sink.send(Message::Text(payload.into())).await.is_ok(),
        Err(error) => {
            tracing::warn!(?error, "failed to serialize surface WS frame");
            false
        }
    }
}

async fn send_surface_error(sink: &mut SplitSink<WebSocket, Message>, code: &str, message: &str) {
    let frame = SurfaceStreamFrame::Error {
        code: code.to_string(),
        message: message.to_string(),
    };
    let _ = send_frame(sink, &frame).await;
}

async fn send_terminal_error(sink: &mut SplitSink<WebSocket, Message>, code: &str, message: &str) {
    let frame = TerminalStreamFrame::Error {
        code: code.to_string(),
        message: message.to_string(),
    };
    let _ = send_frame(sink, &frame).await;
}

fn invalid_request(message: impl Into<String>) -> ApiError {
    ApiError::Contract(PharosApiError::InvalidRequest {
        message: message.into(),
    })
}

fn parse_u64_param(raw: Option<&str>, name: &str) -> ApiResult<Option<u64>> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) => value.parse::<u64>().map(Some).map_err(|_| {
            invalid_request(format!(
                "invalid {name} {value:?}: expected a non-negative integer"
            ))
        }),
    }
}

fn parse_u8_param(raw: Option<&str>, name: &str) -> ApiResult<Option<u8>> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) => value.parse::<u8>().map(Some).map_err(|_| {
            invalid_request(format!(
                "invalid {name} {value:?}: expected an integer in 0..=255"
            ))
        }),
    }
}

fn all_section_names() -> String {
    SurfaceSectionKind::all()
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn section_kind_by_name(name: &str) -> Option<SurfaceSectionKind> {
    SurfaceSectionKind::all()
        .iter()
        .copied()
        .find(|kind| kind.as_str() == name)
}

/// Parse the optional `?sections=` comma list. Empty/absent means "all";
/// an unknown wire name is an explicit `400 invalidRequest`.
fn parse_sections_query(raw: Option<&str>) -> ApiResult<Option<BTreeSet<SurfaceSectionKind>>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let mut requested = BTreeSet::new();
    for token in raw.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let kind = section_kind_by_name(token).ok_or_else(|| {
            let valid = all_section_names();
            invalid_request(format!(
                "unknown surface section {token:?}; expected one of: {valid}"
            ))
        })?;
        requested.insert(kind);
    }
    Ok(Some(requested))
}

/// Drop section payloads the client did not ask for. The capability list is
/// intentionally left complete (it is cheap and drives client gating).
fn retain_requested_sections(
    sections: &mut SurfaceSections,
    requested: &BTreeSet<SurfaceSectionKind>,
) {
    if !requested.contains(&SurfaceSectionKind::Chrome) {
        sections.chrome = None;
    }
    if !requested.contains(&SurfaceSectionKind::Terminal) {
        sections.terminal = None;
    }
    if !requested.contains(&SurfaceSectionKind::ProjectTree) {
        sections.project_tree = None;
    }
    if !requested.contains(&SurfaceSectionKind::Git) {
        sections.git = None;
    }
    if !requested.contains(&SurfaceSectionKind::Artifacts) {
        sections.artifacts = None;
    }
    if !requested.contains(&SurfaceSectionKind::Images) {
        sections.images = None;
    }
    if !requested.contains(&SurfaceSectionKind::Documents) {
        sections.documents = None;
    }
    if !requested.contains(&SurfaceSectionKind::Plan) {
        sections.plan = None;
    }
    if !requested.contains(&SurfaceSectionKind::Todos) {
        sections.todos = None;
    }
    if !requested.contains(&SurfaceSectionKind::Goal) {
        sections.goal = None;
    }
    if !requested.contains(&SurfaceSectionKind::ContextUsage) {
        sections.context_usage = None;
    }
    if !requested.contains(&SurfaceSectionKind::Cost) {
        sections.cost = None;
    }
    if !requested.contains(&SurfaceSectionKind::Model) {
        sections.model = None;
    }
    if !requested.contains(&SurfaceSectionKind::McpServers) {
        sections.mcp_servers = None;
    }
    if !requested.contains(&SurfaceSectionKind::Subagents) {
        sections.subagents = None;
    }
    if !requested.contains(&SurfaceSectionKind::Preview) {
        sections.preview = None;
    }
    if !requested.contains(&SurfaceSectionKind::SessionStatus) {
        sections.session_status = None;
    }
}

fn etag_for(revision: u64) -> String {
    format!("\"surface-{revision}\"")
}

fn fallback_etag() -> HeaderValue {
    HeaderValue::from_static("\"surface-0\"")
}

fn if_none_match_matches(headers: &HeaderMap, revision: u64, etag: &str) -> bool {
    let Some(raw) = headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let bare = revision.to_string();
    let etag_unquoted = etag.trim_matches('"');
    raw.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*"
            || candidate == etag
            || candidate == bare
            || candidate.trim_matches('"') == etag_unquoted
    })
}

fn header_value(raw: &str, fallback: &'static str) -> HeaderValue {
    raw.parse::<HeaderValue>()
        .unwrap_or_else(|_| HeaderValue::from_static(fallback))
}

/// `inline; filename="…"` for a filesystem path. The basename is restricted to
/// visible ASCII so an odd captured filename can never corrupt the header.
fn header_safe_basename(path: &str) -> String {
    let basename = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("artifact");
    basename
        .chars()
        .map(|character| {
            let printable = character.is_ascii()
                && !character.is_ascii_control()
                && character != '"'
                && character != '\\';
            if printable { character } else { '_' }
        })
        .collect()
}

fn raw_bytes_response(
    bytes: Vec<u8>,
    content_type: &str,
    content_disposition: Option<String>,
) -> ApiResult<Response> {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        CONTENT_TYPE,
        header_value(content_type, "application/octet-stream"),
    );
    if let Some(disposition) = content_disposition {
        response
            .headers_mut()
            .insert(CONTENT_DISPOSITION, header_value(&disposition, "inline"));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_names_parse_to_the_contract_kinds() {
        assert_eq!(
            section_kind_by_name("projectTree"),
            Some(SurfaceSectionKind::ProjectTree)
        );
        assert_eq!(
            section_kind_by_name("sessionStatus"),
            Some(SurfaceSectionKind::SessionStatus)
        );
        assert_eq!(section_kind_by_name("notASection"), None);
    }

    #[test]
    fn sections_query_is_all_by_default_and_rejects_unknown_names() {
        assert!(parse_sections_query(None).unwrap().is_none());
        assert!(parse_sections_query(Some("  ")).unwrap().is_none());
        let parsed = parse_sections_query(Some("terminal, plan"))
            .unwrap()
            .unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed.contains(&SurfaceSectionKind::Terminal));
        assert!(parsed.contains(&SurfaceSectionKind::Plan));
        assert!(parse_sections_query(Some("terminal,bogus")).is_err());
    }

    #[test]
    fn etag_accepts_quoted_and_bare_revisions_and_wildcard() {
        let mut headers = HeaderMap::new();
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("\"surface-7\""));
        assert!(if_none_match_matches(&headers, 7, &etag_for(7)));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("7"));
        assert!(if_none_match_matches(&headers, 7, &etag_for(7)));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(if_none_match_matches(&headers, 7, &etag_for(7)));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("\"surface-6\""));
        assert!(!if_none_match_matches(&headers, 7, &etag_for(7)));
    }

    #[test]
    fn malformed_page_params_are_invalid_requests() {
        assert!(parse_u64_param(Some("nope"), "offset").is_err());
        assert_eq!(parse_u64_param(Some("12"), "offset").unwrap(), Some(12));
        assert!(parse_u8_param(Some("300"), "depth").is_err());
    }

    #[test]
    fn basename_is_header_safe() {
        assert_eq!(header_safe_basename("/tmp/a/notes.md"), "notes.md");
        assert_eq!(header_safe_basename("/tmp/a/\u{1f600}.txt"), "_.txt");
        assert_eq!(header_safe_basename("/tmp/a/"), "a");
    }
}
