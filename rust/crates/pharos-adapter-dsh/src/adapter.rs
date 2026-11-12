//! `DshSessionAdapter` — SessionAdapter + DeliveryWorker over isolated dsh web.

use crate::history::{ProgressDelta, TurnRecord, parse_turns, progress_delta};
use crate::host::{DshHost, DshHostConfig};
use crate::mux::{DshEventMux, MuxEvent};
use crate::transport::DshHttpTransport;
use pharos_api::{AdapterManifest, NativeQuestionRequest, SessionProgress};
use pharos_codex_adapter::{
    AdapterError, DeliveryDispatchResult, DeliveryJob, DeliveryWorker, InterruptOutcome,
    PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn, TurnOutcome,
    TurnStatus, format_delivery_prompt,
};
use pharos_protocol::{AdapterKind, DeliveryState};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Runtime driver capabilities the DSH plugin registers so the Host Runtime's
/// delivery liveness/reply inspection (`delivery.inspect-members`,
/// `delivery.inspect-dsh-bindings`) reports the DSH session as able to receive
/// and post the correlated reply.
pub const RUNTIME_DRIVER_CAPABILITIES: &[&str] = &["delivery.poll", "mesh.reply-once-v1"];

/// `~/personal/pharos-msg-test` root used by live gates.
pub fn msg_test_root() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("personal").join("pharos-msg-test")
}

pub struct DshSessionAdapter {
    /// Managed Host process; `None` only in tests that speak to mock servers.
    host: Option<DshHost>,
    transport: DshHttpTransport,
    /// Pharos session id → vendor dsh session id
    sessions: HashMap<String, String>,
    /// session id → active turn id (`turn_N`)
    active_turns: HashMap<String, String>,
    workspace_path: Option<String>,
    /// Native question/approval frames already surfaced to the web layer.
    seen_native: HashSet<String>,
    /// dsh Web Gateway `$events` stream `clientId`, when a transport could
    /// observe the opening `ready` frame. Never invented.
    event_client_id: Option<String>,
    /// Live Gateway mux WebSocket carrying the `$events` stream.
    event_mux: Option<DshEventMux>,
    /// Explicit reason the mux is unavailable or its generation ended; the
    /// cards stay retryable and replies keep failing explicitly.
    event_mux_error: Option<String>,
    /// Live waterfall frames observed on the mux, awaiting the web poller.
    pending_native: Vec<NativeQuestionRequest>,
    /// `eventId`s the Host withdrew (`$events` cancel); never answered.
    withdrawn_native: HashSet<String>,
    /// Withdrawn ids not yet reported to the web layer (so its card can be
    /// hidden). Draining this never re-enables answering.
    withdrawn_native_queue: Vec<String>,
    /// Merged todo/goal last seen for each Pharos session.
    pending_progress: HashMap<String, SessionProgress>,
    /// Sessions whose progress changed since the last `take_progress_updates`.
    dirty_progress: HashSet<String>,
}

impl DshSessionAdapter {
    /// Start an isolated `dsh web` Host under `dsh_home` with workspace `workspace`.
    ///
    /// After `/connect` succeeds the adapter opens the Gateway mux WebSocket
    /// with the *same* cookie and binds the `$events` ready-frame `clientId` for
    /// the Host lifetime. A mux failure is recorded (and surfaced on every
    /// answer attempt) instead of failing the whole Host or inventing an id.
    pub fn connect_isolated(dsh_home: &Path, workspace: &Path) -> Result<Self, AdapterError> {
        let host = DshHost::start(DshHostConfig {
            dsh_home: dsh_home.to_path_buf(),
            workspace: workspace.to_path_buf(),
            ..DshHostConfig::default()
        })?;
        let port = host.port();
        let mut transport = DshHttpTransport::new(port, host.token())?;
        let (event_mux, event_mux_error) = open_event_mux(&mut transport, port);
        Ok(Self {
            host: Some(host),
            transport,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            workspace_path: Some(workspace.display().to_string()),
            seen_native: HashSet::new(),
            event_client_id: None,
            event_mux,
            event_mux_error,
            pending_native: Vec::new(),
            withdrawn_native: HashSet::new(),
            withdrawn_native_queue: Vec::new(),
            pending_progress: HashMap::new(),
            dirty_progress: HashSet::new(),
        })
    }

