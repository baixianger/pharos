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
    CommandAction, NODE_STREAM_PROTOCOL_VERSION, NodeOperationKind, NodeStreamClientFrame,
    NodeStreamServerFrame,
};
use pharos_server::{
    TenantId,
    business::worker_api::PgWorkerSession,
    identity::PgSessionAuthority,
    nodes::{NodeCredentialError, PgNodeAuthority},
};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}}, time::Duration};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Online node connections for this Host process. Dispatch will look up its
/// target here; the owner read API only exposes node ids.
/// Sender-backed hub: dispatch and keepalive frames go through the same
/// per-connection channel, so delivery is exercised by tests without exposing
/// an arbitrary frame injection API.
pub struct PgNodeStreamHub {
    online: Mutex<HashMap<(String, String), Vec<(u64, UnboundedSender<Message>)>>>,
    next: AtomicU64,
}
impl Default for PgNodeStreamHub {
    fn default() -> Self {
        Self { online: Mutex::new(HashMap::new()), next: AtomicU64::new(1) }
    }
}
impl PgNodeStreamHub {
    pub fn new() -> Self {
        Self::default()
    }
    fn register(&self, tenant: &str, node: &str) -> (u64, UnboundedReceiver<Message>) {
        let (tx, rx) = unbounded_channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.online
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((tenant.to_owned(), node.to_owned()))
            .or_default()
            .push((id, tx));
        (id, rx)
    }
    fn remove(&self, tenant: &str, node: &str, id: u64) {
        let mut online = self.online.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entries) = online.get_mut(&(tenant.to_owned(), node.to_owned())) {
            entries.retain(|(entry, _)| *entry != id);
            if entries.is_empty() {
                online.remove(&(tenant.to_owned(), node.to_owned()));
            }
        }
    }
    fn send(&self, tenant: &str, node: &str, frame: Message) -> usize {
        let mut online = self.online.lock().unwrap_or_else(|e| e.into_inner());
        let mut sent = 0;
        if let Some(entries) = online.get_mut(&(tenant.to_owned(), node.to_owned())) {
            entries.retain(|(_, tx)| tx.send(frame.clone()).is_ok());
            sent = entries.len();
        }
        sent
    }
    fn list(&self, tenant: &str) -> Vec<String> {
        let online = self.online.lock().unwrap_or_else(|e| e.into_inner());
        let mut nodes: Vec<String> = online
            .keys()
            .filter(|(t, _)| t == tenant)
            .map(|(_, node)| node.clone())
            .collect();
        nodes.sort();
        nodes
    }
}
struct Data {
    authority: PgSessionAuthority,
    nodes: PgNodeAuthority,
    ledger: pharos_server::business::BusinessLedger,
    hub: Arc<PgNodeStreamHub>,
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
    hub: Arc<PgNodeStreamHub>,
    origin: String,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    if !origins.contains(&origin) {
        return Err("stream origin is not allowed");
    }
    let nodes = PgNodeAuthority::open(&authority.checked_store())
        .await
        .map_err(|_| "node store unavailable")?;
    let ledger = pharos_server::business::BusinessLedger::open_postgres(&authority.checked_store())
        .await
        .map_err(|_| "business unavailable")?;
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/nodes/me/stream", get(connect))
        .route("/api/v1/tenants/{tenant}/nodes/online", get(online))
        .route("/api/v1/tenants/{tenant}/nodes/{node}/stream/ping", axum::routing::post(stream_ping))
        .with_state(Arc::new(Data { authority, nodes, ledger, hub, origin, origins })))
}
async fn stream_ping(
    State(s): State<Arc<Data>>,
    Path((raw, node)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !crate::human_client::human_headers(&h) {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if node.is_empty() || node.len() > 512 || node.chars().any(char::is_control) {
        return error(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let proof = match s.authority.authenticate(&h).await {
        Ok(Some(v)) => v,
        Ok(None) => return error(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(StatusCode::BAD_REQUEST) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let tenant = match TenantId::parse(&raw) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::FORBIDDEN, "forbidden"),
    };
    if s.ledger.bind_postgres(&tenant, proof).await.is_err() {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let sent = match server_frame(&NodeStreamServerFrame::Ping { ts }) {
        Some(frame) => s.hub.send(tenant.as_str(), &node, frame),
        None => 0,
    };
    (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], Json(json!({"sent":sent}))).into_response()
}
async fn online(
    State(s): State<Arc<Data>>,
    Path(raw): Path<String>,
    h: HeaderMap,
) -> Response {
    if !crate::human_client::human_headers(&h) {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let proof = match s.authority.authenticate(&h).await {
        Ok(Some(v)) => v,
        Ok(None) => return error(StatusCode::UNAUTHORIZED, "unauthorized"),
        Err(StatusCode::BAD_REQUEST) => return error(StatusCode::BAD_REQUEST, "invalidRequest"),
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let tenant = match TenantId::parse(&raw) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::FORBIDDEN, "forbidden"),
    };
    if s.ledger.bind_postgres(&tenant, proof).await.is_err() {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], Json(json!({"nodes":s.hub.list(tenant.as_str())}))).into_response()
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
    let tenant_id = tenant.as_str().to_owned();
    let worker = match PgWorkerSession::open(&s.authority.checked_store(), &tenant, &token).await {
        Ok(v) => v,
        Err(pharos_server::business::HumanBusinessError::Denied) => {
            return error(StatusCode::UNAUTHORIZED, "unauthorized")
        }
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let (connection, outgoing) = s.hub.register(&tenant_id, &node_id);
    let hub = s.hub.clone();
    ws.on_upgrade(move |socket| session(socket, node_id, tenant_id, connection, hub, outgoing, worker))
}
fn server_frame(frame: &NodeStreamServerFrame) -> Option<Message> {
    serde_json::to_string(frame).ok().map(|text| Message::Text(text.into()))
}
async fn session(
    mut socket: WebSocket,
    expected_node: String,
    tenant: String,
    connection: u64,
    hub: Arc<PgNodeStreamHub>,
    mut outgoing: UnboundedReceiver<Message>,
    worker: PgWorkerSession,
) {
    // The Node client expects Welcome before it sends Hello.
    let welcome = NodeStreamServerFrame::Welcome { heartbeat_interval_ms: 30_000 };
    if let Some(frame) = server_frame(&welcome) {
        if socket.send(frame).await.is_err() {
            hub.remove(&tenant, &expected_node, connection);
            return;
        }
    }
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
        hub.remove(&tenant, &expected_node, connection);
        return;
    }
    eprintln!("pg node stream connected: {expected_node}");
    // One outstanding command per connection keeps the next queued attempt
    // waiting until the current one is terminal or its lease expired.
    let mut pending: Option<(String, i64)> = None;
    pending = dispatch_next(&worker, &mut socket).await;
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.tick().await;
    // A connected node must learn about work queued after connect; without
    // this poll an owner dispatch would wait for a reconnect.
    let mut refresh = tokio::time::interval(Duration::from_secs(2));
    refresh.tick().await;
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str::<NodeStreamClientFrame>(&text) {
                        Ok(NodeStreamClientFrame::CommandRequest { request_id, operation_id, action, body }) => {
                            let mut settle = false;
                            let result = if action == CommandAction::Receipt {
                                receipt_result(&worker, &operation_id, &body).await
                            } else {
                                None
                            };
                            if let Some((value, terminal)) = result {
                                settle = terminal;
                                if let Some(frame) = server_frame(&NodeStreamServerFrame::CommandResult {
                                    request_id,
                                    result: Some(value),
                                }) {
                                    if socket.send(frame).await.is_err() { break; }
                                }
                            }
                            if settle {
                                pending = None;
                                pending = dispatch_next(&worker, &mut socket).await;
                            }
                        }
                        // Journalled CLI workers report receipts as OperationReceipt
                        // with {requestId, commandReceipt}; answer on the same request.
                        Ok(NodeStreamClientFrame::OperationReceipt { operation_id, ok, result, error_code, error_message }) => {
                            let payload = result.unwrap_or(serde_json::Value::Null);
                            let request_id = payload.get("requestId").and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
                            let receipt = payload.get("commandReceipt").cloned().unwrap_or(serde_json::Value::Null);
                            let outcome = if ok {
                                receipt_result(&worker, &operation_id, &receipt).await
                            } else {
                                None
                            };
                            let (value, terminal) = match outcome {
                                Some(v) => v,
                                None => (json!({"ok":false,"error":error_code.map(|c|format!("{c:?}")).unwrap_or_default(),"message":error_message}), false),
                            };
                            if !request_id.is_empty() {
                                if let Some(frame) = server_frame(&NodeStreamServerFrame::CommandResult { request_id, result: Some(value) }) {
                                    if socket.send(frame).await.is_err() { break; }
                                }
                            }
                            if terminal {
                                pending = None;
                                pending = dispatch_next(&worker, &mut socket).await;
                            }
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    if socket.send(Message::Pong(payload)).await.is_err() { break; }
                }
                Some(Ok(Message::Close(_))) | None => break,
                Some(Err(_)) => break,
                _ => {}
            },
            _ = refresh.tick() => {
                let due = match pending.as_ref() {
                    None => true,
                    Some((_, expires_at_ms)) => now_ms() >= *expires_at_ms,
                };
                if due {
                    pending = None;
                    pending = dispatch_next(&worker, &mut socket).await;
                }
            }
            outgoing = outgoing.recv() => match outgoing {
                Some(frame) => { if socket.send(frame).await.is_err() { break; } }
                None => break,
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
    hub.remove(&tenant, &expected_node, connection);
}

fn receipt_values(body: &Value) -> Option<(i64, String, Option<String>)> {
    let epoch = body.get("leaseEpoch")?.as_i64()?;
    let kind = body.get("kind")?.as_str()?.to_owned();
    let result = match body.get("result") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return None,
    };
    Some((epoch, kind, result))
}
async fn receipt_result(
    worker: &PgWorkerSession,
    operation: &str,
    body: &Value,
) -> Option<(Value, bool)> {
    let (epoch, kind, result) = receipt_values(body)?;
    match worker.receipt(operation, epoch, &kind, result.as_deref()).await {
        Ok(expiry) => {
            let terminal = matches!(kind.as_str(), "completed" | "failed" | "uncertain");
            Some((json!({"ok":true,"leaseExpiresAt":expiry}), terminal))
        }
        Err(_) => Some((json!({"ok":false}), false)),
    }
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
async fn dispatch_next(worker: &PgWorkerSession, socket: &mut WebSocket) -> Option<(String, i64)> {
    let Ok(Some(command)) = worker.claim().await else {
        return None;
    };
    let frame = NodeStreamServerFrame::Dispatch {
        operation_id: command.operation_id.clone(),
        idempotency_key: command.operation_id.clone(),
        kind: NodeOperationKind::SessionSend,
        payload: command.wire(),
    };
    let sent = match server_frame(&frame) {
        Some(message) => socket.send(message).await.is_ok(),
        None => false,
    };
    if sent {
        Some((command.operation_id.clone(), command.lease_expires_at_ms))
    } else {
        None
    }
}
