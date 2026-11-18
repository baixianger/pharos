//! HTTP facade over the actual shared durable core.
use super::chat;
use crate::{AppState, error::ApiResult};
use pharos_api::{ChatMessage, ConversationRef, ReplyChatMessageRequest, SendChatMessageRequest};
use pharos_chat::{ChatService, SenderIdentity};
pub struct RealChatService<'a> {
    state: &'a AppState,
}
impl<'a> RealChatService<'a> {
    pub fn new(state: &'a AppState) -> Self {
        Self { state }
    }
    pub fn send_owner(
        &self,
        scope: &ConversationRef,
        request: SendChatMessageRequest,
    ) -> ApiResult<ChatMessage> {
        let message = chat::store(self.state)?
            .send_message(
                scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                request,
            )
            .map_err(chat::map_chat_error)?;
        crate::chat_operations::publish_receipts(self.state, scope);
        chat::publish_message(self.state, &message);
        chat::publish_scope(self.state, scope);
        chat::dispatch_pending(self.state, scope, &message.id);
        Ok(message)
    }
    pub fn reply_owner(
        &self,
        scope: &ConversationRef,
        request: ReplyChatMessageRequest,
    ) -> ApiResult<ChatMessage> {
        if request.as_member != "human" {
            return Err(chat::forbidden_member(
                "Agent replies require a scope-exact member capability",
            ));
        }
        let message = chat::store(self.state)?
            .reply_once(scope, request)
            .map_err(chat::map_chat_error)?;
        crate::chat_operations::publish_receipts(self.state, scope);
        chat::publish_message(self.state, &message);
        chat::publish_scope(self.state, scope);
        chat::dispatch_pending(self.state, scope, &message.id);
        Ok(message)
    }
    pub fn send_member(
        &self,
        scope: &ConversationRef,
        token: &str,
        request: SendChatMessageRequest,
    ) -> ApiResult<ChatMessage> {
        let message = chat::store(self.state)?
            .send_with_member_capability(scope, token, request)
            .map_err(chat::map_chat_error)?;
        crate::chat_operations::publish_receipts(self.state, scope);
        chat::publish_message(self.state, &message);
        chat::publish_scope(self.state, scope);
        chat::dispatch_pending(self.state, scope, &message.id);
        Ok(message)
    }
    pub fn reply_member(
        &self,
        scope: &ConversationRef,
        token: &str,
        request: ReplyChatMessageRequest,
    ) -> ApiResult<ChatMessage> {
        let message = chat::store(self.state)?
            .reply_with_member_capability(scope, token, request)
            .map_err(chat::map_chat_error)?;
        crate::chat_operations::publish_receipts(self.state, scope);
        chat::publish_message(self.state, &message);
        chat::publish_scope(self.state, scope);
        chat::dispatch_pending(self.state, scope, &message.id);
        Ok(message)
    }
}
