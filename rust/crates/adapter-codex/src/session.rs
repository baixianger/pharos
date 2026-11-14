//! `SessionAdapter` trait — **contract-bump proposal** for S2.
//!
//! Frozen contracts (`CONTRACTS_VERSION=0.1.0`) do not yet export this trait.
//! S5a defines it inside `pharos-codex-adapter` so S2 can depend on the shape
//! immediately; promote into `pharos-protocol` / `pharos-api` in Phase 0.x.

use crate::error::AdapterError;
use pharos_api::{AdapterManifest, NativeQuestionRequest, SessionProgress, TurnPart};
use pharos_protocol::AdapterKind;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    Queue,
    Steer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSessionRequest {
    pub workspace_path: String,
    pub model: Option<String>,
    /// `"yolo"` → approvalPolicy never; otherwise on-request.
    pub mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedSession {
    pub session_id: String,
    pub vendor_thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedTurn {
    pub session_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStatus {
    InProgress,
    Completed,
    Failed,
    Interrupted,
    Unknown,
}

impl TurnStatus {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "inProgress" | "active" => Self::InProgress,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "interrupted" | "cancelled" => Self::Interrupted,
            _ => Self::Unknown,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Interrupted)
    }
}

/// Eq is intentionally not derived: [`TurnPart`] carries provider JSON
/// (`serde_json::Value`), which is only `PartialEq`.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOutcome {
    pub turn_id: String,
    pub status: TurnStatus,
    /// Raw vendor status string (e.g. `"failed"`, `"interrupted"`).
    pub raw_status: String,
    pub assistant_text: String,
    /// Vendor turn error payload when present (message or JSON).
    pub vendor_error: Option<String>,
    /// Ordered provider-neutral transcript parts observed for this turn.
    /// Additive: adapters that do not map parts leave it empty.
    pub parts: Vec<TurnPart>,
}

impl TurnOutcome {
    pub fn failure_detail(&self) -> String {
        format!(
            "turn_id={} status={:?} raw_status={} error={} assistant_preview={:?}",
            self.turn_id,
            self.status,
            self.raw_status,
            self.vendor_error.as_deref().unwrap_or("<none>"),
            self.assistant_text.chars().take(160).collect::<String>()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptOutcome {
    pub session_id: String,
    pub turn_id: Option<String>,
    /// Vendor turn status after interrupt (must not be [`TurnStatus::Completed`]).
    pub turn_status: Option<TurnStatus>,
}

/// Vendor session driver consumed by S2 (`dyn SessionAdapter`).
pub trait SessionAdapter: Send {
    fn kind(&self) -> AdapterKind;
    fn manifest(&self) -> AdapterManifest;

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError>;

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError>;

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError>;

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError>;

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError>;

    /// Parsed-so-far view of the running turn; `None` when the provider has no
    /// partial view.
    ///
    /// Adapters that can observe their provider's journal/stream override this
    /// so the session layer can emit [`pharos_api::ClientEvent::TurnUpdated`]
    /// between `wait_turn` slices. The returned outcome must be the honest
    /// partial state (usually [`TurnStatus::InProgress`]); it must never claim
    /// a terminal state the provider has not reported.
    fn peek_turn(&mut self, _session_id: &str) -> Option<TurnOutcome> {
        None
    }

    /// Provider-native server requests/events that need a human answer
    /// (question frames, permission/approval frames) observed since the last
    /// poll. Adapters surface the raw frame; the session/web layer normalizes
    /// it with `pharos-hitl::provider_questions`.
    ///
    /// Default: the provider never asks (argv-only adapters such as Cursor).
    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        Vec::new()
    }

    /// Provider-native interactions the Host **withdrew** since the last poll
    /// (e.g. a dsh `$events` `cancel`), as the provider's own correlation ids.
    ///
    /// The web layer hides the corresponding pending card; a withdrawal is never
    /// mapped onto an answer or a decision. Default: the provider cannot
    /// withdraw an interaction once it asked.
    fn take_withdrawn_native(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Deliver a normalized-and-mapped reply on the provider's real channel.
    ///
    /// Default: explicit unsupported error — an adapter must never pretend it
    /// delivered an answer it has no channel for.
    fn respond_native_question(
        &mut self,
        _request: &NativeQuestionRequest,
        _reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        Err(AdapterError::new(
            "this adapter has no native channel for deferred provider questions",
        ))
    }

    /// Provider todo/goal activity observed since the last poll, keyed by
    /// Pharos session id. Default: none.
    fn take_progress_updates(&mut self) -> Vec<(String, SessionProgress)> {
        Vec::new()
    }

    /// Right-panel surface ingestion items observed since the last poll
    /// (REPORT §8/§9 Phase 3): normalized `SurfaceEvent`s for section state plus
    /// raw terminal/command/artifact bytes. The session layer projects events and
    /// persists the byte payloads; adapters only normalize their own vendor
    /// frames and must never emit a section their capability manifest hides.
    ///
    /// Default: the adapter has no right-panel surface (argv-only transports).
    fn take_surface_ingest(&mut self) -> Vec<pharos_api::SurfaceIngestItem> {
        Vec::new()
    }

    /// Whether the adapter can change an existing session's permission mode
    /// mid-session (as opposed to only at `start_session` time).
    ///
    /// Default: no — a caller must not assume a writable live mode control.
    fn supports_mode_update(&self) -> bool {
        false
    }

    /// Change an existing session's permission mode on the provider's real
    /// channel. Callers must check [`Self::supports_mode_update`] first.
    ///
    /// Default: explicit unsupported error — an adapter must never report a
    /// mode change it has no channel for.
    fn set_mode(&mut self, _session_id: &str, _mode: &str) -> Result<(), AdapterError> {
        Err(AdapterError::new(
            "adapter cannot change session mode mid-session",
        ))
    }

    /// Honest lifecycle capability flags (`archive`, `restore`, `delete`,
    /// `list_archived`) for this adapter.
    fn lifecycle_capabilities(
        &self,
    ) -> pharos_protocol::session_lifecycle::SessionLifecycleCapabilities {
        Default::default()
    }

    /// Archive or restore a provider session (`archived: true` = archive,
    /// `false` = restore). Default: honest unsupported error.
    fn set_archived(
        &mut self,
        _session_id: &str,
        _archived: bool,
        _stop_activity: bool,
    ) -> Result<(), AdapterError> {
        Err(AdapterError::new("adapter cannot archive sessions").with_code("unsupportedOperation"))
    }

    /// Whether this adapter can resume / cold-wake a stopped or persisted session.
    fn supports_resume(&self) -> bool {
        false
    }

    /// Re-attach to a previously stopped/disconnected vendor session when supported.
    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        _vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.start_session(request)
    }

    /// Latest vendor-native session id observed for `session_id` (e.g. when a
    /// CLI emits its real session id asynchronously or rotates on `/clear`).
    fn native_session_id(&self, _session_id: &str) -> Option<String> {
        None
    }

    /// Permanently delete a session from the provider. Default: honest
    /// unsupported error (never fake deletion).
    fn delete_session(
        &mut self,
        _session_id: &str,
        _confirm_session_id: &str,
    ) -> Result<bool, AdapterError> {
        Err(AdapterError::new("adapter cannot delete sessions").with_code("unsupportedOperation"))
    }

    fn close(&mut self);
}
