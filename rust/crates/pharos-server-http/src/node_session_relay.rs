//! User-facing interactive session calls, scoped to the current Node owner.
use super::*;
use pharos_protocol::node_session::NodeSessionRequest;
use serde::Deserialize;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OPERATION: AtomicU64 = AtomicU64::new(1);

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
}
fn valid_session(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(|c| c.is_control() || matches!(c, '/' | '\\')) && id != "." && id != ".."
}

pub(super) async fn binding<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(state: &StreamState<S, A>, headers: &HeaderMap, tenant: &str, node: &str, session: &str) -> Result<NodeBinding, Response> {
    if !valid_session(session) || !origin_allowed(headers, &state.origins) { return Err(error(E::Forbidden)); }
    let principal = user_principal(state, headers, tenant).await.map_err(error)?;
    // The Node owner may open sessions discovered in its inventory, including
    // sessions not published to a channel directory. The owner daemon resolves
    // the exact session ID locally; other members cannot use this route.
    let (visible, owner) = crate::directory::visible_target(state.bridge.clone(), state.nodes.clone(), tenant, &principal, node, None).await?;
    if !visible || !owner { return Err(error(E::NotFound)); }
    let binding = state.nodes.active_binding(tenant, node).map_err(|_| error(E::NotFound))?;
    let tid = TenantId::parse(tenant).map_err(|_| error(E::Forbidden))?;
    let membership = state.bridge.tenants.membership_id(&principal, &tid).await.map_err(|_| error(E::Forbidden))?;
    if binding.principal != principal || binding.membership_id != membership { return Err(error(E::NotFound)); }
    Ok(binding)
}

