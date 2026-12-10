//! Read-only Super Agent inventory for the owner's Web surface on PostgreSQL.
//! Availability stays `unknown` until a PG worker loop reports health.
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pharos_server::{
    TenantId,
    business::{BusinessError, BusinessLedger, BusinessScope, SuperAgentBinding},
    identity::PgSessionAuthority,
};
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
fn metadata(binding: &SuperAgentBinding) -> Value {
    json!({
        "channelId": binding.channel_id,
        "agentId": binding.agent_id,
        "availability": "unknown",
        "schedulerHealth": {
            "progress": "unknown",
            "lastProgressMs": Value::Null,
            "lastCronSuccessMs": Value::Null,
            "lastCronErrorMs": Value::Null,
            "lastCronError": Value::Null
        }
    })
}
async fn list(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap) -> Response {
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_list().await {
        Ok(bindings) => response(
            StatusCode::OK,
            json!({"superagents": bindings.iter().map(metadata).collect::<Vec<_>>()}),
        ),
        Err(e) => failure(e),
    }
}
async fn single(
    State(s): State<Arc<App>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_single(&c).await {
        Ok(binding) => response(
            StatusCode::OK,
            json!({"superagent": binding.as_ref().map(metadata)}),
        ),
        Err(e) => failure(e),
    }
}
pub async fn postgres_superagent_list_router(
    authority: PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/superagents", get(list))
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent",
            get(single),
        )
        .with_state(Arc::new(App { authority, ledger, origins })))
}
