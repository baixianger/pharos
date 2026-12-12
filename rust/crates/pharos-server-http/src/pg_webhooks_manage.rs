//! PG channel webhooks: create returns the secret once; list never does.
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pharos_server::{
    TenantId, WebhookAuthMode,
    business::{BusinessError, BusinessLedger, BusinessScope, webhooks_pg::PgWebhooksStore},
    identity::PgSessionAuthority,
    webhooks_store::WebhookSecretKey,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};
/// Trusted Host capability that turns one verified delivery into Super Agent
/// work. `Ok(None)` means this Host has no worker binding for the channel, so
/// the event stays visibly unadmitted instead of claiming a run exists.
#[async_trait::async_trait]
pub trait DeliveryWake: Send + Sync {
    async fn wake(
        &self,
        tenant: &str,
        channel: &str,
        delivery: &str,
        event: &str,
        digest: &str,
        message: &str,
    ) -> Result<Option<String>, ()>;
}
struct App {
    authority: PgSessionAuthority,
    ledger: BusinessLedger,
    key: WebhookSecretKey,
    origin: String,
    origins: HashSet<String>,
    wake: Option<Arc<dyn DeliveryWake>>,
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
    let proof = s.authority.authenticate(h).await.map_err(|st| if st == StatusCode::BAD_REQUEST { error(StatusCode::BAD_REQUEST, "invalidRequest") } else { error(StatusCode::SERVICE_UNAVAILABLE, "unavailable") })?.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let tenant = TenantId::parse(raw).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let scope = s.ledger.bind_postgres(&tenant, proof).await.map_err(|e| match e { BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"), other => failure(other) })?;
    match scope.pg_is_tenant_admin().await {
        Ok(true) => Ok((scope, tenant)),
        Ok(false) => Err(error(StatusCode::FORBIDDEN, "forbidden")),
        Err(e) => Err(failure(e)),
    }
}
/// Routine mutations require a channel owner or tenant admin: a member must
/// not be able to schedule agent actions that run with the owner's authority.
async fn owner_scope(s: &App, h: &HeaderMap, raw: &str, channel: &str) -> Result<(BusinessScope, TenantId, String), Response> {
    if !crate::human_client::human_headers(h) {
        return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let proof = s.authority.authenticate(h).await.map_err(|st| if st == StatusCode::BAD_REQUEST { error(StatusCode::BAD_REQUEST, "invalidRequest") } else { error(StatusCode::SERVICE_UNAVAILABLE, "unavailable") })?.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let principal = proof.principal().to_owned();
    let tenant = TenantId::parse(raw).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let scope = s.ledger.bind_postgres(&tenant, proof).await.map_err(|e| match e { BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"), other => failure(other) })?;
    match scope.pg_is_tenant_admin().await {
        Ok(true) => return Ok((scope, tenant, principal)),
        Ok(false) => {}
        Err(e) => return Err(failure(e)),
    }
    match scope.pg_channel_members(channel).await {
        Ok(members) if members.iter().any(|m| m.principal_id == principal && m.role.split(',').any(|r| r.trim() == "owner")) => Ok((scope, tenant, principal)),
        Ok(_) => Err(error(StatusCode::FORBIDDEN, "forbidden")),
        Err(e) => Err(failure(e)),
    }
}
/// Listing stays available to any active channel member.
async fn member_scope(s: &App, h: &HeaderMap, raw: &str, channel: &str) -> Result<(BusinessScope, TenantId), Response> {
    if !crate::human_client::human_headers(h) {
        return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let proof = s.authority.authenticate(h).await.map_err(|st| if st == StatusCode::BAD_REQUEST { error(StatusCode::BAD_REQUEST, "invalidRequest") } else { error(StatusCode::SERVICE_UNAVAILABLE, "unavailable") })?.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let principal = proof.principal().to_owned();
    let tenant = TenantId::parse(raw).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let scope = s.ledger.bind_postgres(&tenant, proof).await.map_err(|e| match e { BusinessError::Denied => error(StatusCode::FORBIDDEN, "forbidden"), other => failure(other) })?;
    match scope.pg_is_tenant_admin().await {
        Ok(true) => return Ok((scope, tenant)),
        Ok(false) => {}
        Err(e) => return Err(failure(e)),
    }
    match scope.pg_channel_members(channel).await {
        Ok(members) if members.iter().any(|m| m.principal_id == principal) => Ok((scope, tenant)),
        Ok(_) => Err(error(StatusCode::FORBIDDEN, "forbidden")),
        Err(e) => Err(failure(e)),
    }
}
async fn store(s: &App, tenant: &TenantId) -> Result<PgWebhooksStore, Response> {
    PgWebhooksStore::open(&s.authority.checked_store(), tenant, &s.key).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))
}
fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok()).unwrap_or(0)
}
fn url(origin: &str, hook: &str) -> String {
    format!("{origin}/webhooks/generic/{hook}")
}
fn hook_json(origin: &str, h: &pharos_server::business::webhooks_pg::PgHookInfo) -> Value {
    json!({"hookId":h.hook_id,"channelId":h.channel_id,"name":h.name,"authMode":h.auth_mode,"maxBodyBytes":h.max_body_bytes,"ratePerMinute":h.rate_per_minute,"dailyLimit":h.daily_limit,"enabled":h.enabled,"createdBy":h.created_by,"revokedAt":h.revoked_at,"createdAt":h.created_at,"url":url(origin,&h.hook_id),"readiness":"unknown"})
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateBody {
    name: String,
    #[serde(default)]
    auth_mode: Option<String>,
    #[serde(default)]
    max_body_bytes: Option<u64>,
    #[serde(default)]
    rate_per_minute: Option<u32>,
    #[serde(default)]
    daily_limit: Option<u32>,
}
async fn list(State(s): State<Arc<App>>, Path((tenant, channel)): Path<(String, String)>, h: HeaderMap) -> Response {
    let (_, tenant_id) = match scope(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    let store = match store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    match store.list(&channel).await {
        Ok(rows) => response(StatusCode::OK, json!({"webhooks":rows.iter().map(|h|hook_json(&s.origin,h)).collect::<Vec<_>>()})),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn create(State(s): State<Arc<App>>, Path((tenant, channel)): Path<(String, String)>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    if h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).map(str::trim) != Some("application/json") {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 8192).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let body: CreateBody = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let auth_mode = match body.auth_mode.as_deref() {
        None => WebhookAuthMode::HmacSha256,
        Some("hmac_sha256") => WebhookAuthMode::HmacSha256,
        Some("header_secret") => WebhookAuthMode::HeaderSecret,
        Some(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let (scope, tenant_id) = match scope(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    let _ = scope;
    let store = match store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    let created_by = match s.authority.authenticate(&h).await { Ok(Some(p)) => p.principal().to_owned(), _ => return error(StatusCode::UNAUTHORIZED, "unauthorized") };
    match store.create(&channel, &body.name, auth_mode, body.max_body_bytes, body.rate_per_minute, body.daily_limit, &created_by, now_ms()).await {
        Ok((info, secret)) => response(StatusCode::CREATED, json!({"hook":hook_json(&s.origin,&info),"url":url(&s.origin,&info.hook_id),"secret":secret.as_str()})),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn revoke(State(s): State<Arc<App>>, Path((tenant, channel, hook)): Path<(String, String, String)>, h: HeaderMap) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    let (_, tenant_id) = match scope(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    let store = match store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    match store.revoke(&channel, &hook, now_ms()).await {
        Ok(true) => response(StatusCode::OK, json!({"hookId":hook,"revoked":true})),
        Ok(false) => error(StatusCode::NOT_FOUND, "notFound"),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
/// A verified delivery is admitted only when the Host actually configured a
/// worker for that channel, the body is valid UTF-8 within the delivery limit,
/// and the agent proof accepts it. Every outcome is written back to the event
/// row and audit log so a 202 is never mistaken for a completed run.
async fn admit_delivery(
    s: &App,
    received: &pharos_server::business::webhooks_pg::ReceivedEvent,
    body: &[u8],
    event_hint: Option<&str>,
) {
    let Some(wake) = s.wake.as_ref() else { return };
    let now_ms = now_ms();
    let record = |status: &'static str, audit: &'static str| {
        let identity = s.authority.checked_store();
        let (tenant, channel, hook, event) = (
            received.tenant_id.clone(),
            received.channel_id.clone(),
            received.hook_id.clone(),
            received.event_id.clone(),
        );
        async move {
            let _ = pharos_server::business::webhooks_pg::PgWebhooksStore::record_admission(
                &identity, &tenant, &channel, &hook, &event, status, audit, now_ms,
            )
            .await;
        }
    };
    let message = match std::str::from_utf8(body) {
        Ok(text) if !text.is_empty() && text.len() <= 16_384 => text,
        _ => {
            record("accepted", "admission_rejected").await;
            return;
        }
    };
    let digest = sha256_hex(body);
    let event = event_hint.filter(|v| !v.is_empty()).unwrap_or("webhook");
    match wake
        .wake(
            &received.tenant_id,
            &received.channel_id,
            &received.delivery_id,
            event,
            &digest,
            message,
        )
        .await
    {
        Ok(Some(_)) => record("woken", "woken").await,
        Ok(None) => record("accepted", "admission_pending").await,
        Err(()) => record("accepted", "admission_failed").await,
    }
}
async fn receive(State(s): State<Arc<App>>, Path(hook): Path<String>, h: HeaderMap, b: Body) -> Response {
    let bytes = match to_bytes(b, 262_145).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "payloadTooLarge"),
    };
    let header = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
    let signature = header("x-pharos-signature");
    let secret = header("x-pharos-secret");
    let event = header("x-pharos-event");
    let delivery = header("x-pharos-delivery");
    match PgWebhooksStore::receive(
        &s.authority.checked_store(),
        &s.key,
        &hook,
        &bytes,
        signature,
        secret,
        event,
        delivery,
        now_ms(),
    )
    .await
    {
        Ok(v) => {
            admit_delivery(&s, &v, &bytes, event).await;
            response(StatusCode::ACCEPTED, json!({"status":"accepted","eventId":v.event_id,"hookId":v.hook_id,"channelId":v.channel_id}))
        }
        Err(pharos_server::business::webhooks_pg::ReceiveError::NotFound) => error(StatusCode::NOT_FOUND, "notFound"),
        Err(pharos_server::business::webhooks_pg::ReceiveError::Unauthorized) => error(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(pharos_server::business::webhooks_pg::ReceiveError::TooLarge) => error(StatusCode::PAYLOAD_TOO_LARGE, "payloadTooLarge"),
        Err(pharos_server::business::webhooks_pg::ReceiveError::RateLimited) => error(StatusCode::TOO_MANY_REQUESTS, "rateLimited"),
        Err(pharos_server::business::webhooks_pg::ReceiveError::Unavailable) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn routine_json(tenant: &str, r: &pharos_server::business::webhooks_pg::PgRoutineInfo) -> Value {
    json!({"routineId":r.routine_id,"tenantId":tenant,"channelId":r.channel_id,"name":r.name,"triggerKind":r.trigger_kind,"triggerRef":r.trigger_ref,"cronExpr":r.cron_expr,"timezone":r.timezone,"instruction":r.instruction,"enabled":r.enabled,"nextRunAtMs":r.next_run_at_ms,"lastRunAtMs":r.last_run_at_ms,"createdBy":r.created_by,"createdAt":r.created_at})
}
fn routine_failure(e: pharos_server::business::webhooks_pg::RoutineError) -> Response {
    use pharos_server::business::webhooks_pg::RoutineError;
    match e {
        RoutineError::Invalid => error(StatusCode::BAD_REQUEST, "invalidRequest"),
        RoutineError::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        RoutineError::Denied => error(StatusCode::FORBIDDEN, "forbidden"),
        RoutineError::Conflict => error(StatusCode::CONFLICT, "conflict"),
        RoutineError::Unavailable => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn routines_store(s: &App, tenant: &TenantId) -> Result<pharos_server::business::webhooks_pg::PgRoutines, Response> {
    pharos_server::business::webhooks_pg::PgRoutines::open(&s.authority.checked_store(), tenant).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))
}
fn json_content(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).map(str::trim) == Some("application/json")
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateRoutineBody {
    name: String,
    trigger_kind: String,
    #[serde(default)]
    trigger_ref: Option<String>,
    #[serde(default)]
    cron_expr: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    instruction: String,
    #[serde(default)]
    enabled: Option<bool>,
}
/// A missing `timezone` preserves the current zone; explicit null or "" resets
/// to UTC, matching the SQLite surface.
fn routine_timezone_patch<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Some(<Option<String> as serde::Deserialize>::deserialize(deserializer)?.unwrap_or_default()))
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateRoutineBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    trigger_ref: Option<Option<String>>,
    #[serde(default)]
    cron_expr: Option<String>,
    #[serde(default, deserialize_with = "routine_timezone_patch")]
    timezone: Option<String>,
    #[serde(default)]
    instruction: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}
async fn list_routines(State(s): State<Arc<App>>, Path((tenant, channel)): Path<(String, String)>, h: HeaderMap) -> Response {
    let (_, tenant_id) = match member_scope(&s, &h, &tenant, &channel).await { Ok(v) => v, Err(e) => return e };
    let store = match routines_store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    match store.list(&channel).await {
        Ok(rows) => response(StatusCode::OK, json!({"routines":rows.iter().map(|r|routine_json(tenant_id.as_str(),r)).collect::<Vec<_>>()})),
        Err(e) => routine_failure(e),
    }
}
async fn create_routine(State(s): State<Arc<App>>, Path((tenant, channel)): Path<(String, String)>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    if !json_content(&h) { return error(StatusCode::BAD_REQUEST, "invalidRequest"); }
    let bytes = match to_bytes(b, 16_384).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let body: CreateRoutineBody = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let (_, tenant_id, actor) = match owner_scope(&s, &h, &tenant, &channel).await { Ok(v) => v, Err(e) => return e };
    let store = match routines_store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    match store.create(&channel, &body.name, &body.trigger_kind, body.trigger_ref.as_deref(), body.cron_expr.as_deref(), body.timezone.as_deref(), &body.instruction, body.enabled.unwrap_or(true), &actor, &actor, now_ms()).await {
        Ok(info) => response(StatusCode::CREATED, json!({"routine":routine_json(tenant_id.as_str(),&info)})),
        Err(e) => routine_failure(e),
    }
}
async fn update_routine(State(s): State<Arc<App>>, Path((tenant, channel, routine)): Path<(String, String, String)>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    if !json_content(&h) { return error(StatusCode::BAD_REQUEST, "invalidRequest"); }
    let bytes = match to_bytes(b, 16_384).await { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let body: UpdateRoutineBody = match serde_json::from_slice(&bytes) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest") };
    let (_, tenant_id, actor) = match owner_scope(&s, &h, &tenant, &channel).await { Ok(v) => v, Err(e) => return e };
    let store = match routines_store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    let patch = pharos_server::business::webhooks_pg::RoutinePatch {
        name: body.name.as_deref(),
        trigger_ref: body.trigger_ref.as_ref().map(|v| v.as_deref()),
        cron_expr: body.cron_expr.as_deref(),
        timezone: body.timezone.as_ref().map(|v| Some(v.as_str())),
        instruction: body.instruction.as_deref(),
        enabled: body.enabled,
    };
    match store.update(&channel, &routine, patch, &actor, now_ms()).await {
        Ok(info) => response(StatusCode::OK, json!({"routine":routine_json(tenant_id.as_str(),&info)})),
        Err(e) => routine_failure(e),
    }
}
async fn delete_routine(State(s): State<Arc<App>>, Path((tenant, channel, routine)): Path<(String, String, String)>, h: HeaderMap) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(StatusCode::FORBIDDEN, "forbidden"); }
    let (_, tenant_id, actor) = match owner_scope(&s, &h, &tenant, &channel).await { Ok(v) => v, Err(e) => return e };
    let store = match routines_store(&s, &tenant_id).await { Ok(v) => v, Err(e) => return e };
    match store.delete(&channel, &routine, &actor).await {
        Ok(()) => response(StatusCode::OK, json!({"routineId":routine,"deleted":true})),
        Err(e) => routine_failure(e),
    }
}
pub async fn postgres_webhooks_router(
    authority: PgSessionAuthority,
    key: WebhookSecretKey,
    origin: String,
    origins: HashSet<String>,
    wake: Option<Arc<dyn DeliveryWake>>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store()).await.map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/channels/{channel}/webhooks", get(list).post(create))
        .route("/api/v1/tenants/{tenant}/channels/{channel}/webhooks/{hook}", axum::routing::delete(revoke))
        .route("/webhooks/generic/{hook}", axum::routing::post(receive))
        .route("/api/v1/tenants/{tenant}/channels/{channel}/routines", get(list_routines).post(create_routine))
        .route("/api/v1/tenants/{tenant}/channels/{channel}/routines/{routine}", axum::routing::patch(update_routine).delete(delete_routine))
        .with_state(Arc::new(App { authority, ledger, key, origin, origins, wake })))
}

#[cfg(test)]
mod routine_body_tests {
    use super::*;
    #[test]
    fn timezone_patch_distinguishes_missing_null_and_value() {
        let missing: UpdateRoutineBody = serde_json::from_value(json!({})).unwrap();
        assert!(missing.timezone.is_none());
        let reset: UpdateRoutineBody = serde_json::from_value(json!({"timezone": null})).unwrap();
        assert_eq!(reset.timezone.as_deref(), Some(""));
        let set: UpdateRoutineBody = serde_json::from_value(json!({"timezone": "Europe/Copenhagen"})).unwrap();
        assert_eq!(set.timezone.as_deref(), Some("Europe/Copenhagen"));
    }
}