async fn execute<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(state: Arc<StreamState<S, A>>, headers: HeaderMap, tenant: String, node: String, session: String, request: NodeSessionRequest, identity: Option<(&'static str, String)>) -> Response {
    let binding = match binding(&state, &headers, &tenant, &node, &session).await { Ok(v) => v, Err(e) => return if e.status().is_server_error() {
        (StatusCode::SERVICE_UNAVAILABLE, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":"notDispatched"}}))).into_response()
    } else { e } };
    let serial = NEXT_OPERATION.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let op = format!("interactive-{nanos:x}-{serial:x}");
    let history = matches!(request, NodeSessionRequest::History { .. });
    match state.hub.session_request(&state.connections, &binding, &op, request).await {
        Ok(value) => success(value),
        Err(NodeOperationBridgeError::OutcomeUnknown) => {
            if identity.is_none() { return error(E::Unavailable); }
            let mut value = json!({"error":{"code":"outcomeUnknown","message":"Look up the original receipt before taking further action"}});
            if let Some((field, id)) = identity { value[field] = json!(id); }
            (StatusCode::GATEWAY_TIMEOUT, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
        },
        Err(NodeOperationBridgeError::NodeOffline | NodeOperationBridgeError::BindingMismatch) =>
            (StatusCode::SERVICE_UNAVAILABLE, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":"notDispatched"}}))).into_response(),
        Err(NodeOperationBridgeError::CapabilityDisabled) => error(E::Forbidden),
        Err(NodeOperationBridgeError::NodeRejected { code: Some(NodeStreamErrorCode::CapabilityDisabled | NodeStreamErrorCode::OutsideAuthorizedRoots | NodeStreamErrorCode::OwnerDenied), .. }) => error(E::Forbidden),
        Err(NodeOperationBridgeError::NodeRejected { code: Some(NodeStreamErrorCode::InvalidRequest | NodeStreamErrorCode::InvalidPath), .. }) => error(E::Invalid),
        Err(NodeOperationBridgeError::NodeRejected { code, message }) => rejected_response(history, code, message.as_deref()),
        Err(_) => error(E::Unavailable),
    }
}

fn rejected_response(history: bool, code: Option<NodeStreamErrorCode>, message: Option<&str>) -> Response {
    if history && matches!(code, Some(NodeStreamErrorCode::ExecutionFailed)) && message == Some("historyUnsupported") {
        return (StatusCode::NOT_IMPLEMENTED, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code":"historyUnsupported"}}))).into_response();
    }
    (StatusCode::BAD_GATEWAY, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":{"code": code.map(|c| c.as_str()).unwrap_or("executionFailed")}}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_sentinel_is_scoped_and_old_nodes_keep_generic_failure() {
        assert_eq!(rejected_response(true, Some(NodeStreamErrorCode::ExecutionFailed), Some("historyUnsupported")).status(), StatusCode::NOT_IMPLEMENTED);
        assert_eq!(rejected_response(true, Some(NodeStreamErrorCode::ExecutionFailed), Some("owner read failed")).status(), StatusCode::BAD_GATEWAY);
        assert_eq!(rejected_response(false, Some(NodeStreamErrorCode::ExecutionFailed), Some("historyUnsupported")).status(), StatusCode::BAD_GATEWAY);
        assert_eq!(rejected_response(true, None, Some("historyUnsupported")).status(), StatusCode::BAD_GATEWAY);
        assert_eq!(rejected_response(true, Some(NodeStreamErrorCode::ExecutionFailed), Some("historyUnsupported-secret")).status(), StatusCode::BAD_GATEWAY);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SendBody { request_id: String, text: String, #[serde(default)] delivery: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InterruptBody { request_id: String, interrupt_operation_id: String }

pub(super) async fn send<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap, Json(body): Json<SendBody>) -> Response {
    if !crate::human_client::origin(&headers, &s.origins) { return error(E::Forbidden); }
    if !valid_id(&body.request_id) || body.text.trim().is_empty() || body.text.len() > 256 * 1024 { return error(E::Invalid); }
    let id = body.request_id.clone();
    let req = match body.delivery.as_deref() {
        None | Some("live") => NodeSessionRequest::Send { session_id: session.clone(), request_id: id.clone(), text: body.text },
        // A stopped adapter is revived only with this explicit consent; the
        // Node resumes the same native Session instead of replaying work.
        Some("dormant") => NodeSessionRequest::SendDormant { session_id: session.clone(), request_id: id.clone(), text: body.text },
        Some("nativeQueue") => NodeSessionRequest::SendNativeQueue { session_id: session.clone(), request_id: id.clone(), text: body.text },
        Some(_) => return error(E::Invalid),
    };
    execute(s, headers, tenant, node, session, req, Some(("requestId", id))).await
}
pub(super) async fn history<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap) -> Response {
    let req = NodeSessionRequest::History { session_id: session.clone() }; execute(s, headers, tenant, node, session, req, None).await
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PageQuery { cursor: Option<String>, limit: Option<u32> }

/// Paged history for a remote Session. The full `/history` response is bounded
/// by the Node stream frame budget, so long transcripts must be walked page by
/// page; the page shape matches the Node's own `/history-page` answer.
pub(super) async fn history_page<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap, Query(query): Query<PageQuery>) -> Response {
    if let Some(cursor) = &query.cursor {
        if cursor.is_empty() || cursor.len() > 512 || cursor.chars().any(char::is_control) { return error(E::Invalid); }
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let req = NodeSessionRequest::HistoryPage { session_id: session.clone(), cursor: query.cursor, limit };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn interactions<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap) -> Response {
    let req = NodeSessionRequest::Interactions { session_id: session.clone() };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn config<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap) -> Response {
    let req = NodeSessionRequest::Config { session_id: session.clone() };
    execute(s, headers, tenant, node, session, req, None).await
}
/// Forward a config patch. The Node still enforces which fields its adapter
/// actually supports; the Server only bounds the payload.
pub(super) async fn set_config<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap, Json(patch): Json<Value>) -> Response {
    if !patch.is_object() || serde_json::to_vec(&patch).map_or(true, |v| v.len() > 64 * 1024) { return error(E::Invalid); }
    let req = NodeSessionRequest::SetConfig { session_id: session.clone(), patch };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn delivery_options<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap) -> Response {
    let req = NodeSessionRequest::DeliveryOptions { session_id: session.clone() };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn progress<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap) -> Response {
    let req = NodeSessionRequest::Progress { session_id: session.clone() };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn native_queue_receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session, request_id)): Path<(String,String,String,String)>, headers: HeaderMap) -> Response {
    if !valid_id(&request_id) { return error(E::Invalid); }
    let req = NodeSessionRequest::NativeQueueReceipt { session_id: session.clone(), request_id };
    execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session, request_id)): Path<(String,String,String,String)>, headers: HeaderMap) -> Response {
    if !valid_id(&request_id) { return error(E::Invalid); } let req = NodeSessionRequest::RequestReceipt { session_id: session.clone(), request_id }; execute(s, headers, tenant, node, session, req, None).await
}
pub(super) async fn interrupt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session)): Path<(String,String,String)>, headers: HeaderMap, Json(body): Json<InterruptBody>) -> Response {
    if !crate::human_client::origin(&headers, &s.origins) { return error(E::Forbidden); }
    if !valid_id(&body.request_id) || !valid_id(&body.interrupt_operation_id) || body.request_id == body.interrupt_operation_id { return error(E::Invalid); }
    let id = body.interrupt_operation_id.clone(); let req = NodeSessionRequest::Interrupt { session_id: session.clone(), request_id: body.request_id, interrupt_operation_id: id.clone() }; execute(s, headers, tenant, node, session, req, Some(("interruptOperationId", id))).await
}
pub(super) async fn interrupt_receipt<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(State(s): State<Arc<StreamState<S, A>>>, Path((tenant, node, session, operation_id)): Path<(String,String,String,String)>, headers: HeaderMap) -> Response {
    if !valid_id(&operation_id) { return error(E::Invalid); } let req = NodeSessionRequest::InterruptReceipt { session_id: session.clone(), interrupt_operation_id: operation_id }; execute(s, headers, tenant, node, session, req, None).await
}
