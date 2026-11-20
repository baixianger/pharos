mod daemon_proxy;
mod recorded;
mod stdio;

pub use daemon_proxy::DaemonProxyAppServer;
pub use recorded::{RecordedAppServer, RecordedRequest};
pub use stdio::StdioAppServer;

use crate::error::AdapterError;
use serde_json::Value;
use std::collections::VecDeque;

/// Low-level Codex App Server JSON-RPC transport.
pub trait AppServerTransport: Send {
    fn request(&mut self, id: Value, method: &str, params: Value) -> Result<Value, AdapterError>;

    fn take_notifications(&mut self) -> Vec<Value>;

    /// Raw server→client requests deferred for a human answer:
    /// `(native_id, method, params)`.
    fn take_native_question_frames(&mut self) -> Vec<(Value, String, Value)> {
        Vec::new()
    }

    /// Write a fully-mapped reply for a deferred server request.
    fn write_native_reply(&mut self, _reply: &Value) -> Result<(), AdapterError> {
        Err(AdapterError::new(
            "transport does not support deferred server requests",
        ))
    }

    fn close(&mut self);
}

/// Concrete transport handle (avoids `dyn` + generic-method issues).
pub enum CodexTransport {
    Stdio(StdioAppServer),
    DaemonProxy(DaemonProxyAppServer),
    /// Scripted in-memory transport for recorded-event tests (no live service).
    Recorded(RecordedAppServer),
}

impl CodexTransport {
    pub fn recorded(server: RecordedAppServer) -> Self {
        Self::Recorded(server)
    }

    /// Scripted transport accessor for assertions in tests.
    pub fn as_recorded(&self) -> Option<&RecordedAppServer> {
        match self {
            Self::Recorded(server) => Some(server),
            _ => None,
        }
    }
}

impl AppServerTransport for CodexTransport {
    fn request(&mut self, id: Value, method: &str, params: Value) -> Result<Value, AdapterError> {
        match self {
            Self::Stdio(inner) => inner.request(id, method, params),
            Self::DaemonProxy(inner) => inner.request(id, method, params),
            Self::Recorded(inner) => inner.request(id, method, params),
        }
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        match self {
            Self::Stdio(inner) => inner.take_notifications(),
            Self::DaemonProxy(inner) => inner.take_notifications(),
            Self::Recorded(inner) => inner.take_notifications(),
        }
    }

    fn take_native_question_frames(&mut self) -> Vec<(Value, String, Value)> {
        match self {
            Self::Stdio(inner) => inner.take_native_question_frames(),
            Self::Recorded(inner) => inner.take_native_question_frames(),
            Self::DaemonProxy(_) => Vec::new(),
        }
    }

    fn write_native_reply(&mut self, reply: &Value) -> Result<(), AdapterError> {
        match self {
            Self::Stdio(inner) => inner.write_native_reply(reply),
            Self::DaemonProxy(_) | Self::Recorded(_) => Err(AdapterError::new(
                "this Codex transport does not support deferred server requests",
            )),
        }
    }

    fn close(&mut self) {
        match self {
            Self::Stdio(inner) => inner.close(),
            Self::DaemonProxy(inner) => inner.close(),
            Self::Recorded(inner) => inner.close(),
        }
    }
}

pub(crate) const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

pub(crate) fn capture_notification_into(
    queue: &mut VecDeque<Value>,
    message: &Value,
    limit: usize,
) {
    if message.get("method").and_then(Value::as_str).is_none() || message.get("id").is_some() {
        return;
    }
    if queue.len() == limit {
        let _ = queue.pop_front();
    }
    queue.push_back(message.clone());
}

pub(crate) fn response_result(
    message: &Value,
    expected_id: &Value,
) -> Result<Option<Value>, AdapterError> {
    if message.get("id") != Some(expected_id) {
        return Ok(None);
    }
    if let Some(error) = message.get("error") {
        let detail = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(AdapterError::new(detail));
    }
    Ok(Some(message.get("result").cloned().unwrap_or(Value::Null)))
}
