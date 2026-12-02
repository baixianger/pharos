//! Outbound WSS Execution Node stream & capability policy wire contracts (ADR-0008 / ADR-0009).

use crate::session_intent::{MachineProjectsSnapshot, MachineUsageSnapshot};
use serde::{Deserialize, Serialize};

/// Protocol version carried in `Hello`.
pub const NODE_STREAM_PROTOCOL_VERSION: u32 = 2;

/// Granular Node execution capabilities enforced locally by the Node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum NodeCapability {
    #[serde(rename = "fs.browse")]
    FsBrowse,
    #[serde(rename = "project.create")]
    ProjectCreate,
    #[serde(rename = "session.create")]
    SessionCreate,
    #[serde(rename = "session.chat")]
    SessionChat,
    #[serde(rename = "shell.exec")]
    ShellExec,
    #[serde(rename = "desktop.control")]
    DesktopControl,
}

impl NodeCapability {
    pub const ALL: [NodeCapability; 6] = [
        NodeCapability::FsBrowse,
        NodeCapability::ProjectCreate,
        NodeCapability::SessionCreate,
        NodeCapability::SessionChat,
        NodeCapability::ShellExec,
        NodeCapability::DesktopControl,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NodeCapability::FsBrowse => "fs.browse",
            NodeCapability::ProjectCreate => "project.create",
            NodeCapability::SessionCreate => "session.create",
            NodeCapability::SessionChat => "session.chat",
            NodeCapability::ShellExec => "shell.exec",
            NodeCapability::DesktopControl => "desktop.control",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cap| cap.as_str() == raw)
    }
}

/// Advisory policy summary synced from Node to Server; never authoritative for execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeCapabilityPolicySummary {
    pub authorized_roots: Vec<String>,
    pub enabled_capabilities: Vec<NodeCapability>,
    #[serde(default)]
    pub enabled_agents: Vec<String>,
    pub updated_at_ms: i64,
}

/// Typed remote operation kinds dispatched over the Node outbound stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeOperationKind {
    #[serde(rename = "fs.browse")]
    FsBrowse,
    #[serde(rename = "project.create")]
    ProjectCreate,
    #[serde(rename = "session.create")]
    SessionCreate,
    #[serde(rename = "session.chat")]
    SessionChat,
    #[serde(rename = "shell.exec")]
    ShellExec,
    #[serde(rename = "desktop.control")]
    DesktopControl,
    #[serde(rename = "session.send")]
    SessionSend,
    #[serde(rename = "session.cancel")]
    SessionCancel,
    #[serde(rename = "session.relay")]
    SessionRelay,
}

impl NodeOperationKind {
    pub const ALL: [NodeOperationKind; 9] = [
        NodeOperationKind::FsBrowse,
        NodeOperationKind::ProjectCreate,
        NodeOperationKind::SessionCreate,
        NodeOperationKind::SessionChat,
        NodeOperationKind::ShellExec,
        NodeOperationKind::DesktopControl,
        NodeOperationKind::SessionSend,
        NodeOperationKind::SessionCancel,
        NodeOperationKind::SessionRelay,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NodeOperationKind::FsBrowse => "fs.browse",
            NodeOperationKind::ProjectCreate => "project.create",
            NodeOperationKind::SessionCreate => "session.create",
            NodeOperationKind::SessionChat => "session.chat",
            NodeOperationKind::ShellExec => "shell.exec",
            NodeOperationKind::DesktopControl => "desktop.control",
            NodeOperationKind::SessionSend => "session.send",
            NodeOperationKind::SessionCancel => "session.cancel",
            NodeOperationKind::SessionRelay => "session.relay",
        }
    }

    pub fn required_capability(self) -> NodeCapability {
        match self {
            NodeOperationKind::FsBrowse => NodeCapability::FsBrowse,
            NodeOperationKind::ProjectCreate => NodeCapability::ProjectCreate,
            NodeOperationKind::SessionCreate => NodeCapability::SessionCreate,
            NodeOperationKind::SessionChat => NodeCapability::SessionChat,
            NodeOperationKind::ShellExec => NodeCapability::ShellExec,
            NodeOperationKind::DesktopControl => NodeCapability::DesktopControl,
            NodeOperationKind::SessionSend | NodeOperationKind::SessionCancel | NodeOperationKind::SessionRelay => NodeCapability::SessionChat,
        }
    }
}

