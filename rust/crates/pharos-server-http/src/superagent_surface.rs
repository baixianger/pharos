//! Authenticated, owner-scoped SuperAgent information desk routes.
use crate::server_identity::{
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    ReadError,
};
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response, sse::{Event, Sse}},
    routing::get,
    Json, Router,
};
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind},
    superagent_surface::{
        Availability, ConfiguredAgent, ConfiguredAgents, DirectStore, PublicConsent, RunStatus,
        VisibleRole,
    },
    tenant_access::{AccessError, MembershipAuthority},
    Error, TenantId, TenantRuntime,
};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

struct App<S, A, D> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    configured: ConfiguredAgents,
    direct: D,
    origins: HashSet<String>,
}
fn response(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn error(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}
fn failure(e: Error) -> Response {
    match e {
        Error::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => error(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn metadata(c: &ConfiguredAgent, owner: bool) -> Value {
    let health = c.availability.health();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok());
    let progress = match (now, health.last_progress_ms) {
        (Some(now), Some(last)) if now >= last && now - last <= 120_000 => "fresh",
        (Some(_), Some(_)) => "stale",
        _ => "unknown",
    };
    let unavailable = json!({"current":null,"pending":null,"options":[],"writable":false,"reason":"hostCapabilityNotExposed","scope":"nextRun"});
    let mut model = unavailable.clone();
    let mut models = Vec::new();
    if owner {
        if let Some(name) = &c.model { model["current"] = json!(name); }
        models = c.model_choices.iter().map(|(id, name)| json!({"id":id,"name":name})).collect();
        model["writable"] = json!(c.model_choices.len() > 1);
        if c.model_choices.len() > 1 { model["reason"] = Value::Null; }
    }
    json!({"channelId":c.binding.channel,"agentId":c.binding.agent,"availability":match c.availability.get() { Availability::Ready=>"ready", Availability::Unavailable=>"unavailable", Availability::Unknown=>"unknown" }, "schedulerHealth":{"progress":progress,"lastProgressMs":health.last_progress_ms,"lastCronSuccessMs":health.last_cron_success_ms,"lastCronErrorMs":health.last_cron_error_ms,"lastCronError":health.last_cron_error},"inputConfig":{"model":model,"reasoningEffort":unavailable,"approvalPolicy":unavailable,"sandbox":unavailable,"mode":unavailable,"models":models}})
}
fn message_author(role: VisibleRole, owner_id: &str, agent_id: &str, owner_name: Option<&str>) -> Value {
    match role {
        VisibleRole::User => match owner_name {
            Some(name) => json!({"kind":"user","actorId":owner_id,"displayName":name}),
            None => json!({"kind":"user","actorId":owner_id}),
        },
        VisibleRole::Assistant => json!({"kind":"superagent","actorId":agent_id}),
    }
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D>(
    s: &App<S, A, D>,
    h: &HeaderMap,
    tenant: &str,
) -> Result<(ChatActor, TenantRuntime), Response> {
    if h.contains_key(header::ORIGIN) && !crate::human_client::origin(h, &s.origins) { return Err(error(StatusCode::FORBIDDEN, "forbidden")); }
    if !crate::human_client::human_headers(h) {
        return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => error(StatusCode::UNAUTHORIZED, "unauthorized"),
            ReadError::Invalid => error(StatusCode::BAD_REQUEST, "invalidRequest"),
            ReadError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
            _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let tid = TenantId::parse(tenant).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &tid)
        .await
        .map_err(|e| match e {
            AccessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
            _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(&p.id, &tid)
        .await
        .map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    Ok((
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: p.id.clone(),
            owner_principal_id: p.id,
            membership_instance: membership,
            session_ref: None,
        },
        rt,
    ))
}
fn channel_authorized(
    rt: &TenantRuntime,
    actor: &ChatActor,
    channel: &str,
) -> Result<(), Response> {
    // hosted_threads verifies active channel membership even when the channel is empty.
    rt.collaboration()
        .and_then(|s| s.threads(actor, channel))
        .map(|_| ())
        .map_err(failure)
}
fn configured<'a, S, A, D>(
    s: &'a App<S, A, D>,
    tenant: &str,
    channel: &str,
) -> Result<&'a ConfiguredAgent, Response> {
    s.configured
        .get(tenant, channel)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "notFound"))
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(h, allowed)
}
fn valid_request_key(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}
fn request_key(h: &HeaderMap) -> Option<&str> {
    let mut a = h.get_all("idempotency-key").iter();
    match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok().filter(|s| valid_request_key(s)),
        _ => None,
    }
}

