//! Authenticated Channel main stream. No child Thread is synthesized.
use crate::server_identity::{
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    ReadError,
};
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind, HostedAuthorOrigin},
    tenant_access::{AccessError, MembershipAuthority},
    Error, TenantId, TenantRuntime,
};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
}
fn response(status: StatusCode, v: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn err(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}
fn failure(e: Error) -> Response {
    match e {
        Error::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => err(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn valid_key(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(h, allowed)
}
fn key(h: &HeaderMap) -> Option<&str> {
    let mut v = h.get_all("idempotency-key").iter();
    match (v.next(), v.next()) {
        (Some(x), None) => x.to_str().ok().filter(|s| valid_key(s)),
        _ => None,
    }
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
) -> Result<(ChatActor, TenantRuntime), Response> {
    if h.contains_key(header::ORIGIN) && !crate::human_client::origin(h, &s.origins) { return Err(err(StatusCode::FORBIDDEN, "forbidden")); }
    if !crate::human_client::human_headers(h) {
        return Err(err(StatusCode::UNAUTHORIZED, "unauthorized"));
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
    let tid = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &tid)
        .await
        .map_err(|e| match e {
            AccessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(&p.id, &tid)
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
fn message(m: pharos_server::collaboration::HostedMessage) -> Result<Value, ()> {
    let timestamp = time::OffsetDateTime::parse(&m.message.timestamp, &time::format_description::well_known::Rfc3339).map_err(|_| ())?;
    let created_at_ms = i64::try_from(timestamp.unix_timestamp_nanos().div_euclid(1_000_000)).map_err(|_| ())?;
    Ok(json!({"id":m.message.id,"channelId":m.message.conversation.channel_id(),"author":{"kind":match m.author.kind {ChatActorKind::User=>"user",ChatActorKind::Agent=>"agent"},"actorId":m.author.actor_id,"ownerPrincipalId":m.author.owner_principal_id,"sessionRef":m.author.session_ref,"origin":match &m.author.origin {HostedAuthorOrigin::Local=>"local",HostedAuthorOrigin::Guest{..}=>"guest"},"homeTenantId":match &m.author.origin {HostedAuthorOrigin::Local=>None,HostedAuthorOrigin::Guest{home_tenant_id}=>Some(home_tenant_id)}},"body":m.message.text,"replyToMessageId":m.message.reply_to.map(|r|r.message_id),"targetMemberIds":m.message.target_member_ids,"createdAtMs":created_at_ms}))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    window: Option<String>,
    before: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
}
fn valid_cursor(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
pub fn channel_stream_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/messages",
            get(list::<S, A>).post(send::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/messages/requests/{request}",
            get(request::<S, A>),
        )
        .with_state(Arc::new(App { bridge, origins }))
}
async fn list<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    Query(page): Query<Page>,
) -> Response {
    let (actor, rt) = match user(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let limit = page.limit.unwrap_or(50);
    if !(1..=100).contains(&limit)
        || page.before.as_ref().is_some_and(|v| !valid_cursor(v))
        || page.after.as_ref().is_some_and(|v| !valid_cursor(v))
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let latest = match page.window.as_deref() {
        None if page.before.is_none() => page.after.is_none(),
        Some("latest") if page.after.is_none() => true,
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let result = tokio::task::spawn_blocking(move || {
        rt.collaboration()?.channel_page(
            &actor,
            &channel,
            page.before.as_deref(),
            page.after.as_deref(),
            limit,
        )
    })
    .await;
    match result {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => failure(e),
        Ok(Ok(rows)) => {
            let cursor = if rows.len() == limit as usize {
                if latest { rows.first() } else { rows.last() }.map(|m| m.message.id.clone())
            } else {
                None
            };
            let messages: Vec<_> = match rows.into_iter().map(message).collect::<Result<_, _>>() {
                Ok(messages) => messages,
                Err(()) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            };
            if latest {
                response(
                    StatusCode::OK,
                    json!({"messages":messages,"previousCursor":cursor}),
                )
            } else {
                response(
                    StatusCode::OK,
                    json!({"messages":messages,"nextCursor":cursor}),
                )
            }
        }
    }
}
async fn send<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match user(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = match key(&h) {
        Some(k) => k.to_owned(),
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(body, 17000).await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let data: pharos_api::channel_stream::SendChannelMessage = match serde_json::from_slice(&bytes)
    {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if data.body.trim().is_empty() || data.body.len() > 16384 {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let targets = data.target_member_ids.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let collaboration = match rt.collaboration() {
            Ok(collaboration) => collaboration,
            Err(_) => return Err(err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")),
        };
        // Callers address members by actor id; the store records member keys.
        let keys = match collaboration.resolve_target_member_keys(&actor, &channel, &targets) {
            Ok(keys) => keys,
            Err(_) => return Err(err(StatusCode::BAD_REQUEST, "invalidRequest")),
        };
        collaboration
            .reply_channel_message_optional_targets(&actor, &key, &channel, &data.body, data.reply_to_message_id.as_deref(), &keys)
            .map_err(failure)
    })
    .await;
    match result {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => failure(e),
        Ok(Ok(m)) => match message(m) {
            Ok(m) => response(StatusCode::OK, m),
            Err(()) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        },
    }
}
async fn request<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, request)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match user(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !valid_key(&request) {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let result = tokio::task::spawn_blocking(move || {
        rt.collaboration()?
            .channel_request(&actor, &channel, &request)
    })
    .await;
    match result {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => failure(e),
        Ok(Ok(m)) => match message(m) {
            Ok(m) => response(StatusCode::OK, m),
            Err(()) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        },
    }
}
