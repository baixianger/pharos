//! Narrow owner endpoint adapter for interactive session requests.
use super::*;
use pharos_protocol::node_session::NodeSessionRequest;

pub(super) enum OwnerFailure { Denied, Refused(NodeStreamErrorCode), Unknown, HistoryUnsupported }

fn unsupported_history_error(status: u16, bytes: &[u8]) -> bool {
    status == 502 && bytes.len() <= 4096 && serde_json::from_slice::<Value>(bytes).ok()
        .and_then(|v| v.get("error")?.get("code")?.as_str().map(str::to_owned))
        .as_deref() == Some("unsupportedOperation")
}

fn get_history(owner: &OwnerEndpoint, path: &[&str], query: &[(&str, String)]) -> Result<Value, OwnerFailure> {
    let raw = private_read(&owner.token_file, true).map_err(|_| OwnerFailure::Unknown)?;
    let token = std::str::from_utf8(&raw).map_err(|_| OwnerFailure::Unknown)?.trim();
    if token.is_empty() || token.contains(['\r', '\n']) { return Err(OwnerFailure::Unknown); }
    let mut url = owner.base.clone();
    url.path_segments_mut().map_err(|_| OwnerFailure::Unknown)?.pop_if_empty().extend(path);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
    }
    let response = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(60)).build()
        .get(url.as_str()).set("Authorization", &format!("Bearer {token}")).call();
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let mut bytes = Vec::new();
            response.into_reader().take(4097).read_to_end(&mut bytes).map_err(|_| OwnerFailure::Unknown)?;
            return Err(if unsupported_history_error(status, &bytes) { OwnerFailure::HistoryUnsupported } else { OwnerFailure::Unknown });
        }
        Err(_) => return Err(OwnerFailure::Unknown),
    };
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_FRAME_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| OwnerFailure::Unknown)?;
    if bytes.len() > MAX_FRAME_BYTES { return Err(OwnerFailure::Unknown); }
    serde_json::from_slice(&bytes).map_err(|_| OwnerFailure::Unknown)
}

// Only authentication/authorization denials are known to precede the owner
// handler. Other HTTP failures may follow durable admission and are uncertain.
pub(super) fn post_owner(owner: &OwnerEndpoint, path: &[&str], body: Value) -> Result<Value, OwnerFailure> {
    let raw = private_read(&owner.token_file, true).map_err(|_| OwnerFailure::Denied)?;
    let token = std::str::from_utf8(&raw).map_err(|_| OwnerFailure::Denied)?.trim();
    if token.is_empty() || token.contains(['\r', '\n']) { return Err(OwnerFailure::Denied); }
    let mut url = owner.base.clone();
    url.path_segments_mut().map_err(|_| OwnerFailure::Denied)?.pop_if_empty().extend(path);
    let response = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(60)).build()
        .post(url.as_str()).set("Authorization", &format!("Bearer {token}")).send_json(body);
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(401 | 403, _)) => return Err(OwnerFailure::Denied),
        // Any HTTP failure may still carry a pre-dispatch refusal code.
        Err(ureq::Error::Status(_, response)) => {
            // A refusal that names a pre-dispatch cause is definite: nothing ran.
            // Anything else may follow durable admission and stays uncertain.
            let mut bytes = Vec::new();
            let _ = response.into_reader().take(4097).read_to_end(&mut bytes);
            let code = serde_json::from_slice::<Value>(&bytes).ok()
                .and_then(|value| value.get("error")?.get("code")?.as_str().map(str::to_owned));
            return Err(match code.as_deref() {
                Some("unsupportedOperation") => OwnerFailure::Refused(NodeStreamErrorCode::CapabilityDisabled),
                Some("invalidRequest" | "sessionNotFound" | "notFound") => OwnerFailure::Refused(NodeStreamErrorCode::InvalidRequest),
                _ => OwnerFailure::Unknown,
            });
        }
        Err(_) => return Err(OwnerFailure::Unknown),
    };
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_FRAME_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| OwnerFailure::Unknown)?;
    if bytes.len() > MAX_FRAME_BYTES { return Err(OwnerFailure::Unknown); }
    serde_json::from_slice(&bytes).map_err(|_| OwnerFailure::Unknown)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(|c| c.is_control() || matches!(c, '/' | '\\')) && id != "." && id != ".."
}