/// The caller must supply the actual active worker's validated configuration and
/// a persistent direct store; this router never constructs a placeholder store.
pub fn superagent_surface_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    configured: ConfiguredAgents,
    direct: D,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route("/api/v1/tenants/{tenant}/superagents", get(list::<S, A, D>))
        .route(
            "/api/v1/tenants/{tenant}/superagents/settings",
            get(context_settings::<S, A, D>).patch(update_context_settings::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent",
            get(single::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/status",
            get(context_status::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/messages",
            get(messages::<S, A, D>).post(send::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/runs/{run}",
            get(run::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/runs/{run}/stream",
            get(run_stream::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/runs/{run}/cancel",
            axum::routing::post(cancel_run::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/requests/{request}",
            get(request::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/skills",
            get(list_skills::<S, A, D>).post(draft_skill::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/skills/{skill}/{version}/approve",
            axum::routing::post(approve_skill::<S, A, D>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/compact",
            get(compaction_view::<S, A, D>).post(compact::<S, A, D>),
        )
        .with_state(Arc::new(App {
            bridge,
            configured,
            direct,
            origins,
        }))
}

async fn context_settings<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path(tenant): Path<String>, headers: HeaderMap,
) -> Response {
    let (actor, runtime) = match user(&s, &headers, &tenant).await { Ok(v) => v, Err(e) => return e };
    match pharos_server::superagent::Coordinator::open(&runtime)
        .and_then(|c| c.context_compression_percent(&actor.owner_principal_id)) {
        Ok(percent) => response(StatusCode::OK, json!({"contextCompressionPercent":percent})),
        Err(e) => failure(e),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ContextSettingsPatch {
    // Value distinguishes a required null (reset) from an absent field.
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    context_compression_percent: Value,
}

async fn update_context_settings<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path(tenant): Path<String>, headers: HeaderMap, body: Body,
) -> Response {
    if !origin(&headers, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    let (actor, runtime) = match user(&s, &headers, &tenant).await { Ok(v) => v, Err(e) => return e };
    let bytes = match to_bytes(body, 1024).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let patch: ContextSettingsPatch = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let percent = if patch.context_compression_percent.is_null() { None } else {
        match patch.context_compression_percent.as_u64().filter(|v| (1..=100).contains(v)) {
            Some(v) => Some(v as u8),
            None => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
        }
    };
    match pharos_server::superagent::Coordinator::open(&runtime)
        .and_then(|c| c.set_context_compression_percent(&actor.owner_principal_id, percent)) {
        Ok(percent) => response(StatusCode::OK, json!({"contextCompressionPercent":percent})),
        Err(e) => failure(e),
    }
}

async fn compaction_view<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path((tenant,channel)): Path<(String,String)>, headers: HeaderMap,
) -> Response {
    let (actor, runtime) = match user(&s, &headers, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = channel_authorized(&runtime, &actor, &channel) { return e; }
    if let Err(e) = configured(&s, &tenant, &channel) { return e; }
    match pharos_server::superagent::Coordinator::open(&runtime).and_then(|coordinator| {
        coordinator.compaction_view(&channel, &actor.owner_principal_id, &actor.membership_instance)
    }) {
        Ok(view) => response(StatusCode::OK, view),
        Err(e) => failure(e),
    }
}

async fn compact<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path((tenant,channel)): Path<(String,String)>, h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    let (actor, rt) = match user(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = configured(&s, &tenant, &channel) { return e; }
    let _owner = match pharos_server::superagent_skills::lock_channel_owner(&rt, &actor, &channel) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match pharos_server::superagent::Coordinator::open(&rt).and_then(|mut coordinator| coordinator.request_compaction(&channel, &actor.owner_principal_id, &actor.membership_instance)) {
        Ok(()) => response(StatusCode::ACCEPTED, json!({"status":"queued"})),
        // A worker processes queued compaction at a safe checkpoint of a ready
        // run. Idle conversations and duplicate queued requests return 409.
        Err(Error::Conflict) => error(StatusCode::CONFLICT, "noReadyRunOrAlreadyQueued"),
        Err(e) => failure(e),
    }
}

fn skill_json(skill: pharos_server::superagent_skills::SkillVersion) -> Value {
    json!({"id":skill.id,"version":skill.version,"name":skill.name,"body":skill.body,"digest":skill.digest,"state":skill.state})
}

async fn list_skills<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path((tenant,channel)): Path<(String,String)>, h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = configured(&s, &tenant, &channel) { return e; }
    match pharos_server::superagent_skills::list(&rt, &actor, &channel) {
        Ok(skills) => response(StatusCode::OK, json!({"skills":skills.into_iter().map(skill_json).collect::<Vec<_>>()})),
        Err(e) => failure(e),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillDraft { id: Option<String>, name: String, body: String }

async fn draft_skill<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path((tenant,channel)): Path<(String,String)>, h: HeaderMap, body: Body,
) -> Response {
    if !origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    if h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).map(str::trim) != Some("application/json") { return error(StatusCode::BAD_REQUEST, "invalidRequest"); }
    let (actor, rt) = match user(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = configured(&s, &tenant, &channel) { return e; }
    let Some(key) = request_key(&h) else { return error(StatusCode::BAD_REQUEST, "invalidRequest"); };
    let bytes = match to_bytes(body, 34000).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let draft: SkillDraft = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    match pharos_server::superagent_skills::draft(&rt, &actor, &channel, key, draft.id.as_deref(), &draft.name, &draft.body) {
        Ok(skill) => response(StatusCode::CREATED, json!({"skill":skill_json(skill)})),
        Err(e) => failure(e),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillApproval { digest: String }

async fn approve_skill<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S,A,D>>>, Path((tenant,channel,skill,version)): Path<(String,String,String,i64)>, h: HeaderMap, body: Body,
) -> Response {
    if !origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    if h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).map(str::trim) != Some("application/json") { return error(StatusCode::BAD_REQUEST, "invalidRequest"); }
    let (actor, rt) = match user(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = configured(&s, &tenant, &channel) { return e; }
    let bytes = match to_bytes(body, 1024).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let approval: SkillApproval = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    match pharos_server::superagent_skills::approve(&rt, &actor, &channel, &skill, version, &approval.digest) {
        Ok(()) => response(StatusCode::OK, json!({"status":"approved"})),
        Err(e) => failure(e),
    }
}
async fn context_status<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((tenant, channel)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let (actor, runtime) = match user(&s, &headers, &tenant).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Err(response) = channel_authorized(&runtime, &actor, &channel) {
        return response;
    }
    if let Err(response) = configured(&s, &tenant, &channel) {
        return response;
    }
    let (usage, compaction, last_compaction) = match pharos_server::superagent::Coordinator::open(&runtime)
        .and_then(|coordinator| Ok((coordinator.context_usage(&channel, &actor.owner_principal_id, &actor.membership_instance)?, coordinator.compaction_status(&channel, &actor.owner_principal_id, &actor.membership_instance)?, coordinator.compaction_details(&channel, &actor.owner_principal_id, &actor.membership_instance)?))) {
        Ok(values) => values,
        Err(error) => return failure(error),
    };
    let context_window = usage.as_ref().and_then(|value| value.pointer("/usage/contextWindow")).and_then(|value| value.as_u64()).filter(|window| *window > 0);
    let context_percent = context_percent(usage.as_ref(), context_window);
    let context_breakdown = usage.as_ref().and_then(|value| value.get("requestContext")).cloned();
    let compaction = match last_compaction.as_ref().and_then(|value| value.get("state")).and_then(Value::as_str) {
        Some("queued" | "running") => Some("queued".to_owned()),
        Some("complete") => Some("complete".to_owned()),
        Some("failed" | "interrupted") => Some("failed".to_owned()),
        _ => compaction,
    };
    let usage = usage.map(|value| json!({
        "observedAtMs": value["observedAtMs"],
        "usage": value["usage"]
    }));
    response(StatusCode::OK, json!({
        "channelId": channel,
        "lastUsage": usage,
        "contextWindow": context_window,
        "contextPercent": context_percent,
        "contextBasis": "lastRequestInputTokens",
        "contextBreakdown": context_breakdown,
        "compactionSupported": true,
        "compactionState": compaction,
        "lastCompaction": last_compaction
    }))
}
fn context_percent(usage: Option<&Value>, window: Option<u64>) -> Option<u64> {
    usage.and_then(|value| value.pointer("/usage/inputTokens")).and_then(Value::as_u64)
        .zip(window.filter(|window| *window > 0))
        .map(|(used, window)| ((used as u128 * 100 + window as u128 / 2) / window as u128).min(100) as u64)
}
async fn list<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path(t): Path<String>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let channels = match rt.collaboration().and_then(|c| c.channels(&actor)) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let v: Vec<_> = channels
        .into_iter()
        .filter_map(|c| s.configured.get(&t, &c.channel_id).map(|config| metadata(config, config.binding.principal == actor.owner_principal_id && config.binding.member_instance == actor.membership_instance)))
        .collect();
    response(StatusCode::OK, json!({"superagents":v}))
}
async fn single<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = channel_authorized(&rt, &actor, &c) {
        return e;
    };
    response(
        StatusCode::OK,
        json!({"superagent":s.configured.get(&t,&c).map(|config| metadata(config, config.binding.principal == actor.owner_principal_id && config.binding.member_instance == actor.membership_instance))}),
    )
}
async fn send<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return if e.status().is_server_error() { error(StatusCode::SERVICE_UNAVAILABLE, "notAccepted") } else { e },
    };
    if let Err(e) = channel_authorized(&rt, &actor, &c) {
        return if e.status().is_server_error() { error(StatusCode::SERVICE_UNAVAILABLE, "notAccepted") } else { e };
    };
    let b = match configured(&s, &t, &c) {
        Ok(x) => x,
        Err(e) => return if e.status().is_server_error() { error(StatusCode::SERVICE_UNAVAILABLE, "notAccepted") } else { e },
    };
    if b.availability.get() != Availability::Ready {
        return error(StatusCode::SERVICE_UNAVAILABLE, "notAccepted");
    }
    let key = match request_key(&h) {
        Some(x) => x,
        None => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(body, 17000).await {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: pharos_api::superagent_surface::SendMessage = match serde_json::from_slice(&bytes) {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if parsed.body.trim().is_empty() || parsed.body.len() > 16384 {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let consent = parsed
        .consent
        .map(|c| PublicConsent {
            actions: c.actions,
            thread_ids: c.thread_ids,
        })
        .unwrap_or(PublicConsent {
            actions: vec![],
            thread_ids: vec![],
        });
    if consent.actions.len() > 4
        || consent.thread_ids.len() > 32
        || consent.actions.iter().any(|a| {
            !matches!(
                a.as_str(),
                "create_thread" | "create_task" | "publish_message" | "dispatch_task"
            )
        })
        || consent
            .thread_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        || (consent.actions.is_empty() && !consent.thread_ids.is_empty())
        || (consent.thread_ids.is_empty()
            && consent.actions.iter().any(|a| a != "create_thread")
            && !consent.actions.iter().any(|a| a == "create_thread"))
        || consent.actions.iter().collect::<HashSet<_>>().len() != consent.actions.len()
        || consent.thread_ids.iter().collect::<HashSet<_>>().len() != consent.thread_ids.len()
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let binding = b.binding.clone();
    let key = key.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        s.direct
            .send(&rt, &actor, &binding, &key, &parsed.body, parsed.model_selection.as_deref(), &consent)
    })
    .await;
    match result {
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(result) => match result {
            Ok(v) => response(
                StatusCode::ACCEPTED,
                json!({"messageId":v.message_id,"runId":v.run_id,"status":"accepted"}),
            ),
            Err(e) => failure(e),
        },
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageQuery {
    after: Option<String>,
    before: Option<String>,
    window: Option<String>,
    limit: Option<u32>,
}
async fn messages<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
    Query(query): Query<MessageQuery>,
) -> Response {
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = channel_authorized(&rt, &actor, &c) {
        return e;
    };
    let b = match configured(&s, &t, &c) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let owner_name = s.bridge.sessions.own_display_name(&h, &actor.owner_principal_id).await;
    let owner_id = actor.owner_principal_id.clone();
    let agent_id = b.binding.agent.clone();
    let limit = query.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let cursor = |value: Option<&str>| -> Result<Option<i64>, ()> {
        match value {
            None => Ok(None),
            Some(s) if !s.is_empty() && s.len() <= 19 => {
                s.parse::<i64>().ok().filter(|n| *n > 0).map(Some).ok_or(())
            }
            _ => Err(()),
        }
    };
    let latest = match query.window.as_deref() {
        None if query.before.is_none() => false,
        Some("latest") if query.after.is_none() => true,
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let position = match cursor(if latest {
        query.before.as_deref()
    } else {
        query.after.as_deref()
    }) {
        Ok(v) => v,
        Err(()) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let binding = b.binding.clone();
    let result = match tokio::task::spawn_blocking(move || {
        if latest {
            s.direct.recent(&rt, &actor, &binding, position, limit)
        } else {
            s.direct
                .messages(&rt, &actor, &binding, position.unwrap_or(0), limit)
        }
    })
    .await
    {
        Ok(v) => v,
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    match result {
        Ok(v) if v.len() <= limit as usize => {
            let page_cursor = if v.len() == limit as usize {
                if latest { v.first() } else { v.last() }.map(|m| m.id.clone())
            } else {
                None
            };
            let messages=v.into_iter().map(|m| {
                let author = message_author(m.role, &owner_id, &agent_id, owner_name.as_deref());
                json!({"id":m.id,"runId":m.run_id,"role":match m.role {VisibleRole::User=>"user",VisibleRole::Assistant=>"assistant"},"body":m.body,"author":author})
            }).collect::<Vec<_>>();
            if latest {
                response(
                    StatusCode::OK,
                    json!({"messages":messages,"previousCursor":page_cursor}),
                )
            } else {
                response(
                    StatusCode::OK,
                    json!({"messages":messages,"nextCursor":page_cursor}),
                )
            }
        }
        Ok(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Err(e) => failure(e),
    }
}
async fn run<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = channel_authorized(&rt, &actor, &c) {
        return e;
    };
    let b = match configured(&s, &t, &c) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let binding = b.binding.clone();
    let result =
        match tokio::task::spawn_blocking(move || s.direct.run(&rt, &actor, &binding, &id)).await {
            Ok(v) => v,
            Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    match result {
        Ok(v) => response(
            StatusCode::OK,
            json!({"runId":v.id,"status":status_name(v.status),"blockedReason":v.blocked_reason,"effects":effects_json(v.effects)}),
        ),
        Err(e) => failure(e),
    }
}

async fn run_stream<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S, A, D>>>, Path((tenant, channel, run_id)): Path<(String, String, String)>, headers: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &headers, &tenant).await { Ok(v) => v, Err(e) => return e };
    if let Err(e) = channel_authorized(&rt, &actor, &channel) { return e; }
    let binding = match configured(&s, &tenant, &channel) { Ok(b) => b.binding.clone(), Err(e) => return e };
    let live = match configured(&s, &tenant, &channel) { Ok(b) => b.availability.live_text.clone(), Err(e) => return e };
    let check_s = s.clone(); let check_id = run_id.clone(); let check_binding = binding.clone();
    match tokio::task::spawn_blocking(move || check_s.direct.run(&rt, &actor, &check_binding, &check_id)).await {
        Ok(Ok(_)) => {}, Ok(Err(e)) => return failure(e), Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
    let receiver = live.subscribe();
    let stream = futures_util::stream::unfold((s, tenant, channel, run_id, headers, binding, live, receiver, None::<(u64, String)>), |(s, tenant, channel, run_id, headers, binding, live, mut receiver, mut previous)| async move {
        loop {
            if previous.as_ref().is_some_and(|(turn, _)| *turn == u64::MAX) { return None; }
            // Coalesce bursts of provider tokens before reauthorizing and sending
            // the next bounded snapshot; slow clients never queue every token.
            if previous.is_some() { tokio::time::sleep(std::time::Duration::from_millis(200)).await; }
            let (actor, rt) = match user(&s, &headers, &tenant).await { Ok(v) => v, Err(_) => return None };
            if channel_authorized(&rt, &actor, &channel).is_err() { return None; }
            let check_s = s.clone(); let check_id = run_id.clone(); let check_binding = binding.clone();
            let run = match tokio::task::spawn_blocking(move || check_s.direct.run(&rt, &actor, &check_binding, &check_id)).await {
                Ok(Ok(v)) => v, _ => return None,
            };
            let terminal = matches!(run.status, RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled | RunStatus::Uncertain);
            let next = if terminal {
                Some(Event::default().event("terminal").data(json!({"runId":run_id}).to_string()))
            } else {
                let snapshot = live.snapshot()?;
                if snapshot.run == run_id && !snapshot.text.is_empty() {
                    let value = (snapshot.turn, snapshot.text);
                    if previous.as_ref() != Some(&value) {
                        previous = Some(value.clone());
                        Some(Event::default().event("partial").data(json!({"runId":run_id,"turn":value.0,"text":value.1}).to_string()))
                    } else { None }
                } else if previous.take().is_some() {
                    Some(Event::default().event("reset").data(json!({"runId":run_id}).to_string()))
                } else { None }
            };
            if let Some(event) = next {
                if terminal { previous = Some((u64::MAX, String::new())); return Some((Ok::<_, std::convert::Infallible>(event), (s, tenant, channel, run_id, headers, binding, live, receiver, previous))); }
                return Some((Ok(event), (s, tenant, channel, run_id, headers, binding, live, receiver, previous)));
            }
            tokio::select! { _ = receiver.changed() => {}, _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {} }
        }
    });
    let mut response = Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(1))).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    response.headers_mut().insert("x-accel-buffering", header::HeaderValue::from_static("no"));
    response
}

async fn cancel_run<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, D: DirectStore>(
    State(s): State<Arc<App<S, A, D>>>, Path((t, c, id)): Path<(String, String, String)>, h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    let (actor, rt) = match user(&s, &h, &t).await { Ok(x) => x, Err(e) => return e };
    if let Err(e) = channel_authorized(&rt, &actor, &c) { return e; }
    let binding = match configured(&s, &t, &c) { Ok(b) => b.binding.clone(), Err(e) => return e };
    match tokio::task::spawn_blocking(move || s.direct.cancel(&rt, &actor, &binding, &id)).await {
        Ok(Ok(v)) => response(StatusCode::OK, json!({"runId":v.id,"status":status_name(v.status),"blockedReason":v.blocked_reason,"effects":effects_json(v.effects)})),
        Ok(Err(e)) => failure(e),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn effects_json(effects: Vec<pharos_server::superagent_surface::Effect>) -> Vec<Value> {
    effects
        .into_iter()
        .map(|effect| {
            json!({
                "operationId":effect.operation_id,"tool":effect.tool,"state":effect.state,
                "outcome":effect.outcome,"references":effect.references
            })
        })
        .collect()
}

async fn request<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    D: DirectStore,
>(
    State(s): State<Arc<App<S, A, D>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = channel_authorized(&rt, &actor, &c) {
        return e;
    };
    if !valid_request_key(&id) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let b = match configured(&s, &t, &c) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let binding = b.binding.clone();
    let result =
        match tokio::task::spawn_blocking(move || s.direct.request(&rt, &actor, &binding, &id))
            .await
        {
            Ok(v) => v,
            Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    match result {
        Ok(v) => response(
            StatusCode::OK,
            json!({"messageId":v.message_id,"runId":v.run_id,"status":status_name(v.status),"blockedReason":v.blocked_reason}),
        ),
        Err(e) => failure(e),
    }
}
fn status_name(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Accepted => "accepted",
        RunStatus::Blocked => "blocked",
        RunStatus::Running => "running",
        RunStatus::Waiting => "waiting",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
        RunStatus::Uncertain => "uncertain",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_server::{orchestration::Binding, superagent_surface::LiveAvailability};
    #[test]
    fn message_author_never_attributes_the_owner_name_to_the_agent() {
        assert_eq!(message_author(VisibleRole::User, "u", "a", Some("Alice")), json!({"kind":"user","actorId":"u","displayName":"Alice"}));
        assert_eq!(message_author(VisibleRole::User, "u", "a", None), json!({"kind":"user","actorId":"u"}));
        assert_eq!(message_author(VisibleRole::Assistant, "u", "a", Some("Alice")), json!({"kind":"superagent","actorId":"a"}));
    }
    #[test]
    fn context_percentage_uses_only_last_input_usage() {
        let usage = json!({"usage":{"inputTokens":25,"totalTokens":90}});
        assert_eq!(context_percent(Some(&usage), Some(100)), Some(25));
        let missing_input = json!({"usage":{"inputTokens":null,"totalTokens":90}});
        assert_eq!(context_percent(Some(&missing_input), Some(100)), None);
        assert_eq!(context_percent(Some(&usage), None), None);
        assert_eq!(context_percent(Some(&usage), Some(0)), None);
        assert_eq!(context_percent(Some(&usage), Some(10)), Some(100));
    }
    #[test]
    fn metadata_observes_worker_lifetime_without_exposing_binding_secrets() {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let live = LiveAvailability::with_cancel(cancel.clone());
        let mut configured = ConfiguredAgent {
            model: None,
            model_choices: vec![],
            availability: live.clone(),
            binding: Binding {
                tenant: "tenant".into(),
                channel: "channel".into(),
                principal: "private-principal".into(),
                member_instance: "private-membership".into(),
                agent: "agent".into(),
                model_ref: "private-model".into(),
                model_config_revision: "private-fingerprint".into(),
                max_steps: 1,
                max_tools: 0,
                budget_ms: 1000,
                human_input_allow_members: false,
                human_input_max_wait_seconds: 86400,
            },
        };
        let value = metadata(&configured, true);
        let mut legacy = value.clone();
        legacy.as_object_mut().unwrap().remove("inputConfig");
        assert_eq!(legacy, json!({"channelId":"channel","agentId":"agent","availability":"unknown", "schedulerHealth":{"progress":"unknown","lastProgressMs":null,"lastCronSuccessMs":null,"lastCronErrorMs":null,"lastCronError":null}}));
        for field in ["model", "reasoningEffort", "approvalPolicy", "sandbox", "mode"] {
            assert_eq!(value["inputConfig"][field]["writable"], false);
            assert_eq!(value["inputConfig"][field]["reason"], "hostCapabilityNotExposed");
            assert!(value["inputConfig"][field]["current"].is_null());
        }
        live.set(Availability::Ready);
        assert_eq!(metadata(&configured, true)["availability"], "ready");
        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(metadata(&configured, true)["availability"], "unavailable");
        let wire = metadata(&configured, true).to_string();
        assert!(!wire.contains("private"));
        configured.model = Some("first".into());
        configured.model_choices = vec![("opaque-first".into(), "first".into()), ("opaque-second".into(), "second".into())];
        let owner = metadata(&configured, true);
        assert_eq!(owner["inputConfig"]["model"]["current"], "first");
        assert_eq!(owner["inputConfig"]["model"]["writable"], true);
        assert_eq!(owner["inputConfig"]["models"].as_array().unwrap().len(), 2);
        let other = metadata(&configured, false);
        assert!(other["inputConfig"]["model"]["current"].is_null());
        assert_eq!(other["inputConfig"]["model"]["writable"], false);
        assert!(other["inputConfig"]["models"].as_array().unwrap().is_empty());
    }
}
