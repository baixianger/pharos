//! Server-authorized, read-only LAN routing. Discovery supplies addresses only.
use crate::{
    hosts::{MachineReadState, read_machine_sessions, read_machine_usage},
    node_lan_authority::LanIdentity,
    state::NodeState,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use iroh::{EndpointId, SecretKey};
use pharos_iroh::{MeshTcpEndpoint, MeshTransportExchange, TcpPeerAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    str::FromStr,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    version: u8,
    id: String,
    origin: String,
    tenant: String,
    caller: String,
    caller_local: String,
    target: String,
    target_local: String,
    owner: String,
    operation: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Operation {
    Sessions {},
    Usage {},
    History { session_id: String },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply {
    version: u8,
    id: String,
    target: String,
    target_local: String,
    owner: String,
}
struct Active {
    endpoint: Arc<MeshTcpEndpoint>,
    discovery: Option<Arc<pharos_mesh::LanDiscovery>>,
    binding: crate::node_directory_mapping::VerifiedEnrollment,
}
pub struct NodeLan {
    identity: LanIdentity,
    active: Mutex<Option<Active>>,
    routes: Mutex<HashMap<String, TcpPeerAddress>>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
    closing: Mutex<Option<JoinHandle<()>>>,
    closed: std::sync::atomic::AtomicBool,
}
fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":"lanUnavailable"}})),
    )
        .into_response()
}
fn invalid() -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":"invalidRequest"}})),
    )
        .into_response()
}
fn ok(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}
fn endpoint(node: &str) -> Result<EndpointId, ()> {
    let key = node.strip_prefix("ed25519:").ok_or(())?;
    if key.len() != 64
        || key
            .bytes()
            .any(|b| !b.is_ascii_hexdigit() || b.is_ascii_uppercase())
    {
        return Err(());
    }
    EndpointId::from_str(key).map_err(|_| ())
}
fn private_ip(host: &str) -> Option<IpAddr> {
    let ip: IpAddr = host.parse().ok()?;
    let permitted = match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    };
    permitted.then_some(ip)
}
fn local(state: &NodeState) -> Result<String, ()> {
    let rows: Vec<_> = state
        .hosts
        .list_hosts()
        .into_iter()
        .filter(|h| h.is_this_host)
        .collect();
    if rows.len() != 1 {
        return Err(());
    }
    Ok(rows[0].host_id.clone())
}
fn matches_proof(p: &crate::node_lan_authority::PeerProof, r: &Request, inbound: bool) -> bool {
    p.owner_principal_id == r.owner
        && if inbound {
            p.node_id == r.target
                && p.local_node_id == r.target_local
                && p.peer_node_id == r.caller
                && p.peer_local_node_id == r.caller_local
        } else {
            p.node_id == r.caller
                && p.local_node_id == r.caller_local
                && p.peer_node_id == r.target
                && p.peer_local_node_id == r.target_local
        }
}
impl NodeLan {
    pub async fn start(state: NodeState, identity: LanIdentity, bind: SocketAddr) -> Arc<Self> {
        let (stop, mut stopped) = watch::channel(false);
        let this = Arc::new(Self {
            identity,
            active: Mutex::new(None),
            routes: Mutex::new(HashMap::new()),
            stop,
            task: Mutex::new(None),
            closing: Mutex::new(None),
            closed: std::sync::atomic::AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&this);
        let task = tokio::spawn(async move {
            loop {
                if *stopped.borrow() {
                    break;
                }
                let Some(lan) = weak.upgrade() else { break };
                lan.refresh(&state, bind).await;
                drop(lan);
                tokio::select! { _=tokio::time::sleep(Duration::from_secs(15))=>{}, _=stopped.changed()=>break }
            }
        });
        *this.task.lock().await = Some(task);
        this
    }
    async fn refresh(&self, state: &NodeState, bind: SocketAddr) {
        let result = async {
            let binding = self.identity.snapshot().map_err(|_| ())?;
            let peers = self.identity.peers(&binding).await.map_err(|_| ())?;
            let ids = peers
                .peers
                .iter()
                .map(|p| endpoint(&p.peer_node_id))
                .collect::<Result<Vec<_>, _>>()?;
            let mut active = self.active.lock().await;
            if let Some(old) = active.as_ref() {
                if self.identity.unchanged(&old.binding) {
                    old.endpoint.replace_allowed_peers(ids).map_err(|_| ())?;
                    return Ok(());
                }
            }
            if let Some(old) = active.take() {
                old.endpoint.close().await;
                if let Some(discovery) = old.discovery {
                    let _ = discovery.shutdown().await;
                }
            }
            let (_, bytes) = binding.signing_snapshot.as_ref().ok_or(())?;
            let raw: [u8; 32] = bytes.as_slice().try_into().map_err(|_| ())?;
            let secret = SecretKey::from_bytes(&raw);
            if format!("ed25519:{}", secret.public()) != binding.node_id {
                return Err(());
            }
            let ep = Arc::new(
                MeshTcpEndpoint::bind_node_read(bind, secret, ids)
                    .await
                    .map_err(|_| ())?,
            );
            let identity = self.identity.clone();
            let node = state.clone();
            ep.set_handler(Arc::new(move |x, peer| {
                let identity = identity.clone();
                let node = node.clone();
                Box::pin(async move {
                    match serve_read(identity, node, x, peer).await {
                        Some((reply, body)) => MeshTransportExchange {
                            header: serde_json::to_vec(&reply).unwrap_or_default(),
                            body: serde_json::to_vec(&body).ok(),
                        },
                        None => MeshTransportExchange {
                            header: b"null".to_vec(),
                            body: None,
                        },
                    }
                })
            }))
            .await;
            let discovery = pharos_mesh::LanDiscovery::new_node_read()
                .ok()
                .map(Arc::new);
            // Loopback-bound instances are intentionally not advertised; this
            // also permits isolated local integration tests.
            let discovery = if !ep.local_addr().ip().is_loopback() {
                if let Some(discovery) = discovery {
                    if discovery
                        .advertise(
                            &binding.local_node_id,
                            &secret_id(&binding.node_id)?,
                            ep.local_addr(),
                        )
                        .is_err()
                    {
                        let _ = discovery.shutdown().await;
                        None
                    } else {
                        Some(discovery)
                    }
                } else {
                    None
                }
            } else {
                discovery
            };
            if !self.identity.unchanged(&binding) {
                ep.close().await;
                if let Some(discovery) = discovery {
                    let _ = discovery.shutdown().await;
                }
                return Err(());
            }
            *active = Some(Active {
                endpoint: ep,
                discovery,
                binding,
            });
            Ok(())
        }
        .await;
        if result.is_err() {
            if let Some(old) = self.active.lock().await.take() {
                old.endpoint.close().await;
                if let Some(discovery) = old.discovery {
                    let _ = discovery.shutdown().await;
                }
            }
            self.routes.lock().await.clear();
        }
    }
    pub async fn shutdown(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        let mut closing = self.closing.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if closing.is_none() {
            let _ = self.stop.send(true);
            let lan = self.clone();
            *closing = Some(tokio::spawn(async move {
                if let Some(task) = lan.task.lock().await.take() {
                    let _ = task.await;
                }
                if let Some(active) = lan.active.lock().await.take() {
                    active.endpoint.close().await;
                    if let Some(discovery) = active.discovery {
                        let _ = discovery.shutdown().await;
                    }
                }
                lan.routes.lock().await.clear();
                lan.closed.store(true, Ordering::Release);
            }));
        }
        // Keep ownership in the mutex while awaiting: cancelling a caller does
        // not detach or abandon the cleanup task.
        if let Some(task) = closing.as_mut() {
            let _ = task.await;
        }
        closing.take();
    }
    pub async fn local_addr(&self) -> Option<SocketAddr> {
        self.active
            .lock()
            .await
            .as_ref()
            .map(|a| a.endpoint.local_addr())
    }
    async fn exchange(&self, node: &str, op: Operation) -> Result<Value, ()> {
        let b = self.identity.snapshot().map_err(|_| ())?;
        let proof = self.identity.lookup(&b, node).await.map_err(|_| ())?;
        let addr = self.routes.lock().await.get(node).cloned().ok_or(())?;
        let ep = {
            let a = self.active.lock().await;
            let active = a.as_ref().ok_or(())?;
            if !self.identity.unchanged(&active.binding) || active.binding.node_id != b.node_id {
                return Err(());
            }
            active.endpoint.clone()
        };
        let req = Request {
            version: 1,
            id: uuid::Uuid::new_v4().to_string(),
            origin: b.server_origin.clone(),
            tenant: b.tenant_id.clone(),
            caller: b.node_id.clone(),
            caller_local: b.local_node_id.clone(),
            target: node.into(),
            target_local: proof.peer_local_node_id.clone(),
            owner: proof.owner_principal_id.clone(),
            operation: op,
        };
        let payload = serde_json::to_vec(&req).map_err(|_| ())?;
        let answer = ep
            .exchange(
                endpoint(node)?,
                &addr,
                MeshTransportExchange {
                    header: payload,
                    body: None,
                },
                Duration::from_secs(30),
            )
            .await
            .map_err(|_| ())?;
        let reply: Reply = serde_json::from_slice(&answer.header).map_err(|_| ())?;
        let after = self.identity.lookup(&b, node).await.map_err(|_| ())?;
        if !matches_proof(&after, &req, false)
            || reply.version != 1
            || reply.id != req.id
            || reply.target != req.target
            || reply.target_local != req.target_local
            || reply.owner != req.owner
            || !self.identity.unchanged(&b)
        {
            return Err(());
        }
        let value: Value =
            serde_json::from_slice(answer.body.as_deref().ok_or(())?).map_err(|_| ())?;
        validate_body(&req.operation, &value, &proof.peer_local_node_id)?;
        Ok(value)
    }
}
fn secret_id(id: &str) -> Result<String, ()> {
    Ok(endpoint(id)?.to_string())
}
async fn serve_read(
    identity: LanIdentity,
    state: NodeState,
    x: MeshTransportExchange,
    peer: EndpointId,
) -> Option<(Reply, Value)> {
    let r: Request = serde_json::from_slice(&x.header).ok()?;
    if x.body.is_some()
        || r.version != 1
        || r.id.is_empty()
        || r.id.len() > 80
        || r.caller != format!("ed25519:{peer}")
    {
        return None;
    }
    let b = identity.snapshot().ok()?;
    if r.origin != b.server_origin
        || r.tenant != b.tenant_id
        || r.target != b.node_id
        || r.target_local != b.local_node_id
    {
        return None;
    }
    let p = identity.lookup(&b, &r.caller).await.ok()?;
    if !matches_proof(&p, &r, true) {
        return None;
    }
    let host = local(&state).ok()?;
    if host != b.local_node_id {
        return None;
    }
    let ms = MachineReadState {
        hosts: state.hosts.clone(),
        sessions: state.sessions.clone(),
    };
    let value = match &r.operation {
        Operation::Sessions {} => {
            serde_json::to_value(read_machine_sessions(ms, &host).await.ok()?).ok()?
        }
        Operation::Usage {} => {
            serde_json::to_value(read_machine_usage(ms, &host, false).await.ok()?).ok()?
        }
        Operation::History { session_id } => {
            if session_id.is_empty()
                || session_id.len() > 512
                || session_id.starts_with("peer:")
                || session_id.chars().any(char::is_control)
            {
                return None;
            }
            serde_json::to_value(state.sessions.list_history(session_id).await.ok()?).ok()?
        }
    };
    validate_body(&r.operation, &value, &b.local_node_id).ok()?;
    let p = identity.lookup(&b, &r.caller).await.ok()?;
    if !matches_proof(&p, &r, true) || !identity.unchanged(&b) {
        return None;
    }
    Some((
        Reply {
            version: 1,
            id: r.id,
            target: r.target,
            target_local: r.target_local,
            owner: r.owner,
        },
        value,
    ))
}

fn validate_body(op: &Operation, value: &Value, local_id: &str) -> Result<(), ()> {
    match op {
        Operation::Sessions {} => {
            if value["machineId"].as_str() != Some(local_id) {
                return Err(());
            }
            let rows = value["sessions"].as_array().ok_or(())?;
            if rows
                .iter()
                .any(|r| r["machineId"].as_str() != Some(local_id))
            {
                return Err(());
            }
        }
        Operation::Usage {} => {
            if value["machineId"].as_str() != Some(local_id) {
                return Err(());
            }
        }
        Operation::History { session_id } => {
            if session_id.starts_with("peer:")
                || value
                    .as_array()
                    .ok_or(())?
                    .iter()
                    .any(|turn| turn["sessionId"].as_str() != Some(session_id))
            {
                return Err(());
            }
        }
    }
    Ok(())
}

pub fn router(lan: Arc<NodeLan>) -> Router {
    Router::new()
        .route("/api/v1/node/lan/peers", get(peers))
        .route("/api/v1/node/lan/discovery", post(discovery))
        .route("/api/v1/node/lan/peers/{node}/route", put(route))
        .route("/api/v1/node/lan/peers/{node}/sessions", get(sessions))
        .route("/api/v1/node/lan/peers/{node}/usage", get(usage))
        .route(
            "/api/v1/node/lan/peers/{node}/sessions/{session}/history",
            get(history),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(lan)
}
async fn peers(State(l): State<Arc<NodeLan>>) -> Response {
    let v=async{let b=l.identity.snapshot().map_err(|_|())?;let list=l.identity.peers(&b).await.map_err(|_|())?;Ok::<_,()>(json!({"source":"lan","peers":list.peers.iter().map(|p|json!({"nodeId":p.peer_node_id,"localNodeId":p.peer_local_node_id})).collect::<Vec<_>>()}))}.await;
    v.map(ok).unwrap_or_else(|_| unavailable())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scan {
    wait_ms: u64,
}
async fn discovery(
    State(l): State<Arc<NodeLan>>,
    payload: Result<Json<Scan>, JsonRejection>,
) -> Response {
    let Ok(Json(s)) = payload else {
        return invalid();
    };
    if !(250..=10_000).contains(&s.wait_ms) {
        return invalid();
    }
    let v = async {
        let b = l.identity.snapshot().map_err(|_| ())?;
        let list = l.identity.peers(&b).await.map_err(|_| ())?;
        let d = {
            let a = l.active.lock().await;
            a.as_ref().ok_or(())?.discovery.clone().ok_or(())?
        };
        let observed = d.observe(s.wait_ms).await.map_err(|_| ())?;
        let mut routes = l.routes.lock().await;
        for c in observed.candidates {
            if c.identity_conflict {
                continue;
            }
            for p in &list.peers {
                if c.machine_id == p.peer_local_node_id
                    && c.endpoint_id == secret_id(&p.peer_node_id)?
                {
                    if let Some(ip) = c.addresses.iter().find_map(|s| private_ip(s)) {
                        routes.insert(
                            p.peer_node_id.clone(),
                            TcpPeerAddress {
                                host: ip.to_string(),
                                port: c.port,
                            },
                        );
                    }
                }
            }
        }
        Ok::<_, ()>(json!({"source":"lan"}))
    }
    .await;
    v.map(ok).unwrap_or_else(|_| unavailable())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    host: String,
    port: u16,
}
async fn route(
    State(l): State<Arc<NodeLan>>,
    Path(node): Path<String>,
    payload: Result<Json<Route>, JsonRejection>,
) -> Response {
    let Ok(Json(r)) = payload else {
        return invalid();
    };
    if private_ip(&r.host).is_none() || r.port == 0 || endpoint(&node).is_err() {
        return invalid();
    }
    let v=async{let ip=private_ip(&r.host).ok_or(())?;if r.port==0{return Err(())}let b=l.identity.snapshot().map_err(|_|())?;let p=l.identity.lookup(&b,&node).await.map_err(|_|())?;endpoint(&node)?;l.routes.lock().await.insert(node.clone(),TcpPeerAddress{host:ip.to_string(),port:r.port});Ok::<_,()>(json!({"source":"lan","nodeId":node,"localNodeId":p.peer_local_node_id,"host":ip.to_string(),"port":r.port}))}.await;
    v.map(ok).unwrap_or_else(|_| unavailable())
}
fn tagged(mut v: Value, node: &str) -> Result<Value, ()> {
    let o = v.as_object_mut().ok_or(())?;
    o.insert("source".into(), json!("lan"));
    o.insert("serverNodeId".into(), json!(node));
    Ok(v)
}
async fn sessions(State(l): State<Arc<NodeLan>>, Path(n): Path<String>) -> Response {
    l.exchange(&n, Operation::Sessions {})
        .await
        .and_then(|mut v| {
            // Legacy Node inventory does not declare completeness. Preserve
            // that uncertainty rather than inventing a complete snapshot.
            v.as_object_mut()
                .ok_or(())?
                .entry("sourceComplete")
                .or_insert(json!(false));
            tagged(v, &n)
        })
        .map(ok)
        .unwrap_or_else(|_| unavailable())
}
async fn usage(State(l): State<Arc<NodeLan>>, Path(n): Path<String>) -> Response {
    l.exchange(&n, Operation::Usage {})
        .await
        .and_then(|v| tagged(v, &n))
        .map(ok)
        .unwrap_or_else(|_| unavailable())
}
async fn history(State(l): State<Arc<NodeLan>>, Path((n, s)): Path<(String, String)>) -> Response {
    l.exchange(&n, Operation::History { session_id: s })
        .await
        .and_then(|v| if v.is_array() { Ok(v) } else { Err(()) })
        .map(ok)
        .unwrap_or_else(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::{Path as AxPath, State as AxState},
        http::HeaderMap,
    };
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tower::ServiceExt;

    #[test]
    fn literal_routes_and_operation_shape_are_bounded() {
        assert!(private_ip("127.0.0.1").is_some());
        assert!(private_ip("192.168.1.1").is_some());
        assert!(private_ip("example.com").is_none());
        assert!(private_ip("8.8.8.8").is_none());
        assert!(
            serde_json::from_value::<Operation>(json!({"kind":"usage","refresh":true})).is_err()
        );
        assert!(serde_json::from_value::<Operation>(json!({"kind":"delete"})).is_err());
        assert!(endpoint("ed25519:ABCD").is_err());
        assert!(
            validate_body(
                &Operation::Sessions {},
                &json!({"machineId":"local-a","sessions":[{"machineId":"other"}]}),
                "local-a"
            )
            .is_err()
        );
        assert!(
            validate_body(
                &Operation::Usage {},
                &json!({"machineId":"other"}),
                "local-a"
            )
            .is_err()
        );
        assert!(
            validate_body(
                &Operation::History {
                    session_id: "s".into()
                },
                &json!([{"sessionId":"other"}]),
                "local-a"
            )
            .is_err()
        );
        assert!(
            validate_body(
                &Operation::History {
                    session_id: "peer:other:s".into()
                },
                &json!([]),
                "local-a"
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_tls_nodes_recheck_server_authority_and_fail_closed_on_revocation() {
        use std::os::unix::fs::PermissionsExt;
        let a = SecretKey::generate();
        let b = SecretKey::generate();
        let ids = [
            format!("ed25519:{}", a.public()),
            format!("ed25519:{}", b.public()),
        ];
        let revoke = Arc::new(AtomicBool::new(false));
        let shared = Arc::new((ids.clone(), revoke.clone()));
        async fn respond(
            AxState(s): AxState<Arc<([String; 2], Arc<AtomicBool>)>>,
            headers: HeaderMap,
            peer: Option<AxPath<String>>,
        ) -> Response {
            if s.1.load(Ordering::SeqCst) {
                return StatusCode::FORBIDDEN.into_response();
            }
            let who = match headers.get("authorization").and_then(|v| v.to_str().ok()) {
                Some("Bearer token-a") => 0,
                Some("Bearer token-b") => 1,
                _ => return StatusCode::UNAUTHORIZED.into_response(),
            };
            let other = 1 - who;
            if let Some(AxPath(ref p)) = peer {
                if *p != s.0[other] {
                    return StatusCode::NOT_FOUND.into_response();
                }
            }
            let origin = headers
                .get("origin")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let base = json!({"serverOrigin":origin,"nodeId":s.0[who],"localNodeId":if who==0{"local-a"}else{"local-b"},"ownerPrincipalId":"owner"});
            let mut v = base;
            if peer.is_some() {
                v["peerNodeId"] = json!(s.0[other]);
                v["peerLocalNodeId"] = json!(if who == 0 { "local-b" } else { "local-a" });
            } else {
                v["peers"] = json!([{"peerNodeId":s.0[other],"peerLocalNodeId":if who==0{"local-b"}else{"local-a"}}]);
            }
            Json(v).into_response()
        }
        async fn list(s: AxState<Arc<([String; 2], Arc<AtomicBool>)>>, h: HeaderMap) -> Response {
            respond(s, h, None).await
        }
        async fn one(
            s: AxState<Arc<([String; 2], Arc<AtomicBool>)>>,
            h: HeaderMap,
            p: AxPath<String>,
        ) -> Response {
            respond(s, h, Some(p)).await
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/api/v1/tenants/t/nodes/me/peers", get(list))
            .route("/api/v1/tenants/t/nodes/me/peers/{peer}", get(one))
            .with_state(shared);
        let mock = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let setup = |name: &str, key: &SecretKey, local: &str, token: &str| {
            let dir = temp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let keypath = dir.join("signing.key");
            std::fs::write(&keypath, key.to_bytes()).unwrap();
            std::fs::set_permissions(&keypath, std::fs::Permissions::from_mode(0o600)).unwrap();
            let device = dir.join("device.json");
            std::fs::write(&device,serde_json::to_vec(&json!({"bindingVersion":1,"base":format!("{origin}/"),"origin":format!("{origin}/"),"tenant":"t","nodeId":format!("ed25519:{}",key.public()),"localNodeId":local,"credential":token})).unwrap()).unwrap();
            std::fs::set_permissions(&device, std::fs::Permissions::from_mode(0o600)).unwrap();
            let identity = pharos_mesh::MeshNodeIdentity {
                device_id: local.into(),
                display_name: name.into(),
                trust_group_id: "test".into(),
                membership_epoch: 1,
                signing_public_key_b64: "fixture".into(),
                roles: vec![],
            };
            let state = crate::build_node_state(crate::NodeOptions {
                data_dir: dir.clone(),
                identity,
                session_adapter: crate::SessionAdapterChoice::None,
            })
            .unwrap();
            (
                state,
                LanIdentity {
                    device_path: device,
                    data_dir: dir,
                    local_node_id: local.into(),
                },
            )
        };
        let (sa, ia) = setup("a", &a, "local-a", "token-a");
        let (sb, ib) = setup("b", &b, "local-b", "token-b");
        let la = NodeLan::start(sa, ia, "127.0.0.1:0".parse().unwrap()).await;
        let lb = NodeLan::start(sb, ib, "127.0.0.1:0".parse().unwrap()).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while la.active.lock().await.is_none() || lb.active.lock().await.is_none() {
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let port = lb
            .active
            .lock()
            .await
            .as_ref()
            .unwrap()
            .endpoint
            .local_addr()
            .port();
        let route_request = axum::http::Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/node/lan/peers/{}/route", ids[1]))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                json!({"host":"127.0.0.1","port":port}).to_string(),
            ))
            .unwrap();
        assert_eq!(
            router(la.clone())
                .oneshot(route_request)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let request = || {
            axum::http::Request::builder()
                .uri(format!("/api/v1/node/lan/peers/{}/sessions", ids[1]))
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let response = router(la.clone()).oneshot(request()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["source"], "lan");
        assert_eq!(value["serverNodeId"], ids[1]);
        revoke.store(true, Ordering::SeqCst);
        assert_eq!(
            router(la.clone())
                .oneshot(request())
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        la.shutdown().await;
        lb.shutdown().await;
        mock.abort();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_shutdown_keeps_cleanup_owned_until_lookup_finishes() {
        use std::os::unix::fs::PermissionsExt;
        let key = SecretKey::generate();
        let id = format!("ed25519:{}", key.public());
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let state = (entered.clone(), release.clone(), id.clone());
        async fn delayed(
            State((entered, release, id)): State<(
                Arc<tokio::sync::Notify>,
                Arc<tokio::sync::Notify>,
                String,
            )>,
            headers: HeaderMap,
        ) -> Json<Value> {
            entered.notify_one();
            release.notified().await;
            Json(
                json!({"serverOrigin":headers["origin"].to_str().unwrap(),"nodeId":id,"localNodeId":"local-a","ownerPrincipalId":"owner","peers":[]}),
            )
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mock = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/api/v1/tenants/t/nodes/me/peers", get(delayed))
                    .with_state(state),
            )
            .await
            .unwrap()
        });
        let temp = tempfile::tempdir().unwrap();
        let keypath = temp.path().join("signing.key");
        std::fs::write(&keypath, key.to_bytes()).unwrap();
        std::fs::set_permissions(&keypath, std::fs::Permissions::from_mode(0o600)).unwrap();
        let device = temp.path().join("device.json");
        std::fs::write(&device,serde_json::to_vec(&json!({"bindingVersion":1,"base":format!("{origin}/"),"origin":format!("{origin}/"),"tenant":"t","nodeId":id,"localNodeId":"local-a","credential":"token-a"})).unwrap()).unwrap();
        std::fs::set_permissions(&device, std::fs::Permissions::from_mode(0o600)).unwrap();
        let machine = pharos_mesh::MeshNodeIdentity {
            device_id: "local-a".into(),
            display_name: "fixture".into(),
            trust_group_id: "test".into(),
            membership_epoch: 1,
            signing_public_key_b64: "fixture".into(),
            roles: vec![],
        };
        let node = crate::build_node_state(crate::NodeOptions {
            data_dir: temp.path().into(),
            identity: machine,
            session_adapter: crate::SessionAdapterChoice::None,
        })
        .unwrap();
        let lan = NodeLan::start(
            node,
            LanIdentity {
                device_path: device,
                data_dir: temp.path().into(),
                local_node_id: "local-a".into(),
            },
            "127.0.0.1:0".parse().unwrap(),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let other = lan.clone();
        let first = tokio::spawn(async move { other.shutdown().await });
        while !*lan.stop.borrow() {
            tokio::task::yield_now().await;
        }
        first.abort();
        let _ = first.await;
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(10), lan.shutdown())
            .await
            .unwrap();
        assert!(lan.local_addr().await.is_none());
        assert!(lan.closed.load(Ordering::Acquire));
        lan.shutdown().await;
        assert!(lan.local_addr().await.is_none());
        mock.abort();
    }
}
