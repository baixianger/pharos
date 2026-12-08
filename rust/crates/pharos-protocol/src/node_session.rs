//! Interactive session requests carried only by the authenticated Node stream.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum NodeSessionRequest {
    Send { session_id: String, request_id: String, text: String },
    History { session_id: String },
    HistoryPage { session_id: String, cursor: Option<String>, limit: u32 },
    Interactions { session_id: String },
    Config { session_id: String },
    SetConfig { session_id: String, patch: serde_json::Value },
    DeliveryOptions { session_id: String },
    SendDormant { session_id: String, request_id: String, text: String },
    SendNativeQueue { session_id: String, request_id: String, text: String },
    NativeQueueReceipt { session_id: String, request_id: String },
    Progress { session_id: String },
    RequestReceipt { session_id: String, request_id: String },
    Interrupt { session_id: String, request_id: String, interrupt_operation_id: String },
    InterruptReceipt { session_id: String, interrupt_operation_id: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn correlated_interrupt_retains_both_ids_and_rejects_extra_fields() {
        let value = json!({"action":"interrupt","sessionId":"s","requestId":"send-1","interruptOperationId":"stop-1"});
        let request: NodeSessionRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), value);
        let mut bad = value;
        bad["unrelated"] = json!(true);
        assert!(serde_json::from_value::<NodeSessionRequest>(bad).is_err());
    }
}
