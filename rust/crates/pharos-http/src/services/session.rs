//! Session / HITL / Goal service trait — owned by S2; S4 only mounts it.

use async_trait::async_trait;
use pharos_api::{
    AdapterKind, CanonicalTurn, HostDescriptor, HostInventorySnapshot, NewSessionTarget,
    PharosApiError, ProjectSummary, ProviderHitlCapabilities, ResolveApprovalRequest,
    SendSessionMessageRequest, SessionActivityItem, SessionActivityStatus,
    SessionLifecycleCapabilities, SessionLifecycleRequest,
    SessionLifecycleResponse as WireSessionLifecycleResponse, SessionProgress, SessionSummary,
    SteerSessionRequest,
};
use pharos_hitl::{QuestionnaireAnswer, StoredDecision};
use pharos_session::ArchivedFilter;
use serde::{Deserialize, Serialize};

/// Validation bound for a session model id.
pub const MAX_SESSION_MODEL_LEN: usize = 120;
/// Accepted session mode values (safe = approvals on-request, yolo = never).
pub const SESSION_MODES: [&str; 2] = ["safe", "yolo"];
/// Prefix of `PharosApiError::OperationFailed` messages that the HTTP layer
/// maps to the extension `unsupportedField` error (502).
pub const UNSUPPORTED_FIELD_PREFIX: &str = "unsupported field `";
/// Prefix of `PharosApiError::OperationFailed` messages that the HTTP layer
/// maps to the extension `unsupportedOperation` error (502).
pub const UNSUPPORTED_OPERATION_PREFIX: &str = "unsupported operation `";
/// Prefix of `PharosApiError::Conflict` messages for `409 idempotencyConflict`.
pub const IDEMPOTENCY_CONFLICT_PREFIX: &str = "idempotencyConflict:";
/// Prefix of `PharosApiError::Conflict` messages for `409 sessionActive`.
pub const SESSION_ACTIVE_PREFIX: &str = "sessionActive:";
/// Prefix of `PharosApiError::InvalidRequest` messages for `400 directoryUnreadable`.
pub const DIRECTORY_UNREADABLE_PREFIX: &str = "directoryUnreadable:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActivePayload {
    pub session_id: String,
    pub message: String,
    pub activity: Vec<SessionActivityItem>,
}

/// An honestly-unsupported session configuration field.
pub fn unsupported_field(field: &str, reason: impl std::fmt::Display) -> PharosApiError {
    PharosApiError::OperationFailed {
        message: format!("{UNSUPPORTED_FIELD_PREFIX}{field}`: {reason}"),
    }
}

/// An honestly-unsupported session operation.
pub fn unsupported_operation(operation: &str, reason: impl std::fmt::Display) -> PharosApiError {
    PharosApiError::OperationFailed {
        message: format!("{UNSUPPORTED_OPERATION_PREFIX}{operation}`: {reason}"),
    }
}

/// Encode `409 sessionActive` with structured `activity` items.
pub fn session_active_error(
    session_id: &str,
    message: impl Into<String>,
    activity: Vec<SessionActivityItem>,
) -> PharosApiError {
    let payload = SessionActivePayload {
        session_id: session_id.to_owned(),
        message: message.into(),
        activity,
    };
    let encoded = serde_json::to_string(&payload).unwrap_or_default();
    PharosApiError::Conflict {
        message: format!("{SESSION_ACTIVE_PREFIX}{encoded}"),
    }
}

/// Encode `409 idempotencyConflict`.
pub fn idempotency_conflict_error(message: impl Into<String>) -> PharosApiError {
    PharosApiError::Conflict {
        message: format!("{IDEMPOTENCY_CONFLICT_PREFIX}{}", message.into()),
    }
}

/// Encode `400 directoryUnreadable`.
pub fn directory_unreadable_error(path: &str, message: impl Into<String>) -> PharosApiError {
    PharosApiError::InvalidRequest {
        message: format!("{DIRECTORY_UNREADABLE_PREFIX}{path}: {}", message.into()),
    }
}

/// `POST /api/v1/sessions/{id}/hooks` body (G7 unified provider lifecycle hook).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHookRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `POST /api/v1/sessions/{id}/hooks` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHookResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub event: String,
    pub status: SessionActivityStatus,
    pub session: SessionSummary,
}

