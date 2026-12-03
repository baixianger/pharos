//! Human-only HTTP surface for a tenant's model keys, monthly usage and plan
//! (ADR-0012).
//!
//! * Only a tenant owner or admin may store or revoke keys; any member may read
//!   usage. Agents and SuperAgents (`Bearer pha1_...`) are rejected with `403`
//!   so a key never enters a model-accessible surface.
//! * A key is accepted in a request body once and is never returned: listings
//!   show only the id, provider, label, creation time and revocation state.
//! * The plan is **read-only here**. A tenant must not be able to upgrade itself;
//!   the operator sets plans through billing.
//! * The provider list is fixed by the host and the request must name one of it,
//!   so a tenant key can select a provider but never an endpoint (ADR-0012).
//! * Limits are passed in by the host as configured system parameters.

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
    routing::{delete, get},
};
use pharos_server::{
    TenantId, TenantRuntime,
    model_keys_store::{
        ModelKeyEncryptionKey, ModelKeysError, ModelKeysStore, Plan, PlanLimits, Usage, month_of,
    },
    tenant_access::{AccessError, MembershipAuthority},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

/// One model provider the host allows: its name and the fixed endpoint it uses.
#[derive(Clone, Debug)]
pub struct ProviderInfo {
    pub name: String,
    pub endpoint: String,
}

struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    key: ModelKeyEncryptionKey,
    limits: PlanLimits,
    providers: Vec<ProviderInfo>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn response(status: StatusCode, v: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

fn err(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}

fn map_error(e: ModelKeysError) -> Response {
    match e {
        ModelKeysError::Invalid(_) => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        ModelKeysError::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        ModelKeysError::Limit => err(StatusCode::CONFLICT, "keyLimitReached"),
        ModelKeysError::Unavailable => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(h, allowed)
}

fn is_agent_bearer(h: &HeaderMap) -> bool {
    h.get_all(header::AUTHORIZATION).iter().any(|v| {
        v.to_str().ok().is_some_and(|s| {
            let trimmed = s.trim();
            trimmed.split_once(' ').is_some_and(|(scheme, tok)| {
                scheme.eq_ignore_ascii_case("bearer") && tok.trim().starts_with("pha1_")
            }) || trimmed.starts_with("pha1_")
        })
    })
}

/// Authenticate a human member of `tenant` and return their principal id and the
/// tenant runtime. When `require_admin` is set the caller must be an owner or
/// admin of the tenant.
async fn member<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
    require_admin: bool,
) -> Result<(String, TenantRuntime), Response> {
    if h.contains_key(header::ORIGIN) && !crate::human_client::origin(h, &s.origins) { return Err(err(StatusCode::FORBIDDEN, "forbidden")); }
    if is_agent_bearer(h) {
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    let p = s.bridge.sessions.authenticate(h).await.map_err(|e| match e {
        ReadError::Unauthenticated => err(StatusCode::UNAUTHORIZED, "unauthorized"),
        ReadError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        ReadError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    })?;
    let tid = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s.bridge.tenants.resolve(&p.id, &tid).await.map_err(|e| match e {
        AccessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    })?;
    if require_admin {
        match s.bridge.tenants.is_admin(&p.id, &tid).await {
            Ok(true) => {}
            Ok(false) | Err(AccessError::Denied) => {
                return Err(err(StatusCode::FORBIDDEN, "forbidden"));
            }
            Err(_) => return Err(err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")),
        }
    }
    Ok((p.id, rt))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CreateKeyHttp {
    provider: String,
    label: String,
    secret: String,
}

async fn read_json_body<T: for<'de> Deserialize<'de>>(h: &HeaderMap, body: Body) -> Result<T, Response> {
    let mut types = h.get_all(header::CONTENT_TYPE).iter();
    if !matches!(
        (types.next(), types.next()),
        (Some(v), None)
            if v.to_str()
                .ok()
                .and_then(|s| s.split(';').next())
                .map(str::trim)
                == Some("application/json")
    ) {
        return Err(err(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let raw = to_bytes(body, 16 * 1024)
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&raw).map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))
}

pub fn model_keys_manage_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    key: ModelKeyEncryptionKey,
    limits: PlanLimits,
    providers: Vec<ProviderInfo>,
) -> Router {
    let state = Arc::new(App {
        bridge,
        origins,
        key,
        limits,
        providers,
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/model-keys",
            get(list_keys::<S, A>).post(create_key::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/model-keys/{keyId}",
            delete(revoke_key::<S, A>),
        )
        .route("/api/v1/tenants/{tenant}/model-usage", get(get_usage::<S, A>))
        .route("/api/v1/model-providers", get(list_providers::<S, A>))
        .with_state(state)
}

async fn create_key<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (principal, rt) = match member(&s, &h, &tenant, true).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let req: CreateKeyHttp = match read_json_body(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !s.providers.iter().any(|p| p.name == req.provider) {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let key = s.key.clone();
    let limits = s.limits;
    let ts = now_ms();
    let provider = req.provider.clone();
    let label = req.label.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut store = ModelKeysStore::open_for_runtime(&rt, key)?.with_limits(limits);
        store.put_key(&req.provider, &req.label, &req.secret, &principal, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(key_id)) => response(
            StatusCode::CREATED,
            json!({"keyId": key_id, "provider": provider, "label": label}),
        ),
    }
}

async fn list_keys<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.key.clone();
    let res = tokio::task::spawn_blocking(move || {
        // A read never creates the database: no store yet means no keys.
        match ModelKeysStore::open_if_exists_for_runtime(&rt, key)? {
            Some(store) => store.list_keys(),
            None => Ok(Vec::new()),
        }
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(keys)) => response(
            StatusCode::OK,
            json!({"keys": keys.iter().map(|k| json!({
                "keyId": k.key_id,
                "provider": k.provider,
                "label": k.label,
                "createdAt": k.created_at,
                "revoked": k.revoked,
            })).collect::<Vec<_>>()}),
        ),
    }
}

async fn revoke_key<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, key_id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.key.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        ModelKeysStore::open_for_runtime(&rt, key)?.revoke_key(&key_id, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(())) => (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, "no-store")]).into_response(),
    }
}

fn usage_json(month: i64, plan: Plan, usage: Usage, limits: &PlanLimits) -> Value {
    json!({
        "month": format!("{:04}-{:02}", month.div_euclid(12), month.rem_euclid(12) + 1),
        "plan": match plan { Plan::Free => "free", Plan::Paid => "paid" },
        "usage": {
            "runs": Value::Null,
            "turns": usage.turns,
            "inputTokens": Value::Null,
            "outputTokens": Value::Null,
        },
        // Only a paid plan using the platform key is limited; own keys are not.
        "platformTurnLimit": match plan {
            Plan::Paid => json!(limits.paid_monthly_turns),
            Plan::Free => Value::Null,
        },
    })
}

async fn get_usage<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (_, rt) = match member(&s, &h, &tenant, false).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.key.clone();
    let limits = s.limits;
    let month = month_of(now_ms());
    let res = tokio::task::spawn_blocking(move || {
        // No store yet means the tenant has used nothing and has no plan row,
        // which reads as the free plan.
        match ModelKeysStore::open_if_exists_for_runtime(&rt, key)? {
            Some(store) => Ok::<_, ModelKeysError>((store.plan()?, store.usage(month)?)),
            None => Ok((Plan::Free, Usage::default())),
        }
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok((plan, usage))) => response(StatusCode::OK, usage_json(month, plan, usage, &limits)),
    }
}

