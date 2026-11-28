//! Feedback HTTP surface. Host must explicitly mount with trusted configuration.
use crate::server_identity::{
    ReadError,
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use pharos_server::{
    Error, TenantId, TenantRuntime,
    feedback::{Actor, Authority, Ledger, Submission, Target},
    tenant_access::MembershipAuthority,
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

/// Operator-owned config; None disables submissions for this channel. No caller
/// can select a repository or supply a credential in request data.
pub trait FeedbackConfig: Send + Sync + 'static {
    fn target(&self, tenant: &str, channel: &str) -> Option<Target>;
}
struct App<S, A, C> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    config: C,
    origins: HashSet<String>,
}
fn response(code: StatusCode, v: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn error(code: StatusCode, name: &str) -> Response {
    response(code, json!({"error":{"code":name}}))
}
fn failure(e: Error) -> Response {
    match e {
        Error::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => error(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn view(r: pharos_server::feedback::Receipt) -> Value {
    json!({"receipt":r.id,"status":r.state,"issue":match (r.issue_number,r.issue_url) {(Some(n),Some(u))=>Some(json!({"number":n,"url":u})),_=>None},"sourceThreadId":r.source_thread})
}
fn key(h: &HeaderMap) -> Option<&str> {
    let mut v = h.get_all("idempotency-key").iter();
    match (v.next(), v.next()) {
        (Some(x), None) => x
            .to_str()
            .ok()
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)),
        _ => None,
    }
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let mut v = h.get_all(header::ORIGIN).iter();
    matches!((v.next(),v.next()),(Some(x),None) if x.to_str().ok().is_some_and(|s|allowed.contains(s)))
}
struct Current<'a> {
    rt: &'a TenantRuntime,
    actor: pharos_server::collaboration::ChatActor,
}
impl Authority for Current<'_> {
    fn allowed(&self, _tenant: &str, actor: &Actor, channel: &str, thread: Option<&str>) -> bool {
        if actor.kind
            != match self.actor.kind {
                pharos_server::collaboration::ChatActorKind::User => "user",
                pharos_server::collaboration::ChatActorKind::Agent => "agent",
            }
            || actor.id != self.actor.actor_id
            || actor.owner != self.actor.owner_principal_id
            || actor.membership != self.actor.membership_instance
        {
            return false;
        }
        let Ok(store) = self.rt.collaboration() else {
            return false;
        };
        if store.threads(&self.actor, channel).is_err() {
            return false;
        }
        thread.is_none_or(|id| store.thread_channel(id).is_ok_and(|c| c == channel))
    }
}
async fn current<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static, C>(
    s: &App<S, A, C>,
    h: &HeaderMap,
    t: &str,
) -> Result<
    (
        Actor,
        pharos_server::collaboration::ChatActor,
        TenantRuntime,
    ),
    Response,
