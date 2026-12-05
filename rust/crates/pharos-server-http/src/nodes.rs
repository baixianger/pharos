//! Authenticated Node enrollment; credentials grant status only, never execution.
use crate::connection_hub::MemoryConnectionHub;
use crate::node_stream::NodeStreamHub;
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
    routing::{delete, get, post},
};
use pharos_api::CONTRACTS_VERSION;
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantId,
    nodes::{NodeBinding, NodeError, NodeStore, same_owner_peers},
    tenant_access::{AccessError, MembershipAuthority, TenantAccess},
};

/// Authorize the exact membership instance under which a device enrolled.
/// Call on every request made with a Node credential.
pub async fn verify_node_membership<A: MembershipAuthority>(
    tenants: &TenantAccess<A>,
    binding: &NodeBinding,
) -> Result<(), AccessError> {
    let tenant = TenantId::parse(&binding.tenant).map_err(|_| AccessError::Denied)?;
    let current = tenants.membership_id(&binding.principal, &tenant).await?;
    if current != binding.membership_id {
        return Err(AccessError::Denied);
    }
    Ok(())
}
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashSet, sync::Arc};

struct NodeState<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origin: String,
    origins: HashSet<String>,
    connections: Option<Arc<MemoryConnectionHub>>,
    streams: Option<NodeStreamHub>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    proof: EnrollmentProof,
    signature: String,
}
#[derive(Clone, Copy)]
enum E {
    Unauthorized,
    Invalid,
    Forbidden,
    Conflict,
    Unavailable,
}
fn error(e: E) -> Response {
    let (status, code, message) = match e {
        E::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Authentication required",
        ),
        E::Invalid => (StatusCode::BAD_REQUEST, "invalidRequest", "Invalid request"),
        E::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "Access denied"),
        E::Conflict => (StatusCode::CONFLICT, "conflict", "Enrollment conflict"),
        E::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Identity or Node service unavailable",
        ),
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":message},"contractsVersion":CONTRACTS_VERSION})),
    )
        .into_response()
}
fn success(status: StatusCode, value: serde_json::Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn node_error(e: NodeError) -> E {
    match e {
        NodeError::Invalid => E::Invalid,
        NodeError::Denied => E::Forbidden,
        NodeError::Conflict => E::Conflict,
        NodeError::Unavailable => E::Unavailable,
    }
}
fn origin_allowed(h: &HeaderMap, origins: &HashSet<String>) -> bool {
    crate::human_client::origin(h, origins)
}
async fn body<T: serde::de::DeserializeOwned>(headers: &HeaderMap, body: Body) -> Result<T, E> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return Err(E::Invalid);
    }
    let bytes = to_bytes(body, 16384).await.map_err(|_| E::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| E::Invalid)
}
async fn user<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    state: &NodeState<S, A>,
    headers: &HeaderMap,
    tenant: &str,
) -> Result<String, E> {
    let principal = state
        .bridge
        .sessions
        .authenticate(headers)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => E::Unauthorized,
            ReadError::Invalid => E::Invalid,
            ReadError::Denied => E::Forbidden,
            ReadError::Unavailable => E::Unavailable,
        })?;
    let id = TenantId::parse(tenant).map_err(|_| E::Forbidden)?;
    state
        .bridge
        .tenants
        .resolve(&principal.id, &id)
        .await
        .map_err(|e| match e {
            AccessError::Denied => E::Forbidden,
            AccessError::Unavailable => E::Unavailable,
        })?;
    Ok(principal.id)
}
pub fn nodes_router<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origin: String,
    origins: HashSet<String>,
) -> Router
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    nodes_router_inner(bridge, nodes, origin, origins, None, None)
}

pub fn nodes_router_with_connections<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origin: String,
    origins: HashSet<String>,
    connections: Arc<MemoryConnectionHub>,
    streams: NodeStreamHub,
) -> Router
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    nodes_router_inner(
        bridge,
        nodes,
        origin,
        origins,
        Some(connections),
        Some(streams),
    )
}

