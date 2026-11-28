//! Explicit Node HITL transit router. Mount only after opt-in store initialization.
use crate::{
    nodes::verify_node_membership,
    server_identity::tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use pharos_server::{
    TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    native_human_queue::{Authority, Card, Command, Error as QueueError, Grant},
    native_human_read::{
        Authority as ReadAuthority, Error as ReadError, Relay, Scope as ReadScope,
    },
    nodes::{NodeBinding, NodeStore},
    tenant_access::MembershipAuthority,
    tenant_directory::Directory,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
    relay: Arc<Relay>,
    coordinator: Option<Arc<pharos_server::native_human_queue::SecretTransitService>>,
    secret: Option<Arc<pharos_server::native_human_queue::SecretTransitService>>,
}
fn err(s: StatusCode) -> Response {
    (
        s,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":"unavailable"})),
    )
        .into_response()
}
fn result(e: QueueError) -> Response {
    err(match e {
        QueueError::Denied => StatusCode::FORBIDDEN,
        QueueError::Invalid => StatusCode::BAD_REQUEST,
        QueueError::Conflict => StatusCode::CONFLICT,
        QueueError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    })
}
fn access_error(e: pharos_server::tenant_access::AccessError) -> Response {
    err(match e {
        pharos_server::tenant_access::AccessError::Denied => StatusCode::FORBIDDEN,
        pharos_server::tenant_access::AccessError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    })
}
fn collab_error(e: pharos_server::Error) -> Response {
    err(match e {
        pharos_server::Error::NotFound | pharos_server::Error::Conflict => StatusCode::FORBIDDEN,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })
}
fn now() -> Result<i64, Response> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|_| err(StatusCode::SERVICE_UNAVAILABLE))
}
fn out(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
async fn body(h: &HeaderMap, b: Body) -> Result<Value, Response> {
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        != Some("application/json")
    {
        return Err(err(StatusCode::BAD_REQUEST));
    }
    let raw = to_bytes(b, 32768)
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST))?;
    serde_json::from_slice(&raw).map_err(|_| err(StatusCode::BAD_REQUEST))
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, Response> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty() && x.len() <= 512)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST))
}
fn number(v: &Value, k: &str) -> Result<i64, Response> {
    v.get(k)
        .and_then(Value::as_i64)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST))
}
fn actor(id: &str, m: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: id.into(),
        owner_principal_id: id.into(),
        membership_instance: m.into(),
        session_ref: None,
    }
}
async fn node<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    t: &str,
) -> Result<(NodeBinding, TenantRuntime), Response> {
    if h.contains_key(header::COOKIE) {
        return Err(err(StatusCode::UNAUTHORIZED));
    }
    let mut a = h.get_all(header::AUTHORIZATION).iter();
    let token = match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")),
        _ => None,
    }
    .ok_or_else(|| err(StatusCode::UNAUTHORIZED))?;
    let binding = s.nodes.credential(token).map_err(|e| {
        err(match e {
            pharos_server::nodes::NodeError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::UNAUTHORIZED,
        })
    })?;
    if binding.tenant != t {
        return Err(err(StatusCode::FORBIDDEN));
    }
    verify_node_membership(&s.bridge.tenants, &binding)
        .await
        .map_err(access_error)?;
    let id = TenantId::parse(t).map_err(|_| err(StatusCode::FORBIDDEN))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&binding.principal, &id)
        .await
        .map_err(access_error)?;
    Ok((binding, rt))
}
async fn human<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    t: &str,
    write: bool,
) -> Result<(String, String, TenantRuntime), Response> {
    if h.contains_key(header::AUTHORIZATION) || h.get_all(header::COOKIE).iter().count() != 1 {
        return Err(err(StatusCode::UNAUTHORIZED));
    }
    let mut origins = h.get_all(header::ORIGIN).iter();
    match (origins.next(), origins.next()) {
        (None, None) if !write => (),
        (Some(v), None) if v.to_str().ok().is_some_and(|x| s.origins.contains(x)) => (),
        _ => return Err(err(StatusCode::FORBIDDEN)),
    }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|_| err(StatusCode::UNAUTHORIZED))?;
    let id = TenantId::parse(t).map_err(|_| err(StatusCode::FORBIDDEN))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &id)
        .await
        .map_err(access_error)?;
    let member = s
        .bridge
        .tenants
        .membership_id(&p.id, &id)
        .await
        .map_err(access_error)?;
    Ok((p.id, member, rt))
}
struct Live<'a, S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: &'a NodeStore,
    rt: &'a TenantRuntime,
}
impl<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static> Authority
    for Live<'_, S, A>
{
    fn authorize_enqueue(&self, c: &Command) -> Result<(), QueueError> {
        if self.rt.id().as_str() != c.tenant {
            return Err(QueueError::Denied);
        }
        // Reuse the host runtime: its identity pool is driven there. A newly
        // constructed Tokio runtime cannot safely drive that pool's resources.
        let handle = tokio::runtime::Handle::try_current().map_err(|_| QueueError::Unavailable)?;
        let tenant = TenantId::parse(&c.tenant).map_err(|_| QueueError::Denied)?;
        let current = std::thread::scope(|threads| {
            threads
                .spawn(|| handle.block_on(self.bridge.tenants.membership_id(&c.human, &tenant)))
                .join()
        });
        match current {
            Ok(Ok(membership)) if membership == c.human_membership => (),
            Ok(Ok(_)) | Ok(Err(pharos_server::tenant_access::AccessError::Denied)) => {
                return Err(QueueError::Denied);
            }
            _ => return Err(QueueError::Unavailable),
        }
        let b = self
            .nodes
            .active_binding(&c.tenant, &c.node)
            .map_err(|e| match e {
                pharos_server::nodes::NodeError::Unavailable => QueueError::Unavailable,
                _ => QueueError::Denied,
            })?;
        if b.principal != c.human || b.membership_id != c.human_membership {
            return Err(QueueError::Denied);
        }
        self.rt
            .collaboration()
            .and_then(|x| x.members(&actor(&c.human, &c.human_membership), &c.channel))
            .map_err(|e| match e {
                pharos_server::Error::NotFound | pharos_server::Error::Conflict => {
                    QueueError::Denied
                }
                _ => QueueError::Unavailable,
            })?;
        let sessions = Directory::open(self.rt)
            .and_then(|d| d.sessions())
            .map_err(|_| QueueError::Unavailable)?;
        if !sessions.iter().any(|s| {
            s.node_id == c.node
                && s.session_ref == c.session_ref
                && s.owner == c.human
                && s.membership == c.human_membership
                && s.channels.contains(&c.channel)
        }) {
            return Err(QueueError::Denied);
        }
        Ok(())
    }
    fn authorize_claim(&self, c: &Command) -> Result<(), QueueError> {
        self.authorize_enqueue(c)
    }
}
fn read_scope(c: &Command) -> ReadScope {
    ReadScope {
        tenant: c.tenant.clone(),
        channel: c.channel.clone(),
        node: c.node.clone(),
        session_ref: c.session_ref.clone(),
        grant_id: c.grant_id.clone(),
        grant_revision: c.grant_revision,
        human: c.human.clone(),
        human_membership: c.human_membership.clone(),
        kind: c.kind.clone(),
        interaction: c.interaction.clone(),
        revision: c.revision,
        fingerprint: c.fingerprint.clone(),
    }
}
fn read_probe(c: &ReadScope) -> Command {
    Command {
        tenant: c.tenant.clone(),
        channel: c.channel.clone(),
        node: c.node.clone(),
        session_ref: c.session_ref.clone(),
        grant_id: c.grant_id.clone(),
        grant_revision: c.grant_revision,
        human: c.human.clone(),
        human_membership: c.human_membership.clone(),
        kind: c.kind.clone(),
        interaction: c.interaction.clone(),
        revision: c.revision,
        fingerprint: c.fingerprint.clone(),
        operation: "read".into(),
        expires_at: 0,
        answer_json: String::new(),
    }
}
impl<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static> ReadAuthority
    for Live<'_, S, A>
{
    fn authorize(&self, c: &ReadScope) -> Result<(), ReadError> {
        self.authorize_enqueue(&read_probe(c))
            .map_err(|e| match e {
                QueueError::Denied => ReadError::Denied,
                _ => ReadError::Unavailable,
            })?;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ReadError::Unavailable)?
            .as_secs() as i64;
        if !self
            .rt
            .native_human_queue()
            .and_then(|q| q.read_scope_allowed(c, time))
            .map_err(|_| ReadError::Unavailable)?
        {
            return Err(ReadError::Denied);
        }
        Ok(())
    }
}
fn read_error(e: ReadError) -> Response {
    err(match e {
        ReadError::Denied => StatusCode::FORBIDDEN,
        ReadError::Invalid => StatusCode::BAD_REQUEST,
        ReadError::Conflict => StatusCode::CONFLICT,
        ReadError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    })
}
async fn grant<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, gid)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let parse = || -> Result<Grant, Response> {
        let caps = v
            .get("allowedOperations")
            .and_then(Value::as_array)
            .ok_or_else(|| err(StatusCode::BAD_REQUEST))?;
        if caps.iter().any(|x| {
            !matches!(
                x.as_str(),
                Some(
                    "hitl.read"
                        | "hitl.answer"
                        | "hitl.server_durable_transit"
                        | "hitl.server_ephemeral_transit"
                )
            )
        }) {
            return Err(err(StatusCode::BAD_REQUEST));
        }
        let has = |x: &str| caps.iter().any(|v| v.as_str() == Some(x));
        Ok(Grant {
            tenant: tenant.clone(),
            node: n.node_id.clone(),
            grant_id: gid.clone(),
            revision: number(&v, "revision")?,
            channel: text(&v, "channelId")?.into(),
            session_ref: text(&v, "sessionRef")?.into(),
            owner: n.principal.clone(),
            owner_membership: n.membership_id.clone(),
            expires_at: number(&v, "expiresAt")?,
            enabled: v
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| err(StatusCode::BAD_REQUEST))?,
            can_read: has("hitl.read"),
            can_answer: has("hitl.answer"),
            server_durable: has("hitl.server_durable_transit"),
        })
    };
    let g = match parse() {
        Ok(g) => g,
        Err(e) => return e,
    };
    blocking(move || {
        if let Err(e) = rt
            .collaboration()
            .and_then(|c| c.members(&actor(&n.principal, &n.membership_id), &g.channel))
        {
            return collab_error(e);
        }
        let shared = Directory::open(&rt).and_then(|d| d.sessions()).map(|ss| {
            ss.iter().any(|x| {
                x.node_id == n.node_id
                    && x.session_ref == g.session_ref
                    && x.owner == n.principal
                    && x.membership == n.membership_id
                    && x.channels.contains(&g.channel)
            })
        });
        let shared = match shared {
            Ok(value) => value,
            Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE),
        };
        if !shared {
            return err(StatusCode::FORBIDDEN);
        }
        let ephemeral = v
            .get("allowedOperations")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                a.iter()
                    .any(|v| v.as_str() == Some("hitl.server_ephemeral_transit"))
            });
        let published = match &s.coordinator {
            Some(_) if ephemeral && g.enabled && s.secret.is_none() => Err(QueueError::Denied),
            Some(service) => service.publish_grant(&rt, &g, ephemeral),
            None if ephemeral => Err(QueueError::Denied),
            None => rt.native_human_queue().and_then(|q| q.publish_grant(&g)),
        };
        match published {
            Ok(()) => out(json!({"ok":true})),
            Err(e) => result(e),
        }
    })
    .await
}
async fn enqueue<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (human, m, rt) = match human(&s, &h, &tenant, true).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let parse = || -> Result<Command, Response> {
        Ok(Command {
            tenant: tenant.clone(),
            channel: text(&v, "channelId")?.into(),
            node: text(&v, "nodeId")?.into(),
            session_ref: text(&v, "sessionRef")?.into(),
            grant_id: text(&v, "grantId")?.into(),
            grant_revision: number(&v, "grantRevision")?,
            human: human.clone(),
            human_membership: m.clone(),
            kind: text(&v, "kind")?.into(),
            interaction: text(&v, "interactionId")?.into(),
            revision: number(&v, "revision")?,
            fingerprint: text(&v, "fingerprint")?.into(),
            operation: text(&v, "operationId")?.into(),
            expires_at: number(&v, "expiresAt")?,
            answer_json: serde_json::to_string(
                v.get("answer")
                    .ok_or_else(|| err(StatusCode::BAD_REQUEST))?,
            )
            .map_err(|_| err(StatusCode::BAD_REQUEST))?,
        })
    };
    let mut c = match parse() {
        Ok(c) => c,
        Err(e) => return e,
    };
    blocking(move || {
        let live = Live {
            bridge: s.bridge.clone(),
            nodes: &s.nodes,
            rt: &rt,
        };
        let time = match now() {
            Ok(n) => n,
            Err(e) => return e,
        };
        let read_scope = read_scope(&c);
        let read_id = match text(&v, "readRequestId") {
            Ok(id) => id,
            Err(e) => return e,
        };
        let mode = match v.get("transitMode") {
            None => "serverDurable",
            Some(Value::String(mode)) => mode.as_str(),
            _ => return err(StatusCode::BAD_REQUEST),
        };
        let queued = match mode {
            "serverDurable" => {
                let Some(answer) = v.get("answer") else { return err(StatusCode::BAD_REQUEST); };
                let proof = match s.relay.authorize_durable_answer(&live, read_id, &read_scope, answer, time) {
                    Ok(proof) => proof,
                    Err(e) => return read_error(e),
                };
                rt.native_human_queue()
                    .and_then(|q| q.enqueue(&live, &c, proof, time))
            }
            "ephemeral" => {
                let Some(service) = &s.secret else {
                    return err(StatusCode::SERVICE_UNAVAILABLE);
                };
                let Some(answer) = v.get("answer") else {
                    return err(StatusCode::BAD_REQUEST);
                };
                let authorized = match s.relay.authorize_ephemeral_answer(
                    &live,
                    read_id,
                    &read_scope,
                    answer,
                    time,
                ) {
                    Ok(a) => a,
                    Err(e) => return read_error(e),
                };
                c.answer_json.clear();
                service.enqueue(&rt, &live, &c, authorized, time)
            }
            _ => return err(StatusCode::BAD_REQUEST),
        };
        match queued {
            Ok(()) => out(json!({"operationId":c.operation,"state":"queued"})),
            Err(e) => result(e),
        }
    })
    .await
}
async fn claim<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let time = match now() {
        Ok(n) => n,
        Err(e) => return e,
    };
    blocking(move || {
    let live = Live {
        bridge: s.bridge.clone(),
        nodes: &s.nodes,
        rt: &rt,
    };
    if let Some(service) = &s.secret {
        match service.claim(&rt, &live, &n.node_id, time) {
            Ok(Some(secret)) => {
                let (c, epoch, until, answer) = secret.into_parts();
                let answer: Value = match serde_json::from_str(&answer) { Ok(v) => v, Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE) };
                return out(json!({"command":{"tenantId":c.tenant,"channelId":c.channel,"nodeId":c.node,"sessionRef":c.session_ref,"grantId":c.grant_id,"grantRevision":c.grant_revision,"humanId":c.human,"humanMembership":c.human_membership,"kind":c.kind,"interactionId":c.interaction,"revision":c.revision,"fingerprint":c.fingerprint,"operationId":c.operation,"expiresAt":c.expires_at,"transitMode":"ephemeral","answer":answer,"leaseEpoch":epoch,"leaseExpiresAt":until}}));
            }
            Ok(None) => (),
            Err(e) => return result(e),
        }
    }
    match rt
        .native_human_queue()
        .and_then(|q| q.claim(&live, &tenant, &n.node_id, time))
    {
        Ok(None) => out(json!({"command":null})),
        Ok(Some(x)) => {
            let c = x.command;
            let answer: Value = match serde_json::from_str(&c.answer_json) {
                Ok(a) => a,
                Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE),
            };
            out(
                json!({"command":{"tenantId":c.tenant,"channelId":c.channel,"nodeId":c.node,"sessionRef":c.session_ref,"grantId":c.grant_id,"grantRevision":c.grant_revision,"humanId":c.human,"humanMembership":c.human_membership,"kind":c.kind,"interactionId":c.interaction,"revision":c.revision,"fingerprint":c.fingerprint,"operationId":c.operation,"expiresAt":c.expires_at,"transitMode":"serverDurable","answer":answer,"leaseEpoch":x.epoch,"leaseExpiresAt":x.expires_at}}),
            )
        }
        Err(e) => result(e),
    }
    }).await
}
async fn command<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, op, action)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let epoch = match number(&v, "leaseEpoch") {
        Ok(n) => n,
        Err(e) => return e,
    };
    blocking(move || {
        if let Some(service) = &s.secret {
            match service.status(&rt, &n.node_id, &op) {
                Ok(Some((_, current_epoch))) => {
                    if current_epoch != epoch {
                        return err(StatusCode::NOT_FOUND);
                    }
                    let live = Live {
                        bridge: s.bridge.clone(),
                        nodes: &s.nodes,
                        rt: &rt,
                    };
                    return match action.as_str() {
                        "start" => match now().and_then(|t| {
                            service
                                .start(&rt, &live, &n.node_id, &op, epoch, t)
                                .map_err(result)
                        }) {
                            Ok(()) => out(json!({"state":"started","leaseEpoch":epoch})),
                            Err(e) => e,
                        },
                        "receipt" => match text(&v, "status").and_then(|status| {
                            service
                                .report(&rt, &n.node_id, &op, epoch, status)
                                .map(|_| status)
                                .map_err(result)
                        }) {
                            Ok(status) => out(json!({"state":status,"leaseEpoch":epoch})),
                            Err(e) => e,
                        },
                        "status" => match service.status(&rt, &n.node_id, &op) {
                            Ok(Some((state, e))) => out(json!({"state":state,"leaseEpoch":e})),
                            Ok(None) => err(StatusCode::NOT_FOUND),
                            Err(e) => result(e),
                        },
                        _ => err(StatusCode::NOT_FOUND),
                    };
                }
                Ok(None) => (),
                Err(e) => return result(e),
            }
        }
        let q = match rt.native_human_queue() {
            Ok(q) => q,
            Err(e) => return result(e),
        };
        match action.as_str() {
            "start" => {
                let time = match now() {
                    Ok(n) => n,
                    Err(e) => return e,
                };
                let live = Live {
                    bridge: s.bridge.clone(),
                    nodes: &s.nodes,
                    rt: &rt,
                };
                match q.start(&live, &tenant, &n.node_id, &op, epoch, time) {
                    Ok(()) => out(json!({"state":"started","leaseEpoch":epoch})),
                    Err(e) => result(e),
                }
            }
            "receipt" => {
                let status = match text(&v, "status") {
                    Ok(x) => x,
                    Err(e) => return e,
                };
                match q.report(&tenant, &n.node_id, &op, epoch, status) {
                    Ok(()) => out(json!({"state":status,"leaseEpoch":epoch})),
                    Err(e) => result(e),
                }
            }
            "status" => match q.status(&tenant, &n.node_id, &op) {
                Ok(Some((state, e))) if e == epoch => out(json!({"state":state,"leaseEpoch":e})),
                Ok(_) => err(StatusCode::NOT_FOUND),
                Err(e) => result(e),
            },
            _ => err(StatusCode::NOT_FOUND),
        }
    })
    .await
}
async fn publish_card<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let time = match now() {
        Ok(n) => n,
        Err(e) => return e,
    };
    let parse = || -> Result<Card, Response> {
        Ok(Card {
            tenant: tenant.clone(),
            node: n.node_id.clone(),
            grant_id: text(&v, "grantId")?.into(),
            grant_revision: number(&v, "grantRevision")?,
            channel: text(&v, "channelId")?.into(),
            session_ref: text(&v, "sessionRef")?.into(),
            kind: text(&v, "kind")?.into(),
            interaction: text(&v, "interactionId")?.into(),
            revision: number(&v, "revision")?,
            fingerprint: text(&v, "fingerprint")?.into(),
            observed_at: time,
        })
    };
    let card = match parse() {
        Ok(c) => c,
        Err(e) => return e,
    };
    blocking(move || {
        let live = Live {
            bridge: s.bridge.clone(),
            nodes: &s.nodes,
            rt: &rt,
        };
        let probe = Command {
            tenant: tenant.clone(),
            channel: card.channel.clone(),
            node: card.node.clone(),
            session_ref: card.session_ref.clone(),
            grant_id: card.grant_id.clone(),
            grant_revision: card.grant_revision,
            human: n.principal.clone(),
            human_membership: n.membership_id.clone(),
            kind: card.kind.clone(),
            interaction: card.interaction.clone(),
            revision: card.revision,
            fingerprint: card.fingerprint.clone(),
            operation: "projection".into(),
            expires_at: time + 60,
            answer_json: String::new(),
        };
        if let Err(e) = live.authorize_claim(&probe) {
            return result(e);
        }
        match rt
            .native_human_queue()
            .and_then(|q| q.publish_card(&card, time))
        {
            Ok(()) => out(json!({"ok":true})),
            Err(e) => result(e),
        }
    })
    .await
}
async fn cards<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let (human, m, rt) = match human(&s, &h, &tenant, false).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let Some(channel) = query.get("channelId").cloned() else {
        return err(StatusCode::BAD_REQUEST);
    };
    blocking(move || {
    if let Err(e)=rt.collaboration().and_then(|c|c.members(&actor(&human,&m),&channel)){return collab_error(e)}
    let time = match now() {
        Ok(t) => t,
        Err(e) => return e,
    };
    let entries = match rt
        .native_human_queue()
        .and_then(|q| q.cards(&tenant, &human, &m, &channel, time))
    {
        Ok(v) => v,
        Err(e) => return result(e),
    };
    let live = Live {
        bridge: s.bridge.clone(),
        nodes: &s.nodes,
        rt: &rt,
    };
    let mut list = Vec::new();
    for c in entries {
        let probe = Command {
            tenant: tenant.clone(),
            channel: c.channel.clone(),
            node: c.node.clone(),
            session_ref: c.session_ref.clone(),
            grant_id: c.grant_id.clone(),
            grant_revision: c.grant_revision,
            human: human.clone(),
            human_membership: m.clone(),
            kind: c.kind.clone(),
            interaction: c.interaction.clone(),
            revision: c.revision,
            fingerprint: c.fingerprint.clone(),
            operation: "projection".into(),
            expires_at: time + 60,
            answer_json: String::new(),
        };
        match live.authorize_enqueue(&probe) {Ok(())=>(),Err(QueueError::Denied)=>continue,Err(e)=>return result(e)}
        list.push(json!({"channelId":c.channel,"nodeId":c.node,"sessionRef":c.session_ref,"grantId":c.grant_id,"grantRevision":c.grant_revision,"kind":c.kind,"interactionId":c.interaction,"revision":c.revision,"fingerprint":c.fingerprint,"observedAt":c.observed_at,"quality":if time-c.observed_at<=120 {"recent"} else {"stale"}}));
    }
    out(json!({"items":list,"partial":true}))
    }).await
}
async fn human_status<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, operation)): Path<(String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let (human, m, rt) = match human(&s, &h, &tenant, false).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let Some(channel) = query.get("channelId").cloned() else {
        return err(StatusCode::BAD_REQUEST);
    };
    blocking(move || {
        if let Err(e) = rt
            .collaboration()
            .and_then(|c| c.members(&actor(&human, &m), &channel))
        {
            return collab_error(e);
        }
        match rt
            .native_human_queue()
            .and_then(|q| q.human_status(&tenant, &channel, &human, &m, &operation))
        {
            Ok(Some(state)) => out(json!({"operationId":operation,"state":state})),
            Ok(None) => err(StatusCode::NOT_FOUND),
            Err(e) => result(e),
        }
    })
    .await
}
async fn read_request<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (human, m, rt) = match human(&s, &h, &tenant, true).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let parse = || -> Result<ReadScope, Response> {
        Ok(ReadScope {
            tenant: tenant.clone(),
            channel: text(&v, "channelId")?.into(),
            node: text(&v, "nodeId")?.into(),
            session_ref: text(&v, "sessionRef")?.into(),
            grant_id: text(&v, "grantId")?.into(),
            grant_revision: number(&v, "grantRevision")?,
            human: human.clone(),
            human_membership: m.clone(),
            kind: text(&v, "kind")?.into(),
            interaction: text(&v, "interactionId")?.into(),
            revision: number(&v, "revision")?,
            fingerprint: text(&v, "fingerprint")?.into(),
        })
    };
    let scope = match parse() {
        Ok(x) => x,
        Err(e) => return e,
    };
    blocking(move || {
        let live = Live {
            bridge: s.bridge.clone(),
            nodes: &s.nodes,
            rt: &rt,
        };
        let time = match now() {
            Ok(x) => x,
            Err(e) => return e,
        };
        match s.relay.request(&live, scope, time) {
            Ok(id) => out(json!({"requestId":id})),
            Err(e) => read_error(e),
        }
    })
    .await
}
async fn read_take<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (human, m, rt) = match human(&s, &h, &tenant, false).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    blocking(move || {
        let live = Live {
            bridge: s.bridge.clone(),
            nodes: &s.nodes,
            rt: &rt,
        };
        let time = match now() {
            Ok(x) => x,
            Err(e) => return e,
        };
        match s.relay.take(&live, &tenant, &human, &m, &id, time) {
            Ok(None) => out(json!({"state":"pending"})),
            Ok(Some(card)) => match serde_json::from_str::<Value>(&card) {
                Ok(card) => out(json!({"state":"ready","card":card})),
                Err(_) => err(StatusCode::SERVICE_UNAVAILABLE),
            },
            Err(e) => read_error(e),
        }
    })
    .await
}
async fn read_claim<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    blocking(move || {
    let live = Live {
        bridge: s.bridge.clone(),
        nodes: &s.nodes,
        rt: &rt,
    };
    let time = match now() {
        Ok(x) => x,
        Err(e) => return e,
    };
    match s.relay.claim(&live, &tenant, &n.node_id, time) {
        Ok(None) => out(json!({"request":null})),
        Ok(Some(c)) => {
            let x = c.scope;
            out(
                json!({"request":{"requestId":c.request_id,"tenantId":x.tenant,"channelId":x.channel,"nodeId":x.node,"sessionRef":x.session_ref,"grantId":x.grant_id,"grantRevision":x.grant_revision,"humanId":x.human,"humanMembership":x.human_membership,"kind":x.kind,"interactionId":x.interaction,"revision":x.revision,"fingerprint":x.fingerprint,"epoch":c.epoch,"expiresAt":c.expires}}),
            )
        }
        Err(e) => read_error(e),
    }
    }).await
}
async fn read_complete<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let (n, rt) = match node(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v = match body(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let epoch = match number(&v, "epoch") {
        Ok(x) => x,
        Err(e) => return e,
    };
    let Some(card) = v.get("card") else {
        return err(StatusCode::BAD_REQUEST);
    };
    let text = match serde_json::to_string(card) {
        Ok(x) => x,
        Err(_) => return err(StatusCode::BAD_REQUEST),
    };
    blocking(move || {
        let live = Live {
            bridge: s.bridge.clone(),
            nodes: &s.nodes,
            rt: &rt,
        };
        let time = match now() {
            Ok(x) => x,
            Err(e) => return e,
        };
        match s
            .relay
            .complete(&live, &tenant, &n.node_id, &id, epoch, text, time)
        {
            Ok(()) => out(json!({"ok":true})),
            Err(e) => read_error(e),
        }
    })
    .await
}
async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|_| err(StatusCode::SERVICE_UNAVAILABLE))
}
pub fn router<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
    relay: Arc<Relay>,
) -> Router {
    router_with_coordinator(bridge, nodes, origins, relay, None, false)
}
/// Legacy helper for callers explicitly enabling ephemeral transit.
pub fn router_with_ephemeral_service<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
    relay: Arc<Relay>,
    service: Option<Arc<pharos_server::native_human_queue::SecretTransitService>>,
) -> Router {
    router_with_coordinator(bridge, nodes, origins, relay, service, true)
}
/// The coordinator owns v2 grant publication; ephemeral access is separately opted in.
pub fn router_with_coordinator<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origins: HashSet<String>,
    relay: Arc<Relay>,
    coordinator: Option<Arc<pharos_server::native_human_queue::SecretTransitService>>,
    ephemeral_enabled: bool,
) -> Router {
    let secret = if ephemeral_enabled { coordinator.clone() } else { None };
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/human-board/native/read",
            post(read_request::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/human-board/native/read/{id}",
            get(read_take::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl/read/claim",
            post(read_claim::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl/read/{id}/response",
            post(read_complete::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl-grants/{grant}",
            put(grant::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl-cards",
            post(publish_card::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/human-board/native",
            get(cards::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/human-board/native/answers/{operation}",
            get(human_status::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/human-board/native/answers",
            post(enqueue::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl/claim",
            post(claim::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/hitl/{operation}/{action}",
            post(command::<S, A>),
        )
        .with_state(Arc::new(App {
            bridge,
            nodes,
            origins,
            relay,
            coordinator,
            secret,
        }))
}
