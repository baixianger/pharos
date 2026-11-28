//! Human-authorized product feedback evidence request entry point.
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
    routing::{get, post},
};
use pharos_server::{
    Error, TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    human_requests::{Answer, Decision, Request},
    product_feedback::EvidenceKind,
    product_feedback_evidence::EvidencePreview,
    tenant_access::{AccessError, MembershipAuthority},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    issuer: Arc<dyn EvidenceIssuer>,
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

/// Host resolves a unique operator-configured source binding; HTTP never supplies it.
pub trait EvidenceIssuer: Send + Sync + 'static {
    fn issue(
        &self,
        actor: &ChatActor,
        maintenance_tenant: &str,
        channel: &str,
        thread: &str,
        kind: EvidenceKind,
        key: &str,
    ) -> pharos_server::Result<Request>;
    fn preview(
        &self,
        actor: &ChatActor,
        tenant: &str,
        channel: &str,
        thread: &str,
        request: &str,
    ) -> pharos_server::Result<EvidencePreview>;
    fn view(
        &self,
        actor: &ChatActor,
        tenant: &str,
        channel: &str,
        thread: &str,
        request: &str,
        hash: &str,
        revision: &str,
    ) -> pharos_server::Result<EvidencePreview>;
    fn decide(
        &self,
        actor: &ChatActor,
        tenant: &str,
        channel: &str,
        thread: &str,
        request: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
        hash: &str,
        source_revision: &str,
    ) -> pharos_server::Result<Decision>;
}
fn preview_json(v: &EvidencePreview) -> Value {
    json!({"kind":v.kind,"releaseVersion":v.release_version,"commitSha":v.commit_sha,"taskRevision":v.task_revision,"taskResultDigest":v.task_result_digest,"releaseReference":v.release_reference,"artifactHash":v.artifact_hash,"sourceHash":v.source_hash,"sourceRevision":v.source_revision,"initiatorPrincipalId":v.initiator_principal_id,"initiatorMembershipId":v.initiator_membership_id})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceRequest {
    kind: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewRequest {
    source_hash: String,
    source_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecideRequest {
    revision: i64,
    answer: Answer,
    source_hash: String,
    source_revision: String,
}
fn require_origin(h: &HeaderMap, origins: &HashSet<String>) -> Result<(), Response> {
    let mut o = h.get_all(header::ORIGIN).iter();
    if matches!((o.next(),o.next()),(Some(v),None) if v.to_str().ok().is_some_and(|s|origins.contains(s)))
    {
        Ok(())
    } else {
        Err(error(StatusCode::FORBIDDEN, "forbidden"))
    }
}
pub fn product_feedback_evidence_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    issuer: Arc<dyn EvidenceIssuer>,
) -> Router {
    Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/product-feedback/evidence-requests",post(issue::<S,A>))
    .route("/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/product-feedback/evidence-requests/{id}",get(preview::<S,A>))
    .route("/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/product-feedback/evidence-requests/{id}/view",post(view::<S,A>))
    .route("/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/product-feedback/evidence-requests/{id}/decision",post(decide::<S,A>))
    .with_state(Arc::new(App { bridge, origins, issuer }))
}
async fn issue<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, thread)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let key = match request_key(&h, &s.origins) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (actor, _runtime) = match user(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let input: EvidenceRequest = match parse(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match input.kind.as_str() {
        "release" => EvidenceKind::Release,
        "verification" => EvidenceKind::Verification,
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let key = key.to_owned();
    let issuer = Arc::clone(&s.issuer);
    match tokio::task::spawn_blocking(move || {
        issuer.issue(&actor, &tenant, &channel, &thread, kind, &key)
    })
    .await
    {
        Ok(Ok(v)) => response(
            StatusCode::OK,
            json!({"requestId":v.id,"revision":v.revision,"state":v.state}),
        ),
        Ok(Err(e)) => failure(e),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

async fn preview<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, thread, id)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, _) = match user(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let issuer = Arc::clone(&s.issuer);
    match tokio::task::spawn_blocking(move || {
        issuer.preview(&actor, &tenant, &channel, &thread, &id)
    })
    .await
    {
        Ok(Ok(v)) => response(StatusCode::OK, json!({"evidence":preview_json(&v)})),
        Ok(Err(e)) => failure(e),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn view<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, thread, id)): Path<(String, String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if let Err(e) = require_origin(&h, &s.origins) {
        return e;
    }
    let (actor, _) = match user(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let input: ViewRequest = match parse(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let issuer = Arc::clone(&s.issuer);
    match tokio::task::spawn_blocking(move || {
        issuer.view(
            &actor,
            &tenant,
            &channel,
            &thread,
            &id,
            &input.source_hash,
            &input.source_revision,
        )
    })
    .await
    {
        Ok(Ok(v)) => response(StatusCode::OK, json!({"evidence":preview_json(&v)})),
        Ok(Err(e)) => failure(e),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn decide<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, thread, id)): Path<(String, String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    let key = match request_key(&h, &s.origins) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (actor, _) = match user(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let input: DecideRequest = match parse(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = key.to_owned();
    let issuer = Arc::clone(&s.issuer);
    match tokio::task::spawn_blocking(move || {
        issuer.decide(
            &actor,
            &tenant,
            &channel,
            &thread,
            &id,
            input.revision,
            &key,
            &input.answer,
            &input.source_hash,
            &input.source_revision,
        )
    })
    .await
    {
        Ok(Ok(v)) => response(StatusCode::OK, json!({"decision":v})),
        Ok(Err(e)) => failure(e),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn body_rejects_caller_supplied_evidence_or_authority() {
        assert!(serde_json::from_str::<EvidenceRequest>(r#"{"kind":"release"}"#).is_ok());
        for field in ["tenant", "source", "path", "hash", "receipt"] {
            let mut body = serde_json::json!({"kind":"release"});
            body[field] = serde_json::json!("forged");
            assert!(serde_json::from_value::<EvidenceRequest>(body).is_err());
        }
    }
}
