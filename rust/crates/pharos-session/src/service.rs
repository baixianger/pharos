//! Session service consuming `dyn SessionAdapter`.

use parking_lot::FairMutex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use pharos_agent_session::{
    AdapterError, PromptMode, SessionAdapter, StartSessionRequest, TurnStatus as AdapterTurnStatus,
};
use pharos_api::{
    CanonicalTurn, ClientEvent, LIFECYCLE_VERSION, NativeQuestionRequest, ResolveApprovalRequest,
    SendSessionMessageRequest, SessionActivityItem, SessionActivityStatus, SessionLifecycleAction,
    SessionLifecycleCapabilities, SessionLifecycleErrorCode, SessionLifecycleRequest,
    SessionLifecycleResponse, SessionProgress, SessionSummary, SteerSessionRequest, TurnPart,
    TurnStatus,
};
use pharos_goals::GoalsStore;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::SessionError;
use crate::events::{
    EventSink, emit_progress, emit_session_archived, emit_session_deleted, emit_session_unarchived,
    emit_session_updated, emit_turn_completed, emit_turn_started,
};
use crate::lifecycle_store::{
    ChannelKanbanCardPatch, ChannelKanbanCardRecord, IdempotencyMatch, LifecycleStore,
    SessionMetadataRecord, rfc3339_now,
};

/// Three-way archive filter for `list_sessions_filtered`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchivedFilter {
    #[default]
    HideArchived,
    IncludeArchived,
    ArchivedOnly,
}

/// Sync SessionService surface (S4 wraps into async HTTP handlers).
///
/// `Sync` is required so a shared `Arc<dyn SessionService>` can back the
/// cross-host [`crate::host_bridge::SessionServiceHostHandler`], which the
/// replica dispatcher requires to be `Send + Sync`.
pub trait SessionService: Send + Sync {
    fn list_sessions(&self) -> Result<Vec<SessionSummary>, SessionError>;
    fn get_session(&self, session_id: &str) -> Result<SessionSummary, SessionError>;
    fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, SessionError>;
    fn start_session(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
    ) -> Result<SessionSummary, SessionError>;
    fn start_session_with_provider(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        provider: Option<pharos_protocol::AdapterKind>,
    ) -> Result<SessionSummary, SessionError> {
        if provider.is_some() {
            return Err(SessionError::new(
                "provider-targeted session creation is not supported by this service",
            ));
        }
        self.start_session(workspace_path, mode)
    }
    fn start_session_with_instance(
        &self,
        _workspace_path: &str,
        _mode: Option<&str>,
        _instance: &str,
    ) -> Result<SessionSummary, SessionError> {
        Err(SessionError::new(
            "provider instances are not supported by this service",
        ))
    }
    fn start_session_with_options(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        provider: Option<pharos_protocol::AdapterKind>,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        if model.is_some() {
            return Err(SessionError::new(
                "model selection is not supported by this service",
            ));
        }
        match instance {
            Some(instance) => self.start_session_with_instance(workspace_path, mode, instance),
            None => self.start_session_with_provider(workspace_path, mode, provider),
        }
    }
    fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, SessionError>;
    fn steer(&self, session_id: &str, request: SteerSessionRequest) -> Result<(), SessionError>;
    fn resolve_approval(
        &self,
        session_id: &str,
        request: ResolveApprovalRequest,
    ) -> Result<(), SessionError>;
    fn progress(&self, session_id: &str) -> Result<SessionProgress, SessionError>;
    fn set_progress(
        &self,
        session_id: &str,
        progress: &SessionProgress,
    ) -> Result<SessionProgress, SessionError>;

    /// Provider-native interactions (questions / permission prompts) awaiting a
    /// human answer. Default: none (the adapter has no such channel).
    fn take_native_questions(&self) -> Result<Vec<NativeQuestionRequest>, SessionError> {
        Ok(Vec::new())
    }

    /// Provider-native interaction ids the Host withdrew since the last poll.
    /// Default: none.
    fn take_withdrawn_native(&self) -> Result<Vec<String>, SessionError> {
        Ok(Vec::new())
    }

    /// Deliver a normalized answer on the provider's real channel. Default:
    /// explicit unsupported error (never a fabricated success).
    fn respond_native_question(
        &self,
        _request: &NativeQuestionRequest,
        _reply: serde_json::Value,
    ) -> Result<(), SessionError> {
        Err(SessionError::new(
            "the configured session adapter has no native channel for provider questions",
        ))
    }

    fn respond_native_question_delivery(
        &self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<pharos_agent_session::NativeReplyDelivery, SessionError> {
        self.respond_native_question(request, reply)?;
        Ok(pharos_agent_session::NativeReplyDelivery::SentUnconfirmed)
    }

    /// Provider todo/goal activity observed since the last poll. Default: none.
    fn take_progress_updates(&self) -> Result<Vec<(String, SessionProgress)>, SessionError> {
        Ok(Vec::new())
    }

    /// Honest session lifecycle capabilities (`archive`, `restore`, `delete`).
    fn lifecycle_capabilities(&self) -> SessionLifecycleCapabilities {
        SessionLifecycleCapabilities::default()
    }

    /// List sessions honoring the three-way archive filter.
    fn list_sessions_filtered(
        &self,
        filter: ArchivedFilter,
    ) -> Result<Vec<SessionSummary>, SessionError> {
        let mut sessions = self.list_sessions()?;
        match filter {
            ArchivedFilter::HideArchived => sessions.retain(|s| !s.archived),
            ArchivedFilter::IncludeArchived => {}
            ArchivedFilter::ArchivedOnly => sessions.retain(|s| s.archived),
        }
        Ok(sessions)
    }

    fn archive_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        Err(SessionError::UnsupportedOperation {
            operation: "archive".into(),
            message: "the configured session service does not support archiving sessions".into(),
        })
    }

    fn restore_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        Err(SessionError::UnsupportedOperation {
            operation: "restore".into(),
            message: "the configured session service does not support restoring sessions".into(),
        })
    }

    fn delete_session(
        &self,
        _session_id: &str,
        _request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        Err(SessionError::UnsupportedOperation {
            operation: "delete".into(),
            message: "the configured session service does not support deleting sessions".into(),
        })
    }
}

struct SessionRecord {
    summary: SessionSummary,
    #[allow(dead_code)]
    vendor_thread_id: String,
    adapter_session_id: String,
    turns: Vec<CanonicalTurn>,
}

struct ActiveRequestGuard<'a> {
    requests: &'a Mutex<HashMap<String, (String, Option<String>)>>,
    session_id: String,
    request_id: String,
}
impl Drop for ActiveRequestGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut requests) = self.requests.lock() {
            if requests.get(&self.session_id).is_some_and(|(request, _)| request == &self.request_id) {
                requests.remove(&self.session_id);
            }
        }
    }
}

struct ClientUpdateOutcome<'a> { latch: &'a std::sync::atomic::AtomicBool, completed: bool }
impl Drop for ClientUpdateOutcome<'_> {
    fn drop(&mut self) {
        if !self.completed { self.latch.store(true, std::sync::atomic::Ordering::Release); }
    }
}

struct NotDispatchedGuard<'a> { store: &'a LifecycleStore, session: &'a str, request: &'a str, armed: bool }
impl Drop for NotDispatchedGuard<'_> {
    fn drop(&mut self) {
        if self.armed { let _ = self.store.mark_session_not_dispatched(self.session, self.request); }
    }
}

/// A fair adapter lock keeps concurrent turn waits from starving questions,
/// replies and interrupts; goals, lifecycle and events remain separate.
pub struct AdapterSessionService {
    client_update_admission: std::sync::atomic::AtomicBool,
    client_update_uncertain: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    test_client_activity: Mutex<Option<Box<dyn Fn() -> Result<Box<dyn Send>, ()> + Send + Sync>>>,
    adapter: FairMutex<Box<dyn SessionAdapter>>,
    sessions: Mutex<HashMap<String, SessionRecord>>,
    send_gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    active_requests: Mutex<HashMap<String, (String, Option<String>)>>,
    goals: Mutex<GoalsStore>,
    lifecycle: Arc<LifecycleStore>,
    events: std::sync::Arc<dyn EventSink>,
    machine_id: String,
    agent_type: String,
}

