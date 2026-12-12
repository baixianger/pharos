//! Owner-scoped direct Super Agent conversation on the checked PostgreSQL surface.
//! Messages become durable direct runs; consumption is the PG worker's job.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, Query, State, rejection::QueryRejection},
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
fn valid_request_key(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}
fn request_key<'a>(h: &'a HeaderMap) -> Option<&'a str> {
    let mut a = h.get_all("idempotency-key").iter();
    match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok().filter(|s| valid_request_key(s)),
        _ => None,
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Consent {
    actions: Vec<String>,
    #[serde(default)]
    thread_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendBody {
    body: String,
    #[serde(default)]
    consent: Option<Consent>,
}
/// Measured v5 consent: the four published actions, with a target thread for
/// every action other than `create_thread`.
fn valid_consent(actions: &[String], thread_ids: &[String]) -> bool {
    actions.len() <= 4
        && thread_ids.len() <= 32
        && actions.iter().all(|a| {
            matches!(
                a.as_str(),
                "publish_message" | "create_task" | "create_thread" | "dispatch_task"
            )
        })
        && thread_ids
            .iter()
            .all(|t| !t.is_empty() && t.len() <= 256 && !t.chars().any(char::is_control))
        && !(actions.is_empty() && !thread_ids.is_empty())
        && !(thread_ids.is_empty()
            && actions.iter().any(|a| a != "create_thread")
            && !actions.iter().any(|a| a == "create_thread"))
        && actions.iter().collect::<HashSet<_>>().len() == actions.len()
        && thread_ids.iter().collect::<HashSet<_>>().len() == thread_ids.len()
}
fn content_type(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        == Some("application/json")
}
fn client_origin(h:&HeaderMap)->Option<pharos_server::business::ClientOrigin>{
    let kind=h.get("x-pharos-client").and_then(|v|v.to_str().ok())?;
    pharos_server::business::ClientOrigin::parse(kind,h.get("x-pharos-client-instance").and_then(|v|v.to_str().ok()),h.get("x-pharos-node-id").and_then(|v|v.to_str().ok()))
}
async fn send(
    State(s): State<Arc<App>>,
    Path((t, c)): Path<(String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = match request_key(&h) {
        Some(x) => x,
        None => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if !content_type(&h) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 20_000).await {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: SendBody = match serde_json::from_slice(&bytes) {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    if parsed.body.trim().is_empty() || parsed.body.len() > 16384 {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let consent = parsed.consent.unwrap_or(Consent { actions: Vec::new(), thread_ids: Vec::new() });
    if !valid_consent(&consent.actions, &consent.thread_ids) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let origin=client_origin(&h);
    match actor
        .pg_superagent_direct_send_with_origin(&c, key, &parsed.body, &consent.actions, &consent.thread_ids, origin.as_ref())
        .await
    {
        Ok(receipt) => response(
            StatusCode::ACCEPTED,
            json!({"messageId":receipt.message_id,"runId":receipt.run_id,"status":"accepted"}),
        ),
        Err(BusinessError::MissingCapability) => error(StatusCode::SERVICE_UNAVAILABLE, "notAccepted"),
        Err(e) => failure(e),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageQuery {
    after: Option<i64>,
    before: Option<i64>,
    window: Option<String>,
    limit: Option<u32>,
}
async fn messages(
    State(s): State<Arc<App>>,
    Path((t, c)): Path<(String, String)>,
    query: Result<Query<MessageQuery>, QueryRejection>,
    h: HeaderMap,
) -> Response {
    let Query(query) = match query {
        Ok(x) => x,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let latest = match query.window.as_deref() {
        Some("latest") if query.after.is_none() => true,
        None if query.before.is_none() => false,
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let position = if latest { query.before } else { query.after };
    if position.is_some_and(|v| v <= 0) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let limit = query.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match actor.pg_superagent_direct_messages(&c, latest, position, limit).await {
        Ok(page) => {
            let messages = page
                .messages
                .into_iter()
                .map(|m| json!({"id":m.id,"runId":m.run_id,"role":m.role,"body":m.body}))
                .collect::<Vec<_>>();
            if latest {
                response(StatusCode::OK, json!({"messages":messages,"previousCursor":page.cursor}))
            } else {
                response(StatusCode::OK, json!({"messages":messages,"nextCursor":page.cursor}))
            }
        }
        Err(e) => failure(e),
    }
}
async fn request(
    State(s): State<Arc<App>>,
    Path((t, c, request)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_direct_request(&c, &request).await {
        Ok(Some(view)) => response(
            StatusCode::OK,
            json!({"messageId":format!("{}:user",view.run_id),"runId":view.run_id,"status":view.status,"blockedReason":Value::Null}),
        ),
        Ok(None) => error(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => failure(e),
    }
}
async fn run(
    State(s): State<Arc<App>>,
    Path((t, c, run)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let actor = match scope(&s, &h, &t).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match actor.pg_superagent_run_status(&c, &run).await {
        Ok(Some(view)) => response(
            StatusCode::OK,
            json!({"runId":view.run_id,"status":view.status,"blockedReason":Value::Null}),
        ),
        Ok(None) => error(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => failure(e),
    }
}
pub async fn postgres_superagent_direct_router(
    authority: PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/messages",
            get(messages).post(send),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/runs/{run}",
            get(run),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/requests/{request}",
            get(request),
        )
        .with_state(Arc::new(App { authority, ledger, origins })))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_keys_are_bounded_and_plain() {
        assert!(valid_request_key("550e8400-e29b-41d4-a716-446655440000"));
        for bad in ["", ".", "..", "a b", "a/b", "a?b", &"x".repeat(129)] {
            assert!(!valid_request_key(bad));
        }
    }
    #[test]
    fn consent_is_closed_and_allows_dispatch_task_with_a_thread() {
        assert!(valid_consent(&[], &[]));
        assert!(valid_consent(&["create_thread".into()], &[]));
        assert!(valid_consent(&["create_thread".into(), "publish_message".into()], &["thread-1".into()]));
        assert!(valid_consent(&["dispatch_task".into()], &["thread-1".into()]));
        assert!(valid_consent(
            &["create_thread".into(), "publish_message".into(), "create_task".into(), "dispatch_task".into()],
            &["thread-1".into()]
        ));
        for (actions, threads) in [
            (vec!["dispatch_task".to_string()], vec![]),
            (vec!["publish_message".to_string()], vec![]),
            (vec![], vec!["thread-1".to_string()]),
            (vec!["create_task".to_string()], vec!["t".to_string(), "t".to_string()]),
            (vec!["create_thread".to_string(), "create_thread".to_string()], vec![]),
            (vec!["create_task".to_string(), "create_task".to_string()], vec!["t".to_string()]),
        ] {
            assert!(!valid_consent(&actions, &threads), "{actions:?} {threads:?}");
        }
        assert!(valid_consent(
            &["create_thread".to_string(), "create_task".to_string()],
            &["thread-1".to_string()]
        ));
    }
    #[test]
    fn send_body_is_closed() {
        assert!(serde_json::from_str::<SendBody>(r#"{"body":"hello"}"#).is_ok());
        assert!(serde_json::from_str::<SendBody>(r#"{"body":"hello","consent":{"actions":[],"threadIds":[]}}"#).is_ok());
        assert!(serde_json::from_str::<SendBody>(r#"{"body":"hello","extra":true}"#).is_err());
        assert!(serde_json::from_str::<SendBody>(r#"{"body":"hello","consent":{"actions":[],"extra":true}}"#).is_err());
    }
}
