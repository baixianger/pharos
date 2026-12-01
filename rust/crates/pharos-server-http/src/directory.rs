//! Explicitly published directory. Discovery and execution remain on the Node.
use crate::{
    node_stream::NodeStreamHub,
    nodes::verify_node_membership,
    server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    },
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use pharos_api::directory::{DirectoryNode, DirectorySession, PresenceInput, SessionInput};
use pharos_server::{
    TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    nodes::{NodeBinding, NodeError, NodeStore},
    tenant_access::{AccessError, MembershipAuthority},
    tenant_directory::{Directory, PublishedSession},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    streams: NodeStreamHub,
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
fn unauthorized() -> Response {
    err(StatusCode::UNAUTHORIZED, "unauthorized")
}
fn forbidden() -> Response {
    err(StatusCode::FORBIDDEN, "forbidden")
}
fn unavailable() -> Response {
    err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}
fn invalid() -> Response {
    err(StatusCode::BAD_REQUEST, "invalidRequest")
}
fn ok(v: serde_json::Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn valid(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn opaque(s: &str) -> bool {
    valid(s, 128)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
}
fn timestamp() -> Result<i64, Response> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|x| x.as_secs() as i64)
        .map_err(|_| unavailable())
}
fn freshness(last: Option<i64>, now: i64) -> &'static str {
    match last {
        None => "unknown",
        Some(t) if t <= now && now - t <= 120 => "recent",
        Some(_) => "stale",
    }
}
fn actor(id: &str, membership: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: id.into(),
        owner_principal_id: id.into(),
        membership_instance: membership.into(),
        session_ref: None,
    }
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    t: &str,
) -> Result<(String, String, TenantRuntime), Response> {
    if !crate::human_client::human_headers(h) {
        return Err(unauthorized());
    }
    if h.contains_key(header::ORIGIN) && !crate::human_client::origin(h, &s.origins) { return Err(forbidden()); }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => unauthorized(),
            ReadError::Invalid => invalid(),
            ReadError::Denied => forbidden(),
            _ => unavailable(),
        })?;
    let id = TenantId::parse(t).map_err(|_| forbidden())?;
    let (_, rt) = s.bridge.tenants.resolve(&p.id, &id).await.map_err(access)?;
    let m = s
        .bridge
        .tenants
        .membership_id(&p.id, &id)
        .await
        .map_err(access)?;
    Ok((p.id, m, rt))
}
fn access(e: AccessError) -> Response {
    match e {
        AccessError::Denied => forbidden(),
        AccessError::Unavailable => unavailable(),
    }
}
async fn node<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    t: &str,
) -> Result<(NodeBinding, TenantRuntime), Response> {
    if h.contains_key(header::COOKIE) {
        return Err(unauthorized());
    }
    let mut values = h.get_all(header::AUTHORIZATION).iter();
    let token = match (values.next(), values.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")),
        _ => None,
    }
    .ok_or_else(unauthorized)?;
    let b = s.nodes.credential(token).map_err(|e| match e {
        NodeError::Unavailable => unavailable(),
        _ => unauthorized(),
    })?;
    if b.tenant != t {
        return Err(forbidden());
    }
    let active = s.nodes.active_binding(t, &b.node_id).map_err(|e| match e {
        NodeError::Unavailable => unavailable(),
        _ => forbidden(),
    })?;
    if active.principal != b.principal || active.membership_id != b.membership_id {
        return Err(forbidden());
    }
    verify_node_membership(&s.bridge.tenants, &b)
        .await
        .map_err(access)?;
    let id = TenantId::parse(t).map_err(|_| forbidden())?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&b.principal, &id)
        .await
        .map_err(access)?;
    Ok((b, rt))
}
async fn body<T: serde::de::DeserializeOwned>(h: &HeaderMap, b: Body) -> Result<T, Response> {
    if h.get_all(header::CONTENT_TYPE).iter().count() != 1
        || h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            != Some("application/json")
    {
        return Err(invalid());
    }
    let data = to_bytes(b, 16384).await.map_err(|_| invalid())?;
    serde_json::from_slice(&data).map_err(|_| invalid())
}
fn channels(rt: &TenantRuntime, p: &str, m: &str) -> Result<HashSet<String>, Response> {
    let store = rt.collaboration().map_err(|_| unavailable())?;
    Ok(store
        .channels(&actor(p, m))
        .map_err(|_| unavailable())?
        .into_iter()
        .map(|c| c.channel_id)
        .collect())
}
pub fn directory_router<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    streams: NodeStreamHub,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route("/api/v1/tenants/{tenant}/nodes", get(list_nodes::<S, A>))
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/presence",
            put(heartbeat::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/sessions/{session}",
            put(publish::<S, A>).delete(remove::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/sessions",
            get(list_sessions::<S, A>),
        )
        .with_state(Arc::new(App {
            bridge,
            nodes,
            streams,
            origins,
        }))
}
async fn heartbeat<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(t): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v: PresenceInput = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !valid(&v.display_name, 200) {
        return invalid();
    }
    let time = match timestamp() {
        Ok(x) => x,
        Err(e) => return e,
    };
    match Directory::open(&rt).and_then(|d| {
        d.heartbeat(
            &n.node_id,
            &n.principal,
            &n.membership_id,
            &v.display_name,
            time,
        )
    }) {
        Ok(()) => ok(json!({"ok":true})),
        Err(_) => unavailable(),
    }
}
async fn publish<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, session)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !opaque(&session) {
        return invalid();
    };
    let v: SessionInput = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let unique: HashSet<_> = v.channel_ids.iter().collect();
    if !valid(&v.name, 200)
        || v.provider_type.as_deref().is_some_and(|x| !valid(x, 128))
        || v.project_ref.as_deref().is_some_and(|x| !opaque(x))
        || v.channel_ids.len() > 100
        || unique.len() != v.channel_ids.len()
        || v.channel_ids.iter().any(|x| !opaque(x))
    {
        return invalid();
    }
    if let Some(ref project) = v.project_ref {
        match rt.projects().and_then(|s| s.list()) {
            Ok(items) if items.iter().any(|p| &p.project_id == project) => (),
            Ok(_) => return invalid(),
            Err(_) => return unavailable(),
        }
    }
    if !v.channel_ids.is_empty() {
        let allowed = match channels(&rt, &n.principal, &n.membership_id) {
            Ok(x) => x,
            Err(e) => return e,
        };
        if v.channel_ids.iter().any(|x| !allowed.contains(x)) {
            return forbidden();
        }
    }
    let mut d = match Directory::open(&rt) {
        Ok(x) => x,
        Err(_) => return unavailable(),
    };
    let record = PublishedSession {
        node_id: n.node_id.clone(),
        session_ref: session,
        owner: n.principal.clone(),
        membership: n.membership_id.clone(),
        name: v.name,
        provider: v.provider_type,
        project: v.project_ref,
        channels: v.channel_ids,
    };
    if d.upsert(&record).is_err() {
        return unavailable();
    }
    let pres = match d.presence(&n.node_id) {
        Ok(p) => p.filter(|p| p.owner == n.principal && p.membership == n.membership_id),
        Err(_) => return unavailable(),
    };
    let last = pres.map(|p| p.last_seen);
    let now = match timestamp() {
        Ok(x) => x,
        Err(e) => return e,
    };
    ok(
        json!({"session":DirectorySession{session_ref:record.session_ref,node_id:record.node_id,name:record.name,provider_type:record.provider,project_ref:record.project,owner_principal_id:record.owner,channel_ids:record.channels,presence:freshness(last,now),last_seen_at:last}}),
    )
}
async fn remove<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, session)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (n, rt) = match node(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !opaque(&session) {
        return invalid();
    }
    match Directory::open(&rt)
        .and_then(|mut d| d.remove(&n.node_id, &session, &n.principal, &n.membership_id))
    {
        Ok(()) => ok(json!({"removed":true})),
        Err(_) => unavailable(),
    }
}
async fn visible<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    t: &str,
    p: &str,
    m: &str,
    rt: &TenantRuntime,
) -> Result<(Vec<NodeBinding>, Vec<PublishedSession>), Response> {
    let all = s.nodes.active_bindings(t).map_err(|_| unavailable())?;
    let mut nodes = Vec::new();
    for n in all {
        match verify_node_membership(&s.bridge.tenants, &n).await {
            Ok(()) => nodes.push(n),
            Err(AccessError::Denied) => (),
            Err(_) => return Err(unavailable()),
        }
    }
    let mut counts = HashMap::new();
    for n in &nodes {
        *counts.entry(n.node_id.clone()).or_insert(0usize) += 1;
    }
    nodes.retain(|n| counts[&n.node_id] == 1);
    let map: HashMap<_, _> = nodes.iter().map(|n| (n.node_id.as_str(), n)).collect();
    let entries = Directory::open(rt)
        .and_then(|d| d.sessions())
        .map_err(|_| unavailable())?;
    let mut mine = None;
    let mut owners: HashMap<(String, String), HashSet<String>> = HashMap::new();
    let mut result = Vec::new();
    for mut item in entries {
        let Some(n) = map.get(item.node_id.as_str()) else {
            continue;
        };
        if n.principal != item.owner || n.membership_id != item.membership {
            continue;
        }
        if item.owner == p && item.membership == m {
            result.push(item);
            continue;
        }
        if item.channels.is_empty() {
            continue;
        }
        if mine.is_none() {
            mine = Some(channels(rt, p, m)?)
        }
        let key = (item.owner.clone(), item.membership.clone());
        if !owners.contains_key(&key) {
            owners.insert(key.clone(), channels(rt, &item.owner, &item.membership)?);
        }
        let allowed = mine.as_ref().unwrap();
        let owner = &owners[&key];
        item.channels
            .retain(|c| allowed.contains(c) && owner.contains(c));
        if !item.channels.is_empty() {
            result.push(item)
        }
    }
    Ok((nodes, result))
}
async fn list_nodes<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(t): Path<String>,
    h: HeaderMap,
) -> Response {
    let (p, m, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let (nodes, sessions) = match visible(&s, &t, &p, &m, &rt).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let id = match TenantId::parse(&t) {
        Ok(x) => x,
        Err(_) => return forbidden(),
    };
    let admin = match s.bridge.tenants.is_admin(&p, &id).await {
        Ok(x) => x,
        Err(e) => return access(e),
    };
    let shared: HashSet<_> = sessions.iter().map(|v| v.node_id.as_str()).collect();
    let d = match Directory::open(&rt) {
        Ok(x) => x,
        Err(_) => return unavailable(),
    };
    let now = match timestamp() {
        Ok(x) => x,
        Err(e) => return e,
    };
    let mut out = Vec::new();
    for n in nodes {
        if n.principal != p && !admin && !shared.contains(n.node_id.as_str()) {
            continue;
        }
        let pres = match d.presence(&n.node_id) {
            Ok(x) => x.filter(|x| x.owner == n.principal && x.membership == n.membership_id),
            Err(_) => return unavailable(),
        };
        let published_seen = pres.as_ref().map(|x| x.last_seen);
        let stream = s.streams.directory_presence(&t, &n.node_id);
        let last = published_seen.max(stream.as_ref().map(|(_, seen, _)| *seen));
        let presence = match stream.as_ref() {
            Some((true, seen, _)) if freshness(Some(*seen), now) == "recent" => "recent",
            _ if last.is_some() => "stale",
            _ => "unknown",
        };
        let display_name = pres
            .map(|x| x.display_name)
            .or_else(|| stream.and_then(|(_, _, name)| name))
            .unwrap_or(n.local_node_id);
        out.push(DirectoryNode {
            node_id: n.node_id,
            display_name,
            owner_principal_id: n.principal,
            presence,
            last_seen_at: last,
        });
    }
    ok(json!({"nodes":out}))
}
async fn list_sessions<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(t): Path<String>,
    h: HeaderMap,
) -> Response {
    let (p, m, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let (_, sessions) = match visible(&s, &t, &p, &m, &rt).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let d = match Directory::open(&rt) {
        Ok(x) => x,
        Err(_) => return unavailable(),
    };
    let now = match timestamp() {
        Ok(x) => x,
        Err(e) => return e,
    };
    let mut out = Vec::new();
    for v in sessions {
        let pres = match d.presence(&v.node_id) {
            Ok(x) => x.filter(|x| x.owner == v.owner && x.membership == v.membership),
            Err(_) => return unavailable(),
        };
        let published_seen = pres.map(|x| x.last_seen);
        let stream = s.streams.directory_presence(&t, &v.node_id);
        let last = published_seen.max(stream.as_ref().map(|(_, seen, _)| *seen));
        let presence = match stream {
            Some((true, seen, _)) if freshness(Some(seen), now) == "recent" => "recent",
            _ if last.is_some() => "stale",
            _ => "unknown",
        };
        out.push(DirectorySession {
            session_ref: v.session_ref,
            node_id: v.node_id,
            name: v.name,
            provider_type: v.provider,
            project_ref: v.project,
            owner_principal_id: v.owner,
            channel_ids: v.channels,
            presence,
            last_seen_at: last,
        });
    }
    ok(json!({"sessions":out}))
}

pub(crate) async fn visible_target<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    tenant: &str,
    principal: &str,
    node_id: &str,
    session_id: Option<&str>,
) -> Result<(bool, bool), Response> {
    let id = TenantId::parse(tenant).map_err(|_| forbidden())?;
    let (_, rt) = bridge
        .tenants
        .resolve(principal, &id)
        .await
        .map_err(access)?;
    let membership = bridge
        .tenants
        .membership_id(principal, &id)
        .await
        .map_err(access)?;
    let app = App {
        bridge,
        nodes,
        streams: NodeStreamHub::new(),
        origins: HashSet::new(),
    };
    let (nodes, sessions) = visible(&app, tenant, principal, &membership, &rt).await?;
    let Some(binding) = nodes.iter().find(|node| node.node_id == node_id) else {
        return Ok((false, false));
    };
    let owner = binding.principal == principal && binding.membership_id == membership;
    let visible_session = sessions.iter().any(|session| {
        session.node_id == node_id && session_id.is_none_or(|id| session.session_ref == id)
    });
    let admin = app
        .bridge
        .tenants
        .is_admin(principal, &id)
        .await
        .map_err(access)?;
    let allowed = match session_id {
        Some(_) => visible_session,
        None => owner || admin || visible_session,
    };
    Ok((allowed, owner))
}
