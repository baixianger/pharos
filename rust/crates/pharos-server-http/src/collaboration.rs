#[path = "collaboration_write.rs"]
mod collaboration_write;
// Hosted collaboration API. Every operation resolves live tenant membership.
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
    routing::{get, post, put},
};
use pharos_server::{
    Error, TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind, Grant, HostedAuthorOrigin},
    nodes::NodeStore,
    tenant_access::{AccessError, MembershipAuthority},
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
}
fn err(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code}})),
    )
        .into_response()
}
fn failure(e: Error) -> Response {
    match e {
        Error::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => err(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn success(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let mut a = h.get_all(header::ORIGIN).iter();
    matches!((a.next(),a.next()),(Some(v),None) if v.to_str().ok().is_some_and(|s|allowed.contains(s)))
}
fn key(h: &HeaderMap) -> Option<&str> {
    let mut a = h.get_all("idempotency-key").iter();
    match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok(),
        _ => None,
    }
}
async fn body(h: &HeaderMap, b: Body) -> Result<Value, Response> {
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return Err(err(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let b = to_bytes(b, 16384)
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&b).map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))
}
fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str()
}
fn user_actor(principal: &str, membership: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.into(),
        owner_principal_id: principal.into(),
        membership_instance: membership.into(),
        session_ref: None,
    }
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
    capability: Option<&str>,
) -> Result<(ChatActor, TenantRuntime), Response> {
    let is_agent = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer pha1_"));
    if is_agent {
        let required = capability.ok_or_else(|| err(StatusCode::FORBIDDEN, "forbidden"))?;
        let (actor, runtime, caps) = crate::agents::resolve_live_agent(h, tenant, &s.bridge)
            .await
            .map_err(|code| err(code, "forbidden"))?;
        if !caps.iter().any(|c| c == required) {
            return Err(err(StatusCode::FORBIDDEN, "forbidden"));
        }
        return Ok((actor, runtime));
    }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => err(StatusCode::UNAUTHORIZED, "unauthorized"),
            ReadError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
            ReadError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let id = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &id)
        .await
        .map_err(|e| match e {
            AccessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(&p.id, &id)
        .await
        .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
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
async fn node<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
) -> Result<(String, TenantRuntime, ChatActor), Response> {
    if h.contains_key(header::COOKIE) {
        return Err(err(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let mut a = h.get_all(header::AUTHORIZATION).iter();
    let token = match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")),
        _ => None,
    }
    .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let b = s
        .nodes
        .credential(token)
        .map_err(|_| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    if b.tenant != tenant {
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    crate::nodes::verify_node_membership(&s.bridge.tenants, &b)
        .await
        .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let id = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&b.principal, &id)
        .await
        .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    Ok((
        b.node_id,
        rt,
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: b.principal.clone(),
            owner_principal_id: b.principal,
            membership_instance: b.membership_id,
            session_ref: None,
        },
    ))
}
pub fn collaboration_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
    host_lease: Arc<pharos_server::maintenance::HostLease>,
    local_authority: pharos_server::identity::LocalSessionAuthority,
) -> Router {
    let write_app = Arc::new(App {
        bridge: bridge.clone(),
        nodes: nodes.clone(),
        origins: origins.clone(),
    });
    let writes = collaboration_write::routes(
        Arc::new(collaboration_write::LocalWrites {
            app: write_app,
            ledger: pharos_server::business::BusinessLedger::open_local(
                host_lease,
                local_authority.clone(),
            ),
            authority: local_authority,
        }),
        origins.clone(),
    );
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/agents/{agent}",
            put(add_agent::<S, A>).delete(remove_agent::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/members",
            get(members::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/members/{principal}",
            put(add_member::<S, A>).delete(remove_member::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/execution-targets",
            get(targets::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/tasks/{thread}/dispatch",
            post(dispatch::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/tasks/{thread}/dispatch/receipt",
            post(dispatch_receipt::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/tasks/{thread}/cancel",
            post(cancel::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/tasks/{thread}/review",
            post(review::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/grants/{grant}",
            put(grant::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/commands/claim",
            post(claim::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/commands/{operation}/receipt",
            post(receipt::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/commands/{operation}/cancel-control",
            post(cancel_control::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/commands/{operation}/cancel-report",
            post(cancel_report::<S, A>),
        )
        .with_state(Arc::new(App {
            bridge,
            nodes,
            origins,
        }))
        .merge(writes)
}
fn task_json(x: pharos_server::collaboration::Task) -> Value {
    let digest = x.result_digest();
    json!({"threadId":x.thread_id,"objective":x.objective,"state":x.state,"revision":x.revision,"result":x.result,"resultDigest":digest,"reviewPolicy":x.review_policy,"cancelStatus":x.cancel_status})
}
async fn task<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, th)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (p, r) = match user(&s, &h, &t, Some("channel.read")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let channel = match store.thread_channel(&th) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.task(&p, &channel, &th) {
        Ok(x) => success(task_json(x)),
        Err(e) => failure(e),
    }
}
async fn task_create<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, th)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (p, r) = match user(&s, &h, &t, Some("task.create")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let k = match key(&h) {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CreateTask>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let objective = match text(&v, "objective") {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let policy = match text(&v, "reviewPolicy") {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let channel = match store.thread_channel(&th) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.create_task(&p, k, &channel, &th, objective, policy) {
        Ok(x) => success(task_json(x)),
        Err(e) => failure(e),
    }
}
async fn grant<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, g)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, r, owner) = match node(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::PublishGrant>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    if v.get("allowedOperations") != Some(&json!(["session.send"]))
        && v.get("allowedOperations") != Some(&json!(["session.send", "desktop.control"]))
    {
        return err(StatusCode::BAD_REQUEST, "unsupported");
    }
    let channel = match text(&v, "channelId") {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let (session, expires, revision, enabled) = match (
        text(&v, "sessionRef"),
        v.get("expiresAt").and_then(Value::as_i64),
        v.get("revision").and_then(Value::as_i64),
        v.get("enabled").and_then(Value::as_bool),
    ) {
        (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let project = match v.get("projectRef") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    match r.collaboration().and_then(|s| {
        s.publish_grant(
            &owner,
            &Grant {
                id: g,
                node_id: n,
                owner_principal: owner.owner_principal_id.clone(),
                member_key: owner.member_key(),
                channel_id: channel.into(),
                session_ref: session.into(),
                project_ref: project,
                allowed_operations: serde_json::from_value(v["allowedOperations"].clone())
                    .expect("validated operations"),
                expires,
                revision,
                enabled,
            },
        )
    }) {
        Ok(()) => success(json!({"ok":true})),
        Err(e) => failure(e),
    }
}
async fn dispatch_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, th)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (p, r) = match user(&s, &h, &t, None).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let k = match key(&h) {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v: pharos_api::hosted::DispatchTask = match serde_json::from_value(v) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let channel = match store.thread_channel(&th) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.dispatch_receipt(
        &p,
        k,
        &channel,
        &th,
        &v.node_id,
        &v.grant_id,
        v.expected_revision,
    ) {
        Ok(Some(id)) => success(json!({"operationId":id,"dispatchAcceptance":"accepted"})),
        Ok(None) => err(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => failure(e),
    }
}
async fn dispatch<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, th)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (p, r) = match user(&s, &h, &t, Some("task.dispatch")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let k = match key(&h) {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::DispatchTask>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (n, g, rev) = match (
        text(&v, "nodeId"),
        text(&v, "grantId"),
        v.get("expectedRevision").and_then(Value::as_i64),
    ) {
        (Some(n), Some(g), Some(r)) => (n, g, r),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let grant = match store.grant(n, g) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let binding = match s.nodes.active_binding(&t, n) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    if binding.principal != grant.owner_principal
        || user_actor(&binding.principal, &binding.membership_id).member_key() != grant.member_key
        || crate::nodes::verify_node_membership(&s.bridge.tenants, &binding)
            .await
            .is_err()
    {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let channel = match store.thread_channel(&th) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.dispatch(&p, k, &channel, &th, n, g, rev) {
        Ok(op) => success(json!({"operationId":op,"dispatchAcceptance":"accepted"})),
        Err(e) => failure(e),
    }
}
async fn claim<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(t): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, r, owner) = match node(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if v != json!({}) {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    match r.collaboration().and_then(|s| s.claim(&n, &owner)) {
        Ok(None) => success(json!({"command":null})),
        Ok(Some(c)) => success(
            json!({"command":{"operationId":c.operation_id,"attemptId":c.operation_id,"threadId":c.thread_id,"channelId":c.channel_id,"nodeId":c.node_id,"grantId":c.grant_id,"grantRevision":c.grant_revision,"sessionRef":c.session_ref,"projectRef":c.project_ref,"leaseEpoch":c.lease_epoch,"leaseExpiresAt":c.lease_expires,"operation":"session.send","objective":c.objective}}),
        ),
        Err(e) => failure(e),
    }
}
async fn receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, op)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, r, owner) = match node(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CommandReceipt>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (attempt, epoch, kind) = match (
        text(&v, "attemptId"),
        v.get("leaseEpoch").and_then(Value::as_i64),
        text(&v, "kind"),
    ) {
        (Some(a), Some(e), Some(k)) => (a, e, k),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if attempt != op {
        return err(StatusCode::CONFLICT, "conflict");
    };
    let result = match v.get("result") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let cancel_revision = v.get("cancelRevision").and_then(Value::as_i64);
    if (kind == "cancelled") != cancel_revision.is_some()
        || (kind == "cancelled" && result.is_some())
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match r.collaboration().and_then(|s| {
        if let Some(revision) = cancel_revision {
            s.cancelled_receipt(&n, &owner, &op, epoch, revision)
        } else {
            s.receipt(&n, &owner, &op, epoch, kind, result)
        }
    }) {
        Ok(expiry) => success(json!({"ok":true,"leaseExpiresAt":expiry})),
        Err(e) => failure(e),
    }
}
async fn cancel_control<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, op)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, r, owner) = match node(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CancelControl>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let Some(epoch) = v.get("leaseEpoch").and_then(Value::as_i64) else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if v.as_object().is_none_or(|o| o.len() != 2) || text(&v, "attemptId") != Some(op.as_str()) {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match r
        .collaboration()
        .and_then(|s| s.cancel_control(&n, &owner, &op, epoch))
    {
        Ok(revision) => success(json!({"cancelRevision":revision})),
        Err(e) => failure(e),
    }
}
async fn cancel_report<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, op)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, r, owner) = match node(&s, &h, &t).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CancelReport>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (Some(epoch), Some(revision), Some(status)) = (
        v.get("leaseEpoch").and_then(Value::as_i64),
        v.get("cancelRevision").and_then(Value::as_i64),
        text(&v, "status"),
    ) else {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if v.as_object().is_none_or(|o| o.len() != 4)
        || text(&v, "attemptId") != Some(op.as_str())
        || !matches!(status, "unsupported" | "uncertain" | "not_authorized")
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match r
        .collaboration()
        .and_then(|s| s.cancel_report(&n, &owner, &op, epoch, revision, status))
    {
        Ok(()) => success(json!({"ok":true})),
        Err(e) => failure(e),
    }
}
async fn review<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, th)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (p, r) = match user(&s, &h, &t, None).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::ReviewTask>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (rev, result, approve) = match (
        v.get("revision").and_then(Value::as_i64),
        text(&v, "resultDigest"),
        v.get("approve").and_then(Value::as_bool),
    ) {
        (Some(r), Some(s), Some(a)) => (r, s, a),
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let channel = match store.thread_channel(&th) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.review(&p, &channel, &th, rev, result, approve) {
        Ok(()) => success(json!({"ok":true})),
        Err(e) => failure(e),
    }
}

async fn change_member<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    t: String,
    c: String,
    target: String,
    h: HeaderMap,
    role: &str,
    enabled: bool,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, None).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let tenant = match TenantId::parse(&t) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let target_id = target;
    let target = match s.bridge.tenants.membership_id(&target_id, &tenant).await {
        Ok(v) => user_actor(&target_id, &v),
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    match r
        .collaboration()
        .and_then(|s| s.set_member(&actor, &c, &target, role, enabled))
    {
        Ok(()) => success(json!({"ok":true})),
        Err(e) => failure(e),
    }
}
async fn add_member<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, p)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let role = match text(&v, "role") {
        Some(v @ ("member" | "reviewer")) => v,
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    change_member(s, t, c, p, h, role, true).await
}
async fn remove_member<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, p)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    change_member(s, t, c, p, h, "member", false).await
}

async fn targets<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, Some("channel.read")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let grants = match r
        .collaboration()
        .and_then(|s| s.execution_targets(&actor, &c))
    {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let mut out = Vec::new();
    for g in grants {
        let b = match s.nodes.active_binding(&t, &g.node_id) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if b.principal != g.owner_principal
            || user_actor(&b.principal, &b.membership_id).member_key() != g.member_key
            || crate::nodes::verify_node_membership(&s.bridge.tenants, &b)
                .await
                .is_err()
        {
            continue;
        }
        out.push(json!({"nodeId":g.node_id,"grantId":g.id,"sessionRef":g.session_ref,"projectRef":g.project_ref,"revision":g.revision,"expiresAt":g.expires}));
    }
    success(json!({"targets":out}))
}

async fn tasks<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, Some("channel.read")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match r.collaboration().and_then(|s| s.tasks(&actor, &c)) {
        Ok(v) => success(json!({"tasks":v.into_iter().map(task_json).collect::<Vec<_>>()})),
        Err(e) => failure(e),
    }
}

async fn change_agent<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    t: String,
    c: String,
    id: String,
    h: HeaderMap,
    role: &str,
    enabled: bool,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, None).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let registry = match pharos_server::agents::Registry::open(&r) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let a = match registry.candidate_by_id(&id) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::NOT_FOUND, "notFound"),
    };
    let tenant = match TenantId::parse(&t) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let current = match s.bridge.tenants.membership_id(&a.owner, &tenant).await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    if current != a.membership {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let target = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: a.id,
        owner_principal_id: a.owner,
        membership_instance: current,
        session_ref: a.session_ref,
    };
    match r
        .collaboration()
        .and_then(|s| s.set_member(&actor, &c, &target, role, enabled))
    {
        Ok(()) => success(json!({"ok":true})),
        Err(e) => failure(e),
    }
}

async fn add_agent<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let role = match text(&v, "role") {
        Some(v @ ("member" | "reviewer")) => v,
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    change_agent(s, t, c, id, h, role, true).await
}
async fn remove_agent<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    change_agent(s, t, c, id, h, "member", false).await
}

async fn members<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, Some("channel.read")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let members = match r.collaboration().and_then(|s| s.members(&actor, &c)) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let tenant = match TenantId::parse(&t) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let mut output = Vec::new();
    for m in members {
        let current = match s
            .bridge
            .tenants
            .membership_id(&m.owner_principal_id, &tenant)
            .await
        {
            Ok(v) => v,
            Err(AccessError::Denied) => continue,
            Err(AccessError::Unavailable) => {
                return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
            }
        };
        if current != m.membership_instance {
            continue;
        }
        if m.kind == ChatActorKind::Agent {
            let registry = match pharos_server::agents::Registry::open(&r) {
                Ok(v) => v,
                Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            };
            match registry.candidate_by_id(&m.actor_id) {
                Ok(a) if a.owner == m.owner_principal_id && a.membership == current => (),
                _ => continue,
            }
        }
        output.push(json!({"kind":match m.kind{ChatActorKind::User=>"user",ChatActorKind::Agent=>"agent"},"actorId":m.actor_id,"ownerPrincipalId":m.owner_principal_id,"sessionRef":m.session_ref,"role":m.role}));
    }
    success(json!({"members":output}))
}

async fn cancel<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, thread)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (actor, r) = match user(&s, &h, &t, Some("task.dispatch")).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CancelTask>(v.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let rev = match v.get("expectedRevision").and_then(Value::as_i64) {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let store = match r.collaboration() {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let channel = match store.thread_channel(&thread) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    match store.cancel(&actor, &channel, &thread, rev) {
        Ok(v) => success(task_json(v)),
        Err(e) => failure(e),
    }
}

/// Deliberately partial PostgreSQL human-only write router for isolated testing.
/// It does not enable the full Host and does not mount any other operation.
pub async fn postgres_human_write_router(
    authority: pharos_server::identity::PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let identity = authority.checked_store();
    let ledger = pharos_server::business::BusinessLedger::open_postgres(&identity)
        .await
        .map_err(|_| "business unavailable")?;
    Ok(collaboration_write::routes(
        Arc::new(collaboration_write::PgWrites { authority, ledger }),
        origins,
    ))
}
