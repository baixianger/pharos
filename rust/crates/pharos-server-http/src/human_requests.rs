//! Authenticated HTTP surface for Thread-originated human requests.
use crate::server_identity::{
    ReadError,
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use pharos_server::{
    Error, TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    human_requests::{Answer, OptionItem, Source, Spec},
    tenant_access::{AccessError, MembershipAuthority},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
}
fn response(code: StatusCode, v: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn error(code: StatusCode, s: &str) -> Response {
    response(code, json!({"error":{"code":s}}))
}
fn failure(e: Error) -> Response {
    match e {
        Error::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        Error::Conflict => error(StatusCode::CONFLICT, "conflict"),
        Error::InvalidPath => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    t: &str,
) -> Result<(ChatActor, TenantRuntime), Response> {
    let mut auth = h.get_all(header::AUTHORIZATION).iter();
    let first = auth.next();
    if auth.next().is_some() || (first.is_some() && h.contains_key(header::COOKIE)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    if let Some(value) = first {
        let value = value.to_str().map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
        let Some(token) = value.strip_prefix("Bearer ") else {
            return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
        };
        if token.is_empty() || token.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
        }
        if token.starts_with("phn1_") || token.starts_with("pha1_") {
            return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
        }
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
    let tid = TenantId::parse(t).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &tid)
        .await
        .map_err(|e| match e {
            AccessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
            _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let m = s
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
            membership_instance: m,
            session_ref: None,
        },
        rt,
    ))
}
fn request_key<'a>(h: &'a HeaderMap, origins: &HashSet<String>) -> Result<&'a str, Response> {
    let mut o = h.get_all(header::ORIGIN).iter();
    if !matches!((o.next(),o.next()),(Some(v),None) if v.to_str().ok().is_some_and(|s|origins.contains(s)))
    {
        return Err(error(StatusCode::FORBIDDEN, "forbidden"));
    }
    let mut keys = h.get_all("idempotency-key").iter();
    match (keys.next(), keys.next()) {
        (Some(v), None) => v
            .to_str()
            .map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest")),
        _ => Err(error(StatusCode::BAD_REQUEST, "invalidRequest")),
    }
}
async fn parse<T: serde::de::DeserializeOwned>(h: &HeaderMap, b: Body) -> Result<T, Response> {
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let b = to_bytes(b, 16384)
        .await
        .map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&b).map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest"))
}
pub fn human_requests_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/human-requests",
            post(create::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/human-requests",
            get(list::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/human-requests/{id}/decisions",
            post(decide::<S, A>),
        )
        .with_state(Arc::new(App { bridge, origins }))
}
async fn create<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, thread)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let key = match request_key(&h, &s.origins) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let (actor, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v: pharos_api::human_requests::CreateRequest = match parse(&h, b).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let spec = Spec {
        kind: v.kind,
        question: v.question,
        options: v
            .options
            .into_iter()
            .map(|o| OptionItem {
                id: o.id,
                label: o.label,
            })
            .collect(),
        eligible: v.eligible,
        expires_at: v.expires_at,
    };
    let source = Source {
        kind: "thread".into(),
        id: thread.clone(),
        revision: "1".into(),
        hash: "thread".into(),
    };
    match rt.create_human_request(&actor, &c, &thread, key, &spec, &source) {
        Ok(v) => response(StatusCode::OK, json!({"request":v})),
        Err(e) => failure(e),
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    thread_id: Option<String>,
}
async fn list<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c)): Path<(String, String)>,
    Query(f): Query<Filter>,
    h: HeaderMap,
) -> Response {
    let (a, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match rt.human_requests(&a, &c, f.thread_id.as_deref()) {
        Ok(v) => response(StatusCode::OK, json!({"requests":v})),
        Err(e) => failure(e),
    }
}
async fn decide<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((t, c, id)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let key = match request_key(&h, &s.origins) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let (a, rt) = match user(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let v: pharos_api::human_requests::DecideRequest = match parse(&h, b).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let answer = Answer {
        option_id: v.answer.option_id,
        text: v.answer.text,
    };
    match rt.decide_human_request(&a, &c, &id, v.revision, key, &answer) {
        Ok(v) => response(StatusCode::OK, json!({"decision":v})),
        Err(e) => failure(e),
    }
}
