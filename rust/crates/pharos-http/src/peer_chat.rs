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
    sync::{Arc, RwLock, Weak},
    time::Duration,
};

struct ChatBinding {
    handle: Arc<ReplicaHandle>,
    peers: BTreeMap<String, PeerDial>,
}
#[derive(Default)]
pub struct PeerChatHub {
    binding: RwLock<Option<Arc<ChatBinding>>>,
}
impl PeerChatHub {
    pub(crate) fn has_owner(&self, owner: &str) -> bool {
        self.binding
            .read()
            .ok()
            .and_then(|binding| binding.clone())
            .is_some_and(|binding| binding.peers.contains_key(owner))
    }

    /// Publish a complete route generation on the same process-owned endpoint.
    /// The configuration controller disables remote authority during publication.
    pub(crate) fn install(
        &self,
        handle: Arc<ReplicaHandle>,
        peers: BTreeMap<String, PeerDial>,
    ) -> ApiResult<()> {
        let mut endpoints = std::collections::BTreeSet::new();
        for (owner, dial) in &peers {
            if owner.is_empty()
                || owner.len() > 512
                || owner == "local"
                || owner
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == ':')
                || dial.endpoint_id == handle.endpoint_id()
                || !endpoints.insert(dial.endpoint_id)
            {
                return Err(ApiError::invalid_request("invalid paired Chat route"));
            }
            dial.validated_addr()
                .map_err(|_| ApiError::invalid_request("invalid paired Chat address"))?;
            if let Some(address) = &dial.tcp_address {
                address
                    .validate()
                    .map_err(|_| ApiError::invalid_request("invalid paired Chat TCP address"))?;
            }
        }
        let mut current = self
            .binding
            .write()
            .map_err(|_| ApiError::backend_error("paired Chat binding lock poisoned"))?;
        if current
            .as_ref()
            .is_some_and(|binding| !Arc::ptr_eq(&binding.handle, &handle))
        {
            return Err(ApiError::backend_error(
                "paired Chat endpoint cannot be replaced",
            ));
        }
        *current = Some(Arc::new(ChatBinding { handle, peers }));
        Ok(())
    }
    pub(crate) async fn request(&self, request: PeerChatRequest) -> ApiResult<PeerChatResponse> {
        let binding = self
            .binding
            .read()
            .map_err(|_| ApiError::backend_error("paired Chat binding lock poisoned"))?
            .clone()
            .ok_or_else(|| ApiError::backend_error("paired Chat transport unavailable"))?;
        let dial = binding.peers.get(&request.host_device_id).ok_or_else(|| {
            ApiError::invalid_request("Chat owner is not a registered paired machine")
        })?;
        // Retain this generation across await. A reply may have committed before
        // timeout, so neither publication nor transport failure retries it.
        binding.handle.peer_chat_request(dial.clone(), request, Duration::from_secs(30)).await
            .map_err(|_| ApiError::backend_error("paired Chat request failed; outcome may be unknown; do not replay without a stable idempotency key"))
    }
}

