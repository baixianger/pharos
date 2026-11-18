//! Canonical Channel/main and true child Thread collaboration core.
//! One SQLite store and delivery engine; HTTP, mesh and provider transport live outside this crate.

mod authorization;
mod chat_service;
mod chat_store;
mod context;
mod operations;
mod projects;
mod scoped_delivery;
pub use authorization::ChatMemberCapability;
mod delivery;
mod error;
mod hooks;
pub use hooks::ChatHookContext;
pub mod model;
mod reply;
mod service;
mod store;
pub use chat_service::ChatService;
pub use model::{
    ChannelSummary, ChatMessage, ChatReceiptState, ChatReplyRef, ConversationRef,
    ReplyChatMessageRequest, SendChatMessageRequest,
};

pub use delivery::{
    AutoChainRecord, AutomaticDeliveryAdmission, AutomaticDeliveryAdmissionState,
    ChannelGitHubRepoRecord, ChatMemberBindingRecord, ChatSuperAgentConfig, DEFAULT_MAX_AUTO_HOPS,
    LegacyChannelBinding, MemberEnrollment, MemberSessionTarget, SendWithDeliveriesResult,
    WakeDeliveryRecord, WakeDeliveryState,
};
pub use error::ChatError;
pub use hooks::HookReceipt;
pub use reply::{REPLY_ONCE_SCOPE_LOCAL, chat_reply_once_id, reply_once_id};
pub use service::SenderIdentity;
pub use store::{
    DEFAULT_HUMAN_MEMBER_ID, DEFAULT_HUMAN_NICK, SqliteChatStore, open_chat_db, resolve_db_path,
};