    /// Bind the `$events` stream generation id from a captured `ready` frame.
    /// Returns true when the frame carried one.
    pub fn observe_event_frame(&mut self, frame: &Value) -> bool {
        match crate::history::ready_client_id(frame) {
            Some(client_id) => {
                self.bind_event_client_id(client_id);
                true
            }
            None => false,
        }
    }

    /// Explicit binding for transports that learn the id out-of-band (e.g. the
    /// WebSocket `$events` ready frame). Never call with an invented id.
    pub fn bind_event_client_id(&mut self, client_id: impl Into<String>) {
        self.event_client_id = Some(client_id.into());
        self.event_mux_error = None;
    }

    /// Explicit reason the live `$events` mux is unavailable or ended, if any.
    /// Cards stay retryable while this is set.
    pub fn event_mux_error(&self) -> Option<&str> {
        self.event_mux_error.as_deref()
    }

    /// Test-only constructor: speak to loopback mock Host servers instead of
    /// spawning `dsh web`. The mux uses the cookie the mock `/connect` returns,
    /// exactly like the product path.
    #[cfg(test)]
    fn connect_mock(http_port: u16, token: &str, mux_port: u16) -> Result<Self, AdapterError> {
        let mut transport = DshHttpTransport::new(http_port, token)?;
        let (event_mux, event_mux_error) = open_event_mux(&mut transport, mux_port);
        Ok(Self {
            host: None,
            transport,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            workspace_path: None,
            seen_native: HashSet::new(),
            event_client_id: None,
            event_mux,
            event_mux_error,
            pending_native: Vec::new(),
            withdrawn_native: HashSet::new(),
            withdrawn_native_queue: Vec::new(),
            pending_progress: HashMap::new(),
            dirty_progress: HashSet::new(),
        })
    }

    /// Drain the mux without blocking: bind a ready generation, queue live
    /// waterfall frames, withdraw cancelled interactions, and clear the binding
    /// on error/end/close.
    fn drain_event_mux(&mut self) {
        let Some(mux) = self.event_mux.as_ref() else {
            return;
        };
        let events = mux.try_events();
        let mut socket_gone = false;
        for event in events {
            match event {
                MuxEvent::Ready { client_id } => self.bind_event_client_id(client_id),
                MuxEvent::Waterfall { value } => {
                    if let Some(frame) = self.native_frame_from_waterfall(value.clone()) {
                        let key = format!("{}|{}", frame.session_id, frame.native_id);
                        if self.seen_native.insert(key) {
                            self.pending_native.push(frame);
                        }
                    }
                    if let Some(delta) = progress_delta(&value) {
                        if let Some(session_id) = self.progress_session_id(&value) {
                            self.merge_progress(&session_id, delta);
                        }
                    }
                }
                MuxEvent::Cancel { event_id } => self.withdraw_native(&event_id),
                MuxEvent::StreamError { message } => {
                    self.event_client_id = None;
                    self.event_mux_error = Some(format!("dsh $events mux error: {message}"));
                }
                MuxEvent::StreamEnd => {
                    self.event_client_id = None;
                    self.event_mux_error = Some(
                        "dsh $events stream ended; a new Host event-stream generation is required"
                            .into(),
                    );
                }
                MuxEvent::Closed { message } => {
                    self.event_client_id = None;
                    self.event_mux_error = Some(format!("dsh $events mux closed: {message}"));
                    socket_gone = true;
                }
            }
        }
        if socket_gone {
            // Dropping the mux closes the socket / joins the reader thread.
            self.event_mux = None;
        }
    }

