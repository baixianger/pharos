//! RFC-007 Phase 0 protocol contracts shared by all parallel streams.
//!
//! Streams must depend on these type IDs instead of inventing ad-hoc strings.
//! Bumping anything here requires a Phase 0.x contract bump (`CONTRACTS_VERSION`).

use serde::{Deserialize, Serialize};

pub mod client_metadata;
pub mod chat;
pub mod peer_chat;
pub mod node_enrollment;
pub mod node_stream;
pub mod node_session;

/// Cross-Host Session query/action wire bodies (`host.session.query.v1` /
/// `host.session.action.v1`). Additive: payloads carry their own version.
pub mod host_session;

/// Read-only observations from one authenticated owning machine.
pub mod host_machine;

/// Machine inventory, agent presence, directory browse, and new-session intent contracts.
pub mod session_intent;

/// Additive session lifecycle wire contract: archive / restore / delete.
pub mod session_lifecycle;

/// Typed Session capabilities and stop/revive responses.
pub mod session_config;

/// Union right-panel session-surface contract (REPORT §5): section kinds,
/// capability flags, snapshot sections and the additive `SurfaceEvent` domain
/// event. Additive to the frozen `0.1.0` surface; versioned by
/// `session_surface::SESSION_SURFACE_CONTRACT_VERSION`.
pub mod session_surface;

/// Generated provider × section capability manifests — the in-code source of
/// truth for which right-panel sections each adapter kind can supply.
pub mod session_surface_capabilities;

/// Contract semver for the coordinated Server, Node and client release.
pub const CONTRACTS_VERSION: &str = "0.8.0";

/// Agent Runtime JSON-RPC service name (Swift `AgentRuntimeProtocol.service`).
pub const AGENT_RUNTIME_SERVICE: &str = "me.pai.pharos.agent-runtime";