/// Normalize a provider hook event name (`working`, `needs_human`, `idle`,
/// `stopped`, `stop`, `session_end`, `turn_complete`, etc.) to `SessionActivityStatus`.
pub fn parse_provider_hook_event(event: &str) -> Result<SessionActivityStatus, PharosApiError> {
    let trimmed = event.trim();
    let normalized = trimmed.to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "working" | "turn_start" | "turn_started" | "started" | "running" | "userpromptsubmit"
        | "user_prompt_submit" | "pretooluse" | "posttooluse" => Ok(SessionActivityStatus::Working),
        "needs_human" | "needshuman" | "needs_input" | "permission" | "permission_request"
        | "approval" | "waiting_input" | "blocked" | "permissionrequest" => {
            Ok(SessionActivityStatus::NeedsHuman)
        }
        "idle" | "turn_complete" | "turn_completed" | "ready" | "waiting" | "stop"
        | "session_start" | "sessionstart" | "resume" | "resumed" => {
            Ok(SessionActivityStatus::Idle)
        }
        "stopped" | "session_end" | "sessionend" | "ended" | "offline" | "exit" | "exited" => {
            Ok(SessionActivityStatus::Stopped)
        }
        "unknown" | "disconnected" | "stopfailure" => Ok(SessionActivityStatus::Unknown),
        _ => Err(PharosApiError::InvalidRequest {
            message: format!("unsupported provider hook event `{trimmed}`"),
        }),
    }
}

/// One card on a Channel's durable Human Kanban Board (G7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelKanbanCardView {
    pub card_id: String,
    pub channel_id: String,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_reason: Option<String>,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ChannelKanbanCardView {
    pub fn from_record(record: pharos_session::ChannelKanbanCardRecord) -> Self {
        Self {
            card_id: record.card_id,
            channel_id: record.channel_id,
            title: record.title,
            status: record.status,
            assignee_member_id: record.assignee_member_id,
            session_id: record.session_id,
            blocker_reason: record.blocker_reason,
            position: record.position,
            created_at_ms: record.created_at_ms,
            updated_at_ms: record.updated_at_ms,
        }
    }
}

/// `GET` / `DELETE` response for a Channel's Kanban Board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelKanbanBoardResponse {
    pub channel_id: String,
    pub cards: Vec<ChannelKanbanCardView>,
}

/// `POST /api/v1/channels/{id}/kanban` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateChannelKanbanCardRequest {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_reason: Option<String>,
}

/// `PATCH /api/v1/channels/{id}/kanban/{cardId}` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateChannelKanbanCardRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
}

/// `POST /api/v1/threads/{id}/superagent/dispatch` body (G7).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperAgentDispatchRequest {
    pub objective: String,
    #[serde(default)]
    pub max_rounds: Option<u32>,
    #[serde(default)]
    pub tasks: Option<Vec<String>>,
    /// Production automatic per-target delivery budget, not synthetic rounds.
    #[serde(default)]
    pub max_automatic_deliveries: Option<u32>,
}

/// `POST /api/v1/threads/{id}/superagent/dispatch` response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperAgentDispatchResponse {
    pub thread_id: String,
    pub objective: String,
    pub max_rounds: u32,
    pub rounds_executed: u32,
    pub summary_message_id: String,
    pub cards: Vec<ChannelKanbanCardView>,
}

/// `GET/PATCH /api/v1/sessions/{id}/config` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigView {
    pub session_id: String,
    /// Whether the configured adapter exposes any configuration at all.
    pub supported: bool,
    /// Field ids the adapter can read/write (`model`, `mode`, …).
    pub supported_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub models: Vec<String>,
    pub modes: Vec<ConfigModeOption>,
    pub capabilities: SessionCapabilities,
    /// True when writes are impossible (nothing to change, or view-only).
    pub readonly: bool,
}

impl SessionConfigView {
    /// Honest empty view for adapters that cannot report configuration.
    pub fn unsupported(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            supported: false,
            supported_fields: Vec::new(),
            model: None,
            mode: None,
            models: Vec::new(),
            modes: Vec::new(),
            capabilities: SessionCapabilities::default(),
            readonly: true,
        }
    }
}

/// One selectable session mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigModeOption {
    pub value: String,
    pub name: String,
}

