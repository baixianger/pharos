//! Owner/admin provider connections on the PG host. Create is refused until
//! GitHub/Linear token verification is ported; list and revoke are live.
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
    client: reqwest::Client,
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
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateBody {
    provider: String,
    secret: String,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    team_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
}
fn valid_provider_id(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 256
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}
async fn verify(client: &reqwest::Client, req: &CreateBody) -> Result<Value, ()> {
    if req.secret.is_empty() || req.secret.len() > 4096 || req.secret.chars().any(char::is_control) {
        return Err(());
    }
    match req.provider.as_str() {
        "github" => {
            let repo = req.repository.as_deref().ok_or(())?;
            let (owner, name) = repo.split_once('/').ok_or(())?;
            if !valid_provider_id(owner)
                || !valid_provider_id(name)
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
            Ok(json!({"accountId":user_id,"accountLogin":user["login"].as_str().ok_or(())?,"repositoryId":repo_id,"repository":full}))
        }
        "linear" => {
            if req.repository.is_some()
                || req.team_id.as_deref().is_some_and(|s| !valid_provider_id(s))
                || req.project_id.as_deref().is_some_and(|s| !valid_provider_id(s))
            {
                return Err(());
            }
            let mut query = String::from("query { viewer { id name } organization { id name }");
            if let Some(team) = req.team_id.as_deref() {
                query.push_str(" team(id: \"");
                query.push_str(team);
                query.push_str("\") { id name }");
            }
            if let Some(project) = req.project_id.as_deref() {
                query.push_str(" project(id: \"");
                query.push_str(project);
                query.push_str("\") { id name teams { nodes { id } pageInfo { hasNextPage } } }");
            }
            query.push_str(" }");
            let value: Value = client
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
            let viewer = &value["data"]["viewer"];
            let organization = &value["data"]["organization"];
            let viewer_id = viewer["id"].as_str().filter(|s| !s.is_empty()).ok_or(())?;
            let organization_id = organization["id"].as_str().filter(|s| !s.is_empty()).ok_or(())?;
            Ok(json!({"accountId":viewer_id,"accountName":viewer["name"],"organizationId":organization_id,"organizationName":organization["name"],"teamId":req.team_id,"projectId":req.project_id}))
        }
        _ => Err(()),
    }
}
async fn create(State(s): State<Arc<App>>, Path(tenant): Path<String>, h: HeaderMap, b: Body) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let bytes = match to_bytes(b, 16_384).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let body: CreateBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let (_, tenant_id) = match scope(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let identity = match verify(&s.client, &body).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_GATEWAY, "providerVerificationFailed"),
    };
    let store = match open(&s, &tenant_id).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match store.insert(&body.provider, &identity, &body.secret, now_ms()).await {
        Ok(c) => response(StatusCode::CREATED, json!({"connection":{"id":c.id,"provider":c.provider,"identity":c.identity,"createdAt":c.created_at_ms,"revoked":false},"verification":"verifiedAtCreation","sourceBinding":"unknown"})),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
pub async fn postgres_connections_router(
    authority: PgSessionAuthority,
    key: WebhookSecretKey,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "provider client unavailable")?;
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/connections",
            get(list).post(create),
        )
        .route(
            "/api/v1/tenants/{tenant}/connections/{id}",
            axum::routing::delete(revoke),
        )
        .with_state(Arc::new(App { authority, ledger, key, origins, client })))
}
