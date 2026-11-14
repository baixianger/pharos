use pharos_protocol::session_lifecycle::SessionActivityItem;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("{0}")]
    Message(String),
    #[error("adapter: {0}")]
    Adapter(String),
    #[error("unsupported operation `{operation}`: {message}")]
    UnsupportedOperation { operation: String, message: String },
    #[error("session `{session_id}` still has active work: {message}")]
    SessionActive {
        session_id: String,
        message: String,
        activity: Vec<SessionActivityItem>,
    },
    #[error("idempotency conflict: {0}")]
    IdempotencyConflict(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("storage failed: {0}")]
    Storage(String),
    #[error("goals: {0}")]
    Goals(#[from] pharos_goals::GoalsError),
    #[error("hitl: {0}")]
    Hitl(#[from] pharos_hitl::HitlError),
}

impl SessionError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }
}
