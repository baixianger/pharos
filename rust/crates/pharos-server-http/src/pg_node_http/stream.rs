//! PostgreSQL Node stream, first slice: authenticated hello, welcome and
//! heartbeat. No commands are dispatched yet; the credential, tenant and origin
//! are rechecked before the upgrade.
use axum::{
    extract::{Path, State, ws::{Message, WebSocket, WebSocketUpgrade}},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pharos_protocol::node_stream::{
    NODE_STREAM_PROTOCOL_VERSION, NodeStreamClientFrame, NodeStreamServerFrame,
};
use pharos_server::{TenantId, identity::PgSessionAuthority, nodes::{NodeCredentialError, PgNodeAuthority}};
use serde_json::json;
use std::{collections::HashSet, sync::Arc, time::Duration};

struct Data {
    nodes: PgNodeAuthority,
    origin: String,
    origins: HashSet<String>,
}
fn error(status: StatusCode, code: &'static str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":code}}))).into_response()
}
fn bearer(h: &HeaderMap) -> Option<&str> {
    let mut values = h.get_all(header::AUTHORIZATION).iter();
    match (values.next(), values.next()) {
        (Some(v), None) => v.to_str().ok().and_then(|s| s.strip_prefix("Bearer ")),
        _ => None,
    }
}
fn exact_origin(h: &HeaderMap, origin: &str, origins: &HashSet<String>) -> bool {
    let mut values = h.get_all(header::ORIGIN).iter();
    match (values.next(), values.next()) {
        (Some(v), None) => v
            .to_str()
            .ok()
            .filter(|s| s.is_ascii() && *s != "null")
            .is_some_and(|s| s == origin && origins.contains(s)),
        _ => false,
    }
}
pub async fn pg_node_stream_router(
    authority: PgSessionAuthority,
    origin: String,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    if !origins.contains(&origin) {
        return Err("stream origin is not allowed");
    }
    let nodes = PgNodeAuthority::open(&authority.checked_store())
        .await
        .map_err(|_| "node store unavailable")?;
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/nodes/me/stream", get(connect))
        .with_state(Arc::new(Data { nodes, origin, origins })))
}
async fn connect(
    State(s): State<Arc<Data>>,
    Path(raw): Path<String>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !exact_origin(&h, &s.origin, &s.origins) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let token = match bearer(&h) {
        Some(v) if v.len() == 69 && v.starts_with("phn1_") => v.to_owned(),
        _ => return error(StatusCode::UNAUTHORIZED, "unauthorized"),
    };
    let tenant = match TenantId::parse(&raw) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::FORBIDDEN, "forbidden"),
    };
    let checked = match s.nodes.credential_in_tenant(&token, &tenant).await {
        Ok(v) => v,
        Err(NodeCredentialError::InvalidCredential) => return error(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(NodeCredentialError::Denied) => return error(StatusCode::FORBIDDEN, "forbidden"),
        Err(NodeCredentialError::Unavailable) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let node_id = checked.binding().node_id.clone();
    ws.on_upgrade(move |socket| session(socket, node_id))
}
fn server_frame(frame: &NodeStreamServerFrame) -> Option<Message> {
    serde_json::to_string(frame).ok().map(|text| Message::Text(text.into()))
}
async fn session(mut socket: WebSocket, expected_node: String) {
    let hello = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await;
    let accepted = match hello {
        Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<NodeStreamClientFrame>(&text) {
            Ok(NodeStreamClientFrame::Hello { protocol_version, node_id, .. }) => {
                protocol_version == NODE_STREAM_PROTOCOL_VERSION && node_id == expected_node
            }
            _ => false,
        },
        _ => false,
    };
    if !accepted {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    let welcome = NodeStreamServerFrame::Welcome { heartbeat_interval_ms: 30_000 };
    if let Some(frame) = server_frame(&welcome) {
        if socket.send(frame).await.is_err() {
            return;
        }
    }
    eprintln!("pg node stream connected: {expected_node}");
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.tick().await;
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(_))) => {}
                Some(Ok(Message::Ping(payload))) => {
                    if socket.send(Message::Pong(payload)).await.is_err() { break; }
                }
                Some(Ok(Message::Close(_))) | None => break,
                Some(Err(_)) => break,
                _ => {}
            },
            _ = tick.tick() => {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                if let Some(frame) = server_frame(&NodeStreamServerFrame::Ping { ts }) {
                    if socket.send(frame).await.is_err() { break; }
                }
            }
        }
    }
    eprintln!("pg node stream disconnected: {expected_node}");
}
