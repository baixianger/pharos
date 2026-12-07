//! RFC-007 Phase 0 HTTP/WS client API contracts.
//!
//! DTOs and routes for streams S1–S6. No HTTP server lives here — S4 mounts
//! these shapes. Swift ClientKit (S6) mirrors the same JSON.

mod session_creation;
pub use session_creation::CreateSessionRequest;

pub mod directory;
pub mod hosted;
pub mod human_requests;
pub mod channel_stream;
pub mod feedback;
mod machine_inventory;
pub use machine_inventory::OwnerMachineSessionsPage;
pub mod superagent_surface;

pub use pharos_protocol::{AdapterKind, DeliveryState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod openapi;
pub use openapi::{
    OpenApiAuthProfile, openapi_json, openapi_json_for_profile, server_openapi_json,
};

pub mod identity;
pub mod tenant_project;

mod kanban;
pub use kanban::{
    ChannelKanbanBoardResponse, ChannelKanbanCardView, CreateChannelKanbanCardRequest,
    UpdateChannelKanbanCardRequest,
};

pub mod chat;
pub use chat::{
    ChannelSummary, ChatMessage, ChatReceiptState, ChatReplyRef, ConversationRef,
    CreateChannelRequest, CreateThreadRequest, ReplyChatMessageRequest, SendChatMessageRequest,
    ThreadSummary, UpdateChannelRequest, UpdateThreadRequest,
};

/// Same freeze as `pharos-protocol::CONTRACTS_VERSION`.
pub use pharos_protocol::CONTRACTS_VERSION;
pub use pharos_protocol::session_config::{
    ConfigModeOption, SessionCapabilities, SessionConfigView, SessionControlResponse,
};

/// HTTP API major path prefix.
pub const API_V1_PREFIX: &str = "/api/v1";

/// Additive re-exports of the union right-panel session-surface contract
/// (REPORT §5; contract only — the HTTP routes/WS come in Phase 2).
pub use pharos_protocol::session_surface::{
    SESSION_SURFACE_CONTRACT_VERSION, SessionSurface, SurfaceAdapterKind, SurfaceAdapterManifest,
    SurfaceCapability, SurfaceCapabilityEntry, SurfaceEvent, SurfaceSectionEvent,
    SurfaceSectionKind, SurfaceSections, all_surface_manifests, surface_capability,
    surface_capability_entries, surface_manifest,
};

pub use pharos_protocol::session_intent::{
    AgentPresence, DirectoryEntry, DirectoryListing, DiscoveredProject, GitWorktree, HostDescriptor,
    HostId, MachineObservation, MachineProjectsSnapshot, MachineProviderUsage, MachineSystemMetrics, MachineUsageSnapshot,
    MachineUsageWindow, NewSessionIntent, NewSessionResult, NewSessionTarget,
};
pub use pharos_protocol::session_lifecycle::{
    LIFECYCLE_VERSION, LifecycleVerbCapability, MAX_IDEMPOTENCY_KEY_BYTES, SessionActivityItem,
    SessionLifecycleAction, SessionLifecycleCapabilities, SessionLifecycleErrorCode,
    SessionLifecycleRequest, SessionLifecycleResponse, lifecycle_capabilities_for,
};

// ---------------------------------------------------------------------------
// Routes (S4 mounts; S6 calls)
// ---------------------------------------------------------------------------

pub mod routes {
    use super::{API_V1_PREFIX, SurfaceSectionKind};

    pub const HEALTH: &str = "/health";
    pub const OPENAPI: &str = "/openapi.json";
    pub const EVENTS_WS: &str = "/api/v1/events";

    pub fn sessions() -> String {
        format!("{API_V1_PREFIX}/sessions")
    }
    /// ADR-0016 display-status intake / read (`POST`/`GET`).
    pub fn sessions_status() -> String {
        format!("{API_V1_PREFIX}/sessions/status")
    }
    pub fn session(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}")
    }
    pub fn session_history(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/history")
    }
    pub fn session_messages(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/messages")
    }
    pub fn session_steer(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/steer")
    }
    pub fn session_approval(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/approval")
    }
    /// Resolve one agent question (questions are a separate family from
    /// approvals — REPORT §4.1/§4.6).
    pub fn session_question_resolve(id: &str, request_id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/questions/{request_id}/resolve")
    }
    /// Page-load/reconnect hydration for both pending families.
    pub fn session_interactions(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/interactions")
    }
    /// Pending question snapshot (additive to `GET /api/v1/approvals`).
    pub fn questions() -> String {
        format!("{API_V1_PREFIX}/questions")
    }
    pub fn session_progress(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/progress")
    }
    pub fn threads() -> String {
        format!("{API_V1_PREFIX}/threads")
    }
    pub fn thread(id: &str) -> String {
        format!("{API_V1_PREFIX}/threads/{id}")
    }
    pub fn thread_messages(id: &str) -> String {
        format!("{API_V1_PREFIX}/threads/{id}/messages")
    }
    pub fn thread_reply(id: &str) -> String {
        format!("{API_V1_PREFIX}/threads/{id}/reply")
    }
    pub fn projects() -> String {
        format!("{API_V1_PREFIX}/projects")
    }
    pub fn inventory() -> String {
        format!("{API_V1_PREFIX}/inventory/sessions")
    }

    // Additive `sessionSurface` routes (REPORT §5.5) — contract descriptions only,
    // no HTTP handler/router entry in Phase 0/1 (Phase 2 implements them).
    /// `GET /api/v1/sessions/{id}/surface` — `SessionSurface` snapshot.
    pub fn session_surface(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface")
    }
    /// `GET /api/v1/sessions/{id}/surface/{section}` — one section.
    pub fn session_surface_section(id: &str, section: SurfaceSectionKind) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/{}", section.as_str())
    }
    /// `GET /api/v1/sessions/{id}/surface/tree?path=&depth=` — lazy file tree.
    pub fn session_surface_tree(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/tree")
    }
    /// `GET /api/v1/sessions/{id}/surface/content/{artifactId}?as=content|diff`.
    pub fn session_surface_content(id: &str, artifact_id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/content/{artifact_id}")
    }
    /// `GET /api/v1/sessions/{id}/surface/images/{imageId}`.
    pub fn session_surface_image(id: &str, image_id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/images/{image_id}")
    }
    /// `GET /api/v1/sessions/{id}/surface/commands/{commandId}/output`.
    pub fn session_surface_command_output(id: &str, command_id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/commands/{command_id}/output")
    }
    /// `WS /api/v1/sessions/{id}/surface/stream` — surface deltas.
    pub fn session_surface_stream(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/stream")
    }
    /// `WS /api/v1/sessions/{id}/terminal/{streamId}` — terminal frames.
    pub fn session_terminal_stream(id: &str, stream_id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/terminal/{stream_id}")
    }
    /// `POST /api/v1/sessions/{id}/surface/preview/open`.
    pub fn session_surface_preview_open(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/surface/preview/open")
    }
    /// `POST /api/v1/sessions/{id}/archive` (P13).
    pub fn session_archive(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/archive")
    }
    /// `POST /api/v1/sessions/{id}/restore` (P13).
    pub fn session_restore(id: &str) -> String {
        format!("{API_V1_PREFIX}/sessions/{id}/restore")
    }
    /// `GET /api/v1/hosts` (P8).
    pub fn hosts() -> String {
        format!("{API_V1_PREFIX}/hosts")
    }
    /// `GET /api/v1/hosts/{hostId}` (P8).
    pub fn host(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/hosts/{host_id}")
    }
    /// `GET /api/v1/hosts/{hostId}/agents` (P8).
    pub fn host_agents(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/hosts/{host_id}/agents")
    }
    /// `GET /api/v1/hosts/{hostId}/fs` (P9).
    pub fn host_fs(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/hosts/{host_id}/fs")
    }
    /// `POST /api/v1/hosts/{hostId}/fs/mkdir` (P9).
    pub fn host_fs_mkdir(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/hosts/{host_id}/fs/mkdir")
    }
    /// `GET /api/v1/hosts/{hostId}/worktrees` (P9).
    pub fn host_worktrees(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/hosts/{host_id}/worktrees")
    }
    /// `GET /api/v1/machines/{hostId}/usage` (P11).
    pub fn machine_usage(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/machines/{host_id}/usage")
    }
    /// `GET /api/v1/machines/{hostId}/sessions` (P10).
    pub fn machine_sessions(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/machines/{host_id}/sessions")
    }
    /// `GET /api/v1/machines/{hostId}/projects` (ADR-0003 discovery).
    pub fn machine_projects(host_id: &str) -> String {
        format!("{API_V1_PREFIX}/machines/{host_id}/projects")
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum PharosApiError {
    #[serde(rename_all = "camelCase")]
    BackendUnreachable { backend: String, reason: String },
    #[serde(rename_all = "camelCase")]
    SessionNotFound { id: String },
    #[serde(rename_all = "camelCase")]
    ThreadNotFound { id: String },
    #[serde(rename_all = "camelCase")]
    ApprovalNotFound { id: String },
    #[serde(rename_all = "camelCase")]
    ConnectionFailed { message: String },
    #[serde(rename_all = "camelCase")]
    OperationFailed { message: String },
    #[serde(rename_all = "camelCase")]
    InvalidRequest { message: String },
    #[serde(rename_all = "camelCase")]
    Conflict { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBody {
    pub error: PharosApiError,
    pub contracts_version: String,
}

impl ErrorBody {
    pub fn new(error: PharosApiError) -> Self {
        Self {
            error,
            contracts_version: CONTRACTS_VERSION.to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Summaries & Thread/Session DTOs (CLIENT-API)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionActivityStatus {
    Idle,
    Working,
    NeedsHuman,
    Stopped,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session_id: String,
    pub machine_id: String,
    pub agent_type: String,
    pub workspace_path: String,
    pub title: String,
    pub status: SessionActivityStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_message_preview: Option<String>,
    /// RFC3339 timestamp.
    pub updated_at: String,
    pub avatar_seed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_stale: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_route: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    /// `"live" | "discovered" | "both"` (additive for P10 discovery merge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// Vendor-native session identifier when discovered or attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    /// CLI command that resumes a discovered session (`codex resume ...`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_command: Option<String>,
    /// Provider model id when discovery or session metadata already knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tokens observed for a discovered session. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_used: Option<u64>,
}

/// Maximum serialized inventory body accepted on the Node stream.
pub const MACHINE_INVENTORY_MAX_BYTES: usize = 512 * 1024;

/// Combined live + discovered session listing for a single machine (`GET /api/v1/machines/{id}/sessions`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineSessionsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<MachineObservation>,
    pub machine_id: String,
    pub inventory_stale: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_providers: Vec<String>,
    pub sessions: Vec<SessionSummary>,
    /// Number of rows observed before truncation, when rows were omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_sessions: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLocation {
    pub host_id: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<ProjectLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_url: Option<String>,
    pub project_path: String,
    pub name: String,
    pub tracked_devices: Vec<String>,
    pub active_sessions_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_session_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendSessionMessageRequest {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerSessionRequest {
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    AllowedOnce,
    AllowedAlways,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalRequest {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ApprovalKind {
    #[serde(rename_all = "camelCase")]
    ToolPermission {
        tool_name: String,
        #[serde(default)]
        params: Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        explanation: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    StructuredQuestionnaire {
        intent: String,
        questions: Vec<QuestionOption>,
    },
}

// ---------------------------------------------------------------------------
// Native correlation (REPORT §4.2): every request carries the exact handle the
// adapter needs to answer on the provider's real channel.
// ---------------------------------------------------------------------------

/// Wire family that must receive the native reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Codex,
    ClaudeCode,
    Antigravity,
    GeminiCli,
    Dsh,
    McpElicitation,
    CursorAcp,
    Acp,
    /// The argv `agent --print` transport: no request/reply channel.
    CursorCli,
    OpenCode,
    /// A record migrated from a pre-split v1 store: no native frame exists, so
    /// it is never dispatchable (`answerable: false`).
    Legacy,
}

/// How the native reply travels. Recorded so the delivery layer never guesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Transport {
    /// Codex app-server JSON-RPC stdio.
    JsonRpcStdio,
    /// Generic ACP stdio (Cursor `agent acp`, agy).
    AcpStdio,
    /// dsh in-process/Cordis waterfall answered over `$events/result`.
    EventWaterfall,
    /// dsh SDK runtime <-> host JSON-RPC.
    JsonRpcSdk,
    /// OpenCode HTTP/SSE.
    HttpSse,
    /// Claude Agent SDK `canUseTool` / CLI control-response callback.
    ToolCallback,
    /// CLI argv (no reply channel).
    Argv,
    /// Migrated v1 record with no native channel.
    Legacy,
}

/// Exact native correlation for one deferred provider request.
///
/// `native_id` is the JSON-RPC id when the provider answers on the same id;
/// `event_id`+`client_id` is the dsh Web Gateway waterfall correlation;
/// `option_id` is the ACP permission option; `request_id`-style ids are carried
/// in `native_id`. Everything optional is `skip_serializing_if` so the wire
/// stays small and no field is invented.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeRef {
    pub provider: Provider,
    pub transport: Transport,
    /// Exact native method / event / tool / route name.
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// dsh Web Gateway waterfall `eventId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// dsh Web Gateway `clientId` from the `$events` ready frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// ACP permission option id (Cursor/agy `session/request_permission`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    /// Opaque provider continuation token (MCP `requestState`, dsh timed
    /// question `callId`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

impl Default for NativeRef {
    /// Placeholder for in-process fixtures / v1 store records with no captured
    /// native frame. Never used to dispatch: the delivery layer checks
    /// [`Provider::Legacy`] and fails closed.
    fn default() -> Self {
        Self::legacy("unknown")
    }
}

impl NativeRef {
    pub fn new(provider: Provider, transport: Transport, method: impl Into<String>) -> Self {
        Self {
            provider,
            transport,
            method: method.into(),
            native_id: None,
            session_id: None,
            thread_id: None,
            turn_id: None,
            item_id: None,
            call_id: None,
            event_id: None,
            client_id: None,
            option_id: None,
            state: None,
        }
    }

    /// A record migrated from the pre-split v1 store: honestly unanswerable.
    pub fn legacy(method: impl Into<String>) -> Self {
        Self::new(Provider::Legacy, Transport::Legacy, method)
    }

    /// Stable string form of the best available correlation id.
    pub fn correlation_string(&self) -> Option<String> {
        self.native_id
            .as_ref()
            .map(|id| match id {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .or_else(|| self.event_id.clone())
            .or_else(|| self.call_id.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub id: String,
    pub question: String,
    /// Short chip/header label (Claude ≤12 chars, dsh `header`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Markdown/plan body or explanation (dsh `detail`, Cursor plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub options: Vec<String>,
    /// Option identity for providers whose answers reference option **ids**
    /// (Cursor ACP `selectedOptionIds`) rather than labels. `options` keeps the
    /// display labels; this preserves the id↔label mapping instead of
    /// flattening it away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_details: Option<Vec<QuestionOptionDetail>>,
    pub is_multi_select: bool,
    /// When true, the UI offers a free-text field in addition to (or instead of) options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allows_free_text: Option<bool>,
    /// When true, the free-text field is masked (password / secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_secret: Option<bool>,
}

/// Identity + presentation of one selectable option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOptionDetail {
    /// Provider-native option id (answers must reference this, not the label).
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The input affordance a single [`QuestionOption`] needs. This is a derived
/// classification of the same wire fields, not a new wire format: `Secret`
/// wins over everything, multi-select wins over single choice, and a question
/// without options is free text. A request with more than one question is a
/// simple form and renders as a pager (question 1/n).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestionInputKind {
    /// `options` present, `is_multi_select == false`.
    SingleChoice,
    /// `options` present, `is_multi_select == true` (checkboxes).
    MultiSelect,
    /// No options: a free-text answer.
    FreeText,
    /// Free-text answer that must be masked (`is_secret == true`).
    Secret,
}

impl QuestionOption {
    /// True when the UI must offer a free-text field in addition to options.
    pub fn allows_free_text(&self) -> bool {
        self.allows_free_text.unwrap_or(self.options.is_empty())
    }

    /// True when the free-text value is a secret and must be masked/redacted.
    pub fn is_secret(&self) -> bool {
        self.is_secret.unwrap_or(false)
    }

    pub fn input_kind(&self) -> QuestionInputKind {
        if self.is_secret() {
            QuestionInputKind::Secret
        } else if !self.options.is_empty() && self.is_multi_select {
            QuestionInputKind::MultiSelect
        } else if !self.options.is_empty() {
            QuestionInputKind::SingleChoice
        } else {
            QuestionInputKind::FreeText
        }
    }

    /// True when this question participates in a multi-question simple form.
    pub fn is_valid(&self) -> bool {
        !self.id.trim().is_empty() && !self.question.trim().is_empty()
    }
}

// ---------------------------------------------------------------------------
// Questions — a separate domain from approvals (REPORT §4.1/§4.3)
// ---------------------------------------------------------------------------

/// What kind of interaction the question batch is, so the UI can pick the
/// right affordance without inventing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum QuestionIntent {
    #[default]
    Generic,
    /// dsh plan-review; Cursor `cursor/create_plan`; Pharos plan mode.
    PlanReview,
    /// Gemini yesno / dsh approval-like confirm.
    Confirm,
    /// dsh `intent:"approval"`: fixed approve/reject/always actions.
    ApprovalLike,
}

impl QuestionIntent {
    /// Parse the free-form `intent` string carried by legacy/provider payloads.
    pub fn parse(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.contains("plan") {
            Self::PlanReview
        } else if lower.contains("confirm") || lower == "yesno" {
            Self::Confirm
        } else if lower.contains("approval") {
            Self::ApprovalLike
        } else {
            Self::Generic
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::PlanReview => "plan-review",
            Self::Confirm => "confirm",
            Self::ApprovalLike => "approval-like",
        }
    }
}

/// One question in a [`QuestionRequest`].
///
/// This is the dedicated question family shape. [`QuestionOption`] remains the
/// v1/legacy record shape (readable, migrated on load) and the shared option
/// metadata container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    /// Stable id echoed in the answer (`id = prompt` when the provider has no id;
    /// Claude answers keyed by question text — the adapter owns that mapping).
    pub id: String,
    /// Full question text.
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Markdown/plan body or explanation, never an option label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Selectable options, in display order. Empty for free-text questions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<QuestionOptionDetail>,
    #[serde(default)]
    pub multi_select: bool,
    /// The UI may offer a free-text/Other input in addition to options.
    #[serde(default)]
    pub allow_free_text: bool,
    /// Masked input. Only providers that truly expose a secret field set this.
    #[serde(default)]
    pub secret: bool,
    /// A required question in an accepted batch must be present and non-empty.
    #[serde(default = "default_true")]
    pub required: bool,
    /// Provider-declared primitive JSON Schema, used to validate typed answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_schema: Option<Value>,
}

fn default_true() -> bool {
    true
}

impl Question {
    pub fn new(id: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            prompt: prompt.into(),
            header: None,
            detail: None,
            options: Vec::new(),
            multi_select: false,
            allow_free_text: false,
            secret: false,
            required: true,
            value_schema: None,
        }
    }

    /// True when a masked secret value must never be persisted or echoed.
    pub fn is_secret(&self) -> bool {
        self.secret
    }

    /// Renderable kind (mirrors [`QuestionOption::input_kind`]).
    pub fn input_kind(&self) -> QuestionInputKind {
        if self.secret {
            QuestionInputKind::Secret
        } else if !self.options.is_empty() && self.multi_select {
            QuestionInputKind::MultiSelect
        } else if !self.options.is_empty() {
            QuestionInputKind::SingleChoice
        } else {
            QuestionInputKind::FreeText
        }
    }
}

impl From<&QuestionOption> for Question {
    fn from(option: &QuestionOption) -> Self {
        let options = option.option_details.clone().unwrap_or_else(|| {
            option
                .options
                .iter()
                .map(|label| QuestionOptionDetail {
                    id: label.clone(),
                    label: label.clone(),
                    description: None,
                })
                .collect()
        });
        Self {
            id: option.id.clone(),
            prompt: option.question.clone(),
            header: option.header.clone(),
            detail: option.detail.clone(),
            options,
            multi_select: option.is_multi_select,
            allow_free_text: option.allows_free_text(),
            secret: option.is_secret(),
            required: true,
            value_schema: None,
        }
    }
}

/// A provider interaction belonging to a server location, not a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerQuestionScope {
    pub kind: String,
    pub provider_instance: String,
    pub directory: String,
}

/// Normalized provider question batch. Every request carries a [`NativeRef`]
/// so the reply can be delivered on the real channel or retried after a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub request_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ServerQuestionScope>,
    pub native: NativeRef,
    #[serde(default)]
    pub intent: QuestionIntent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub questions: Vec<Question>,
    /// Codex `isBlocking`; non-blocking questions may be answered later.
    #[serde(default)]
    pub is_blocking: bool,
    /// Provider-declared foreground wait; absent = wait indefinitely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extensions: serde_json::Map<String, Value>,
}

impl QuestionRequest {
    /// True when the request carries a native handle that can actually be
    /// answered (a migrated v1 record cannot).
    pub fn is_answerable(&self) -> bool {
        self.native.provider != Provider::Legacy
    }
}

/// What the UI submits for a question batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionResponse {
    pub request_id: String,
    pub outcome: QuestionAnswerDisposition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<QuestionnaireAnswer>,
    /// Free-form overall reply ("The user responded: …").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Redact secret answers of the dedicated question family. Mirrors
/// [`redact_questionnaire_answers`] but reads the new [`Question`] metadata.
pub fn redact_question_answers(
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
) -> Vec<QuestionnaireAnswer> {
    answers
        .iter()
        .map(|answer| {
            let secret = questions
                .iter()
                .find(|question| question.id == answer.question_id)
                .map(Question::is_secret)
                .unwrap_or(false);
            if secret {
                QuestionnaireAnswer {
                    question_id: answer.question_id.clone(),
                    selected: Vec::new(),
                    text: answer
                        .text
                        .as_ref()
                        .map(|_| SECRET_ANSWER_PLACEHOLDER.to_owned()),
                }
            } else {
                answer.clone()
            }
        })
        .collect()
}

/// One human answer to one question of a [`ApprovalKind::StructuredQuestionnaire`].
///
/// The `text` value is the only place a free-text (possibly secret) answer can
/// appear on the wire. Callers MUST redact secret answers before persisting,
/// logging or rendering them; [`crate::redact_questionnaire_answers`] does
/// that from the approval's own question metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionnaireAnswer {
    /// Question id from [`ApprovalKind::StructuredQuestionnaire::questions`].
    pub question_id: String,
    /// Selected option labels (empty when the human only typed free text).
    #[serde(default)]
    pub selected: Vec<String>,
    /// Optional free-text answer ("custom"/"Other answer").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What the human did with a question batch. Questions are not approvals: a
/// skipped or timed-out question is not a denied permission, and each provider
/// has its own wire vocabulary for these outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum QuestionAnswerDisposition {
    /// At least one answer was provided. `accepted` is accepted as an alias on
    /// the resolve endpoint (REPORT §4.6 body example).
    #[default]
    #[serde(alias = "accepted")]
    Answered,
    /// The human skipped the question(s) without denying them.
    Skipped,
    /// The human dismissed/cancelled the question batch.
    Cancelled,
    /// The provider's own timeout elapsed (never auto-answered here).
    TimedOut,
}

/// Placeholder used in place of a secret free-text answer whenever the value is
/// not being delivered to the provider (persistence, snapshots, UI, logs).
pub const SECRET_ANSWER_PLACEHOLDER: &str = "•••• provided";

/// Redact secret free-text answers of a structured questionnaire while keeping
/// the question ids and selected option labels. Non-secret answers are cloned
/// verbatim. Used by the durable store and every read surface so a secret can
/// never be persisted or echoed back.
pub fn redact_questionnaire_answers(
    kind: &ApprovalKind,
    answers: &[QuestionnaireAnswer],
) -> Vec<QuestionnaireAnswer> {
    let ApprovalKind::StructuredQuestionnaire { questions, .. } = kind else {
        return answers.to_vec();
    };
    answers
        .iter()
        .map(|answer| {
            let secret = questions
                .iter()
                .find(|question| question.id == answer.question_id)
                .map(QuestionOption::is_secret)
                .unwrap_or(false);
            if secret {
                QuestionnaireAnswer {
                    question_id: answer.question_id.clone(),
                    selected: Vec::new(),
                    text: answer
                        .text
                        .as_ref()
                        .map(|_| SECRET_ANSWER_PLACEHOLDER.to_owned()),
                }
            } else {
                answer.clone()
            }
        })
        .collect()
}

/// A native provider server request/event surfaced by a thin adapter.
///
/// Adapters do not map provider protocols themselves: they hand this frame to
/// `pharos-hitl::provider_questions::map_inbound` and write the mapped reply
/// back on the provider's real channel. Keeping it in the contract crate means
/// adapters need no dependency on the HITL store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeQuestionRequest {
    /// Provider-native correlation id (JSON-RPC id, ACP request id, dsh event
    /// id/call id). The reply must be correlated back on the real channel.
    pub native_id: serde_json::Value,
    /// Provider-native method/event name, e.g. `item/requestUserInput`,
    /// `user-questions/request`, `session/elicitation`, `approval/request`.
    pub method: String,
    /// Provider-native params/payload body.
    pub payload: serde_json::Value,
    /// Pharos session id the request belongs to.
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub session_id: String,
    /// Exact native correlation (method + JSON-RPC id / ACP option / dsh
    /// eventId+clientId). Migrated v1 records use [`NativeRef::legacy`].
    #[serde(default)]
    pub native: NativeRef,
    pub kind: ApprovalKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_choices: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGoal {
    pub objective: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTodo {
    pub text: String,
    pub status: TodoStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<SessionGoal>,
    pub todos: Vec<SessionTodo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    InProgress,
    /// The connection ended before a terminal result was observed.
    Unknown,
    Completed,
    Failed,
    Cancelled,
    NeedsHuman,
}

/// Lifecycle of one provider tool call inside a turn.
///
/// Verbatim provider status is not always available; adapters only report a
/// state they actually observed (never a fabricated success).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallStatus {
    /// Provider announced the call; no result observed yet.
    Preparing,
    /// Provider reported the call is executing.
    Running,
    /// Provider returned a successful result.
    Completed,
    /// Provider returned an error result.
    Failed,
    /// The call was aborted/interrupted before it could finish.
    Interrupted,
}

/// Observed provider-native child identity and last reported state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentChild {
    pub native_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Collaboration details observed on a provider tool call, not control authority.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_native_session_id: Option<String>,
    pub children: Vec<SubagentChild>,
}

/// One ordered message part inside a [`CanonicalTurn`].
///
/// Externally tagged (`{"type": ...}`, camelCase) so the web UI can switch on
/// the provider-neutral part kind. Every part is derived from real provider
/// data (captures/streams); nothing here is inferred or invented.
// The `ToolCall` variant carries the whole provider tool view (raw argument
// string + rendered output + opaque provider meta); boxing every part would
// only add an allocation on the transcript hot path.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TurnPart {
    /// The human prompt of a turn.
    UserText { text: String },
    /// Assistant-visible answer text.
    Text { text: String },
    /// Assistant reasoning/thinking text (rendered collapsed by the UI).
    Reasoning {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// One provider tool call with its result, when observed.
    #[serde(rename_all = "camelCase")]
    ToolCall {
        call_id: String,
        /// Provider-native tool name, verbatim.
        name: String,
        status: ToolCallStatus,
        /// Raw JSON arguments string exactly as the provider produced it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        /// Verbatim tool-result text (provider rendering preserved).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
        /// Unified patch when the provider only exposes a diff.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Opaque provider presentation metadata passed through verbatim.
        ///
        /// Core never interprets this value; the dsh UI adapter consumes it
        /// only when it understands that provider's tool view (e.g. dsh
        /// `tool/result.meta` read-card/search/diff payloads).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentCall>,
    },
    /// Token accounting reported by the provider for one model call.
    ///
    /// No monetary fields: cost is a separate surface section, never derived
    /// from tokens.
    #[serde(rename_all = "camelCase")]
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cached_input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        used_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Turn-level provider error/failure reason.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        message: String,
    },
    /// A model-call boundary inside the turn (provider-neutral).
    ///
    /// dsh emits one per journal `step/start`; providers without explicit
    /// steps omit it and the UI assumes a single implicit step.
    Step { step: u32 },
}

/// Compact turn DTO for history lists (full block model may extend later).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalTurn {
    pub turn_id: String,
    pub session_id: String,
    pub turn_number: u32,
    pub status: TurnStatus,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_text: Vec<String>,
    /// Ordered message parts for this turn. Additive: old consumers ignore it
    /// and old JSON (no `parts`) deserializes to an empty vector.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<TurnPart>,
}

/// A bounded page of owner-local Session history, ordered oldest to newest.
/// Native Codex history currently projects user and assistant text only; an
/// empty created_at and turn_number 0 mean the vendor did not supply these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHistoryPage {
    pub turns: Vec<CanonicalTurn>,
    pub next_cursor: Option<String>,
    pub capabilities: SessionHistoryCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHistoryCapabilities {
    pub read_history: bool,
    pub send_message: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeliveryOptions { pub session_id: String, pub provider: String, pub mode: String, pub reason: Option<String> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeQueueRequest { pub text: String, pub request_id: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeQueueReceipt { pub session_id: String, pub request_id: String, pub state: String, pub submission_id: Option<String> }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInventoryStatus {
    pub supported_agents: Vec<String>,
    pub unavailable_agents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInventorySnapshot {
    pub sessions: Vec<SessionSummary>,
    pub status: HostInventoryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub ok: bool,
    pub contracts_version: String,
    pub service: String,
}

impl HealthResponse {
    pub fn ok_meshd() -> Self {
        Self {
            ok: true,
            contracts_version: CONTRACTS_VERSION.to_string(),
            service: "pharos-meshd".to_string(),
        }
    }
}

/// Runtime delivery view for CLI/debug (S1 honesty).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRecord {
    pub id: String,
    pub conversation_id: String,
    pub state: DeliveryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Adapter registration hint published by S5 for S2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterManifest {
    pub id: String,
    pub kind: AdapterKind,
    pub capabilities: Vec<String>,
}

/// Additive manifest entries for the right-panel sections an adapter can supply
/// (REPORT §8: extend `AdapterManifest.capabilities` with `surface:<section>`).
///
/// Only `supported`/`derived` sections are listed: an `unsupported`/`unverified`
/// section must never be advertised to the UI (capability honesty).
pub fn surface_manifest_capabilities(adapter: SurfaceAdapterKind) -> Vec<String> {
    SurfaceSectionKind::all()
        .iter()
        .filter(|section| surface_capability(adapter, **section).is_visible())
        .map(|section| format!("surface:{}", section.as_str()))
        .collect()
}

// ---------------------------------------------------------------------------
// Session-surface HTTP/WS contracts (REPORT §5.5, Phase 2)
// ---------------------------------------------------------------------------

/// One lazy file-tree entry (`GET …/surface/tree`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreeNode {
    pub name: String,
    /// Canonical absolute path, so the client can request the next level.
    pub path: String,
    /// `dir | file | symlink`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// One page of the lazy project file tree (`GET …/surface/tree`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreePage {
    /// Canonical absolute directory this page lists.
    pub path: String,
    pub entries: Vec<FileTreeNode>,
    /// True when the entry cap cut this page short.
    #[serde(default)]
    pub truncated: bool,
}

/// One page of a retained command log (`GET …/surface/commands/{id}/output`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandOutputPage {
    pub command_id: String,
    /// Byte offset of the first returned byte.
    pub offset: u64,
    /// Requested/max page size in bytes.
    pub limit: u64,
    /// Total bytes ever written to the logical log.
    pub total_bytes: u64,
    /// Bytes in this page.
    pub returned_bytes: u64,
    /// True when the retention cap dropped part of the logical log.
    #[serde(default)]
    pub truncated: bool,
    /// True when this command's record was evicted (empty page).
    #[serde(default)]
    pub evicted: bool,
    /// True when the returned bytes are not valid UTF-8 (`content` is lossy).
    #[serde(default)]
    pub lossy: bool,
    /// Lossy UTF-8 text of this page.
    pub content: String,
    /// Offset for the next page, when `hasMore`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    #[serde(default)]
    pub has_more: bool,
}

/// Optional body for `POST …/surface/preview/open`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOpenRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// One frame on `WS …/surface/stream` (separate endpoint from `/api/v1/events`;
/// REPORT §5.4 names are preserved as the `eventType` tags).
// The `Snapshot` replay frame intentionally carries the full surface once on
// connect; boxing it would only add an allocation to the reconnect path.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "eventType", rename_all = "camelCase")]
pub enum SurfaceStreamFrame {
    /// First frame: identifies the session and its current revision.
    #[serde(rename = "session.surface.ready", rename_all = "camelCase")]
    Ready { session_id: String, revision: u64 },
    /// Full snapshot used for `{sinceRevision}` replay / first connect.
    #[serde(rename = "session.surface.snapshot", rename_all = "camelCase")]
    Snapshot { surface: SessionSurface },
    /// A section changed and the surface revision advanced; refetch the snapshot
    /// or the listed sections.
    #[serde(rename = "session.surface.updated", rename_all = "camelCase")]
    Updated {
        session_id: String,
        revision: u64,
        sections: Vec<SurfaceSectionKind>,
    },
    /// Honest error frame (the socket then closes).
    #[serde(rename = "session.surface.error", rename_all = "camelCase")]
    Error { code: String, message: String },
}

/// One frame on `WS …/terminal/{streamId}` (REPORT §5.4 terminal frames).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "eventType", rename_all = "camelCase")]
pub enum TerminalStreamFrame {
    /// Attach acknowledgement with the retained window metadata.
    #[serde(rename = "terminal.attached", rename_all = "camelCase")]
    Attached {
        session_id: String,
        stream_id: String,
        /// Logical offset of the first retained byte.
        window_start: u64,
        total_bytes: u64,
        truncated: bool,
    },
    /// Retained/live output bytes (base64 keeps arbitrary PTY bytes JSON-safe).
    #[serde(rename = "terminal.output", rename_all = "camelCase")]
    Output {
        session_id: String,
        stream_id: String,
        /// Logical byte offset of this chunk.
        offset: u64,
        chunk_base64: String,
    },
    /// The provider closed the stream.
    #[serde(rename = "terminal.closed", rename_all = "camelCase")]
    Closed {
        session_id: String,
        stream_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
    /// The requested terminal control (input/resize) has no provider channel.
    /// Honest explicit refusal rather than a fake success.
    #[serde(rename = "terminal.controlUnsupported", rename_all = "camelCase")]
    ControlUnsupported {
        session_id: String,
        stream_id: String,
        action: String,
        message: String,
    },
    /// Honest error frame (the socket then closes).
    #[serde(rename = "terminal.error", rename_all = "camelCase")]
    Error { code: String, message: String },
}

// ---------------------------------------------------------------------------
// Session-surface ingestion contract (REPORT §8/§9 Phase 3, Phase 2b)
//
// Adapters normalize vendor frames into these items; `pharos-session` applies the
// events to the projection and writes the byte payloads to the `SurfaceStore`.
// Internal transport contract only: no serde, no vendor ids beyond opaque ones.
// ---------------------------------------------------------------------------

/// One ingestion item from an adapter.
///
/// The `Event` variant intentionally carries the full section payload (the
/// projection needs it); boxing would only push an allocation onto every adapter
/// frame for no runtime benefit.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceIngestItem {
    /// Section metadata/state update (full replace for the addressed section).
    Event(SurfaceEvent),
    /// Raw terminal/PTY bytes for a stream (also mirrored to the section preview).
    TerminalOutput {
        session_id: String,
        stream_id: String,
        chunk: Vec<u8>,
    },
    /// Raw retained command-log bytes (addressed by `CommandRun.id`).
    CommandOutput {
        session_id: String,
        command_id: String,
        chunk: Vec<u8>,
    },
    /// Artifact content (deduped by sha256) + optional unified diff.
    Artifact {
        session_id: String,
        artifact: SurfaceArtifactBlob,
    },
}

/// Artifact bytes captured by an adapter.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceArtifactBlob {
    pub artifact_id: String,
    pub path: String,
    /// `added | modified | deleted | renamed | untracked`.
    pub change: String,
    /// Full file bytes when the capture carried them. `None` means the adapter
    /// only captured a diff — the lazy `?as=content` endpoint then answers
    /// `artifactNotFound` instead of fabricating an empty file.
    pub content: Option<Vec<u8>>,
    /// Unified diff text when the capture has it.
    pub diff: Option<String>,
}

// ---------------------------------------------------------------------------
// WebSocket client events (S4 / S6)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "eventType", rename_all = "camelCase")]
pub enum ClientEvent {
    #[serde(rename_all = "camelCase")]
    SessionUpdated { session: SessionSummary },
    #[serde(rename_all = "camelCase")]
    SessionArchived {
        session_id: String,
        archived_at: String,
    },
    #[serde(rename_all = "camelCase")]
    SessionUnarchived { session_id: String },
    #[serde(rename_all = "camelCase")]
    SessionDeleted { session_id: String, permanent: bool },
    #[serde(rename_all = "camelCase")]
    SessionConnectionRestored { session_id: String },
    #[serde(rename_all = "camelCase")]
    TurnStarted { turn: CanonicalTurn },
    #[serde(rename_all = "camelCase")]
    TurnCompleted { turn: CanonicalTurn },
    /// In-progress view of the running turn (honest streaming at the
    /// provider-poll granularity). The final [`Self::TurnCompleted`] replaces
    /// this preview with the complete part list.
    #[serde(rename_all = "camelCase")]
    TurnUpdated { turn: CanonicalTurn },
    #[serde(rename_all = "camelCase")]
    SessionGoalUpdated {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        goal: Option<SessionGoal>,
    },
    #[serde(rename_all = "camelCase")]
    SessionTodosUpdated {
        session_id: String,
        todos: Vec<SessionTodo>,
    },
    #[serde(rename_all = "camelCase")]
    ApprovalRequired { approval: ApprovalRequest },
    #[serde(rename_all = "camelCase")]
    ApprovalUpdated { approval: ApprovalRequest },
    #[serde(rename_all = "camelCase")]
    ApprovalResolved {
        approval_id: String,
        decision: ApprovalDecision,
    },
    #[serde(rename_all = "camelCase")]
    ApprovalWithdrawn { approval_id: String },
    /// The provider/session went away before a decision: hide the card, never
    /// invent a decision (REPORT §4.6).
    #[serde(rename = "approval.expired", rename_all = "camelCase")]
    ApprovalExpired { approval_id: String, reason: String },
    /// Full normalized question batch (REPORT §4.6 dotted names).
    #[serde(rename = "question.requested", rename_all = "camelCase")]
    QuestionRequested { request: QuestionRequest },
    #[serde(rename = "question.resolved", rename_all = "camelCase")]
    QuestionResolved {
        request_id: String,
        outcome: QuestionAnswerDisposition,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<QuestionnaireAnswer>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<String>,
    },
    /// A dsh timed question released the model; the card stays answerable.
    #[serde(rename = "question.pending", rename_all = "camelCase")]
    QuestionPending {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answerable_until_ms: Option<i64>,
    },
    #[serde(rename = "question.expired", rename_all = "camelCase")]
    QuestionExpired { request_id: String, reason: String },
    #[serde(rename_all = "camelCase")]
    ChannelUpdated { channel: ChannelSummary },
    #[serde(rename_all = "camelCase")]
    ThreadUpdated { thread: ThreadSummary },
    #[serde(rename_all = "camelCase")]
    ChatMessageReceived { chat_message: ChatMessage },
    #[serde(rename_all = "camelCase")]
    ChatReceiptUpdated {
        conversation: ConversationRef,
        message_id: String,
        receipt: ChatReceiptState,
    },
    #[serde(rename_all = "camelCase")]
    MemberStatusChanged { member_name: String, status: String },
    #[serde(rename_all = "camelCase")]
    DeliveryStateChanged { delivery: DeliveryRecord },
    #[serde(rename_all = "camelCase")]
    BackendError { error: PharosApiError },
}

// Re-export wake kind for OpenAPI docs.
pub use pharos_protocol::{ChatMentionWake, WebhookKind as ProtocolWebhookKind};

/// Partial OpenAPI contract. Export with the `export_openapi` example.
///
/// Coverage is explicit: this does not yet describe every implemented route or
/// payload. Keep the legacy function name until consumers migrate together.
pub fn openapi_stub_json() -> Value {
    let mut document = serde_json::json!({
        "openapi": "3.0.3",
        "info": {
            "title": "Pharos Backend API",
            "version": CONTRACTS_VERSION,
            "description": "Partial current HTTP contract; coverage metadata identifies operations that still need payload schemas. Not a complete SDK-generation input."
        },
        "x-pharos-coverage": "partial",
        "x-pharos-contract-source": "rust/crates/pharos-api/src/lib.rs",
        "paths": {
            "/health": {
                "get": {
                    "operationId": "health",
                    "responses": { "200": { "description": "ok" } }
                }
            },
            "/api/v1/sessions": {
                "get": { "operationId": "listSessions", "responses": { "200": { "description": "SessionSummary[]" } } }
            },
            "/api/v1/threads": {
                "get": {"operationId":"retiredListThreads","responses":{"410":{"description":"legacyThreadsRouteRetired"}}},
                "post": {"operationId":"retiredCreateThread","responses":{"410":{"description":"legacyThreadsRouteRetired"}}}
            },
            "/api/v1/sessions/{sessionId}/messages": {
                "post": { "operationId": "sendSessionMessage", "responses": { "200": { "description": "CanonicalTurn" } } }
            },
            "/api/v1/sessions/{sessionId}/approval": {
                "post": { "operationId": "resolveApproval", "responses": { "200": { "description": "ok" } } }
            },
            "/api/v1/sessions/{sessionId}/progress": {
                "get": { "operationId": "sessionProgress", "responses": { "200": { "description": "SessionProgress" } } }
            },
            "/api/v1/projects": {
                "get": { "operationId": "listProjects", "responses": { "200": { "description": "ProjectSummary[]" } } }
            },
            "/api/v1/events": {
                "get": {
                    "operationId": "eventsWebSocket",
                    "description": "WebSocket upgrade; frames are ClientEvent JSON",
                    "responses": { "101": { "description": "Switching Protocols" } }
                }
            },
            "/api/v1/sessions/{sessionId}/surface": {
                "get": {
                    "operationId": "sessionSurface",
                    "description": "Union right-panel snapshot: capability flags and small sections. Availability depends on the provider capability.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "sections", "in": "query", "required": false, "schema": { "type": "string" }, "description": "comma-separated SurfaceSectionKind filter" },
                        { "name": "If-None-Match", "in": "header", "required": false, "schema": { "type": "string" }, "description": "last revision token" }
                    ],
                    "responses": {
                        "200": { "description": "SessionSurface" },
                        "304": { "description": "revision unchanged" },
                        "404": { "description": "surfaceNotFound" }
                    }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/{section}": {
                "get": {
                    "operationId": "sessionSurfaceSection",
                    "description": "One section of the union surface (artifacts/images/mcp/subagents/context/cost/...).",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "section", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": { "description": "section payload" },
                        "404": { "description": "surfaceNotFound" },
                        "409": { "description": "sectionUnsupported" }
                    }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/tree": {
                "get": {
                    "operationId": "sessionSurfaceTree",
                    "description": "Lazy project file tree page, sorted, capped, truncation flag.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "path", "in": "query", "required": false, "schema": { "type": "string" } },
                        { "name": "depth", "in": "query", "required": false, "schema": { "type": "integer" } }
                    ],
                    "responses": { "200": { "description": "FileTreeNode[]" } }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/content/{artifactId}": {
                "get": {
                    "operationId": "sessionSurfaceContent",
                    "description": "Artifact bytes / text / unified diff (`as=content|diff`), range-capable.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "artifactId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "as", "in": "query", "required": false, "schema": { "type": "string", "enum": ["content", "diff"] } }
                    ],
                    "responses": {
                        "200": { "description": "content bytes / text / diff" },
                        "404": { "description": "artifactNotFound" },
                        "413": { "description": "contentTooLarge" }
                    }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/images/{imageId}": {
                "get": {
                    "operationId": "sessionSurfaceImage",
                    "description": "Image bytes with preserved mime.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "imageId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": { "description": "image bytes" } }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output": {
                "get": {
                    "operationId": "sessionSurfaceCommandOutput",
                    "description": "Paged/lossy command output (offset/limit) with truncation flag.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "commandId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "offset", "in": "query", "required": false, "schema": { "type": "integer" } },
                        { "name": "limit", "in": "query", "required": false, "schema": { "type": "integer" } }
                    ],
                    "responses": { "200": { "description": "CommandOutputPage" } }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/stream": {
                "get": {
                    "operationId": "sessionSurfaceStream",
                    "description": "WebSocket upgrade; ClientEvent surface deltas, `{sinceRevision}` replay from the store.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "sinceRevision", "in": "query", "required": false, "schema": { "type": "integer" } }
                    ],
                    "responses": { "101": { "description": "Switching Protocols" } }
                }
            },
            "/api/v1/sessions/{sessionId}/terminal/{streamId}": {
                "get": {
                    "operationId": "sessionTerminalStream",
                    "description": "WebSocket upgrade; terminal attach/input/resize frames.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "streamId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "101": { "description": "Switching Protocols" } }
                }
            },
            "/api/v1/sessions/{sessionId}/surface/preview/open": {
                "post": {
                    "operationId": "sessionSurfacePreviewOpen",
                    "description": "Open a document/browser preview when the provider supports it.",
                    "parameters": [
                        { "name": "sessionId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": { "description": "PreviewSection" },
                        "409": { "description": "previewUnsupported" }
                    }
                }
            }
        },
        "x-pharos-webhook-kinds": ["thread-mention", "hitl-request"],
        "x-pharos-contracts-version": CONTRACTS_VERSION,
        "x-pharos-session-surface-version": SESSION_SURFACE_CONTRACT_VERSION,
        "x-pharos-surface-error-codes": [
            "surfaceNotFound", "sectionUnsupported", "artifactNotFound",
            "contentTooLarge", "previewUnsupported"
        ]
    });
    document["components"] = serde_json::json!({"schemas": {
        "HealthResponse": {
            "type": "object",
            "required": ["ok", "contractsVersion", "service"],
            "properties": {
                "ok": {"type": "boolean"},
                "contractsVersion": {"type": "string"},
                "service": {"type": "string"}
            }
        }
    }});
    let health = &mut document["paths"]["/health"]["get"];
    health["responses"]["200"]["content"] = serde_json::json!({
        "application/json": {"schema": {"$ref": "#/components/schemas/HealthResponse"}}
    });
    health["x-pharos-schema-status"] = serde_json::json!("complete");
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::grokbot;

    #[test]
    fn retired_group_events_are_rejected_by_contract_02() {
        for event in [
            serde_json::json!({"eventType":"threadMessageReceived","threadMessage":{"id":"m","threadId":"old-group","senderId":"human","senderName":"Human","text":"retired","timestamp":"before","receipt":"pending"}}),
            serde_json::json!({"eventType":"threadReceiptUpdated","threadId":"old-group","messageId":"m","receipt":"pending"}),
        ] {
            assert!(
                serde_json::from_value::<ClientEvent>(event).is_err(),
                "retired group event must not acquire a canonical scope"
            );
        }
    }

    #[test]
    fn contracts_version() {
        assert_eq!(CONTRACTS_VERSION, "0.8.0");
        assert_eq!(HealthResponse::ok_meshd().contracts_version, "0.8.0");
    }

    #[test]
    fn reply_request_grokbot_member() {
        let req = ReplyChatMessageRequest {
            as_member: grokbot::MEMBER_ID.to_string(),
            text: "hi".into(),
            message_id: Some("m1".into()),
            target_member_ids: Vec::new(),
            idempotency_key: None,
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["asMember"], "grokbot");
    }

    #[test]
    fn client_event_tag() {
        let ev = ClientEvent::ApprovalWithdrawn {
            approval_id: "a1".into(),
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["eventType"], "approvalWithdrawn");
        assert_eq!(v["approvalId"], "a1");
    }

    #[test]
    fn openapi_stub_cannot_advertise_retired_group_success_routes() {
        let doc = openapi_stub_json();
        assert!(
            doc["paths"]
                .get("/api/v1/threads/{threadId}/reply")
                .is_none()
        );
        assert!(
            doc["paths"]
                .get("/api/v1/threads/{threadId}/messages")
                .is_none()
        );
        for method in ["get", "post"] {
            assert!(
                doc["paths"]["/api/v1/threads"][method]["responses"]
                    .get("410")
                    .is_some()
            );
            assert!(
                doc["paths"]["/api/v1/threads"][method]["responses"]
                    .get("200")
                    .is_none()
            );
        }
        assert_eq!(doc["info"]["version"], "0.8.0");
    }

    #[test]
    fn question_events_use_dotted_serde_names() {
        let request = QuestionRequest {
            request_id: "q1".into(),
            session_id: "s1".into(),
            scope: None,
            native: NativeRef::new(
                Provider::Dsh,
                Transport::EventWaterfall,
                "user-questions/request",
            ),
            intent: QuestionIntent::Generic,
            title: None,
            questions: vec![Question::new("style", "Which style?")],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        };
        let v = serde_json::to_value(ClientEvent::QuestionRequested {
            request: request.clone(),
        })
        .unwrap();
        assert_eq!(v["eventType"], "question.requested");
        assert_eq!(v["request"]["questions"][0]["prompt"], "Which style?");
        assert_eq!(v["request"]["native"]["provider"], "dsh");
        assert_eq!(v["request"]["native"]["transport"], "event-waterfall");

        let expired = serde_json::to_value(ClientEvent::QuestionExpired {
            request_id: "q1".into(),
            reason: "provider-gone".into(),
        })
        .unwrap();
        assert_eq!(expired["eventType"], "question.expired");
        let approval_expired = serde_json::to_value(ClientEvent::ApprovalExpired {
            approval_id: "a1".into(),
            reason: "timeout".into(),
        })
        .unwrap();
        assert_eq!(approval_expired["eventType"], "approval.expired");
    }

    #[test]
    fn question_outcome_accepts_accepted_alias() {
        let outcome: QuestionAnswerDisposition = serde_json::from_str("\"accepted\"").unwrap();
        assert_eq!(outcome, QuestionAnswerDisposition::Answered);
        let answered: QuestionAnswerDisposition = serde_json::from_str("\"answered\"").unwrap();
        assert_eq!(answered, QuestionAnswerDisposition::Answered);
    }

    #[test]
    fn legacy_question_redaction_never_keeps_the_secret() {
        let questions = vec![Question {
            secret: true,
            ..Question::new("api_key", "Token")
        }];
        let redacted = redact_question_answers(
            &questions,
            &[QuestionnaireAnswer {
                question_id: "api_key".into(),
                selected: vec![],
                text: Some("dummy-secret".into()),
            }],
        );
        assert_eq!(redacted[0].text.as_deref(), Some(SECRET_ANSWER_PLACEHOLDER));
        assert!(
            !serde_json::to_string(&redacted)
                .unwrap()
                .contains("dummy-secret")
        );
    }

    #[test]
    fn api_error_roundtrip() {
        let body = ErrorBody::new(PharosApiError::ThreadNotFound { id: "t1".into() });
        let raw = serde_json::to_string(&body).unwrap();
        let back: ErrorBody = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, body);
    }
}

// ---------------------------------------------------------------------------
// Provider HITL capability flags (UI source of truth)
// ---------------------------------------------------------------------------

/// One provider's HITL capability flags. The UI shows a control only when the
/// provider (or this request's `availableChoices`) can express it; adapters
/// never invent a decision the vendor has no wire form for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHitlCapabilities {
    pub provider: String,
    pub approvals: ApprovalCapabilities,
    pub questions: QuestionCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalCapabilities {
    pub allow_once: bool,
    pub allow_session: bool,
    pub allow_always: bool,
    pub deny: bool,
    pub cancel: bool,
    /// Provider-proposed amendments (exec policy, network rules, permission
    /// updates) that must be carried on the request/decision.
    pub amendments: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionCapabilities {
    pub single: bool,
    pub multi: bool,
    pub free_text: bool,
    /// A free-text "Other" row in addition to options.
    pub other: bool,
    /// A masked secret answer. True only where the provider truly exposes it.
    pub secret: bool,
    pub form_bool: bool,
    pub form_number: bool,
    pub form_enum: bool,
    pub form_array: bool,
    pub batch: bool,
    pub intent_plan_review: bool,
    pub intent_confirm: bool,
    pub timeout: bool,
    pub skip: bool,
    pub option_preview: bool,
    pub option_description: bool,
}

fn caps(provider: &str, a: [bool; 6], q: [bool; 16]) -> ProviderHitlCapabilities {
    ProviderHitlCapabilities {
        provider: provider.to_owned(),
        approvals: ApprovalCapabilities {
            allow_once: a[0],
            allow_session: a[1],
            allow_always: a[2],
            deny: a[3],
            cancel: a[4],
            amendments: a[5],
        },
        questions: QuestionCapabilities {
            single: q[0],
            multi: q[1],
            free_text: q[2],
            other: q[3],
            secret: q[4],
            form_bool: q[5],
            form_number: q[6],
            form_enum: q[7],
            form_array: q[8],
            batch: q[9],
            intent_plan_review: q[10],
            intent_confirm: q[11],
            timeout: q[12],
            skip: q[13],
            option_preview: q[14],
            option_description: q[15],
        },
    }
}

/// Unified per-provider capability flags (see `PROVIDER_SUPPORT.md`).
/// `unverified` provider paths (Antigravity elicitation, Cursor ACP free text)
/// are `false` here: nothing is claimed that has no captured frame.
pub fn hitl_capabilities_for(provider: &str) -> Option<ProviderHitlCapabilities> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "codex" => Some(caps(
            "codex",
            [true, false, false, true, false, true],
            // single, multi(no), freetext(isOther), other, secret, forms…,
            // batch, plan-review(no), confirm(no), timeout, skip, preview, desc
            [
                true, false, true, true, true, false, false, false, false, true, false, false,
                true, true, false, true,
            ],
        )),
        "dsh" => Some(caps(
            "dsh",
            [true, false, false, true, true, false],
            [
                true, true, true, true, false, false, false, false, false, true, true, true, true,
                true, false, true,
            ],
        )),
        "claude" | "claude-code" | "claudecode" => Some(caps(
            "claude",
            [true, true, true, true, true, true],
            [
                true, true, true, true, false, false, false, false, false, true, false, false,
                true, true, true, true,
            ],
        )),
        "cursor-acp" | "cursor_acp" => Some(caps(
            "cursor-acp",
            [true, false, true, true, true, false],
            [
                true, true, false, false, false, false, false, false, false, true, false, false,
                false, true, false, false,
            ],
        )),
        // The argv `cursor-agent` adapter has no request/reply channel.
        "cursor" => Some(caps(
            "cursor",
            [false, false, false, false, false, false],
            [
                false, false, false, false, false, false, false, false, false, false, false, false,
                false, false, false, false,
            ],
        )),
        // Antigravity: permission approvals evidenced; question/elicitation path
        // is unverified and must not be advertised.
        "agy" | "antigravity" => Some(caps(
            "agy",
            [true, false, false, true, true, false],
            [
                false, false, false, false, false, false, false, false, false, false, false, false,
                false, false, false, false,
            ],
        )),
        "mcp" => Some(caps(
            "mcp",
            [false, false, false, false, false, false],
            [
                true, true, true, true, false, true, true, true, true, false, false, false, false,
                false, false, true,
            ],
        )),
        _ => None,
    }
}

