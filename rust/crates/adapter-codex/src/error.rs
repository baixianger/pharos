use std::fmt;

use pharos_protocol::session_lifecycle::SessionActivityItem;

/// Adapter-local error. Proposed for promotion beside `PharosApiError` in a
/// Phase 0.x contract bump (`SessionAdapter` surface).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError {
    pub message: String,
    pub code: Option<&'static str>,
    pub activity: Vec<SessionActivityItem>,
}

impl AdapterError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            activity: Vec::new(),
        }
    }

    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_activity(mut self, activity: Vec<SessionActivityItem>) -> Self {
        self.activity = activity;
        self
    }
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AdapterError {}

impl From<String> for AdapterError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for AdapterError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}