pub(super) fn execute(policy: &CapabilityPolicy, audit: &AuditLog, owner: Option<&OwnerEndpoint>, operation_id: &str, payload: &Value) -> NodeStreamClientFrame {
    let request: NodeSessionRequest = match serde_json::from_value(payload.clone()) {
        Ok(request) => request,
        Err(_) => return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session request"),
    };
    let (session, method, suffix, body, query): (&String, &str, Vec<&str>, Option<Value>, Vec<(&str, String)>) = match &request {
        NodeSessionRequest::Send { session_id, request_id, text } if valid_id(request_id) && !text.trim().is_empty() && text.len() <= 256 * 1024 => (session_id, "POST", vec!["messages"], Some(json!({"requestId": request_id, "text": text})), Vec::new()),
        NodeSessionRequest::History { session_id } => (session_id, "GET", vec!["history"], None, Vec::new()),
        NodeSessionRequest::HistoryPage { session_id, cursor, limit } if (1..=200).contains(limit) && cursor.as_deref().is_none_or(|c| !c.is_empty() && c.len() <= 512) => {
            let mut query = vec![("limit", limit.to_string())];
            if let Some(cursor) = cursor { query.push(("cursor", cursor.clone())); }
            (session_id, "GET", vec!["history-page"], None, query)
        }
        NodeSessionRequest::DeliveryOptions { session_id } => (session_id, "GET", vec!["delivery-options"], None, Vec::new()),
        NodeSessionRequest::SendDormant { session_id, request_id, text } if valid_id(request_id) && !text.trim().is_empty() && text.len() <= 256 * 1024 => (session_id, "POST", vec!["messages", "live"], Some(json!({"requestId": request_id, "text": text, "resumeSourceBound": true})), Vec::new()),
        NodeSessionRequest::SendNativeQueue { session_id, request_id, text } if valid_id(request_id) && !text.trim().is_empty() && text.len() <= 256 * 1024 => (session_id, "POST", vec!["queue", "native"], Some(json!({"requestId": request_id, "text": text})), Vec::new()),
        NodeSessionRequest::NativeQueueReceipt { session_id, request_id } if valid_id(request_id) => (session_id, "GET", vec!["queue", "native", "requests", request_id.as_str()], None, Vec::new()),
        NodeSessionRequest::Progress { session_id } => (session_id, "GET", vec!["progress"], None, Vec::new()),
        NodeSessionRequest::Interactions { session_id } => (session_id, "GET", vec!["interactions"], None, Vec::new()),
        NodeSessionRequest::Config { session_id } => (session_id, "GET", vec!["config"], None, Vec::new()),
        NodeSessionRequest::SetConfig { session_id, patch } if patch.as_object().is_some_and(|o| o.len() <= 32) && serde_json::to_vec(patch).map_or(false, |v| v.len() <= 64 * 1024) => (session_id, "PATCH", vec!["config"], Some(patch.clone()), Vec::new()),
        NodeSessionRequest::RequestReceipt { session_id, request_id } if valid_id(request_id) => (session_id, "GET", vec!["requests", request_id.as_str()], None, Vec::new()),
        NodeSessionRequest::Interrupt { session_id, request_id, interrupt_operation_id } if valid_id(request_id) && valid_id(interrupt_operation_id) && request_id != interrupt_operation_id => (session_id, "POST", vec!["interrupt-request"], Some(json!({"requestId": request_id, "interruptOperationId": interrupt_operation_id})), Vec::new()),
        NodeSessionRequest::InterruptReceipt { session_id, interrupt_operation_id } if valid_id(interrupt_operation_id) => (session_id, "GET", vec!["interrupt-operations", interrupt_operation_id.as_str()], None, Vec::new()),
        _ => return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid request identity"),
    };
    if !valid_id(session) { return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session identity"); }
    if !policy.allows(Capability::SessionChat) { return error_receipt(operation_id, NodeStreamErrorCode::CapabilityDisabled, "capability session.chat is disabled"); }
    if audit.record(&AuditEvent { actor: operation_id, capability: Capability::SessionChat.as_str(), subject: session, decision: Decision::Allowed, reason: None }).is_err() {
        return error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "audit log write failed");
    }
    let Some(owner) = owner else { return error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "node daemon not configured"); };
    let mut path = vec!["api", "v1", "sessions", session.as_str()];
    path.extend(suffix);
    let result = if method == "POST" { post_owner(owner, &path, body.expect("POST has a body")) } else if matches!(request, NodeSessionRequest::History { .. } | NodeSessionRequest::HistoryPage { .. }) { get_history(owner, &path, &query) } else { call_owner_json(owner, method, &path, body).map_err(|_| OwnerFailure::Unknown) };
    match result {
        Ok(value) if serde_json::to_vec(&value).map_or(false, |v| v.len() <= MAX_FRAME_BYTES - 4096) => ok_receipt(operation_id, value),
        Ok(_) if method == "POST" => error_receipt(operation_id, NodeStreamErrorCode::OutcomeUnknown, "owner response too large; look up the original receipt"),
        Ok(_) => error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "owner response too large"),
        Err(OwnerFailure::Refused(code)) => error_receipt(operation_id, code, "owner refused the request before execution"),
        Err(OwnerFailure::Denied) => error_receipt(operation_id, NodeStreamErrorCode::OwnerDenied, "owner denied the request before execution"),
        // Keep the existing wire enum: old Servers still decode this receipt.
        // Only a new Server interprets this fixed, non-sensitive history marker.
        Err(OwnerFailure::HistoryUnsupported) => error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "historyUnsupported"),
        Err(OwnerFailure::Unknown) if method == "POST" => error_receipt(operation_id, NodeStreamErrorCode::OutcomeUnknown, "owner outcome unknown; look up the original receipt"),
        Err(_) => error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "owner read failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_is_bounded_and_cannot_escape_the_session_path() {
        assert!(valid_id("request-123"));
        for value in ["", "../other", "a\\b", "a\nb"] { assert!(!valid_id(value)); }
        assert!(!valid_id(&"x".repeat(129)));
    }
    #[test]
    fn history_error_classification_is_bounded_and_does_not_expose_message() {
        let actual = br#"{"error":{"code":"unsupportedOperation","message":"private","field":"history"},"contractsVersion":"0.6.0"}"#;
        assert!(unsupported_history_error(502, actual));
        assert!(!unsupported_history_error(403, actual));
        assert!(!unsupported_history_error(502, br#"{"error":{"code":"executionFailed","message":"unsupportedOperation"}}"#));
        assert!(!unsupported_history_error(502, br#"{"error":{"code":"unsupportedOperation"}} garbage"#));
        let huge = format!("{{\"error\":{{\"code\":\"unsupportedOperation\",\"message\":\"{}\"}}}}", "x".repeat(4096));
        assert!(!unsupported_history_error(502, huge.as_bytes()));
    }
}
