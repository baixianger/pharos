//! Explicit Grokbot chat replies; webhook wake payloads are typed and ID-only.
//! The old independent native queue/pending scheduler is retired. Actual wake
//! delivery requires a supported owner-host Sessions adapter; none is invented.
mod bridge;
mod runtime;
mod webhook;
pub use bridge::reply_chat;
pub use pharos_protocol::grokbot::{AGENT_KIND, DISPLAY_NICK, MEMBER_ID, REPLY_TIMEOUT_SECS};
pub use runtime::{RuntimeClient, RuntimeError};
pub use webhook::{
    NotifyResult, WebhookConfig, default_webhook_env_path, load_webhook_config, notify_chat_mention,
};
