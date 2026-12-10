//! Owner-issued worker grants on the PostgreSQL host. A grant binds one
//! published directory session to one active node credential for a channel.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::put,
    Json, Router,
};
use pharos_server::{
    TenantId,
    business::{BusinessError, BusinessLedger, BusinessScope},
    identity::PgSessionAuthority,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

struct App {
    authority: PgSessionAuthority,
    ledger: BusinessLedger,
    origins: HashSet<String>,
}
fn response(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn error(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}
fn failure(e: BusinessError) -> Response {
    match e {
        BusinessError::Invalid => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        BusinessError::Denied | BusinessError::NotFound => error(StatusCode::FORBIDDEN, "forbidden"),
        BusinessError::Conflict => error(StatusCode::CONFLICT, "conflict"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn human_header_check(h: &HeaderMap) -> Result<(), Response> {
    let mut vals = h.get_all(header::AUTHORIZATION).iter();
    let first = vals.next();
    if vals.next().is_some() || (first.is_some() && h.contains_key(header::COOKIE)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    if let Some(value) = first {
        let text = value.to_str().map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
        let token = text.strip_prefix("Bearer ").ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
        if token.is_empty() || token.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
        }
        if token.starts_with("phn1_") || token.starts_with("pha1_") {
            return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
        }
    }
    Ok(())
}
async fn scope(s: &App, h: &HeaderMap, t: &str) -> Result<BusinessScope, Response> {
    human_header_check(h)?;
    let proof = s
        .authority
        .authenticate(h)
        .await
        .map_err(|status| if status == StatusCode::BAD_REQUEST {
            error(status, "invalidRequest")
        } else {
            error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        })?
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let tenant = TenantId::parse(t).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    s.ledger.bind_postgres(&tenant, proof).await.map_err(|e| match e {
        BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
        other => failure(other),
    })
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GrantBody {
    node_id: String,
    session_ref: String,
    #[serde(default)]
    project_ref: Option<String>,
    expires_at: i64,
    revision: i64,
}
fn id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
async fn issue(
    State(s): State<Arc<App>>,
    Path((t, c, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let mut keys = h.get_all("idempotency-key").iter();
    if !matches!((keys.next(), keys.next()), (Some(v), None) if v.to_str().ok().is_some_and(|k| !k.is_empty() && k.len() <= 128)) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    if !id(&c, 256) || !id(&grant, 256) {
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
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let body: GrantBody = match serde_json::from_slice(&bytes) {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if !id(&body.node_id, 512) || !id(&body.session_ref, 256) || body.expires_at <= 0 || body.revision <= 0 {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor
        .pg_issue_worker_grant(&c, &grant, &body.node_id, &body.session_ref, body.project_ref.as_deref(), body.expires_at, body.revision)
        .await
    {
        Ok(_) => response(
            StatusCode::OK,
            json!({"grantId":grant,"nodeId":body.node_id,"sessionRef":body.session_ref,"projectRef":body.project_ref,"expiresAt":body.expires_at,"revision":body.revision,"enabled":true}),
        ),
        Err(e) => failure(e),
    }
}
pub async fn postgres_worker_grants_router(
    authority: PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/worker-grants/{grant}",
            put(issue),
        )
        .with_state(Arc::new(App { authority, ledger, origins })))
}