/// Build a one-to-one authorization view of the existing paired directory.
/// Ambiguous aliases must fail before a listener can accept staged authority.
pub(crate) fn paired_chat_sources(
    peers: &[pharos_mesh::MeshPeerRecord],
) -> ApiResult<BTreeMap<String, String>> {
    let mut sources = BTreeMap::new();
    let mut owners = std::collections::BTreeSet::new();
    for peer in peers {
        if peer.device_id.trim().is_empty()
            || peer.device_id.len() > 512
            || peer.device_id.chars().any(char::is_control)
            || !owners.insert(peer.device_id.clone())
        {
            return Err(ApiError::invalid_request(
                "invalid or duplicate paired owner identity",
            ));
        }
        let endpoint = peer
            .endpoint_id
            .parse::<pharos_mesh::EndpointId>()
            .map_err(|_| ApiError::invalid_request("invalid paired endpoint"))?
            .to_string();
        if sources.insert(endpoint, peer.device_id.clone()).is_some() {
            return Err(ApiError::invalid_request(
                "paired endpoint belongs to multiple owners",
            ));
        }
    }
    Ok(sources)
}
pub struct ChatOwnerHandler {
    owner: String,
    state: Weak<AppState>,
    sources: BTreeMap<String, String>,
}
impl ChatOwnerHandler {
    pub fn new(owner: String, state: &Arc<AppState>) -> Self {
        Self {
            owner,
            state: Arc::downgrade(state),
            sources: BTreeMap::new(),
        }
    }
}
impl ChatOwnerHandler {
    pub(crate) fn with_sources(mut self, sources: BTreeMap<String, String>) -> Self {
        self.sources = sources;
        self
    }
    fn execute<'a>(&'a self, peer: Option<String>, request: PeerChatRequest) -> PeerChatFuture<'a> {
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
            let result = match &request.operation {
                PeerChatOperation::PrepareWake {
                    source_device_id,
                    session_id,
                    member_id,
                    message_id,
                    binding_version,
                    retry_token,
                } => {
                    if peer
                        .as_ref()
                        .and_then(|endpoint| self.sources.get(endpoint))
                        != Some(source_device_id)
                    {
                        Err(chat::forbidden_member(
                            "wake origin is not the authenticated paired source",
                        ))
                    } else {
                        prepare_wake(
                            &state,
                            &request,
                            session_id,
                            member_id,
                            message_id,
                            *binding_version,
                            retry_token,
                        )
                        .await
                    }
                }
                _ => execute_owner(&state, &request),
            };
            let response = match result {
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
impl PeerChatHandler for ChatOwnerHandler {
    fn supports_wake_staging(&self) -> bool {
        !self.sources.is_empty()
            && self
                .state
                .upgrade()
                .is_some_and(|state| state.data_dir.is_some())
    }
    fn request(&self, request: PeerChatRequest) -> PeerChatFuture<'_> {
        self.execute(None, request)
    }
    fn request_from_peer(&self, peer: &str, request: PeerChatRequest) -> PeerChatFuture<'_> {
        self.execute(Some(peer.to_owned()), request)
    }
}
#[allow(clippy::too_many_arguments)]
async fn prepare_wake(
    state: &AppState,
    request: &PeerChatRequest,
    session: &str,
    member: &str,
    message: &str,
    version: u64,
    retry: &str,
) -> ApiResult<Value> {
    use sha2::{Digest, Sha256};
    let summary = state
        .sessions
        .get_session(session)
        .await
        .map_err(ApiError::from)?;
    let local = state.hosts.get_host(crate::hosts::LOCAL_HOST_ID)?;
    if !local.is_this_host || (summary.machine_id != local.host_id && summary.machine_id != "local")
    {
        return Err(ApiError::invalid_request(
            "wake Session belongs to another owner",
        ));
    }
    if summary.archived {
        return Err(ApiError::invalid_request(
            "wake Session cannot receive direct push",
        ));
    }
    let dir = state
        .data_dir
        .as_ref()
        .ok_or_else(|| ApiError::backend_error("wake capability directory unavailable"))?;
    let identity = serde_json::json!([
        request.host_device_id,
        request.operation.kind(),
        request.conversation,
        member,
        message,
        version,
        retry,
        &request.operation
    ]);
    let name = format!("{:x}", Sha256::digest(identity.to_string().as_bytes()));
    let file = dir
        .join("member-tokens/remote-chat")
        .join(format!("{name}.token"));
    let file =
        crate::services::thread_delivery::write_private_token_at(file, request.capability.as_str())
            .map_err(|_| ApiError::backend_error("wake capability file unavailable"))?;
    let cli = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.join("pharos")))
        .filter(|p| p.is_file());
    Ok(json!({"tokenFile":file,"dataDir":dir,"cliExecutable":cli}))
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
        PeerChatOperation::PrepareWake { .. } => Err(chat::forbidden_member(
            "wake preparation requires authenticated paired source",
        )),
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

