//! Owner-authorized synchronous operations over the authenticated Node stream.
use super::*;
use serde::Deserialize;
use super::owner_operation_store::{CreateOutcome, OperationIdentity, OwnerOperationStore};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FsBody {
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ProjectBody {
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ShellBody {
    cwd: String,
    command: String,
    args: Option<Vec<String>>,
    timeout_ms: Option<u64>,
    max_output_bytes: Option<u64>,
}
fn field(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}
fn path(s: &str) -> bool {
    if !field(s) || s.split(['/', '\\']).any(|component| component == "..") {
        return false;
    }
    let bytes = s.as_bytes();
    // The Server may run on another OS. Validate only portable syntax here;
    // the owner Node resolves and authorizes the path using its own filesystem.
    if s.starts_with("//") || s.starts_with("\\\\") {
        let mut parts = s[2..].split(['/', '\\']);
        return matches!((parts.next(), parts.next()), (Some(server), Some(share))
            if !server.is_empty() && !share.is_empty() && server != "." && server != "?" && share != ".");
    }
    s.starts_with('/')
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\'))
}
fn optional(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(field)
}

fn identity(binding: &NodeBinding, key: &str) -> OperationIdentity {
    OperationIdentity { tenant: binding.tenant.clone(), node: binding.node_id.clone(), principal: binding.principal.clone(), membership_id: binding.membership_id.clone(), idempotency_key: key.to_owned() }
}
pub(super) fn valid_key(key: &str) -> bool {
    !key.is_empty() && key != "." && key != ".." && key.len() <= 128 && key.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
}
pub(super) fn wire_id(binding: &NodeBinding, key: &str) -> String {
    use sha2::{Digest, Sha256};
    let encoded = serde_json::to_vec(&[&binding.tenant, &binding.node_id, &binding.principal, &binding.membership_id, &key.to_owned()]).expect("identity serialization");
    format!("owner~{:x}~{}", Sha256::digest(encoded), key)
}

/// Recognize only frames carrying this authenticated Node binding's owner key.
pub(super) fn inbound_key<'a>(binding: &NodeBinding, frame: &'a NodeStreamClientFrame) -> Option<(&'a str, &'a str)> {
    let wire = match frame {
        NodeStreamClientFrame::OperationReceipt { operation_id, .. }
        | NodeStreamClientFrame::StreamChunk { operation_id, .. } => operation_id,
        _ => return None,
    };
    let (_, key) = wire.strip_prefix("owner~")?.split_once('~')?;
    (valid_key(key) && wire_id(binding, key) == *wire).then_some((wire, key))
}

/// Called only while the current connection generation is fenced. True means
/// the durable receipt can be acknowledged; progress and unknown IDs cannot.
pub(super) fn persist_inbound(store: &OwnerOperationStore, binding: &NodeBinding, key: &str, frame: &NodeStreamClientFrame) -> Result<bool, ()> {
    let id = identity(binding, key);
    if store.get(&id, key).map_err(|_| ())?.is_none() { return Ok(false); }
    let value = serde_json::to_value(frame).map_err(|_| ())?;
    match frame {
        NodeStreamClientFrame::OperationReceipt { ok, result, error_code, .. } => {
            if (*ok && (result.is_none() || error_code.is_some())) || (!*ok && (result.is_some() || error_code.is_none())) { return Err(()); }
            store.finish(&id, key, &value).map_err(|_| ())
        }
        NodeStreamClientFrame::StreamChunk { .. } => {
            store.append_event(&id, key, &value).map_err(|_| ())?;
            Ok(false)
        }
        _ => Ok(false),
    }
}
fn conflict() -> Response {
    (StatusCode::CONFLICT, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":"idempotencyConflict"}}))).into_response()
}
fn operation_view(op: &super::owner_operation_store::Operation) -> serde_json::Value {
    json!({"operationId":op.operation_id,"status":op.status,"receipt":op.receipt})
}

async fn run<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<StreamState<S, A>>, h: HeaderMap, tenant: String, node: String,
    kind: NodeOperationKind, payload: serde_json::Value, original_payload: serde_json::Value,
) -> Response {
    if !crate::human_client::origin(&h, &s.origins) { return error(E::Forbidden); }
    let mut keys = h.get_all("idempotency-key").iter();
    let key = match (keys.next().and_then(|v| v.to_str().ok()), keys.next()) {
        (Some(key), None) if valid_key(key) => key.to_owned(),
        _ => return error(E::Invalid),
    };
    let binding = match node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await { Ok(b) => b, Err(e) => return e };
    let Some(store) = &s.owner_operations else { return error(E::Unavailable) };
    let id = identity(&binding, &key);
    let op = match store.create(&id, &key, kind.as_str(), &original_payload) {
        Ok(CreateOutcome::Existing(op)) => return (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], Json(operation_view(&op))).into_response(),
        Ok(CreateOutcome::Conflict) => return conflict(),
        Ok(CreateOutcome::Created(op)) => op,
        Err(_) => return error(E::Unavailable),
    };
    let frame = NodeStreamServerFrame::Dispatch { operation_id:wire_id(&binding, &key), idempotency_key:key.clone(), kind, payload };
    let dispatch = s.connections.with_node(&tenant, &node, |outbound| {
        let inner = s.hub.inner.lock().map_err(|_| NodeOperationBridgeError::NodeOffline)?;
        let nk = (tenant.clone(), node.clone());
        if !inner.online.contains(&nk) { return Err(NodeOperationBridgeError::NodeOffline); }
        if inner.mirror_bindings.get(&nk) != Some(&(binding.principal.clone(), binding.membership_id.clone())) { return Err(NodeOperationBridgeError::BindingMismatch); }
        if !inner.policies.get(&nk).is_some_and(|p| p.enabled_capabilities.contains(&kind.required_capability())) { return Err(NodeOperationBridgeError::CapabilityDisabled); }
        outbound.try_send(frame).map_err(|_| NodeOperationBridgeError::NodeOffline)
    }).unwrap_or(Err(NodeOperationBridgeError::NodeOffline));
    if let Err(reason) = dispatch {
        let (status, code) = match reason {
            NodeOperationBridgeError::CapabilityDisabled => (StatusCode::FORBIDDEN, NodeStreamErrorCode::CapabilityDisabled),
            NodeOperationBridgeError::BindingMismatch => (StatusCode::FORBIDDEN, NodeStreamErrorCode::OwnerDenied),
            _ => (StatusCode::SERVICE_UNAVAILABLE, NodeStreamErrorCode::NodeOffline),
        };
        let receipt = NodeStreamClientFrame::OperationReceipt { operation_id:wire_id(&binding, &key), ok:false, result:None, error_code:Some(code), error_message:None };
        let Ok(value) = serde_json::to_value(receipt) else { return error(E::Unavailable) };
        if !matches!(store.finish(&id, &key, &value), Ok(true)) { return error(E::Unavailable); }
        let op = match store.get(&id, &key) { Ok(Some(v)) => v, _ => return error(E::Unavailable) };
        return (status, [(header::CACHE_CONTROL, "no-store")], Json(operation_view(&op))).into_response();
    }
    let store = store.clone(); let timer_id = id.clone(); let timer_key = key.clone();
    tokio::spawn(async move { tokio::time::sleep(Duration::from_secs(130)).await; let _ = store.unknown(&timer_id, &timer_key); });
    (StatusCode::ACCEPTED, [(header::CACHE_CONTROL, "no-store")], Json(operation_view(&op))).into_response()
}

