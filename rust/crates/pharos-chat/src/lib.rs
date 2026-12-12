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
pub mod blob_store;
pub mod channel_package;
pub mod files_store;
pub mod memory_store;
pub mod s3_blob_store;
mod error;
pub mod guest_channel;
pub mod guest_event_source;
mod guest_discovery_fair;
pub mod guest_human;
mod guest_migration;
mod hooks;
mod hosted_tasks;
pub mod human_requests;
pub mod human_decision_events;
pub use hooks::ChatHookContext;
pub use hosted_tasks::{HostedCommand, HostedGrant, HostedReview, HostedTask, TaskCreateError, TaskDispatchError};
pub mod model;
mod reply;
mod service;
mod store;
pub mod sqlite_maintenance;
pub mod retention;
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

/// A trusted, authenticated Channel actor. The transport must resolve these
/// fields from the live tenant identity/Agent registry; client input is not proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatActor {
    pub kind: ChatActorKind,
    pub actor_id: String,
    pub owner_principal_id: String,
    pub membership_instance: String,
    /// An explicitly registered opaque reference; never a local path or transcript.
    pub session_ref: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatActorKind {
    User,
    Agent,
}

impl ChatActor {
    pub fn member_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let kind = match self.kind {
            ChatActorKind::User => "user",
            ChatActorKind::Agent => "agent",
        };
        let body = serde_json::json!([
            kind,
            self.actor_id,
            self.owner_principal_id,
            self.membership_instance
        ]);
        format!("actor:{:x}", Sha256::digest(body.to_string().as_bytes()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostedAuthorOrigin {
    Local,
    Guest { home_tenant_id: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedMessageAuthor {
    pub origin: HostedAuthorOrigin,
    pub kind: ChatActorKind,
    pub actor_id: String,
    pub owner_principal_id: String,
    pub session_ref: Option<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct HostedMessage {
    pub message: ChatMessage,
    pub author: HostedMessageAuthor,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedMember {
    pub kind: ChatActorKind,
    pub actor_id: String,
    pub owner_principal_id: String,
    pub membership_instance: String,
    pub session_ref: Option<String>,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedEvent {
    pub sequence: i64,
    pub channel_id: String,
    pub kind: String,
    pub entity_id: String,
}

#[cfg(test)]
mod guest_cross_host_test;
