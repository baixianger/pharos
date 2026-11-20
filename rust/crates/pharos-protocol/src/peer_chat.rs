//! Scope-exact member operations, never a general HTTP or Runtime tunnel.
use crate::chat::{ConversationRef, ReplyChatMessageRequest, ThreadContextQuery};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
pub const CAPABILITY: &str = "host-chat-member-v1";
pub const WAKE_STAGE_CAPABILITY: &str = "host-chat-wake-stage-v1";
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MemberCapability(String);
impl MemberCapability {
    pub fn new(value: String) -> Result<Self, &'static str> {
        let value = Self(value);
        value.validate()?;
        Ok(value)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn validate(&self) -> Result<(), &'static str> {
        if self.0.trim().is_empty() || self.0.len() > 8192 || self.0.chars().any(char::is_control) {
            Err("invalid scoped capability")
        } else {
            Ok(())
        }
    }
}
impl fmt::Debug for MemberCapability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemberCapability(<redacted>)")
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PeerChatOperation {
    Describe {},
    /// Reversible staging only. Provider execution uses durable Session actions.
    PrepareWake {
        source_device_id: String,
        session_id: String,
        member_id: String,
        message_id: String,
        binding_version: u64,
        retry_token: String,
    },
    Messages {
        limit: Option<u32>,
        since: Option<String>,
    },
    Context {
        query: ThreadContextQuery,
    },
    Reply {
        request: ReplyChatMessageRequest,
    },
}
impl PeerChatOperation {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Describe {} => "describe",
            Self::PrepareWake { .. } => "prepareWake",
            Self::Messages { .. } => "messages",
            Self::Context { .. } => "context",
            Self::Reply { .. } => "reply",
        }
    }
}
impl fmt::Debug for PeerChatOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerChatRequest {
    pub payload_version: u32,
    pub host_device_id: String,
    pub conversation: ConversationRef,
    pub capability: MemberCapability,
    pub operation: PeerChatOperation,
}
impl PeerChatRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.payload_version != 1 {
            return Err("unsupported scoped Chat version");
        }
        for id in [
            &self.host_device_id,
            self.conversation.channel_id(),
            self.conversation.id(),
        ] {
            if id.is_empty() || id.len() > 512 || id.chars().any(char::is_control) {
                return Err("invalid scoped Chat identity");
            }
        }
        if let PeerChatOperation::PrepareWake {
            source_device_id,
            session_id,
            member_id,
            message_id,
            binding_version,
            retry_token,
        } = &self.operation
        {
            if *binding_version == 0 || session_id.starts_with("peer:") {
                return Err("invalid wake staging identity");
            }
            for id in [
                source_device_id,
                session_id,
                member_id,
                message_id,
                retry_token,
            ] {
                if id.trim().is_empty() || id.len() > 512 || id.chars().any(char::is_control) {
                    return Err("invalid wake staging identity");
                }
            }
        }
        self.capability.validate()?;
        Ok(())
    }
}
impl fmt::Debug for PeerChatRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerChatRequest")
            .field("owner", &self.host_device_id)
            .field("scope", &self.conversation)
            .field("operation", &self.operation.kind())
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerChatResponse {
    pub payload_version: u32,
    pub host_device_id: String,
    pub conversation: ConversationRef,
    /// Domain result uses the same status/data envelope as the existing API.
    pub status: u16,
    pub data: Value,
}
impl PeerChatResponse {
    pub fn validate_for(&self, r: &PeerChatRequest) -> Result<(), &'static str> {
        if self.payload_version != 1
            || self.host_device_id != r.host_device_id
            || self.conversation != r.conversation
            || !(200..=599).contains(&self.status)
            || (300..400).contains(&self.status)
        {
            Err("scoped Chat response mismatch")
        } else {
            Ok(())
        }
    }
}
impl fmt::Debug for PeerChatResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerChatResponse")
            .field("owner", &self.host_device_id)
            .field("scope", &self.conversation)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> PeerChatRequest {
        PeerChatRequest {
            payload_version: 1,
            host_device_id: "owner".into(),
            conversation: ConversationRef::thread("channel", "thread"),
            capability: MemberCapability::new("fixture-capability".into()).unwrap(),
            operation: PeerChatOperation::Reply {
                request: ReplyChatMessageRequest {
                    as_member: "agent".into(),
                    text: "PRIVATE_BODY".into(),
                    message_id: None,
                    target_member_ids: vec![],
                    idempotency_key: Some("key".into()),
                },
            },
        }
    }
    #[test]
    fn debug_redacts_capability_and_message_and_wire_remains_roundtrippable() {
        let r = request();
        let debug = format!("{r:?} {:?} {:?}", r.capability, r.operation);
        assert!(!debug.contains("fixture-capability") && !debug.contains("PRIVATE_BODY"));
        let decoded: PeerChatRequest =
            serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        decoded.validate().unwrap();
        assert_eq!(decoded.capability.as_str(), r.capability.as_str());
    }
    #[test]
    fn response_identity_status_and_request_version_are_checked() {
        let r = request();
        let response = PeerChatResponse {
            payload_version: 1,
            host_device_id: r.host_device_id.clone(),
            conversation: r.conversation.clone(),
            status: 200,
            data: Value::Null,
        };
        response.validate_for(&r).unwrap();
        let mut wrong = response.clone();
        wrong.host_device_id = "other".into();
        assert!(wrong.validate_for(&r).is_err());
        let mut wrong = response.clone();
        wrong.conversation = ConversationRef::thread("channel", "sibling");
        assert!(wrong.validate_for(&r).is_err());
        for status in [0, 199, 300, 307, 600] {
            let mut wrong = response.clone();
            wrong.status = status;
            assert!(wrong.validate_for(&r).is_err());
        }
        let mut wrong = r;
        wrong.payload_version = 2;
        assert!(wrong.validate().is_err());
    }
    #[test]
    fn closed_operations_reject_unknown_fields_and_capabilities_are_bounded() {
        assert!(
            serde_json::from_value::<PeerChatOperation>(
                serde_json::json!({"type":"describe","url":"http://untrusted"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<PeerChatOperation>(serde_json::json!({"type":"admin"}))
                .is_err()
        );
        for bad in [
            String::new(),
            " ".into(),
            "token\n".into(),
            "x".repeat(8193),
        ] {
            assert!(MemberCapability::new(bad).is_err());
        }
    }
    #[test]
    fn wake_staging_is_bounded_and_redacted() {
        let mut value = request();
        value.operation = PeerChatOperation::PrepareWake {
            source_device_id: "source".into(),
            session_id: "session".into(),
            member_id: "agent".into(),
            message_id: "message".into(),
            binding_version: 1,
            retry_token: "attempt".into(),
        };
        value.validate().unwrap();
        assert!(!format!("{value:?}").contains("fixture-capability"));
        if let PeerChatOperation::PrepareWake { session_id, .. } = &mut value.operation {
            *session_id = "peer:another:session".into();
        }
        assert!(value.validate().is_err());
        if let PeerChatOperation::PrepareWake {
            session_id,
            binding_version,
            ..
        } = &mut value.operation
        {
            *session_id = "session".into();
            *binding_version = 0;
        }
        assert!(value.validate().is_err());
        if let PeerChatOperation::PrepareWake {
            binding_version,
            retry_token,
            ..
        } = &mut value.operation
        {
            *binding_version = 1;
            *retry_token = "x".repeat(513);
        }
        assert!(value.validate().is_err());
    }
}