/// Bounded direct invocation of agent-desktop on the Node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeDesktopControlRequest {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDesktopControlResult {
    pub exit_code: i32,
    pub stdout: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_json: Option<serde_json::Value>,
    pub stderr: String,
    pub duration_ms: u64,
    pub timed_out: bool,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<NodeDesktopArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDesktopArtifact {
    pub path: String,
    pub byte_size: u64,
}

/// Stable error codes returned by the Node and mapped to HTTP status codes by the Server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeStreamErrorCode {
    CapabilityDisabled,
    OutsideAuthorizedRoots,
    NodeOffline,
    InvalidPath,
    InvalidRequest,
    ExecutionFailed,
    /// The owner may have accepted the operation; inspect its original receipt.
    OutcomeUnknown,
    OwnerDenied,
}

impl NodeStreamErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeStreamErrorCode::CapabilityDisabled => "capabilityDisabled",
            NodeStreamErrorCode::OutsideAuthorizedRoots => "outsideAuthorizedRoots",
            NodeStreamErrorCode::NodeOffline => "nodeOffline",
            NodeStreamErrorCode::InvalidPath => "invalidPath",
            NodeStreamErrorCode::InvalidRequest => "invalidRequest",
            NodeStreamErrorCode::ExecutionFailed => "executionFailed",
            NodeStreamErrorCode::OutcomeUnknown => "outcomeUnknown",
            NodeStreamErrorCode::OwnerDenied => "ownerDenied",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandAction { Receipt, CancelControl, CancelReport }

/// Frames sent by the Execution Node to the Server over the outbound WSS stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum NodeStreamClientFrame {
    #[serde(rename_all = "camelCase")]
    SessionEvent { subscription_id: String, session_id: String, seq: u64, event: serde_json::Value },
    #[serde(rename_all = "camelCase")]
    SessionEventClosed { subscription_id: String, session_id: String, reason: String },
    /// Enables durable hosted delivery only after the local worker acquired its journal lock.
    #[serde(rename_all = "camelCase")]
    CommandReady { grant_id: String },
    /// Cancellation control/report RPC; receipts use OperationReceipt.result with
    /// {requestId, commandReceipt: <canonical HTTP receipt body>}.
    #[serde(rename_all = "camelCase")]
    CommandRequest { request_id: String, operation_id: String, action: CommandAction, body: serde_json::Value },
    #[serde(rename_all = "camelCase")]
    Hello {
        protocol_version: u32,
        node_id: String,
        policy_summary: NodeCapabilityPolicySummary,
    },
    #[serde(rename_all = "camelCase")]
    PolicyUpdate {
        policy_summary: NodeCapabilityPolicySummary,
    },
    #[serde(rename_all = "camelCase")]
    OperationAck { operation_id: String },
    #[serde(rename_all = "camelCase")]
    StreamChunk {
        operation_id: String,
        seq: u64,
        stream: String,
        data: String,
    },
    #[serde(rename_all = "camelCase")]
    OperationReceipt {
        operation_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_code: Option<NodeStreamErrorCode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Pong { ts: i64 },
    /// Display-only agent activity (ADR-0016). Never carries prompt/tool payloads.
    /// Server stores latest per `(tenant, node, pharosSessionId)` and may expire to `unknown`.
    #[serde(rename_all = "camelCase")]
    AgentStatus {
        pharos_session_id: String,
        /// Wire ADR-0016 state: `idle|working|waiting_human|offline|unknown`.
        state: String,
        observed_at_ms: i64,
        /// Display-only context fill; omit when unknown. Never used for auth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_used_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_percent: Option<u8>,
    },
    /// Display-only machine usage (hardware + provider quotas). Never secrets.
    /// Server mirrors latest per `(tenant, nodeId)` for the enrolling principal.
    #[serde(rename_all = "camelCase")]
    MachineUsage {
        observed_at_ms: i64,
        snapshot: MachineUsageSnapshot,
    },
    /// Display-only local session inventory page. Never prompt/tool payloads.
    /// `inventory` matches Node `GET /api/v1/machines/{id}/sessions` camelCase body.
    #[serde(rename_all = "camelCase")]
    MachineInventory {
        observed_at_ms: i64,
        inventory: serde_json::Value,
    },
    /// Ordered, bounded pages from one immutable inventory sample.
    #[serde(rename_all = "camelCase")]
    MachineInventoryPage {
        observed_at_ms: i64,
        page_index: u32,
        is_last: bool,
        inventory: serde_json::Value,
    },
    /// Display-only discovered project locations (ADR-0003). Paths and credential-free remotes only.
    #[serde(rename_all = "camelCase")]
    MachineProjects {
        observed_at_ms: i64,
        snapshot: MachineProjectsSnapshot,
    },
}