/// The two standard modes, for services that can report a mode control.
pub fn standard_modes() -> Vec<ConfigModeOption> {
    vec![
        ConfigModeOption {
            value: "safe".into(),
            name: "Safe".into(),
        },
        ConfigModeOption {
            value: "yolo".into(),
            name: "YOLO".into(),
        },
    ]
}

/// Honest capability flags surfaced to the UI (controls stay disabled when
/// false; the server answers explicit errors rather than pretending).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCapabilities {
    pub attachments: bool,
    pub commands: bool,
    pub stop: bool,
    pub revive: bool,
    #[serde(default)]
    pub lifecycle: SessionLifecycleCapabilities,
}

/// `PATCH /api/v1/sessions/{id}/config` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

impl SessionConfigPatch {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.mode.is_none()
    }

    /// Validate the patch without touching any adapter state.
    pub fn validate(&self) -> Result<(), String> {
        if self.is_empty() {
            return Err("configuration patch must set at least one field".into());
        }
        if let Some(model) = &self.model {
            let model = model.trim();
            if model.is_empty() {
                return Err("model must not be blank".into());
            }
            if model.chars().count() > MAX_SESSION_MODEL_LEN {
                return Err(format!(
                    "model must be at most {MAX_SESSION_MODEL_LEN} chars"
                ));
            }
        }
        if let Some(mode) = &self.mode
            && !SESSION_MODES.contains(&mode.trim())
        {
            return Err(format!(
                "mode must be one of {:?}, got {mode:?}",
                SESSION_MODES
            ));
        }
        Ok(())
    }
}

/// `POST /api/v1/sessions/{id}/stop|revive` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLifecycleResponse {
    pub ok: bool,
    pub session_id: String,
    pub status: String,
}

/// One queued follow-up prompt attached to a session (`G6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueItemView {
    pub item_id: String,
    pub session_id: String,
    pub text: String,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub state: String,
}

/// Response from `GET/POST/PATCH/DELETE /api/v1/sessions/{id}/queue*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueListResponse {
    pub session_id: String,
    pub items: Vec<SessionQueueItemView>,
}

/// Request body for `POST /api/v1/sessions/{id}/queue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueSessionPromptRequest {
    pub text: String,
}

/// Request body for `PATCH /api/v1/sessions/{id}/queue/{itemId}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchSessionQueueItemRequest {
    #[serde(default)]
    pub text: Option<String>,
    /// Optional reorder action: `moveUp` | `moveDown`.
    #[serde(default)]
    pub action: Option<String>,
}

/// `POST /api/v1/sessions` body — start a live vendor session.
///
/// Only usable when the server was started with a live session adapter
/// (`--session-adapter codex`); otherwise the service returns an explicit
/// unavailable error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    #[serde(default)]
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<AdapterKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NewSessionTarget>,
}

impl CreateSessionRequest {
    /// Resolve the effective workspace path from either legacy `workspacePath`
    /// or `NewSessionTarget` (P9).
    pub fn resolved_workspace_path(&self) -> Result<String, PharosApiError> {
        let trimmed = self.workspace_path.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
        match &self.target {
            Some(NewSessionTarget::Directory { path }) if !path.trim().is_empty() => {
                Ok(path.trim().to_owned())
            }
            Some(NewSessionTarget::Worktree { repo, .. }) => {
                let candidate = repo.trim();
                if candidate.is_empty() {
                    Err(PharosApiError::InvalidRequest {
                        message: "worktree repo path must not be empty".into(),
                    })
                } else {
                    Ok(candidate.to_owned())
                }
            }
            _ => Err(PharosApiError::InvalidRequest {
                message: "workspacePath or target directory must be provided".into(),
            }),
        }
    }

    /// Resolve effective mode (`mode` overrides, else `permissionPreset`).
    pub fn resolved_mode(&self) -> Option<String> {
        self.mode.clone().or_else(|| self.permission_preset.clone())
    }
}

/// S2 session + inventory + projects surface used by HTTP handlers.
#[async_trait]
pub trait SessionService: Send + Sync {
    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, PharosApiError>;

