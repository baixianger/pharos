//! Owner/admin provider connections on the PG host. Create is refused until
//! GitHub/Linear token verification is ported; list and revoke are live.
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pharos_server::{
    TenantId,
    business::{BusinessError, BusinessLedger, BusinessScope, connections_pg::PgConnectionsStore},
    identity::PgSessionAuthority,
    webhooks_store::WebhookSecretKey,
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct App {
    authority: PgSessionAuthority,
    ledger: BusinessLedger,
    key: WebhookSecretKey,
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
        BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
        BusinessError::Conflict => error(StatusCode::CONFLICT, "conflict"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn scope(s: &App, h: &HeaderMap, raw: &str) -> Result<(BusinessScope, TenantId), Response> {
    if !crate::human_client::human_headers(h) {
        return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let proof = s
        .authority
        .authenticate(h)
        .await
        .map_err(|status| {
            if status == StatusCode::BAD_REQUEST {
                error(StatusCode::BAD_REQUEST, "invalidRequest")
            } else {
                error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
        })?
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let tenant = TenantId::parse(raw).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let scope = s.ledger.bind_postgres(&tenant, proof).await.map_err(|e| match e {
        BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
        other => failure(other),
    })?;
    match scope.pg_is_tenant_admin().await {
        Ok(true) => Ok((scope, tenant)),
        Ok(false) => Err(error(StatusCode::FORBIDDEN, "forbidden")),
        Err(e) => Err(failure(e)),
    }
}
async fn open(s: &App, tenant: &TenantId) -> Result<PgConnectionsStore, Response> {
    PgConnectionsStore::open(&s.authority.checked_store(), tenant, &s.key)
        .await
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
async fn list(State(s): State<Arc<App>>, Path(tenant): Path<String>, h: HeaderMap) -> Response {
    let (_, tenant_id) = match scope(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = match open(&s, &tenant_id).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match store.list().await {
        Ok(rows) => response(
            StatusCode::OK,
            json!({"connections":rows.into_iter().map(|c|json!({"id":c.id,"provider":c.provider,"identity":c.identity,"createdAt":c.created_at_ms,"revoked":c.revoked})).collect::<Vec<_>>(),"verification":"verifiedAtCreation","sourceBinding":"unknown"}),
        ),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn revoke(
    State(s): State<Arc<App>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, tenant_id) = match scope(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = match open(&s, &tenant_id).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match store.revoke(&id, now_ms()).await {
        Ok(true) => response(StatusCode::OK, json!({"id":id,"revoked":true})),
        Ok(false) => error(StatusCode::NOT_FOUND, "notFound"),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn create() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "providerVerificationUnavailable")
}
pub async fn postgres_connections_router(
    authority: PgSessionAuthority,
    key: WebhookSecretKey,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/connections",
            get(list).post(create),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{id}",
            axum::routing::delete(revoke),
        )
        .with_state(Arc::new(App { authority, ledger, key, origins })))
}
