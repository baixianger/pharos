//! Provider-neutral Session adapter contract shared by native and ACP drivers.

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
    /// Provider-specific permission preset, interpreted by the adapter.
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
            "completed" | "end_turn" | "stop" => Self::Completed,
            "failed" | "error" => Self::Failed,
            "interrupted" | "cancelled" | "cancel" => Self::Interrupted,
            _ => Self::Unknown,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Interrupted)
    }

    pub fn from_stop_reason(stop_reason: &str) -> Self {
        match stop_reason {
            "end_turn" | "stop" | "completed" | "max_tokens" | "length" => Self::Completed,
            "cancelled" | "interrupted" | "cancel" => Self::Interrupted,
            "error" | "failed" | "refusal" => Self::Failed,
            _ => Self::Unknown,
        }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeReplyDelivery {
    SentUnconfirmed,
    Acknowledged,
}

pub trait SessionAdapter: Send {
    fn supports_source_bound(&self) -> bool { false }
    /// Attempt source-verified recovery on a dedicated provider connection.
    /// Callers must hold the delivery gate and a durable request claim.
    fn resume_source_bound_for(
        &mut self,
        _session_id: &str,
        _request: StartSessionRequest,
        _native_id: &str,
        _home: &std::path::Path,
        _source: &std::path::Path,
        _cwd: &std::path::Path,
    ) -> Result<StartedSession, AdapterError> {
        Err(AdapterError::new("source-bound recovery unavailable").with_code("unsupportedOperation"))
    }
    fn kind(&self) -> AdapterKind;
    fn manifest(&self) -> AdapterManifest;

    /// Latest commands advertised by this live native session. None means
    /// unavailable, including when a provider process has been replaced.
    fn native_commands(&self, _session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        None
    }
    /// Settings affect only a later turn on this owned provider session.
    fn input_config(
        &mut self,
        _session_id: &str,
    ) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, AdapterError> {
        Ok(None)
    }
    fn set_input_config(
        &mut self,
        _session_id: &str,
        _model: Option<&str>,
        _effort: Option<&str>,
    ) -> Result<(), AdapterError> {
        Err(AdapterError::new("session input configuration unavailable")
            .with_code("unsupportedOperation"))
    }

    /// True only when the underlying connection is known to have terminated.
    /// The fate of an already-submitted prompt remains unknown.
    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        false
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError>;

    /// Start a session on an explicit provider when supported by a composite
    /// router adapter; single-provider adapters only accept their own `kind()`.
    fn start_session_for_provider(
        &mut self,
        provider: AdapterKind,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        if provider == self.kind() {
            self.start_session(request)
        } else {
            Err(AdapterError::new(format!(
                "this server is configured for `{}` rather than `{}`",
                self.kind().as_str(),
                provider.as_str()
            ))
            .with_code("unsupportedOperation"))
        }
    }

    /// Start through an explicitly configured provider instance.
    fn start_session_for_instance(
        &mut self,
        _instance: &str,
        _request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        Err(AdapterError::new("provider instances are not supported")
            .with_code("unsupportedOperation"))
    }

    /// Select a named instance of a specific provider.
    fn start_session_for_provider_instance(
        &mut self,
        provider: AdapterKind,
        instance: &str,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        if provider == AdapterKind::Acp {
            self.start_session_for_instance(instance, request)
        } else {
            Err(
                AdapterError::new("named instances are not supported for this provider")
                    .with_code("unsupportedOperation"),
            )
        }
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError>;

    /// Dispatch through a provider's advertised native command mechanism.
    /// Adapters must revalidate their live catalog immediately before sending.
    fn send_native_command(&mut self, _session_id: &str, _prompt: &str, _mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        Err(AdapterError::new("native commands are unavailable").with_code("unsupportedOperation").with_pre_send(true))
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError>;

    /// Return the current native turn only when the adapter can fence an
    /// interrupt against it under the same adapter lock.
    fn active_turn_id(&self, _session_id: &str) -> Option<String> {
        None
    }
    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        false
    }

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
    /// ACP also returns adapter-owned `_pharosAcpConnectionId` values to retire
    /// every interaction belonging to a replaced stdio connection.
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

    /// An adapter may report acknowledged only after an explicit provider RPC
    /// response. A completed one-way write is merely sent-unconfirmed.
    fn respond_native_question_delivery(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<NativeReplyDelivery, AdapterError> {
        self.respond_native_question(request, reply)?;
        Ok(NativeReplyDelivery::SentUnconfirmed)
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

    /// Per-session variant of [`Self::supports_mode_update`] so multi-provider
    /// adapters report the target session's actual capability instead of a
    /// cross-provider union.
    fn supports_mode_update_for_session(&self, _session_id: &str) -> bool {
        self.supports_mode_update()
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

    /// Per-session variant of [`Self::lifecycle_capabilities`].
    fn lifecycle_capabilities_for_session(
        &self,
        _session_id: &str,
    ) -> pharos_protocol::session_lifecycle::SessionLifecycleCapabilities {
        self.lifecycle_capabilities()
    }

    /// Per-session variant of [`Self::supports_resume`].
    fn supports_resume_for_session(&self, _session_id: &str) -> bool {
        self.supports_resume()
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
        _request: StartSessionRequest,
        _vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        Err(
            AdapterError::new("adapter cannot resume an existing session")
                .with_code("unsupportedOperation"),
        )
    }

    /// Resume using the public session identity as well as the native ID.
    fn resume_session_for(
        &mut self,
        _session_id: &str,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.resume_session(request, vendor_session_id)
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
