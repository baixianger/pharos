//! Human-only HTTP management surface for Channel inbound webhooks, audit logs,
//! event status lookups, and Channel routines (ADR-0013).
//!
//! Agents and SuperAgents (`Bearer pha1_...`) are unconditionally rejected with
//! `403 Forbidden` so webhook URLs, secrets, and routine controls never enter
//! model-accessible surfaces.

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
    routing::{get, patch, post},
};
use pharos_server::{
    TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    tenant_access::{AccessError, MembershipAuthority},
    webhooks_store::{
        AuthMode, CreateRoutineRequest, CreateWebhookRequest, RoutineRecord, UpdateRoutineRequest,
        WebhookAuditEntry, WebhookEventRecord, WebhookSecretKey, WebhookSummary, WebhooksError,
        WebhooksStore,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    public_origin: String,
    webhook_key: WebhookSecretKey,
    github_client: reqwest::Client,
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

fn map_error(e: WebhooksError) -> Response {
    match e {
        WebhooksError::Invalid(_) => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        WebhooksError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
        WebhooksError::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        WebhooksError::Conflict => err(StatusCode::CONFLICT, "conflict"),
        WebhooksError::Unavailable => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(h, allowed)
}

fn is_agent_bearer(h: &HeaderMap) -> bool {
    h.get_all(header::AUTHORIZATION).iter().any(|v| {
        v.to_str().ok().is_some_and(|s| {
            let trimmed = s.trim();
            trimmed
                .split_once(' ')
                .is_some_and(|(scheme, tok)| {
                    scheme.eq_ignore_ascii_case("bearer") && tok.trim().starts_with("pha1_")
                })
                || trimmed.starts_with("pha1_")
        })
    })
}

async fn human_actor_and_runtime<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
) -> Result<(ChatActor, TenantRuntime), Response> {
    if h.contains_key(header::ORIGIN) && !crate::human_client::origin(h, &s.origins) { return Err(err(StatusCode::FORBIDDEN, "forbidden")); }
    if is_agent_bearer(h) {
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => err(StatusCode::UNAUTHORIZED, "unauthorized"),
            ReadError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
            ReadError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let tid = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &tid)
        .await
        .map_err(|e| match e {
            AccessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(&p.id, &tid)
        .await
        .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    Ok((
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: p.id.clone(),
            owner_principal_id: p.id,
            membership_instance: membership,
            session_ref: None,
        },
        rt,
    ))
}

fn require_channel_access(
    rt: &TenantRuntime,
    actor: &ChatActor,
    channel_id: &str,
    require_owner: bool,
) -> Result<(), WebhooksError> {
    let collab = rt.collaboration().map_err(|e| match e {
        pharos_server::Error::NotFound => WebhooksError::NotFound,
        _ => WebhooksError::Unavailable,
    })?;
    let members = collab.members(actor, channel_id).map_err(|e| match e {
        pharos_server::Error::NotFound => WebhooksError::Denied,
        _ => WebhooksError::Unavailable,
    })?;
    let me = members
        .iter()
        .find(|m| {
            m.kind == ChatActorKind::User
                && m.actor_id == actor.actor_id
                && m.membership_instance == actor.membership_instance
        })
        .ok_or(WebhooksError::Denied)?;
    if require_owner && me.role != "owner" {
        return Err(WebhooksError::Denied);
    }
    Ok(())
}

async fn read_json_body<T: for<'de> Deserialize<'de>>(
    h: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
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
    let raw = to_bytes(body, 64 * 1024)
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    serde_json::from_slice(&raw).map_err(|_| err(StatusCode::BAD_REQUEST, "invalidRequest"))
}

pub fn webhooks_manage_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    public_origin: String,
    webhook_key: WebhookSecretKey,
) -> Router {
    let state = Arc::new(App {
        bridge,
        origins,
        public_origin: public_origin.trim_end_matches('/').to_owned(),
        webhook_key,
        github_client: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build().expect("GitHub client"),
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/webhooks",
            get(list_webhooks::<S, A>).post(create_webhook::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/provider-webhooks",
            post(create_provider_webhook::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/webhooks/{hookId}/rotate",
            post(rotate_webhook::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/webhooks/{hookId}",
            axum::routing::delete(revoke_webhook::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/webhooks/{hookId}/events/{eventId}",
            get(get_webhook_event::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/webhooks/{hookId}/audit",
            get(list_webhook_audit::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{connection}/github/hooks/{hook}/deliveries",
            get(github_deliveries::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{connection}/github/hooks/{hook}/deliveries/{delivery}/redeliver",
            post(github_redeliver::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/routines",
            get(list_routines::<S, A>).post(create_routine::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/routines/{routineId}",
            patch(update_routine::<S, A>).delete(delete_routine::<S, A>),
        )
        .with_state(state)
}

// Repository-hook recovery is deliberately scoped to the verified repository
// on a tenant-admin connection. It does not imply a static worker binding.
fn github_numeric_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit()) && value != "0"
}
fn github_repo(value: &str) -> bool {
    let Some((owner, repo)) = value.split_once('/') else { return false };
    [owner, repo].into_iter().all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 100 && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
}
async fn github_json(mut res: reqwest::Response) -> Result<Value, ()> {
    if !res.status().is_success() { return Err(()); }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| ())? {
        if bytes.len().saturating_add(chunk.len()) > 1024 * 1024 { return Err(()); }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| ())
}
async fn github_recovery_context<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>, h: &HeaderMap, tenant: &str, connection: &str, hook: &str,
) -> Result<(String, zeroize::Zeroizing<String>, TenantRuntime, std::sync::mpsc::Sender<()>, tokio::sync::OwnedSemaphorePermit), Response> {
    if !github_numeric_id(hook) { return Err(err(StatusCode::BAD_REQUEST, "invalidRequest")); }
    let (actor, rt) = human_actor_and_runtime(s, h, tenant).await?;
    let tid = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    match s.bridge.tenants.is_admin(&actor.actor_id, &tid).await {
        Ok(true) => {},
        Ok(false) | Err(AccessError::Denied) => return Err(err(StatusCode::FORBIDDEN, "forbidden")),
        Err(_) => return Err(err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")),
    }
    let key = s.webhook_key.clone();
    let id = connection.to_owned();
    static RECOVERY_SLOTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let permit = RECOVERY_SLOTS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone().try_acquire_owned().map_err(|_| err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (ready, loaded) = tokio::sync::oneshot::channel::<(serde_json::Value, zeroize::Zeroizing<String>, TenantRuntime)>();
    tokio::task::spawn_blocking(move || {
        let result = (|| {
            let store = pharos_server::connections_store::ConnectionsStore::open(&rt, &key)?;
            let guard = store.admission_guard(&id)?;
            let info = store.list()?.into_iter().find(|c| c.id == id && !c.revoked && c.provider == "github").ok_or(())?;
            let (provider, secret) = store.load(&id)?;
            if provider != "github" { return Err(()); }
            if ready.send((info.identity, secret, rt)).is_ok() { let _ = wait.recv(); }
            drop(guard);
            Ok::<_, ()>(())
        })();
        // If setup failed, dropping the sender closes the receiver.
        let _ = result;
    });
    let (identity, secret, rt) = match loaded.await { Ok(v) => v, _ => return Err(err(StatusCode::SERVICE_UNAVAILABLE, "connectionUnavailable")) };
    let repo = identity["repository"].as_str().filter(|v| github_repo(v)).ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "connectionUnavailable"))?;
    let expected_id = identity["repositoryId"].as_i64().filter(|v| *v > 0).ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "connectionUnavailable"))?;
    let res = s.github_client.get(format!("https://api.github.com/repos/{repo}"))
        .header("User-Agent", "Pharos").header("Accept", "application/vnd.github+json")
        .bearer_auth(secret.as_str()).send().await.map_err(|_| err(StatusCode::BAD_GATEWAY, "providerUnavailable"))?;
    let current = github_json(res).await.map_err(|_| err(StatusCode::BAD_GATEWAY, "providerUnavailable"))?;
    if current["id"].as_i64() != Some(expected_id) { return Err(err(StatusCode::CONFLICT, "repositoryChanged")); }
    Ok((repo.to_owned(), secret, rt, release, permit))
}
async fn github_deliveries<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>, Path((tenant, connection, hook)): Path<(String, String, String)>, h: HeaderMap,
) -> Response {
    let (repo, secret, _rt, _release, _permit) = match github_recovery_context(&s, &h, &tenant, &connection, &hook).await { Ok(v) => v, Err(e) => return e };
    let res = s.github_client.get(format!("https://api.github.com/repos/{repo}/hooks/{hook}/deliveries?per_page=100"))
        .header("User-Agent", "Pharos").header("Accept", "application/vnd.github+json").bearer_auth(secret.as_str()).send().await;
    let Ok(res) = res else { return err(StatusCode::BAD_GATEWAY, "providerUnavailable") };
    let Ok(Value::Array(rows)) = github_json(res).await else { return err(StatusCode::BAD_GATEWAY, "providerUnavailable") };
    let deliveries: Vec<_> = rows.into_iter().map(|d| json!({"id":d["id"],"guid":d["guid"],"status":d["status"],"statusCode":d["status_code"],"deliveredAt":d["delivered_at"],"event":d["event"],"action":d["action"]})).collect();
    response(StatusCode::OK, json!({"repository":repo,"hookId":hook,"deliveries":deliveries,"scope":"repositoryHook","complete":false}))
}
async fn github_redeliver<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>, Path((tenant, connection, hook, delivery)): Path<(String, String, String, String)>, h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) { return err(StatusCode::FORBIDDEN, "forbidden"); }
    if !github_numeric_id(&delivery) { return err(StatusCode::BAD_REQUEST, "invalidRequest"); }
    let mut keys = h.get_all("idempotency-key").iter();
    let request_key = match (keys.next(), keys.next()) {
        (Some(v), None) => match v.to_str() { Ok(v) if !v.is_empty() && v.len() <= 128 && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) => v.to_owned(), _ => return err(StatusCode::BAD_REQUEST, "invalidRequest") },
        _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let (repo, secret, rt, _release, _permit) = match github_recovery_context(&s, &h, &tenant, &connection, &hook).await { Ok(v) => v, Err(e) => return e };
    let key = s.webhook_key.clone();
    let rkey = request_key.clone();
    let conn = connection.clone();
    let hook_id = hook.clone();
    let delivery_id = delivery.clone();
    let reservation = tokio::task::spawn_blocking(move || {
        let mut store = WebhooksStore::open_or_init(&rt, key)?;
        let result = store.reserve_github_recovery(&rkey, &conn, &hook_id, &delivery_id)?;
        Ok::<_, WebhooksError>((rt, result))
    }).await;
    let (rt, prior) = match reservation { Ok(Ok(v)) => v, Ok(Err(e)) => return map_error(e), Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable") };
    if let Some(status) = prior { return response(StatusCode::OK, json!({"status":status,"deliveryId":delivery})); }
    let outcome = match s.github_client.post(format!("https://api.github.com/repos/{repo}/hooks/{hook}/deliveries/{delivery}/attempts"))
        .header("User-Agent", "Pharos").header("Accept", "application/vnd.github+json").bearer_auth(secret.as_str()).send().await {
        Ok(res) if res.status() == StatusCode::ACCEPTED => "requested",
        Ok(res) if res.status().is_client_error() => "providerRejected",
        // Network errors and server errors can follow a committed provider request.
        _ => "outcomeUnknown",
    };
    if outcome != "outcomeUnknown" {
        let key = s.webhook_key.clone();
        let rkey = request_key.clone();
        let result = tokio::task::spawn_blocking(move || WebhooksStore::open_or_init(&rt, key)?.finish_github_recovery(&rkey, outcome)).await;
        if !matches!(result, Ok(Ok(()))) { return response(StatusCode::BAD_GATEWAY, json!({"status":"outcomeUnknown","deliveryId":delivery})); }
    }
    let status = if outcome == "requested" { StatusCode::ACCEPTED } else { StatusCode::BAD_GATEWAY };
    response(status, json!({"status":outcome,"deliveryId":delivery}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateProviderWebhookHttp { name: String, connection_id: String }

async fn create_provider_webhook<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>, Path((tenant, channel)): Path<(String, String)>, h: HeaderMap, body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) { return err(StatusCode::FORBIDDEN, "forbidden"); }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await { Ok(v) => v, Err(e) => return e };
    let tid = match TenantId::parse(&tenant) { Ok(v) => v, Err(_) => return err(StatusCode::FORBIDDEN, "forbidden") };
    match s.bridge.tenants.is_admin(&actor.actor_id, &tid).await {
        Ok(true) => {}, Ok(false) | Err(AccessError::Denied) => return err(StatusCode::FORBIDDEN, "forbidden"),
        Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
    let req: CreateProviderWebhookHttp = match read_json_body(&h, body).await { Ok(v) => v, Err(e) => return e };
    let key = s.webhook_key.clone();
    let url = s.public_origin.clone();
    let result = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let connections = pharos_server::connections_store::ConnectionsStore::open(&rt, &key).map_err(|_| WebhooksError::Unavailable)?;
        let _guard = connections.admission_guard(&req.connection_id).map_err(|_| WebhooksError::Unavailable)?;
        let info = connections.list().map_err(|_| WebhooksError::Unavailable)?.into_iter()
            .find(|c| c.id == req.connection_id && !c.revoked).ok_or(WebhooksError::NotFound)?;
        let (provider, _credential) = connections.load(&req.connection_id).map_err(|_| WebhooksError::Unavailable)?;
        if provider != info.provider || !matches!(provider.as_str(), "github" | "linear") { return Err(WebhooksError::Conflict); }
        if (provider == "github" && info.identity["repositoryId"].as_i64().filter(|v| *v > 0).is_none())
            || (provider == "linear" && info.identity["organizationId"].as_str().filter(|v| !v.is_empty()).is_none()) {
            return Err(WebhooksError::Conflict);
        }
        let mut store = WebhooksStore::open_or_init(&rt, key)?;
        let created = store.create_provider_webhook(CreateWebhookRequest {
            channel_id: &channel, name: &req.name, auth_mode: AuthMode::HmacSha256,
            max_body_bytes: None, rate_per_minute: None, daily_limit: None,
            created_by: &actor.actor_id, now_ms: now_ms(),
        }, &provider, &req.connection_id)?;
        Ok::<_, WebhooksError>((created, provider, req.connection_id))
    }).await;
    match result {
        Ok(Ok((created, provider, connection_id))) => response(StatusCode::CREATED, json!({
            "hook":webhook_json(&created.hook), "provider":provider, "connectionId":connection_id,
            "url":format!("{}/webhooks/{}/{}", url, provider, created.hook.hook_id),
            "secret":created.secret, "readiness":"unknown"
        })),
        Ok(Err(e)) => map_error(e), Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateWebhookHttp {
    name: String,
    auth_mode: Option<String>,
    max_body_bytes: Option<u64>,
    rate_per_minute: Option<u32>,
    daily_limit: Option<u32>,
}

async fn create_webhook<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let req: CreateWebhookHttp = match read_json_body(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let auth_mode = match req.auth_mode.as_deref() {
        None => AuthMode::HmacSha256,
        Some(v) => match AuthMode::parse(v) {
            Some(m) => m,
            None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        },
    };
    let key = s.webhook_key.clone();
    let public_origin = s.public_origin.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let mut store = WebhooksStore::open_or_init(&rt, key)?;
        store.create_webhook(CreateWebhookRequest {
            channel_id: &channel,
            name: &req.name,
            auth_mode,
            max_body_bytes: req.max_body_bytes,
            rate_per_minute: req.rate_per_minute,
            daily_limit: req.daily_limit,
            created_by: &actor.actor_id,
            now_ms: ts,
        })
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(created)) => {
            let url = format!("{}/webhooks/generic/{}", public_origin, created.hook.hook_id);
            response(
                StatusCode::CREATED,
                json!({
                    "hook": webhook_json(&created.hook),
                    "url": url,
                    "secret": created.secret,
                }),
            )
        }
    }
}

async fn list_webhooks<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let public_origin = s.public_origin.clone();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let Some(store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Ok(Vec::new());
        };
        let hooks = store.list_webhooks(&channel)?;
        hooks.into_iter().map(|hook| {
            let binding = store.provider_binding(&hook.hook_id)?;
            let provider = binding.as_ref().map(|b| b.provider.as_str()).unwrap_or("generic");
            let mut item = webhook_json(&hook);
            item["url"] = json!(format!("{}/webhooks/{}/{}", public_origin, provider, hook.hook_id));
            item["providerBinding"] = match binding {
                Some(b) => json!({"provider": b.provider, "connectionId": b.connection_id}),
                None => Value::Null,
            };
            Ok(item)
        }).collect::<Result<Vec<_>, WebhooksError>>()
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(items)) => response(StatusCode::OK, json!({ "webhooks": items })),
    }
}

async fn rotate_webhook<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, hook_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let Some(mut store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        store.rotate_webhook(&channel, &hook_id, &actor.actor_id, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(rotated)) => response(
            StatusCode::OK,
            json!({
                "hookId": rotated.hook_id,
                "secret": rotated.secret,
            }),
        ),
    }
}