impl AdapterSessionService {
    pub fn supports_source_bound(&self) -> bool { self.adapter.lock().supports_source_bound() }
    /// Serialize external native delivery with sends and revive on all known aliases.
    pub fn with_native_delivery_gate<T>(&self, id: &str, action: impl FnOnce() -> T) -> Result<T, SessionError> {
        let gate=self.send_gate(id);
        let _guard=gate.lock().map_err(|_|SessionError::new("session send gate poisoned"))?;
        let native=self.native_gate(id)?.ok_or_else(||SessionError::UnsupportedOperation {operation:"queue".into(),message:"native session identity unavailable".into()})?;
        let _native=native.lock().map_err(|_|SessionError::new("native session gate poisoned"))?;
        Ok(action())
    }
    /// Require current ownership under the same gates as lifecycle changes.
    pub fn send_live_message(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, SessionError> {
        self.send_message_inner(session_id, request, true, None, false)
    }

    /// Explicit source-bound delivery; the caller must establish the provider
    /// version and obtain the user's consent to the conservative policy first.
    pub fn send_source_bound_message(&self, session_id: &str, request: SendSessionMessageRequest, binding: &crate::lifecycle_store::NativeSessionBinding) -> Result<CanonicalTurn, SessionError> {
        if binding.session_id != session_id || binding.provider != "codex" || request.request_id.as_ref().is_none_or(String::is_empty) {
            return Err(SessionError::InvalidRequest("invalid source-bound delivery".into()));
        }
        if !self.supports_source_bound() { return Err(SessionError::UnsupportedOperation { operation:"send".into(), message:"source-bound recovery unavailable".into() }); }
        self.send_message_inner(session_id, request, true, Some(binding), false)
    }

    /// Execute only a command currently advertised by the owned live adapter.
    pub fn send_native_command(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, SessionError> {
        if request.request_id.as_ref().is_none_or(|id| id.is_empty()) || !request.text.starts_with('/') {
            return Err(SessionError::InvalidRequest("native command requires a slash command and request id".into()));
        }
        self.send_message_inner(session_id, request, true, None, true)
    }

    fn send_message_inner(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
        require_live: bool,
        bound: Option<&crate::lifecycle_store::NativeSessionBinding>,
        native_command: bool,
    ) -> Result<CanonicalTurn, SessionError> {
        let _client_activity = self.client_activity()?;
        let send_gate = self.send_gate(session_id);
        let _send_guard = send_gate
            .lock()
            .map_err(|_| SessionError::new("session send gate poisoned"))?;
        let native_gate = self.native_gate(session_id)?;
        if bound.is_some() && native_gate.is_none() {
            return Err(SessionError::UnsupportedOperation { operation: "send".into(), message: "native identity unavailable".into() });
        }
        let _native_guard = native_gate.as_ref().map(|gate| gate.lock()).transpose()
            .map_err(|_| SessionError::new("native session gate poisoned"))?;
        if self.lifecycle.is_deleted(session_id)? {
            return Err(SessionError::new(format!("session not found: {session_id}")));
        }
        if bound.is_some() && self.lifecycle.get(session_id)?.is_some_and(|r| r.archived || r.deleted) {
            return Err(SessionError::UnsupportedOperation { operation: "send".into(), message: "session is archived or deleted".into() });
        }
        // A discovered Session has no Pharos lifecycle record. Sending to it
        // would adopt and resume someone else's provider process, which then
        // binds the Session and takes over its history. Discovery is read-only;
        // an explicit source-bound send is the only path that may revive one.
        if bound.is_none() && session_id.starts_with("discovered:") && self.lifecycle.get(session_id)?.is_none() {
            return Err(SessionError::UnsupportedOperation {
                operation: "send".into(),
                message: "discovered session is read-only; Pharos does not own it".into(),
            });
        }
        if require_live && bound.is_none() && !self.owns_live_session(session_id) {
            return Err(SessionError::UnsupportedOperation { operation: "send".into(), message: "session is no longer owned and live".into() });
        }
        if let Some(binding) = bound { self.lifecycle.bind_native_session(binding)?; }
        if native_command {
            let name = request.text.strip_prefix('/').and_then(|s| s.split_whitespace().next()).unwrap_or("");
            let native = self.resolve_adapter_session_id(session_id);
            if !self.adapter.lock().native_commands(&native).is_some_and(|commands| commands.iter().any(|c| c.name == name)) {
                return Err(SessionError::UnsupportedOperation { operation: "command".into(), message: "command is not available in this native session".into() });
            }
        }
        if let Some(request_id) = request.request_id.as_ref() {
            if request_id.is_empty() || request_id.len() > 128 {
                return Err(SessionError::InvalidRequest("invalid request id".into()));
            }
            if !self.lifecycle.admit_session_request(
                session_id,
                request_id,
                &pharos_agent_session::request_fingerprint(&request.text),
            )? {
                return Err(SessionError::IdempotencyConflict(
                    "request already admitted; inspect its receipt".into(),
                ));
            }
        }
        let mut not_dispatched = request.request_id.as_deref().map(|id| NotDispatchedGuard {
            store: &self.lifecycle, session: session_id, request: id, armed: true,
        });
        let _active_request = if let Some(request_id) = request.request_id.as_ref() {
            if request_id.is_empty() {
                return Err(SessionError::new("empty request id"));
            }
            self.active_requests
                .lock()
                .map_err(|_| SessionError::new("active requests lock"))?
                .insert(session_id.to_owned(), (request_id.clone(), None));
            Some(ActiveRequestGuard {
                requests: &self.active_requests,
                session_id: session_id.to_owned(),
                request_id: request_id.clone(),
            })
        } else {
            None
        };
        let needs_wake = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            match guard.get(session_id) {
                None => true,
                Some(rec) => {
                    rec.summary.status == SessionActivityStatus::Stopped
                        || rec.adapter_session_id.is_empty()
                }
            }
        };
        if bound.is_some() && (!needs_wake || !self.supports_resume()) {
            return Err(SessionError::UnsupportedOperation { operation: "send".into(), message: "source-bound session cannot be recovered".into() });
        }
        if require_live && needs_wake && bound.is_none() {
            return Err(SessionError::UnsupportedOperation { operation: "send".into(), message: "session is no longer owned and live".into() });
        }
        if needs_wake && self.supports_resume() {
            let _ = self.revive_existing_session_under_gate(session_id, None, request.request_id.as_deref(), bound)?;
        }

        // Expose the active state before dispatch: some providers wait for the
        // turn to start inside send_prompt. Other clients must not see Idle
        // while that request is already in progress.
        let previous_status = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(rec) = sessions.get_mut(session_id) {
                let previous = rec.summary.status.clone();
                rec.summary.status = SessionActivityStatus::Working;
                emit_session_updated(self.events.as_ref(), rec.summary.clone());
                Some(previous)
            } else {
                None
            }
        };
        let mut adapter_sid = self.resolve_adapter_session_id(session_id);
        // This is durable even for requests without an id. After this point a
        // crash cannot prove that the provider never received the prompt.
        self.lifecycle.consume_claude_unsubmitted(session_id)?;
        // Do not hold the adapter lock across the whole turn: a provider can
        // ask a question mid-turn, and the web layer must be able to poll that
        // frame and deliver the human's answer while the turn is still open.
        // A failed or interrupted submission can have reached the provider even
        // when no durable receipt was written (for example, an unkeyed send).
        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: false };
        let send_result = {
            let mut adapter = self.adapter.lock();
            let name = request.text.strip_prefix('/').and_then(|s| s.split_whitespace().next()).unwrap_or("");
            if native_command && !adapter.native_commands(&adapter_sid).is_some_and(|commands| commands.iter().any(|c| c.name == name)) {
                Err(pharos_agent_session::AdapterError::new("command is not available in this native session").with_code("unsupportedOperation").with_pre_send(true))
            } else {
                // From this point a panic or ambiguous adapter error must remain unknown.
                if let Some(guard) = not_dispatched.as_mut() { guard.armed = false; }
                if native_command {
                    adapter.send_native_command(&adapter_sid, &request.text, PromptMode::Queue)
                } else {
                    adapter.send_prompt(&adapter_sid, &request.text, PromptMode::Queue)
                }
            }
        };
        let proven_pre_send = send_result.as_ref().is_err_and(|err| err.is_pre_send() && (native_command || err.code == Some("pendingInputNotDispatched")));
        let mut recorded_not_dispatched = false;
        if proven_pre_send {
            // A provider adapter may reject at its final catalog check, before
            // writing anything. Only a durable receipt clears the update latch.
            if let Some(guard) = not_dispatched.as_mut() {
                guard.armed = false;
                if guard.store.mark_session_not_dispatched(guard.session, guard.request).is_ok() {
                    update_outcome.completed = true;
                    recorded_not_dispatched = true;
                }
            }
            if recorded_not_dispatched && let Some(status) = previous_status
                && let Ok(mut sessions) = self.sessions.lock()
                && let Some(rec) = sessions.get_mut(session_id)
            {
                rec.summary.status = status;
                emit_session_updated(self.events.as_ref(), rec.summary.clone());
            }
        }
        let started = match send_result {
            Ok(started) => started,
            Err(err) if !require_live && err.is_pre_send() && err.code != Some("pendingInputNotDispatched") && self.supports_resume_for_session(session_id) => {
                {
                    let mut guard = self
                        .sessions
                        .lock()
                        .map_err(|_| SessionError::new("sessions lock"))?;
                    if let Some(rec) = guard.get_mut(session_id) {
                        rec.summary.status = SessionActivityStatus::Stopped;
                    }
                }
                let _ = self.revive_existing_session_under_gate(session_id, None, request.request_id.as_deref(), None)?;
                adapter_sid = self.resolve_adapter_session_id(session_id);
                if let Ok(mut sessions) = self.sessions.lock()
                    && let Some(rec) = sessions.get_mut(session_id)
                {
                    rec.summary.status = SessionActivityStatus::Working;
                    emit_session_updated(self.events.as_ref(), rec.summary.clone());
                }
                let mut adapter = self.adapter.lock();
                let retry_result =
                    adapter.send_prompt(&adapter_sid, &request.text, PromptMode::Queue);
                drop(adapter);
                match retry_result {
                    Ok(started) => started,
                    Err(err) => {
                        if let Ok(mut sessions) = self.sessions.lock()
                            && let Some(rec) = sessions.get_mut(session_id)
                        {
                            rec.summary.status = if err.is_pre_send() {
                                SessionActivityStatus::Stopped
                            } else {
                                SessionActivityStatus::Unknown
                            };
                            emit_session_updated(self.events.as_ref(), rec.summary.clone());
                        }
                        return Err(SessionError::Adapter(err.to_string()));
                    }
                }
            }
            Err(err) => {
                if !recorded_not_dispatched
                    && let Ok(mut sessions) = self.sessions.lock()
                    && let Some(rec) = sessions.get_mut(session_id)
                {
                    rec.summary.status = SessionActivityStatus::Unknown;
                    emit_session_updated(self.events.as_ref(), rec.summary.clone());
                }
                return Err(SessionError::Adapter(err.to_string()));
            }
        };
        if let Some((_, turn)) = self
            .active_requests
            .lock()
            .map_err(|_| SessionError::new("active requests lock"))?
            .get_mut(session_id)
        {
            *turn = Some(started.turn_id.clone());
        }
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        let turn_number = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            sessions
                .get(session_id)
                .map(|r| r.turns.len() as u32 + 1)
                .unwrap_or(1)
        };
        let mut turn = CanonicalTurn {
            turn_id: started.turn_id.clone(),
            session_id: session_id.to_owned(),
            turn_number,
            status: TurnStatus::InProgress,
            created_at: now.clone(),
            completed_at: None,
            assistant_text: vec![],
            // The human prompt is known before the provider reports anything,
            // so it is part of the streaming preview too.
            parts: vec![TurnPart::UserText {
                text: request.text.clone(),
            }],
        };
        let history_sequence = match self.lifecycle.append_session_turn(&turn) {
            Ok(sequence) => sequence,
            Err(error) => {
                if let Ok(mut sessions) = self.sessions.lock()
                    && let Some(rec) = sessions.get_mut(session_id)
                {
                    rec.summary.status = SessionActivityStatus::Unknown;
                    emit_session_updated(self.events.as_ref(), rec.summary.clone());
                }
                return Err(error);
            }
        };
        if let Some(request_id) = request.request_id.as_ref() {
            self.lifecycle.update_session_request(
                session_id,
                request_id,
                "running",
                Some(&turn),
            )?;
        }
        emit_turn_started(self.events.as_ref(), turn.clone());

        let outcome = match self.wait_turn_yielding(
            session_id,
            &adapter_sid,
            &started.turn_id,
            &request.text,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                turn.status = TurnStatus::Unknown;
                self.lifecycle
                    .update_session_turn(history_sequence, &turn)?;
                if let Some(request_id) = request.request_id.as_ref() {
                    self.lifecycle.update_session_request(
                        session_id,
                        request_id,
                        "uncertain",
                        Some(&turn),
                    )?;
                }
                let disconnected = self.adapter.lock().is_disconnected(&adapter_sid);
                if let Ok(mut sessions) = self.sessions.lock()
                    && let Some(rec) = sessions.get_mut(session_id)
                {
                    rec.turns.push(turn.clone());
                    rec.summary.status = if disconnected {
                        SessionActivityStatus::Stopped
                    } else {
                        SessionActivityStatus::Unknown
                    };
                    emit_session_updated(self.events.as_ref(), rec.summary.clone());
                }
                self.events.emit(ClientEvent::TurnUpdated { turn });
                return Err(error);
            }
        };
        turn.status = map_turn_status(outcome.status);
        // Hard rule: interrupt/failed never reported as Completed.
        if matches!(
            outcome.status,
            AdapterTurnStatus::Interrupted | AdapterTurnStatus::Failed
        ) && turn.status == TurnStatus::Completed
        {
            return Err(SessionError::new(
                "protocol violation: non-success turn mapped to Completed",
            ));
        }
        turn.completed_at = if receipt_terminal_state(turn.status) != "terminal" {
            None
        } else {
            Some(
                OffsetDateTime::now_utc()
                    .format(&Rfc3339)
                    .unwrap_or_else(|_| now.clone()),
            )
        };
        // Final parts replace the streamed preview. `outcome.parts` is the
        // provider's transcript order; a provider that already reports the
        // turn's user message must not get a duplicate one prepended.
        turn.parts = compose_turn_parts(&request.text, &outcome.parts);
        if !outcome.assistant_text.trim().is_empty() {
            turn.assistant_text = vec![outcome.assistant_text];
        }
        if let Err(error) = self.lifecycle.update_session_turn(history_sequence, &turn) {
            if let Ok(mut sessions) = self.sessions.lock()
                && let Some(rec) = sessions.get_mut(session_id)
            {
                rec.summary.status = SessionActivityStatus::Unknown;
                emit_session_updated(self.events.as_ref(), rec.summary.clone());
            }
            return Err(error);
        }
        if let Some(request_id) = request.request_id.as_ref() {
            let state = receipt_terminal_state(turn.status);
            self.lifecycle
                .update_session_request(session_id, request_id, state, Some(&turn))?;
        }
        let observed_native = self.adapter.lock().native_session_id(&adapter_sid);
        {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(rec) = sessions.get_mut(session_id) {
                rec.turns.push(turn.clone());
                rec.summary.status = match turn.status {
                    TurnStatus::InProgress | TurnStatus::NeedsHuman => {
                        SessionActivityStatus::Working
                    }
                    TurnStatus::Unknown => SessionActivityStatus::Unknown,
                    TurnStatus::Completed => SessionActivityStatus::Idle,
                    TurnStatus::Failed | TurnStatus::Cancelled => SessionActivityStatus::Stopped,
                };
                rec.summary.updated_at = turn.completed_at.clone().unwrap_or(now);
                if let Some(ref native_id) = observed_native {
                    rec.summary.native_id = Some(native_id.clone());
                    rec.vendor_thread_id = native_id.clone();
                    let _ = self
                        .lifecycle
                        .update_session_native_id(session_id, native_id);
                }
                if let Some(preview) = turn.assistant_text.first() {
                    rec.summary.latest_message_preview = Some(preview.clone());
                }
                emit_session_updated(self.events.as_ref(), rec.summary.clone());
            }
        }
        if receipt_terminal_state(turn.status) != "terminal" {
            self.events
                .emit(ClientEvent::TurnUpdated { turn: turn.clone() });
        } else {
            emit_turn_completed(self.events.as_ref(), turn.clone());
        }
        update_outcome.completed = receipt_terminal_state(turn.status) == "terminal";
        Ok(turn)
    }


    /// Only sessions currently held by this process are safe to offer for send.
    pub fn owns_live_session(&self, id: &str) -> bool {
        match self.lifecycle.get(id) {
            Ok(Some(record)) if record.archived || record.deleted => return false,
            Err(_) => return false,
            _ => {}
        }
        self.sessions.lock().ok().and_then(|sessions| sessions.get(id).map(|record|
            !record.adapter_session_id.is_empty() && !record.summary.archived && matches!(record.summary.status, SessionActivityStatus::Idle | SessionActivityStatus::Working | SessionActivityStatus::NeedsHuman)
        )).unwrap_or(false)
    }
    pub fn new(
        adapter: Box<dyn SessionAdapter>,
        goals: GoalsStore,
        events: std::sync::Arc<dyn EventSink>,
        machine_id: impl Into<String>,
        agent_type: impl Into<String>,
    ) -> Self {
        let lifecycle = Arc::new(
            LifecycleStore::open_in_memory().expect("in-memory session lifecycle sqlite store"),
        );
        Self {
            client_update_admission: std::sync::atomic::AtomicBool::new(false),
            client_update_uncertain: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            test_client_activity: Mutex::new(None),
            adapter: FairMutex::new(adapter),
            sessions: Mutex::new(HashMap::new()),
            send_gates: Mutex::new(HashMap::new()),
            active_requests: Mutex::new(HashMap::new()),
            goals: Mutex::new(goals),
            lifecycle,
            events,
            machine_id: machine_id.into(),
            agent_type: agent_type.into(),
        }
    }

    pub fn enable_client_update_admission(&self) {
        #[cfg(unix)]
        self.client_update_admission.store(true, std::sync::atomic::Ordering::Release);
    }
    fn client_activity(&self) -> Result<Option<Box<dyn Send>>, SessionError> {
        if !self.client_update_admission.load(std::sync::atomic::Ordering::Acquire) { return Ok(None); }
        #[cfg(test)]
        if let Some(acquire) = self.test_client_activity.lock().map_err(|_| SessionError::new("test activity lock"))?.as_ref() {
            return acquire().map(Some).map_err(|_| SessionError::new("client update in progress or activity lease unavailable"));
        }
        pharos_platform::ClientActivityLease::acquire().map(|lease| Some(Box::new(lease) as Box<dyn Send>))
            .map_err(|_| SessionError::new("client update in progress or activity lease unavailable"))
    }
    pub fn client_update_blockers(&self) -> Result<usize, SessionError> {
        if !self.client_update_admission.load(std::sync::atomic::Ordering::Acquire) {
            return Err(SessionError::new("client update admission unavailable"));
        }
        let sessions = self.sessions.lock().map_err(|_| SessionError::new("sessions lock"))?;
        let active = sessions.values().filter(|r| !matches!(r.summary.status, SessionActivityStatus::Idle | SessionActivityStatus::Stopped)).count();
        drop(sessions);
        let uncertain = usize::from(self.client_update_uncertain.load(std::sync::atomic::Ordering::Acquire));
        self.lifecycle.client_update_blockers()?.checked_add(active).and_then(|v| v.checked_add(uncertain)).ok_or_else(|| SessionError::Storage("client update blocker count overflow".into()))
    }

    /// Interrupt only the active turn created by this exact local request.
    /// `None` means no correlated running turn is visible yet; the caller must
    /// not infer a terminal outcome. DSH history retains the terminal for send.
    /// Retired request-only path: it cannot durably deduplicate dispatch.
    pub fn interrupt_request(&self, _session_id: &str, _request_id: &str) -> Result<Option<pharos_agent_session::InterruptOutcome>, SessionError> {
        Err(SessionError::UnsupportedOperation { operation: "interrupt".into(), message: "durable interrupt operation ID required".into() })
    }

    /// Owner-authenticated callers supply an independent operation ID. The
    /// active and adapter locks fence the provider target; the lifecycle SQL
    /// claim commits before the call and releases its DB mutex before dispatch.
    pub fn durable_interrupt(&self, session_id: &str, request_id: &str, operation_id: &str) -> Result<crate::lifecycle_store::InterruptReceipt, SessionError> {
        let _client_activity = self.client_activity()?;
        use crate::lifecycle_store::InterruptState;
        if request_id == operation_id || [session_id,request_id,operation_id].iter().any(|v| v.is_empty() || v.len()>128 || v.chars().any(char::is_control)) { return Err(SessionError::InvalidRequest("invalid interrupt identifier".into())); }
        let admitted = self.lifecycle.admit_interrupt(operation_id, session_id, request_id)?;
        if admitted.state != InterruptState::Pending { return self.durable_interrupt_receipt(session_id,operation_id)?.ok_or_else(|| SessionError::new("interrupt receipt missing")); }
        if self.lifecycle.interrupt_claim_conflicted(operation_id)? {return Err(SessionError::IdempotencyConflict("interrupt already claimed".into()));}
        if let Some((state, Some(turn))) = self.lifecycle.session_request(session_id, request_id)? {
            if state == "terminal" && matches!(turn.status, TurnStatus::Cancelled | TurnStatus::Completed | TurnStatus::Failed) {
                self.lifecycle.reconcile_interrupt_terminal(operation_id)?;
                return self.lifecycle.interrupt_receipt(operation_id)?.ok_or_else(|| SessionError::new("interrupt receipt missing"));
            }
        }
        let active = self.active_requests.lock().map_err(|_| SessionError::new("active requests lock"))?;
        // Another same-key caller may have completed while this one waited.
        let current_receipt = self.lifecycle.interrupt_receipt(operation_id)?.ok_or_else(|| SessionError::new("interrupt receipt missing"))?;
        if current_receipt.state != InterruptState::Pending { drop(active); return self.durable_interrupt_receipt(session_id,operation_id)?.ok_or_else(|| SessionError::new("interrupt receipt missing")); }
        if self.lifecycle.interrupt_claim_conflicted(operation_id)? {return Err(SessionError::IdempotencyConflict("interrupt already claimed".into()));}
        let Some((current, Some(turn_id))) = active.get(session_id) else { return Ok(current_receipt); };
        if current != request_id { return Err(SessionError::IdempotencyConflict("request does not own active turn".into())); }
        let adapter_sid = {
            let sessions=self.sessions.lock().map_err(|_| SessionError::new("sessions lock"))?;
            sessions.get(session_id).map(|record| record.adapter_session_id.clone()).ok_or_else(|| SessionError::new("active session missing"))?
        };
        let mut adapter = self.adapter.lock();
        if !adapter.supports_correlated_interrupt(&adapter_sid) {
            return Err(SessionError::UnsupportedOperation { operation:"interrupt".into(), message:"provider cannot atomically target the requested turn; no cancellation was sent".into() });
        }
        if adapter.active_turn_id(&adapter_sid).as_deref() != Some(turn_id.as_str()) {
            return Err(SessionError::IdempotencyConflict("provider active turn mismatch or unavailable".into()));
        }
        let permit = self.lifecycle.claim_interrupt(operation_id, session_id, request_id, turn_id)?;
        match adapter.interrupt(&adapter_sid) {
            Ok(outcome) if outcome.turn_id.as_deref() == Some(turn_id.as_str()) => permit.dispatched()?,
            _ => permit.unknown()?,
        }
        self.lifecycle.interrupt_receipt(operation_id)?.ok_or_else(|| SessionError::new("interrupt receipt missing"))
    }

    /// A stored operation is not authorization; the caller must authenticate.
    pub fn durable_interrupt_receipt(&self, session: &str, operation: &str) -> Result<Option<crate::lifecycle_store::InterruptReceipt>, SessionError> {
        let Some(receipt) = self.lifecycle.interrupt_receipt(operation)? else { return Ok(None); };
        if receipt.session_id != session { return Err(SessionError::IdempotencyConflict("interrupt session mismatch".into())); }
        if receipt.state == crate::lifecycle_store::InterruptState::Pending && self.lifecycle.interrupt_claim_conflicted(operation)? {return Err(SessionError::IdempotencyConflict("interrupt already claimed".into()));}
        if let Some((state, Some(turn))) = self.lifecycle.session_request(session, &receipt.request_id)? {
            if state == "terminal" && matches!(turn.status, TurnStatus::Cancelled | TurnStatus::Completed | TurnStatus::Failed) {
                self.lifecycle.reconcile_interrupt_terminal(operation)?;
                return self.lifecycle.interrupt_receipt(operation);
            }
        }
        Ok(Some(receipt))
    }

    pub fn request_receipt(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> Result<Option<(String, Option<CanonicalTurn>)>, SessionError> {
        let Some((mut state, turn)) = self.lifecycle.session_request(session_id, request_id)?
        else {
            return Ok(None);
        };
        if state == "accepted" || state == "running" {
            let active = self
                .active_requests
                .lock()
                .map_err(|_| SessionError::new("active requests lock"))?;
            if !active
                .get(session_id)
                .is_some_and(|(id, _)| id == request_id)
            {
                state = "uncertain".into();
            }
        }
        Ok(Some((state, turn)))
    }

    fn send_gate(&self, session_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self.send_gates.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    // All aliases for a provider-native conversation share this gate. The
    // The process-wide registry also fences separate services for the same Node.
    fn native_gate(&self, session_id: &str) -> Result<Option<Arc<Mutex<()>>>, SessionError> {
        let identity = if let Some(metadata) = self.lifecycle.get_session_metadata(session_id)? {
            metadata.native_id.map(|native| (metadata.agent_type, native))
        } else {
            self.lifecycle.resolve_discovered_session(session_id)?
                .map(|record| (record.agent, record.native_id))
        };
        let Some((provider, native)) = identity else {
            return Ok(None);
        };
        if native.is_empty() {
            return Ok(None);
        }
        type NativeGateKey = (String, String, String);
        static NATIVE_GATES: OnceLock<Mutex<HashMap<NativeGateKey, Weak<Mutex<()>>>>> = OnceLock::new();
        let key = (
            self.machine_id.clone(),
            normalize_agent_label(&provider).to_ascii_lowercase(),
            native,
        );
        let mut gates = NATIVE_GATES.get_or_init(|| Mutex::new(HashMap::new()))
            .lock().map_err(|_| SessionError::new("native gate map poisoned"))?;
        if let Some(gate) = gates.get(&key).and_then(Weak::upgrade) {
            return Ok(Some(gate));
        }
        gates.retain(|_, gate| gate.strong_count() > 0);
        let gate = Arc::new(Mutex::new(()));
        gates.insert(key, Arc::downgrade(&gate));
        Ok(Some(gate))
    }

    pub fn with_lifecycle_store(mut self, store: Arc<LifecycleStore>) -> Self {
        self.lifecycle = store;
        self
    }

    pub fn set_lifecycle_store(&mut self, store: Arc<LifecycleStore>) {
        self.lifecycle = store;
    }

    pub fn lifecycle_store(&self) -> &Arc<LifecycleStore> {
        &self.lifecycle
    }

    pub fn supports_resume(&self) -> bool {
        self.adapter.lock().supports_resume()
    }

    fn resolve_adapter_session_id(&self, session_id: &str) -> String {
        self.sessions
            .lock()
            .ok()
            .and_then(|guard| {
                guard
                    .get(session_id)
                    .map(|rec| rec.adapter_session_id.clone())
            })
            .unwrap_or_else(|| session_id.to_owned())
    }

    pub fn is_adapter_disconnected(&self, session_id: &str) -> bool {
        let adapter_id = self.resolve_adapter_session_id(session_id);
        self.adapter.lock().is_disconnected(&adapter_id)
    }

    /// Re-attach to a stopped or persisted/discovered session on the configured adapter.
    pub fn revive_existing_session(
        &self,
        session_id: &str,
        mode_override: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        let _client_activity = self.client_activity()?;
        let gate = self.send_gate(session_id);
        let _guard = gate.try_lock().map_err(|_| SessionError::SessionActive {
            session_id: session_id.to_owned(),
            message: "an active turn must finish before revival".into(),
            activity: Vec::new(),
        })?;
        let native_gate = self.native_gate(session_id)?;
        let _native_guard = native_gate.as_ref().map(|gate| gate.try_lock()).transpose()
            .map_err(|_| SessionError::SessionActive {
                session_id: session_id.to_owned(),
                message: "the native session has an active operation".into(),
                activity: Vec::new(),
            })?;
        self.revive_existing_session_under_gate(session_id, mode_override, None, None)
    }

    // Called only while the per-session send gate is held.
    fn revive_existing_session_under_gate(
        &self,
        session_id: &str,
        mode_override: Option<&str>,
        current_request: Option<&str>,
        bound: Option<&crate::lifecycle_store::NativeSessionBinding>,
    ) -> Result<SessionSummary, SessionError> {
        if bound.is_none() && self.lifecycle.has_source_bound_identity(session_id)? {
            return Err(SessionError::UnsupportedOperation { operation: "revive".into(), message: "source-bound session requires explicit source verification".into() });
        }
        if self.lifecycle.is_deleted(session_id)? {
            return Err(SessionError::new(format!(
                "session not found: {session_id}"
            )));
        }

        let existing = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            guard.get(session_id).map(|rec| {
                (
                    rec.summary.clone(),
                    rec.vendor_thread_id.clone(),
                    rec.adapter_session_id.clone(),
                )
            })
        };

        if let Some((ref summary, _, _)) = existing
            && summary.status != SessionActivityStatus::Stopped
        {
            if !self.supports_resume_for_session(session_id) {
                return Err(SessionError::UnsupportedOperation {
                    operation: "revive".into(),
                    message: format!(
                        "the {} session adapter does not support reviving sessions",
                        self.agent_type
                    ),
                });
            }
            return Ok(summary.clone());
        }

        let (workspace_path, native_id, title, mode, model, agent_match, resolved_agent_type) =
            if let Some((summary, vendor_id, _)) = existing.clone() {
                let stored = self.lifecycle.get_session_metadata(session_id)?;
                (
                    summary.workspace_path,
                    summary.native_id.or(Some(vendor_id)),
                    summary.title,
                    mode_override
                        .map(str::to_owned)
                        .or_else(|| stored.as_ref().and_then(|m| m.mode.clone())),
                    stored.and_then(|m| m.model),
                    true,
                    summary.agent_type,
                )
            } else if let Some(meta) = self.lifecycle.get_session_metadata(session_id)? {
                let compatible = normalize_agent_label(&self.agent_type) == "auto"
                    || normalize_agent_label(&meta.agent_type)
                        == normalize_agent_label(&self.agent_type);
                (
                    meta.workspace_path,
                    meta.native_id.or_else(|| {
                        (normalize_agent_label(&meta.agent_type) != "claude")
                            .then(|| session_id.to_owned())
                    }),
                    meta.title,
                    mode_override.map(str::to_owned).or(meta.mode),
                    meta.model,
                    compatible,
                    meta.agent_type,
                )
            } else if let Some(disc) = self.lifecycle.resolve_discovered_session(session_id)? {
                if disc.is_read_only_history() && bound.is_none() {
                    return Err(SessionError::UnsupportedOperation {
                        operation: "revive".into(),
                        message: "discovered history is read-only and has no resume contract"
                            .into(),
                    });
                }
                let compatible = normalize_agent_label(&self.agent_type) == "auto"
                    || normalize_agent_label(&disc.agent)
                        == normalize_agent_label(&self.agent_type);
                (
                    disc.cwd,
                    Some(disc.native_id),
                    disc.title,
                    mode_override.map(str::to_owned),
                    disc.model,
                    compatible,
                    disc.agent,
                )
            } else {
                return Err(SessionError::new(format!(
                    "session not found: {session_id}"
                )));
            };

        if bound.is_none() && !self.supports_resume_for_session(session_id) {
            return Err(SessionError::UnsupportedOperation {
                operation: "revive".into(),
                message: format!(
                    "the {} session adapter does not support reviving sessions",
                    self.agent_type
                ),
            });
        }
        if !agent_match {
            return Err(SessionError::UnsupportedOperation {
                operation: "revive".into(),
                message: format!(
                    "session {session_id} cannot be resumed by the configured `{}` adapter",
                    self.agent_type
                ),
            });
        }

        // Claude's process-local key is not a vendor session ID. Older rows
        // persisted that key as native_id before the CLI emitted its real ID.
        let native_id = native_id.filter(|id| {
            !(normalize_agent_label(&resolved_agent_type) == "claude"
                && id.strip_prefix("claude-").is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()))
        });
        let persisted_turns = self.lifecycle.list_session_turns(session_id)?;
        if native_id.is_none() && !persisted_turns.is_empty() {
            return Err(SessionError::new("cannot revive session with history and no native session id"));
        }
        if native_id.is_none() && normalize_agent_label(&resolved_agent_type) == "claude"
            && !self.lifecycle.claude_fresh_start_proven(session_id, current_request)?
        {
            return Err(SessionError::new("cannot prove Claude session was never submitted"));
        }
        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: bound.is_some() };
        let (started, observed_native) = {
            let mut adapter = self.adapter.lock();
            let request = StartSessionRequest {
                workspace_path: workspace_path.clone(),
                model: model.clone(),
                mode: if bound.is_some() { None } else { mode.clone() },
            };
            let started = if let Some(binding) = bound {
                if native_id.as_deref() != Some(binding.native_id.as_str()) || workspace_path != binding.cwd || resolved_agent_type != "codex" {
                    return Err(SessionError::InvalidRequest("source-bound identity changed".into()));
                }
                adapter.resume_source_bound_for(session_id, request, &binding.native_id, Path::new(&binding.home), Path::new(&binding.source_path), Path::new(&binding.cwd))
            } else if let Some(ref target) = native_id {
                adapter.resume_session_for(
                    session_id,
                    request,
                    target,
                )
            } else if normalize_agent_label(&resolved_agent_type) == "claude" {
                adapter.start_session_for_provider(pharos_protocol::AdapterKind::Claude, request)
            } else {
                return Err(SessionError::new("cannot revive session without a native session id"));
            }.map_err(|error| Self::map_adapter_lifecycle_error("revive", session_id, error))?;
            let observed = adapter.native_session_id(&started.session_id);
            (started, observed)
        };

        let now = rfc3339_now();
        let ts_ms = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        let final_native_id = native_id.or(observed_native);

        let summary = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(rec) = sessions.get_mut(session_id) {
                rec.adapter_session_id = started.session_id.clone();
                rec.vendor_thread_id = started.vendor_thread_id.clone();
                rec.summary.status = SessionActivityStatus::Idle;
                rec.summary.updated_at = now;
                if let Some(ref nid) = final_native_id {
                    rec.summary.native_id = Some(nid.clone());
                }
                rec.summary.clone()
            } else {
                let summary = SessionSummary {
                    session_id: session_id.to_owned(),
                    machine_id: self.machine_id.clone(),
                    agent_type: resolved_agent_type.clone(),
                    workspace_path: workspace_path.clone(),
                    title: if title.trim().is_empty() {
                        format!("{} session", resolved_agent_type)
                    } else {
                        title.clone()
                    },
                    status: SessionActivityStatus::Idle,
                    latest_message_preview: None,
                    updated_at: now,
                    avatar_seed: session_id.to_owned(),
                    archived: false,
                    archived_at: None,
                    inventory_stale: None,
                    connection_route: Some("local".into()),
                    provenance: None,
                    native_id: final_native_id.clone(),
                    resume_command: None,
                    model: model.clone(),
                    tokens_used: None,
                };
                sessions.insert(
                    session_id.to_owned(),
                    SessionRecord {
                        summary: summary.clone(),
                        vendor_thread_id: started.vendor_thread_id.clone(),
                        adapter_session_id: started.session_id.clone(),
                        turns: persisted_turns,
                    },
                );
                summary
            }
        };

        self.lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: session_id.to_owned(),
                host_id: self.machine_id.clone(),
                agent_type: resolved_agent_type,
                workspace_path,
                native_id: final_native_id,
                mode,
                model,
                title,
                created_at_ms: ts_ms,
                updated_at_ms: ts_ms,
            })?;

        emit_session_updated(self.events.as_ref(), summary.clone());
        update_outcome.completed = true;
        Ok(summary)
    }

    fn hydrate_summary(
        &self,
        mut summary: SessionSummary,
    ) -> Result<Option<SessionSummary>, SessionError> {
        if let Some(record) = self.lifecycle.get(&summary.session_id)? {
            if record.deleted {
                return Ok(None);
            }
            summary.archived = record.archived;
            summary.archived_at = record.archived_at;
        }
        Ok(Some(summary))
    }

    fn validate_lifecycle_request(
        session_id: &str,
        expected: SessionLifecycleAction,
        request: &SessionLifecycleRequest,
    ) -> Result<String, SessionError> {
        if request.action != expected || request.session_id != session_id {
            return Err(SessionError::InvalidRequest(
                "lifecycle request action/sessionId mismatch".into(),
            ));
        }
        if let Err(code) = request.validate() {
            let reason = match code {
                SessionLifecycleErrorCode::InvalidRequest => "invalid lifecycle request",
                _ => "lifecycle request validation failed",
            };
            return Err(SessionError::InvalidRequest(reason.into()));
        }
        Ok(format!(
            "{}:{}:{}",
            request.action.as_str(),
            request.stop_activity,
            request.confirm_session_id.as_deref().unwrap_or("")
        ))
    }

    fn map_adapter_lifecycle_error(
        operation: &str,
        session_id: &str,
        error: AdapterError,
    ) -> SessionError {
        match error.code {
            Some("sessionActive") => SessionError::SessionActive {
                session_id: session_id.to_owned(),
                message: error.message,
                activity: error.activity,
            },
            Some("unsupportedOperation") => SessionError::UnsupportedOperation {
                operation: operation.to_owned(),
                message: error.message,
            },
            Some("unknownSession") => SessionError::new(format!("session not found: {session_id}")),
            Some("ambiguousSessionId") => SessionError::InvalidRequest(error.message),
            _ => SessionError::Adapter(error.to_string()),
        }
    }

    /// Wait for a turn in short slices, releasing the adapter lock between
    /// slices. That lets the web layer drain deferred question frames and write
    /// answers on the same provider connection while the turn is in flight.
    ///
    /// After every slice, an adapter that can observe its provider's journal
    /// (see [`pharos_agent_session::SessionAdapter::peek_turn`]) is asked for the
    /// parse-so-far view of the running turn; a changed part list is streamed to
    /// the web layer as an honest [`ClientEvent::TurnUpdated`] preview at that
    /// polling granularity (never a fabricated terminal state).
    fn wait_turn_yielding(
        &self,
        public_session_id: &str,
        adapter_session_id: &str,
        turn_id: &str,
        user_text: &str,
    ) -> Result<pharos_agent_session::TurnOutcome, SessionError> {
        const SLICE: Duration = Duration::from_millis(250);
        let turn_number = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            sessions
                .get(public_session_id)
                .map(|r| r.turns.len() as u32 + 1)
                .unwrap_or(1)
        };
        let created_at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        let mut streamed_parts: Vec<TurnPart> = Vec::new();
        let mut streamed_any = false;
        loop {
            let (result, peeked) = {
                let mut adapter = self.adapter.lock();
                let result = adapter.wait_turn(adapter_session_id, turn_id, SLICE);
                let timed_out = match &result {
                    Ok(_) => false,
                    Err(error) => adapter_wait_timed_out(error),
                };
                let peeked = if timed_out {
                    adapter.peek_turn(adapter_session_id)
                } else {
                    None
                };
                (result, peeked)
            };
            // Stream only the running turn the caller is waiting for, and only
            // when the honest part view actually advanced.
            if let Some(peek) = peeked
                && peek.turn_id == turn_id
            {
                let parts = compose_turn_parts(user_text, &peek.parts);
                if !streamed_any || parts != streamed_parts {
                    streamed_any = true;
                    streamed_parts = parts.clone();
                    self.events.emit(ClientEvent::TurnUpdated {
                        turn: CanonicalTurn {
                            turn_id: turn_id.to_owned(),
                            session_id: public_session_id.to_owned(),
                            turn_number,
                            status: TurnStatus::InProgress,
                            created_at: created_at.clone(),
                            completed_at: None,
                            assistant_text: Vec::new(),
                            parts,
                        },
                    });
                }
            }
            match result {
                Ok(outcome) => return Ok(outcome),
                Err(error) if adapter_wait_timed_out(&error) => {
                    // A slow turn or a human approval is not a failed turn.
                    // Continue observing until the provider reports an outcome
                    // or the connection actually fails.
                }
                Err(error) => return Err(SessionError::Adapter(error.to_string())),
            }
        }
    }

    /// True when the configured adapter can change a session's mode
    /// mid-session. A poisoned lock degrades to read-only rather than claiming
    /// a writable control the service cannot use.
    pub fn supports_mode_update(&self) -> bool {
        self.adapter.lock().supports_mode_update()
    }

    pub fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        if !self.owns_live_session(session_id) { return None; }
        let native = self.resolve_adapter_session_id(session_id);
        self.adapter.lock().native_commands(&native)
    }
    pub fn session_input_config(
        &self,
        session_id: &str,
    ) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, SessionError> {
        if !self.owns_live_session(session_id) {
            return Ok(None);
        }
        let native = self.resolve_adapter_session_id(session_id);
        self.adapter
            .lock()
            .input_config(&native)
            .map_err(|e| SessionError::Adapter(e.to_string()))
    }
    pub fn set_session_input_config(
        &self,
        session_id: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), SessionError> {
        let _client_activity = self.client_activity()?;
        if !self.owns_live_session(session_id) {
            return Err(SessionError::UnsupportedOperation { operation: "inputConfig".into(), message: "session is no longer owned and live".into() });
        }
        let native = self.resolve_adapter_session_id(session_id);
        self.adapter
            .lock()
            .set_input_config(&native, model, effort)
            .map_err(|e| match e.code {
                Some("invalidRequest") => SessionError::InvalidRequest(e.message),
                Some("unsupportedOperation") => SessionError::UnsupportedOperation {
                    operation: "inputConfig".into(),
                    message: e.message,
                },
                _ => SessionError::Adapter(e.to_string()),
            })
    }

    pub fn supports_mode_update_for_session(&self, session_id: &str) -> bool {
        self.adapter
            .lock()
            .supports_mode_update_for_session(session_id)
    }

    pub fn lifecycle_capabilities_for_session(
        &self,
        session_id: &str,
    ) -> SessionLifecycleCapabilities {
        self.adapter
            .lock()
            .lifecycle_capabilities_for_session(session_id)
    }

    /// Protocol recovery capability for cached history, without attaching it.
    /// This is not proof of provider login, native availability or completion.
    pub fn can_resume_discovered_session(&self, session_id: &str) -> Result<bool, SessionError> {
        let record = self
            .lifecycle
            .resolve_discovered_session(session_id)?
            .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
        if record.is_read_only_history()
            || (normalize_agent_label(&self.agent_type) != "auto"
                && normalize_agent_label(&record.agent) != normalize_agent_label(&self.agent_type))
        {
            return Ok(false);
        }
        Ok(self.supports_resume_for_session(session_id))
    }

    pub fn supports_resume_for_session(&self, session_id: &str) -> bool {
        if !matches!(self.lifecycle.has_source_bound_identity(session_id), Ok(false)) { return false; }
        self.adapter.lock().supports_resume_for_session(session_id)
    }

    /// Change a session's mode on the adapter's real provider channel.
    ///
    /// Never fakes success: an adapter without a mid-session mode channel
    /// returns its explicit error as [`SessionError::Adapter`].
    pub fn set_session_mode(&self, session_id: &str, mode: &str) -> Result<(), SessionError> {
        let _client_activity = self.client_activity()?;
        let adapter_sid = self.resolve_adapter_session_id(session_id);
        let mut adapter = self.adapter.lock();
        adapter
            .set_mode(&adapter_sid, mode)
            .map_err(|error| SessionError::Adapter(error.to_string()))
    }

    /// Drain right-panel surface-ingestion items observed by the adapter
    /// (REPORT §9 Phase 3). The HTTP layer applies them to its `SurfaceHub`;
    /// this service stays transport-only and never fabricates section data.
    pub fn take_surface_ingest(&self) -> Result<Vec<pharos_api::SurfaceIngestItem>, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut adapter = self.adapter.lock();
        Ok(adapter.take_surface_ingest())
    }

    pub fn record_provider_hook(
        &self,
        session_id: &str,
        provider: Option<&str>,
        status: SessionActivityStatus,
        note: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        let clean_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let now = rfc3339_now();
        {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(rec) = sessions.get_mut(session_id) {
                rec.summary.status = status;
                rec.summary.updated_at = now;
                if let Some(text) = clean_note {
                    rec.summary.latest_message_preview = Some(text);
                }
                let summary = rec.summary.clone();
                drop(sessions);
                emit_session_updated(self.events.as_ref(), summary.clone());
                return Ok(summary);
            }
        }

        let summary = if let Some(meta) = self.lifecycle.get_session_metadata(session_id)? {
            let agent_type = provider
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| meta.agent_type.clone());
            SessionSummary {
                session_id: session_id.to_owned(),
                machine_id: if meta.host_id.trim().is_empty() {
                    self.machine_id.clone()
                } else {
                    meta.host_id
                },
                agent_type: agent_type.clone(),
                workspace_path: meta.workspace_path,
                title: if meta.title.trim().is_empty() {
                    format!("{agent_type} session")
                } else {
                    meta.title
                },
                status,
                latest_message_preview: clean_note,
                updated_at: now,
                avatar_seed: session_id.to_owned(),
                archived: false,
                archived_at: None,
                inventory_stale: None,
                connection_route: Some("local".into()),
                provenance: None,
                native_id: meta.native_id,
                resume_command: None,
                model: meta.model,
                tokens_used: None,
            }
        } else {
            let discovered = self
                .lifecycle
                .resolve_discovered_session(session_id)?
                .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
            let agent_type = provider
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| discovered.agent.clone());
            SessionSummary {
                session_id: session_id.to_owned(),
                machine_id: discovered.machine_id,
                agent_type: agent_type.clone(),
                workspace_path: discovered.cwd,
                title: if discovered.title.trim().is_empty() {
                    format!("{agent_type} session")
                } else {
                    discovered.title
                },
                status,
                latest_message_preview: clean_note,
                updated_at: now,
                avatar_seed: session_id.to_owned(),
                archived: false,
                archived_at: None,
                inventory_stale: None,
                connection_route: Some("local".into()),
                provenance: None,
                native_id: Some(discovered.native_id),
                resume_command: None,
                model: discovered.model,
                tokens_used: (discovered.tokens_used > 0).then_some(discovered.tokens_used),
            }
        };

        let vendor_thread_id = summary
            .native_id
            .clone()
            .unwrap_or_else(|| session_id.to_owned());
        {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            sessions.insert(
                session_id.to_owned(),
                SessionRecord {
                    summary: summary.clone(),
                    vendor_thread_id,
                    adapter_session_id: String::new(),
                    turns: Vec::new(),
                },
            );
        }
        emit_session_updated(self.events.as_ref(), summary.clone());
        Ok(summary)
    }

    pub fn list_channel_kanban_cards(
        &self,
        channel_id: &str,
    ) -> Result<Vec<ChannelKanbanCardRecord>, SessionError> {
        self.lifecycle.list_channel_kanban_cards(channel_id)
    }

    pub fn create_channel_kanban_card(
        &self,
        channel_id: &str,
        title: &str,
        status: Option<&str>,
        assignee_member_id: Option<&str>,
        session_id: Option<&str>,
        blocker_reason: Option<&str>,
    ) -> Result<ChannelKanbanCardRecord, SessionError> {
        self.lifecycle.create_channel_kanban_card(
            channel_id,
            title,
            status,
            assignee_member_id,
            session_id,
            blocker_reason,
        )
    }

    pub fn update_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
        patch: ChannelKanbanCardPatch,
    ) -> Result<Option<ChannelKanbanCardRecord>, SessionError> {
        self.lifecycle
            .update_channel_kanban_card(channel_id, card_id, patch)
    }

    pub fn delete_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
    ) -> Result<bool, SessionError> {
        self.lifecycle
            .delete_channel_kanban_card(channel_id, card_id)
    }
}