macro_rules! handler {
    ($name:ident,$ty:ty,$kind:ident,$validate:expr,$payload:expr) => {
        pub(super) async fn $name<
            S: SessionAuthenticator,
            A: MembershipAuthority + Send + Sync + 'static,
        >(
            State(s): State<Arc<StreamState<S, A>>>,
            Path((tenant, node)): Path<(String, String)>,
            h: HeaderMap,
            Query(query): Query<std::collections::HashMap<String, String>>,
            Json(original_payload): Json<serde_json::Value>,
        ) -> Response {
            let body: $ty = match serde_json::from_value(original_payload.clone()) { Ok(v) => v, Err(_) => return error(E::Invalid) };
            if !query.is_empty() || !($validate)(&body) {
                return error(E::Invalid);
            }
            run(
                s,
                h,
                tenant,
                node,
                NodeOperationKind::$kind,
                ($payload)(body),
                original_payload,
            )
            .await
        }
    };
}
handler!(
    fs,
    FsBody,
    FsBrowse,
    |b: &FsBody| path(&b.path),
    |b: FsBody| json!({"path":b.path})
);
handler!(
    project,
    ProjectBody,
    ProjectCreate,
    |b: &ProjectBody| path(&b.path),
    |b: ProjectBody| json!({"path":b.path})
);
fn session_body(mut raw: serde_json::Value) -> Option<pharos_api::CreateSessionRequest> {
    let fields = raw.as_object_mut()?;
    for (old, new) in [("projectPath", "workspacePath"), ("agentType", "provider")] {
        if let Some(value) = fields.remove(old) {
            if fields.insert(new.to_owned(), value).is_some() { return None; }
        }
    }
    if fields.keys().any(|key| !["workspacePath", "provider", "hostId", "providerInstanceId", "agentPreset", "permissionPreset", "mode", "model", "target"].contains(&key.as_str())) { return None; }
    if let Some(target) = fields.get("target").filter(|v| !v.is_null()) {
        let target = target.as_object()?;
        let allowed: &[&str] = match target.get("kind")?.as_str()? {
            "directory" => &["kind", "path"],
            "worktree" => &["kind", "path", "repo", "baseBranch", "branchName"],
            _ => return None,
        };
        if target.keys().any(|key| !allowed.contains(&key.as_str())) { return None; }
    }
    let body: pharos_api::CreateSessionRequest = serde_json::from_value(raw).ok()?;
    let workspace = body.resolved_workspace_path().ok()?;
    if !path(&workspace) || body.provider.is_none()
        || body.host_id.as_deref().is_some_and(|host| host != "local")
        || !optional(&body.mode) || !optional(&body.model) || !optional(&body.provider_instance_id)
        || !optional(&body.agent_preset) || !optional(&body.permission_preset) { return None; }
    if let Some(target) = &body.target {
        let (target_path, repo) = match target {
            pharos_api::NewSessionTarget::Directory { path } => (path, None),
            pharos_api::NewSessionTarget::Worktree { path, repo, base_branch, branch_name } => {
                if !optional(base_branch) || !optional(branch_name) { return None; }
                (path, Some(repo))
            }
        };
        if !path(target_path) || repo.is_some_and(|r| !path(r))
            || (!body.workspace_path.trim().is_empty() && body.workspace_path.trim() != target_path.trim()) { return None; }
    }
    Some(body)
}