> {
    if h.contains_key(header::AUTHORIZATION) {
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
    let id = TenantId::parse(t).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &id)
        .await
        .map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let m = s
        .bridge
        .tenants
        .membership_id(&p.id, &id)
        .await
        .map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let actor = Actor {
        kind: "user".into(),
        id: p.id.clone(),
        owner: p.id.clone(),
        membership: m.clone(),
    };
    let chat = pharos_server::collaboration::ChatActor {
        kind: pharos_server::collaboration::ChatActorKind::User,
        actor_id: p.id.clone(),
        owner_principal_id: p.id,
        membership_instance: m,
        session_ref: None,
    };
    Ok((actor, chat, rt))
}
pub fn feedback_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    config: C,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/agent-feedback",
            post(agent_submit::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/agent-feedback/requests/{key}",
            axum::routing::get(agent_request::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/agent-feedback/config",
            axum::routing::get(agent_config::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback",
            post(submit::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/config",
            axum::routing::get(feedback_config::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/security-releases",
            post(request_security_release::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/security-reviews/{request}",
            axum::routing::get(security_review_payload::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/security-reviews/{request}/decision",
            post(security_review_decision::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/security-reviews/{request}/view",
            post(confirm_security_review_view::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/reviews/{request}",
            axum::routing::get(review_payload::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}/reviews/{request}/view",
            post(confirm_review_view::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/{receipt}",
            axum::routing::get(get::<S, A, C>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/feedback/requests/{key}",
            axum::routing::get(request::<S, A, C>),
        )
        .with_state(Arc::new(App {
            bridge,
            config,
            origins,
        }))
}
async fn submit<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    submit_authenticated(&s, &t, &c, &h, body, actor, chat, rt).await
}
async fn submit_authenticated<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    s: &App<S, A, C>,
    t: &str,
    c: &str,
    h: &HeaderMap,
    body: Body,
    actor: Actor,
    chat: pharos_server::collaboration::ChatActor,
    rt: TenantRuntime,
) -> Response {
    let Some(target) = s.config.target(t, c) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "unconfigured");
    };
    let Some(key) = key(h) else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let b = match to_bytes(body, 128 * 1024).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: pharos_api::feedback::SubmitFeedback = match serde_json::from_slice(&b) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if parsed.config_revision != target.revision {
        return error(StatusCode::CONFLICT, "configurationChanged");
    }
    let security_class = match parsed.security_class.as_str() {
        "public_feedback" => pharos_server::feedback::SecurityClass::PublicFeedback,
        "private_security" => pharos_server::feedback::SecurityClass::PrivateSecurity,
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    let mut ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match ledger.submit(
        &auth,
        &actor,
        c,
        &target,
        key,
        &Submission {
            security_class,
            title: parsed.title,
            body: parsed.body,
            source_thread: parsed.source_thread_id,
            review_thread: parsed.review_thread_id,
            return_to_thread: parsed.return_to_thread,
        },
    ) {
        Ok(r) => response(StatusCode::ACCEPTED, view(r)),
        Err(e) => failure(e),
    }
}
// Agent credentials are admitted only on these separate endpoints; cookie sessions
// never become Agent identities, and channel.post does not grant this capability.
async fn agent_current<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C,
>(
    s: &App<S, A, C>,
    h: &HeaderMap,
    tenant: &str,
) -> Result<
    (
        Actor,
        pharos_server::collaboration::ChatActor,
        TenantRuntime,
    ),
    Response,
> {
    let (chat, rt, caps) = crate::agents::resolve_live_agent(h, tenant, &s.bridge)
        .await
        .map_err(|status| error(status, "unauthorized"))?;
    if !caps.iter().any(|cap| cap == "feedback.submit") {
        return Err(error(StatusCode::FORBIDDEN, "forbidden"));
    }
    let actor = Actor {
        kind: "agent".into(),
        id: chat.actor_id.clone(),
        owner: chat.owner_principal_id.clone(),
        membership: chat.membership_instance.clone(),
    };
    Ok((actor, chat, rt))
}
async fn agent_submit<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let (actor, chat, rt) = match agent_current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    submit_authenticated(&s, &t, &c, &h, body, actor, chat, rt).await
}
async fn agent_request<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, chat, rt) = match agent_current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    let ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match ledger.request(&auth, &actor, &c, &key) {
        Ok(r) => response(StatusCode::OK, view(r)),
        Err(e) => failure(e),
    }
}
async fn agent_config<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, chat, rt) = match agent_current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    if !auth.allowed(&t, &actor, &c, None) {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let configured = s.config.target(&t, &c).map(|v| json!({"repository":format!("{}/{}",v.owner,v.repo),"revision":v.revision,"reviewRequired":v.review_required}));
    response(StatusCode::OK, json!({"configured":configured}))
}
async fn get<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    let ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match ledger.get(&auth, &actor, &c, &id) {
        Ok(r) => response(StatusCode::OK, view(r)),
        Err(e) => failure(e),
    }
}

async fn request<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    let ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match ledger.request(&auth, &actor, &c, &key) {
        Ok(r) => response(StatusCode::OK, view(r)),
        Err(e) => failure(e),
    }
}

