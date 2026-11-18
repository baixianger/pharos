//! Explicit replies use the shared authenticated HTTP service and its events.
//! This client never opens the replica, enrolls a member, or publishes a turn's
//! ordinary final text. Native provider turn observation remains separate.
use crate::RuntimeError;
use pharos_api::{ChatMessage, ConversationRef, ReplyChatMessageRequest};
use serde_json::Value;
use std::{fs, path::PathBuf, time::Duration};
pub(crate) struct ChatReplyClient {
    data_dir: PathBuf,
}
impl ChatReplyClient {
    pub(crate) fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }
    pub(crate) fn post(
        &self,
        scope: &ConversationRef,
        token: &str,
        body: ReplyChatMessageRequest,
    ) -> Result<Value, RuntimeError> {
        let base = fs::read_to_string(self.data_dir.join("public-base-url")).map_err(|_| {
            RuntimeError::internal(
                "chat service address is unavailable; configure the owning Pharos service",
            )
        })?;
        let mut url = url::Url::parse(base.trim())
            .map_err(|_| RuntimeError::invalid("invalid published chat service address"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(RuntimeError::invalid(
                "chat service address must be HTTP(S) without credentials, query or fragment",
            ));
        }
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| RuntimeError::invalid("invalid chat service path"))?;
            path.pop_if_empty()
                .extend(["api", "v1", "channels", scope.channel_id()]);
            if let Some(thread) = scope.thread_id() {
                path.extend(["threads", thread]);
            }
            path.push("reply");
        }
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(15))
            .build();
        let expected_author = body.as_member.clone();
        let expected_origin = body.message_id.clone();
        let response = agent
            .post(url.as_str())
            .set("x-pharos-member-token", token)
            .send_json(serde_json::to_value(body).expect("chat request"));
        match response {
            Ok(response) => {
                let reply: ChatMessage = response.into_json().map_err(|_| {
                    RuntimeError::internal("invalid chat reply response; outcome unconfirmed")
                })?;
                if reply.conversation != *scope
                    || reply.sender_id != expected_author
                    || reply.reply_to.as_ref().map(|r| r.message_id.as_str())
                        != expected_origin.as_deref()
                {
                    return Err(RuntimeError::internal(
                        "chat reply response has a different destination or author; outcome unconfirmed",
                    ));
                }
                Ok(serde_json::to_value(reply).expect("canonical chat reply"))
            }
            Err(ureq::Error::Status(code, response)) => {
                let body = response.into_json::<Value>().unwrap_or(Value::Null);
                let code_name = body["error"]["code"].as_str().unwrap_or("requestRejected");
                Err(RuntimeError::invalid(format!(
                    "chat reply rejected: HTTP {code} {code_name}"
                )))
            }
            Err(_) => Err(RuntimeError::internal(
                "chat service transport failed; reply outcome is unconfirmed, retry only the same scoped identity",
            )),
        }
    }
}