async fn revoke_webhook<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, hook_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let ts = now_ms();
    let hid = hook_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let Some(mut store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        store.revoke_webhook(&channel, &hid, &actor.actor_id, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(())) => response(
            StatusCode::OK,
            json!({ "hookId": hook_id, "revoked": true }),
        ),
    }
}

async fn get_webhook_event<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, hook_id, event_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let res = tokio::task::spawn_blocking(move || {
        let Some(store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        let Some(hook) = store.get_webhook_summary(&hook_id)? else {
            return Err(WebhooksError::NotFound);
        };
        require_channel_access(&rt, &actor, &hook.channel_id, false)?;
        let Some(event) = store.get_event(&hook_id, &event_id)? else {
            return Err(WebhooksError::NotFound);
        };
        Ok(event)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(event)) => response(StatusCode::OK, event_json(&event)),
    }
}

async fn list_webhook_audit<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, hook_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, true)?;
        let Some(store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        store.list_audit(&channel, &hook_id, 200)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(entries)) => response(
            StatusCode::OK,
            json!({ "audit": entries.iter().map(audit_json).collect::<Vec<_>>() }),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateRoutineHttp {
    name: String,
    trigger_kind: String,
    trigger_ref: Option<String>,
    cron_expr: Option<String>,
    timezone: Option<String>,
    instruction: String,
    enabled: Option<bool>,
}

async fn create_routine<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let req: CreateRoutineHttp = match read_json_body(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, false)?;
        let mut store = WebhooksStore::open_or_init(&rt, key)?;
        store.create_routine(CreateRoutineRequest {
            channel_id: &channel,
            name: &req.name,
            trigger_kind: &req.trigger_kind,
            trigger_ref: req.trigger_ref.as_deref(),
            cron_expr: req.cron_expr.as_deref(),
            timezone: req.timezone.as_deref(),
            instruction: &req.instruction,
            enabled: req.enabled.unwrap_or(true),
            created_by: &actor.actor_id,
            now_ms: ts,
        })
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(routine)) => response(StatusCode::CREATED, json!({ "routine": routine_json(&routine) })),
    }
}