    /// Read one registered owner. Fan-out implementations must override this
    /// method so an unrelated peer is neither contacted nor allowed to fail it.
    async fn list_sessions_for_machine(
        &self,
        owner: &HostDescriptor,
        filter: ArchivedFilter,
    ) -> Result<Vec<SessionSummary>, PharosApiError> {
        let mut sessions = self.list_sessions_filtered(filter).await?;
        sessions.retain(|s| {
            s.machine_id == owner.host_id
                || (owner.is_this_host
                    && (s.machine_id == "local"
                        || owner.hostname.as_deref() == Some(s.machine_id.as_str())))
        });
        for session in &mut sessions {
            session.machine_id.clone_from(&owner.host_id);
        }
        Ok(sessions)
    }

    async fn get_session(&self, session_id: &str) -> Result<SessionSummary, PharosApiError>;

    async fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, PharosApiError>;

    async fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError>;

    async fn steer(
        &self,
        session_id: &str,
        request: SteerSessionRequest,
    ) -> Result<(), PharosApiError>;

    async fn resolve_approval(
        &self,
        session_id: &str,
        request: ResolveApprovalRequest,
    ) -> Result<(), PharosApiError>;

    async fn progress(&self, session_id: &str) -> Result<SessionProgress, PharosApiError>;

    async fn list_projects(&self) -> Result<Vec<ProjectSummary>, PharosApiError>;

    async fn inventory(&self) -> Result<HostInventorySnapshot, PharosApiError>;

    /// Start a live session through the configured vendor adapter.
    ///
    /// Default: explicit unavailable error (never a fabricated session).
    async fn create_session(
        &self,
        _request: CreateSessionRequest,
    ) -> Result<SessionSummary, PharosApiError> {
        Err(PharosApiError::OperationFailed {
            message: "session creation is not supported by this service".into(),
        })
    }

    /// Read the session configuration (model/mode and supported capabilities).
    ///
    /// Default: explicit error — a service that cannot read configuration must
    /// not invent a model/mode.
    async fn session_config(&self, session_id: &str) -> Result<SessionConfigView, PharosApiError> {
        Err(unsupported_operation(
            "config",
            format!(
                "no session configuration is available for {session_id}: \
                 the configured session service does not expose one"
            ),
        ))
    }

    /// Apply a configuration patch.
    ///
    /// Default: explicit unsupported error per field; never a fake save.
    async fn update_session_config(
        &self,
        _session_id: &str,
        patch: SessionConfigPatch,
    ) -> Result<SessionConfigView, PharosApiError> {
        if let Some(field) = patch
            .model
            .as_ref()
            .map(|_| "model")
            .or_else(|| patch.mode.as_ref().map(|_| "mode"))
        {
            return Err(unsupported_field(
                field,
                "the configured session service cannot update session configuration",
            ));
        }
        Err(PharosApiError::InvalidRequest {
            message: "configuration patch must set at least one field".into(),
        })
    }

    /// Stop a live session.
    ///
    /// Default: explicit unsupported operation (no adapter advertises stop).
    async fn stop_session(
        &self,
        _session_id: &str,
    ) -> Result<SessionLifecycleResponse, PharosApiError> {
        Err(unsupported_operation(
            "stop",
            "the configured session adapter does not support stopping sessions",
        ))
    }

    /// Revive a stopped session.
    ///
    /// Default: explicit unsupported operation (no adapter advertises revive).
    async fn revive_session(
        &self,
        _session_id: &str,
    ) -> Result<SessionLifecycleResponse, PharosApiError> {
        Err(unsupported_operation(
            "revive",
            "the configured session adapter does not support reviving sessions",
        ))
    }

    /// Send a message that references previously uploaded attachment ids.
    ///
    /// Default: explicit unsupported field — the adapter cannot consume
    /// attachments, so the message must not be reported as sent.
    async fn send_message_with_attachments(
        &self,
        _session_id: &str,
        _request: SendSessionMessageRequest,
        _attachment_ids: Vec<String>,
    ) -> Result<CanonicalTurn, PharosApiError> {
        Err(unsupported_field(
            "attachments",
            "the configured session adapter does not accept attachments",
        ))
    }

    /// Provider HITL capability flags for the configured adapter (UI source of
    /// truth for which buttons/widgets to show). Default: no flags advertised.
    async fn hitl_capabilities(&self) -> Result<Vec<ProviderHitlCapabilities>, PharosApiError> {
        Ok(Vec::new())
    }

