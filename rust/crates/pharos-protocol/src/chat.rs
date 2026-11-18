//! Stable conversation destinations shared by API, core and replica.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConversationRef {
    Channel {
        channel_id: String,
    },
    Thread {
        channel_id: String,
        thread_id: String,
    },
}
impl ConversationRef {
    pub fn channel(id: impl Into<String>) -> Self {
        Self::Channel {
            channel_id: id.into(),
        }
    }
    pub fn thread(channel: impl Into<String>, id: impl Into<String>) -> Self {
        Self::Thread {
            channel_id: channel.into(),
            thread_id: id.into(),
        }
    }
    pub fn channel_id(&self) -> &str {
        match self {
            Self::Channel { channel_id } | Self::Thread { channel_id, .. } => channel_id,
        }
    }
    pub fn id(&self) -> &str {
        match self {
            Self::Channel { channel_id } => channel_id,
            Self::Thread { thread_id, .. } => thread_id,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Channel { .. } => "channel",
            Self::Thread { .. } => "thread",
        }
    }
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Channel { .. } => None,
            Self::Thread { thread_id, .. } => Some(thread_id),
        }
    }
}
