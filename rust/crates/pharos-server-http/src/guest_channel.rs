//! Explicit cross-tenant Guest Channel routes. No normal tenant access fallback.
#[path = "guest_human.rs"]
mod human;
#[path = "guest_pending.rs"]
mod pending;
use crate::{
    agents::resolve_live_agent,
    server_identity::{
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
        ReadError,
    },
};
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use pharos_server::{
    agents::Registry,
    collaboration::{ChatActor, ChatActorKind},
    guest_channel::{GuestGrant, GuestIdentity, GuestPrincipal, InviteSpec},
    tenant_access::{AccessError, MembershipAuthority},
    Error, TenantId, TenantRuntime,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
}
fn res(status: StatusCode, v: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn fail(status: StatusCode, code: &str) -> Response {
    res(status, json!({"error":{"code":code}}))
}
fn map(e: Error) -> Response {
    match e {
        Error::NotFound => fail(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => fail(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => fail(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn invite_json(v: &pharos_server::guest_channel::GuestInvite) -> Value {
    json!({"id":v.id,"channelId":v.channel_id,"homeTenantId":v.identity.home_tenant_id,"agentId":v.identity.agent_id,"ownerPrincipalId":v.identity.owner_principal_id,"read":v.read,"post":v.post,"expiresAt":v.expires_at,"historyMode":v.history_mode,"status":v.status})
}
fn grant_json(v: &GuestGrant) -> Value {
    json!({"id":v.id,"invitationId":v.invite_id,"channelId":v.channel_id,"homeTenantId":v.identity.home_tenant_id,"agentId":v.identity.agent_id,"ownerPrincipalId":v.identity.owner_principal_id,"read":v.read,"post":v.post,"expiresAt":v.expires_at,"historyMode":v.history_mode,"epoch":v.epoch,"status":v.status})
}
fn valid_key(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}
fn mutation<'a>(h: &'a HeaderMap, allowed: &HashSet<String>) -> Result<&'a str, Response> {
    let mut origin = h.get_all(header::ORIGIN).iter();
    if !matches!((origin.next(),origin.next()),(Some(v),None) if v.to_str().ok().is_some_and(|s|allowed.contains(s)))
    {
        return Err(fail(StatusCode::FORBIDDEN, "forbidden"));
    }
    let mut keys = h.get_all("idempotency-key").iter();
    match (keys.next(), keys.next()) {
        (Some(v), None) => v
            .to_str()
            .ok()
            .filter(|s| valid_key(s))
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalidRequest")),
        _ => Err(fail(StatusCode::BAD_REQUEST, "invalidRequest")),
    }
}
// Agent bearer requests cannot carry cookies. Origin is optional for non-browser
// clients; if supplied, it must be a single trusted Origin.
fn agent_mutation<'a>(h: &'a HeaderMap, allowed: &HashSet<String>) -> Result<&'a str, Response> {
    if h.contains_key(header::COOKIE) {
        return Err(fail(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let mut origins = h.get_all(header::ORIGIN).iter();
    match (origins.next(), origins.next()) {
        (None, None) => (),
        (Some(v), None) if v.to_str().ok().is_some_and(|s| allowed.contains(s)) => (),
        _ => return Err(fail(StatusCode::FORBIDDEN, "forbidden")),
    }
    let mut keys = h.get_all("idempotency-key").iter();
    match (keys.next(), keys.next()) {
        (Some(v), None) => v
            .to_str()
            .ok()
            .filter(|s| valid_key(s))
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalidRequest")),
        _ => Err(fail(StatusCode::BAD_REQUEST, "invalidRequest")),
    }
}
async fn parse<T: serde::de::DeserializeOwned>(h: &HeaderMap, b: Body) -> Result<T, Response> {
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return Err(fail(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let b = to_bytes(b, 17000)
        .await
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&b).map_err(|_| fail(StatusCode::BAD_REQUEST, "invalidRequest"))
}
async fn session<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
) -> Result<String, Response> {
    if h.contains_key(header::AUTHORIZATION) {
        return Err(fail(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => fail(StatusCode::UNAUTHORIZED, "unauthorized"),
            ReadError::Invalid => fail(StatusCode::BAD_REQUEST, "invalidRequest"),
            ReadError::Denied => fail(StatusCode::FORBIDDEN, "forbidden"),
            _ => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    Ok(p.id)
}
async fn member<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    principal: &str,
    tenant: &str,
) -> Result<(String, TenantRuntime), Response> {
    let id = TenantId::parse(tenant).map_err(|_| fail(StatusCode::NOT_FOUND, "notFound"))?;
    let (_, runtime) = s
        .bridge
        .tenants
        .resolve(principal, &id)
        .await
        .map_err(|e| match e {
            AccessError::Denied => fail(StatusCode::NOT_FOUND, "notFound"),
            _ => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(principal, &id)
        .await
        .map_err(|e| match e {
            AccessError::Denied => fail(StatusCode::NOT_FOUND, "notFound"),
            AccessError::Unavailable => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    Ok((membership, runtime))
}
fn actor(principal: String, membership: String) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal,
        membership_instance: membership,
        session_ref: None,
    }
}
fn runtime<S, A>(s: &App<S, A>, host: &str) -> Result<TenantRuntime, Response>
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    let id = TenantId::parse(host).map_err(|_| fail(StatusCode::NOT_FOUND, "notFound"))?;
    s.bridge
        .tenants
        .authentication_runtime(&id)
        .map(|(_, r)| r)
        .map_err(|e| match e {
            AccessError::Denied => fail(StatusCode::NOT_FOUND, "notFound"),
            AccessError::Unavailable => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })
}
async fn issuer_live<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    host: &str,
    principal: &str,
    expected: &str,
) -> Result<(), Response> {
    let (current, _) = member(s, principal, host).await?;
    if current != expected {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InviteBody {
    home_tenant_id: String,
    agent_id: String,
    read: bool,
    post: bool,
    expires_at: i64,
    history_mode: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevokeBody {
    epoch: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<String>,
    limit: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadBody {
    title: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MessageBody {
    body: String,
    reply_to: Option<String>,
}

pub fn guest_channel_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .merge(human::routes::<S, A>())
        .merge(pending::routes::<S, A>())
        .route(
            "/api/v1/tenants/{host}/channels/{channel}/guest-invitations",
            get(list_invites::<S, A>).post(invite::<S, A>),
        )
        .route(
            "/api/v1/tenants/{host}/channels/{channel}/guest-invitations/requests/{key}",
            get(invite_receipt::<S, A>),
        )
        .route(
            "/api/v1/guest-invitations/{host}/{invite}/acceptances/{key}",
            get(accept_receipt::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/agents/{agent}/discovery",
            get(agent_discovery::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/agents/{agent}/grants",
            get(home_grants::<S, A>),
        )
        .route(
            "/api/v1/guest-invitations/{host}/{invite}/accept",
            post(accept::<S, A>),
        )
        .route(
            "/api/v1/tenants/{host}/guest-grants/{grant}/revoke",
            post(revoke::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/grants/{grant}/threads",
            get(threads::<S, A>).post(create_thread::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/grants/{grant}/messages",
            get(main_messages::<S, A>).post(send_main::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/grants/{grant}/threads/{thread}/messages",
            get(thread_messages::<S, A>).post(send_thread::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/grants/{grant}/thread-requests/{key}",
            get(guest_thread_receipt::<S, A>),
        )
        .route(
            "/api/v1/guest-tenants/{home}/hosts/{host}/grants/{grant}/message-requests/{key}",
            get(guest_message_receipt::<S, A>),
        )
        .with_state(Arc::new(App { bridge, origins }))
}

async fn invite<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, host_rt) = match member(&s, &principal, &host).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: InviteBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if b.home_tenant_id == host
        || !b.read
        || !matches!(b.history_mode.as_str(), "from_accept" | "all")
        || b.agent_id.is_empty()
        || b.agent_id.len() > 256
    {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    // Authentication-runtime is used only to check this explicit candidate;
    // the host caller receives no unrelated home-tenant data.
    let home_rt = match runtime(&s, &b.home_tenant_id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let candidate = match Registry::open(&home_rt).and_then(|r| r.candidate_by_id(&b.agent_id)) {
        Ok(v) => v,
        Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
    };
    let (home_membership, _) = match member(&s, &candidate.owner, &b.home_tenant_id).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if home_membership != candidate.membership {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let spec = InviteSpec {
        channel_id: channel,
        identity: GuestIdentity {
            home_tenant_id: b.home_tenant_id,
            agent_id: candidate.id,
            owner_principal_id: candidate.owner,
            owner_membership_id: home_membership,
        },
        read: b.read,
        post: b.post,
        expires_at: b.expires_at,
        history_mode: b.history_mode,
    };
    let expected_principal = principal.clone();
    let expected_membership = membership.clone();
    let issuer = actor(principal, membership);
    match tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let principal = session(&s, &h).await?;
            let (membership, _) = member(&s, &principal, &host).await?;
            if principal != expected_principal || membership != expected_membership {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            let home_rt = runtime(&s, &spec.identity.home_tenant_id)?;
            let candidate = Registry::open(&home_rt)
                .and_then(|r| r.candidate_by_id(&spec.identity.agent_id))
                .map_err(|_| fail(StatusCode::NOT_FOUND, "notFound"))?;
            let (home_membership, _) =
                member(&s, &candidate.owner, &spec.identity.home_tenant_id).await?;
            if candidate.owner != spec.identity.owner_principal_id
                || candidate.membership != home_membership
                || home_membership != spec.identity.owner_membership_id
            {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            host_rt.guest_invite(&issuer, &spec, &key).map_err(map)
        })
    })
    .await
    {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => e,
        Ok(Ok(v)) => res(StatusCode::OK, json!({"invitation":invite_json(&v)})),
    }
}
async fn accept<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let host_rt = match runtime(&s, &host) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let invitation = match host_rt.guest_invite_record(&id) {
        Ok(v) => v,
        Err(e) => return map(e),
    };
    if invitation.identity.owner_principal_id != principal {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let (membership, home_rt) =
        match member(&s, &principal, &invitation.identity.home_tenant_id).await {
            Ok(v) => v,
            Err(e) => return e,
        };
    if membership != invitation.identity.owner_membership_id {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let candidate = match Registry::open(&home_rt)
        .and_then(|r| r.candidate_by_id(&invitation.identity.agent_id))
    {
        Ok(v) => v,
        Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
    };
    if candidate.owner != principal || candidate.membership != membership {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    if let Err(e) = issuer_live(
        &s,
        &host,
        &invitation.issuer_principal_id,
        &invitation.issuer_membership_id,
    )
    .await
    {
        return e;
    }
    let identity = invitation.identity;
    match tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let principal = session(&s, &h).await?;
            let (membership, home_rt) = member(&s, &principal, &identity.home_tenant_id).await?;
            let candidate = Registry::open(&home_rt)
                .and_then(|r| r.candidate_by_id(&identity.agent_id))
                .map_err(|_| fail(StatusCode::NOT_FOUND, "notFound"))?;
            if principal != identity.owner_principal_id
                || membership != identity.owner_membership_id
                || candidate.owner != principal
                || candidate.membership != membership
            {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            let fresh = host_rt.guest_invite_record(&id).map_err(map)?;
            if fresh.identity != identity {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            issuer_live(
                &s,
                &host,
                &fresh.issuer_principal_id,
                &fresh.issuer_membership_id,
            )
            .await?;
            host_rt.guest_accept(&identity, &id, &key).map_err(map)
        })
    })
    .await
    {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => e,
        Ok(Ok(v)) => res(StatusCode::OK, json!({"grant":grant_json(&v)})),
    }
}
async fn revoke<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, rt) = match member(&s, &principal, &host).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: RevokeBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if b.epoch <= 0 {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let expected_principal = principal.clone();
    let expected_membership = membership.clone();
    let issuer = actor(principal, membership);
    match tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let principal = session(&s, &h).await?;
            let (membership, _) = member(&s, &principal, &host).await?;
            if principal != expected_principal || membership != expected_membership {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            rt.guest_revoke(&issuer, &id, b.epoch).map_err(map)
        })
    })
    .await
    {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => e,
        Ok(Ok(())) => res(StatusCode::OK, json!({"revoked":true})),
    }
}
struct Admission {
    runtime: TenantRuntime,
    principal: GuestPrincipal,
}
async fn admit<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    home: &str,
    host: &str,
    grant_id: &str,
    capability: &str,
) -> Result<Admission, Response> {
    if home == host {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    let (agent, _, caps) = resolve_live_agent(h, home, &s.bridge)
        .await
        .map_err(|status| {
            if status == StatusCode::SERVICE_UNAVAILABLE {
                fail(status, "unavailable")
            } else {
                fail(StatusCode::UNAUTHORIZED, "unauthorized")
            }
        })?;
    if !caps.iter().any(|v| v == capability) {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    let rt = runtime(s, host)?;
    let id = grant_id.to_owned();
    let (rt, grant): (TenantRuntime, GuestGrant) = tokio::task::spawn_blocking(move || {
        let grant = rt.guest_grant_record(&id)?;
        Ok::<_, pharos_server::Error>((rt, grant))
    })
    .await
    .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
    .map_err(map)?;
    let identity = GuestIdentity {
        home_tenant_id: home.into(),
        agent_id: agent.actor_id,
        owner_principal_id: agent.owner_principal_id,
        owner_membership_id: agent.membership_instance,
    };
    if grant.identity != identity {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    issuer_live(
        s,
        host,
        &grant.issuer_principal_id,
        &grant.issuer_membership_id,
    )
    .await?;
    Ok(Admission {
        runtime: rt,
        principal: GuestPrincipal {
            identity,
            grant_id: grant.id,
            epoch: grant.epoch,
        },
    })
}
/// Revalidate both authorities when a queued blocking job actually starts;
/// compare the captured grant epoch before entering its chat transaction.
async fn guarded<S, A, T, F>(
    s: Arc<App<S, A>>,
    headers: HeaderMap,
    home: String,
    host: String,
    grant: String,
    capability: &'static str,
    expected: GuestPrincipal,
    operation: F,
) -> Result<T, Response>
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    T: Send + 'static,
    F: FnOnce(TenantRuntime, GuestPrincipal) -> pharos_server::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        let fresh = runtime.block_on(admit(&s, &headers, &home, &host, &grant, capability))?;
        if fresh.principal != expected {
            return Err(fail(StatusCode::NOT_FOUND, "notFound"));
        }
        operation(fresh.runtime, fresh.principal).map_err(map)
    })
    .await
    .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
}
fn page(p: Page) -> Result<(Option<String>, u32), Response> {
    let limit = p.limit.unwrap_or(50);
    if !(1..=100).contains(&limit)
        || p.after
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.len() > 256 || v.chars().any(char::is_control))
    {
        return Err(fail(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    Ok((p.after, limit))
}
async fn threads<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    Query(p): Query<Page>,
) -> Response {
    let (after, limit) = match page(p) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let a = match admit(&s, &h, &home, &host, &grant, "channel.read").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.read",
        a.principal,
        move |rt, p| rt.guest_threads(&p, after.as_deref(), limit),
    )
    .await
    {
        Err(e) => e,
        Ok(v) => res(StatusCode::OK, json!(v)),
    }
}
async fn messages<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    h: HeaderMap,
    home: String,
    host: String,
    grant: String,
    thread: Option<String>,
    p: Page,
) -> Response {
    let (after, limit) = match page(p) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let a = match admit(&s, &h, &home, &host, &grant, "channel.read").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.read",
        a.principal,
        move |rt, p| rt.guest_messages(&p, thread.as_deref(), after.as_deref(), limit),
    )
    .await
    {
        Err(e) => e,
        Ok(v) => res(StatusCode::OK, json!(v)),
    }
}
async fn main_messages<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    Query(p): Query<Page>,
) -> Response {
    messages(s, h, home, host, grant, None, p).await
}
async fn thread_messages<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, thread)): Path<(String, String, String, String)>,
    h: HeaderMap,
    Query(p): Query<Page>,
) -> Response {
    messages(s, h, home, host, grant, Some(thread), p).await
}
async fn create_thread<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let key = match agent_mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let a = match admit(&s, &h, &home, &host, &grant, "channel.post").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: ThreadBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.post",
        a.principal,
        move |rt, p| rt.guest_create_thread(&p, &b.title, &key),
    )
    .await
    {
        Err(e) => e,
        Ok(v) => res(StatusCode::OK, json!({"thread":v})),
    }
}
async fn send<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    h: HeaderMap,
    body: Body,
    home: String,
    host: String,
    grant: String,
    thread: Option<String>,
) -> Response {
    let key = match agent_mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let a = match admit(&s, &h, &home, &host, &grant, "channel.post").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: MessageBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.post",
        a.principal,
        move |rt, p| rt.guest_send(&p, thread.as_deref(), &b.body, b.reply_to.as_deref(), &key),
    )
    .await
    {
        Err(e) => e,
        Ok(v) => res(StatusCode::OK, json!({"message":v})),
    }
}
async fn send_main<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    send(s, h, b, home, host, grant, None).await
}
async fn send_thread<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, thread)): Path<(String, String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    send(s, h, b, home, host, grant, Some(thread)).await
}

