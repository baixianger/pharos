//! Human-admin provider credential lifecycle. Verification is read-only and
//! uses fixed provider endpoints; local revocation does not revoke at provider.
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
    connections_store::ConnectionsStore,
    tenant_access::{AccessError, MembershipAuthority},
    webhooks_store::WebhookSecretKey,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    key: WebhookSecretKey,
    client: reqwest::Client,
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    provider: String,
    secret: String,
    repository: Option<String>,
    team_id: Option<String>,
    project_id: Option<String>,
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 256
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}
async fn verify(client: &reqwest::Client, req: &Request) -> Result<Value, ()> {
    if req.secret.is_empty() || req.secret.len() > 4096 || req.secret.chars().any(char::is_control)
    {
        return Err(());
    }
    match req.provider.as_str() {
        "github" => {
            let repo = req.repository.as_deref().ok_or(())?;
            let (owner, name) = repo.split_once('/').ok_or(())?;
            if !valid_id(owner)
                || !valid_id(name)
                || req.team_id.is_some()
                || req.project_id.is_some()
            {
                return Err(());
            }
            let fetch = |url: String| {
                client
                    .get(url)
                    .header("User-Agent", "Pharos")
                    .header("Accept", "application/vnd.github+json")
                    .bearer_auth(&req.secret)
                    .send()
            };
            let user: Value = fetch("https://api.github.com/user".into())
                .await
                .map_err(|_| ())?
                .error_for_status()
                .map_err(|_| ())?
                .json()
                .await
                .map_err(|_| ())?;
            let repository: Value = fetch(format!("https://api.github.com/repos/{owner}/{name}"))
                .await
                .map_err(|_| ())?
                .error_for_status()
                .map_err(|_| ())?
                .json()
                .await
                .map_err(|_| ())?;
            let user_id = user["id"].as_i64().filter(|v| *v > 0).ok_or(())?;
            let repo_id = repository["id"].as_i64().filter(|v| *v > 0).ok_or(())?;
            let full = repository["full_name"].as_str().ok_or(())?;
            Ok(
                json!({"accountId":user_id,"accountLogin":user["login"].as_str().ok_or(())?,"repositoryId":repo_id,"repository":full}),
            )
        }
        "linear" => {
            if req.repository.is_some()
                || req.team_id.as_deref().is_some_and(|s| !valid_id(s))
                || req.project_id.as_deref().is_some_and(|s| !valid_id(s))
            {
                return Err(());
            }
            // Optional objects are queried separately to avoid passing sentinel IDs to Linear.
            let mut query = String::from("query { viewer { id name } organization { id name }");
            if req.team_id.is_some() {
                query.push_str(" team(id: \"");
                query.push_str(req.team_id.as_deref().unwrap());
                query.push_str("\") { id name }");
            }
            if req.project_id.is_some() {
                query.push_str(" project(id: \"");
                query.push_str(req.project_id.as_deref().unwrap());
                query.push_str("\") { id name teams { nodes { id } pageInfo { hasNextPage } } }");
            }
            query.push_str(" }");
            let v: Value = client
                .post("https://api.linear.app/graphql")
                .header("Authorization", &req.secret)
                .json(&json!({"query":query}))
                .send()
                .await
                .map_err(|_| ())?
                .error_for_status()
                .map_err(|_| ())?
                .json()
                .await
                .map_err(|_| ())?;
            if v.get("errors").is_some() {
                return Err(());
            }
            let d = &v["data"];
            let org = d["organization"]["id"].as_str().ok_or(())?;
            let viewer = d["viewer"]["id"].as_str().ok_or(())?;
            if req
                .team_id
                .as_deref()
                .is_some_and(|id| d["team"]["id"].as_str() != Some(id))
                || req
                    .project_id
                    .as_deref()
                    .is_some_and(|id| d["project"]["id"].as_str() != Some(id))
            {
                return Err(());
            }
            if let (Some(team), Some(_)) = (req.team_id.as_deref(), req.project_id.as_deref()) {
                let teams = d["project"]["teams"]["nodes"].as_array().ok_or(())?;
                if d["project"]["teams"]["pageInfo"]["hasNextPage"].as_bool() != Some(false)
                    || !teams.iter().any(|v| v["id"].as_str() == Some(team))
                {
                    return Err(());
                }
            }
            Ok(
                json!({"organizationId":org,"organizationName":d["organization"]["name"],"accountId":viewer,"team":d["team"],"project":d["project"]}),
            )
        }
        _ => Err(()),
    }
}
pub fn connections_manage_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    key: WebhookSecretKey,
) -> Router {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("provider client");
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/connections",
            get(list::<S, A>).post(create::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{id}",
            delete(revoke::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{id}/verify",
            axum::routing::post(check::<S, A>),
        )
        .with_state(Arc::new(App {
            bridge,
            origins,
            key,
            client,
        }))
}
async fn create<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        != Some("application/json")
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(body, 16384).await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let req: Request = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let identity = match verify(&s.client, &req).await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_GATEWAY, "providerVerificationFailed"),
    };
    let key = s.key.clone();
    let res = tokio::task::spawn_blocking(move || {
        ConnectionsStore::open(&rt, &key)?.insert(&req.provider, &identity, &req.secret, now_ms())
    })
    .await;
    match res {
        Ok(Ok(v)) => response(
            StatusCode::CREATED,
            json!({"connection":v,"verification":"verifiedAtCreation","sourceBinding":"unknown"}),
        ),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn list<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = s.key.clone();
    match tokio::task::spawn_blocking(move || ConnectionsStore::open(&rt, &key)?.list()).await {
        Ok(Ok(v)) => response(
            StatusCode::OK,
            json!({"connections":v,"verification":"verifiedAtCreation","sourceBinding":"unknown"}),
        ),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn revoke<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = s.key.clone();
    match tokio::task::spawn_blocking(move || {
        ConnectionsStore::open(&rt, &key)?.revoke(&id, now_ms())
    })
    .await
    {
        Ok(Ok(true)) => (
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response(),
        Ok(Ok(false)) => err(StatusCode::NOT_FOUND, "notFound"),
        _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

// A point-in-time read from the provider, never a delivery or run status.
async fn check<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if is_agent_bearer(&h) || !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (_, rt) = match member(&s, &h, &tenant, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let key = s.key.clone();
    let lookup_id = id.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let store = ConnectionsStore::open(&rt, &key)?;
        let info = store
            .list()?
            .into_iter()
            .find(|x| x.id == lookup_id && !x.revoked)
            .ok_or(())?;
        let (provider, secret) = store.load(&lookup_id)?;
        Ok::<_, ()>((info, provider, secret))
    })
    .await;
    let (info, provider, secret) = match loaded {
        Ok(Ok(v)) => v,
        _ => return err(StatusCode::NOT_FOUND, "notFound"),
    };
    let req = Request {
        provider: provider.clone(),
        secret: secret.to_string(),
        repository: info.identity["repository"].as_str().map(str::to_owned),
        team_id: info.identity["team"]["id"].as_str().map(str::to_owned),
        project_id: info.identity["project"]["id"].as_str().map(str::to_owned),
    };
    let current = match verify(&s.client, &req).await {
        Ok(v) => v,
        Err(_) => {
            return response(
                StatusCode::OK,
                json!({"verification":"unavailableOrDenied","sourceBinding":"unknown"}),
            );
        }
    };
    let same = if provider == "github" {
        current["accountId"] == info.identity["accountId"]
            && current["repositoryId"] == info.identity["repositoryId"]
    } else {
        current["accountId"] == info.identity["accountId"]
            && current["organizationId"] == info.identity["organizationId"]
    };
    response(
        StatusCode::OK,
        json!({"verification":if same {"verified"} else {"identityChanged"},"sourceBinding":"unknown"}),
    )
}