/// Disclosure of where model requests can go (ADR-0012, item 6). Public by
/// design: it names providers and fixed endpoints, nothing tenant-specific.
async fn list_providers<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
) -> Response {
    response(
        StatusCode::OK,
        json!({"providers": s.providers.iter().map(|p| json!({
            "name": p.name,
            "endpoint": p.endpoint,
        })).collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_label_is_year_dash_month() {
        let limits = PlanLimits::new(10).unwrap();
        let v = usage_json(2026 * 12 + 10, Plan::Paid, Usage::default(), &limits);
        assert_eq!(v["month"], "2026-11");
        assert_eq!(v["plan"], "paid");
        assert_eq!(v["platformTurnLimit"], 10);
        assert!(v["usage"]["runs"].is_null());
        assert!(v["usage"]["inputTokens"].is_null());
        assert!(v["usage"]["outputTokens"].is_null());
        assert_eq!(v["usage"]["turns"], 0);
        let free = usage_json(1970 * 12, Plan::Free, Usage::default(), &limits);
        assert_eq!(free["month"], "1970-01");
        assert!(free["platformTurnLimit"].is_null());
    }

    #[test]
    fn agent_bearers_are_recognised_in_every_spelling() {
        for value in ["Bearer pha1_abc", "bearer pha1_abc", "pha1_abc", "  Bearer   pha1_x "] {
            let mut h = HeaderMap::new();
            h.insert(header::AUTHORIZATION, value.parse().unwrap());
            assert!(is_agent_bearer(&h), "missed {value}");
        }
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "Bearer user-session-token".parse().unwrap());
        assert!(!is_agent_bearer(&h));
        assert!(!is_agent_bearer(&HeaderMap::new()));
    }

    #[test]
    fn request_bodies_reject_unknown_fields_and_do_not_debug_print_secrets() {
        assert!(serde_json::from_str::<CreateKeyHttp>(
            r#"{"provider":"openai","label":"main","secret":"sk-x"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<CreateKeyHttp>(
            r#"{"provider":"openai","label":"main","secret":"sk-x","plan":"paid"}"#
        )
        .is_err());
        // The request type has no Debug impl, so a stray `{:?}` cannot compile.
    }

    #[test]
    fn origin_check_needs_exactly_one_allowed_origin() {
        let allowed: HashSet<String> = ["https://app.example".to_owned()].into();
        let mut h = HeaderMap::new();
        assert!(!origin(&h, &allowed));
        h.insert(header::ORIGIN, "https://app.example".parse().unwrap());
        assert!(origin(&h, &allowed));
        h.append(header::ORIGIN, "https://app.example".parse().unwrap());
        assert!(!origin(&h, &allowed));
        let mut other = HeaderMap::new();
        other.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!origin(&other, &allowed));
    }
}