pub(super) async fn session<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node)): Path<(String, String)>,
    h: HeaderMap, Query(query): Query<std::collections::HashMap<String, String>>,
    Json(original_payload): Json<serde_json::Value>,
) -> Response {
    let Some(body) = session_body(original_payload.clone()) else { return error(E::Invalid) };
    if !query.is_empty() { return error(E::Invalid); }
    // Deploy the Node update before the Server: older Nodes expect the legacy
    // wire fields and reject this canonical payload rather than creating a session.
    let Ok(payload) = serde_json::to_value(body) else { return error(E::Invalid) };
    run(s, h, tenant, node, NodeOperationKind::SessionCreate, payload, original_payload).await
}
handler!(
    shell,
    ShellBody,
    ShellExec,
    |b: &ShellBody| path(&b.cwd)
        && field(&b.command)
        && b.args
            .as_ref()
            .is_none_or(|a| a.len() <= 64 && a.iter().all(|s| s.len() <= 4096 && !s.contains('\0')))
        && b.timeout_ms.is_none_or(|n| (1..=120000).contains(&n))
        && b.max_output_bytes
            .is_none_or(|n| (1..=1048576).contains(&n)),
    |b: ShellBody| {
        let mut v = json!({"cwd":b.cwd,"command":b.command});
        if let Some(x) = b.args {
            v["args"] = json!(x)
        }
        if let Some(x) = b.timeout_ms {
            v["timeoutMs"] = json!(x)
        }
        if let Some(x) = b.max_output_bytes {
            v["maxOutputBytes"] = json!(x)
        }
        v
    }
);

pub(super) async fn get_operation<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<StreamState<S,A>>>, Path((tenant,node,op)): Path<(String,String,String)>, h: HeaderMap,
) -> Response {
    if !valid_key(&op) { return error(E::Invalid); }
    let binding = match node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await { Ok(b) => b, Err(e) => return e };
    let Some(store) = &s.owner_operations else { return error(E::Unavailable) };
    match store.get(&identity(&binding, &op), &op) { Ok(Some(v)) => success(operation_view(&v)), Ok(None) => error(E::NotFound), Err(_) => error(E::Unavailable) }
}