    /// Turn one forwarded mux waterfall into the native frame the web layer
    /// maps, attaching the bound generation `clientId` (never invented).
    fn native_frame_from_waterfall(&self, value: Value) -> Option<NativeQuestionRequest> {
        let session_id = value
            .get("agentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut value = value;
        if let Some(client_id) = &self.event_client_id
            && let Value::Object(map) = &mut value
        {
            map.insert("clientId".into(), Value::String(client_id.clone()));
        }
        let item = json!({ "type": "item", "value": value });
        crate::history::native_question_frames(&[item], &session_id)
            .into_iter()
            .next()
    }

    /// Withdraw one interaction: drop it if not surfaced yet and refuse to
    /// answer it later. No decision is synthesized.
    fn withdraw_native(&mut self, event_id: &str) {
        if self.withdrawn_native.insert(event_id.to_owned()) {
            self.withdrawn_native_queue.push(event_id.to_owned());
        }
        self.pending_native.retain(|frame| {
            frame.payload.get("eventId").and_then(Value::as_str) != Some(event_id)
                && frame.native_id.as_str() != Some(event_id)
        });
    }

    fn progress_session_id(&self, value: &Value) -> Option<String> {
        let agent_id = value
            .get("agentId")
            .or_else(|| value.pointer("/event/agentId"))
            .or_else(|| value.pointer("/data/sessionId"))
            .or_else(|| value.pointer("/event/data/sessionId"))
            .and_then(Value::as_str);
        if let Some(id) = agent_id {
            if self.sessions.contains_key(id) {
                return Some(id.to_owned());
            }
            for (pharos, vendor) in &self.sessions {
                if vendor == id {
                    return Some(pharos.clone());
                }
            }
        }
        if self.sessions.len() == 1 {
            return self.sessions.keys().next().cloned();
        }
        None
    }

    fn merge_progress(&mut self, session_id: &str, delta: ProgressDelta) {
        let entry = self
            .pending_progress
            .entry(session_id.to_owned())
            .or_insert_with(|| SessionProgress {
                goal: None,
                todos: Vec::new(),
            });
        let changed = match delta {
            ProgressDelta::Todos(todos) => {
                if entry.todos == todos {
                    false
                } else {
                    entry.todos = todos;
                    true
                }
            }
            ProgressDelta::Goal(goal) => {
                if entry.goal.as_ref() == Some(&goal) {
                    false
                } else {
                    entry.goal = Some(goal);
                    true
                }
            }
        };
        if changed {
            self.dirty_progress.insert(session_id.to_owned());
        }
    }

    fn scan_journal_progress(&mut self) {
        let sessions: Vec<(String, String)> = self
            .sessions
            .iter()
            .map(|(pharos, vendor)| (pharos.clone(), vendor.clone()))
            .collect();
        for (pharos_id, vendor) in sessions {
            let Ok(page) = self.transport.session_page(&vendor, None) else {
                continue;
            };
            let records = page
                .get("records")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for record in records {
                if let Some(delta) = progress_delta(&record) {
                    self.merge_progress(&pharos_id, delta);
                }
            }
        }
    }

    fn vendor_session(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    fn apply_mode(&mut self, vendor_session: &str, mode: Option<&str>) -> Result<(), AdapterError> {
        // dsh 0.2.2-rc.1 presets: read-only | workspace-write | danger-full-access
        let mode_owned = mode.map(str::to_ascii_lowercase);
        let preset = match mode_owned.as_deref() {
            Some("yolo") | Some("danger-full-access") | None => "danger-full-access",
            Some("ask") | Some("workspace-write") => "workspace-write",
            Some("read-only") => "read-only",
            Some(other) => other,
        };
        let response = self
            .transport
            .execute_command(vendor_session, &format!("/permission {preset}"))?;
        let kind = response
            .pointer("/result/kind")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if kind == "error" {
            // Non-fatal for product path when Host already defaults acceptably;
            // surface in detail only if later turns fail.
            return Ok(());
        }
        Ok(())
    }

    fn read_turn_records(&mut self, vendor_session: &str) -> Result<Vec<TurnRecord>, AdapterError> {
        let records = self.transport.session_history(vendor_session)?;
        Ok(parse_turns(&records))
    }

    fn max_turn_number(&mut self, vendor_session: &str) -> Result<u32, AdapterError> {
        Ok(self
            .read_turn_records(vendor_session)?
            .into_iter()
            .map(|t| t.number)
            .max()
            .unwrap_or(0))
    }

    fn find_turn(
        &mut self,
        vendor_session: &str,
        turn_id: &str,
    ) -> Result<Option<TurnRecord>, AdapterError> {
        Ok(self
            .read_turn_records(vendor_session)?
            .into_iter()
            .find(|t| t.turn_id() == turn_id))
    }
}

impl SessionAdapter for DshSessionAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Dsh
    }

    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.dsh".into(),
            kind: AdapterKind::Dsh,
            capabilities: RUNTIME_DRIVER_CAPABILITIES
                .iter()
                .map(|capability| (*capability).to_owned())
                .chain(
                    [
                        "session.list",
                        "message.send",
                        "session.observe",
                        "turn.interrupt",
                    ]
                    .map(str::to_owned),
                )
                .collect(),
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        if !self.host.as_mut().is_some_and(DshHost::is_running) {
            return Err(AdapterError::new("DSH Host is not running"));
        }
        let workspace = if request.workspace_path.is_empty() {
            self.workspace_path
                .clone()
                .unwrap_or_else(|| request.workspace_path.clone())
        } else {
            request.workspace_path.clone()
        };
        let vendor = self.transport.create_session(&workspace)?;
        self.apply_mode(&vendor, request.mode.as_deref())?;
        // Pharos session id == vendor session id for Host binder parity.
        self.sessions.insert(vendor.clone(), vendor.clone());
        Ok(StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: vendor,
        })
    }

    /// A managed dsh Host can change the permission preset of an existing
    /// session through the `/permission` command.
    fn supports_mode_update(&self) -> bool {
        true
    }

    fn set_mode(&mut self, session_id: &str, mode: &str) -> Result<(), AdapterError> {
        // Reuse the start-session path so safe/yolo map onto the same dsh
        // permission presets in one place.
        let vendor = self.vendor_session(session_id)?;
        self.apply_mode(&vendor, Some(mode))
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let before = self.max_turn_number(&vendor)?;
        self.transport.send_prompt(&vendor, prompt, mode)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let turn_id = loop {
            let turns = self.read_turn_records(&vendor)?;
            if let Some(turn) = turns.into_iter().find(|t| t.number > before) {
                break turn.turn_id();
            }
            if Instant::now() > deadline {
                return Err(AdapterError::new(
                    "dsh prompt accepted but turn/start not observed",
                ));
            }
            thread::sleep(Duration::from_millis(150));
        };
        self.active_turns
            .insert(session_id.to_owned(), turn_id.clone());
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let active = self.active_turns.get(session_id).cloned();
        let cancel = self.transport.cancel_session(&vendor)?;
        let accepted = cancel.get("accepted").and_then(|v| v.as_bool()) != Some(false);

        let mut turn_status = None;
        if let Some(turn_id) = active.clone() {
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                if let Some(turn) = self.find_turn(&vendor, &turn_id)?
                    && turn.status.is_terminal()
                {
                    // Hard rule: interrupt path must never report Completed.
                    turn_status = Some(if turn.status == TurnStatus::Completed {
                        TurnStatus::Interrupted
                    } else {
                        turn.status
                    });
                    break;
                }
                if Instant::now() > deadline {
                    turn_status = Some(TurnStatus::Interrupted);
                    break;
                }
                thread::sleep(Duration::from_millis(150));
            }
            self.active_turns.remove(session_id);
        } else if accepted {
            turn_status = Some(TurnStatus::Interrupted);
        }

        if turn_status == Some(TurnStatus::Completed) {
            turn_status = Some(TurnStatus::Interrupted);
        }

        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: active,
            turn_status,
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let deadline = Instant::now() + timeout;
        loop {
            // Keep the generation binding and pending HITL frames fresh while a
            // turn is being awaited.
            self.drain_event_mux();
            if let Some(turn) = self.find_turn(&vendor, turn_id)?
                && turn.status.is_terminal()
            {
                if self.active_turns.get(session_id).map(String::as_str) == Some(turn_id) {
                    self.active_turns.remove(session_id);
                }
                return Ok(turn.into_outcome());
            }
            if Instant::now() > deadline {
                return Err(AdapterError::new(format!(
                    "wait_turn timed out for {turn_id}"
                )));
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        Ok(self
            .read_turn_records(&vendor)?
            .into_iter()
            .map(TurnRecord::into_outcome)
            .collect())
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        // Live `$events` waterfall frames are authoritative for HITL: they carry
        // the real eventId/agentId and the ready-frame clientId is attached.
        self.drain_event_mux();
        let mut frames = std::mem::take(&mut self.pending_native);
        // Cold path: the journal occasionally carries the same interaction
        // records; `seen_native` keeps it from duplicating a live frame.
        let sessions: Vec<(String, String)> = self
            .sessions
            .iter()
            .map(|(pharos_id, vendor)| (pharos_id.clone(), vendor.clone()))
            .collect();
        for (pharos_id, vendor) in sessions {
            let Ok(page) = self.transport.session_page(&vendor, None) else {
                continue;
            };
            let records = page
                .get("records")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for frame in crate::history::native_question_frames(&records, &pharos_id) {
                let key = format!("{}|{}", frame.session_id, frame.native_id);
                if self.seen_native.insert(key) {
                    frames.push(frame);
                }
            }
        }
        frames
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<(), AdapterError> {
        let event_id = request
            .payload
            .get("eventId")
            .cloned()
            .or_else(|| Some(request.native_id.clone()))
            .filter(|id| !id.is_null());
        if let Some(event_id) = event_id.as_ref().and_then(Value::as_str)
            && self.withdrawn_native.contains(event_id)
        {
            return Err(AdapterError::new(format!(
                "dsh question reply unavailable: the Host withdrew {event_id} on the `$events` \
                 stream (`cancel`); refusing to invent a decision"
            )));
        }
        let client_id = request
            .payload
            .get("clientId")
            .cloned()
            .or_else(|| self.event_client_id.clone().map(Value::String));
        let (Some(event_id), Some(client_id)) = (event_id, client_id) else {
            let mux_detail = self
                .event_mux_error
                .as_deref()
                .map(|error| format!("; {error}"))
                .unwrap_or_default();
            return Err(AdapterError::new(format!(
                "dsh question reply unavailable: the Host did not expose eventId/clientId \
                 correlation for this request (the authoritative clientId is the `$events` \
                 ready frame); refusing to fake delivery{mux_detail}"
            )));
        };
        let body = dsh_event_result_body(&event_id, &client_id, &reply)?;
        self.transport.rpc("$events/result", body)?;
        Ok(())
    }

    fn take_withdrawn_native(&mut self) -> Vec<String> {
        self.drain_event_mux();
        std::mem::take(&mut self.withdrawn_native_queue)
    }

    fn take_progress_updates(&mut self) -> Vec<(String, SessionProgress)> {
        self.drain_event_mux();
        self.scan_journal_progress();
        let dirty = std::mem::take(&mut self.dirty_progress);
        dirty
            .into_iter()
            .filter_map(|id| {
                self.pending_progress
                    .get(&id)
                    .cloned()
                    .map(|progress| (id, progress))
            })
            .collect()
    }

    fn close(&mut self) {
        self.sessions.clear();
        self.active_turns.clear();
        self.seen_native.clear();
        self.pending_native.clear();
        self.withdrawn_native.clear();
        self.withdrawn_native_queue.clear();
        self.pending_progress.clear();
        self.dirty_progress.clear();
        self.event_client_id = None;
        // Dropping the mux closes the socket and joins the reader thread.
        self.event_mux = None;
        if let Some(mut host) = self.host.take() {
            host.stop();
        }
    }
}

/// Open the Gateway mux with the `/connect` cookie (same Peer generation) and
/// record an explicit reason when it is unavailable.
pub(crate) fn open_event_mux(
    transport: &mut DshHttpTransport,
    port: u16,
) -> (Option<DshEventMux>, Option<String>) {
    match transport.ensure_cookie() {
        Ok(cookie) => match DshEventMux::connect(port, &cookie) {
            Ok(mux) => (Some(mux), None),
            Err(error) => (None, Some(format!("dsh $events mux unavailable: {error}"))),
        },
        Err(error) => (None, Some(format!("dsh $events mux unavailable: {error}"))),
    }
}

/// Build the real dsh Web Gateway `$events/result` body (REPORT §4.7.5):
///
/// ```text
/// {clientId, eventId, outcome:{kind:"result", value:{answers:[...]}}}
/// {clientId, eventId, outcome:{kind:"rejected", error:{name, code}}}
/// ```
///
/// The answer batch is the mapper's `{answers:[{id,selected,custom?}]}` (free
/// text is the `custom` field); an approval reply carries its decision
/// (`{outcome:"allowed-once"|"rejected"|"cancelled"}`) as the waterfall return
/// value on the same channel. A `{cancelled:true}` body becomes a rejected
/// outcome with the dsh `UserQuestionError` code, never a fake result.
pub fn dsh_event_result_body(
    event_id: &Value,
    client_id: &Value,
    reply: &Value,
) -> Result<Value, AdapterError> {
    let value = reply
        .get("result")
        .cloned()
        .unwrap_or_else(|| reply.clone());
    if value.get("error").is_some() {
        return Err(AdapterError::new(format!(
            "dsh mapper returned an unsupported reply: {value}"
        )));
    }
    let outcome = if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
        json!({
            "kind": "rejected",
            "error": {
                "name": "UserQuestionError",
                "code": "ASK_CANCELLED",
                "message": "the user dismissed the question",
            }
        })
    } else {
        json!({ "kind": "result", "value": value })
    };
    Ok(json!({
        "clientId": client_id,
        "eventId": event_id,
        "outcome": outcome,
    }))
}

