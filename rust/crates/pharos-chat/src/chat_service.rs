use crate::model::*;
use crate::{ChatError, SenderIdentity};

/// Canonical Channel and child Thread surface with explicit conversation scope.
pub trait ChatService: Send + Sync {
    fn create_channel(
        &self,
        title: &str,
        projects: &[String],
        members: &[String],
        key: &str,
    ) -> Result<ChannelSummary, ChatError>;
    fn get_channel(&self, id: &str) -> Result<ChannelSummary, ChatError>;
    fn list_channels(&self) -> Result<Vec<ChannelSummary>, ChatError>;
    fn update_channel(
        &self,
        id: &str,
        title: Option<&str>,
        projects: Option<&[String]>,
    ) -> Result<ChannelSummary, ChatError>;
    fn create_thread(
        &self,
        channel: &str,
        title: &str,
        root: Option<&str>,
        projects: &[String],
        key: &str,
    ) -> Result<ThreadSummary, ChatError>;
    fn get_thread(&self, conversation: &ConversationRef) -> Result<ThreadSummary, ChatError>;
    fn list_threads(&self, channel: &str) -> Result<Vec<ThreadSummary>, ChatError>;
    fn update_thread(
        &self,
        conversation: &ConversationRef,
        title: Option<&str>,
        projects: Option<&[String]>,
        status: Option<&str>,
    ) -> Result<ThreadSummary, ChatError>;
    fn list_messages(
        &self,
        conversation: &ConversationRef,
        limit: Option<u32>,
        since: Option<&str>,
    ) -> Result<Vec<ChatMessage>, ChatError>;
    fn send_message(
        &self,
        conversation: &ConversationRef,
        sender: &SenderIdentity,
        request: SendChatMessageRequest,
    ) -> Result<ChatMessage, ChatError>;
    fn reply_once(
        &self,
        conversation: &ConversationRef,
        request: ReplyChatMessageRequest,
    ) -> Result<ChatMessage, ChatError>;
}
