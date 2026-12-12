//! Tenant model keys on the PostgreSQL host. Mutations are owner/admin only and
//! require one exact Origin; list responses never contain secret material.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get},
    Json, Router,
};
use pharos_server::{
    TenantId,
    business::{BusinessError, BusinessLedger, BusinessScope},
    identity::PgSessionAuthority,
    model_keys_pg::PgModelKeysStore,
    model_keys_store::{KeySummary, ModelKeysError, Plan, PlanLimits, Usage, month_of},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone)]
pub struct ProviderView {
    pub name: String,
    pub endpoint: String,
}
struct App {
    authority: PgSessionAuthority,
    ledger: BusinessLedger,
    store: Arc<PgModelKeysStore>,
    origins: HashSet<String>,
    providers: Vec<ProviderView>,
}
fn response(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn error(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}
fn failure(e: ModelKeysError) -> Response {
    match e {
        ModelKeysError::Invalid(_) => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        ModelKeysError::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        ModelKeysError::Limit => error(StatusCode::CONFLICT, "keyLimitReached"),
        ModelKeysError::Unavailable => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn business_failure(e: BusinessError) -> Response {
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
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok()).unwrap_or(0)
}
async fn scope(s: &App, h: &HeaderMap, t: &str) -> Result<(BusinessScope, String), Response> {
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
    let principal = proof.principal().to_owned();
    let tenant = TenantId::parse(t).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let scope = s.ledger.bind_postgres(&tenant, proof).await.map_err(business_failure)?;
    Ok((scope, principal))
}
async fn require_admin(s: &App, tenant: &str, principal: &str) -> Result<(), Response> {
    let role = s
        .store
        .role(tenant, principal)
        .await
        .map_err(failure)?
        .ok_or_else(|| error(StatusCode::FORBIDDEN, "forbidden"))?;
    if role.split(',').map(str::trim).any(|r| matches!(r, "owner" | "admin")) {
        Ok(())
    } else {
        Err(error(StatusCode::FORBIDDEN, "forbidden"))
    }
}
fn content_type(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        == Some("application/json")
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateKey {
    provider: String,
    label: String,
    secret: String,
}
async fn create(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, principal) = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = require_admin(&s, &t, &principal).await {
        return e;
    }
    if !content_type(&h) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 16_384).await {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let key: CreateKey = match serde_json::from_slice(&bytes) {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if !s.providers.iter().any(|p| p.name == key.provider) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match s.store.put_key(&t, &key.provider, &key.label, &key.secret, &principal, now_ms()).await {
        Ok(key_id) => response(
            StatusCode::CREATED,
            json!({"keyId":key_id,"provider":key.provider,"label":key.label}),
        ),
        Err(e) => failure(e),
    }
}
fn key_json(k: &KeySummary) -> Value {
    json!({"keyId":k.key_id,"provider":k.provider,"label":k.label,"createdAt":k.created_at,"revoked":k.revoked})
}
async fn list(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap) -> Response {
    let (_, principal) = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = require_admin(&s, &t, &principal).await {
        return e;
    }
    match s.store.list_keys(&t).await {
        Ok(keys) => response(StatusCode::OK, json!({"keys":keys.iter().map(key_json).collect::<Vec<_>>()})),
        Err(e) => failure(e),
    }
}
async fn revoke(State(s): State<Arc<App>>, Path((t, key_id)): Path<(String, String)>, h: HeaderMap) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, principal) = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if let Err(e) = require_admin(&s, &t, &principal).await {
        return e;
    }
    match s.store.revoke_key(&t, &key_id, now_ms()).await {
        Ok(()) => (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, "no-store")]).into_response(),
        Err(e) => failure(e),
    }
}
fn usage_json(month: i64, plan: Plan, usage: Usage, limits: &PlanLimits) -> Value {
    json!({
        "month": format!("{:04}-{:02}", month.div_euclid(12), month.rem_euclid(12) + 1),
        "plan": match plan { Plan::Free => "free", Plan::Paid => "paid" },
        "usage": {"runs":Value::Null,"turns":usage.turns,"inputTokens":usage.input_tokens,"outputTokens":usage.output_tokens},
        "platformTurnLimit": match plan { Plan::Paid => json!(limits.paid_monthly_turns), Plan::Free => Value::Null },
    })
}
async fn usage(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap) -> Response {
    let (_, _) = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let now = now_ms();
    let plan = match s.store.plan(&t).await {
        Ok(x) => x,
        Err(e) => return failure(e),
    };
    match s.store.usage(&t, now).await {
        Ok(usage) => response(StatusCode::OK, usage_json(month_of(now), plan, usage, &PlanLimits::default())),
        Err(e) => failure(e),
    }
}
async fn providers(State(s): State<Arc<App>>, h: HeaderMap) -> Response {
    if human_header_check(&h).is_err() {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if s.authority.authenticate(&h).await.ok().flatten().is_none() {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    response(
        StatusCode::OK,
        json!({"providers":s.providers.iter().map(|p| json!({"name":p.name,"endpoint":p.endpoint})).collect::<Vec<_>>()}),
    )
}
pub async fn postgres_model_keys_router(
    authority: PgSessionAuthority,
    store: Arc<PgModelKeysStore>,
    origins: HashSet<String>,
    provider_list: Vec<ProviderView>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/model-keys",
            get(list).post(create),
        )
        .route(
            "/api/v1/tenants/{tenant}/model-keys/{keyId}",
            delete(revoke),
        )
        .route("/api/v1/tenants/{tenant}/model-usage", get(usage))
        .route("/api/v1/model-providers", get(providers))
        .with_state(Arc::new(App { authority, ledger, store, origins, providers: provider_list })))
}
