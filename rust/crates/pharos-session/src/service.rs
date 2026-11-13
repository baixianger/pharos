//! Session service consuming `dyn SessionAdapter`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use pharos_api::{
    CanonicalTurn, ClientEvent, NativeQuestionRequest, ResolveApprovalRequest,
    SendSessionMessageRequest, SessionActivityStatus, SessionProgress, SessionSummary,
    SteerSessionRequest, TurnPart, TurnStatus,
};
use pharos_codex_adapter::{
    AdapterError, PromptMode, SessionAdapter, StartSessionRequest, TurnStatus as AdapterTurnStatus,
};
use pharos_goals::GoalsStore;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::SessionError;
use crate::events::{
    EventSink, emit_progress, emit_session_updated, emit_turn_completed, emit_turn_started,
};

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

    /// Provider todo/goal activity observed since the last poll. Default: none.
    fn take_progress_updates(&self) -> Result<Vec<(String, SessionProgress)>, SessionError> {
        Ok(Vec::new())
    }
}

struct SessionRecord {
    summary: SessionSummary,
    #[allow(dead_code)]
    vendor_thread_id: String,
    turns: Vec<CanonicalTurn>,
}

/// Concrete service: `Mutex<Box<dyn SessionAdapter>>` + goals store + event sink.
pub struct AdapterSessionService {
    adapter: Mutex<Box<dyn SessionAdapter>>,
    sessions: Mutex<HashMap<String, SessionRecord>>,
    goals: Mutex<GoalsStore>,
    events: std::sync::Arc<dyn EventSink>,
    machine_id: String,
    agent_type: String,
}

impl AdapterSessionService {
    pub fn new(
        adapter: Box<dyn SessionAdapter>,
        goals: GoalsStore,
        events: std::sync::Arc<dyn EventSink>,
        machine_id: impl Into<String>,
        agent_type: impl Into<String>,
    ) -> Self {
        Self {
            adapter: Mutex::new(adapter),
            sessions: Mutex::new(HashMap::new()),
            goals: Mutex::new(goals),
            events,
            machine_id: machine_id.into(),
            agent_type: agent_type.into(),
        }
    }

    /// Wait for a turn in short slices, releasing the adapter lock between
    /// slices. That lets the web layer drain deferred question frames and write
    /// answers on the same provider connection while the turn is in flight.
    ///
    /// After every slice, an adapter that can observe its provider's journal
    /// (see [`pharos_codex_adapter::SessionAdapter::peek_turn`]) is asked for the
    /// parse-so-far view of the running turn; a changed part list is streamed to
    /// the web layer as an honest [`ClientEvent::TurnUpdated`] preview at that
    /// polling granularity (never a fabricated terminal state).
    fn wait_turn_yielding(
        &self,
        session_id: &str,
        turn_id: &str,
        user_text: &str,
    ) -> Result<pharos_codex_adapter::TurnOutcome, SessionError> {
        const TOTAL: Duration = Duration::from_secs(180);
        const SLICE: Duration = Duration::from_millis(250);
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
        let created_at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        let mut waited = Duration::ZERO;
        let mut streamed_parts: Vec<TurnPart> = Vec::new();
        let mut streamed_any = false;
        loop {
            let (result, peeked) = {
                let mut adapter = self
                    .adapter
                    .lock()
                    .map_err(|_| SessionError::new("adapter lock"))?;
                let result = adapter.wait_turn(session_id, turn_id, SLICE);
                let timed_out = match &result {
                    Ok(_) => false,
                    Err(error) => adapter_wait_timed_out(error),
                };
                let peeked = if timed_out {
                    adapter.peek_turn(session_id)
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
                            session_id: session_id.to_owned(),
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
                    waited += SLICE;
                    if waited >= TOTAL {
                        return Err(SessionError::Adapter(format!(
                            "turn wait timed out after {TOTAL:?}: {error}"
                        )));
                    }
                }
                Err(error) => return Err(SessionError::Adapter(error.to_string())),
            }
        }
    }