async fn list_routines<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, false)?;
        let Some(store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Ok(Vec::new());
        };
        store.list_routines(&channel)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(routines)) => response(
            StatusCode::OK,
            json!({ "routines": routines.iter().map(routine_json).collect::<Vec<_>>() }),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateRoutineHttp {
    name: Option<String>,
    #[serde(default)]
    trigger_ref: Option<Option<String>>,
    cron_expr: Option<String>,
    #[serde(default, deserialize_with = "routine_timezone_patch")]
    timezone: Option<String>,
    instruction: Option<String>,
    enabled: Option<bool>,
}

// Missing patch field preserves the current timezone; explicit null resets to UTC.
fn routine_timezone_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(Some(
        Option::<String>::deserialize(deserializer)?.unwrap_or_default(),
    ))
}

#[cfg(test)]
#[test]
fn cron_timezone_patch_null_and_omission() {
    let missing: UpdateRoutineHttp = serde_json::from_value(json!({})).unwrap();
    assert_eq!(missing.timezone, None);
    for value in [serde_json::Value::Null, json!(""), json!("UTC")] {
        let patch: UpdateRoutineHttp = serde_json::from_value(json!({"timezone": value})).unwrap();
        assert!(patch.timezone.is_some());
        assert_eq!(
            patch
                .timezone
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("UTC"),
            "UTC"
        );
    }
}