/// Frames sent by the Server to the Execution Node over the outbound WSS stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum NodeStreamServerFrame {
    #[serde(rename_all = "camelCase")]
    WatchSessionEvents { subscription_id: String, session_id: String },
    #[serde(rename_all = "camelCase")]
    UnwatchSessionEvents { subscription_id: String },
    #[serde(rename_all = "camelCase")]
    CommandResult { request_id: String, result: Option<serde_json::Value> },
    #[serde(rename_all = "camelCase")]
    Welcome { heartbeat_interval_ms: u64 },
    #[serde(rename_all = "camelCase")]
    Dispatch {
        operation_id: String,
        idempotency_key: String,
        kind: NodeOperationKind,
        payload: serde_json::Value,
    },
    /// Confirms durable storage of this exact receipt; stale acknowledgements
    /// must not suppress replay of a later receipt for the same operation.
    #[serde(rename_all = "camelCase")]
    OperationReceiptAck { operation_id: String, receipt: NodeStreamClientFrame },
    #[serde(rename_all = "camelCase")]
    Cancel { operation_id: String },
    #[serde(rename_all = "camelCase")]
    Ping { ts: i64 },
    /// Application-level acknowledgement for one display report.
    #[serde(rename_all = "camelCase")]
    ReportAck {
        report_kind: String,
        report_id: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Ask the Node to push hardware usage on a fast cadence while browsers watch.
    /// `interval_ms` is a hint; Node clamps to ~2–5s. Quota refresh stays slow.
    #[serde(rename_all = "camelCase")]
    WatchMachineUsage { interval_ms: u64 },
    /// Drop back to the slow full-mirror cadence when no browser is watching.
    #[serde(rename_all = "camelCase")]
    UnwatchMachineUsage {},
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn capability_and_operation_kind_exact_wire_strings() {
        let cases = [
            (
                NodeCapability::FsBrowse,
                NodeOperationKind::FsBrowse,
                "fs.browse",
            ),
            (
                NodeCapability::ProjectCreate,
                NodeOperationKind::ProjectCreate,
                "project.create",
            ),
            (
                NodeCapability::SessionCreate,
                NodeOperationKind::SessionCreate,
                "session.create",
            ),
            (
                NodeCapability::SessionChat,
                NodeOperationKind::SessionChat,
                "session.chat",
            ),
            (
                NodeCapability::DesktopControl,
                NodeOperationKind::DesktopControl,
                "desktop.control",
            ),
            (
                NodeCapability::ShellExec,
                NodeOperationKind::ShellExec,
                "shell.exec",
            ),
        ];
        for (cap, kind, expected) in cases {
            assert_eq!(cap.as_str(), expected);
            assert_eq!(kind.as_str(), expected);
            assert_eq!(NodeOperationKind::parse(expected), Some(kind));
            assert_eq!(kind.required_capability(), cap);
            assert_eq!(NodeCapability::parse(expected), Some(cap));
            assert_eq!(serde_json::to_value(cap).unwrap(), json!(expected));
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(expected));
            assert_eq!(
                serde_json::from_value::<NodeCapability>(json!(expected)).unwrap(),
                cap
            );
            assert_eq!(
                serde_json::from_value::<NodeOperationKind>(json!(expected)).unwrap(),
                kind
            );
        }
    }

    #[test]
    fn client_frames_round_trip_and_reject_unknown_fields() {
        let summary = NodeCapabilityPolicySummary {
            authorized_roots: vec!["/work/repo".into()],
            enabled_capabilities: vec![
                NodeCapability::FsBrowse,
                NodeCapability::ProjectCreate,
                NodeCapability::SessionCreate,
                NodeCapability::SessionChat,
            ],
            enabled_agents: vec!["claude".into(), "codex".into()],
            updated_at_ms: 1_700_000_000_000,
        };
        let frames = vec![
            NodeStreamClientFrame::SessionEvent { subscription_id: "sub".into(), session_id: "s".into(), seq: 1, event: json!({"eventType":"sessionResyncRequired", "sessionId":"s"}) },
            NodeStreamClientFrame::SessionEventClosed { subscription_id: "sub".into(), session_id: "s".into(), reason: "closed".into() },
            NodeStreamClientFrame::Hello {
                protocol_version: NODE_STREAM_PROTOCOL_VERSION,
                node_id: "ed25519:abcd".into(),
                policy_summary: summary.clone(),
            },
            NodeStreamClientFrame::PolicyUpdate {
                policy_summary: summary,
            },
            NodeStreamClientFrame::OperationAck {
                operation_id: "op-1".into(),
            },
            NodeStreamClientFrame::StreamChunk {
                operation_id: "op-1".into(),
                seq: 0,
                stream: "stdout".into(),
                data: "hello\n".into(),
            },
            NodeStreamClientFrame::OperationReceipt {
                operation_id: "op-1".into(),
                ok: false,
                result: None,
                error_code: Some(NodeStreamErrorCode::OutsideAuthorizedRoots),
                error_message: Some("outside roots".into()),
            },
            NodeStreamClientFrame::Pong { ts: 12345 },
            NodeStreamClientFrame::AgentStatus {
                pharos_session_id: "sess-1".into(),
                state: "working".into(),
                observed_at_ms: 1_700_000_000_000,
                context_used_tokens: Some(50_000),
                context_window_tokens: Some(200_000),
                context_percent: Some(25),
            },
            NodeStreamClientFrame::MachineUsage {
                observed_at_ms: 1_700_000_000_000,
                snapshot: crate::session_intent::MachineUsageSnapshot {
                    observation: None,
                    machine_id: "n1".into(),
                    display_name: "Desk".into(),
                    reachable: true,
                    updated_at: "2026-11-29T00:00:00Z".into(),
                    providers: vec![],
                    system_metrics: None,
                },
            },
            NodeStreamClientFrame::MachineInventory {
                observed_at_ms: 1_700_000_000_000,
                inventory: json!({"machineId":"n1","inventoryStale":false,"sessions":[]}),
            },
            NodeStreamClientFrame::MachineProjects {
                observed_at_ms: 1_700_000_000_000,
                snapshot: crate::session_intent::MachineProjectsSnapshot {
                    observation: None,
                    machine_id: "n1".into(),
                    projects: vec![crate::session_intent::DiscoveredProject {
                        path: "/work/pharos".into(),
                        name: "pharos".into(),
                        remote_key: Some("github.com/pai/pharos".into()),
                        remote_url: Some("https://github.com/pai/pharos.git".into()),
                        branch: Some("main".into()),
                        kind: "git".into(),
                        session_count: 2,
                        last_active_at: Some("2026-11-29T00:00:00Z".into()),
                        agent_types: vec!["codex".into()],
                    }],
                },
            },
        ];
        for frame in frames {
            let encoded = serde_json::to_string(&frame).unwrap();
            let decoded: NodeStreamClientFrame = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, frame);
        }

        let agent_wire = json!({
            "type": "agentStatus",
            "pharosSessionId": "sess-1",
            "state": "waiting_human",
            "observedAtMs": 42
        });
        assert_eq!(
            serde_json::from_value::<NodeStreamClientFrame>(agent_wire).unwrap(),
            NodeStreamClientFrame::AgentStatus {
                pharos_session_id: "sess-1".into(),
                state: "waiting_human".into(),
                observed_at_ms: 42,
                context_used_tokens: None,
                context_window_tokens: None,
                context_percent: None,
            }
        );
        let bad_agent = json!({
            "type": "agentStatus",
            "pharosSessionId": "sess-1",
            "state": "working",
            "observedAtMs": 1,
            "prompt": "leak"
        });
        assert!(serde_json::from_value::<NodeStreamClientFrame>(bad_agent).is_err());

        let bad_hello = json!({
            "type": "hello",
            "protocolVersion": 1,
            "nodeId": "n1",
            "policySummary": {
                "authorizedRoots": [],
                "enabledCapabilities": [],
                "enabledAgents": [],
                "updatedAtMs": 0,
                "extra": true
            }
        });
        assert!(serde_json::from_value::<NodeStreamClientFrame>(bad_hello).is_err());

        let bad_frame = json!({
            "type": "operationAck",
            "operationId": "op-1",
            "unexpected": 42
        });
        assert!(serde_json::from_value::<NodeStreamClientFrame>(bad_frame).is_err());
    }

    #[test]
    fn server_frames_round_trip_and_reject_unknown_fields() {
        let frames = vec![
            NodeStreamServerFrame::WatchSessionEvents { subscription_id: "sub".into(), session_id: "s".into() },
            NodeStreamServerFrame::UnwatchSessionEvents { subscription_id: "sub".into() },
            NodeStreamServerFrame::Welcome {
                heartbeat_interval_ms: 30_000,
            },
            NodeStreamServerFrame::Dispatch {
                operation_id: "op-42".into(),
                idempotency_key: "idem-42".into(),
                kind: NodeOperationKind::ShellExec,
                payload: json!({"cwd": "/work/repo", "command": "echo hi"}),
            },
            NodeStreamServerFrame::Cancel {
                operation_id: "op-42".into(),
            },
            NodeStreamServerFrame::Ping { ts: 999 },
            NodeStreamServerFrame::WatchMachineUsage { interval_ms: 3_000 },
            NodeStreamServerFrame::UnwatchMachineUsage {},
        ];
        for frame in frames {
            let encoded = serde_json::to_string(&frame).unwrap();
            let decoded: NodeStreamServerFrame = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, frame);
        }
        assert_eq!(
            serde_json::to_value(&NodeStreamServerFrame::WatchMachineUsage { interval_ms: 2500 })
                .unwrap(),
            json!({"type": "watchMachineUsage", "intervalMs": 2500})
        );
        assert_eq!(
            serde_json::to_value(&NodeStreamServerFrame::UnwatchMachineUsage {}).unwrap(),
            json!({"type": "unwatchMachineUsage"})
        );

        let bad = json!({
            "type": "dispatch",
            "operationId": "op-1",
            "idempotencyKey": "k-1",
            "kind": "shell.exec",
            "payload": {},
            "extra": 1
        });
        assert!(serde_json::from_value::<NodeStreamServerFrame>(bad).is_err());
    }

    #[test]
    fn error_code_round_trip() {
        for (code, wire) in [
            (
                NodeStreamErrorCode::CapabilityDisabled,
                "capabilityDisabled",
            ),
            (
                NodeStreamErrorCode::OutsideAuthorizedRoots,
                "outsideAuthorizedRoots",
            ),
            (NodeStreamErrorCode::NodeOffline, "nodeOffline"),
            (NodeStreamErrorCode::InvalidPath, "invalidPath"),
            (NodeStreamErrorCode::InvalidRequest, "invalidRequest"),
            (NodeStreamErrorCode::ExecutionFailed, "executionFailed"),
            (NodeStreamErrorCode::OutcomeUnknown, "outcomeUnknown"),
            (NodeStreamErrorCode::OwnerDenied, "ownerDenied"),
        ] {
            assert_eq!(code.as_str(), wire);
            assert_eq!(serde_json::to_value(code).unwrap(), json!(wire));
            assert_eq!(
                serde_json::from_value::<NodeStreamErrorCode>(json!(wire)).unwrap(),
                code
            );
        }
    }
}