async fn feedback_config<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth = Current {
        rt: &rt,
        actor: chat,
    };
    if !auth.allowed(&t, &actor, &c, None) {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let configured = s
        .config
        .target(&t, &c)
        .map(|v| json!({"repository":format!("{}/{}",v.owner,v.repo),"revision":v.revision,"reviewRequired":v.review_required}));
    response(StatusCode::OK, json!({"configured":configured}))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecurityReleaseRequest {
    review_thread_id: String,
    #[serde(default)]
    previous_request_id: Option<String>,
}
async fn request_security_release<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let Some(idempotency_key) = key(&h) else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let data = match to_bytes(body, 4096).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: SecurityReleaseRequest = match serde_json::from_slice(&data) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let (viewer, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = match rt.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let members = match store.members(&chat, &c) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    if !members.iter().any(|m| {
        m.kind == pharos_server::collaboration::ChatActorKind::User
            && m.actor_id == viewer.id
            && m.membership_instance == viewer.membership
            && matches!(m.role.as_str(), "owner" | "reviewer")
    }) {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let mut ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let p = match ledger.review_payload(&c, &id) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    if p.security_class != pharos_server::feedback::SecurityClass::PrivateSecurity
        || s.config.target(&t, &c).as_ref() != Some(&p.target)
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let tid = match TenantId::parse(&t) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::NOT_FOUND, "notFound"),
    };
    if s.bridge
        .tenants
        .membership_id(&p.actor.owner, &tid)
        .await
        .ok()
        .as_deref()
        != Some(p.actor.membership.as_str())
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let kind = match p.actor.kind.as_str() {
        "user" if p.actor.id == p.actor.owner => pharos_server::collaboration::ChatActorKind::User,
        "agent" => match pharos_server::agents::Registry::open(&rt)
            .and_then(|r| r.candidate_by_id(&p.actor.id))
        {
            Ok(a)
                if a.owner == p.actor.owner
                    && a.membership == p.actor.membership
                    && a.capabilities.iter().any(|x| x == "feedback.submit") =>
            {
                pharos_server::collaboration::ChatActorKind::Agent
            }
            _ => return error(StatusCode::NOT_FOUND, "notFound"),
        },
        _ => return error(StatusCode::NOT_FOUND, "notFound"),
    };
    let source_actor = pharos_server::collaboration::ChatActor {
        kind,
        actor_id: p.actor.id,
        owner_principal_id: p.actor.owner,
        membership_instance: p.actor.membership,
        session_ref: None,
    };
    if !store
        .threads(&source_actor, &c)
        .ok()
        .is_some_and(|threads| {
            threads.iter().any(|t| {
                t.thread_id == parsed.review_thread_id && t.channel_id == c && t.status == "open"
            })
        })
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let hash: String = p.payload_hash.iter().map(|b| format!("{b:02x}")).collect();
    let source = pharos_server::human_requests::Source {
        kind: "feedback_security_release".into(),
        id: id.clone(),
        revision: p.target.revision,
        hash: hash.clone(),
    };
    let p_payload_hash = p.payload_hash.clone();
    if let Some(previous) = parsed.previous_request_id.as_deref() {
        let decision = match rt.human_source_decision(&source_actor, &c, previous, &source) {
            Ok(Some(v)) => v,
            _ => return error(StatusCode::CONFLICT, "conflict"),
        };
        if decision.answer.option_id.as_deref() != Some("keep_private") {
            return error(StatusCode::CONFLICT, "conflict");
        }
        let (p, m) = match rt.human_decision_responder(&source_actor, &c, previous, &source) {
            Ok(Some(v)) => v,
            _ => return error(StatusCode::FORBIDDEN, "forbidden"),
        };
        if s.bridge
            .tenants
            .membership_id(&p, &tid)
            .await
            .ok()
            .as_deref()
            != Some(m.as_str())
        {
            return error(StatusCode::FORBIDDEN, "forbidden");
        }
        if !ledger
            .review_viewed(&id, previous, &p, &m, &p_payload_hash)
            .unwrap_or(false)
        {
            return error(StatusCode::FORBIDDEN, "forbidden");
        }
        if rt
            .human_source_ack(&source_actor, &c, previous, &source, &decision.id)
            .is_err()
        {
            return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        }
    }
    let attempt = match ledger.reserve_security_attempt(
        &c,
        &id,
        &viewer.id,
        &viewer.membership,
        idempotency_key,
        &parsed.review_thread_id,
        parsed.previous_request_id.as_deref(),
        &p.payload_hash,
        &source.revision,
    ) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let spec = pharos_server::human_requests::Spec {
        kind: "approval".into(),
        question: "Review this private security feedback before allowing public publication."
            .into(),
        options: vec![
            pharos_server::human_requests::OptionItem {
                id: "publish".into(),
                label: "Publish".into(),
            },
            pharos_server::human_requests::OptionItem {
                id: "keep_private".into(),
                label: "Keep private".into(),
            },
        ],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    match rt.create_human_request(
        &source_actor,
        &c,
        &parsed.review_thread_id,
        &format!("feedback-security-release-v3-{}", attempt.id),
        &spec,
        &source,
    ) {
        Ok(r) => match ledger.bind_security_request(&attempt.id, &r.id) {
            Ok(()) => response(
                StatusCode::OK,
                json!({"attemptId":attempt.id,"requestId":r.id}),
            ),
            Err(e) => failure(e),
        },
        Err(e) => failure(e),
    }
}
async fn review_payload<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id, request)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    review_payload_inner(s, t, c, id, request, h, false).await
}
async fn security_review_payload<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id, request)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    review_payload_inner(s, t, c, id, request, h, true).await
}
async fn review_payload_inner<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    s: Arc<App<S, A, C>>,
    t: String,
    c: String,
    id: String,
    request: String,
    h: HeaderMap,
    security: bool,
) -> Response {
    let (viewer, chat, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = match rt.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let members = match store.members(&chat, &c) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    if !members.iter().any(|m| {
        m.kind == pharos_server::collaboration::ChatActorKind::User
            && m.actor_id == viewer.id
            && m.owner_principal_id == viewer.owner
            && m.membership_instance == viewer.membership
            && matches!(m.role.as_str(), "owner" | "reviewer")
    }) {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let requests = match rt.human_requests(&chat, &c, None) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let Some(hr) = requests.into_iter().find(|r| r.id == request) else {
        return error(StatusCode::NOT_FOUND, "notFound");
    };
    if hr.source_kind
        != if security {
            "feedback_security_release"
        } else {
            "feedback"
        }
        || hr.source_id != id
        || !matches!(hr.spec.eligible.as_str(), "members" | "reviewers")
        || hr.spec.kind != "approval"
        || !matches!(hr.state.as_str(), "pending" | "answered")
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    if security
        && (hr.spec.eligible != "reviewers"
            || hr.spec.options.len() != 2
            || !hr.spec.options.iter().any(|o| o.id == "publish")
            || !hr.spec.options.iter().any(|o| o.id == "keep_private"))
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    if hr.spec.expires_at.is_some_and(|deadline| {
        deadline <= 0
            || std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(true, |now| now.as_secs() >= deadline as u64)
    }) {
        return error(StatusCode::CONFLICT, "expired");
    }
    let ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let p = match ledger.review_payload(&c, &id) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    if security
        && (p.security_class != pharos_server::feedback::SecurityClass::PrivateSecurity
            || s.config.target(&t, &c).as_ref() != Some(&p.target))
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    if !security && p.security_class != pharos_server::feedback::SecurityClass::PublicFeedback {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let hash: String = p.payload_hash.iter().map(|b| format!("{b:02x}")).collect();
    if !matches!(p.actor.kind.as_str(), "user" | "agent")
        || (!security && p.review_thread.as_deref() != Some(hr.thread_id.as_str()))
        || hr.source_hash != hash
        || hr.source_revision != p.target.revision
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let tid = match TenantId::parse(&t) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::FORBIDDEN, "forbidden"),
    };
    if s.bridge
        .tenants
        .membership_id(&p.actor.owner, &tid)
        .await
        .ok()
        .as_deref()
        != Some(p.actor.membership.as_str())
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    let source = pharos_server::human_requests::Source {
        kind: if security {
            "feedback_security_release"
        } else {
            "feedback"
        }
        .into(),
        id: id.clone(),
        revision: p.target.revision.clone(),
        hash: hash.clone(),
    };
    let source_kind = match p.actor.kind.as_str() {
        "user" if p.actor.id == p.actor.owner => pharos_server::collaboration::ChatActorKind::User,
        "agent" => {
            let agent = match pharos_server::agents::Registry::open(&rt)
                .and_then(|registry| registry.candidate_by_id(&p.actor.id))
            {
                Ok(agent)
                    if agent.owner == p.actor.owner
                        && agent.membership == p.actor.membership
                        && agent
                            .capabilities
                            .iter()
                            .any(|cap| cap == "feedback.submit") =>
                {
                    agent
                }
                _ => return error(StatusCode::NOT_FOUND, "notFound"),
            };
            let _ = agent;
            pharos_server::collaboration::ChatActorKind::Agent
        }
        _ => return error(StatusCode::NOT_FOUND, "notFound"),
    };
    let original = pharos_server::collaboration::ChatActor {
        kind: source_kind,
        actor_id: p.actor.id.clone(),
        owner_principal_id: p.actor.owner.clone(),
        membership_instance: p.actor.membership.clone(),
        session_ref: None,
    };
    if security {
        let attempt = match ledger.security_attempt(&id) {
            Ok(Some(v)) => v,
            _ => return error(StatusCode::NOT_FOUND, "notFound"),
        };
        if attempt.channel != c
            || attempt.payload_hash != p.payload_hash
            || attempt.config_revision != p.target.revision
            || attempt.human_request.as_deref() != Some(request.as_str())
            || attempt.review_thread != hr.thread_id
        {
            return error(StatusCode::NOT_FOUND, "notFound");
        }
        let key = format!("feedback-security-release-v3-{}", attempt.id);
        if !store
            .human_request_by_key(&original, &c, &key, &source)
            .ok()
            .flatten()
            .is_some_and(|r| r.id == request)
        {
            return error(StatusCode::NOT_FOUND, "notFound");
        }
    }
    if rt
        .human_source_decision(&original, &c, &request, &source)
        .is_err()
    {
        return error(StatusCode::NOT_FOUND, "notFound");
    }
    response(
        StatusCode::OK,
        json!({"securityClass":match p.security_class {pharos_server::feedback::SecurityClass::PublicFeedback=>"public_feedback",pharos_server::feedback::SecurityClass::PrivateSecurity=>"private_security"},"title":p.title,"body":p.body,"repository":format!("{}/{}",p.target.owner,p.target.repo),"returnToThread":p.return_to_thread,"sourceThreadId":p.source_thread,"reviewThreadId":if security {Some(hr.thread_id.clone())} else {p.review_thread.clone()},"payloadHash":hash,"sourceRevision":p.target.revision}),
    )
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecurityDecision {
    revision: i64,
    answer: pharos_server::human_requests::Answer,
    payload_hash: String,
    source_revision: String,
}
async fn security_review_decision<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id, request)): Path<(String, String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(key) = key(&h) else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(body, 4096).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let v: SecurityDecision = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if !matches!(
        v.answer.option_id.as_deref(),
        Some("publish" | "keep_private")
    ) || v.answer.text.is_some()
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (viewer, actor, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let check = review_payload_inner(
        s.clone(),
        t.clone(),
        c.clone(),
        id.clone(),
        request.clone(),
        h.clone(),
        true,
    )
    .await;
    if check.status() != StatusCode::OK {
        return check;
    }
    let (current_viewer, _, _) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if current_viewer != viewer {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let payload = match ledger.review_payload(&c, &id) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let actual: String = payload
        .payload_hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != v.payload_hash || payload.target.revision != v.source_revision {
        return error(StatusCode::CONFLICT, "conflict");
    }
    match ledger.review_viewed(
        &id,
        &request,
        &viewer.id,
        &viewer.membership,
        &payload.payload_hash,
    ) {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::FORBIDDEN, "reviewRequired"),
        Err(e) => return failure(e),
    }
    let source = pharos_server::human_requests::Source {
        kind: "feedback_security_release".into(),
        id,
        revision: v.source_revision,
        hash: v.payload_hash,
    };
    match rt
        .human_decide_security_release(&actor, &c, &request, v.revision, key, &v.answer, &source)
    {
        Ok(d) => response(StatusCode::OK, json!({"decision":d})),
        Err(e) => failure(e),
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfirmView {
    payload_hash: String,
    source_revision: String,
}
async fn confirm_review_view<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id, request)): Path<(String, String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    confirm_review_view_inner(s, t, c, id, request, h, body, false).await
}
async fn confirm_security_review_view<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    State(s): State<Arc<App<S, A, C>>>,
    Path((t, c, id, request)): Path<(String, String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    confirm_review_view_inner(s, t, c, id, request, h, body, true).await
}
async fn confirm_review_view_inner<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    C: FeedbackConfig,
>(
    s: Arc<App<S, A, C>>,
    t: String,
    c: String,
    id: String,
    request: String,
    h: HeaderMap,
    body: Body,
    security: bool,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let b = match to_bytes(body, 1024).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: ConfirmView = match serde_json::from_slice(&b) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let initial = match current(&s, &h, &t).await {
        Ok((actor, _, _)) => actor,
        Err(e) => return e,
    };
    let check = review_payload_inner(
        s.clone(),
        t.clone(),
        c.clone(),
        id.clone(),
        request.clone(),
        h.clone(),
        security,
    )
    .await;
    if check.status() != StatusCode::OK {
        return check;
    }
    let b = match to_bytes(check.into_body(), 131072).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let p: Value = match serde_json::from_slice(&b) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    if p["payloadHash"].as_str() != Some(parsed.payload_hash.as_str())
        || p["sourceRevision"].as_str() != Some(parsed.source_revision.as_str())
    {
        return error(StatusCode::CONFLICT, "conflict");
    }
    let (viewer, _, rt) = match current(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if viewer != initial {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let mut ledger = match Ledger::open(&rt) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let payload = match ledger.review_payload(&c, &id) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let actual: String = payload
        .payload_hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != parsed.payload_hash || payload.target.revision != parsed.source_revision {
        return error(StatusCode::CONFLICT, "conflict");
    }
    match ledger.record_review_view(
        &id,
        &request,
        &viewer.id,
        &viewer.membership,
        &payload.payload_hash,
    ) {
        Ok(()) => response(StatusCode::OK, json!({"ok":true})),
        Err(e) => failure(e),
    }
}