async fn list_invites<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, rt) = match member(&s, &principal, &host).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let actor = actor(principal, membership);
    match tokio::task::spawn_blocking(move || rt.guest_invites_for_channel(&actor, &channel)).await
    {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map(e),
        Ok(Ok(v)) => res(
            StatusCode::OK,
            json!({"invitations":v.iter().map(invite_json).collect::<Vec<_>>()}),
        ),
    }
}
async fn invite_receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, channel, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, rt) = match member(&s, &principal, &host).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let actor = actor(principal, membership);
    match tokio::task::spawn_blocking(move || rt.guest_invite_by_key(&actor, &channel, &key)).await
    {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map(e),
        Ok(Ok(Some(v))) => res(StatusCode::OK, json!({"invitation":invite_json(&v)})),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "notFound"),
    }
}
async fn accept_receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let principal = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let rt = match runtime(&s, &host) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let invite = match rt.guest_invite_record(&id) {
        Ok(v) => v,
        Err(e) => return map(e),
    };
    if principal != invite.identity.owner_principal_id {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let (membership, home_rt) = match member(&s, &principal, &invite.identity.home_tenant_id).await
    {
        Ok(v) => v,
        Err(e) => return e,
    };
    if membership != invite.identity.owner_membership_id {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let candidate =
        match Registry::open(&home_rt).and_then(|r| r.candidate_by_id(&invite.identity.agent_id)) {
            Ok(v) => v,
            Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
        };
    if candidate.owner != principal || candidate.membership != membership {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    if let Err(e) = issuer_live(
        &s,
        &host,
        &invite.issuer_principal_id,
        &invite.issuer_membership_id,
    )
    .await
    {
        return e;
    }
    let identity = invite.identity;
    match tokio::task::spawn_blocking(move || rt.guest_accept_by_key(&identity, &id, &key)).await {
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map(e),
        Ok(Ok(Some(v))) => res(StatusCode::OK, json!({"grant":grant_json(&v)})),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "notFound"),
    }
}
async fn home_grants<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, agent)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if home == host {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let owner = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, home_rt) = match member(&s, &owner, &home).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let candidate = match Registry::open(&home_rt).and_then(|r| r.candidate_by_id(&agent)) {
        Ok(v) => v,
        Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
    };
    if candidate.owner != owner || candidate.membership != membership {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let rt = match runtime(&s, &host) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let identity = GuestIdentity {
        home_tenant_id: home,
        agent_id: agent,
        owner_principal_id: owner,
        owner_membership_id: membership,
    };
    let list = match tokio::task::spawn_blocking(move || rt.guest_grants_for_home(&identity)).await
    {
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => return map(e),
        Ok(Ok(v)) => v,
    };
    let mut output = Vec::new();
    for grant in list {
        match issuer_live(
            &s,
            &host,
            &grant.issuer_principal_id,
            &grant.issuer_membership_id,
        )
        .await
        {
            Ok(()) => output.push(grant_json(&grant)),
            Err(e) if e.status() == StatusCode::NOT_FOUND => (),
            Err(e) => return e,
        }
    }
    // Explicit host-scoped navigation; this does not claim a global inventory.
    res(StatusCode::OK, json!({"hostTenantId":host,"grants":output}))
}