    /// True when the session service still holds the live provider request for
    /// this interaction id. Default `true` (in-memory/fake fixtures own their
    /// interactions); a live adapter overrides it so hydration can mark durable
    /// records `answerable: false` after the provider is gone.
    async fn has_live_interaction(&self, _interaction_id: &str) -> bool {
        true
    }

    /// Fetch an external form URL only while its live provider request exists.
    /// The URL can contain a one-time credential and must never be persisted.
    async fn question_external_url(
        &self,
        _session_id: &str,
        _request_id: &str,
        _field_id: &str,
    ) -> Result<String, PharosApiError> {
        Err(unsupported_operation(
            "question",
            "external form links are unavailable",
        ))
    }

    /// Deliver a human answer to a live provider question on the real channel.
    ///
    /// Default: explicit unsupported error — a service without a provider
    /// question channel must never pretend an answer was delivered.
    async fn resolve_question_answer(
        &self,
        _session_id: &str,
        _request_id: &str,
        _response: &pharos_api::QuestionResponse,
    ) -> Result<(), PharosApiError> {
        Err(unsupported_operation(
            "question",
            "the configured session service has no live provider question channel",
        ))
    }

    /// Retry an approval reply using the durable [`pharos_api::NativeRef`] when
    /// the in-process pending map no longer has it (process restart while the
    /// provider request is still live).
    ///
    /// Default: no native retry channel — delegate to the in-process path.
    async fn resolve_approval_with_native(
        &self,
        session_id: &str,
        approval_id: &str,
        _native: &pharos_api::NativeRef,
        decision: StoredDecision,
        answers: Option<&[QuestionnaireAnswer]>,
    ) -> Result<(), PharosApiError> {
        self.resolve_approval_decision(session_id, approval_id, decision, answers)
            .await
    }

    /// Retry a question reply using the durable `NativeRef` + stored questions.
    ///
    /// Default: delegate to the in-process path.
    async fn resolve_question_with_native(
        &self,
        session_id: &str,
        request_id: &str,
        _native: &pharos_api::NativeRef,
        _questions: &[pharos_api::Question],
        response: &pharos_api::QuestionResponse,
    ) -> Result<(), PharosApiError> {
        self.resolve_question_answer(session_id, request_id, response)
            .await
    }

    /// Resolve an approval with the extended decision model (`cancelled`,
    /// questionnaire answers).
    ///
    /// Default: legacy decisions map onto [`Self::resolve_approval`]; the
    /// `cancelled` decision has no frozen representation and is reported as
    /// unsupported instead of being silently turned into `rejected`.
    async fn resolve_approval_decision(
        &self,
        session_id: &str,
        approval_id: &str,
        decision: StoredDecision,
        _answers: Option<&[QuestionnaireAnswer]>,
    ) -> Result<(), PharosApiError> {
        match decision.to_api() {
            Some(decision) => {
                self.resolve_approval(
                    session_id,
                    ResolveApprovalRequest {
                        approval_id: approval_id.to_string(),
                        decision,
                    },
                )
                .await
            }
            None => Err(unsupported_operation(
                "cancel",
                "the configured session adapter cannot cancel in-flight turns",
            )),
        }
    }

    /// List sessions honoring the three-way archive filter (P13).
    async fn list_sessions_filtered(
        &self,
        filter: ArchivedFilter,
    ) -> Result<Vec<SessionSummary>, PharosApiError> {
        let mut sessions = self.list_sessions().await?;
        match filter {
            ArchivedFilter::HideArchived => sessions.retain(|s| !s.archived),
            ArchivedFilter::IncludeArchived => {}
            ArchivedFilter::ArchivedOnly => sessions.retain(|s| s.archived),
        }
        Ok(sessions)
    }