fn normalize_agent_label(raw: &str) -> &str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-code" => "claude",
        "cursor-acp" | "cursor_acp" => "cursor-acp",
        "cursor" | "cursor-argv" | "cursor-cli" => "cursor",
        "agy" | "antigravity" => "agy",
        "opencode" => "opencode",
        "codex" => "codex",
        "dsh" => "dsh",
        _ => raw.trim(),
    }
}

/// A short-timeout read is the adapters' only "not finished yet" signal; any
/// other error must fail the turn instead of being retried.
fn adapter_wait_timed_out(error: &AdapterError) -> bool {
    if error.code == Some("providerObservationFailed") {
        return false;
    }
    let message = error.to_string().to_ascii_lowercase();
    message.contains("timed out")
        || message.contains("timeout")
        || message.contains("did not complete")
}

/// Compose a turn's part list: the human prompt first (unless the provider's
/// own transcript already starts with the same prompt), then the provider's
/// parts in event order.
fn compose_turn_parts(user_text: &str, outcome_parts: &[TurnPart]) -> Vec<TurnPart> {
    let mut parts = Vec::with_capacity(outcome_parts.len() + 1);
    let prompt_already_present = matches!(
        outcome_parts.first(),
        Some(TurnPart::UserText { text }) if text == user_text
    );
    if !prompt_already_present {
        parts.push(TurnPart::UserText {
            text: user_text.to_owned(),
        });
    }
    parts.extend(outcome_parts.iter().cloned());
    parts
}

fn summary_from_metadata(meta: SessionMetadataRecord) -> SessionSummary {
    let updated_at =
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(meta.updated_at_ms) * 1_000_000)
            .ok()
            .and_then(|time| time.format(&Rfc3339).ok())
            .unwrap_or_else(|| "1970-01-01T00:00:00Z".into());
    SessionSummary {
        avatar_seed: meta.session_id.clone(),
        session_id: meta.session_id,
        machine_id: meta.host_id,
        agent_type: meta.agent_type,
        workspace_path: meta.workspace_path,
        title: meta.title,
        status: SessionActivityStatus::Stopped,
        latest_message_preview: None,
        updated_at,
        archived: false,
        archived_at: None,
        inventory_stale: None,
        connection_route: Some("local".into()),
        provenance: None,
        native_id: meta.native_id,
        resume_command: None,
        model: meta.model,
        tokens_used: None,
    }
}

impl AdapterSessionService {
    fn start_session_routed(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        provider: Option<pharos_protocol::AdapterKind>,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: false };
        let (started, adapter_native_id, agent_type) = {
            let mut adapter = self.adapter.lock();
            let agent_type = instance
                .map(|id| {
                    format!(
                        "{}:{id}",
                        provider
                            .unwrap_or(pharos_protocol::AdapterKind::Acp)
                            .as_str()
                    )
                })
                .or_else(|| provider.map(|p| p.as_str().to_owned()))
                .unwrap_or_else(|| {
                    if self.agent_type == "auto" {
                        adapter.kind().as_str().to_owned()
                    } else {
                        self.agent_type.clone()
                    }
                });
            let req = StartSessionRequest {
                workspace_path: workspace_path.to_owned(),
                model: model.map(str::to_owned),
                mode: mode.map(str::to_owned),
            };
            let started = if let Some(instance) = instance {
                adapter.start_session_for_provider_instance(
                    provider.unwrap_or(pharos_protocol::AdapterKind::Acp),
                    instance,
                    req,
                )
            } else {
                match provider {
                    Some(p) => adapter.start_session_for_provider(p, req),
                    None => adapter.start_session(req),
                }
            }
            .map_err(|e| SessionError::Adapter(e.to_string()))?;
            let native_id = adapter.native_session_id(&started.session_id).or_else(|| {
                (normalize_agent_label(&agent_type) != "claude")
                    .then(|| started.vendor_thread_id.clone())
            });
            (started, native_id, agent_type)
        };
        self.lifecycle.clear_tombstone(&started.session_id)?;
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        let ts_ms = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        let title = format!("{} session", agent_type);
        let summary = SessionSummary {
            session_id: started.session_id.clone(),
            machine_id: self.machine_id.clone(),
            agent_type: agent_type.clone(),
            workspace_path: workspace_path.to_owned(),
            title: title.clone(),
            status: SessionActivityStatus::Idle,
            latest_message_preview: None,
            updated_at: now,
            avatar_seed: started.session_id.clone(),
            archived: false,
            archived_at: None,
            inventory_stale: None,
            connection_route: Some("local".into()),
            provenance: None,
            native_id: adapter_native_id.clone(),
            resume_command: None,
            model: model.map(str::to_owned),
            tokens_used: None,
        };
        {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            sessions.insert(
                started.session_id.clone(),
                SessionRecord {
                    summary: summary.clone(),
                    vendor_thread_id: started.vendor_thread_id,
                    adapter_session_id: started.session_id.clone(),
                    turns: Vec::new(),
                },
            );
        }
        self.lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: summary.session_id.clone(),
                host_id: self.machine_id.clone(),
                agent_type: agent_type.clone(),
                workspace_path: workspace_path.to_owned(),
                native_id: adapter_native_id,
                mode: mode.map(str::to_owned),
                model: summary.model.clone(),
                title,
                created_at_ms: ts_ms,
                updated_at_ms: ts_ms,
            })?;
        if normalize_agent_label(&agent_type) == "claude" {
            self.lifecycle.mark_claude_unsubmitted(&summary.session_id)?;
        }
        emit_session_updated(self.events.as_ref(), summary.clone());
        update_outcome.completed = true;
        Ok(summary)
    }
}