async fn guest_thread_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, key)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let a = match admit(&s, &h, &home, &host, &grant, "channel.read").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.read",
        a.principal,
        move |rt, p| rt.guest_thread_by_key(&p, &key),
    )
    .await
    {
        Ok(Some(v)) => res(StatusCode::OK, json!({"thread":v})),
        Ok(None) => fail(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => e,
    }
}
async fn guest_message_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, key)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let a = match admit(&s, &h, &home, &host, &grant, "channel.read").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match guarded(
        s,
        h,
        home,
        host,
        grant,
        "channel.read",
        a.principal,
        move |rt, p| rt.guest_message_by_key(&p, &key),
    )
    .await
    {
        Ok(Some(v)) => res(StatusCode::OK, json!({"message":v})),
        Ok(None) => fail(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => e,
    }
}

/// Projection is a candidate list only; each candidate is checked against the
/// authoritative source and both current memberships before it is returned.
async fn agent_discovery<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, agent)): Path<(String, String)>,
    h: HeaderMap,
    Query(query): Query<Page>,
) -> Response {
    let (after, limit) = match page(query) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let person = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, home_rt) = match member(&s, &person, &home).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let candidate = match Registry::open(&home_rt).and_then(|r| r.candidate_by_id(&agent)) {
        Ok(v) => v,
        Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
    };
    if candidate.owner != person || candidate.membership != membership {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    let identity = GuestIdentity {
        home_tenant_id: home,
        agent_id: agent,
        owner_principal_id: person,
        owner_membership_id: membership,
    };
    let expected = identity.clone();
    let entries = match tokio::task::spawn_blocking(move || {
        home_rt.guest_discovery_for_identity(&expected, after.as_deref(), limit)
    })
    .await
    {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return map(e),
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let next_cursor = entries.next_cursor;
    let worker_s = s.clone();
    let worker_identity = identity.clone();
    let items = match tokio::task::spawn_blocking(move || -> Result<Vec<Value>, ()> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())?;
        Ok(ex.block_on(async move {
            let mut items = Vec::new();
            for event in entries.items {
                let rt = match runtime(&worker_s, &event.host_tenant_id) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if event.kind == "invited" {
                    let invite = match rt.guest_invite_record(&event.invite_id) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if invite.identity != worker_identity
                        || invite.status != "pending"
                        || issuer_live(
                            &worker_s,
                            &event.host_tenant_id,
                            &invite.issuer_principal_id,
                            &invite.issuer_membership_id,
                        )
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    items.push(
                json!({"hostTenantId":event.host_tenant_id,"invitation":invite_json(&invite)}),
            );
                } else if event.kind == "accepted" {
                    let projected: GuestGrant = match serde_json::from_str(&event.payload) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    let grant = match rt.guest_grant_record(&projected.id) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if grant.identity != worker_identity
                        || issuer_live(
                            &worker_s,
                            &event.host_tenant_id,
                            &grant.issuer_principal_id,
                            &grant.issuer_membership_id,
                        )
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    let principal = GuestPrincipal {
                        identity: worker_identity.clone(),
                        grant_id: grant.id.clone(),
                        epoch: grant.epoch,
                    };
                    if rt.guest_validate(&principal).is_err() {
                        continue;
                    }
                    items.push(
                        json!({"hostTenantId":event.host_tenant_id,"grant":grant_json(&grant)}),
                    );
                }
            }

            items
        }))
    })
    .await
    {
        Ok(Ok(v)) => v,
        _ => return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    // Recheck the requesting home membership and agent after candidate reads.
    let (current, rt) =
        match member(&s, &identity.owner_principal_id, &identity.home_tenant_id).await {
            Ok(v) => v,
            Err(e) => return e,
        };
    let live = match Registry::open(&rt).and_then(|r| r.candidate_by_id(&identity.agent_id)) {
        Ok(v) => v,
        Err(_) => return fail(StatusCode::NOT_FOUND, "notFound"),
    };
    if current != identity.owner_membership_id
        || live.owner != identity.owner_principal_id
        || live.membership != current
    {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    res(
        StatusCode::OK,
        json!({"items":items,"nextCursor":next_cursor}),
    )
}