pub(super) async fn stream<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<StreamState<S,A>>>, Path((tenant,node,op)): Path<(String,String,String)>, h: HeaderMap,
    Query(query): Query<std::collections::HashMap<String,String>>, ws: WebSocketUpgrade,
) -> Response {
    if !valid_key(&op) || query.keys().any(|k| k != "after") { return error(E::Invalid); }
    let after = match query.get("after") { Some(v) => match v.parse::<i64>() { Ok(n) if n >= 0 => n, _ => return error(E::Invalid) }, None => 0 };
    let binding = match node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await { Ok(b) => b, Err(e) => return e };
    let Some(store) = &s.owner_operations else { return error(E::Unavailable) };
    match store.get(&identity(&binding, &op), &op) { Ok(Some(_)) => {}, Ok(None) => return error(E::NotFound), Err(_) => return error(E::Unavailable) }
    ws.max_message_size(1024).on_upgrade(move |mut socket| async move {
        let mut cursor = after;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop { tokio::select! {
            msg = socket.recv() => if matches!(msg, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) { break },
            _ = tick.tick() => {
                let current = node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await;
                if !matches!(current, Ok(ref b) if b.principal == binding.principal && b.membership_id == binding.membership_id) { break; }
                let Some(store) = &s.owner_operations else { break };
                let events = match store.events(&identity(&binding, &op), &op, cursor, 128) { Ok(v) => v, Err(_) => break };
                for event in events {
                    let current = tokio::time::timeout(Duration::from_secs(5), node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation")).await;
                    if !matches!(current, Ok(Ok(ref b)) if b.principal == binding.principal && b.membership_id == binding.membership_id) { return; }
                    cursor = event.sequence;
                    let frame = Message::Text(json!({"seq":event.sequence,"event":event.event}).to_string().into());
                    if !matches!(tokio::time::timeout(Duration::from_secs(5), socket.send(frame)).await, Ok(Ok(()))) { return; }
                }
            }
        }}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_identity_changes_with_owner_and_membership() {
        let mut b = NodeBinding { tenant:"tenant".into(), node_id:"node".into(), principal:"owner".into(), membership_id:"member".into(), local_node_id:"local".into() };
        let original = wire_id(&b, "key");
        b.membership_id = "other-member".into();
        assert_ne!(original, wire_id(&b, "key"));
        b.membership_id = "member".into(); b.principal = "other-owner".into();
        assert_ne!(original, wire_id(&b, "key"));
    }
    #[test]
    fn owner_operations_reject_bad_paths_and_unknown_fields() {
        assert!(path("/tmp/project"));
        assert!(path("/"));
        assert!(path(r"C:\Users\Pai\project"));
        assert!(path("D:/work/project"));
        assert!(path(r"\\server\share\project"));
        assert!(path("//server/share/project"));
        assert!(!path("relative"));
        assert!(!path("/tmp/../secret"));
        assert!(!path(r"C:\work\..\secret"));
        assert!(!path(r"C:/work\../secret"));
        assert!(!path(r"\\server\share\..\secret"));
        assert!(!path(r"C:relative"));
        assert!(!path(r"\root-relative"));
        assert!(!path(r"\\server"));
        assert!(!path(r"\\?\C:\device"));
        assert!(!path(r"\\.\device\disk"));
        assert!(!path("/tmp/\0bad"));
        assert!(serde_json::from_value::<FsBody>(json!({"path":"/tmp","other":1})).is_err());
        assert!(
            serde_json::from_value::<ShellBody>(json!({"cwd":"/tmp","command":"pwd","args":"bad"}))
                .is_err()
        );
    }
    #[test]
    fn session_request_keeps_canonical_options_and_rejects_conflicts() {
        let body = session_body(json!({"projectPath":"/tmp/work", "agentType":"codex",
            "providerInstanceId":"instance", "agentPreset":"agent", "permissionPreset":"safe",
            "target":{"kind":"worktree", "repo":"/tmp/repo", "path":"/tmp/work", "baseBranch":"main"}})).unwrap();
        let value = serde_json::to_value(body).unwrap();
        assert_eq!(value["workspacePath"], "/tmp/work");
        assert_eq!(value["provider"], "codex");
        assert_eq!(value["target"]["repo"], "/tmp/repo");
        assert_eq!(value["providerInstanceId"], "instance");
        assert!(session_body(json!({"workspacePath":"/tmp/a","provider":"codex", "target":{"kind":"directory","path":"/tmp/b"}})).is_none());
        assert!(session_body(json!({"projectPath":"/tmp/a","workspacePath":"/tmp/a","provider":"codex"})).is_none());
        assert!(session_body(json!({"workspacePath":"/tmp/a","provider":"codex","title":"unsupported"})).is_none());
        assert!(session_body(json!({"provider":"codex","target":{"kind":"worktree","path":"/tmp/a","repo":"/tmp/../secret"}})).is_none());
    }
}