    /// True when the configured adapter can change a session's mode
    /// mid-session. A poisoned lock degrades to read-only rather than claiming
    /// a writable control the service cannot use.
    pub fn supports_mode_update(&self) -> bool {
        match self.adapter.lock() {
            Ok(adapter) => adapter.supports_mode_update(),
            Err(_) => false,
        }
    }

    /// Change a session's mode on the adapter's real provider channel.
    ///
    /// Never fakes success: an adapter without a mid-session mode channel
    /// returns its explicit error as [`SessionError::Adapter`].
    pub fn set_session_mode(&self, session_id: &str, mode: &str) -> Result<(), SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        adapter
            .set_mode(session_id, mode)
            .map_err(|error| SessionError::Adapter(error.to_string()))
    }

    /// Drain right-panel surface-ingestion items observed by the adapter
    /// (REPORT §9 Phase 3). The HTTP layer applies them to its `SurfaceHub`;
    /// this service stays transport-only and never fabricates section data.
    pub fn take_surface_ingest(&self) -> Result<Vec<pharos_api::SurfaceIngestItem>, SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        Ok(adapter.take_surface_ingest())
    }
}

/// A short-timeout read is the adapters' only "not finished yet" signal; any
/// other error must fail the turn instead of being retried.
fn adapter_wait_timed_out(error: &AdapterError) -> bool {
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

impl SessionService for AdapterSessionService {
    fn list_sessions(&self) -> Result<Vec<SessionSummary>, SessionError> {
        let guard = self
            .sessions
            .lock()
            .map_err(|_| SessionError::new("sessions lock"))?;
        Ok(guard.values().map(|r| r.summary.clone()).collect())
    }

    fn get_session(&self, session_id: &str) -> Result<SessionSummary, SessionError> {
        let guard = self
            .sessions
            .lock()
            .map_err(|_| SessionError::new("sessions lock"))?;
        guard
            .get(session_id)
            .map(|r| r.summary.clone())
            .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))
    }

    fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, SessionError> {
        let guard = self
            .sessions
            .lock()
            .map_err(|_| SessionError::new("sessions lock"))?;
        guard
            .get(session_id)
            .map(|r| r.turns.clone())
            .ok_or_else(|| SessionError::new(format!("session not found: {session_id}")))
    }

    fn start_session(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
    ) -> Result<SessionSummary, SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: workspace_path.to_owned(),
                model: None,
                mode: mode.map(str::to_owned),
            })
            .map_err(|e| SessionError::Adapter(e.to_string()))?;
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        let summary = SessionSummary {
            session_id: started.session_id.clone(),
            machine_id: self.machine_id.clone(),
            agent_type: self.agent_type.clone(),
            workspace_path: workspace_path.to_owned(),
            title: format!("{} session", self.agent_type),
            status: SessionActivityStatus::Idle,
            latest_message_preview: None,
            updated_at: now,
            avatar_seed: started.session_id.clone(),
            inventory_stale: None,
            connection_route: Some("local".into()),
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
                    turns: Vec::new(),
                },
            );
        }
        emit_session_updated(self.events.as_ref(), summary.clone());
        Ok(summary)
    }

    fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, SessionError> {
        // Do not hold the adapter lock across the whole turn: a provider can
        // ask a question mid-turn, and the web layer must be able to poll that
        // frame and deliver the human's answer while the turn is still open.
        let started = {
            let mut adapter = self
                .adapter
                .lock()
                .map_err(|_| SessionError::new("adapter lock"))?;
            adapter
                .send_prompt(session_id, &request.text, PromptMode::Queue)
                .map_err(|e| SessionError::Adapter(e.to_string()))?
        };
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
        emit_turn_started(self.events.as_ref(), turn.clone());

        let outcome = self.wait_turn_yielding(session_id, &started.turn_id, &request.text)?;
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
        turn.completed_at = Some(
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_else(|_| now.clone()),
        );
        // Final parts replace the streamed preview. `outcome.parts` is the
        // provider's transcript order; a provider that already reports the
        // turn's user message must not get a duplicate one prepended.
        turn.parts = compose_turn_parts(&request.text, &outcome.parts);
        if !outcome.assistant_text.trim().is_empty() {
            turn.assistant_text = vec![outcome.assistant_text];
        }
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
                    TurnStatus::Completed => SessionActivityStatus::Idle,
                    TurnStatus::Failed | TurnStatus::Cancelled => SessionActivityStatus::Stopped,
                };
                rec.summary.updated_at = turn.completed_at.clone().unwrap_or(now);
                if let Some(preview) = turn.assistant_text.first() {
                    rec.summary.latest_message_preview = Some(preview.clone());
                }
                emit_session_updated(self.events.as_ref(), rec.summary.clone());
            }
        }
        emit_turn_completed(self.events.as_ref(), turn.clone());
        Ok(turn)
    }

    fn steer(&self, session_id: &str, request: SteerSessionRequest) -> Result<(), SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        adapter
            .send_prompt(session_id, &request.text, PromptMode::Steer)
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
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        Ok(adapter.take_native_questions())
    }

    fn take_withdrawn_native(&self) -> Result<Vec<String>, SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        Ok(adapter.take_withdrawn_native())
    }

    fn respond_native_question(
        &self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
        adapter
            .respond_native_question(request, reply)
            .map_err(|error| SessionError::Adapter(error.to_string()))
    }

    fn take_progress_updates(&self) -> Result<Vec<(String, SessionProgress)>, SessionError> {
        let mut adapter = self
            .adapter
            .lock()
            .map_err(|_| SessionError::new("adapter lock"))?;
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
}

