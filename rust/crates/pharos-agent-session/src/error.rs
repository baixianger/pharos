use std::fmt;

use pharos_protocol::session_lifecycle::SessionActivityItem;

/// Typed failure stage for `send_prompt` / transport writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SendFailureStage {
    /// Post-send, partial write, flush error, or unknown stage: frame may have
    /// been delivered/executed, so callers must treat as `uncertain` and never retry.
    #[default]
    UncertainInFlight,
    /// Zero bytes of the frame were written to the transport (proven undelivered).
    PreSendNotDelivered,
}

/// Adapter-local error. Proposed for promotion beside `PharosApiError` in a
/// Phase 0.x contract bump (`SessionAdapter` surface).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError {
    pub message: String,
    pub code: Option<&'static str>,
    pub activity: Vec<SessionActivityItem>,
    /// Typed failure stage (`PreSendNotDelivered` only when 0 bytes left the process).
    pub stage: SendFailureStage,
    /// True only when the adapter proves the failure occurred strictly before
    /// the provider could have accepted the request (0 bytes written).
    pub pre_send: bool,
}

impl AdapterError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            activity: Vec::new(),
            stage: SendFailureStage::UncertainInFlight,
            pre_send: false,
        }
    }

    pub fn with_stage(mut self, stage: SendFailureStage) -> Self {
        self.stage = stage;
        self.pre_send = matches!(stage, SendFailureStage::PreSendNotDelivered);
        self
    }

    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_activity(mut self, activity: Vec<SessionActivityItem>) -> Self {
        self.activity = activity;
        self
    }

    pub fn with_pre_send(mut self, pre_send: bool) -> Self {
        self.pre_send = pre_send;
        self.stage = if pre_send {
            SendFailureStage::PreSendNotDelivered
        } else {
            SendFailureStage::UncertainInFlight
        };
        self
    }

    pub fn is_pre_send(&self) -> bool {
        self.pre_send && matches!(self.stage, SendFailureStage::PreSendNotDelivered)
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
