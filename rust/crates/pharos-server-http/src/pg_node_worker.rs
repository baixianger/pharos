//! PostgreSQL node-worker command channel: claim one queued attempt and report
//! started/completed/failed receipts. Authenticated by the node credential.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{post, put},
    Json, Router,
};
use pharos_server::{
    TenantId,
    business::{HumanBusinessError, worker_api::PgWorkerSession},
    identity::PgSessionAuthority,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
struct App {
    authority: PgSessionAuthority,
}
fn response(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn error(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}
fn failure(e: HumanBusinessError) -> Response {
    match e {
        HumanBusinessError::Invalid => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        HumanBusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
        HumanBusinessError::Conflict => error(StatusCode::CONFLICT, "conflict"),
        HumanBusinessError::Unavailable | HumanBusinessError::UnknownCommit => {
            error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
        HumanBusinessError::MissingCapability => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn bearer(h: &HeaderMap) -> Option<&str> {
    let mut values = h.get_all(header::AUTHORIZATION).iter();
    match (values.next(), values.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|s| s.strip_prefix("Bearer ")),
        _ => None,
    }
}
async fn session(
    s: &App,
    h: &HeaderMap,
    raw: &str,
) -> Result<PgWorkerSession, Response> {
    let token = bearer(h).filter(|t| t.len() == 69 && t.starts_with("phn1_")).ok_or_else(|| {
        error(StatusCode::UNAUTHORIZED, "unauthorized")
    })?;
    let tenant = TenantId::parse(raw).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    match PgWorkerSession::open(&s.authority.checked_store(), &tenant, token).await {
        Ok(v) => Ok(v),
        Err(HumanBusinessError::Denied) => Err(error(StatusCode::UNAUTHORIZED, "unauthorized")),
        Err(e) => Err(failure(e)),
    }
}
fn command_json(c: &pharos_server::business::worker_api::PgWorkerCommand) -> Value {
    c.wire()
}
async fn claim(
    State(s): State<Arc<App>>,
    Path(raw): Path<String>,
    h: HeaderMap,
) -> Response {
    let worker = match session(&s, &h, &raw).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match worker.claim().await {
        Ok(Some(c)) => response(StatusCode::OK, json!({"command":command_json(&c)})),
        Ok(None) => response(StatusCode::OK, json!({"command":null})),
        Err(e) => failure(e),
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptBody {
    lease_epoch: i64,
    kind: String,
    #[serde(default)]
    result: Option<String>,
}
async fn receipt(
    State(s): State<Arc<App>>,
    Path((raw, operation)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if operation.is_empty() || operation.len() > 256 || operation.chars().any(char::is_control) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 20_000).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let body: ReceiptBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if body.lease_epoch <= 0
        || !matches!(body.kind.as_str(), "started" | "completed" | "failed" | "uncertain")
        || body.result.as_ref().is_some_and(|r| r.len() > 16384)
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let worker = match session(&s, &h, &raw).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match worker
        .receipt(&operation, body.lease_epoch, &body.kind, body.result.as_deref())
        .await
    {
        Ok(expiry) => response(StatusCode::OK, json!({"leaseExpiresAt":expiry})),
        Err(e) => failure(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishGrantBody {
    channel_id: String,
    session_ref: String,
    project_ref: Option<String>,
    allowed_operations: Vec<String>,
    expires_at: i64,
    revision: i64,
    enabled: bool,
}
async fn publish_grant(
    State(s): State<Arc<App>>,
    Path((raw, grant)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if grant.is_empty() || grant.len() > 256 || grant.chars().any(char::is_control) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 8192).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let body: PublishGrantBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if !(body.allowed_operations == ["session.send"]
        || body.allowed_operations == ["session.send", "session.cancel"])
        || body.expires_at <= 0
        || body.revision <= 0
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let worker = match session(&s, &h, &raw).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match worker
        .publish_grant(&body.channel_id, &grant, &body.session_ref, body.project_ref.as_deref(), body.expires_at, body.revision, body.enabled)
        .await
    {
        Ok(()) => response(
            StatusCode::OK,
            json!({"grantId":grant,"channelId":body.channel_id,"sessionRef":body.session_ref,"projectRef":body.project_ref,"expiresAt":body.expires_at,"revision":body.revision,"enabled":body.enabled}),
        ),
        Err(e) => failure(e),
    }
}
pub async fn postgres_node_worker_router(
    authority: PgSessionAuthority,
) -> Result<Router, &'static str> {
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/nodes/me/grants/{grant}", put(publish_grant))
        .route("/api/v1/tenants/{tenant}/nodes/me/commands/claim", post(claim))
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/commands/{operation}/receipt",
            post(receipt),
        )
        .with_state(Arc::new(App { authority })))
}