/// Conversions from the composer-band progress DTOs (`SessionGoal`/`SessionTodo`,
/// REPORT §5.2/§5.3) into the additive protocol section payloads. The reverse
/// direction is not provided: the surface never writes back into goals/todos.
impl From<SessionGoal> for pharos_protocol::session_surface::SurfaceGoal {
    fn from(goal: SessionGoal) -> Self {
        Self {
            objective: goal.objective,
            status: goal.status,
        }
    }
}

impl From<SessionTodo> for pharos_protocol::session_surface::SurfaceTodo {
    fn from(todo: SessionTodo) -> Self {
        Self {
            text: todo.text,
            status: todo.status.into(),
            priority: todo.priority,
        }
    }
}

impl From<TodoStatus> for pharos_protocol::session_surface::SurfaceTodoStatus {
    fn from(status: TodoStatus) -> Self {
        match status {
            TodoStatus::Pending => Self::Pending,
            TodoStatus::InProgress => Self::InProgress,
            TodoStatus::Completed => Self::Completed,
            TodoStatus::Unknown => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod session_surface_tests {
    use super::*;

    #[test]
    fn surface_contract_reexports_are_additive() {
        assert_eq!(SESSION_SURFACE_CONTRACT_VERSION, 1);
        // Session surfaces have their own version within the HTTP contract.
        assert_eq!(CONTRACTS_VERSION, "0.8.0");
        assert_eq!(
            session_surface_capability_entries_for_test(SurfaceAdapterKind::Codex).len(),
            SurfaceSectionKind::all().len()
        );
    }

    fn session_surface_capability_entries_for_test(
        adapter: SurfaceAdapterKind,
    ) -> Vec<SurfaceCapabilityEntry> {
        surface_capability_entries(adapter)
    }

    #[test]
    fn progress_conversions_keep_wire_shapes() {
        let goal = SessionGoal {
            objective: "fake objective".into(),
            status: "in_progress".into(),
        };
        let section_goal: pharos_protocol::session_surface::SurfaceGoal = goal.into();
        assert_eq!(section_goal.objective, "fake objective");
        assert_eq!(section_goal.status, "in_progress");

        for (api_status, section_status) in [
            (
                TodoStatus::Pending,
                pharos_protocol::session_surface::SurfaceTodoStatus::Pending,
            ),
            (
                TodoStatus::InProgress,
                pharos_protocol::session_surface::SurfaceTodoStatus::InProgress,
            ),
            (
                TodoStatus::Completed,
                pharos_protocol::session_surface::SurfaceTodoStatus::Completed,
            ),
            (
                TodoStatus::Unknown,
                pharos_protocol::session_surface::SurfaceTodoStatus::Unknown,
            ),
        ] {
            let todo = SessionTodo {
                text: "fake todo".into(),
                status: api_status,
                priority: None,
            };
            let section_todo: pharos_protocol::session_surface::SurfaceTodo = todo.into();
            assert_eq!(section_todo.status, section_status);
            assert_eq!(
                serde_json::to_value(section_todo).unwrap()["status"],
                serde_json::to_value(api_status).unwrap()
            );
        }
    }

    #[test]
    fn openapi_describes_the_additive_surface_routes_without_handlers() {
        let doc = openapi_stub_json();
        let expected = [
            ("/api/v1/sessions/{sessionId}/surface", "sessionSurface"),
            (
                "/api/v1/sessions/{sessionId}/surface/{section}",
                "sessionSurfaceSection",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/tree",
                "sessionSurfaceTree",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/content/{artifactId}",
                "sessionSurfaceContent",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/images/{imageId}",
                "sessionSurfaceImage",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output",
                "sessionSurfaceCommandOutput",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/stream",
                "sessionSurfaceStream",
            ),
            (
                "/api/v1/sessions/{sessionId}/terminal/{streamId}",
                "sessionTerminalStream",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/preview/open",
                "sessionSurfacePreviewOpen",
            ),
        ];
        for (path, operation_id) in expected {
            let operations = doc["paths"]
                .get(path)
                .unwrap_or_else(|| panic!("missing OpenAPI path {path}"));
            let described = operations.as_object().expect("operations object");
            assert!(
                described
                    .values()
                    .any(|operation| { operation["operationId"].as_str() == Some(operation_id) }),
                "{path} must describe operation {operation_id}"
            );
        }
        assert_eq!(doc["info"]["version"], CONTRACTS_VERSION);
        assert_eq!(doc["x-pharos-session-surface-version"], 1);
        let codes = doc["x-pharos-surface-error-codes"]
            .as_array()
            .expect("surface error codes");
        assert!(codes.iter().any(|code| code == "sectionUnsupported"));
    }

    #[test]
    fn surface_route_helpers_match_the_openapi_paths() {
        let id = "sess-fake";
        assert_eq!(
            routes::session_surface(id),
            "/api/v1/sessions/sess-fake/surface"
        );
        assert_eq!(
            routes::session_surface_section(id, SurfaceSectionKind::Todos),
            "/api/v1/sessions/sess-fake/surface/todos"
        );
        assert_eq!(
            routes::session_surface_stream(id),
            "/api/v1/sessions/sess-fake/surface/stream"
        );
        assert_eq!(
            routes::session_terminal_stream(id, "stream-1"),
            "/api/v1/sessions/sess-fake/terminal/stream-1"
        );
    }

    // ------------------------------------------------------------------
    // Turn parts (Phase 3b): wire shape is the cross-language contract.
    // ------------------------------------------------------------------

    fn sample_parts() -> Vec<TurnPart> {
        vec![
            TurnPart::UserText {
                text: "hello".into(),
            },
            TurnPart::Step { step: 1 },
            TurnPart::Reasoning {
                text: "thinking".into(),
                summary: None,
            },
            TurnPart::Text {
                text: "answer".into(),
            },
            TurnPart::ToolCall {
                call_id: "call_1".into(),
                name: "bash".into(),
                status: ToolCallStatus::Completed,
                input: Some(r#"{"command":"pwd"}"#.into()),
                output: Some("/ws\n[exit code: 0]".into()),
                exit_code: Some(0),
                diff: None,
                error: None,
                meta: Some(serde_json::json!({"cwd": "/ws"})),

            subagent: None,},
            TurnPart::Usage {
                input_tokens: Some(10),
                output_tokens: Some(2),
                cached_input_tokens: Some(4),
                reasoning_tokens: None,
                context_window: Some(1_000_000),
                used_tokens: None,
                provider: Some("opencode-go".into()),
                model: Some("deepseek-v4.1-flash".into()),
            },
            TurnPart::Error {
                code: Some("ABORTED".into()),
                message: "turn aborted".into(),
            },
        ]
    }

    #[test]
    fn turn_part_wire_shapes_are_the_cross_language_contract() {
        let values: Vec<serde_json::Value> = sample_parts()
            .iter()
            .map(|part| serde_json::to_value(part).expect("serialize"))
            .collect();

        assert_eq!(
            values[0],
            serde_json::json!({"type": "userText", "text": "hello"})
        );
        assert_eq!(values[1], serde_json::json!({"type": "step", "step": 1}));
        assert_eq!(
            values[2],
            serde_json::json!({"type": "reasoning", "text": "thinking"})
        );
        assert_eq!(
            values[3],
            serde_json::json!({"type": "text", "text": "answer"})
        );
        assert_eq!(
            values[4],
            serde_json::json!({
                "type": "toolCall",
                "callId": "call_1",
                "name": "bash",
                "status": "completed",
                "input": "{\"command\":\"pwd\"}",
                "output": "/ws\n[exit code: 0]",
                "exitCode": 0,
                "meta": {"cwd": "/ws"},
            })
        );
        assert_eq!(
            values[5],
            serde_json::json!({
                "type": "usage",
                "inputTokens": 10,
                "outputTokens": 2,
                "cachedInputTokens": 4,
                "contextWindow": 1_000_000,
                "provider": "opencode-go",
                "model": "deepseek-v4.1-flash",
            })
        );
        assert_eq!(
            values[6],
            serde_json::json!({"type": "error", "code": "ABORTED", "message": "turn aborted"})
        );

        // Reasoning summary is only present when the provider reported one.
        let with_summary = TurnPart::Reasoning {
            text: "thinking".into(),
            summary: Some("short".into()),
        };
        assert_eq!(
            serde_json::to_value(&with_summary).unwrap(),
            serde_json::json!({"type": "reasoning", "text": "thinking", "summary": "short"})
        );

        // Every part round-trips byte-for-byte through JSON.
        for (part, value) in sample_parts().iter().zip(values.iter()) {
            let raw = serde_json::to_string(part).unwrap();
            let back: TurnPart = serde_json::from_str(&raw).unwrap();
            assert_eq!(&back, part);
            assert_eq!(&serde_json::to_value(&back).unwrap(), value);
        }
    }

    #[test]
    fn tool_call_status_uses_camel_case_wire_names() {
        for (status, wire) in [
            (ToolCallStatus::Preparing, "preparing"),
            (ToolCallStatus::Running, "running"),
            (ToolCallStatus::Completed, "completed"),
            (ToolCallStatus::Failed, "failed"),
            (ToolCallStatus::Interrupted, "interrupted"),
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!(wire)
            );
            assert_eq!(
                serde_json::from_value::<ToolCallStatus>(serde_json::json!(wire)).unwrap(),
                status
            );
        }
    }

    #[test]
    fn canonical_turn_parts_are_additive_on_the_wire() {
        // Old history JSON (no `parts`) still deserializes.
        let legacy = serde_json::json!({
            "turnId": "turn_1",
            "sessionId": "s1",
            "turnNumber": 1,
            "status": "completed",
            "createdAt": "2026-11-13T00:00:00Z",
            "assistantText": ["hi"],
        });
        let turn: CanonicalTurn = serde_json::from_value(legacy.clone()).unwrap();
        assert!(turn.parts.is_empty());
        // An empty part list is omitted, so old consumers see the old shape.
        let empty = CanonicalTurn {
            turn_id: "turn_1".into(),
            session_id: "s1".into(),
            turn_number: 1,
            status: TurnStatus::Completed,
            created_at: "2026-11-13T00:00:00Z".into(),
            completed_at: None,
            assistant_text: vec!["hi".into()],
            parts: Vec::new(),
        };
        let value = serde_json::to_value(&empty).unwrap();
        assert!(value.get("parts").is_none());
        assert_eq!(value["assistantText"], serde_json::json!(["hi"]));

        // Real parts serialize alongside the old fields.
        let mut with_parts = empty.clone();
        with_parts.parts = vec![TurnPart::UserText { text: "hi".into() }];
        let value = serde_json::to_value(&with_parts).unwrap();
        assert_eq!(
            value["parts"],
            serde_json::json!([{"type": "userText", "text": "hi"}])
        );
        let back: CanonicalTurn = serde_json::from_value(value).unwrap();
        assert_eq!(back, with_parts);
    }

    #[test]
    fn turn_updated_client_event_shape() {
        let turn = CanonicalTurn {
            turn_id: "turn_2".into(),
            session_id: "s1".into(),
            turn_number: 2,
            status: TurnStatus::InProgress,
            created_at: "2026-11-13T00:00:00Z".into(),
            completed_at: None,
            assistant_text: Vec::new(),
            parts: vec![
                TurnPart::UserText {
                    text: "hello".into(),
                },
                TurnPart::Text {
                    text: "partial".into(),
                },
            ],
        };
        let value = serde_json::to_value(ClientEvent::TurnUpdated { turn }).unwrap();
        assert_eq!(value["eventType"], "turnUpdated");
        assert_eq!(value["turn"]["turnId"], "turn_2");
        assert_eq!(value["turn"]["status"], "in_progress");
        assert_eq!(value["turn"]["parts"][0]["type"], "userText");
        assert_eq!(value["turn"]["parts"][1]["text"], "partial");
    }
}

/// Owner-scoped request for a durable interruption of one original request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeInterruptRequest {
    pub request_id: String,
    pub interrupt_operation_id: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeInterruptState { Pending, Unknown, Dispatched, Terminal, NotFound }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeInterruptTerminal { Cancelled, Completed, Failed }
/// A receipt never implies cancellation unless an exact canonical terminal says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeInterruptReceipt {
    pub session_id: String,
    pub operation_id: String,
    pub request_id: Option<String>,
    pub turn_id: Option<String>,
    pub state: NodeInterruptState,
    pub terminal_status: Option<NodeInterruptTerminal>,
}
fn node_interrupt_id_valid(v: &str) -> bool { !v.is_empty() && v.len() <= 128 && !v.chars().any(char::is_control) }
impl NodeInterruptRequest {
    pub fn validate(&self) -> bool { node_interrupt_id_valid(&self.request_id) && node_interrupt_id_valid(&self.interrupt_operation_id) && self.request_id != self.interrupt_operation_id }
}
impl NodeInterruptReceipt {
    pub fn validate(&self) -> bool {
        if !node_interrupt_id_valid(&self.session_id) || !node_interrupt_id_valid(&self.operation_id) { return false; }
        match self.state {
            NodeInterruptState::NotFound => self.request_id.is_none() && self.turn_id.is_none() && self.terminal_status.is_none(),
            NodeInterruptState::Pending => self.request_id.as_deref().is_some_and(node_interrupt_id_valid) && self.turn_id.is_none() && self.terminal_status.is_none(),
            NodeInterruptState::Unknown | NodeInterruptState::Dispatched => self.request_id.as_deref().is_some_and(node_interrupt_id_valid) && self.turn_id.as_deref().is_some_and(node_interrupt_id_valid) && self.terminal_status.is_none(),
            NodeInterruptState::Terminal => self.request_id.as_deref().is_some_and(node_interrupt_id_valid) && self.turn_id.as_deref().is_some_and(node_interrupt_id_valid) && self.terminal_status.is_some(),
        }
    }
}

#[cfg(test)]
mod interrupt_wire_tests {
    use super::*;
    #[test]
    fn interrupt_receipt_state_invariants_and_utf8_bytes() {
        let mut value=NodeInterruptReceipt {session_id:"s".into(),operation_id:"op".into(),request_id:Some("r".into()),turn_id:Some("t".into()),state:NodeInterruptState::Terminal,terminal_status:Some(NodeInterruptTerminal::Cancelled)};
        assert!(value.validate());
        for terminal in [NodeInterruptTerminal::Cancelled,NodeInterruptTerminal::Completed,NodeInterruptTerminal::Failed] { value.terminal_status=Some(terminal); assert!(value.validate()); }
        value.terminal_status=None;assert!(!value.validate());
        value.state=NodeInterruptState::NotFound;assert!(!value.validate());
        value.request_id=None;value.turn_id=None;assert!(value.validate());
        assert!(!NodeInterruptRequest {request_id:"é".repeat(65),interrupt_operation_id:"op".into()}.validate());
        assert!(!NodeInterruptRequest {request_id:"r".into(),interrupt_operation_id:"bad\nid".into()}.validate());
        assert!(!NodeInterruptRequest {request_id:"same".into(),interrupt_operation_id:"same".into()}.validate());
        assert!(serde_json::from_str::<NodeInterruptRequest>(r#"{"requestId":"r","interruptOperationId":"op","extra":1}"#).is_err());
    }
}
