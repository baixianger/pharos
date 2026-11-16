//! Provider-neutral contracts used by Pharos Session adapters.

pub mod delivery;
pub mod error;
pub mod http_host;
pub mod http_worker;
pub mod session;

pub use delivery::{DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt};
pub use error::{AdapterError, SendFailureStage};
pub use session::{
    InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn,
    TurnOutcome, TurnStatus,
};