#[cfg(test)]
#[test]
fn cron_timezone_create_null_and_invalid_error_mapping() {
    for payload in [
        json!({"name":"Cron","triggerKind":"cron","cronExpr":"0 0 * * *","instruction":"Check"}),
        json!({"name":"Cron","triggerKind":"cron","cronExpr":"0 0 * * *","instruction":"Check","timezone":null}),
    ] {
        let request: CreateRoutineHttp = serde_json::from_value(payload).unwrap();
        assert_eq!(request.timezone, None);
    }
    assert_eq!(
        map_error(WebhooksError::Invalid("invalid IANA timezone".into())).status(),
        StatusCode::BAD_REQUEST
    );
}

async fn update_routine<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, routine_id)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let req: UpdateRoutineHttp = match read_json_body(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, false)?;
        let Some(mut store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        store.update_routine(
            &channel,
            &routine_id,
            UpdateRoutineRequest {
                name: req.name.as_deref(),
                trigger_ref: req.trigger_ref.as_ref().map(|o| o.as_deref()),
                cron_expr: req.cron_expr.as_deref(),
                timezone: req.timezone.as_deref(),
                instruction: req.instruction.as_deref(),
                enabled: req.enabled,
                now_ms: ts,
            },
        )
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(routine)) => response(StatusCode::OK, json!({ "routine": routine_json(&routine) })),
    }
}