    /// Archive an idle/stopped session (or stop activity if `stopActivity: true`).
    async fn archive_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        Err(unsupported_operation(
            "archive",
            "the configured session service does not support archiving sessions",
        ))
    }

    /// Restore an archived session back into the active list.
    async fn restore_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        Err(unsupported_operation(
            "restore",
            "the configured session service does not support restoring sessions",
        ))
    }

    /// Permanently delete a session after explicit `confirmSessionId` verification.
    async fn delete_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        Err(unsupported_operation(
            "delete",
            "the configured session service does not support deleting sessions",
        ))
    }

    /// List durable queued follow-up prompts for a session.
    async fn list_session_queue(
        &self,
        _session_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service does not support queued prompts",
        ))
    }

    /// Append a follow-up prompt to the session's durable queue.
    async fn enqueue_session_prompt(
        &self,
        _session_id: &str,
        _request: EnqueueSessionPromptRequest,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service does not support queued prompts",
        ))
    }

    /// Edit or reorder (`moveUp` / `moveDown`) a queued follow-up prompt.
    async fn update_session_queue_item(
        &self,
        _session_id: &str,
        _item_id: &str,
        _request: PatchSessionQueueItemRequest,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service does not support queued prompts",
        ))
    }

    /// Remove a queued follow-up prompt by id.
    async fn delete_session_queue_item(
        &self,
        _session_id: &str,
        _item_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service does not support queued prompts",
        ))
    }

    /// Atomically claim and dispatch the head pending item in `session_queue`.
    async fn drain_session_queue(
        &self,
        _session_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service does not support queued prompts",
        ))
    }

    async fn reconcile_session_queue_item(
        &self,
        _session_id: &str,
        _item_id: &str,
        _retry: bool,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        Err(unsupported_operation(
            "queue",
            "the configured session service cannot reconcile queue items",
        ))
    }

    /// Record a provider hook status transition (`Working`, `NeedsHuman`, `Idle`, `Stopped`).
    async fn record_provider_hook(
        &self,
        _session_id: &str,
        _request: ProviderHookRequest,
    ) -> Result<ProviderHookResponse, PharosApiError> {
        Err(unsupported_operation(
            "hooks",
            "the configured session service does not support provider hooks",
        ))
    }

    /// List durable Kanban board cards for one Channel.
    async fn list_channel_kanban_cards(
        &self,
        _channel_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        Err(unsupported_operation(
            "kanban",
            "the configured session service does not support channel kanban boards",
        ))
    }

    /// Create a durable Kanban board card for one Channel.
    async fn create_channel_kanban_card(
        &self,
        _channel_id: &str,
        _request: CreateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        Err(unsupported_operation(
            "kanban",
            "the configured session service does not support channel kanban boards",
        ))
    }

    /// Update a durable Kanban board card for one Channel.
    async fn update_channel_kanban_card(
        &self,
        _channel_id: &str,
        _card_id: &str,
        _request: UpdateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        Err(unsupported_operation(
            "kanban",
            "the configured session service does not support channel kanban boards",
        ))
    }

    /// Delete a durable Kanban board card from one Channel.
    async fn delete_channel_kanban_card(
        &self,
        _channel_id: &str,
        _card_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        Err(unsupported_operation(
            "kanban",
            "the configured session service does not support channel kanban boards",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_patch_validation() {
        assert!(SessionConfigPatch::default().validate().is_err());
        assert!(
            SessionConfigPatch {
                model: Some("  ".into()),
                mode: None
            }
            .validate()
            .is_err()
        );
        assert!(
            SessionConfigPatch {
                model: None,
                mode: Some("turbo".into())
            }
            .validate()
            .is_err()
        );
        assert!(
            SessionConfigPatch {
                model: Some("gpt-5".into()),
                mode: Some("yolo".into())
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn unsupported_messages_carry_parseable_field_and_operation() {
        let error = unsupported_field("model", "no adapter support");
        let PharosApiError::OperationFailed { message } = error else {
            panic!("expected operationFailed");
        };
        let rest = message
            .strip_prefix(UNSUPPORTED_FIELD_PREFIX)
            .expect("field prefix");
        assert_eq!(
            rest.split_once("`: ").expect("split"),
            ("model", "no adapter support")
        );

        let error = unsupported_operation("stop", "nope");
        let PharosApiError::OperationFailed { message } = error else {
            panic!("expected operationFailed");
        };
        assert!(message.starts_with(UNSUPPORTED_OPERATION_PREFIX));
    }

    #[test]
    fn unsupported_config_view_invents_nothing() {
        let view = SessionConfigView::unsupported("s1");
        assert!(!view.supported);
        assert!(view.supported_fields.is_empty());
        assert!(view.model.is_none());
        assert!(view.mode.is_none());
        assert!(view.models.is_empty());
        assert!(view.readonly);
    }
}
