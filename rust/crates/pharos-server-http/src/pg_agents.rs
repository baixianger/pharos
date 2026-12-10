//! PostgreSQL Agent registration surface; human session only, no SQLite fallback.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use pharos_server::{
    TenantId,
    business::{
        BusinessError, PgAgentView, pg_agent_channel_membership, pg_agent_list,
        pg_agent_register, pg_agent_revoke,
    },
    identity::{PgAuthenticatedSession, PgIdentityStore, PgSessionAuthority},
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct App {
    authority: PgSessionAuthority,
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
        BusinessError::NotFound => error(StatusCode::NOT_FOUND, "notFound"),
        BusinessError::Conflict => error(StatusCode::CONFLICT, "conflict"),
        BusinessError::UnknownCommit => error(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    crate::human_client::origin(h, allowed)
}
/// Rejects mixed credentials and machine tokens before session verification.
fn human_header_check(h: &HeaderMap) -> Result<(), Response> {
    let mut vals = h.get_all(header::AUTHORIZATION).iter();
    let first = vals.next();
    if vals.next().is_some() || (first.is_some() && h.contains_key(header::COOKIE)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    if let Some(value) = first {
        let text = value
            .to_str()
            .map_err(|_| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
        let token = text
            .strip_prefix("Bearer ")
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalidRequest"))?;
        if token.is_empty()
            || token
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(error(StatusCode::BAD_REQUEST, "invalidRequest"));
        }
        if token.starts_with("phn1_") || token.starts_with("pha1_") {
            return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
        }
    }
    Ok(())
}
async fn proof(
    s: &App,
    h: &HeaderMap,
    tenant: &str,
) -> Result<(TenantId, PgAuthenticatedSession), Response> {
    human_header_check(h)?;
    let proof = s
        .authority
        .authenticate(h)
        .await
        .map_err(|status| {
            if status == StatusCode::BAD_REQUEST {
                error(status, "invalidRequest")
            } else {
                error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
        })?
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let id = TenantId::parse(tenant).map_err(|_| error(StatusCode::FORBIDDEN, "forbidden"))?;
    Ok((id, proof))
}
fn agent_json(a: &PgAgentView) -> Value {
    json!({
        "id":a.id,
        "name":a.name,
        "ownerPrincipalId":a.owner_principal_id,
        "providerType":a.provider,
        "sessionRef":a.session_ref,
        "expiresAt":a.expires_at,
        "revoked":a.revoked,
        "capabilities":a.capabilities
    })
}
pub async fn postgres_agents_router(
    authority: PgSessionAuthority,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    Ok(Router::new()
        .route(
            "/api/v1/tenants/{tenant}/agents",
            get(list).post(create),
        )
        .route(
            "/api/v1/tenants/{tenant}/agents/{id}/revoke",
            post(revoke),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/agents/{agent}",
            axum::routing::put(add_to_channel).delete(remove_from_channel),
        )
        .with_state(Arc::new(App { authority, origins })))
}
async fn list(
    State(s): State<Arc<App>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let (id, proof) = match proof(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match pg_agent_list(&s.authority.checked_store(), &id, &proof).await {
        Ok(rows) => response(
            StatusCode::OK,
            json!({"agents":rows.iter().map(agent_json).collect::<Vec<_>>()}),
        ),
        Err(e) => failure(e),
    }
}
async fn create(
    State(s): State<Arc<App>>,
    Path(tenant): Path<String>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let mut types = h.get_all(header::CONTENT_TYPE).iter();
    if !matches!((types.next(),types.next()), (Some(v),None) if v.to_str().ok().and_then(|s|s.split(';').next()).map(str::trim) == Some("application/json"))
    {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupportedMediaType");
    }
    let (id, proof) = match proof(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let raw = match to_bytes(body, 16384).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "payloadTooLarge"),
    };
    let v: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let Some(obj) = v.as_object() else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    if obj.keys().any(|k| {
        !["name","providerType","sessionRef","expiresAt","capabilities"].contains(&k.as_str())
    }) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let (Some(name), Some(expires), Some(caps)) = (
        v["name"].as_str(),
        v["expiresAt"].as_i64(),
        v["capabilities"].as_array(),
    ) else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    let Some(caps) = caps.iter().map(|x| x.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>()
    else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    let optional = |key: &str| -> Option<Option<&str>> {
        match v.get(key) {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(s)) => Some(Some(s)),
            _ => None,
        }
    };
    let (Some(provider), Some(session)) = (optional("providerType"), optional("sessionRef"))
    else {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    };
    match pg_agent_register(
        &s.authority.checked_store(),
        &id,
        &proof,
        name,
        provider,
        session,
        expires,
        &caps,
    )
    .await
    {
        Ok((agent, token)) => response(
            StatusCode::CREATED,
            json!({"agent":agent_json(&agent),"token":token.as_str()}),
        ),
        Err(e) => failure(e),
    }
}
async fn revoke(
    State(s): State<Arc<App>>,
    Path((tenant, agent)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (id, proof) = match proof(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match pg_agent_revoke(&s.authority.checked_store(), &id, &proof, &agent).await {
        Ok(()) => response(StatusCode::OK, json!({"revoked":true})),
        Err(BusinessError::Denied | BusinessError::NotFound) => {
            error(StatusCode::NOT_FOUND, "notFound")
        }
        Err(e) => failure(e),
    }
}

/// Owner-session enrollment of one registered agent; role is fixed to member.
async fn add_to_channel(
    State(s): State<Arc<App>>,
    Path((tenant, channel, agent)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let raw = match to_bytes(body, 4096).await {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let v: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    match v.get("role").and_then(Value::as_str) {
        Some("member") => {}
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    }
    let (id, proof) = match proof(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match pg_agent_channel_membership(&s.authority.checked_store(), &id, &proof, &channel, &agent, true)
        .await
    {
        Ok(()) => response(StatusCode::OK, json!({"active":true})),
        Err(e) => failure(e),
    }
}
async fn remove_from_channel(
    State(s): State<Arc<App>>,
    Path((tenant, channel, agent)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let (id, proof) = match proof(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match pg_agent_channel_membership(&s.authority.checked_store(), &id, &proof, &channel, &agent, false)
        .await
    {
        Ok(()) => response(StatusCode::OK, json!({"active":false})),
        Err(e) => failure(e),
    }
}
