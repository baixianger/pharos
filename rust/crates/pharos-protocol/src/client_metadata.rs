//! Reserved client/target presentation contracts. No runtime routing or tool changes.
//! Client claims never establish identity and must not enter agent context as raw IDs.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientKind {
    Web,
    Ios,
    Android,
    Desktop,
    Cli,
}

/// Untrusted message metadata; the Server must validate/bound display text before use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageClientMetadata {
    pub client_kind: ClientKind,
    pub device_display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untrusted_client_id: Option<String>,
}

/// Server-only identity slots. Intentionally not deserializable from client input.
/// Verification and persistence are reserved; no claimed ID is promoted by this contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedClientMetadata {
    pub verified_client_id: String,
    pub verified_device_id: Option<String>,
}

/// Presentation slot alongside the existing execution authorization fields.
/// This reserve does not change dispatch_task or operate_desktop arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionTargetPresentation {
    pub node_id: String,
    pub grant_id: String,
    pub revision: i64,
    pub allowed_operations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn client_slots_do_not_accept_verified_identity() {
        for kind in ["web", "ios", "android", "desktop", "cli"] {
            let mut v = json!({"clientKind":kind,"deviceDisplayName":"My device","untrustedClientId":"claim"});
            assert!(serde_json::from_value::<MessageClientMetadata>(v.clone()).is_ok());
            v["verifiedClientId"] = json!("claim");
            assert!(serde_json::from_value::<MessageClientMetadata>(v).is_err());
        }
    }
    #[test]
    fn target_reserve_retains_authorization_fields() {
        let v = json!({"nodeId":"node","grantId":"grant","revision":2,"allowedOperations":["session.send"],"displayName":"My Mac"});
        let target: ExecutionTargetPresentation = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(target).unwrap(), v);
    }
}