impl SessionService for AdapterSessionService {
    fn list_sessions(&self) -> Result<Vec<SessionSummary>, SessionError> {
        let mut raw_summaries: Vec<SessionSummary> = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            guard.values().map(|r| r.summary.clone()).collect()
        };
        let mut known_ids: HashSet<String> = raw_summaries
            .iter()
            .map(|summary| summary.session_id.clone())
            .collect();
        for metadata in self.lifecycle.list_session_metadata()? {
            if known_ids.insert(metadata.session_id.clone()) {
                raw_summaries.push(summary_from_metadata(metadata));
            }
        }
        let lifecycle = self.lifecycle.list_inventory_lifecycle()?;
        let mut visible = Vec::with_capacity(raw_summaries.len());
        for mut summary in raw_summaries {
            if let Some((archived, archived_at, deleted)) = lifecycle.get(&summary.session_id) {
                if *deleted {
                    continue;
                }
                summary.archived = *archived;
                summary.archived_at.clone_from(archived_at);
            }
            visible.push(summary);
        }
        Ok(visible)
    }

    fn get_session(&self, session_id: &str) -> Result<SessionSummary, SessionError> {
        if self.lifecycle.is_deleted(session_id)? {
            return Err(SessionError::new(format!(
                "session not found: {session_id}"
            )));
        }
        let summary = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            guard.get(session_id).map(|r| r.summary.clone())
        };
        let summary = summary
            .or(self
                .lifecycle
                .get_session_metadata(session_id)?
                .map(summary_from_metadata))
            .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
        self.hydrate_summary(summary)?
            .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))
    }

    fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, SessionError> {
        if self.lifecycle.is_deleted(session_id)? {
            return Err(SessionError::new(format!(
                "session not found: {session_id}"
            )));
        }
        let guard = self
            .sessions
            .lock()
            .map_err(|_| SessionError::new("sessions lock"))?;
        if let Some(turns) = guard.get(session_id).map(|r| r.turns.clone()) {
            return Ok(turns);
        }
        drop(guard);
        if self.lifecycle.get_session_metadata(session_id)?.is_some() {
            return self.lifecycle.list_session_turns(session_id);
        }
        Err(SessionError::new(format!(
            "session not found: {session_id}"
        )))
    }

    fn start_session(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        self.start_session_with_provider(workspace_path, mode, None)
    }

    fn start_session_with_provider(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        provider: Option<pharos_protocol::AdapterKind>,
    ) -> Result<SessionSummary, SessionError> {
        self.start_session_routed(workspace_path, mode, provider, None, None)
    }

    fn start_session_with_instance(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        instance: &str,
    ) -> Result<SessionSummary, SessionError> {
        self.start_session_routed(
            workspace_path,
            mode,
            Some(pharos_protocol::AdapterKind::Acp),
            Some(instance),
            None,
        )
    }

    fn start_session_with_options(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
        provider: Option<pharos_protocol::AdapterKind>,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        self.start_session_routed(workspace_path, mode, provider, instance, model)
    }

    fn send_message(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, SessionError> {
        self.send_message_inner(session_id, request, false, None, false)
    }

    fn steer(&self, session_id: &str, request: SteerSessionRequest) -> Result<(), SessionError> {
        let _client_activity = self.client_activity()?;
        let adapter_sid = self.resolve_adapter_session_id(session_id);
        let mut adapter = self.adapter.lock();
        adapter
            .send_prompt(&adapter_sid, &request.text, PromptMode::Steer)
            .map_err(|e| SessionError::Adapter(e.to_string()))?;
        Ok(())
    }

    fn resolve_approval(
        &self,
        _session_id: &str,
        _request: ResolveApprovalRequest,
    ) -> Result<(), SessionError> {
        // Live HITL resolve is owned by `pharos-hitl::CodexHitlClient` until
        // SessionAdapter gains defer-approval + resolve_approval methods.
        Err(SessionError::new(
            "resolve_approval via SessionAdapter not supported yet; use pharos-hitl CodexHitlClient",
        ))
    }

    fn take_native_questions(&self) -> Result<Vec<NativeQuestionRequest>, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut frames = self.adapter.lock().take_native_questions();
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| SessionError::new("sessions lock"))?;
        for frame in &mut frames {
            if sessions.contains_key(&frame.session_id) {
                continue;
            }
            let mut matches = sessions
                .iter()
                .filter(|(_, record)| record.adapter_session_id == frame.session_id);
            if let Some((public_id, _)) = matches.next()
                && matches.next().is_none()
            {
                frame.session_id = public_id.clone();
            }
        }
        Ok(frames)
    }

    fn take_withdrawn_native(&self) -> Result<Vec<String>, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut adapter = self.adapter.lock();
        Ok(adapter.take_withdrawn_native())
    }

    fn respond_native_question(
        &self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), SessionError> {
        let _client_activity = self.client_activity()?;
        let mut routed = request.clone();
        routed.session_id = self.resolve_adapter_session_id(&request.session_id);
        let mut adapter = self.adapter.lock();
        adapter
            .respond_native_question(&routed, reply)
            .map_err(|error| SessionError::Adapter(error.to_string()))
    }

    fn respond_native_question_delivery(
        &self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<pharos_agent_session::NativeReplyDelivery, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut routed = request.clone();
        routed.session_id = self.resolve_adapter_session_id(&request.session_id);
        let mut adapter = self.adapter.lock();
        adapter
            .respond_native_question_delivery(&routed, reply)
            .map_err(|error| SessionError::Adapter(error.to_string()))
    }

    fn take_progress_updates(&self) -> Result<Vec<(String, SessionProgress)>, SessionError> {
        let _client_activity = self.client_activity()?;
        let mut adapter = self.adapter.lock();
        Ok(adapter.take_progress_updates())
    }

    fn progress(&self, session_id: &str) -> Result<SessionProgress, SessionError> {
        let goals = self
            .goals
            .lock()
            .map_err(|_| SessionError::new("goals lock"))?;
        Ok(goals.progress(session_id)?)
    }

    fn set_progress(
        &self,
        session_id: &str,
        progress: &SessionProgress,
    ) -> Result<SessionProgress, SessionError> {
        let goals = self
            .goals
            .lock()
            .map_err(|_| SessionError::new("goals lock"))?;
        if let Some(goal) = &progress.goal {
            goals.set_goal(session_id, &goal.objective, &goal.status)?;
        } else {
            goals.clear_goal(session_id)?;
        }
        goals.replace_todos(session_id, &progress.todos)?;
        let stored = goals.progress(session_id)?;
        drop(goals);
        emit_progress(self.events.as_ref(), session_id, &stored);
        Ok(stored)
    }

    fn lifecycle_capabilities(&self) -> SessionLifecycleCapabilities {
        self.adapter.lock().lifecycle_capabilities()
    }

    fn archive_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        let _client_activity = self.client_activity()?;
        let fingerprint = Self::validate_lifecycle_request(
            session_id,
            SessionLifecycleAction::Archive,
            &request,
        )?;
        match self.lifecycle.check_idempotency(
            session_id,
            &request.idempotency_key,
            &fingerprint,
        )? {
            IdempotencyMatch::Replay(response) => return Ok(response),
            IdempotencyMatch::Conflict => {
                return Err(SessionError::IdempotencyConflict(format!(
                    "idempotencyKey `{}` reused with a different request body",
                    request.idempotency_key
                )));
            }
            IdempotencyMatch::NotFound => {}
        }

        let lifecycle_gate = self.send_gate(session_id);
        let _lifecycle_guard = lifecycle_gate.try_lock().map_err(|_| SessionError::SessionActive {
            session_id: session_id.to_owned(),
            message: "an active turn must finish before this lifecycle operation".into(),
            activity: Vec::new(),
        })?;
        let native_gate = self.native_gate(session_id)?;
        let _native_guard = native_gate.as_ref().map(|gate| gate.try_lock()).transpose()
            .map_err(|_| SessionError::SessionActive {
                session_id: session_id.to_owned(),
                message: "the native session has an active operation".into(),
                activity: Vec::new(),
            })?;
        let existing = self.lifecycle.get(session_id)?;
        if existing.as_ref().is_some_and(|r| r.deleted) {
            return Err(SessionError::new(format!(
                "session not found: {session_id}"
            )));
        }

        let (vendor_thread_id, already_archived, is_working) = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            let record = guard
                .get(session_id)
                .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
            (
                record.vendor_thread_id.clone(),
                record.summary.archived || existing.as_ref().is_some_and(|r| r.archived),
                record.summary.status == SessionActivityStatus::Working,
            )
        };

        let caps = self.lifecycle_capabilities();
        if !caps.archive.supported {
            return Err(SessionError::UnsupportedOperation {
                operation: "archive".into(),
                message: "the configured session adapter does not support archiving sessions"
                    .into(),
            });
        }

        if already_archived {
            let response = SessionLifecycleResponse {
                payload_version: LIFECYCLE_VERSION,
                session_id: session_id.to_owned(),
                action: SessionLifecycleAction::Archive,
                applied: false,
                archived: true,
                deleted: false,
                archived_session_ids: None,
                activity: None,
            };
            let existing_ts = existing.and_then(|r| r.archived_at);
            self.lifecycle.upsert_archived(
                session_id,
                &self.machine_id,
                &self.agent_type,
                true,
                existing_ts.as_deref(),
                Some(&request.idempotency_key),
                Some(&fingerprint),
                Some(&response),
            )?;
            return Ok(response);
        }

        if is_working && !request.stop_activity {
            return Err(SessionError::SessionActive {
                session_id: session_id.to_owned(), message: "active turn must finish first".into(), activity: Vec::new(),
            });
        }
        if is_working {
            return Err(SessionError::UnsupportedOperation {
                operation: "archive".into(),
                message: "active archive requires a durable correlated stop and terminal receipt".into(),
            });
        }

        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: false };
        {
            let mut adapter = self.adapter.lock();
            adapter
                .set_archived(&vendor_thread_id, true, false)
                .map_err(|err| Self::map_adapter_lifecycle_error("archive", session_id, err))?;
        }

        let archived_at = rfc3339_now();
        let response = SessionLifecycleResponse {
            payload_version: LIFECYCLE_VERSION,
            session_id: session_id.to_owned(),
            action: SessionLifecycleAction::Archive,
            applied: true,
            archived: true,
            deleted: false,
            archived_session_ids: Some(vec![session_id.to_owned()]),
            activity: None,
        };
        self.lifecycle.upsert_archived(
            session_id,
            &self.machine_id,
            &self.agent_type,
            true,
            Some(&archived_at),
            Some(&request.idempotency_key),
            Some(&fingerprint),
            Some(&response),
        )?;

        let updated_summary = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(record) = guard.get_mut(session_id) {
                record.summary.archived = true;
                record.summary.archived_at = Some(archived_at.clone());
                record.summary.updated_at = archived_at.clone();
                if request.stop_activity && record.summary.status == SessionActivityStatus::Working
                {
                    record.summary.status = SessionActivityStatus::Idle;
                }
                Some(record.summary.clone())
            } else {
                None
            }
        };

        emit_session_archived(self.events.as_ref(), session_id, &archived_at);
        if let Some(summary) = updated_summary {
            emit_session_updated(self.events.as_ref(), summary);
        }
        update_outcome.completed = true;
        Ok(response)
    }

    fn restore_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        let _client_activity = self.client_activity()?;
        let fingerprint = Self::validate_lifecycle_request(
            session_id,
            SessionLifecycleAction::Restore,
            &request,
        )?;
        match self.lifecycle.check_idempotency(
            session_id,
            &request.idempotency_key,
            &fingerprint,
        )? {
            IdempotencyMatch::Replay(response) => return Ok(response),
            IdempotencyMatch::Conflict => {
                return Err(SessionError::IdempotencyConflict(format!(
                    "idempotencyKey `{}` reused with a different request body",
                    request.idempotency_key
                )));
            }
            IdempotencyMatch::NotFound => {}
        }

        let existing = self.lifecycle.get(session_id)?;
        if existing.as_ref().is_some_and(|r| r.deleted) {
            return Err(SessionError::new(format!(
                "session not found: {session_id}"
            )));
        }

        let (vendor_thread_id, already_archived) = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            let record = guard
                .get(session_id)
                .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
            (
                record.vendor_thread_id.clone(),
                record.summary.archived || existing.as_ref().is_some_and(|r| r.archived),
            )
        };

        let caps = self.lifecycle_capabilities();
        if !caps.restore.supported {
            return Err(SessionError::UnsupportedOperation {
                operation: "restore".into(),
                message: "the configured session adapter does not support restoring sessions"
                    .into(),
            });
        }

        if !already_archived {
            let response = SessionLifecycleResponse {
                payload_version: LIFECYCLE_VERSION,
                session_id: session_id.to_owned(),
                action: SessionLifecycleAction::Restore,
                applied: false,
                archived: false,
                deleted: false,
                archived_session_ids: None,
                activity: None,
            };
            self.lifecycle.upsert_archived(
                session_id,
                &self.machine_id,
                &self.agent_type,
                false,
                None,
                Some(&request.idempotency_key),
                Some(&fingerprint),
                Some(&response),
            )?;
            return Ok(response);
        }

        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: false };
        {
            let mut adapter = self.adapter.lock();
            adapter
                .set_archived(&vendor_thread_id, false, false)
                .map_err(|err| Self::map_adapter_lifecycle_error("restore", session_id, err))?;
        }

        let response = SessionLifecycleResponse {
            payload_version: LIFECYCLE_VERSION,
            session_id: session_id.to_owned(),
            action: SessionLifecycleAction::Restore,
            applied: true,
            archived: false,
            deleted: false,
            archived_session_ids: None,
            activity: None,
        };
        self.lifecycle.upsert_archived(
            session_id,
            &self.machine_id,
            &self.agent_type,
            false,
            None,
            Some(&request.idempotency_key),
            Some(&fingerprint),
            Some(&response),
        )?;

        let updated_summary = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            if let Some(record) = guard.get_mut(session_id) {
                record.summary.archived = false;
                record.summary.archived_at = None;
                record.summary.updated_at = rfc3339_now();
                Some(record.summary.clone())
            } else {
                None
            }
        };

        emit_session_unarchived(self.events.as_ref(), session_id);
        if let Some(summary) = updated_summary {
            emit_session_updated(self.events.as_ref(), summary);
        }
        update_outcome.completed = true;
        Ok(response)
    }

    fn delete_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<SessionLifecycleResponse, SessionError> {
        let _client_activity = self.client_activity()?;
        let fingerprint =
            Self::validate_lifecycle_request(session_id, SessionLifecycleAction::Delete, &request)?;
        let lifecycle_gate = self.send_gate(session_id);
        let _lifecycle_guard = lifecycle_gate.try_lock().map_err(|_| SessionError::SessionActive {
            session_id: session_id.to_owned(),
            message: "an active turn must finish before this lifecycle operation".into(),
            activity: Vec::new(),
        })?;
        let native_gate = self.native_gate(session_id)?;
        let _native_guard = native_gate.as_ref().map(|gate| gate.try_lock()).transpose()
            .map_err(|_| SessionError::SessionActive {
                session_id: session_id.to_owned(),
                message: "the native session has an active operation".into(),
                activity: Vec::new(),
            })?;
        let caps = self.lifecycle_capabilities();
        if !caps.delete.supported {
            return Err(SessionError::UnsupportedOperation {
                operation: "delete".into(),
                message: "the configured session adapter does not support deleting sessions".into(),
            });
        }

        match self.lifecycle.check_idempotency(
            session_id,
            &request.idempotency_key,
            &fingerprint,
        )? {
            IdempotencyMatch::Replay(response) => return Ok(response),
            IdempotencyMatch::Conflict => {
                return Err(SessionError::IdempotencyConflict(format!(
                    "idempotencyKey `{}` reused with a different request body",
                    request.idempotency_key
                )));
            }
            IdempotencyMatch::NotFound => {}
        }

        if self.lifecycle.is_deleted(session_id)? {
            let response = SessionLifecycleResponse {
                payload_version: LIFECYCLE_VERSION,
                session_id: session_id.to_owned(),
                action: SessionLifecycleAction::Delete,
                applied: false,
                archived: false,
                deleted: true,
                archived_session_ids: None,
                activity: None,
            };
            self.lifecycle.mark_deleted(
                session_id,
                &self.machine_id,
                &self.agent_type,
                Some(&request.idempotency_key),
                Some(&fingerprint),
                Some(&response),
            )?;
            return Ok(response);
        }

        let (vendor_thread_id, is_working) = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            let record = guard
                .get(session_id)
                .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))?;
            (
                record.vendor_thread_id.clone(),
                record.summary.status == SessionActivityStatus::Working,
            )
        };

        if is_working && !request.stop_activity {
            return Err(SessionError::SessionActive {
                session_id: session_id.to_owned(), message: "active turn must finish first".into(), activity: Vec::new(),
            });
        }
        if is_working {
            return Err(SessionError::UnsupportedOperation {
                operation: "delete".into(),
                message: "active delete requires a durable correlated stop and terminal receipt".into(),
            });
        }

        let mut update_outcome = ClientUpdateOutcome { latch: &self.client_update_uncertain, completed: false };
        {
            let mut adapter = self.adapter.lock();
            let _ = adapter
                .delete_session(&vendor_thread_id, &vendor_thread_id)
                .map_err(|err| Self::map_adapter_lifecycle_error("delete", session_id, err))?;
        }

        let response = SessionLifecycleResponse {
            payload_version: LIFECYCLE_VERSION,
            session_id: session_id.to_owned(),
            action: SessionLifecycleAction::Delete,
            applied: true,
            archived: false,
            deleted: true,
            archived_session_ids: None,
            activity: None,
        };
        self.lifecycle.mark_deleted(
            session_id,
            &self.machine_id,
            &self.agent_type,
            Some(&request.idempotency_key),
            Some(&fingerprint),
            Some(&response),
        )?;

        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| SessionError::new("sessions lock"))?;
            guard.remove(session_id);
        }

        emit_session_deleted(self.events.as_ref(), session_id, caps.delete.permanent);
        update_outcome.completed = true;
        Ok(response)
    }
}

fn map_turn_status(status: AdapterTurnStatus) -> TurnStatus {
    match status {
        AdapterTurnStatus::InProgress => TurnStatus::InProgress,
        AdapterTurnStatus::Completed => TurnStatus::Completed,
        AdapterTurnStatus::Failed => TurnStatus::Failed,
        AdapterTurnStatus::Interrupted => TurnStatus::Cancelled,
        AdapterTurnStatus::Unknown => TurnStatus::Unknown,
    }
}

fn receipt_terminal_state(status: TurnStatus) -> &'static str {
    if matches!(
        status,
        TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Cancelled
    ) {
        "terminal"
    } else {
        "uncertain"
    }
}

/// Tiny fake adapter for unit tests (no live Codex).
#[cfg(test)]
pub mod testutil {
    use super::*;
    use pharos_agent_session::{
        AdapterError, InterruptOutcome, StartedSession, StartedTurn, TurnOutcome,
    };
    use pharos_api::{AdapterManifest, TurnPart};
    use pharos_protocol::AdapterKind;

    /// Test adapter whose `wait_turn` reports `timeouts_before_complete` timed-out
    /// slices first, so the `peek_turn` streaming path can be exercised.
    pub struct FakeAdapter {
        pub session_id: String,
        pub timeouts_before_complete: u32,
        /// Honest partial parts served by `peek_turn` while waiting.
        pub peek_parts: Vec<TurnPart>,
        /// Final parts reported with the completed turn.
        pub final_parts: Vec<TurnPart>,
        pub wait_calls: u32,
    }

    impl FakeAdapter {
        pub fn new(session_id: impl Into<String>) -> Self {
            Self {
                session_id: session_id.into(),
                timeouts_before_complete: 0,
                peek_parts: Vec::new(),
                final_parts: Vec::new(),
                wait_calls: 0,
            }
        }
    }