async fn delete_routine<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, routine_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match human_actor_and_runtime(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let key = s.webhook_key.clone();
    let rid = routine_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        require_channel_access(&rt, &actor, &channel, false)?;
        let Some(mut store) = WebhooksStore::open_if_exists(&rt, key)? else {
            return Err(WebhooksError::NotFound);
        };
        store.delete_routine(&channel, &rid)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(())) => response(
            StatusCode::OK,
            json!({ "routineId": routine_id, "deleted": true }),
        ),
    }
}

fn webhook_json(w: &WebhookSummary) -> Value {
    json!({
        "hookId": w.hook_id,
        "tenantId": w.tenant_id,
        "channelId": w.channel_id,
        "name": w.name,
        "authMode": w.auth_mode,
        "maxBodyBytes": w.max_body_bytes,
        "ratePerMinute": w.rate_per_minute,
        "dailyLimit": w.daily_limit,
        "enabled": w.enabled,
        // Configuration is not proof that the worker and binding are available.
        "readiness": "unknown",
        "createdBy": w.created_by,
        "revokedAt": w.revoked_at,
        "createdAt": w.created_at,
    })
}

fn event_json(e: &WebhookEventRecord) -> Value {
    json!({
        "eventId": e.event_id,
        "hookId": e.hook_id,
        "deliveryId": e.delivery_id,
        "status": e.status,
        "createdAt": e.created_at,
    })
}