/// Agent Runtime protocol integer version.
pub const AGENT_RUNTIME_PROTOCOL_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Runtime delivery & session state (Swift AgentContracts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    Queued,
    Accepted,
    Injected,
    Consumed,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeOwnership {
    Managed,
    Attached,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionPresence {
    Connecting,
    Online,
    Offline,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionActivity {
    Unknown,
    Idle,
    Running,
    Stopping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionAttention {
    None,
    WaitingForInput,
    WaitingForApproval,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionPersistence {
    Ephemeral,
    Persistent,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionStateSource {
    NativeProtocol,
    StructuredHook,
    Heartbeat,
    Inferred,
}

/// Runtime JSON-RPC methods used by bridges and Peer allowlists.
pub mod runtime_methods {
    pub const DRIVER_REGISTER: &str = "driver.register";
    pub const DRIVER_HEARTBEAT: &str = "driver.heartbeat";
    pub const CONVERSATION_REGISTER: &str = "conversation.register";
    pub const CONVERSATION_STATE: &str = "conversation.state";
    pub const DELIVERY_SUBMIT: &str = "delivery.submit";
    pub const DELIVERY_SUBMIT_MEMBER: &str = "delivery.submit-member";
    pub const DELIVERY_POLL: &str = "delivery.poll";
    pub const DELIVERY_ACK: &str = "delivery.ack";
    pub const RUNTIME_SNAPSHOT: &str = "runtime.snapshot";
    pub const LAUNCH_POLL: &str = "launch.poll";
    pub const LAUNCH_ACK: &str = "launch.ack";
}

/// Peer Host Runtime call allowlist (Swift `MeshReplicaRPC` host.runtime.call.v1).
pub const HOST_RUNTIME_ALLOWED_METHODS: &[&str] = &[runtime_methods::DELIVERY_SUBMIT_MEMBER];

// ---------------------------------------------------------------------------
// Mesh / replica RPC operation IDs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReplicaRpcOperation {
    #[serde(rename = "host.runtime.hello.v1")]
    HostRuntimeHello,
    #[serde(rename = "host.runtime.call.v1")]
    HostRuntimeCall,
    #[serde(rename = "replica.sync.pull.v1")]
    ReplicaSyncPull,
    #[serde(rename = "replica.sync.push.v1")]
    ReplicaSyncPush,
    #[serde(rename = "host.session.query.v1")]
    HostSessionQuery,
    #[serde(rename = "host.session.action.v1")]
    HostSessionAction,
    #[serde(rename = "host.machine.query.v1")]
    HostMachineQuery,
    #[serde(rename = "host.chat.member.v1")]
    HostChatMember,
}

impl ReplicaRpcOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostRuntimeHello => "host.runtime.hello.v1",
            Self::HostRuntimeCall => "host.runtime.call.v1",
            Self::ReplicaSyncPull => "replica.sync.pull.v1",
            Self::ReplicaSyncPush => "replica.sync.push.v1",
            Self::HostSessionQuery => "host.session.query.v1",
            Self::HostSessionAction => "host.session.action.v1",
            Self::HostMachineQuery => "host.machine.query.v1",
            Self::HostChatMember => "host.chat.member.v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplicaRpcDisposition {
    Request,
    Response,
    Error,
}

// ---------------------------------------------------------------------------
// Grokbot / human-proxy wake protocol (ID-only payloads)
// ---------------------------------------------------------------------------

pub mod grokbot {
    pub const MEMBER_ID: &str = "grokbot";
    pub const DISPLAY_NICK: &str = "Pharos";
    pub const AGENT_KIND: &str = "grokbot";
    /// Reply timeout after webhook inject (seconds).
    pub const REPLY_TIMEOUT_SECS: u64 = 45 * 60;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebhookKind {
    ChatMention,
    HitlRequest,
}

/// Wake-only scoped chat mention (never carries message body or secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatMentionWake {
    pub kind: WebhookKind,
    pub conversation: chat::ConversationRef,
    pub message: String,
    pub from: String,
    pub host: String,
}

impl ChatMentionWake {
    pub fn new(
        conversation: chat::ConversationRef,
        message: impl Into<String>,
        from: impl Into<String>,
        host: impl Into<String>,
    ) -> Self {
        Self {
            kind: WebhookKind::ChatMention,
            conversation,
            message: message.into(),
            from: from.into(),
            host: host.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Adapter kind identifiers (S5 streams)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdapterKind {
    Codex,
    Dsh,
    /// Google Antigravity CLI (`agy`); Gemini CLI is a separate provider.
    #[serde(alias = "antigravity")]
    Agy,
    Cursor,
    /// Cursor's ACP transport; distinct from its one-shot CLI transport.
    CursorAcp,
    /// A user-configured ACP v1 executable.
    Acp,
    Grokbot,
    /// Claude Code (Agent SDK / CLI control protocol). Additive to the frozen
    /// kind list; the `pharos-daemon` adapter roster uses the `claude` label.
    Claude,
    /// OpenCode (`opencode run --format json`). Additive to the frozen kind list.
    #[serde(rename = "opencode")]
    OpenCode,
}

impl AdapterKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::Agy => "agy",
            Self::Cursor => "cursor",
            Self::CursorAcp => "cursor-acp",
            Self::Acp => "acp",
            Self::Grokbot => "grokbot",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
        }
    }
}

// ---------------------------------------------------------------------------
// Wire event type IDs for mesh/runtime buses (not HTTP WS — see pharos-api)
// ---------------------------------------------------------------------------

pub mod wire_events {
    pub const DELIVERY_QUEUED: &str = "delivery.queued";
    pub const DELIVERY_ACKED: &str = "delivery.acked";
    pub const CONVERSATION_STATE: &str = "conversation.state";
    pub const MEMBER_PRESENCE: &str = "member.presence";
    pub const REPLICA_APPLIED: &str = "replica.applied";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts_version_is_phase0() {
        assert_eq!(CONTRACTS_VERSION, "0.8.0");
    }

    #[test]
    fn cursor_transports_have_distinct_wire_identifiers() {
        assert_eq!(
            serde_json::from_str::<AdapterKind>("\"cursor-acp\"").unwrap(),
            AdapterKind::CursorAcp
        );
        assert_eq!(AdapterKind::CursorAcp.as_str(), "cursor-acp");
        assert_ne!(AdapterKind::CursorAcp, AdapterKind::Cursor);
    }

    #[test]
    fn chat_mention_is_scope_exact_and_id_only() {
        let raw = serde_json::json!({"kind":"chat-mention","conversation":{"kind":"thread","channelId":"parent","threadId":"child"},"message":"m1","from":"human","host":"mini"});
        let wake: ChatMentionWake = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(&wake).unwrap(), raw);
        for invalid in [
            serde_json::json!({"kind":"thread-mention","thread":"bare-title","message":"m1","from":"human","host":"mini"}),
            serde_json::json!({"kind":"chat-mention","conversation":{"kind":"thread","threadId":"child"},"message":"m1","from":"human","host":"mini"}),
            serde_json::json!({"kind":"chat-mention","conversation":{"kind":"channel","channelId":"parent"},"message":"m1","from":"human","host":"mini","body":"must-not-transport-text"}),
        ] {
            assert!(serde_json::from_value::<ChatMentionWake>(invalid).is_err());
        }
    }

    #[test]
    fn delivery_state_roundtrip() {
        let raw = serde_json::to_string(&DeliveryState::Injected).unwrap();
        assert_eq!(raw, "\"injected\"");
        let back: DeliveryState = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, DeliveryState::Injected);
    }

    #[test]
    fn genuine_gemini_names_are_not_antigravity_adapter_aliases() {
        for raw in ["\"gemini\"", "\"gemini-cli\""] {
            assert!(serde_json::from_str::<AdapterKind>(raw).is_err(), "{raw} must not select AGY");
        }
    }

    #[test]
    fn antigravity_names_deserialize_to_agy() {
        for raw in ["\"agy\"", "\"antigravity\""] {
            let parsed: AdapterKind = serde_json::from_str(raw).unwrap();
            assert_eq!(parsed, AdapterKind::Agy, "failed for {raw}");
        }
    }
}