#[cfg(test)]
mod wake_stage_tests {
    use super::*;
    use crate::services::SessionService;
    use crate::{EventBus, FakeSessionService, RealOptions, build_real_app_state};
    use pharos_api::ConversationRef;
    #[test]
    fn ambiguous_paired_directory_cannot_grant_staging_authority() {
        let make = |owner: &str, endpoint: &str| pharos_mesh::MeshPeerRecord {
            device_id: owner.into(),
            endpoint_id: endpoint.into(),
            display_name: "fixture".into(),
            roles: vec!["host".into()],
            endpoint_addr_json: None,
            tcp_address: None,
        };
        let a = make(
            "a",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        );
        let b = make(
            "b",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        );
        assert_eq!(
            paired_chat_sources(&[a.clone(), b.clone()]).unwrap().len(),
            2
        );
        let mut duplicate = b.clone();
        duplicate.endpoint_id = a.endpoint_id.clone();
        assert!(paired_chat_sources(&[a.clone(), duplicate]).is_err());
        let mut duplicate = b;
        duplicate.device_id = a.device_id.clone();
        assert!(paired_chat_sources(&[a, duplicate]).is_err());
    }
    #[tokio::test]
    async fn staging_requires_authenticated_source_and_keeps_capabilities_local_without_execution()
    {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let mut state = build_real_app_state(RealOptions::new(root.path())).unwrap();
        let local = Arc::new(FakeSessionService::new(EventBus::new(8)));
        let session = local
            .create_session(
                serde_json::from_value(json!({"workspacePath":root.path(),"hostId":"local"}))
                    .unwrap(),
            )
            .await
            .unwrap();
        state.sessions = local.clone();
        let owner = state
            .hosts
            .get_host(crate::hosts::LOCAL_HOST_ID)
            .unwrap()
            .host_id;
        let state = Arc::new(state);
        let handler =
            ChatOwnerHandler::new(owner.clone(), &state).with_sources(BTreeMap::from([(
                "paired-endpoint".into(),
                "source-owner".into(),
            )]));
        let request = PeerChatRequest {
            payload_version: 1,
            host_device_id: owner,
            conversation: ConversationRef::thread("source-channel", "source-thread"),
            capability: MemberCapability::new("synthetic-scoped-capability".into()).unwrap(),
            operation: PeerChatOperation::PrepareWake {
                source_device_id: "source-owner".into(),
                session_id: session.session_id.clone(),
                member_id: "agent".into(),
                message_id: "source-message".into(),
                binding_version: 1,
                retry_token: "attempt-one".into(),
            },
        };
        assert!(handler.supports_wake_staging());
        assert_eq!(handler.request(request.clone()).await.unwrap().status, 403);
        assert_eq!(
            handler
                .request_from_peer("unpaired", request.clone())
                .await
                .unwrap()
                .status,
            403
        );
        let mut forged = request.clone();
        if let PeerChatOperation::PrepareWake {
            source_device_id, ..
        } = &mut forged.operation
        {
            *source_device_id = "other-origin".into();
        }
        assert_eq!(
            handler
                .request_from_peer("paired-endpoint", forged)
                .await
                .unwrap()
                .status,
            403
        );
        let dir = root.path().join("member-tokens/remote-chat");
        assert!(!dir.exists());
        let response = handler
            .request_from_peer("paired-endpoint", request.clone())
            .await
            .unwrap();
        assert_eq!(response.status, 200, "{response:?}");
        assert!(
            !response
                .data
                .to_string()
                .contains(request.capability.as_str())
        );
        let file = std::path::PathBuf::from(response.data["tokenFile"].as_str().unwrap());
        assert!(file.starts_with(&dir));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            request.capability.as_str()
        );
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let again = handler
            .request_from_peer("paired-endpoint", request.clone())
            .await
            .unwrap();
        assert_eq!(response.data, again.data);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let mut other = request.clone();
        other.conversation = ConversationRef::thread("source-channel", "sibling");
        let other = handler
            .request_from_peer("paired-endpoint", other)
            .await
            .unwrap();
        assert_ne!(response.data["tokenFile"], other.data["tokenFile"]);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            request.capability.as_str()
        );
        let mut missing = request;
        if let PeerChatOperation::PrepareWake { session_id, .. } = &mut missing.operation {
            *session_id = "missing".into();
        }
        assert_eq!(
            handler
                .request_from_peer("paired-endpoint", missing)
                .await
                .unwrap()
                .status,
            404
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        assert!(
            local
                .list_history(&session.session_id)
                .await
                .unwrap()
                .is_empty(),
            "staging must never execute the provider"
        );
        assert!(
            state
                .chat_store
                .as_ref()
                .unwrap()
                .list_channels()
                .unwrap()
                .is_empty(),
            "the Session owner must not invent a Chat replica or authorization grant"
        );
    }
}