    impl SessionAdapter for FakeAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Codex
        }
        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: "pharos.fake".into(),
                kind: AdapterKind::Codex,
                capabilities: vec!["session.list".into()],
            }
        }
        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: self.session_id.clone(),
                vendor_thread_id: self.session_id.clone(),
            })
        }
        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            Ok(StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-fake-1".into(),
            })
        }
        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: Some("turn-fake-1".into()),
                turn_status: Some(AdapterTurnStatus::Interrupted),
            })
        }
        fn active_turn_id(&self, _session_id: &str) -> Option<String> {
            Some("turn-fake-1".into())
        }
        fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
            true
        }
        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            self.wait_calls += 1;
            if self.wait_calls <= self.timeouts_before_complete {
                return Err(AdapterError::new(format!(
                    "wait_turn timed out for {turn_id}"
                )));
            }
            Ok(TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "PHAROS_FAKE_OK".into(),
                vendor_error: None,
                parts: self.final_parts.clone(),
            })
        }
        fn peek_turn(&mut self, _session_id: &str) -> Option<TurnOutcome> {
            if self.wait_calls > 0 && self.wait_calls <= self.timeouts_before_complete {
                Some(TurnOutcome {
                    turn_id: "turn-fake-1".into(),
                    status: AdapterTurnStatus::InProgress,
                    raw_status: "inProgress".into(),
                    assistant_text: String::new(),
                    vendor_error: None,
                    parts: self.peek_parts.clone(),
                })
            } else {
                None
            }
        }
        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(vec![])
        }
        fn close(&mut self) {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn discovered_session_send_is_refused_without_adopting_it() {
        use super::*;
        let tmp = tempdir().unwrap();
        let service = AdapterSessionService::new(
            Box::new(FakeAdapter::new("s")),
            GoalsStore::open_path(&tmp.path().join("goals.db")).unwrap(),
            Arc::new(RecordingEventSink::default()),
            "host",
            "claude",
        );
        let error = service
            .send_message(
                "discovered:claude:local:efed2276-752b-4c84-af2e-9da0f2f0067b",
                SendSessionMessageRequest { text: "probe".into(), request_id: Some("r1".into()) },
            )
            .unwrap_err();
        assert!(matches!(error, SessionError::UnsupportedOperation { .. }), "unexpected: {error:?}");
        assert!(service.lifecycle.get("discovered:claude:local:efed2276-752b-4c84-af2e-9da0f2f0067b").unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn update_admission_holds_during_turn_and_rejects_before_receipt() {
        use std::sync::{mpsc, atomic::{AtomicUsize, Ordering}};
        struct Activity(Arc<Mutex<(usize, bool)>>);
        impl Drop for Activity { fn drop(&mut self) { self.0.lock().unwrap().0 -= 1; } }
        struct Blocking { inner: FakeAdapter, entered: mpsc::Sender<()>, release: mpsc::Receiver<()>, starts: Arc<AtomicUsize>, sends: Arc<AtomicUsize> }
        impl SessionAdapter for Blocking {
            fn kind(&self) -> pharos_protocol::AdapterKind { self.inner.kind() }
            fn manifest(&self) -> pharos_api::AdapterManifest { self.inner.manifest() }
            fn start_session(&mut self, r: StartSessionRequest) -> Result<pharos_agent_session::StartedSession, AdapterError> { self.starts.fetch_add(1,Ordering::SeqCst); self.inner.start_session(r) }
            fn send_prompt(&mut self,s:&str,p:&str,m:PromptMode)->Result<pharos_agent_session::StartedTurn,AdapterError> { self.sends.fetch_add(1,Ordering::SeqCst); self.inner.send_prompt(s,p,m) }
            fn wait_turn(&mut self,s:&str,t:&str,d:Duration)->Result<pharos_agent_session::TurnOutcome,AdapterError> { self.entered.send(()).unwrap(); self.release.recv().unwrap(); self.inner.wait_turn(s,t,d) }
            fn read_turns(&mut self,s:&str)->Result<Vec<pharos_agent_session::TurnOutcome>,AdapterError> { self.inner.read_turns(s) }
            fn interrupt(&mut self,s:&str)->Result<pharos_agent_session::InterruptOutcome,AdapterError> { self.inner.interrupt(s) }
            fn close(&mut self) {}
        }
        let tmp = tempdir().unwrap(); let (entered_tx, entered_rx)=mpsc::channel(); let (release_tx,release_rx)=mpsc::channel();
        let starts=Arc::new(AtomicUsize::new(0));let sends=Arc::new(AtomicUsize::new(0));
        let service=Arc::new(AdapterSessionService::new(Box::new(Blocking{inner:FakeAdapter::new("s"),entered:entered_tx,release:release_rx,starts:starts.clone(),sends:sends.clone()}),GoalsStore::open_path(&tmp.path().join("goals.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","codex"));
        assert!(service.client_update_blockers().is_err());
        let state=Arc::new(Mutex::new((0usize,false)));let shared=state.clone();
        *service.test_client_activity.lock().unwrap()=Some(Box::new(move || { let mut s=shared.lock().unwrap(); if s.1{return Err(())};s.0+=1;Ok(Box::new(Activity(shared.clone()))) }));
        service.enable_client_update_admission();
        service.start_session("/work",None).unwrap();
        let worker=service.clone();let join=std::thread::spawn(move || worker.send_message("s",SendSessionMessageRequest{text:"hi".into(),request_id:Some("one".into())}));
        entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        { let s=state.lock().unwrap(); assert_eq!(s.0,1); assert!(!s.1); } // exclusive cannot be acquired while shared is held
        release_tx.send(()).unwrap();join.join().unwrap().unwrap();
        { let mut s=state.lock().unwrap(); assert_eq!(s.0,0);s.1=true; }
        assert!(service.start_session("/work",None).is_err());
        assert!(service.send_message("s",SendSessionMessageRequest{text:"no".into(),request_id:Some("blocked".into())}).is_err());
        assert!(service.request_receipt("s","blocked").unwrap().is_none());
        assert_eq!(starts.load(Ordering::SeqCst),1);assert_eq!(sends.load(Ordering::SeqCst),1);
        state.lock().unwrap().1=false;service.start_session("/work",None).unwrap();
        assert_eq!(starts.load(Ordering::SeqCst),2);
    }
    #[cfg(unix)]
    #[test]
    fn failed_provider_start_latches_maintenance_blocker() {
        struct FailStart(FakeAdapter);
        impl SessionAdapter for FailStart {
            fn kind(&self)->pharos_protocol::AdapterKind { self.0.kind() }
            fn manifest(&self)->pharos_api::AdapterManifest { self.0.manifest() }
            fn start_session(&mut self,_:StartSessionRequest)->Result<pharos_agent_session::StartedSession,AdapterError> { Err(AdapterError::new("connection lost")) }
            fn send_prompt(&mut self,s:&str,p:&str,m:PromptMode)->Result<pharos_agent_session::StartedTurn,AdapterError> { self.0.send_prompt(s,p,m) }
            fn wait_turn(&mut self,s:&str,t:&str,d:Duration)->Result<pharos_agent_session::TurnOutcome,AdapterError> { self.0.wait_turn(s,t,d) }
            fn read_turns(&mut self,s:&str)->Result<Vec<pharos_agent_session::TurnOutcome>,AdapterError> { self.0.read_turns(s) }
            fn interrupt(&mut self,s:&str)->Result<pharos_agent_session::InterruptOutcome,AdapterError> { self.0.interrupt(s) }
            fn close(&mut self) {}
        }
        let tmp=tempdir().unwrap();let service=AdapterSessionService::new(Box::new(FailStart(FakeAdapter::new("s"))),GoalsStore::open_path(&tmp.path().join("goals.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","codex");
        *service.test_client_activity.lock().unwrap()=Some(Box::new(|| Ok(Box::new(()))));service.enable_client_update_admission();
        assert_eq!(service.client_update_blockers().unwrap(),0);
        assert!(service.start_session("/work",None).is_err());
        assert!(service.client_update_blockers().unwrap()>0);
    }
    #[test]
    fn request_receipt_nonterminal_provider_result_stays_uncertain() {
        for status in [
            TurnStatus::InProgress,
            TurnStatus::NeedsHuman,
            TurnStatus::Unknown,
        ] {
            assert_eq!(receipt_terminal_state(status), "uncertain");
        }
        for status in [
            TurnStatus::Completed,
            TurnStatus::Failed,
            TurnStatus::Cancelled,
        ] {
            assert_eq!(receipt_terminal_state(status), "terminal");
        }
    }
    #[test]
    fn broken_provider_observation_is_not_a_retryable_turn_slice() {
        let error = AdapterError::new("Codex app-server read timed out")
            .with_code("providerObservationFailed");
        assert!(!adapter_wait_timed_out(&error));
        assert!(adapter_wait_timed_out(&AdapterError::new(
            "timed out waiting for turn t1"
        )));
    }

    #[test]
    fn unknown_adapter_outcome_is_not_reported_as_failure() {
        assert_eq!(
            super::map_turn_status(pharos_agent_session::TurnStatus::Unknown),
            pharos_api::TurnStatus::Unknown
        );
    }
    use super::*;
    use crate::events::RecordingEventSink;
    use pharos_api::{SessionGoal, SessionTodo, TodoStatus};
    use std::sync::Arc;
    use tempfile::tempdir;
    use testutil::FakeAdapter;

    #[test]
    fn correlated_interrupt_cannot_target_another_request_or_turn() {
        let dir = tempdir().unwrap();
        let goals = GoalsStore::open_path(&dir.path().join("goals.db")).unwrap();
        let service = AdapterSessionService::new(
            Box::new(FakeAdapter::new("s")),
            goals,
            Arc::new(RecordingEventSink::default()),
            "host",
            "dsh",
        );
        use crate::lifecycle_store::InterruptState;
        service.start_session("/tmp",None).unwrap();
        service.lifecycle.admit_session_request("s","request-1","f").unwrap();
        service.lifecycle.admit_session_request("s","request-2","g").unwrap();
        service.active_requests.lock().unwrap().insert("s".into(),("request-1".into(),None));
        assert_eq!(service.durable_interrupt("s","request-1","op").unwrap().state, InterruptState::Pending);
        service.active_requests.lock().unwrap().insert("s".into(),("request-1".into(),Some("turn-fake-1".into())));
        assert!(service.durable_interrupt("s","request-2","wrong").is_err());
        let receipt=service.durable_interrupt("s","request-1","op").unwrap();
        assert_eq!(receipt.state,InterruptState::Dispatched);
        assert_eq!(receipt.turn_id.as_deref(),Some("turn-fake-1"));
        assert_eq!(service.durable_interrupt("s","request-1","op").unwrap(),receipt);
        assert!(service.durable_interrupt("s","request-1","different").is_err());

    }

    #[test]
    fn unsupported_correlated_interrupt_never_calls_provider() {
        use pharos_agent_session::{InterruptOutcome, StartedSession, StartedTurn, TurnOutcome};
        use pharos_api::AdapterManifest;
        use pharos_protocol::AdapterKind;
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct UnsafeCancel(Arc<AtomicUsize>);
        impl SessionAdapter for UnsafeCancel {
            fn kind(&self) -> AdapterKind { AdapterKind::Dsh }
            fn manifest(&self) -> AdapterManifest { FakeAdapter::new("s").manifest() }
            fn start_session(&mut self, r: StartSessionRequest) -> Result<StartedSession, AdapterError> { FakeAdapter::new("s").start_session(r) }
            fn send_prompt(&mut self, s: &str, p: &str, m: PromptMode) -> Result<StartedTurn, AdapterError> { FakeAdapter::new("s").send_prompt(s,p,m) }
            fn interrupt(&mut self, s: &str) -> Result<InterruptOutcome, AdapterError> { self.0.fetch_add(1, Ordering::SeqCst); FakeAdapter::new("s").interrupt(s) }
            fn wait_turn(&mut self, s: &str, t: &str, d: Duration) -> Result<TurnOutcome, AdapterError> { FakeAdapter::new("s").wait_turn(s,t,d) }
            fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> { Ok(Vec::new()) }
            fn close(&mut self) {}
        }
        let dir = tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let service = AdapterSessionService::new(Box::new(UnsafeCancel(calls.clone())), GoalsStore::open_path(&dir.path().join("goals.db")).unwrap(), Arc::new(RecordingEventSink::default()), "host", "dsh");
        service.start_session("/tmp", None).unwrap();
        service.lifecycle.admit_session_request("s", "r", "f").unwrap();
        service.active_requests.lock().unwrap().insert("s".into(), ("r".into(), Some("t".into())));
        let err = service.durable_interrupt("s", "r", "op").unwrap_err();
        assert!(matches!(err, SessionError::UnsupportedOperation { operation, message } if operation == "interrupt" && message.contains("no cancellation was sent")));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn durable_interrupt_concurrent_same_key_calls_provider_once() {
        use std::sync::{atomic::{AtomicUsize, Ordering}, Barrier};
        use pharos_agent_session::{InterruptOutcome, StartedSession, StartedTurn, TurnOutcome};
        use pharos_api::AdapterManifest;
        use pharos_protocol::AdapterKind;
        struct Counted { calls: Arc<AtomicUsize>, mismatch: bool, gate: Option<(std::sync::mpsc::Sender<()>,std::sync::mpsc::Receiver<()>)> }
        impl SessionAdapter for Counted {
            fn kind(&self)->AdapterKind { AdapterKind::Codex }
            fn manifest(&self)->AdapterManifest { FakeAdapter::new("s").manifest() }
            fn start_session(&mut self,r:StartSessionRequest)->Result<StartedSession,AdapterError> { FakeAdapter::new("s").start_session(r) }
            fn send_prompt(&mut self,s:&str,p:&str,m:PromptMode)->Result<StartedTurn,AdapterError> { FakeAdapter::new("s").send_prompt(s,p,m) }
            fn supports_correlated_interrupt(&self,_:&str)->bool {true}
            fn active_turn_id(&self,_:&str)->Option<String> {Some("t".into())}
            fn interrupt(&mut self,s:&str)->Result<InterruptOutcome,AdapterError> {self.calls.fetch_add(1,Ordering::SeqCst);if let Some((sent,release))=self.gate.take() {let _=sent.send(());release.recv_timeout(Duration::from_secs(3)).map_err(|_|AdapterError::new("fixture timeout"))?;} Ok(InterruptOutcome {session_id:s.into(),turn_id:Some(if self.mismatch {"wrong"} else {"t"}.into()),turn_status:None})}
            fn wait_turn(&mut self,s:&str,t:&str,d:Duration)->Result<TurnOutcome,AdapterError> {FakeAdapter::new("s").wait_turn(s,t,d)}
            fn read_turns(&mut self,_:&str)->Result<Vec<TurnOutcome>,AdapterError> {Ok(Vec::new())}
            fn close(&mut self) {}
        }
        let dir=tempdir().unwrap();let calls=Arc::new(AtomicUsize::new(0));
        let service=Arc::new(AdapterSessionService::new(Box::new(Counted {calls:calls.clone(),mismatch:false,gate:None}),GoalsStore::open_path(&dir.path().join("goals.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","test"));
        service.start_session("/tmp",None).unwrap();
        service.lifecycle.admit_session_request("s","r","f").unwrap();
        service.active_requests.lock().unwrap().insert("s".into(),("r".into(),Some("t".into())));
        let gate=Arc::new(Barrier::new(3));
        let jobs:Vec<_>=(0..2).map(|_| {let service=service.clone();let gate=gate.clone();std::thread::spawn(move || {gate.wait();service.durable_interrupt("s","r","op")})}).collect();
        gate.wait();let results:Vec<_>=jobs.into_iter().map(|j|j.join().unwrap().unwrap()).collect();
        assert_eq!(calls.load(Ordering::SeqCst),1);
        assert!(results.iter().all(|r| matches!(r.state,crate::lifecycle_store::InterruptState::Dispatched | crate::lifecycle_store::InterruptState::Unknown)));
        assert!(results.iter().any(|r| r.state==crate::lifecycle_store::InterruptState::Dispatched));
        assert_eq!(service.durable_interrupt_receipt("s","op").unwrap().unwrap().state,crate::lifecycle_store::InterruptState::Dispatched);
        assert!(service.durable_interrupt("s","r","different").is_err());
        assert_eq!(calls.load(Ordering::SeqCst),1);
        let turn=CanonicalTurn {turn_id:"t".into(),session_id:"s".into(),turn_number:1,status:TurnStatus::Completed,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![]};
        service.lifecycle.update_session_request("s","r","terminal",Some(&turn)).unwrap();
        assert_eq!(service.durable_interrupt("s","r","op").unwrap().state,crate::lifecycle_store::InterruptState::Terminal(crate::lifecycle_store::InterruptTerminal::Completed));
        assert_eq!(calls.load(Ordering::SeqCst),1);
        assert!(matches!(service.durable_interrupt("s","r","bad\nid"),Err(SessionError::InvalidRequest(_))));
        let db_path=dir.path().join("receipt.sqlite");
        let ledger=Arc::new(LifecycleStore::open_path(&db_path).unwrap());
        let mismatched=Arc::new(AdapterSessionService::new(Box::new(Counted {calls:calls.clone(),mismatch:true,gate:None}),GoalsStore::open_path(&dir.path().join("goals2.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","test").with_lifecycle_store(ledger));
        mismatched.start_session("/tmp",None).unwrap();
        mismatched.lifecycle.admit_session_request("s","r","f").unwrap();
        mismatched.active_requests.lock().unwrap().insert("s".into(),("r".into(),Some("t".into())));
        let before=calls.load(Ordering::SeqCst);
        assert_eq!(mismatched.durable_interrupt("s","r","op").unwrap().state,crate::lifecycle_store::InterruptState::Unknown);
        assert_eq!(mismatched.durable_interrupt("s","r","op").unwrap().state,crate::lifecycle_store::InterruptState::Unknown);
        assert_eq!(calls.load(Ordering::SeqCst),before+1);
        mismatched.lifecycle.admit_session_request("s","next","g").unwrap();
        mismatched.active_requests.lock().unwrap().insert("s".into(),("next".into(),Some("t".into())));
        assert!(mismatched.durable_interrupt("s","r","old-new-key").is_err());
        assert_eq!(calls.load(Ordering::SeqCst),before+1);
        drop(mismatched);
        let reopened_ledger=Arc::new(LifecycleStore::open_path(&db_path).unwrap());
        let reopened=AdapterSessionService::new(Box::new(Counted {calls:calls.clone(),mismatch:false,gate:None}),GoalsStore::open_path(&dir.path().join("goals3.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","test").with_lifecycle_store(reopened_ledger);
        assert_eq!(reopened.durable_interrupt("s","r","op").unwrap().state,crate::lifecycle_store::InterruptState::Unknown);
        assert_eq!(calls.load(Ordering::SeqCst),before+1);
        let (started_tx,started_rx)=std::sync::mpsc::channel(); let (release_tx,release_rx)=std::sync::mpsc::channel();
        let blocked=Arc::new(AdapterSessionService::new(Box::new(Counted {calls:calls.clone(),mismatch:false,gate:Some((started_tx,release_rx))}),GoalsStore::open_path(&dir.path().join("goals4.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","test"));
        blocked.start_session("/tmp",None).unwrap();
        blocked.lifecycle.admit_session_request("s","r","f").unwrap(); blocked.active_requests.lock().unwrap().insert("s".into(),("r".into(),Some("t".into())));
        let worker=blocked.clone();let thread=std::thread::spawn(move || worker.durable_interrupt("s","r","barrier"));
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(blocked.durable_interrupt("s","r","barrier").unwrap().state,crate::lifecycle_store::InterruptState::Unknown);
        release_tx.send(()).unwrap();
        assert_eq!(thread.join().unwrap().unwrap().state,crate::lifecycle_store::InterruptState::Dispatched);
    }

    #[test]
    fn losing_stop_key_is_conflict_after_winner_unknown_dispatched_and_terminal() {
        let dir=tempdir().unwrap();
        let service=AdapterSessionService::new(Box::new(FakeAdapter::new("s")),GoalsStore::open_path(&dir.path().join("goals.db")).unwrap(),Arc::new(RecordingEventSink::default()),"host","test");
        service.lifecycle.admit_session_request("s","r","f").unwrap();
        service.lifecycle.admit_interrupt("winner","s","r").unwrap();
        service.lifecycle.admit_interrupt("loser","s","r").unwrap();
        let permit=service.lifecycle.claim_interrupt("winner","s","r","t").unwrap();
        assert!(matches!(service.durable_interrupt_receipt("s","loser"),Err(SessionError::IdempotencyConflict(_))));
        assert!(matches!(service.durable_interrupt("s","r","loser"),Err(SessionError::IdempotencyConflict(_))));
        permit.dispatched().unwrap();
        assert!(matches!(service.durable_interrupt_receipt("s","loser"),Err(SessionError::IdempotencyConflict(_))));
        let turn=CanonicalTurn {turn_id:"t".into(),session_id:"s".into(),turn_number:1,status:TurnStatus::Completed,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![]};
        service.lifecycle.update_session_request("s","r","terminal",Some(&turn)).unwrap();
        service.lifecycle.reconcile_interrupt_terminal("winner").unwrap();
        assert!(matches!(service.durable_interrupt_receipt("s","loser"),Err(SessionError::IdempotencyConflict(_))));
        assert!(matches!(service.durable_interrupt("s","r","loser"),Err(SessionError::IdempotencyConflict(_))));
    }

    #[test]
    fn uncorrelated_provider_is_rejected_before_cancel_dispatch() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use pharos_agent_session::{InterruptOutcome, StartedSession, StartedTurn, TurnOutcome};
        use pharos_api::AdapterManifest;
        use pharos_protocol::AdapterKind;
        struct SessionScopedCancel { calls: Arc<AtomicUsize> }
        impl SessionAdapter for SessionScopedCancel {
            fn kind(&self) -> AdapterKind { AdapterKind::Codex }
            fn manifest(&self) -> AdapterManifest { FakeAdapter::new("s").manifest() }
            fn start_session(&mut self, r: StartSessionRequest) -> Result<StartedSession, AdapterError> { FakeAdapter::new("s").start_session(r) }
            fn send_prompt(&mut self, s: &str, p: &str, m: PromptMode) -> Result<StartedTurn, AdapterError> { FakeAdapter::new("s").send_prompt(s,p,m) }
            fn active_turn_id(&self, _: &str) -> Option<String> { Some("old-turn".into()) }
            fn interrupt(&mut self, s: &str) -> Result<InterruptOutcome, AdapterError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(InterruptOutcome { session_id:s.into(), turn_id:Some("new-turn".into()), turn_status:None })
            }
            fn wait_turn(&mut self, s: &str, t: &str, d: Duration) -> Result<TurnOutcome, AdapterError> { FakeAdapter::new("s").wait_turn(s,t,d) }
            fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> { Ok(Vec::new()) }
            fn close(&mut self) {}
        }
        let dir = tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let service = AdapterSessionService::new(Box::new(SessionScopedCancel { calls:calls.clone() }), GoalsStore::open_path(&dir.path().join("goals.db")).unwrap(), Arc::new(RecordingEventSink::default()), "host", "dsh");
        service.start_session("/tmp",None).unwrap();
        service.lifecycle.admit_session_request("s","r","f").unwrap();
        service.active_requests.lock().unwrap().insert("s".into(), ("r".into(),Some("old-turn".into())));
        assert!(matches!(service.durable_interrupt("s","r","op"), Err(SessionError::UnsupportedOperation { .. })));
        assert_eq!(calls.load(Ordering::SeqCst),0);
    }

    #[test]
    fn reopened_request_without_live_owner_is_uncertain_and_never_readmitted() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite");
        let store = LifecycleStore::open_node_path(&path).unwrap();
        let fingerprint = pharos_agent_session::request_fingerprint("prompt");
        assert!(store.admit_session_request("s", "r", &fingerprint).unwrap());
        store
            .update_session_request("s", "r", "running", None)
            .unwrap();
        drop(store);
        let reopened = Arc::new(LifecycleStore::open_node_path(&path).unwrap());
        let goals = GoalsStore::open_path(&dir.path().join("goals.db")).unwrap();
        let service = AdapterSessionService::new(
            Box::new(FakeAdapter::new("s")),
            goals,
            Arc::new(RecordingEventSink::default()),
            "host",
            "dsh",
        )
        .with_lifecycle_store(reopened.clone());
        assert_eq!(
            service.request_receipt("s", "r").unwrap().unwrap().0,
            "uncertain"
        );
        assert!(
            !reopened
                .admit_session_request("s", "r", &fingerprint)
                .unwrap()
        );
        assert!(
            reopened
                .admit_session_request(
                    "s",
                    "r",
                    &pharos_agent_session::request_fingerprint("different")
                )
                .is_err()
        );
    }

    #[test]
    fn request_receipt_does_not_unlock_or_resend_when_adapter_returns_in_progress() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct NonterminalAdapter {
            inner: FakeAdapter,
            sends: Arc<AtomicUsize>,
        }
        impl SessionAdapter for NonterminalAdapter {
            fn kind(&self) -> pharos_protocol::AdapterKind {
                self.inner.kind()
            }
            fn manifest(&self) -> pharos_api::AdapterManifest {
                self.inner.manifest()
            }
            fn start_session(
                &mut self,
                req: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                self.inner.start_session(req)
            }
            fn send_prompt(
                &mut self,
                sid: &str,
                text: &str,
                mode: PromptMode,
            ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.sends.fetch_add(1, Ordering::SeqCst);
                self.inner.send_prompt(sid, text, mode)
            }
            fn interrupt(
                &mut self,
                sid: &str,
            ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
                self.inner.interrupt(sid)
            }
            fn wait_turn(
                &mut self,
                sid: &str,
                turn: &str,
                timeout: Duration,
            ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
                let mut result = self.inner.wait_turn(sid, turn, timeout)?;
                result.status = AdapterTurnStatus::InProgress;
                result.raw_status = "in_progress".into();
                Ok(result)
            }
            fn read_turns(
                &mut self,
                sid: &str,
            ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
                self.inner.read_turns(sid)
            }
            fn close(&mut self) {}
        }
        let dir = tempdir().unwrap();
        let goals = GoalsStore::open_path(&dir.path().join("goals.db")).unwrap();
        let sends = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(RecordingEventSink::default());
        let service = AdapterSessionService::new(
            Box::new(NonterminalAdapter {
                inner: FakeAdapter::new("s"),
                sends: sends.clone(),
            }),
            goals,
            events.clone(),
            "host",
            "dsh",
        );
        let request = SendSessionMessageRequest {
            text: "hello".into(),
            request_id: Some("r".into()),
        };
        let result = service.send_message("s", request.clone()).unwrap();
        assert_eq!(result.status, TurnStatus::InProgress);
        assert_eq!(result.completed_at, None);
        let (state, turn) = service.request_receipt("s", "r").unwrap().unwrap();
        assert_eq!(state, "uncertain");
        assert_eq!(turn.unwrap().status, TurnStatus::InProgress);
        assert!(
            !events
                .events()
                .iter()
                .any(|event| matches!(event, ClientEvent::TurnCompleted { .. }))
        );
        assert!(service.send_message("s", request).is_err());
        assert_eq!(sends.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_waiting_turns_do_not_starve_human_question_polling() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        struct AskingAdapter {
            inner: FakeAdapter,
            finished: Arc<AtomicBool>,
            started: mpsc::Sender<()>,
        }
        impl SessionAdapter for AskingAdapter {
            fn kind(&self) -> pharos_protocol::AdapterKind {
                self.inner.kind()
            }
            fn manifest(&self) -> pharos_api::AdapterManifest {
                self.inner.manifest()
            }
            fn start_session(
                &mut self,
                req: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                self.inner.start_session(req)
            }
            fn send_prompt(
                &mut self,
                sid: &str,
                text: &str,
                mode: PromptMode,
            ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.inner.send_prompt(sid, text, mode)
            }
            fn interrupt(
                &mut self,
                sid: &str,
            ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
                self.inner.interrupt(sid)
            }
            fn wait_turn(
                &mut self,
                sid: &str,
                turn: &str,
                timeout: Duration,
            ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
                if self.finished.load(Ordering::Acquire) {
                    return self.inner.wait_turn(sid, turn, timeout);
                }
                let _ = self.started.send(());
                std::thread::sleep(timeout);
                Err(AdapterError::new("timed out waiting for a human answer"))
            }
            fn read_turns(
                &mut self,
                sid: &str,
            ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
                self.inner.read_turns(sid)
            }
            fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
                self.finished.store(true, Ordering::Release);
                vec![NativeQuestionRequest {
                    session_id: "s1".into(),
                    native_id: serde_json::json!("human-question"),
                    method: "elicitation/create".into(),
                    payload: serde_json::json!({}),
                }]
            }
            fn close(&mut self) {
                self.inner.close()
            }
        }
        let root = tempdir().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let (started, ready) = mpsc::channel();
        let service = Arc::new(AdapterSessionService::new(
            Box::new(AskingAdapter {
                inner: FakeAdapter::new("s1"),
                finished: finished.clone(),
                started,
            }),
            pharos_goals::open_goals_db(root.path()).unwrap(),
            Arc::new(RecordingEventSink::new()),
            "test-host",
            "claude",
        ));
        let workers: Vec<_> = ["s1", "s2"]
            .into_iter()
            .map(|sid| {
                let service = service.clone();
                std::thread::spawn(move || service.wait_turn_yielding(sid, sid, "turn", "hello"))
            })
            .collect();
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let (sent, received) = mpsc::channel();
        let polling_service = service.clone();
        let poller = std::thread::spawn(move || {
            sent.send(polling_service.take_native_questions()).unwrap();
        });
        let polled = received.recv_timeout(Duration::from_secs(2));
        finished.store(true, Ordering::Release);
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
        poller.join().unwrap();
        assert_eq!(
            polled
                .expect("active turns starved the question poller")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn consumes_dyn_session_adapter_and_emits_progress_events() {
        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let sink = Arc::new(RecordingEventSink::new());
        let service = AdapterSessionService::new(
            Box::new(FakeAdapter::new("fake-sess-1")),
            goals,
            sink.clone(),
            "mac-air",
            "codex",
        );

        let summary = service
            .start_session("/tmp/pharos-fake-ws", Some("yolo"))
            .unwrap();
        assert_eq!(summary.session_id, "fake-sess-1");

        let turn = service
            .send_message(
                "fake-sess-1",
                SendSessionMessageRequest {
                    text: "hello".into(),
                    request_id: None,
                },
            )
            .unwrap();
        assert_eq!(turn.status, TurnStatus::Completed);
        assert_eq!(turn.assistant_text, vec!["PHAROS_FAKE_OK".to_string()]);
        // The human prompt is always the first part, even for adapters that
        // report no parts of their own.
        assert_eq!(
            turn.parts,
            vec![TurnPart::UserText {
                text: "hello".into()
            }]
        );

        let progress = service
            .set_progress(
                "fake-sess-1",
                &SessionProgress {
                    goal: Some(SessionGoal {
                        objective: "test".into(),
                        status: "active".into(),
                    }),
                    todos: vec![SessionTodo {
                        text: "one".into(),
                        status: TodoStatus::Pending,
                        priority: None,
                    }],
                },
            )
            .unwrap();
        assert_eq!(progress.todos.len(), 1);

        let events = sink.json_values();
        assert!(
            events.iter().any(|v| v["eventType"] == "sessionUpdated"),
            "expected sessionUpdated: {events:?}"
        );
        assert!(
            events.iter().any(|v| v["eventType"] == "turnCompleted"),
            "expected turnCompleted: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|v| v["eventType"] == "sessionGoalUpdated"),
            "expected sessionGoalUpdated: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|v| v["eventType"] == "sessionTodosUpdated"),
            "expected sessionTodosUpdated: {events:?}"
        );
    }

    #[test]
    fn peek_turn_streams_turn_updated_and_final_parts_replace_the_preview() {
        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let sink = Arc::new(RecordingEventSink::new());
        let adapter = FakeAdapter {
            timeouts_before_complete: 1,
            peek_parts: vec![
                TurnPart::Step { step: 1 },
                TurnPart::Text {
                    text: "partial answer".into(),
                },
            ],
            final_parts: vec![
                TurnPart::Step { step: 1 },
                TurnPart::Text {
                    text: "final answer".into(),
                },
            ],
            ..FakeAdapter::new("fake-sess-stream")
        };
        let service =
            AdapterSessionService::new(Box::new(adapter), goals, sink.clone(), "mac-air", "codex");
        service
            .start_session("/tmp/pharos-fake-ws", Some("yolo"))
            .unwrap();

        let turn = service
            .send_message(
                "fake-sess-stream",
                SendSessionMessageRequest {
                    text: "stream this".into(),
                    request_id: None,
                },
            )
            .unwrap();

        // Final turn: prompt first, then the provider's final transcript parts.
        assert_eq!(
            turn.parts,
            vec![
                TurnPart::UserText {
                    text: "stream this".into()
                },
                TurnPart::Step { step: 1 },
                TurnPart::Text {
                    text: "final answer".into()
                },
            ]
        );
        assert_eq!(turn.assistant_text, vec!["PHAROS_FAKE_OK".to_string()]);

        let events = sink.events();
        let activity: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::SessionUpdated { session }
                    if session.session_id == "fake-sess-stream" =>
                {
                    Some(session.status)
                }
                _ => None,
            })
            .collect();
        assert!(
            activity
                .windows(2)
                .any(|pair| pair == [SessionActivityStatus::Working, SessionActivityStatus::Idle]),
            "a running turn must publish Working before returning to Idle: {activity:?}"
        );
        // TurnStarted already carries the prompt (no empty user bubble).
        let started = events
            .iter()
            .find_map(|event| match event {
                ClientEvent::TurnStarted { turn } => Some(turn.clone()),
                _ => None,
            })
            .expect("turnStarted");
        assert_eq!(
            started.parts,
            vec![TurnPart::UserText {
                text: "stream this".into()
            }]
        );

        // The in-progress preview was streamed with the prompt first and the
        // honest partial parts; it never claims a terminal status.
        let updates: Vec<CanonicalTurn> = events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::TurnUpdated { turn } => Some(turn.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(updates.len(), 1, "expected exactly one changed preview");
        assert_eq!(updates[0].status, TurnStatus::InProgress);
        assert_eq!(
            updates[0].parts,
            vec![
                TurnPart::UserText {
                    text: "stream this".into()
                },
                TurnPart::Step { step: 1 },
                TurnPart::Text {
                    text: "partial answer".into()
                },
            ]
        );

        // Completion carries the final, replaced part list.
        let completed = events
            .iter()
            .find_map(|event| match event {
                ClientEvent::TurnCompleted { turn } => Some(turn.clone()),
                _ => None,
            })
            .expect("turnCompleted");
        assert_eq!(completed.parts, turn.parts);
    }

    #[test]
    fn compose_turn_parts_inserts_the_prompt_once() {
        // Adapters without a journal user message get the prompt prepended.
        assert_eq!(
            compose_turn_parts("hi", &[TurnPart::Step { step: 1 }]),
            vec![
                TurnPart::UserText { text: "hi".into() },
                TurnPart::Step { step: 1 },
            ]
        );
        assert_eq!(
            compose_turn_parts("hi", &[]),
            vec![TurnPart::UserText { text: "hi".into() }]
        );
        // A provider transcript that already starts with the same prompt is
        // not duplicated (dsh journals the real user/message).
        assert_eq!(
            compose_turn_parts(
                "hi",
                &[
                    TurnPart::UserText { text: "hi".into() },
                    TurnPart::Step { step: 1 },
                ],
            ),
            vec![
                TurnPart::UserText { text: "hi".into() },
                TurnPart::Step { step: 1 },
            ]
        );
    }

    struct FakeLifecycleAdapter {
        caps: SessionLifecycleCapabilities,
        active: bool,
        archived: bool,
        deleted: bool,
    }

    impl FakeLifecycleAdapter {
        fn new(caps: SessionLifecycleCapabilities) -> Self {
            Self {
                caps,
                active: false,
                archived: false,
                deleted: false,
            }
        }
    }

    impl SessionAdapter for FakeLifecycleAdapter {
        fn kind(&self) -> pharos_protocol::AdapterKind {
            pharos_protocol::AdapterKind::Codex
        }

        fn manifest(&self) -> pharos_api::AdapterManifest {
            pharos_api::AdapterManifest {
                id: "pharos.fake.lifecycle".into(),
                kind: pharos_protocol::AdapterKind::Codex,
                capabilities: vec!["session.lifecycle".into()],
            }
        }

        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
            Ok(pharos_agent_session::StartedSession {
                session_id: "sess-life-1".into(),
                vendor_thread_id: "vendor-life-1".into(),
            })
        }

        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
            Ok(pharos_agent_session::StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-1".into(),
            })
        }

        fn interrupt(
            &mut self,
            session_id: &str,
        ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
            self.active = false;
            Ok(pharos_agent_session::InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: Some("turn-1".into()),
                turn_status: Some(AdapterTurnStatus::Interrupted),
            })
        }

        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
            Ok(pharos_agent_session::TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "ok".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }

        fn read_turns(
            &mut self,
            _session_id: &str,
        ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }

        fn lifecycle_capabilities(&self) -> SessionLifecycleCapabilities {
            self.caps
        }

        fn set_archived(
            &mut self,
            _session_id: &str,
            archived: bool,
            stop_activity: bool,
        ) -> Result<(), AdapterError> {
            if archived && self.active && !stop_activity {
                return Err(AdapterError::new("session has active turn")
                    .with_code("sessionActive")
                    .with_activity(vec![SessionActivityItem {
                        kind: "turn".into(),
                        id: Some("turn-1".into()),
                        label: "Running turn".into(),
                    }]));
            }
            if stop_activity {
                self.active = false;
            }
            self.archived = archived;
            Ok(())
        }

        fn delete_session(
            &mut self,
            session_id: &str,
            confirm_session_id: &str,
        ) -> Result<bool, AdapterError> {
            if confirm_session_id != session_id {
                return Err(AdapterError::new("confirmation mismatch").with_code("invalidRequest"));
            }
            if self.active {
                return Err(AdapterError::new("session has active turn")
                    .with_code("sessionActive")
                    .with_activity(vec![SessionActivityItem {
                        kind: "turn".into(),
                        id: Some("turn-1".into()),
                        label: "Running turn".into(),
                    }]));
            }
            self.active = false;
            self.deleted = true;
            Ok(true)
        }

        fn close(&mut self) {}
    }

    #[test]
    fn lifecycle_archive_restore_delete_idempotency_and_tombstones() {
        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let sink = Arc::new(RecordingEventSink::new());
        let caps = pharos_protocol::session_lifecycle::lifecycle_capabilities_for(
            pharos_protocol::AdapterKind::Codex,
        );
        let service = AdapterSessionService::new(
            Box::new(FakeLifecycleAdapter::new(caps)),
            goals,
            sink.clone(),
            "mac-studio",
            "codex",
        )
        .with_lifecycle_store(lifecycle);

        let started = service.start_session("/tmp/ws", None).unwrap();
        assert!(!started.archived);
        assert_eq!(started.archived_at, None);

        // Mark active work in adapter to verify 409 sessionActive before stopActivity=true.
        {
            let mut guard = service.sessions.lock().unwrap();
            guard.get_mut(&started.session_id).unwrap().summary.status =
                SessionActivityStatus::Working;
        }
        let err = service
            .archive_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Archive,
                    idempotency_key: "arch-active".into(),
                    stop_activity: false,
                    confirm_session_id: None,
                },
            )
            .unwrap_err();
        assert!(matches!(err, SessionError::SessionActive { .. }));

        let delete_request = SessionLifecycleRequest {
            payload_version: LIFECYCLE_VERSION,
            session_id: started.session_id.clone(),
            action: SessionLifecycleAction::Delete,
            idempotency_key: "delete-active".into(),
            stop_activity: true,
            confirm_session_id: Some(started.session_id.clone()),
        };
        assert!(matches!(service.delete_session(&started.session_id, delete_request.clone()),
            Err(SessionError::UnsupportedOperation { .. })));
        let gate = service.send_gate(&started.session_id);
        let held = gate.lock().unwrap();
        assert!(matches!(service.delete_session(&started.session_id, delete_request),
            Err(SessionError::SessionActive { .. })));
        assert!(matches!(service.revive_existing_session(&started.session_id, None),
            Err(SessionError::SessionActive { .. })));
        drop(held);
        // Active stop-and-archive is rejected until a correlated terminal receipt exists.
        let rejected = service.archive_session(
            &started.session_id,
            SessionLifecycleRequest {
                payload_version: LIFECYCLE_VERSION,
                session_id: started.session_id.clone(),
                action: SessionLifecycleAction::Archive,
                idempotency_key: "arch-stop".into(),
                stop_activity: true,
                confirm_session_id: None,
            },
        ).unwrap_err();
        assert!(matches!(rejected, SessionError::UnsupportedOperation { .. }));
        {
            let mut guard = service.sessions.lock().unwrap();
            guard.get_mut(&started.session_id).unwrap().summary.status = SessionActivityStatus::Stopped;
        }
        // Ordinary inactive archive still succeeds.
        let archived = service
            .archive_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Archive,
                    idempotency_key: "arch-stop".into(),
                    stop_activity: true,
                    confirm_session_id: None,
                },
            )
            .unwrap();
        assert!(archived.applied);
        assert!(archived.archived);

        assert!(
            service
                .list_sessions_filtered(ArchivedFilter::HideArchived)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            service
                .list_sessions_filtered(ArchivedFilter::ArchivedOnly)
                .unwrap()
                .len(),
            1
        );

        // Idempotent replay with same key & body returns applied: false.
        let replay = service
            .archive_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Archive,
                    idempotency_key: "arch-stop".into(),
                    stop_activity: true,
                    confirm_session_id: None,
                },
            )
            .unwrap();
        assert!(!replay.applied);

        // Reusing same key with different body returns IdempotencyConflict.
        let conflict = service
            .archive_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Archive,
                    idempotency_key: "arch-stop".into(),
                    stop_activity: false,
                    confirm_session_id: None,
                },
            )
            .unwrap_err();
        assert!(matches!(conflict, SessionError::IdempotencyConflict(_)));

        // Restore brings it back, and restoring twice is applied: false.
        let restored = service
            .restore_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Restore,
                    idempotency_key: "restore-1".into(),
                    stop_activity: false,
                    confirm_session_id: None,
                },
            )
            .unwrap();
        assert!(restored.applied);
        assert!(!restored.archived);
        let restored_list = service.list_sessions_filtered(ArchivedFilter::HideArchived).unwrap();
        assert_eq!(restored_list.len(), 1);
        assert_eq!(restored_list[0].session_id, started.session_id);
        assert_eq!(restored_list[0].archived_at, None);

        let restored_again = service
            .restore_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Restore,
                    idempotency_key: "restore-2".into(),
                    stop_activity: false,
                    confirm_session_id: None,
                },
            )
            .unwrap();
        assert!(!restored_again.applied);

        // Delete requires matching confirmSessionId.
        let bad_delete = service
            .delete_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Delete,
                    idempotency_key: "del-bad".into(),
                    stop_activity: false,
                    confirm_session_id: Some("wrong-id".into()),
                },
            )
            .unwrap_err();
        assert!(matches!(bad_delete, SessionError::InvalidRequest(_)));

        let deleted = service
            .delete_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Delete,
                    idempotency_key: "del-1".into(),
                    stop_activity: false,
                    confirm_session_id: Some(started.session_id.clone()),
                },
            )
            .unwrap();
        assert!(deleted.applied);
        assert!(deleted.deleted);
        assert!(service.list_sessions().unwrap().is_empty());

        // Second delete with new key stays idempotent (applied: false).
        let deleted_twice = service
            .delete_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Delete,
                    idempotency_key: "del-2".into(),
                    stop_activity: false,
                    confirm_session_id: Some(started.session_id.clone()),
                },
            )
            .unwrap();
        assert!(!deleted_twice.applied);
        assert!(deleted_twice.deleted);

        // Archiving a deleted session fails with unknown-session style error.
        let arch_deleted = service
            .archive_session(
                &started.session_id,
                SessionLifecycleRequest {
                    payload_version: LIFECYCLE_VERSION,
                    session_id: started.session_id.clone(),
                    action: SessionLifecycleAction::Archive,
                    idempotency_key: "arch-after-del".into(),
                    stop_activity: false,
                    confirm_session_id: None,
                },
            )
            .unwrap_err();
        assert!(arch_deleted.to_string().contains("session not found"));
    }

    struct ResumableFakeAdapter {
        resume_block: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
        resumed: Arc<std::sync::Mutex<Vec<String>>>,
        rotated_native: Arc<std::sync::Mutex<Option<String>>>,
    }

    #[test]
    fn native_delivery_waits_for_the_same_gate_as_resume() {
        let dir=tempdir().unwrap();
        let service=Arc::new(AdapterSessionService::new(Box::new(FakeAdapter::new("gate-fixture")),pharos_goals::open_goals_db(dir.path()).unwrap(),Arc::new(RecordingEventSink::new()),"owner","codex"));
        let session=service.start_session("/tmp/ws",None).unwrap();
        let gate=service.native_gate(&session.session_id).unwrap().unwrap();
        let guard=gate.lock().unwrap();
        let (tx,rx)=std::sync::mpsc::channel();let service2=service.clone();let id=session.session_id.clone();
        let worker=std::thread::spawn(move ||service2.with_native_delivery_gate(&id,||tx.send(()).unwrap()).unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        drop(guard);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();worker.join().unwrap();
    }

    #[test]
    fn live_only_send_accepts_a_session_owned_by_this_process() {
        let dir = tempdir().unwrap();
        let service = AdapterSessionService::new(Box::new(FakeAdapter::new("live-fixture")),
            pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "owner", "codex");
        let session = service.start_session("/tmp/ws", None).unwrap();
        let turn = service.send_live_message(&session.session_id, SendSessionMessageRequest { text:"hello".into(), request_id:Some("live-fixture-request".into()) }).unwrap();
        assert_eq!(turn.status, pharos_api::TurnStatus::Completed);
        assert_eq!(turn.session_id, session.session_id);
    }

    #[test]
    fn source_bound_send_claims_before_resume_and_never_replays() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
        store.upsert_discovered_session(&crate::DiscoveredSessionRecord {
            agent:"codex".into(), machine_id:"local".into(), native_id:"native".into(), cwd:"/repo".into(), title:"fixture".into(), model:None,
            updated_at:"2026-01-01T00:00:00Z".into(), source_path:"/home/sessions/source".into(), size:0, mtime:0, parse_offset:0, tokens_used:0,
            resume_command:None, resume_command_known:true,
        }).unwrap();
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sent = Arc::new(std::sync::Mutex::new(None));
        let service = AdapterSessionService::new(Box::new(ResumableFakeAdapter {resume_block:None,resumed:resumed.clone(),rotated_native:sent.clone()}),
            pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "local", "codex").with_lifecycle_store(store.clone());
        let id = "discovered:codex:local:native";
        let binding = crate::lifecycle_store::NativeSessionBinding {session_id:id.into(),provider:"codex".into(),native_id:"native".into(),home:"/home".into(),source_path:"/home/sessions/source".into(),cwd:"/repo".into()};
        let request = SendSessionMessageRequest {text:"fixture".into(),request_id:Some("request".into())};
        let turn = service.send_source_bound_message(id, request.clone(), &binding).unwrap();
        assert_eq!(turn.status, pharos_api::TurnStatus::Completed);
        assert_eq!(resumed.lock().unwrap().as_slice(), ["native"]);
        assert!(sent.lock().unwrap().is_some());
        assert!(matches!(service.send_source_bound_message(id, request, &binding), Err(SessionError::IdempotencyConflict(_))));
        assert_eq!(resumed.lock().unwrap().len(), 1);
        store.upsert_discovered_session(&crate::DiscoveredSessionRecord {
            agent:"codex".into(), machine_id:"local".into(), native_id:"other".into(), cwd:"/repo".into(), title:"fixture".into(), model:None,
            updated_at:"2026-01-01T00:00:00Z".into(), source_path:"/fixture-unknown/sessions/source".into(), size:0, mtime:0, parse_offset:0, tokens_used:0,
            resume_command:None, resume_command_known:true,
        }).unwrap();
        let other = "discovered:codex:local:other";
        let uncertain = crate::lifecycle_store::NativeSessionBinding {session_id:other.into(),provider:"codex".into(),native_id:"other".into(),home:"/fixture-unknown".into(),source_path:"/fixture-unknown/sessions/source".into(),cwd:"/repo".into()};
        let req = SendSessionMessageRequest {text:"fixture".into(),request_id:Some("uncertain".into())};
        assert!(service.send_source_bound_message(other, req.clone(), &uncertain).is_err());
        assert_eq!(service.request_receipt(other, "uncertain").unwrap().unwrap().0, "not_dispatched");
        assert!(matches!(service.send_source_bound_message(other, req.clone(), &uncertain), Err(SessionError::IdempotencyConflict(_))));
        assert_eq!(resumed.lock().unwrap().as_slice(), ["native", "other"]);
        store.upsert_discovered_session(&crate::DiscoveredSessionRecord {
            agent:"codex".into(), machine_id:"local".into(), native_id:"occupied".into(), cwd:"/repo".into(), title:"fixture".into(), model:None,
            updated_at:"2026-01-01T00:00:00Z".into(), source_path:"/fixture-occupied/sessions/source".into(), size:0, mtime:0, parse_offset:0, tokens_used:0,
            resume_command:None, resume_command_known:true,
        }).unwrap();
        let occupied = "discovered:codex:local:occupied";
        let bound = crate::lifecycle_store::NativeSessionBinding {session_id:occupied.into(),provider:"codex".into(),native_id:"occupied".into(),home:"/fixture-occupied".into(),source_path:"/fixture-occupied/sessions/source".into(),cwd:"/repo".into()};
        let occupied_req = SendSessionMessageRequest {text:"fixture".into(),request_id:Some("occupied-request".into())};
        assert!(service.send_source_bound_message(occupied, occupied_req.clone(), &bound).is_err());
        assert_eq!(service.request_receipt(occupied, "occupied-request").unwrap().unwrap().0, "not_dispatched");
        assert!(store.native_queue_receipt(occupied,"occupied-request").unwrap().is_none());
        assert!(matches!(service.send_source_bound_message(occupied, occupied_req, &bound), Err(SessionError::IdempotencyConflict(_))));
        assert_eq!(resumed.lock().unwrap().as_slice(), ["native", "other", "occupied"]);
        store.upsert_discovered_session(&crate::DiscoveredSessionRecord {
            agent:"codex".into(), machine_id:"local".into(), native_id:"lost".into(), cwd:"/repo".into(), title:"fixture".into(), model:None,
            updated_at:"2026-01-01T00:00:00Z".into(), source_path:"/home/sessions/lost".into(), size:0, mtime:0, parse_offset:0, tokens_used:0,
            resume_command:None, resume_command_known:true,
        }).unwrap();
        let lost = "discovered:codex:local:lost";
        let lost_binding = crate::lifecycle_store::NativeSessionBinding {session_id:lost.into(),provider:"codex".into(),native_id:"lost".into(),home:"/home".into(),source_path:"/home/sessions/lost".into(),cwd:"/repo".into()};
        let lost_req = SendSessionMessageRequest {text:"fixture-lost-send".into(),request_id:Some("lost-request".into())};
        assert!(service.send_source_bound_message(lost, lost_req.clone(), &lost_binding).is_err());
        assert_eq!(service.request_receipt(lost, "lost-request").unwrap().unwrap().0, "uncertain");
        assert!(store.client_update_blockers().unwrap() > 0);
        assert!(matches!(service.send_source_bound_message(lost, lost_req, &lost_binding), Err(SessionError::IdempotencyConflict(_))));
        drop(service); drop(store);
        let reopened = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
        let recovered = AdapterSessionService::new(Box::new(ResumableFakeAdapter {resume_block:None,resumed:resumed.clone(),rotated_native:sent.clone()}),
            pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "local", "codex").with_lifecycle_store(reopened);
        assert!(matches!(recovered.send_source_bound_message(other, req, &uncertain), Err(SessionError::IdempotencyConflict(_))));
        assert_eq!(resumed.lock().unwrap().as_slice(), ["native", "other", "occupied", "lost"]);
    }

    #[test]
    fn source_bound_failed_or_cancelled_turn_can_continue_with_new_request() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
        store.upsert_discovered_session(&crate::DiscoveredSessionRecord {
            agent:"codex".into(),machine_id:"local".into(),native_id:"native".into(),cwd:"/repo".into(),title:"fixture".into(),model:None,
            updated_at:"2026-01-01T00:00:00Z".into(),source_path:"/home/sessions/source".into(),size:0,mtime:0,parse_offset:0,tokens_used:0,resume_command:None,resume_command_known:true,
        }).unwrap();
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = AdapterSessionService::new(Box::new(ResumableFakeAdapter {resume_block:None,resumed:resumed.clone(),rotated_native:Arc::new(std::sync::Mutex::new(None))}),
            pharos_goals::open_goals_db(dir.path()).unwrap(),Arc::new(RecordingEventSink::new()),"local","codex").with_lifecycle_store(store);
        let id = "discovered:codex:local:native";
        let binding = crate::lifecycle_store::NativeSessionBinding {session_id:id.into(),provider:"codex".into(),native_id:"native".into(),home:"/home".into(),source_path:"/home/sessions/source".into(),cwd:"/repo".into()};
        for (request, text, status) in [("r1", "fixture-failed", pharos_api::TurnStatus::Failed), ("r2", "fixture-cancelled", pharos_api::TurnStatus::Cancelled), ("r3", "fixture-failed", pharos_api::TurnStatus::Failed)] {
            let turn = service.send_source_bound_message(id, SendSessionMessageRequest {text:text.into(),request_id:Some(request.into())}, &binding).unwrap();
            assert_eq!(turn.status, status);
        }
        assert_eq!(resumed.lock().unwrap().len(), 3);
    }

    #[test]
    fn live_only_send_never_revives_stopped_session() {
        let dir = tempdir().unwrap();
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sent = Arc::new(std::sync::Mutex::new(None));
        let service = Arc::new(AdapterSessionService::new(Box::new(ResumableFakeAdapter {
            resume_block: None, resumed: resumed.clone(), rotated_native: sent.clone(),
        }), pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "owner", "claude"));
        let started = service.start_session("/tmp/ws", None).unwrap();
        let gate = service.send_gate(&started.session_id);
        let held = gate.lock().unwrap();
        let request = SendSessionMessageRequest { text:"hello".into(), request_id:Some("fixture-request".into()) };
        let worker_service = service.clone();
        let id = started.session_id.clone();
        let worker = std::thread::spawn(move || worker_service.send_live_message(&id, request));
        service.sessions.lock().unwrap().get_mut(&started.session_id).unwrap().summary.status = SessionActivityStatus::Stopped;
        drop(held);
        assert!(matches!(worker.join().unwrap(), Err(SessionError::UnsupportedOperation { .. })));
        assert!(resumed.lock().unwrap().is_empty());
        assert!(sent.lock().unwrap().is_none());
        assert!(service.lifecycle.session_request(&started.session_id, "fixture-request").unwrap().is_none());
    }

    impl SessionAdapter for ResumableFakeAdapter {
        fn supports_source_bound(&self) -> bool { true }
        fn resume_source_bound_for(&mut self, _session_id: &str, request: StartSessionRequest, native_id: &str, home: &Path, _source: &Path, _cwd: &Path) -> Result<pharos_agent_session::StartedSession, AdapterError> {
            if home == Path::new("/fixture-unknown") || home == Path::new("/fixture-occupied") {
                self.resumed.lock().unwrap().push(native_id.into());
                return Err(AdapterError::new(if home == Path::new("/fixture-occupied") {"active writer"} else {"connection lost after resume"}));
            }
            self.resume_session(request, native_id)
        }
        fn kind(&self) -> pharos_protocol::AdapterKind {
            pharos_protocol::AdapterKind::Claude
        }

        fn manifest(&self) -> pharos_api::AdapterManifest {
            pharos_api::AdapterManifest {
                id: "pharos.fake.resumable".into(),
                kind: pharos_protocol::AdapterKind::Claude,
                capabilities: vec!["session.resume".into()],
            }
        }

        fn supports_resume(&self) -> bool {
            true
        }

        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
            Ok(pharos_agent_session::StartedSession {
                session_id: "sess-wake-1".into(),
                vendor_thread_id: "vendor-orig-1".into(),
            })
        }

        fn resume_session(
            &mut self,
            _request: StartSessionRequest,
            vendor_session_id: &str,
        ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
            if let Some((started, release)) = self.resume_block.take() {
                started.send(()).unwrap();
                release.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            self.resumed
                .lock()
                .unwrap()
                .push(vendor_session_id.to_owned());
            Ok(pharos_agent_session::StartedSession {
                session_id: "sess-wake-runtime-2".into(),
                vendor_thread_id: vendor_session_id.to_owned(),
            })
        }

        fn send_prompt(
            &mut self,
            session_id: &str,
            prompt: &str,
            _mode: PromptMode,
        ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
            assert_eq!(session_id, "sess-wake-runtime-2");
            if prompt == "fixture-lost-send" { return Err(AdapterError::new("connection lost after send")); }
            if matches!(prompt, "fixture-failed" | "fixture-cancelled") {
                *self.rotated_native.lock().unwrap() = Some(prompt.into());
                return Ok(pharos_agent_session::StartedTurn {session_id:session_id.into(),turn_id:"turn-fixture".into()});
            }
            *self.rotated_native.lock().unwrap() = Some("vendor-clear-2".into());
            Ok(pharos_agent_session::StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-wake-1".into(),
            })
        }

        fn native_session_id(&self, _session_id: &str) -> Option<String> {
            let value = self.rotated_native.lock().unwrap().clone();
            if value.as_deref().is_some_and(|s| s.starts_with("fixture-")) { Some("native".into()) }
            else { value.or_else(|| Some("vendor-orig-1".into())) }
        }

        fn interrupt(
            &mut self,
            session_id: &str,
        ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
            Ok(pharos_agent_session::InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: Some(AdapterTurnStatus::Interrupted),
            })
        }

        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
            Ok(pharos_agent_session::TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: match self.rotated_native.lock().unwrap().as_deref() {Some("fixture-failed")=>AdapterTurnStatus::Failed, Some("fixture-cancelled")=>AdapterTurnStatus::Interrupted, _=>AdapterTurnStatus::Completed},
                raw_status: "completed".into(),
                assistant_text: "woke up cleanly".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }

        fn read_turns(
            &mut self,
            _session_id: &str,
        ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }

        fn close(&mut self) {}
    }

    #[test]
    fn native_identity_gate_fences_alias_revival_and_keeps_providers_separate() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for (session, provider) in [("alias-a", "claude-code"), ("alias-b", "claude"), ("other", "codex")] {
            store.upsert_session_metadata(&crate::SessionMetadataRecord {
                session_id: session.into(), host_id: "local".into(), agent_type: provider.into(),
                workspace_path: "/repo".into(), native_id: Some("shared-native".into()),
                mode: None, model: None, title: "History".into(), created_at_ms: 1, updated_at_ms: 1,
            }).unwrap();
        }
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = Arc::new(AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: resumed.clone(),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()), "local", "claude",
        ).with_lifecycle_store(store));
        let first = service.native_gate("alias-a").unwrap().unwrap();
        let other_provider = service.native_gate("other").unwrap().unwrap();
        let held = first.lock().unwrap();
        assert!(other_provider.try_lock().is_ok());
        let contender = service.clone();
        let outcome = std::thread::spawn(move || contender.revive_existing_session("alias-b", None))
            .join().unwrap();
        assert!(matches!(outcome, Err(SessionError::SessionActive { .. })));
        assert!(resumed.lock().unwrap().is_empty());
        drop(held);
        service.revive_existing_session("alias-b", None).unwrap();
        assert_eq!(*resumed.lock().unwrap(), vec!["shared-native"]);
    }

    #[test]
    fn native_gate_is_shared_across_services_on_the_same_node() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        store.upsert_session_metadata(&crate::SessionMetadataRecord {
            session_id: "alias".into(), host_id: "node".into(), agent_type: "claude".into(),
            workspace_path: "/repo".into(), native_id: Some("shared-native".into()),
            mode: None, model: None, title: "History".into(), created_at_ms: 1, updated_at_ms: 1,
        }).unwrap();
        let make_service = |machine: &str| AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: Arc::new(std::sync::Mutex::new(Vec::new())),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()), machine, "claude",
        ).with_lifecycle_store(store.clone());
        let first = make_service("node");
        let second = make_service("node");
        let another_node = make_service("another-node");
        let gate = first.native_gate("alias").unwrap().unwrap();
        let held = gate.lock().unwrap();
        assert!(matches!(second.revive_existing_session("alias", None),
            Err(SessionError::SessionActive { .. })));
        assert!(another_node.native_gate("alias").unwrap().unwrap().try_lock().is_ok());
        drop(held);
        second.revive_existing_session("alias", None).unwrap();
    }

    #[test]
    fn historical_cursor_transport_mismatch_never_reaches_adapter() {
        for (configured, stored) in [("cursor-acp", "cursor"), ("cursor", "cursor-acp")] {
            let dir = tempdir().unwrap();
            let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
            store.upsert_session_metadata(&crate::SessionMetadataRecord {
                session_id: "old-cursor".into(), host_id: "local".into(), agent_type: stored.into(),
                workspace_path: "/repo".into(), native_id: Some("native-chat".into()),
                mode: None, model: None, title: "History".into(), created_at_ms: 1, updated_at_ms: 1,
            }).unwrap();
            let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
            let service = AdapterSessionService::new(Box::new(ResumableFakeAdapter {
                resume_block: None, resumed: resumed.clone(),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }), pharos_goals::open_goals_db(dir.path()).unwrap(),
                Arc::new(RecordingEventSink::new()), "local", configured).with_lifecycle_store(store);
            assert!(matches!(service.revive_existing_session("old-cursor", None),
                Err(SessionError::UnsupportedOperation { .. })), "{stored} must not resume through {configured}");
            assert!(resumed.lock().unwrap().is_empty());
        }
        assert_eq!(normalize_agent_label("cursor_acp"), "cursor-acp");
        assert_eq!(normalize_agent_label("cursor-cli"), "cursor");
        assert_ne!(normalize_agent_label("cursor-external"), "cursor");
    }

    #[test]
    fn send_and_revive_aliases_cannot_enter_native_session_together() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for session in ["alias-a", "alias-b"] {
            store.upsert_session_metadata(&crate::SessionMetadataRecord {
                session_id: session.into(), host_id: "local".into(), agent_type: "claude".into(),
                workspace_path: "/repo".into(), native_id: Some("shared-native".into()),
                mode: None, model: None, title: "History".into(), created_at_ms: 1, updated_at_ms: 1,
            }).unwrap();
        }
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let service = Arc::new(AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: Some((started_tx, release_rx)),
                resumed: Arc::new(std::sync::Mutex::new(Vec::new())),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()), "local", "claude",
        ).with_lifecycle_store(store));
        let sender = service.clone();
        let turn = std::thread::spawn(move || sender.send_message("alias-a", SendSessionMessageRequest {
            text: "hello".into(), request_id: None,
        }));
        started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(service.revive_existing_session("alias-b", None),
            Err(SessionError::SessionActive { .. })));
        release_tx.send(()).unwrap();
        turn.join().unwrap().unwrap();
    }

    #[test]
    fn historical_resume_ambiguous_native_alias_never_calls_a_single_provider() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for agent in ["claude", "codex"] {
            store
                .upsert_discovered_session(&crate::DiscoveredSessionRecord {
                    agent: agent.into(),
                    machine_id: "local".into(),
                    native_id: "shared-native".into(),
                    cwd: "/repo".into(),
                    title: "History".into(),
                    model: None,
                    updated_at: "2026-11-21T00:00:00Z".into(),
                    source_path: "/history".into(),
                    size: 1,
                    mtime: 1,
                    parse_offset: 1,
                    tokens_used: 0,
                    resume_command: Some("provider resume shared-native".into()),
                    resume_command_known: true,
                })
                .unwrap();
        }
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: resumed.clone(),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()),
            "local",
            "claude",
        )
        .with_lifecycle_store(store);
        assert!(matches!(
            service.revive_existing_session("shared-native", None),
            Err(SessionError::InvalidRequest(_))
        ));
        assert!(resumed.lock().unwrap().is_empty());
    }

    #[test]
    fn historical_resume_read_only_discovery_never_calls_the_adapter() {
        let dir = tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        store
            .upsert_discovered_session(&crate::DiscoveredSessionRecord {
                agent: "claude".into(),
                machine_id: "local".into(),
                native_id: "read-only-native".into(),
                cwd: "/repo".into(),
                title: "History only".into(),
                model: None,
                updated_at: "2026-11-21T00:00:00Z".into(),
                source_path: "/history".into(),
                size: 1,
                mtime: 1,
                parse_offset: 1,
                tokens_used: 0,
                resume_command: None,
                resume_command_known: true,
            })
            .unwrap();
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: resumed.clone(),
                rotated_native: Arc::new(std::sync::Mutex::new(None)),
            }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()),
            "local",
            "claude",
        )
        .with_lifecycle_store(store);
        let error = service
            .revive_existing_session("discovered:claude:local:read-only-native", None)
            .unwrap_err();
        assert!(matches!(error, SessionError::UnsupportedOperation { .. }));
        assert!(resumed.lock().unwrap().is_empty());
        assert!(service.list_sessions().unwrap().is_empty());
    }

    struct UnstartedClaudeAdapter {
        starts: Arc<std::sync::atomic::AtomicUsize>,
        sends: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SessionAdapter for UnstartedClaudeAdapter {
        fn kind(&self) -> pharos_protocol::AdapterKind { pharos_protocol::AdapterKind::Claude }
        fn manifest(&self) -> pharos_api::AdapterManifest {
            pharos_api::AdapterManifest { id: "fake.claude".into(), kind: self.kind(), capabilities: vec![] }
        }
        fn supports_resume(&self) -> bool { true }
        fn start_session(&mut self, _: StartSessionRequest) -> Result<pharos_agent_session::StartedSession, AdapterError> {
            self.starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let id = "claude-0e6d429b-59ce-4490-91c4-1a8c74292b88".to_owned();
            Ok(pharos_agent_session::StartedSession { session_id: id.clone(), vendor_thread_id: id })
        }
        fn send_prompt(&mut self, _: &str, _: &str, _: PromptMode) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
            self.sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(AdapterError::new("unexpected send"))
        }
        fn interrupt(&mut self, _: &str) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> { Err(AdapterError::new("unexpected interrupt")) }
        fn wait_turn(&mut self, _: &str, _: &str, _: Duration) -> Result<pharos_agent_session::TurnOutcome, AdapterError> { Err(AdapterError::new("unexpected wait")) }
        fn read_turns(&mut self, _: &str) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> { Ok(vec![]) }
        fn close(&mut self) {}
    }

    #[test]
    fn claude_fresh_restart_requires_durable_unsubmitted_proof() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
        let starts = Arc::new(AtomicUsize::new(0));
        let sends = Arc::new(AtomicUsize::new(0));
        let make_service = || AdapterSessionService::new(
            Box::new(UnstartedClaudeAdapter { starts: starts.clone(), sends: sends.clone() }),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            Arc::new(RecordingEventSink::new()), "local", "claude",
        ).with_lifecycle_store(lifecycle.clone());
        let original = make_service();
        let session = original.start_session("/tmp", None).unwrap();
        assert_eq!(lifecycle.get_session_metadata(&session.session_id).unwrap().unwrap().native_id, None);
        drop(original);
        let recovered = make_service();
        recovered.revive_existing_session(&session.session_id, None).unwrap();
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        drop(recovered);

        // A prior accepted request with no turn is ambiguous even when a new
        // request is admitted for the restart attempt.
        lifecycle.admit_session_request(&session.session_id, "old", "hash").unwrap();
        let recovered = make_service();
        assert!(recovered.send_message(&session.session_id, SendSessionMessageRequest {
            text: "new".into(), request_id: Some("new".into()),
        }).is_err());
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(sends.load(Ordering::SeqCst), 0);
        drop(recovered);

        // No request ID is needed to persist a prior dispatch intent.
        let other = "claude-1e6d429b-59ce-4490-91c4-1a8c74292b88";
        lifecycle.upsert_session_metadata(&SessionMetadataRecord {
            session_id: other.into(), host_id: "local".into(), agent_type: "claude".into(),
            workspace_path: "/tmp".into(), native_id: None, mode: None, model: None,
            title: "Claude".into(), created_at_ms: 1, updated_at_ms: 1,
        }).unwrap();
        lifecycle.mark_claude_unsubmitted(other).unwrap();
        lifecycle.consume_claude_unsubmitted(other).unwrap();
        let recovered = make_service();
        assert!(recovered.send_message(other, SendSessionMessageRequest { text: "new".into(), request_id: None }).is_err());
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(sends.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn node_v3_upgrade_preserves_history_and_allows_new_provider_sends() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempdir().unwrap();
        let path = dir.path().join("node.sqlite");
        let db = rusqlite::Connection::open(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        db.execute_batch(include_str!("../../pharos-store-schema/src/node_lifecycle_v3.sql")).unwrap();
        db.pragma_update(None, "application_id", 0x50484c31_i64).unwrap();
        db.pragma_update(None, "user_version", 3).unwrap();
        db.execute("INSERT INTO session_request_receipts VALUES ('old','r','f','accepted',NULL)", []).unwrap();
        drop(db);
        assert!(LifecycleStore::open_node_path(&path).is_err());
        pharos_store_schema::node_local::migrate_lifecycle_v3(&path, &dir.path().join("backup.sqlite")).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_node_path(&path).unwrap());
        assert_eq!(lifecycle.session_request("old", "r").unwrap().unwrap().0, "accepted");
        assert!(!lifecycle.claude_fresh_start_proven("old", None).unwrap());
        for provider in ["claude", "codex"] {
            let starts = Arc::new(AtomicUsize::new(0));
            let sends = Arc::new(AtomicUsize::new(0));
            let service = AdapterSessionService::new(
                Box::new(UnstartedClaudeAdapter { starts: starts.clone(), sends: sends.clone() }),
                pharos_goals::open_goals_db(dir.path()).unwrap(),
                Arc::new(RecordingEventSink::new()), "local", provider,
            ).with_lifecycle_store(lifecycle.clone());
            let session = service.start_session("/tmp", None).unwrap();
            let _ = service.send_message(&session.session_id, SendSessionMessageRequest { text: "first".into(), request_id: None });
            assert_eq!(sends.load(Ordering::SeqCst), 1, "{provider} dispatch reached adapter");
            assert!(!lifecycle.claude_fresh_start_proven(&session.session_id, None).unwrap());
        }
    }

    #[test]
    fn new_node_store_allows_claude_and_other_provider_first_send() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for provider in ["claude", "codex"] {
            let dir = tempdir().unwrap();
            let lifecycle = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
            let sends = Arc::new(AtomicUsize::new(0));
            let service = AdapterSessionService::new(
                Box::new(UnstartedClaudeAdapter { starts: Arc::new(AtomicUsize::new(0)), sends: sends.clone() }),
                pharos_goals::open_goals_db(dir.path()).unwrap(),
                Arc::new(RecordingEventSink::new()), "local", provider,
            ).with_lifecycle_store(lifecycle.clone());
            let session = service.start_session("/tmp", None).unwrap();
            let _ = service.send_message(&session.session_id, SendSessionMessageRequest { text: "first".into(), request_id: None });
            assert_eq!(sends.load(Ordering::SeqCst), 1, "{provider} dispatch reached adapter");
        }
    }

    #[test]
    fn revive_and_auto_wake_resume_persisted_session_and_track_native_rotation() {
        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let rotated_native = Arc::new(std::sync::Mutex::new(None));

        // Phase 1: create session so metadata is persisted in SQLite.
        let sink1 = Arc::new(RecordingEventSink::new());
        let service1 = AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: resumed.clone(),
                rotated_native: rotated_native.clone(),
            }),
            goals,
            sink1,
            "local",
            "claude",
        )
        .with_lifecycle_store(lifecycle.clone());
        let started = service1
            .start_session("/tmp/ws-wake", Some("safe"))
            .unwrap();
        assert_eq!(started.session_id, "sess-wake-1");

        // Phase 2: fresh cold AdapterSessionService with empty in-memory map, backed by same SQLite.
        let sink2 = Arc::new(RecordingEventSink::new());
        let goals2 = pharos_goals::open_goals_db(dir.path()).unwrap();
        let service2 = AdapterSessionService::new(
            Box::new(ResumableFakeAdapter {
                resume_block: None,
                resumed: resumed.clone(),
                rotated_native: rotated_native.clone(),
            }),
            goals2,
            sink2,
            "local",
            "claude",
        )
        .with_lifecycle_store(lifecycle.clone());

        let turn = service2
            .send_message(
                "sess-wake-1",
                SendSessionMessageRequest {
                    text: "continue after restart".into(),
                    request_id: None,
                },
            )
            .unwrap();
        assert_eq!(turn.status, TurnStatus::Completed);
        assert_eq!(turn.assistant_text, vec!["woke up cleanly".to_string()]);
        assert_eq!(resumed.lock().unwrap().as_slice(), &["vendor-orig-1"]);

        // Native session rotation (/clear) was synced back into session_metadata.
        let stored = lifecycle
            .get_session_metadata("sess-wake-1")
            .unwrap()
            .expect("metadata persisted");
        assert_eq!(stored.native_id.as_deref(), Some("vendor-clear-2"));
    }

    #[test]
    fn dead_child_pre_send_broken_pipe_auto_revives_and_resumes_native_id() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct DeadChildFakeAdapter {
            fail_first_send: Arc<AtomicBool>,
            resumed: Arc<std::sync::Mutex<Vec<String>>>,
            pending: bool,
        }

        impl SessionAdapter for DeadChildFakeAdapter {
            fn kind(&self) -> pharos_protocol::AdapterKind {
                pharos_protocol::AdapterKind::Codex
            }

            fn manifest(&self) -> pharos_api::AdapterManifest {
                pharos_api::AdapterManifest {
                    id: "pharos.fake.dead_child".into(),
                    kind: pharos_protocol::AdapterKind::Codex,
                    capabilities: vec!["session.resume".into()],
                }
            }

            fn supports_resume(&self) -> bool {
                true
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                Ok(pharos_agent_session::StartedSession {
                    session_id: "sess-dead-1".into(),
                    vendor_thread_id: "native-dead-child-1".into(),
                })
            }

            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                self.resumed
                    .lock()
                    .unwrap()
                    .push(vendor_session_id.to_owned());
                Ok(pharos_agent_session::StartedSession {
                    session_id: "resumed-adapter-sid".into(),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                _text: &str,
                _mode: PromptMode,
            ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                if self.fail_first_send.swap(false, Ordering::SeqCst) {
                    let error = AdapterError::new("Broken pipe (os error 32)").with_pre_send(true);
                    return Err(if self.pending { error.with_code("pendingInputNotDispatched") } else { error });
                }
                Ok(pharos_agent_session::StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "turn-after-revive".into(),
                })
            }

            fn interrupt(
                &mut self,
                session_id: &str,
            ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
                Ok(pharos_agent_session::InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: Some(AdapterTurnStatus::Interrupted),
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
                Ok(pharos_agent_session::TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: AdapterTurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: "revived after sigkill".into(),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(
                &mut self,
                _session_id: &str,
            ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn close(&mut self) {}
        }

        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let fail_first_send = Arc::new(AtomicBool::new(true));
        let sink = Arc::new(RecordingEventSink::new());
        let service = AdapterSessionService::new(
            Box::new(DeadChildFakeAdapter {
                fail_first_send,
                resumed: resumed.clone(),
                pending: false,
            }),
            goals,
            sink,
            "local",
            "codex",
        )
        .with_lifecycle_store(lifecycle);

        let started = service
            .start_session(dir.path().to_str().unwrap(), None)
            .unwrap();
        let turn = service
            .send_message(
                &started.session_id,
                SendSessionMessageRequest {
                    text: "ping after child sigkill".into(),
                    request_id: None,
                },
            )
            .unwrap();
        assert_eq!(turn.status, TurnStatus::Completed);
        assert_eq!(
            turn.assistant_text,
            vec!["revived after sigkill".to_string()]
        );
        assert_eq!(resumed.lock().unwrap().as_slice(), &["native-dead-child-1"]);

        // A proven pre-send failure must not silently lose a pending choice.
        for (live, fail_receipt) in [(false, false), (true, false), (false, true)] {
            let pending_dir = tempdir().unwrap();
            let pending_resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
            let pending_db = pending_dir.path().join("node.sqlite");
            let pending_store = Arc::new(LifecycleStore::open_node_path(&pending_db).unwrap());
            let pending_service = AdapterSessionService::new(Box::new(DeadChildFakeAdapter {
                fail_first_send: Arc::new(AtomicBool::new(true)), resumed: pending_resumed.clone(), pending: true,
            }), pharos_goals::open_goals_db(pending_dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "local", "codex").with_lifecycle_store(pending_store.clone());
            *pending_service.test_client_activity.lock().unwrap() = Some(Box::new(|| Ok(Box::new(()))));
            pending_service.enable_client_update_admission();
            let pending_session = pending_service.start_session("/tmp/ws", None).unwrap();
            if fail_receipt {
                rusqlite::Connection::open(&pending_db).unwrap().execute_batch("CREATE TRIGGER reject_not_dispatched BEFORE UPDATE OF state ON session_request_receipts WHEN NEW.state='not_dispatched' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
            }
            let before = pending_service.get_session(&pending_session.session_id).unwrap().status;
            let request = SendSessionMessageRequest { text:"fixture".into(), request_id:Some("pending-request".into()) };
            let result = if live { pending_service.send_live_message(&pending_session.session_id, request) } else { pending_service.send_message(&pending_session.session_id, request) };
            assert!(result.is_err());
            let receipt = pending_service.request_receipt(&pending_session.session_id,"pending-request").unwrap().unwrap().0;
            if fail_receipt {
                assert_ne!(receipt,"not_dispatched");
                assert!(pending_service.client_update_blockers().unwrap() > 0);
            } else {
                assert_eq!(receipt,"not_dispatched");
                assert_eq!(pending_service.get_session(&pending_session.session_id).unwrap().status,before);
                assert_eq!(pending_service.client_update_blockers().unwrap(),0);
            }
            assert!(pending_resumed.lock().unwrap().is_empty());
        }

        // A persisted source binding prevents generic recovery, even after restart.
        let bound_dir = tempdir().unwrap();
        let bound_store = Arc::new(LifecycleStore::open_under_data_dir(bound_dir.path()).unwrap());
        let bound_resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let make_adapter = || Box::new(DeadChildFakeAdapter { fail_first_send: Arc::new(AtomicBool::new(true)), resumed: bound_resumed.clone(), pending: false });
        let bound_service = AdapterSessionService::new(make_adapter(), pharos_goals::open_goals_db(bound_dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "local", "codex").with_lifecycle_store(bound_store.clone());
        let bound_session = bound_service.start_session("/tmp/ws", None).unwrap();
        bound_store.bind_native_session(&crate::lifecycle_store::NativeSessionBinding {session_id:bound_session.session_id.clone(), provider:"codex".into(), native_id:"native-dead-child-1".into(), home:"/fixture".into(), source_path:"/fixture/source".into(), cwd:"/tmp/ws".into()}).unwrap();
        let mut alias = bound_store.get_session_metadata(&bound_session.session_id).unwrap().unwrap();
        alias.session_id = "other-public-alias".into();
        bound_store.upsert_session_metadata(&alias).unwrap();
        assert!(bound_store.has_source_bound_identity("other-public-alias").unwrap());
        assert!(!bound_service.supports_resume_for_session("other-public-alias"));
        assert!(bound_service.send_message(&bound_session.session_id, SendSessionMessageRequest {text:"fixture".into(), request_id:None}).is_err());
        assert!(bound_resumed.lock().unwrap().is_empty());
        drop(bound_service); drop(bound_store);
        let reopened = Arc::new(LifecycleStore::open_under_data_dir(bound_dir.path()).unwrap());
        let restarted = AdapterSessionService::new(make_adapter(), pharos_goals::open_goals_db(bound_dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "local", "codex").with_lifecycle_store(reopened);
        assert!(!restarted.supports_resume_for_session(&bound_session.session_id));
        assert!(!restarted.supports_resume_for_session("other-public-alias"));
        assert!(restarted.revive_existing_session_under_gate(&bound_session.session_id, None, None, None).is_err());
        assert!(restarted.revive_existing_session_under_gate("other-public-alias", None, None, None).is_err());
        assert!(bound_resumed.lock().unwrap().is_empty());
    }

    #[test]
    fn post_send_unexpected_eof_does_not_auto_retry() {
        use std::sync::atomic::{AtomicU32, Ordering};
        struct PostSendDropAdapter {
            send_calls: Arc<AtomicU32>,
            resumed: Arc<std::sync::Mutex<Vec<String>>>,
        }
        impl SessionAdapter for PostSendDropAdapter {
            fn kind(&self) -> pharos_protocol::AdapterKind {
                pharos_protocol::AdapterKind::Codex
            }
            fn manifest(&self) -> pharos_api::AdapterManifest {
                pharos_api::AdapterManifest {
                    id: "pharos.fake.post_drop".into(),
                    kind: pharos_protocol::AdapterKind::Codex,
                    capabilities: vec!["session.resume".into()],
                }
            }
            fn supports_resume(&self) -> bool {
                true
            }
            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                Ok(pharos_agent_session::StartedSession {
                    session_id: "sess-post-drop-1".into(),
                    vendor_thread_id: "native-post-drop-1".into(),
                })
            }
            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                self.resumed
                    .lock()
                    .unwrap()
                    .push(vendor_session_id.to_owned());
                Ok(pharos_agent_session::StartedSession {
                    session_id: "resumed-post-drop".into(),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }
            fn send_prompt(
                &mut self,
                _session_id: &str,
                _text: &str,
                _mode: PromptMode,
            ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.send_calls.fetch_add(1, Ordering::SeqCst);
                // Post-send drop has pre_send == false even though text says unexpected EOF.
                Err(AdapterError::new("unexpected EOF while reading response"))
            }
            fn interrupt(
                &mut self,
                session_id: &str,
            ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
                Ok(pharos_agent_session::InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: Some(AdapterTurnStatus::Interrupted),
                })
            }
            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
                Ok(pharos_agent_session::TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: AdapterTurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: String::new(),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }
            fn read_turns(
                &mut self,
                _session_id: &str,
            ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }
            fn close(&mut self) {}
        }

        let dir = tempdir().unwrap();
        let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let send_calls = Arc::new(AtomicU32::new(0));
        let resumed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = AdapterSessionService::new(
            Box::new(PostSendDropAdapter {
                send_calls: send_calls.clone(),
                resumed: resumed.clone(),
            }),
            goals,
            Arc::new(RecordingEventSink::new()),
            "local",
            "codex",
        )
        .with_lifecycle_store(lifecycle);

        let started = service
            .start_session(dir.path().to_str().unwrap(), None)
            .unwrap();
        let err = service
            .send_message(
                &started.session_id,
                SendSessionMessageRequest {
                    text: "do not duplicate".into(),
                    request_id: None,
                },
            )
            .unwrap_err();
        assert!(err.to_string().contains("unexpected EOF"));
        assert_eq!(send_calls.load(Ordering::SeqCst), 1);
        assert!(resumed.lock().unwrap().is_empty());
    }

    #[test]
    fn auto_multi_provider_persists_actual_provider_and_revives_across_restart() {
        struct AutoFakeAdapter(FakeAdapter);
        impl SessionAdapter for AutoFakeAdapter {
            fn kind(&self) -> pharos_protocol::AdapterKind {
                pharos_protocol::AdapterKind::Codex
            }
            fn manifest(&self) -> pharos_api::AdapterManifest {
                self.0.manifest()
            }
            fn supports_resume(&self) -> bool {
                true
            }
            fn start_session(
                &mut self,
                request: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                self.0.start_session(request)
            }
            fn start_session_for_provider(
                &mut self,
                provider: pharos_protocol::AdapterKind,
                _request: StartSessionRequest,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                Ok(pharos_agent_session::StartedSession {
                    session_id: format!("fake-{}-sess", provider.as_str()),
                    vendor_thread_id: format!("native-{}-1", provider.as_str()),
                })
            }
            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<pharos_agent_session::StartedSession, AdapterError> {
                Ok(pharos_agent_session::StartedSession {
                    session_id: format!("resumed-{vendor_session_id}"),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }
            fn send_prompt(
                &mut self,
                session_id: &str,
                text: &str,
                mode: PromptMode,
            ) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.0.send_prompt(session_id, text, mode)
            }
            fn interrupt(
                &mut self,
                session_id: &str,
            ) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> {
                self.0.interrupt(session_id)
            }
            fn wait_turn(
                &mut self,
                session_id: &str,
                turn_id: &str,
                timeout: Duration,
            ) -> Result<pharos_agent_session::TurnOutcome, AdapterError> {
                self.0.wait_turn(session_id, turn_id, timeout)
            }
            fn read_turns(
                &mut self,
                session_id: &str,
            ) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> {
                self.0.read_turns(session_id)
            }
            fn close(&mut self) {
                self.0.close();
            }
        }

        let dir = tempdir().unwrap();
        let goals1 = pharos_goals::open_goals_db(dir.path()).unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let service1 = AdapterSessionService::new(
            Box::new(AutoFakeAdapter(FakeAdapter::new("fake-auto-1"))),
            goals1,
            Arc::new(RecordingEventSink::new()),
            "local",
            "auto",
        )
        .with_lifecycle_store(lifecycle.clone());

        let s_codex = service1
            .start_session_with_provider(
                dir.path().to_str().unwrap(),
                None,
                Some(pharos_protocol::AdapterKind::Codex),
            )
            .unwrap();
        let s_cursor = service1
            .start_session_with_provider(
                dir.path().to_str().unwrap(),
                None,
                Some(pharos_protocol::AdapterKind::Cursor),
            )
            .unwrap();
        assert_eq!(s_codex.agent_type, "codex");
        assert_eq!(s_cursor.agent_type, "cursor");

        let p_codex = lifecycle
            .get_session_metadata(&s_codex.session_id)
            .unwrap()
            .unwrap();
        let p_cursor = lifecycle
            .get_session_metadata(&s_cursor.session_id)
            .unwrap()
            .unwrap();
        assert_eq!(p_codex.agent_type, "codex");
        assert_eq!(p_cursor.agent_type, "cursor");

        // Fresh service after restart with default agent_type = "auto" can revive both.
        let goals2 = pharos_goals::open_goals_db(dir.path()).unwrap();
        let service2 = AdapterSessionService::new(
            Box::new(AutoFakeAdapter(FakeAdapter::new("fake-auto-2"))),
            goals2,
            Arc::new(RecordingEventSink::new()),
            "local",
            "auto",
        )
        .with_lifecycle_store(lifecycle);
        let r_codex = service2
            .revive_existing_session(&s_codex.session_id, None)
            .unwrap();
        let r_cursor = service2
            .revive_existing_session(&s_cursor.session_id, None)
            .unwrap();
        assert_eq!(r_codex.agent_type, "codex");
        assert_eq!(r_cursor.agent_type, "cursor");
    }
    #[test]
    fn native_command_dispatch_requires_live_advertised_and_unique_request() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Commands { inner: FakeAdapter, sends: Arc<AtomicUsize> }
        impl SessionAdapter for Commands {
            fn kind(&self) -> pharos_protocol::AdapterKind { self.inner.kind() }
            fn manifest(&self) -> pharos_api::AdapterManifest { self.inner.manifest() }
            fn start_session(&mut self, r: StartSessionRequest) -> Result<pharos_agent_session::StartedSession, AdapterError> { self.inner.start_session(r) }
            fn native_commands(&self, _: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
                Some(vec![pharos_protocol::session_config::NativeSessionCommand { name: "compact".into(), description: String::new(), input_hint: None }])
            }
            fn send_prompt(&mut self, s: &str, p: &str, m: PromptMode) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.sends.fetch_add(1, Ordering::SeqCst); self.inner.send_prompt(s, p, m)
            }
            fn send_native_command(&mut self, s: &str, p: &str, m: PromptMode) -> Result<pharos_agent_session::StartedTurn, AdapterError> { self.send_prompt(s, p, m) }
            fn wait_turn(&mut self, s: &str, t: &str, d: Duration) -> Result<pharos_agent_session::TurnOutcome, AdapterError> { self.inner.wait_turn(s, t, d) }
            fn read_turns(&mut self, s: &str) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> { self.inner.read_turns(s) }
            fn interrupt(&mut self, s: &str) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> { self.inner.interrupt(s) }
            fn close(&mut self) {}
        }
        let dir = tempdir().unwrap();
        let sends = Arc::new(AtomicUsize::new(0));
        let service = AdapterSessionService::new(Box::new(Commands { inner: FakeAdapter::new("commands"), sends: sends.clone() }),
            pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "owner", "codex");
        let id = service.start_session("/tmp/ws", None).unwrap().session_id;
        let request = |text: &str, id: Option<&str>| SendSessionMessageRequest { text: text.into(), request_id: id.map(str::to_owned) };
        assert!(service.send_native_command(&id, request("/unknown", Some("unknown"))).is_err());
        assert!(service.send_native_command(&id, request("/compact", None)).is_err());
        assert_eq!(sends.load(Ordering::SeqCst), 0);
        assert!(service.send_native_command(&id, request("/compact argument", Some("once"))).is_ok());
        assert_eq!(sends.load(Ordering::SeqCst), 1);
        assert!(service.send_native_command(&id, request("/compact argument", Some("once"))).is_err());
        assert_eq!(sends.load(Ordering::SeqCst), 1);
        service.sessions.lock().unwrap().get_mut(&id).unwrap().summary.status = SessionActivityStatus::Stopped;
        assert!(service.send_native_command(&id, request("/compact", Some("stopped"))).is_err());
        assert_eq!(sends.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn native_command_pre_send_rejection_is_durably_not_dispatched() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct ChangingCatalog { inner: FakeAdapter, reads: AtomicUsize, sends: Arc<AtomicUsize>, mode: usize }
        impl SessionAdapter for ChangingCatalog {
            fn kind(&self) -> pharos_protocol::AdapterKind { self.inner.kind() }
            fn manifest(&self) -> pharos_api::AdapterManifest { self.inner.manifest() }
            fn start_session(&mut self, r: StartSessionRequest) -> Result<pharos_agent_session::StartedSession, AdapterError> { self.inner.start_session(r) }
            fn native_commands(&self, _: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
                let read = self.reads.fetch_add(1, Ordering::SeqCst);
                Some(if self.mode == 0 && read > 0 { vec![] } else { vec![pharos_protocol::session_config::NativeSessionCommand { name: "compact".into(), description: String::new(), input_hint: None }] })
            }
            fn send_prompt(&mut self, s: &str, p: &str, m: PromptMode) -> Result<pharos_agent_session::StartedTurn, AdapterError> { self.inner.send_prompt(s,p,m) }
            fn send_native_command(&mut self, _: &str, _: &str, _: PromptMode) -> Result<pharos_agent_session::StartedTurn, AdapterError> {
                self.sends.fetch_add(1, Ordering::SeqCst);
                Err(AdapterError::new("fixture failure").with_pre_send(self.mode == 1))
            }
            fn wait_turn(&mut self, s: &str, t: &str, d: Duration) -> Result<pharos_agent_session::TurnOutcome, AdapterError> { self.inner.wait_turn(s,t,d) }
            fn read_turns(&mut self, s: &str) -> Result<Vec<pharos_agent_session::TurnOutcome>, AdapterError> { self.inner.read_turns(s) }
            fn interrupt(&mut self, s: &str) -> Result<pharos_agent_session::InterruptOutcome, AdapterError> { self.inner.interrupt(s) }
            fn close(&mut self) {}
        }
        for mode in 0..3 {
            let dir = tempdir().unwrap();
            let store = Arc::new(LifecycleStore::open_node_path(&dir.path().join("node.sqlite")).unwrap());
            let sends = Arc::new(AtomicUsize::new(0));
            let service = AdapterSessionService::new(Box::new(ChangingCatalog { inner: FakeAdapter::new("commands"), reads: AtomicUsize::new(0), sends: sends.clone(), mode }),
                pharos_goals::open_goals_db(dir.path()).unwrap(), Arc::new(RecordingEventSink::new()), "owner", "codex").with_lifecycle_store(store.clone());
            let id = service.start_session("/tmp/ws", None).unwrap().session_id;
            let before = service.sessions.lock().unwrap().get(&id).unwrap().summary.status.clone();
            let req = SendSessionMessageRequest { text: "/compact".into(), request_id: Some("req".into()) };
            assert!(service.send_native_command(&id, req.clone()).is_err());
            let state = service.request_receipt(&id, "req").unwrap().unwrap().0;
            if mode < 2 {
                assert_eq!(state, "not_dispatched");
                assert_eq!(store.client_update_blockers().unwrap(), 0);
                assert!(!service.client_update_uncertain.load(Ordering::Acquire));
                assert_eq!(service.sessions.lock().unwrap().get(&id).unwrap().summary.status, before);
            } else {
                assert_eq!(state, "uncertain");
                assert!(service.client_update_uncertain.load(Ordering::Acquire));
                assert!(store.client_update_blockers().unwrap() > 0);
            }
            assert_eq!(sends.load(Ordering::SeqCst), if mode == 0 { 0 } else { 1 });
            assert!(service.send_native_command(&id, req).is_err());
            assert_eq!(sends.load(Ordering::SeqCst), if mode == 0 { 0 } else { 1 });
        }
    }

}
