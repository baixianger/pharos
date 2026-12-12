//! PostgreSQL Channel member listing; human session only, no SQLite fallback.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use pharos_server::{
    TenantId,
    business::{BusinessError, BusinessLedger, BusinessScope},
    collaboration::{ChatActor, ChatActorKind},
    identity::PgSessionAuthority,
};
use serde_json::{json, Value};
use std::sync::Arc;
struct App {
    authority: PgSessionAuthority,
    ledger: BusinessLedger,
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
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn scope(s: &App, h: &HeaderMap, tenant: &str) -> Result<BusinessScope, Response> {
    if !crate::human_client::human_headers(h) {
        return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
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
    s.ledger.bind_postgres(&id, proof).await.map_err(failure)
}
pub async fn postgres_channel_members_router(
    authority: PgSessionAuthority,
) -> Result<Router, &'static str> {
    let ledger = BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(
        Router::new()
            .route(
                "/api/v1/tenants/{tenant}/channels/{channel}/members",
                get(list),
            )
            .route(
                "/api/v1/tenants/{tenant}/channels/{channel}/members/{principal}",
                put(add_member).delete(remove_member),
            )
            .with_state(Arc::new(App { authority, ledger })),
    )
}
async fn add_member(
    State(s): State<Arc<App>>,
    Path((tenant, ch, principal)): Path<(String, String, String)>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let role = match body.get("role").and_then(|v| v.as_str()) {
        Some(v @ ("member" | "reviewer")) => v,
        _ => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    change(s, tenant, ch, principal, h, role, true).await
}
async fn remove_member(
    State(s): State<Arc<App>>,
    Path((tenant, ch, principal)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    change(s, tenant, ch, principal, h, "member", false).await
}
async fn change(
    s: Arc<App>,
    tenant: String,
    ch: String,
    principal: String,
    h: HeaderMap,
    role: &str,
    enabled: bool,
) -> Response {
    if principal.is_empty() || principal.len() > 256 || principal.chars().any(char::is_control) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let scope = match scope(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let membership = match scope.pg_resolve_membership(&principal).await {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let key = format!("member:{principal}:{role}:{}", if enabled { "add" } else { "remove" });
    if key.len() > 256 {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    match scope
        .pg_change_human_member(&ch, &membership, role, enabled, &key)
        .await
    {
        Ok(()) => response(StatusCode::OK, json!({"ok":true})),
        Err(e) => failure(e),
    }
}
async fn list(
    State(s): State<Arc<App>>,
    Path((tenant, ch)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let scope = match scope(&s, &h, &tenant).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match scope.pg_channel_members(&ch).await {
        Err(e) => failure(e),
        Ok(rows) => {
            let members: Vec<Value> = rows
                .into_iter()
                .map(|m| {
                    let agent = m.kind == "agent";
                    let key = ChatActor {
                        kind: if agent { ChatActorKind::Agent } else { ChatActorKind::User },
                        actor_id: m.actor_id.clone(),
                        owner_principal_id: m.principal_id.clone(),
                        membership_instance: m.membership_id,
                        session_ref: None,
                    }
                    .member_key();
                    let mut v = json!({
                        "kind":if agent {"agent"} else {"user"},
                        "actorId":m.actor_id,
                        "memberId":key,
                        "ownerPrincipalId":m.principal_id,
                        "sessionRef":Value::Null,
                        "role":m.role
                    });
                    if let Some(name) = m.display_name.filter(|n| !n.trim().is_empty()) {
                        v["displayName"] = json!(name);
                    }
                    v
                })
                .collect();
            response(StatusCode::OK, json!({"members":members}))
        }
    }
}