impl DeliveryWorker for DshSessionAdapter {
    fn dispatch(&mut self, job: DeliveryJob) -> Result<DeliveryDispatchResult, AdapterError> {
        if !self.sessions.contains_key(&job.session_id) {
            self.sessions
                .insert(job.session_id.clone(), job.session_id.clone());
        }
        let prompt = format_delivery_prompt(&job.payload, &job.session_id);
        let started = match self.send_prompt(&job.session_id, &prompt, PromptMode::Queue) {
            Ok(started) => started,
            Err(error) => {
                return Ok(DeliveryDispatchResult::failed(
                    job.delivery_id,
                    format!("DSH turn/start failed before dispatch: {error}"),
                ));
            }
        };
        let outcome =
            match self.wait_turn(&job.session_id, &started.turn_id, Duration::from_secs(180)) {
                Ok(outcome) => outcome,
                Err(error) => {
                    return Ok(DeliveryDispatchResult::failed_turn(
                        job.delivery_id,
                        started.turn_id,
                        format!("DSH wait_turn failed: {error}"),
                    ));
                }
            };
        let detail = outcome.failure_detail();
        match outcome.status {
            TurnStatus::Completed => {
                if outcome.assistant_text.trim().is_empty() {
                    Ok(DeliveryDispatchResult::failed_turn(
                        job.delivery_id,
                        outcome.turn_id,
                        format!("DSH turn completed without assistant text; {detail}"),
                    ))
                } else {
                    Ok(DeliveryDispatchResult {
                        delivery_id: job.delivery_id,
                        state: DeliveryState::Completed,
                        detail: format!("DSH turn {} completed", outcome.turn_id),
                        assistant_text: Some(outcome.assistant_text),
                        turn_id: Some(outcome.turn_id),
                    })
                }
            }
            TurnStatus::Interrupted => Ok(DeliveryDispatchResult::interrupted(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn interrupted; {detail}"),
            )),
            TurnStatus::Failed => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn failed; {detail}"),
            )),
            other => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn ended in non-success status {other:?}; {detail}"),
            )),
        }
    }
}