fn nodes_router_inner<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    origin: String,
    origins: HashSet<String>,
    connections: Option<Arc<MemoryConnectionHub>>,
    streams: Option<NodeStreamHub>,
) -> Router
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    let state = Arc::new(NodeState {
        bridge,
        nodes,
        origin,
        origins,
        connections,
        streams,
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/nodes/challenges",
            post(challenge::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/enrollments",
            post(enroll::<S, A>),
        )
        .route("/api/v1/tenants/{tenant}/nodes/me", get(status::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/me/peers", get(peers::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/me/peers/{peer_node_id}", get(peer::<S, A>))
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}",
            delete(revoke::<S, A>),
        )
        .with_state(state)
}
async fn challenge<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<NodeState<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    body_: Body,
) -> Response {
    let p = match user(&s, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &s.origins) {
        return error(E::Forbidden);
    }
    let value: serde_json::Value = match body(&headers, body_).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    if value != json!({}) {
        return error(E::Invalid);
    }
    match s.nodes.challenge(&tenant, &p, &s.origin) {
        Ok(c) => success(
            StatusCode::OK,
            json!({"challengeId":c.id,"nonce":c.nonce,"expiresAt":c.expires_at}),
        ),
        Err(e) => error(node_error(e)),
    }
}
async fn enroll<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<NodeState<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    body_: Body,
) -> Response {
    let p = match user(&s, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &s.origins) {
        return error(E::Forbidden);
    }
    let input: Enrollment = match body(&headers, body_).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    let tenant_id = match TenantId::parse(&tenant) {
        Ok(id) => id,
        Err(_) => return error(E::Forbidden),
    };
    let membership = match s.bridge.tenants.membership_id(&p, &tenant_id).await {
        Ok(id) => id,
        Err(AccessError::Denied) => return error(E::Forbidden),
        Err(AccessError::Unavailable) => return error(E::Unavailable),
    };
    match s.nodes.enroll(
        &tenant,
        &p,
        &s.origin,
        &input.proof,
        &input.signature,
        &membership,
    ) {
        Ok((binding, credential)) => success(
            StatusCode::OK,
            json!({"nodeId":binding.node_id,"credential":credential}),
        ),
        Err(e) => error(node_error(e)),
    }
}
async fn status<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<NodeState<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
) -> Response {
    if headers.contains_key(header::COOKIE) {
        return error(E::Unauthorized);
    }
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let token = match (all.next(), all.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")),
        _ => None,
    };
    let token = match token {
        Some(v) => v,
        None => return error(E::Unauthorized),
    };
    let binding = match s.nodes.credential(token) {
        Ok(v) => v,
        Err(NodeError::Unavailable) => return error(E::Unavailable),
        Err(_) => return error(E::Unauthorized),
    };
    if binding.tenant != tenant {
        return error(E::Forbidden);
    }
    match verify_node_membership(&s.bridge.tenants, &binding).await {
        Ok(()) => success(
            StatusCode::OK,
            json!({"nodeId":binding.node_id,"localNodeId":binding.local_node_id,"status":"active"}),
        ),
        Err(AccessError::Denied) => error(E::Forbidden),
        Err(AccessError::Unavailable) => error(E::Unavailable),
    }
}
async fn peers<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<NodeState<S, A>>>, Path(tenant): Path<String>, headers: HeaderMap) -> Response {
    if headers.contains_key(header::COOKIE) { return error(E::Unauthorized); }
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = match (values.next(), values.next()) { (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")), _ => None };
    let Some(token) = token else { return error(E::Unauthorized) };
    let requester = match s.nodes.credential(token) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Unauthorized) };
    if requester.tenant != tenant { return error(E::Forbidden); }
    if let Err(e) = verify_node_membership(&s.bridge.tenants, &requester).await { return error(match e { AccessError::Denied => E::Forbidden, AccessError::Unavailable => E::Unavailable }); }
    let (current, bindings) = match s.nodes.credential_snapshot(token) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Unauthorized) };
    if current.tenant != requester.tenant || current.principal != requester.principal || current.node_id != requester.node_id || current.local_node_id != requester.local_node_id || current.membership_id != requester.membership_id { return error(E::Forbidden); }
    let peers = match same_owner_peers(&requester, &bindings) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Forbidden) };
    success(StatusCode::OK, json!({"nodeId":requester.node_id,"localNodeId":requester.local_node_id,"ownerPrincipalId":requester.principal,"serverOrigin":s.origin,"peers":peers.iter().map(|p|json!({"peerNodeId":p.node_id,"peerLocalNodeId":p.local_node_id})).collect::<Vec<_>>() }))
}
async fn peer<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<NodeState<S, A>>>, Path((tenant, peer)): Path<(String, String)>, headers: HeaderMap,
) -> Response {
    if headers.contains_key(header::COOKIE) { return error(E::Unauthorized); }
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = match (values.next(), values.next()) { (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")), _ => None };
    let Some(token) = token else { return error(E::Unauthorized) };
    let requester = match s.nodes.credential(token) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Unauthorized) };
    if requester.tenant != tenant { return error(E::Forbidden); }
    if let Err(e) = verify_node_membership(&s.bridge.tenants, &requester).await { return error(match e { AccessError::Denied => E::Forbidden, AccessError::Unavailable => E::Unavailable }); }
    let (current, bindings) = match s.nodes.credential_snapshot(token) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Unauthorized) };
    if current.tenant != requester.tenant || current.principal != requester.principal || current.node_id != requester.node_id || current.local_node_id != requester.local_node_id || current.membership_id != requester.membership_id { return error(E::Forbidden); }
    let peers = match same_owner_peers(&requester, &bindings) { Ok(v) => v, Err(NodeError::Unavailable) => return error(E::Unavailable), Err(_) => return error(E::Forbidden) };
    let target = match peers.into_iter().find(|p| p.node_id == peer) { Some(v) => v, None => return error(E::Forbidden) };
    if let Err(e) = verify_node_membership(&s.bridge.tenants, &target).await { return error(match e { AccessError::Denied => E::Forbidden, AccessError::Unavailable => E::Unavailable }); }
    success(StatusCode::OK, json!({"nodeId":requester.node_id,"localNodeId":requester.local_node_id,"ownerPrincipalId":requester.principal,"serverOrigin":s.origin,"peerNodeId":target.node_id,"peerLocalNodeId":target.local_node_id}))
}
async fn revoke<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<NodeState<S, A>>>,
    Path((tenant, node)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let p = match user(&s, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &s.origins) {
        return error(E::Forbidden);
    }
    match s.nodes.revoke(&tenant, &p, &node) {
        Ok(()) => {
            if let (Some(connections), Some(streams)) = (&s.connections, &s.streams) {
                connections.revoke_with(&tenant, &node, || streams.mark_offline(&tenant, &node));
            }
            success(StatusCode::OK, json!({"revoked":true}))
        }
        Err(e) => error(node_error(e)),
    }
}
