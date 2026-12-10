//! Owner-scoped Super Agent settings on the checked PostgreSQL surface.
//! Values live in the measured v4 `user_setting` table; the session, membership,
//! tenant lifecycle and business manifest are rechecked in the same transaction.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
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
async fn read(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap) -> Response {
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_settings_get().await {
        Ok(percent) => response(StatusCode::OK, json!({"contextCompressionPercent": percent})),
        Err(e) => failure(e),
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Patch {
    context_compression_percent: Value,
}
fn parse_percent(value: Value) -> Result<Option<u8>, Response> {
    if value.is_null() {
        Ok(None)
    } else {
        value
            .as_u64()
            .filter(|v| (1..=100).contains(v))
            .map(|v| Some(v as u8))
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalidRequest"))
    }
}
async fn write(State(s): State<Arc<App>>, Path(t): Path<String>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 1024).await {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let patch: Patch = match serde_json::from_slice(&bytes) {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let percent = match parse_percent(patch.context_compression_percent) {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_settings_set(percent).await {
        Ok(percent) => response(StatusCode::OK, json!({"contextCompressionPercent": percent})),
        Err(e) => failure(e),
    }
}
pub async fn postgres_superagent_settings_router(
    authority: PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/superagents/settings",
            get(read).patch(write),
        )
        .with_state(Arc::new(App { authority, ledger, origins })))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_payload_is_closed_and_bounded() {
        assert_eq!(parse_percent(Value::Null).ok(), Some(None));
        assert_eq!(parse_percent(json!(42)).ok(), Some(Some(42)));
        assert_eq!(parse_percent(json!(1)).ok(), Some(Some(1)));
        assert_eq!(parse_percent(json!(100)).ok(), Some(Some(100)));
        for bad in [json!(0), json!(101), json!(-1), json!(42.5), json!("42"), json!(true), json!([])] {
            assert!(parse_percent(bad).is_err());
        }
        let body = json!({"contextCompressionPercent": 30});
        assert!(serde_json::from_value::<Patch>(body).is_ok());
        for bad in [
            json!({}),
            json!({"contextCompressionPercent": 30, "extra": 1}),
        ] {
            assert!(serde_json::from_value::<Patch>(bad).is_err());
        }
        let stringly = serde_json::from_value::<Patch>(json!({"contextCompressionPercent": "30"}))
            .expect("the field is a JSON value");
        assert!(parse_percent(stringly.context_compression_percent).is_err());
    }
}
