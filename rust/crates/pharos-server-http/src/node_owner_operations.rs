//! Owner-authorized synchronous operations over the authenticated Node stream.
use super::*;
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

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
pub(super) struct SessionBody {
    agent_type: String,
    project_path: String,
    title: Option<String>,
    mode: Option<String>,
    model: Option<String>,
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
    field(s)
        && std::path::Path::new(s).is_absolute()
        && !std::path::Path::new(s)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}
fn optional(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(field)
}

async fn run<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<StreamState<S, A>>,
    h: HeaderMap,
    tenant: String,
    node: String,
    kind: NodeOperationKind,
    payload: serde_json::Value,
) -> Response {
    if !crate::human_client::origin(&h, &s.origins) {
        return error(E::Forbidden);
    }
    // These routes do not implement idempotency keys or async delivery.
    if h.contains_key("idempotency-key") {
        return error(E::Invalid);
    }
    let binding = match node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await
    {
        Ok(b) => b,
        Err(e) => return e,
    };
    let id = format!(
        "owner-{:x}-{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let key = (tenant.clone(), node.clone(), id.clone());
    let (tx, rx) = oneshot::channel();
    let frame = NodeStreamServerFrame::Dispatch {
        operation_id: id.clone(),
        idempotency_key: id.clone(),
        kind,
        payload,
    };
    let sent = s
        .connections
        .with_node(&tenant, &node, |outbound| {
            let mut inner = s
                .hub
                .inner
                .lock()
                .map_err(|_| NodeOperationBridgeError::NodeOffline)?;
            let nk = (tenant.clone(), node.clone());
            if !inner.online.contains(&nk) {
                return Err(NodeOperationBridgeError::NodeOffline);
            }
            if inner.mirror_bindings.get(&nk)
                != Some(&(binding.principal.clone(), binding.membership_id.clone()))
            {
                return Err(NodeOperationBridgeError::BindingMismatch);
            }
            if !inner
                .policies
                .get(&nk)
                .is_some_and(|p| p.enabled_capabilities.contains(&kind.required_capability()))
            {
                return Err(NodeOperationBridgeError::CapabilityDisabled);
            }
            if inner
                .pending_operations
                .keys()
                .filter(|(t, n, _)| t == &tenant && n == &node)
                .count()
                >= 32
            {
                return Err(NodeOperationBridgeError::NodeOffline);
            }
            inner.pending_operations.insert(key.clone(), Some(tx));
            if outbound.try_send(frame).is_err() {
                inner.pending_operations.remove(&key);
                return Err(NodeOperationBridgeError::NodeOffline);
            }
            Ok(())
        })
        .unwrap_or(Err(NodeOperationBridgeError::NodeOffline));
    if let Err(e) = sent {
        return match e {
            NodeOperationBridgeError::CapabilityDisabled => error(E::Forbidden),
            _ => error(E::Unavailable),
        };
    }
    let _pending = PendingOperation {
        hub: s.hub.clone(),
        key,
    };
    let receipt = tokio::time::timeout(Duration::from_secs(130), rx).await;
    match receipt {
        Ok(Ok(NodeStreamClientFrame::OperationReceipt { ok:true, result:Some(result), .. })) => success(json!({"operationId":id,"ok":true,"result":result})),
        Ok(Ok(NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::CapabilityDisabled | NodeStreamErrorCode::OutsideAuthorizedRoots | NodeStreamErrorCode::OwnerDenied), .. })) => error(E::Forbidden),
        Ok(Ok(NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::InvalidRequest | NodeStreamErrorCode::InvalidPath), .. })) => error(E::Invalid),
        Ok(Ok(NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(code), .. })) if code != NodeStreamErrorCode::OutcomeUnknown => (StatusCode::BAD_GATEWAY, [(header::CACHE_CONTROL, "no-store")], Json(json!({"operationId":id,"error":{"code":code.as_str()}}))).into_response(),
        _ => (StatusCode::GATEWAY_TIMEOUT, [(header::CACHE_CONTROL, "no-store")], Json(json!({"operationId":id,"error":{"code":"outcomeUnknown","message":"Operation may have executed; do not retry automatically"}}))).into_response(),
    }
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
            Json(body): Json<$ty>,
        ) -> Response {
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
handler!(
    session,
    SessionBody,
    SessionCreate,
    |b: &SessionBody| path(&b.project_path)
        && field(&b.agent_type)
        && optional(&b.title)
        && optional(&b.mode)
        && optional(&b.model),
    |b: SessionBody| {
        let mut v = json!({"agentType":b.agent_type,"projectPath":b.project_path});
        for (k, x) in [("title", b.title), ("mode", b.mode), ("model", b.model)] {
            if let Some(x) = x {
                v[k] = json!(x);
            }
        }
        v
    }
);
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

pub(super) async fn unsupported_stream<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<StreamState<S, A>>>,
    Path((tenant, node, _op)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = node_session_relay::binding(&s, &h, &tenant, &node, "owner-operation").await {
        return e;
    }
    (StatusCode::NOT_IMPLEMENTED, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":"unsupported","message":"Operation stream and replay are not supported"}}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_operations_reject_bad_paths_and_unknown_fields() {
        assert!(path("/tmp/project"));
        assert!(!path("relative"));
        assert!(!path("/tmp/../secret"));
        assert!(!path("/tmp/\0bad"));
        assert!(serde_json::from_value::<FsBody>(json!({"path":"/tmp","other":1})).is_err());
        assert!(
            serde_json::from_value::<ShellBody>(json!({"cwd":"/tmp","command":"pwd","args":"bad"}))
                .is_err()
        );
    }
}
