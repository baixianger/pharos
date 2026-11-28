//! Shared scoped handlers. Channel-only integrations live at the parent prefix.
use crate::{
    AppState,
    channel_routes::conversation,
    error::{ApiError, ApiResult},
    services::{chat, thread_delivery},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use pharos_api::{ConversationRef, SendChatMessageRequest};
use pharos_chat::{ChatService, MemberSessionTarget, WakeDeliveryState};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberHookReport {
    pub binding_version: i64,
    #[serde(flatten)]
    pub(crate) report: crate::router::ProviderHookReport,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinPromptQuery {
    pub member_id: Option<String>,
    pub base_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindGitHubRepoRequest {
    pub github_host: Option<String>,
    pub repo_id: String,
    pub full_name: String,
    pub installation_id: Option<String>,
    #[serde(default)]
    pub allowed_events: Vec<String>,
}

type Ids = Path<HashMap<String, String>>;
pub fn routes() -> Router<AppState> {
    let mut router = Router::new();
    for prefix in [
        "/api/v1/channels/{channelId}",
        "/api/v1/channels/{channelId}/threads/{threadId}",
    ] {
        router = router
            .route(&format!("{prefix}/members"), get(members))
            .route(&format!("{prefix}/bindings"), get(bindings))
            .route(
                &format!("{prefix}/bindings/{{memberId}}"),
                get(binding).put(bind).delete(unbind),
            )
            .route(
                &format!("{prefix}/members/{{memberId}}/messages"),
                get(member_messages),
            )
            .route(&format!("{prefix}/members/{{memberId}}/ack"), post(ack))
            .route(&format!("{prefix}/members/{{memberId}}/join"), post(join))
            .route(&format!("{prefix}/members/{{memberId}}/leave"), post(leave))
            .route(&format!("{prefix}/members/{{memberId}}/wake"), post(wake))
            .route(&format!("{prefix}/members/{{memberId}}/token"), post(token))
            .route(
                &format!("{prefix}/members/{{memberId}}/revoke"),
                post(revoke),
            )
            .route(
                &format!("{prefix}/members/{{memberId}}/hooks"),
                get(hook_cursor).post(hook),
            )
            .route(&format!("{prefix}/deliveries"), get(deliveries))
            .route(
                &format!("{prefix}/messages/{{messageId}}/admission"),
                get(admission),
            )
            .route(
                &format!("{prefix}/deliveries/{{messageId}}/{{memberId}}/reconcile"),
                post(reconcile),
            )
            .route(
                &format!("{prefix}/superagent"),
                get(superagent).put(set_superagent),
            )
            .route(&format!("{prefix}/superagent/dispatch"), post(dispatch))
            .route(&format!("{prefix}/join-prompt"), get(join_prompt));
    }
    router
        .route(
            "/api/v1/channels/{channelId}/kanban",
            get(board).post(create_card),
        )
        .route(
            "/api/v1/channels/{channelId}/kanban/{cardId}",
            axum::routing::patch(update_card).delete(delete_card),
        )
        .route(
            "/api/v1/channels/{channelId}/github-repos",
            get(repos).post(bind_repo),
        )
        .route(
            "/api/v1/channels/{channelId}/github-repos/{host}/{repoId}",
            axum::routing::delete(unbind_repo),
        )
}
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn id<'a>(path: &'a HashMap<String, String>, key: &str) -> ApiResult<&'a str> {
    path.get(key)
        .map(String::as_str)
        .ok_or_else(|| ApiError::invalid_request(format!("missing {key}")))
}
fn self_or_owner(
    state: &AppState,
    headers: &HeaderMap,
    scope: &ConversationRef,
    member: &str,
) -> ApiResult<()> {
    if let Some(token) = chat::member_token(headers)? {
        let cap = chat::store(state)?
            .authenticate_chat_token(scope, token)
            .map_err(chat::map_chat_error)?
            .ok_or_else(|| chat::forbidden_member("inactive scoped capability"))?;
        if cap.member_id != member {
            return Err(chat::forbidden_member(
                "member capability does not match path",
            ));
        }
    }
    Ok(())
}
fn scoped_json(scope: &ConversationRef, mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("threadId");
        map.insert("conversation".into(), json!(scope));
        if let Some(seconds) = map.get("updatedAt").and_then(Value::as_f64)
            && let Ok(timestamp) = pharos_api::chat::format_chat_timestamp(seconds)
        {
            map.insert("updatedAt".into(), json!(timestamp));
        }
    }
    value
}
async fn members(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    chat::require_read(&state, &headers, &scope)?;
    let store = chat::store(&state)?;
    let mut rows = store.chat_members(&scope).map_err(chat::map_chat_error)?;
    let bindings = store.chat_bindings(&scope).map_err(chat::map_chat_error)?;
    for member in &mut rows {
        let id = member["memberId"]
            .as_str()
            .expect("member identity")
            .to_owned();
        let binding = bindings.iter().find(|b| b.member_id == id);
        let session = if let Some(b) = binding {
            state.sessions.get_session(&b.session_id).await.ok()
        } else {
            None
        };
        member["settings"] = json!(
            state
                .members
                .get(&id)
                .await
                .map_err(|e| ApiError::backend_error(e.to_string()))?
        );
        member["sessionId"] = json!(binding.map(|b| &b.session_id));
        member["agentType"] = json!(binding.map(|b| &b.provider));
        member["machineId"] = json!(session.as_ref().map(|s| &s.machine_id));
        member["status"] = json!(session.as_ref().map(|s| s.status));
    }
    Ok(Json(json!({"conversation":scope,"members":rows})))
}
async fn bindings(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let rows = chat::store(&state)?
        .chat_bindings(&scope)
        .map_err(chat::map_chat_error)?
        .into_iter()
        .map(|b| scoped_json(&scope, json!(b)))
        .collect::<Vec<_>>();
    Ok(Json(json!({"conversation":scope,"bindings":rows})))
}
async fn binding(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let value = chat::store(&state)?
        .chat_binding(&scope, id(&path, "memberId")?)
        .map_err(chat::map_chat_error)?
        .ok_or_else(|| ApiError::Web {
            status: axum::http::StatusCode::NOT_FOUND,
            code: "bindingNotFound",
            message: "no binding in this conversation".into(),
            field: None,
        })?;
    Ok(Json(scoped_json(&scope, json!(value))))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindRequest {
    session_id: String,
}
struct ResolvedSessionTarget {
    binding: MemberSessionTarget,
    location: Option<pharos_api::ProjectLocation>,
}
async fn session_target(state: &AppState, sid: &str) -> ApiResult<ResolvedSessionTarget> {
    if sid.trim().is_empty() {
        return Err(ApiError::invalid_request("sessionId must not be blank"));
    }
    let session = state.sessions.get_session(sid).await?;
    let (host, _) = thread_delivery::split_session_host(&session.session_id);
    let location = chat::session_project_location(&session);
    Ok(ResolvedSessionTarget {
        binding: MemberSessionTarget {
            host_id: host.into(),
            provider: session.agent_type,
            session_id: session.session_id,
        },
        location,
    })
}
async fn bind(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<BindRequest>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    crate::web_routes::validate_member_name(member)?;
    let target = session_target(&state, &body.session_id).await?;
    let _guards = state
        .lock_chat_binding_mutation(&scope, member, Some(&target.binding.session_id))
        .await?;
    let b = chat::store(&state)?
        .bind_chat_member_with_project(&scope, member, &target.binding, target.location.as_ref())
        .map_err(chat::map_chat_error)?;
    chat::publish_scope_tree(&state, &scope);
    Ok(Json(scoped_json(&scope, json!(b))))
}
async fn unbind(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    let _guards = state
        .lock_chat_binding_mutation(&scope, member, None)
        .await?;
    let removed = chat::store(&state)?
        .remove_chat_binding(&scope, member)
        .map_err(chat::map_chat_error)?;
    if !removed {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::NOT_FOUND,
            code: "bindingNotFound",
            message: "no binding in this conversation".into(),
            field: None,
        });
    }
    chat::publish_scope_tree(&state, &scope);
    Ok(Json(json!({"removed":true})))
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JoinRequest {
    nick: Option<String>,
    session_id: Option<String>,
}
async fn join(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    body: Option<Json<JoinRequest>>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let target = if let Some(sid) = body.session_id.as_deref() {
        Some(session_target(&state, sid).await?)
    } else {
        None
    };
    let _guards = state
        .lock_chat_binding_mutation(
            &scope,
            member,
            target.as_ref().map(|t| t.binding.session_id.as_str()),
        )
        .await?;
    let result = chat::store(&state)?
        .enroll_chat_member_with_project(
            &scope,
            member,
            body.nick.as_deref().unwrap_or(member),
            target.as_ref().map(|t| &t.binding),
            target.as_ref().and_then(|t| t.location.as_ref()),
        )
        .map_err(chat::map_chat_error)?;
    chat::publish_scope(&state, &scope);
    let (delivery_status, can_receive) = match result.binding.as_ref() {
        None => ("pending_binding", false),
        Some(binding)
            if state
                .hosts
                .get_host(&binding.host_id)
                .is_ok_and(|owner| owner.is_this_host) =>
        {
            ("bound", true)
        }
        Some(binding) if state.peer_chat.has_owner(&binding.host_id) => {
            // Pairing alone does not prove the remote staging capability or
            // current reachability; dispatch negotiates before submitting.
            ("remote_capability_unverified", false)
        }
        Some(_) => ("remote_owner_not_paired", false),
    };
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"memberToken":result.token,"expiresInSeconds":3600,"associatedProjectId":result.associated_project_id,"projectAssociation":if result.associated_project_id.is_some(){"linked"}else{"unknown"},"deliveryStatus":delivery_status,"canReceiveDirectPush":can_receive,"binding":result.binding.map(|b|scoped_json(&scope,json!(b)))}),
    ))
}
async fn leave(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let _guards = state
        .lock_chat_binding_mutation(&scope, member, None)
        .await?;
    let left = chat::store(&state)?
        .leave_chat_member_authorized(&scope, member, chat::member_token(&headers)?)
        .map_err(chat::map_chat_error)?;
    chat::publish_scope_tree(&state, &scope);
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"left":left}),
    ))
}
async fn token(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    let token = chat::store(&state)?
        .issue_chat_member_token(&scope, member)
        .map_err(chat::map_chat_error)?;
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"memberToken":token,"expiresInSeconds":3600}),
    ))
}
async fn revoke(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    Ok(Json(
        json!({"revoked":chat::store(&state)?.revoke_chat_member_tokens(&scope,id(&path,"memberId")?).map_err(chat::map_chat_error)?}),
    ))
}
#[derive(Default, Deserialize)]
pub(crate) struct MessagesQuery {
    pub since: Option<String>,
    pub limit: Option<u32>,
}
async fn member_messages(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    Query(query): Query<MessagesQuery>,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let messages = chat::store(&state)?
        .list_messages(&scope, query.limit, query.since.as_deref())
        .map_err(chat::map_chat_error)?;
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"messages":messages}),
    ))
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AckRequest {
    up_to_message_id: Option<String>,
}
async fn ack(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    body: Option<Json<AckRequest>>,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let consumed = chat::store(&state)?
        .ack_chat_messages(
            &scope,
            member,
            body.up_to_message_id.as_deref(),
            chat::member_token(&headers)?,
        )
        .map_err(chat::map_chat_error)?;
    chat::publish_scope(&state, &scope);
    publish_receipts(&state, &scope);
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"consumed":consumed}),
    ))
}
pub(crate) fn publish_receipts(state: &AppState, scope: &ConversationRef) {
    if let Ok(store) = chat::store(state)
        && let Ok(rows) = store.chat_deliveries(scope, None)
    {
        let ids: std::collections::HashSet<_> = rows.iter().map(|d| &d.message_id).collect();
        for id in ids {
            if let Ok(m) = store.chat_message(scope, id) {
                state
                    .events
                    .publish(pharos_api::ClientEvent::ChatReceiptUpdated {
                        conversation: scope.clone(),
                        message_id: m.id,
                        receipt: m.receipt,
                    });
            }
        }
    }
}
async fn wake(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let rows = chat::store(&state)?
        .chat_deliveries(&scope, None)
        .map_err(chat::map_chat_error)?;
    for d in rows
        .iter()
        .filter(|d| d.member_id == member && d.state == WakeDeliveryState::Pending)
    {
        chat::dispatch_pending(&state, &scope, &d.message_id);
    }
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"scheduledPendingOnly":true}),
    ))
}
async fn deliveries(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let rows = chat::store(&state)?
        .chat_deliveries(&scope, None)
        .map_err(chat::map_chat_error)?;
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|d| query.get("state").is_none_or(|s| s == d.state.as_str()))
        .collect();
    Ok(Json(json!({"conversation":scope,"deliveries":rows})))
}
async fn admission(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let a = chat::store(&state)?
        .chat_admission(&scope, id(&path, "messageId")?)
        .map_err(chat::map_chat_error)?;
    Ok(Json(json!(a)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reconcile {
    state: String,
    error: Option<String>,
}
async fn reconcile(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<Reconcile>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let state_value = WakeDeliveryState::parse(&body.state).map_err(chat::map_chat_error)?;
    let changed = chat::store(&state)?
        .reconcile_chat_wake(
            &scope,
            id(&path, "messageId")?,
            id(&path, "memberId")?,
            state_value,
            body.error.as_deref(),
        )
        .map_err(chat::map_chat_error)?;
    if !changed {
        return Err(ApiError::invalid_request(
            "delivery not found, stale binding or not in uncertain/failed state",
        ));
    }
    if state_value == WakeDeliveryState::Pending {
        chat::dispatch_pending(&state, &scope, id(&path, "messageId")?);
    } else {
        let rows = chat::store(&state)?
            .chat_deliveries(&scope, Some(id(&path, "messageId")?))
            .map_err(chat::map_chat_error)?;
        for row in rows.into_iter().filter(|d| d.member_id == path["memberId"]) {
            let st = state.clone();
            tokio::spawn(async move {
                thread_delivery::replay_pending_wakes_for_session(&st, &row.session_id, None).await;
            });
        }
    }
    publish_receipts(&state, &scope);
    Ok(Json(json!({"changed":changed})))
}
async fn hook_cursor(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let store = chat::store(&state)?;
    let b = store
        .chat_binding(&scope, member)
        .map_err(chat::map_chat_error)?
        .ok_or_else(|| ApiError::invalid_request("member has no scoped binding"))?;
    Ok(Json(
        json!({"conversation":scope,"sessionId":b.session_id,"bindingVersion":b.version,"lastReceipt":store.latest_session_hook(&b.session_id).map_err(chat::map_chat_error)?}),
    ))
}
async fn hook(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<MemberHookReport>,
) -> ApiResult<Json<Value>> {
    let scope = conversation(&path)?;
    let member = id(&path, "memberId")?;
    self_or_owner(&state, &headers, &scope, member)?;
    let lock = state.chat_member_lock(&scope, member);
    let _guard = lock.lock().await;
    self_or_owner(&state, &headers, &scope, member)?;
    let b = chat::store(&state)?
        .chat_binding(&scope, member)
        .map_err(chat::map_chat_error)?
        .ok_or_else(|| ApiError::invalid_request("member has no scoped binding"))?;
    if b.host_id != "local" || b.version != body.binding_version {
        return Err(pharos_api::PharosApiError::Conflict {
            message: "hook bindingVersion is stale or host unsupported".into(),
        }
        .into());
    }
    if body.report.event_id.is_none() || body.report.sequence.is_none() {
        return Err(ApiError::invalid_request(
            "member hooks require eventId and sequence",
        ));
    }
    Ok(Json(
        crate::router::apply_scoped_provider_hook_report(
            &state,
            &b.session_id,
            body.report,
            Some(pharos_chat::ChatHookContext {
                conversation: &scope,
                member,
                binding_version: body.binding_version,
                token: chat::member_token(&headers)?,
            }),
        )
        .await?,
    ))
}
async fn superagent_value(
    state: &AppState,
    scope: &ConversationRef,
    mut cfg: pharos_chat::ChatSuperAgentConfig,
) -> Value {
    cfg.status = if cfg.mode == "none" {
        "unconfigured".into()
    } else {
        match cfg.member_id.as_deref().and_then(|m| {
            chat::store(state)
                .ok()?
                .chat_binding(scope, m)
                .ok()
                .flatten()
        }) {
            None => "pending_binding".into(),
            Some(b) if Some(b.session_id.as_str()) != cfg.session_id.as_deref() => {
                "binding_changed".into()
            }
            Some(b)
                if !state
                    .hosts
                    .get_host(&b.host_id)
                    .is_ok_and(|h| h.is_this_host)
                    && !state.peer_chat.has_owner(&b.host_id) =>
            {
                "remote_owner_not_paired".into()
            }
            Some(b) => match state.sessions.get_session(&b.session_id).await {
                Ok(s) if s.archived => "paused".into(),
                Ok(s) => serde_json::to_value(s.status)
                    .unwrap_or_default()
                    .as_str()
                    .unwrap_or("unknown")
                    .into(),
                Err(_) => "disconnected".into(),
            },
        }
    };
    scoped_json(scope, json!(cfg))
}
async fn superagent(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let cfg = chat::store(&state)?
        .get_chat_superagent_config(&scope)
        .map_err(chat::map_chat_error)?;
    Ok(Json(superagent_value(&state, &scope, cfg).await))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SuperagentRequest {
    mode: String,
    member_id: Option<String>,
}
async fn set_superagent(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<SuperagentRequest>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let store = chat::store(&state)?;
    if body.mode != "none" && body.member_id.is_none() {
        return Err(ApiError::invalid_request(
            "select an explicitly bound Agent",
        ));
    }
    if body.mode == "none" && body.member_id.is_some() {
        return Err(ApiError::invalid_request(
            "none mode cannot select an Agent",
        ));
    }
    let binding = body
        .member_id
        .as_deref()
        .map(|m| store.chat_binding(&scope, m))
        .transpose()
        .map_err(chat::map_chat_error)?
        .flatten();
    if body.member_id.is_some() && binding.is_none() {
        return Err(ApiError::invalid_request(
            "SuperAgent must have a binding in this conversation",
        ));
    }
    let cfg = store
        .set_chat_superagent_config(
            &scope,
            &body.mode,
            body.member_id.as_deref(),
            binding.as_ref().map(|b| b.session_id.as_str()),
            binding.as_ref().map(|b| b.host_id.as_str()),
            if binding.is_some() {
                "connected"
            } else {
                "unconfigured"
            },
        )
        .map_err(chat::map_chat_error)?;
    Ok(Json(superagent_value(&state, &scope, cfg).await))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Dispatch {
    objective: String,
    #[serde(default)]
    tasks: Vec<String>,
    idempotency_key: Option<String>,
    max_automatic_deliveries: Option<u32>,
}
async fn dispatch(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<Dispatch>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let text = if body.tasks.is_empty() {
        body.objective
    } else {
        format!(
            "{}\n\nRequested work:\n{}",
            body.objective,
            body.tasks.join("\n")
        )
    };
    let m = chat::store(&state)?
        .dispatch_chat_superagent(
            &scope,
            SendChatMessageRequest {
                text,
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: body.idempotency_key,
            },
            body.max_automatic_deliveries
                .unwrap_or(pharos_chat::DEFAULT_MAX_AUTO_HOPS as u32),
        )
        .map_err(chat::map_chat_error)?;
    chat::publish_message(&state, &m);
    chat::publish_scope(&state, &scope);
    chat::dispatch_pending(&state, &scope, &m.id);
    Ok(Json(
        json!({"conversation":scope,"memberId":m.target_member_ids.first(),"messageId":m.id,"message":m,"admission":chat::store(&state)?.chat_admission(&scope,&m.id).map_err(chat::map_chat_error)?}),
    ))
}
async fn join_prompt(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    Query(query): Query<JoinPromptQuery>,
) -> ApiResult<Json<Value>> {
    chat::require_owner(&headers)?;
    let scope = conversation(&path)?;
    let store = chat::store(&state)?;
    store
        .get_channel(scope.channel_id())
        .map_err(chat::map_chat_error)?;
    if scope.thread_id().is_some() {
        store.get_thread(&scope).map_err(chat::map_chat_error)?;
    }
    let member = query.member_id.as_deref().unwrap_or("external-agent");
    crate::web_routes::validate_member_name(member)?;
    if member == "human" {
        return Err(ApiError::invalid_request("human cannot enroll as an Agent"));
    }
    let mut base = query
        .base_url
        .or_else(|| std::env::var("PHAROS_PUBLIC_BASE_URL").ok());
    if base.is_none()
        && let Some(dir) = state.data_dir.as_ref()
    {
        match std::fs::read_to_string(dir.join("public-base-url")) {
            Ok(value) => base = Some(value),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(ApiError::backend_error("cannot read published address")),
        }
    }
    let prompt = thread_delivery::generate_chat_join_prompt(base.as_deref(), &scope, member)?;
    let destination = match &scope {
        ConversationRef::Channel { channel_id } => {
            format!("channel join --channel {}", shell_quote(channel_id))
        }
        ConversationRef::Thread {
            channel_id,
            thread_id,
        } => format!(
            "thread join --channel {} --thread {}",
            shell_quote(channel_id),
            shell_quote(thread_id)
        ),
    };
    Ok(Json(
        json!({"conversation":scope,"memberId":member,"requiresAdminEnrollment":true,"prompt":prompt,"command":format!("pharos {destination} --as {}",shell_quote(member))}),
    ))
}
fn channel_only(
    state: &AppState,
    path: &HashMap<String, String>,
    headers: &HeaderMap,
) -> ApiResult<String> {
    chat::require_owner(headers)?;
    let scope = conversation(path)?;
    chat::store(state)?
        .get_channel(scope.channel_id())
        .map_err(chat::map_chat_error)?;
    Ok(scope.channel_id().into())
}
async fn board(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    Ok(Json(json!(
        state
            .channel_kanban()?
            .list_channel_kanban_cards(&channel)
            .await
            .map_err(ApiError::from_capability_error)?
    )))
}
async fn create_card(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<crate::services::CreateChannelKanbanCardRequest>,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    Ok(Json(json!(
        state
            .channel_kanban()?
            .create_channel_kanban_card(&channel, body)
            .await
            .map_err(ApiError::from_capability_error)?
    )))
}
async fn update_card(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<crate::services::UpdateChannelKanbanCardRequest>,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    Ok(Json(json!(
        state
            .channel_kanban()?
            .update_channel_kanban_card(&channel, id(&path, "cardId")?, body)
            .await
            .map_err(ApiError::from_capability_error)?
    )))
}
async fn delete_card(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    Ok(Json(json!(
        state
            .channel_kanban()?
            .delete_channel_kanban_card(&channel, id(&path, "cardId")?)
            .await
            .map_err(ApiError::from_capability_error)?
    )))
}
async fn repos(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    let repos = chat::store(&state)?
        .list_github_repos(&channel)
        .map_err(chat::map_chat_error)?;
    Ok(Json(json!(
        repos.into_iter().map(|r| json!(r)).collect::<Vec<_>>()
    )))
}
async fn bind_repo(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
    chat::ChatJson(body): chat::ChatJson<BindGitHubRepoRequest>,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    let r = chat::store(&state)?
        .bind_github_repo(
            &channel,
            body.github_host.as_deref().unwrap_or("github.com"),
            &body.repo_id,
            &body.full_name,
            body.installation_id.as_deref(),
            &body.allowed_events,
        )
        .map_err(chat::map_chat_error)?;
    Ok(Json(json!(r)))
}
async fn unbind_repo(
    State(state): State<AppState>,
    Path(path): Ids,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let channel = channel_only(&state, &path, &headers)?;
    Ok(Json(
        json!({"removed":chat::store(&state)?.unbind_github_repo(&channel,id(&path,"host")?,id(&path,"repoId")?).map_err(chat::map_chat_error)?}),
    ))
}