fn map_turn_status(status: AdapterTurnStatus) -> TurnStatus {
    match status {
        AdapterTurnStatus::InProgress => TurnStatus::InProgress,
        AdapterTurnStatus::Completed => TurnStatus::Completed,
        AdapterTurnStatus::Failed => TurnStatus::Failed,
        AdapterTurnStatus::Interrupted => TurnStatus::Cancelled,
        AdapterTurnStatus::Unknown => TurnStatus::Failed,
    }
}

/// Tiny fake adapter for unit tests (no live Codex).
#[cfg(test)]
pub mod testutil {
    use super::*;
    use pharos_api::{AdapterManifest, TurnPart};
    use pharos_codex_adapter::{
        AdapterError, InterruptOutcome, StartedSession, StartedTurn, TurnOutcome,
    };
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
    use super::*;
    use crate::events::RecordingEventSink;
    use pharos_api::{SessionGoal, SessionTodo, TodoStatus};
    use std::sync::Arc;
    use tempfile::tempdir;
    use testutil::FakeAdapter;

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
        let service = AdapterSessionService::new(
            Box::new(adapter),
            goals,
            sink.clone(),
            "mac-air",
            "codex",
        );
        service.start_session("/tmp/pharos-fake-ws", Some("yolo")).unwrap();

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
                TurnPart::UserText {
                    text: "hi".into()
                },
                TurnPart::Step { step: 1 },
            ]
        );
        assert_eq!(
            compose_turn_parts("hi", &[]),
            vec![TurnPart::UserText {
                text: "hi".into()
            }]
        );
        // A provider transcript that already starts with the same prompt is
        // not duplicated (dsh journals the real user/message).
        assert_eq!(
            compose_turn_parts(
                "hi",
                &[
                    TurnPart::UserText {
                        text: "hi".into()
                    },
                    TurnPart::Step { step: 1 },
                ],
            ),
            vec![
                TurnPart::UserText {
                    text: "hi".into()
                },
                TurnPart::Step { step: 1 },
            ]
        );
    }
}