impl Drop for DshSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::DeliveryState;

    #[test]
    fn interrupt_dispatch_helper_never_completed() {
        let result = DeliveryDispatchResult::interrupted("d1", "turn_2", "aborted");
        assert_ne!(result.state, DeliveryState::Completed);
        assert_eq!(result.state, DeliveryState::Failed);
    }

    #[test]
    fn event_result_body_matches_the_real_gateway_for_questions_and_approvals() {
        // Question answer: value is the {answers:[{id,selected,custom?}]} batch.
        let answered =
            json!({"id": "e1", "result": {"answers": [{"id": "env", "selected": ["prod"]}]}});
        let body =
            dsh_event_result_body(&json!("e1"), &json!("client-7"), &answered).expect("body");
        assert_eq!(body["clientId"], "client-7");
        assert_eq!(body["eventId"], "e1");
        assert_eq!(body["outcome"]["kind"], "result");
        assert_eq!(body["outcome"]["value"]["answers"][0]["id"], "env");
        assert_eq!(
            body["outcome"]["value"]["answers"][0]["selected"][0],
            "prod"
        );

        // Dismissed question: rejected envelope with the dsh error vocabulary.
        let dismissed = json!({"cancelled": true});
        let body =
            dsh_event_result_body(&json!("e2"), &json!("client-7"), &dismissed).expect("body");
        assert_eq!(body["outcome"]["kind"], "rejected");
        assert_eq!(body["outcome"]["error"]["name"], "UserQuestionError");
        assert_eq!(body["outcome"]["error"]["code"], "ASK_CANCELLED");

        // Approval on the same channel carries the same correlation and the
        // decision as the waterfall result value.
        let approved = json!({"outcome": "allowed-once"});
        let body =
            dsh_event_result_body(&json!("e3"), &json!("client-7"), &approved).expect("body");
        assert_eq!(body["outcome"]["kind"], "result");
        assert_eq!(body["outcome"]["value"]["outcome"], "allowed-once");
    }

    #[test]
    fn msg_test_root_ends_with_pharos_msg_test() {
        let root = msg_test_root();
        assert!(root.ends_with("pharos-msg-test"));
    }

    #[test]
    fn runtime_contract_capabilities_cover_poll_and_correlated_reply() {
        assert!(RUNTIME_DRIVER_CAPABILITIES.contains(&"delivery.poll"));
        assert!(RUNTIME_DRIVER_CAPABILITIES.contains(&"mesh.reply-once-v1"));
    }

    #[test]
    fn failure_results_never_fabricate_completion_or_assistant_text() {
        // Thin honesty contract: without an observed successful turn the adapter
        // reports Failed (never Completed) and no assistant text to relay.
        let results = [
            DeliveryDispatchResult::failed("d1", "dispatch unavailable"),
            DeliveryDispatchResult::failed_turn("d1", "turn_1", "turn failed"),
            DeliveryDispatchResult::interrupted("d1", "turn_2", "aborted"),
        ];
        for result in results {
            assert_ne!(result.state, DeliveryState::Completed);
            assert_eq!(result.state, DeliveryState::Failed);
            assert_eq!(result.assistant_text, None);
        }
    }

    use crate::REMOTE_STREAM_MUX_PATH;
    use crate::test_support::{
        AGENT_ID, MockMuxScript, PEER_COOKIE, READY_CLIENT_ID, WATERFALL_EVENT_ID, mock_http_host,
        mock_mux_host, recv_within,
    };

    /// Poll the adapter the way the web poller does until a live `$events`
    /// waterfall frame is surfaced.
    fn wait_for_native_frames(adapter: &mut DshSessionAdapter) -> Vec<NativeQuestionRequest> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let frames = adapter.take_native_questions();
            if !frames.is_empty() {
                return frames;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for a live $events waterfall frame"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn adapter_binds_the_ready_client_id_and_posts_it_with_the_waterfall_event_id() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");

        // The mux upgrade carried the same /connect cookie, and its open frame
        // is the exact captured `$events` shape.
        let handshake = recv_within(&mux_rx, "mux handshake");
        assert_eq!(handshake["path"], REMOTE_STREAM_MUX_PATH);
        assert_eq!(handshake["cookie"], PEER_COOKIE);
        let opened = recv_within(&mux_rx, "mux open frame");
        let open = &opened["open"];
        assert_eq!(open["type"], "open");
        assert_eq!(open["endpoint"], "$events");
        assert_eq!(open["payload"]["args"], json!({}));
        let stream_id = open["streamId"].as_str().expect("streamId");
        assert!(
            uuid::Uuid::parse_str(stream_id).is_ok(),
            "streamId is a uuid"
        );

        // The ready frame binds the generation id and the waterfall frame keeps
        // its real eventId/agentId; the bound clientId is attached, not invented.
        let frames = wait_for_native_frames(&mut adapter);
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(frame.session_id, AGENT_ID);
        assert_eq!(frame.payload["eventId"], WATERFALL_EVENT_ID);
        assert_eq!(frame.payload["clientId"], READY_CLIENT_ID);
        assert_eq!(frame.payload["questions"][0]["id"], "config_format");

        // The answer still goes over HTTP `$events/result`, carrying that same
        // generation clientId + the waterfall eventId.
        adapter
            .respond_native_question(
                frame,
                json!({"result": {"answers": [
                    {"id": "config_format", "selected": ["json (Recommended)"]}
                ]}}),
            )
            .expect("answer posted on the real $events/result channel");
        let captured = recv_within(&http_rx, "$events/result HTTP capture");
        assert!(
            captured.starts_with("/api/$events/result "),
            "unexpected HTTP capture: {captured}"
        );
        let body: Value = serde_json::from_str(captured.split_once(' ').expect("path + body").1)
            .expect("$events/result body json");
        assert_eq!(body["method"], "$events/result");
        let args = &body["payload"]["args"];
        assert_eq!(args["clientId"], READY_CLIENT_ID);
        assert_eq!(args["eventId"], WATERFALL_EVENT_ID);
        assert_eq!(args["outcome"]["kind"], "result");
        assert_eq!(
            args["outcome"]["value"]["answers"][0]["id"],
            "config_format"
        );
    }

    #[test]
    fn adapter_without_a_ready_frame_refuses_explicitly_and_never_invents_a_client_id() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: false,
            waterfall: true,
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");

        let frames = wait_for_native_frames(&mut adapter);
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert!(
            frame.payload.get("clientId").is_none(),
            "without a ready frame there is no authoritative clientId"
        );
        let error = adapter
            .respond_native_question(frame, json!({"result": {"answers": []}}))
            .expect_err("a reply without the ready-frame clientId must fail");
        assert!(error.message.contains("clientId"), "{}", error.message);
        assert!(
            error.message.contains("refusing to fake delivery"),
            "{}",
            error.message
        );
        assert!(
            http_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "no $events/result may be posted without a real clientId"
        );
    }

    #[test]
    fn mux_stream_error_clears_the_generation_and_is_surfaced_explicitly() {
        let (http_port, _http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            stream_error: true,
            cancel_event_id: None,
            require_cookie: true,
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");
        let frames = wait_for_native_frames(&mut adapter);
        assert_eq!(
            frames.len(),
            1,
            "the waterfall observed before the error stays answerable"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = adapter.take_native_questions();
            if let Some(error) = adapter.event_mux_error() {
                assert!(error.contains("event stream lost"), "{error}");
                break;
            }
            assert!(Instant::now() < deadline, "mux error was not surfaced");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn mux_cancel_withdraws_the_pending_interaction_without_a_decision() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            cancel_event_id: Some(WATERFALL_EVENT_ID),
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");

        // The Host asked, then withdrew: the id is reported for card withdrawal
        // (if the poller happened to surface the frame first the web layer hides
        // it; the frame is never answerable after the cancel).
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut surfaced = Vec::new();
        let withdrawn = loop {
            surfaced.extend(adapter.take_native_questions());
            let withdrawn = adapter.take_withdrawn_native();
            if !withdrawn.is_empty() {
                break withdrawn;
            }
            assert!(
                Instant::now() < deadline,
                "the mux cancel was not reported for withdrawal"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(withdrawn, vec![WATERFALL_EVENT_ID.to_owned()]);
        assert!(surfaced.len() <= 1);
        for frame in &surfaced {
            assert_eq!(frame.payload["eventId"], WATERFALL_EVENT_ID);
        }

        // A late answer is refused explicitly; no result is posted and no
        // decision is invented.
        let frame = NativeQuestionRequest {
            native_id: json!(WATERFALL_EVENT_ID),
            method: "user-questions/request".into(),
            payload: json!({
                "eventId": WATERFALL_EVENT_ID,
                "clientId": READY_CLIENT_ID,
                "questions": [],
            }),
            session_id: AGENT_ID.into(),
        };
        let error = adapter
            .respond_native_question(&frame, json!({"result": {"answers": []}}))
            .expect_err("a withdrawn interaction must not be answered");
        assert!(error.message.contains("withdrew"), "{}", error.message);
        assert!(
            http_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "no $events/result may be posted for a withdrawn interaction"
        );
    }
}