fn audit_json(a: &WebhookAuditEntry) -> Value {
    json!({
        "seq": a.seq,
        "hookId": a.hook_id,
        "channelId": a.channel_id,
        "actorPrincipal": a.actor_principal,
        "eventType": a.event_type,
        "eventId": a.event_id,
        "createdAt": a.created_at,
    })
}

fn routine_json(r: &RoutineRecord) -> Value {
    json!({
        "routineId": r.routine_id,
        "tenantId": r.tenant_id,
        "channelId": r.channel_id,
        "name": r.name,
        "triggerKind": r.trigger_kind,
        "triggerRef": r.trigger_ref,
        "cronExpr": r.cron_expr,
        "timezone": r.timezone,
        "instruction": r.instruction,
        "enabled": r.enabled,
        "nextRunAtMs": r.next_run_at_ms,
        "lastRunAtMs": r.last_run_at_ms,
        "createdBy": r.created_by,
        "createdAt": r.created_at,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn github_recovery_paths_reject_url_injection() {
        assert!(super::github_repo("owner/project-name"));
        for v in ["owner/../repo", "owner/a?x=1", "https://example.com/a", "a/%2f", "a/..", "a/b/c"] {
            assert!(!super::github_repo(v), "{v}");
        }
        assert!(super::github_numeric_id("123456"));
        for v in ["", "0", "-1", "1/attempts", "1?x=2", "123456789012345678901"] {
            assert!(!super::github_numeric_id(v), "{v}");
        }
    }

    use super::*;
    use async_trait::async_trait;
    use pharos_api::identity::ServerPrincipal;
    use pharos_server::{
        TenantCatalog,
        agents::{Authority, Registry, User as AgentUser},
        tenant_access::TenantAccess,
    };
    use std::{collections::HashMap, os::unix::fs::PermissionsExt};

    #[derive(Clone)]
    struct TestSessions;

    #[async_trait]
    impl SessionAuthenticator for TestSessions {
        async fn authenticate(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
            let token = headers
                .get("x-test-user")
                .and_then(|v| v.to_str().ok())
                .ok_or(ReadError::Unauthenticated)?;
            Ok(ServerPrincipal {
                id: token.to_owned(),
                display_name: None,
            })
        }
    }

    #[derive(Clone)]
    struct TestMembership {
        orgs: HashMap<String, Vec<String>>,
    }

    impl MembershipAuthority for TestMembership {
        type Error = ();

        async fn membership_role(
            &self,
            _principal: &str,
            _organization: &str,
        ) -> Result<Option<String>, Self::Error> {
            Ok(Some("owner".into()))
        }

        async fn membership_id(
            &self,
            principal: &str,
            organization: &str,
        ) -> Result<Option<String>, Self::Error> {
            Ok(self
                .orgs
                .get(organization)
                .filter(|v| v.iter().any(|u| u == principal))
                .map(|_| format!("mem-{principal}-{organization}")))
        }

        async fn organizations_for(&self, principal: &str) -> Result<Vec<String>, Self::Error> {
            Ok(self
                .orgs
                .iter()
                .filter(|(_, members)| members.iter().any(|m| m == principal))
                .map(|(org, _)| org.clone())
                .collect())
        }

        async fn is_member(
            &self,
            principal: &str,
            organization: &str,
        ) -> Result<bool, Self::Error> {
            Ok(self
                .orgs
                .get(organization)
                .is_some_and(|v| v.iter().any(|u| u == principal)))
        }
    }

    struct AgentAuth;
    impl Authority for AgentAuth {
        fn membership_current(&self, _: &str, _: &str, _: &str) -> bool {
            true
        }
        fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn webhooks_and_routines_http_reject_agents_and_enforce_owner_and_tenant_isolation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let authority = TestMembership {
            orgs: HashMap::from([
                ("org-a".into(), vec!["owner-a".into(), "member-a".into()]),
                ("org-b".into(), vec!["owner-b".into()]),
            ]),
        };
        let access =
            TenantAccess::initialize(catalog, dir.path().join("mapping.sqlite"), authority).unwrap();
        let tid_a = access.provision_for_admin("owner-a", "org-a").await.unwrap();
        let tid_b = access.provision_for_admin("owner-b", "org-b").await.unwrap();
        let (_, rt_a) = access.resolve("owner-a", &tid_a).await.unwrap();
        let (_, rt_b) = access.resolve("owner-b", &tid_b).await.unwrap();

        let collab_a = rt_a.collaboration().unwrap();
        let _collab_b = rt_b.collaboration().unwrap();
        let owner_actor = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "owner-a".into(),
            owner_principal_id: "owner-a".into(),
            membership_instance: "mem-owner-a-org-a".into(),
            session_ref: None,
        };
        let member_actor = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "member-a".into(),
            owner_principal_id: "member-a".into(),
            membership_instance: "mem-member-a-org-a".into(),
            session_ref: None,
        };
        let chan_a = collab_a.create_channel(&owner_actor, "k-chan", "Webhooks").unwrap();
        collab_a
            .set_member(&owner_actor, &chan_a.channel_id, &member_actor, "member", true)
            .unwrap();

        let mut registry = Registry::open(&rt_a).unwrap();
        let (_, agent_token) = registry
            .register(
                &AgentAuth,
                &AgentUser {
                    principal: "owner-a",
                    membership: "mem-owner-a-org-a",
                },
                "SuperAgent",
                None,
                None,
                i64::try_from(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_secs(),
                )
                .unwrap()
                    + 600,
                &["channel.read".into(), "channel.post".into()],
            )
            .unwrap();

        let origin = "https://pharos.example";
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-test");
        let bridge = Arc::new(IdentityTenantBridge {
            sessions: TestSessions,
            tenants: access,
        });
        let app = webhooks_manage_router(
            bridge,
            HashSet::from([origin.into()]),
            origin.into(),
            key.clone(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url_for = |path: &str| format!("http://{addr}{path}");

        let base = format!(
            "/api/v1/tenants/{}/channels/{}",
            tid_a.as_str(),
            chan_a.channel_id
        );

        // Agent token MUST be rejected with 403 on all webhook and routine endpoints.
        for (method, path) in [
            (reqwest::Method::POST, format!("{base}/webhooks")),
            (reqwest::Method::GET, format!("{base}/webhooks")),
            (reqwest::Method::POST, format!("{base}/webhooks/wh_1/rotate")),
            (reqwest::Method::DELETE, format!("{base}/webhooks/wh_1")),
            (reqwest::Method::GET, format!("{base}/webhooks/wh_1/audit")),
            (
                reqwest::Method::GET,
                format!("/api/v1/tenants/{}/webhooks/wh_1/events/evt_1", tid_a.as_str()),
            ),
            (reqwest::Method::GET, format!("{base}/routines")),
            (reqwest::Method::POST, format!("{base}/routines")),
            (reqwest::Method::PATCH, format!("{base}/routines/rtn_1")),
            (reqwest::Method::DELETE, format!("{base}/routines/rtn_1")),
        ] {
            let mut req = client
                .request(method.clone(), url_for(&path))
                .header("origin", origin)
                .header("authorization", format!("Bearer {agent_token}"))
                .header("x-test-user", "owner-a");
            if matches!(method, reqwest::Method::POST | reqwest::Method::PATCH) {
                req = req.header("content-type", "application/json").body("{}");
            }
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), 403, "agent allowed on {method} {path}");
        }

        // Non-owner channel member is forbidden from creating/listing webhooks.
        let non_owner_res = client
            .post(url_for(&format!("{base}/webhooks")))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("x-test-user", "member-a")
            .body(r#"{"name":"Deploy"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(non_owner_res.status(), 403);

        // Owner creates webhook -> 201 with secret shown once.
        let created_res = client
            .post(url_for(&format!("{base}/webhooks")))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("x-test-user", "owner-a")
            .body(r#"{"name":"Deploy","authMode":"header_secret","ratePerMinute":5,"dailyLimit":50}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(created_res.status(), 201);
        let created_json: Value = created_res.json().await.unwrap();
        let hook_id = created_json["hook"]["hookId"].as_str().unwrap().to_owned();
        let secret = created_json["secret"].as_str().unwrap().to_owned();
        assert_eq!(
            created_json["url"],
            format!("{origin}/webhooks/generic/{hook_id}")
        );
        assert!(secret.starts_with("phw1_"));

        // List webhooks -> NO secret returned.
        let list_res = client
            .get(url_for(&format!("{base}/webhooks")))
            .header("x-test-user", "owner-a")
            .send()
            .await
            .unwrap();
        assert_eq!(list_res.status(), 200);
        let list_str = list_res.text().await.unwrap();
        assert!(!list_str.contains(&secret));

        // Record an event directly in store, check event lookup tenant isolation.
        let evt = {
            let mut store = WebhooksStore::open_or_init(&rt_a, key.clone()).unwrap();
            store
                .record_event_and_audit(&chan_a.channel_id, &hook_id, "deliv-1", false, 5_000)
                .unwrap()
        };
        let evt_ok = client
            .get(url_for(&format!(
                "/api/v1/tenants/{}/webhooks/{}/events/{}",
                tid_a.as_str(),
                hook_id,
                evt.event_id
            )))
            .header("x-test-user", "owner-a")
            .send()
            .await
            .unwrap();
        assert_eq!(evt_ok.status(), 200);
        let evt_wrong_tenant = client
            .get(url_for(&format!(
                "/api/v1/tenants/{}/webhooks/{}/events/{}",
                tid_b.as_str(),
                hook_id,
                evt.event_id
            )))
            .header("x-test-user", "owner-b")
            .send()
            .await
            .unwrap();
        assert_eq!(evt_wrong_tenant.status(), 404);

        // Rotate + Revoke + Audit.
        let rot_res = client
            .post(url_for(&format!("{base}/webhooks/{hook_id}/rotate")))
            .header("origin", origin)
            .header("x-test-user", "owner-a")
            .send()
            .await
            .unwrap();
        assert_eq!(rot_res.status(), 200);
        let rot_json: Value = rot_res.json().await.unwrap();
        let new_secret = rot_json["secret"].as_str().unwrap().to_owned();
        assert_ne!(new_secret, secret);

        let rev_res = client
            .delete(url_for(&format!("{base}/webhooks/{hook_id}")))
            .header("origin", origin)
            .header("x-test-user", "owner-a")
            .send()
            .await
            .unwrap();
        assert_eq!(rev_res.status(), 200);

        let audit_res = client
            .get(url_for(&format!("{base}/webhooks/{hook_id}/audit")))
            .header("x-test-user", "owner-a")
            .send()
            .await
            .unwrap();
        assert_eq!(audit_res.status(), 200);
        let audit_str = audit_res.text().await.unwrap();
        assert!(!audit_str.contains(&secret));
        assert!(!audit_str.contains(&new_secret));

        // Routine create (invalid cron -> 400; valid -> 201) + list + patch + delete.
        let bad_rtn = client
            .post(url_for(&format!("{base}/routines")))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("x-test-user", "member-a")
            .body(r#"{"name":"Bad","triggerKind":"cron","cronExpr":"bad","instruction":"Check"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_rtn.status(), 400);

        let good_rtn = client
            .post(url_for(&format!("{base}/routines")))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("x-test-user", "member-a")
            .body(r#"{"name":"Daily Standup","triggerKind":"cron","cronExpr":"0 9 * * *","instruction":"Summarize yesterday."}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(good_rtn.status(), 201);
        let rtn_json: Value = good_rtn.json().await.unwrap();
        let routine_id = rtn_json["routine"]["routineId"].as_str().unwrap();

        let patch_rtn = client
            .patch(url_for(&format!("{base}/routines/{routine_id}")))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("x-test-user", "member-a")
            .body(r#"{"enabled":false}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(patch_rtn.status(), 200);
        let patched: Value = patch_rtn.json().await.unwrap();
        assert_eq!(patched["routine"]["enabled"], false);
        assert!(patched["routine"]["nextRunAtMs"].is_null());

        let del_rtn = client
            .delete(url_for(&format!("{base}/routines/{routine_id}")))
            .header("origin", origin)
            .header("x-test-user", "member-a")
            .send()
            .await
            .unwrap();
        assert_eq!(del_rtn.status(), 200);
        server_task.abort();
    }
}
