use crate::delivery::{
    DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt,
};
use crate::error::AdapterError;
use crate::resolve::resolve_codex_executable;
use crate::session::{
    InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn,
    TurnOutcome, TurnStatus,
};
use crate::surface_ingest::CodexSurfaceAccumulator;
use crate::transport::{AppServerTransport, CodexTransport, DaemonProxyAppServer, StdioAppServer};
use pharos_api::{AdapterManifest, SurfaceAdapterKind, SurfaceIngestItem};
use pharos_protocol::AdapterKind;
use pharos_protocol::session_surface::{SurfaceEvent, SurfaceSectionEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Codex CLI App Server session + delivery adapter (S5a).
pub struct CodexSessionAdapter {
    transport: CodexTransport,
    /// Pharos session id → vendor thread id
    sessions: HashMap<String, String>,
    /// session id → active turn id
    active_turns: HashMap<String, String>,
    /// Right-panel ingest items buffered for the session layer, drained by
    /// `take_surface_ingest`. Bounded so a stalled consumer cannot grow it forever.
    surface_items: VecDeque<SurfaceIngestItem>,
    /// Per-session codex surface accumulators (section state across polls).
    surface_state: HashMap<String, CodexSurfaceAccumulator>,
    /// Fingerprints of the last ingested `thread` JSON per session, so the
    /// 400 ms `wait_turn` poll does not re-project an unchanged thread.
    surface_thread_fingerprints: HashMap<String, String>,
}

/// Bounded surface-ingest item buffer drained by the session layer.
const MAX_SURFACE_INGEST_ITEMS: usize = 4_096;

/// Largest image bytes the adapter will read from the host for an image item.
const MAX_SURFACE_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

impl CodexSessionAdapter {
    pub fn connect_stdio() -> Result<Self, AdapterError> {
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        Self::connect_stdio_executable(&executable)
    }

    pub fn connect_stdio_executable(executable: &Path) -> Result<Self, AdapterError> {
        let transport = StdioAppServer::connect(executable)?;
        Ok(Self {
            transport: CodexTransport::Stdio(transport),
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
        })
    }

    /// Isolated CODEX_HOME under `pharos-msg-test` (auth/config seeded, no secrets logged).
    pub fn connect_stdio_isolated(codex_home: &Path) -> Result<Self, AdapterError> {
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        let transport = StdioAppServer::connect_isolated(&executable, codex_home)?;
        Ok(Self {
            transport: CodexTransport::Stdio(transport),
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
        })
    }

    pub fn connect_daemon_proxy() -> Result<Self, AdapterError> {
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        let transport = DaemonProxyAppServer::connect(&executable)?;
        Ok(Self {
            transport: CodexTransport::DaemonProxy(transport),
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
        })
    }

    /// Build an adapter over an arbitrary transport (recorded/fake in tests).
    pub fn from_transport(transport: CodexTransport) -> Self {
        Self {
            transport,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
        }
    }

    /// Underlying transport (test assertions only; no live I/O on `Recorded`).
    pub fn transport(&self) -> &CodexTransport {
        &self.transport
    }

    pub fn raw_request(
        &mut self,
        id: Value,
        method: &str,
        params: Value,
    ) -> Result<Value, AdapterError> {
        self.transport.request(id, method, params)
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        self.transport.take_notifications()
    }

    fn thread_id(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    fn parse_turns(thread: &Value) -> Vec<TurnOutcome> {
        let turns = thread
            .get("turns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        turns
            .iter()
            .filter_map(|turn| {
                let turn_id = turn.get("id")?.as_str()?.to_owned();
                let raw_status = turn
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let status = TurnStatus::parse(&raw_status);
                let items = turn
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                // Only the final answer counts as the reply: never join every
                // agentMessage (that leaks streamed commentary into the reply).
                let assistant_text = crate::reply::assistant_reply_text(items).unwrap_or_default();
                let vendor_error = turn.get("error").and_then(extract_vendor_error);
                Some(TurnOutcome {
                    turn_id,
                    status,
                    raw_status,
                    assistant_text,
                    vendor_error,
                })
            })
            .collect()
    }

    fn read_thread(&mut self, thread_id: &str, include_turns: bool) -> Result<Value, AdapterError> {
        let result = self.transport.request(
            Value::from(format!("read-{thread_id}-{include_turns}")),
            "thread/read",
            json!({"threadId": thread_id, "includeTurns": include_turns}),
        )?;
        Ok(result.get("thread").cloned().unwrap_or(result))
    }

    /// Wait until the vendor thread reports idle.
    ///
    /// Uses `includeTurns: false` — Codex 0.167 can reject `includeTurns: true`
    /// with `list_turns is not supported yet` on a fresh/empty thread, which is
    /// exactly when we need idle checks before the first follow-up turn.
    pub fn wait_until_idle(
        &mut self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<(), AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let deadline = Instant::now() + timeout;
        let mut last_status = String::from("<unread>");
        let mut last_error: Option<String> = None;
        let mut saw_readable = false;
        while Instant::now() < deadline {
            match self.read_thread(&thread_id, false) {
                Ok(thread) => {
                    saw_readable = true;
                    self.ingest_thread_for_surface(session_id, &thread);
                    let status_type = thread
                        .pointer("/status/type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    last_status = status_type.to_owned();
                    if status_type == "idle" || status_type.is_empty() {
                        self.drain_notifications_for_surface();
                        return Ok(());
                    }
                }
                Err(error) => {
                    last_error = Some(error.message.clone());
                    // Empty-rollout / list_turns races: if we have no local active
                    // turn, allow progress instead of spinning for the full timeout.
                    if !self.active_turns.contains_key(session_id)
                        && is_benign_thread_read_race(&error.message)
                    {
                        self.drain_notifications_for_surface();
                        return Ok(());
                    }
                }
            }
            self.drain_notifications_for_surface();
            thread::sleep(Duration::from_millis(250));
        }
        Err(AdapterError::new(format!(
            "timed out waiting for Codex thread idle (last status={last_status}; readable={saw_readable}{})",
            last_error
                .map(|e| format!("; last read error: {e}"))
                .unwrap_or_default()
        )))
    }

    // -- right-panel surface ingestion (REPORT §8.1) ----------------------

    /// Map the app-server notification frames currently queued on the transport.
    fn drain_notifications_for_surface(&mut self) {
        let frames = self.transport.take_notifications();
        if frames.is_empty() {
            return;
        }
        self.ingest_notification_frames(frames);
    }

    fn ingest_notification_frames(&mut self, frames: Vec<Value>) {
        let mut thread_to_session: HashMap<String, String> =
            HashMap::with_capacity(self.sessions.len());
        for (session_id, vendor_thread_id) in &self.sessions {
            thread_to_session.insert(vendor_thread_id.clone(), session_id.clone());
        }
        // Account-level frames (`account/rateLimits/updated`, `account/updated`) carry
        // no threadId; attribute them only when the adapter has a single session.
        let single_session = if self.sessions.len() == 1 {
            self.sessions.keys().next().cloned()
        } else {
            None
        };
        let mut by_session: HashMap<String, Vec<Value>> = HashMap::new();
        for frame in frames {
            let thread_id = frame
                .pointer("/params/threadId")
                .and_then(Value::as_str)
                .or_else(|| frame.pointer("/params/thread/id").and_then(Value::as_str));
            let session_id = match thread_id {
                Some(thread_id) => thread_to_session
                    .get(thread_id)
                    .cloned()
                    .unwrap_or_else(|| thread_id.to_owned()),
                None => match single_session.clone() {
                    Some(session_id) => session_id,
                    None => continue,
                },
            };
            by_session.entry(session_id).or_default().push(frame);
        }
        for (session_id, frames) in by_session {
            let items = {
                let accumulator = self
                    .surface_state
                    .entry(session_id.clone())
                    .or_insert_with(|| CodexSurfaceAccumulator::new(session_id.clone()));
                let mut items = Vec::new();
                for frame in &frames {
                    items.extend(accumulator.ingest_frame(frame));
                }
                items
            };
            self.push_surface_items(items);
            self.drain_surface_image_files(&session_id);
        }
    }

    fn ingest_thread_for_surface(&mut self, session_id: &str, thread: &Value) {
        let Ok(serialized) = serde_json::to_string(thread) else {
            return;
        };
        let fingerprint = pharos_surface_probe::sha256_hex(serialized.as_bytes());
        if self.surface_thread_fingerprints.get(session_id) == Some(&fingerprint) {
            return;
        }
        self.surface_thread_fingerprints
            .insert(session_id.to_owned(), fingerprint);
        let items = {
            let accumulator = self
                .surface_state
                .entry(session_id.to_owned())
                .or_insert_with(|| CodexSurfaceAccumulator::new(session_id.to_owned()));
            accumulator.ingest_thread(thread)
        };
        self.push_surface_items(items);
        self.drain_surface_image_files(session_id);
        self.probe_host_surface(session_id, thread);
    }

    /// Host-derived sections the vendor thread JSON cannot prove (REPORT §8 "shared
    /// surface-probe"): derived git status and the project-tree entry count.
    fn probe_host_surface(&mut self, session_id: &str, thread: &Value) {
        let Some(cwd) = thread.get("cwd").and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        let vendor_git = thread
            .get("gitInfo")
            .is_some_and(|git_info| !git_info.is_null());
        if !vendor_git && let Some(section) = pharos_surface_probe::git_section(Path::new(&cwd)) {
            self.push_surface_item(SurfaceIngestItem::Event(SurfaceEvent::new(
                session_id,
                SurfaceSectionEvent::Git(section),
            )));
        }
        let tree = pharos_surface_probe::project_tree_section(Path::new(&cwd));
        self.push_surface_item(SurfaceIngestItem::Event(SurfaceEvent::new(
            session_id,
            SurfaceSectionEvent::ProjectTree(tree),
        )));
    }

    /// Best-effort metadata requests proven by the 0.167 captures. Failures simply
    /// leave the section absent — never a synthesized one.
    fn fetch_surface_metadata(&mut self, session_id: &str, thread_id: &str) {
        let requests = [
            ("mcpServerStatus/list", json!({"limit": 50})),
            ("model/list", json!({})),
            ("thread/goal/get", json!({"threadId": thread_id})),
        ];
        for (method, params) in requests {
            let request_id = Value::from(format!("surface-{method}-{thread_id}"));
            let Ok(result) = self.transport.request(request_id, method, params) else {
                // Honest absence: the section simply stays hidden.
                continue;
            };
            let items = {
                let accumulator = self
                    .surface_state
                    .entry(session_id.to_owned())
                    .or_insert_with(|| CodexSurfaceAccumulator::new(session_id.to_owned()));
                accumulator.ingest_response(method, &result)
            };
            self.push_surface_items(items);
        }
    }

    fn drain_surface_image_files(&mut self, session_id: &str) {
        let Some(accumulator) = self.surface_state.get_mut(session_id) else {
            return;
        };
        let pending = accumulator.take_pending_image_files();
        for (image_id, path) in pending {
            let Ok(probed) =
                pharos_surface_probe::read_file_limited(Path::new(&path), MAX_SURFACE_IMAGE_BYTES)
            else {
                continue;
            };
            // Never serve clipped bytes as a complete image: if the probe had to
            // truncate, the item keeps its `contentUrl` and the image route answers
            // an explicit `artifactNotFound` instead (honesty over a partial 200).
            if probed.truncated {
                continue;
            }
            self.push_surface_item(SurfaceIngestItem::Artifact {
                session_id: session_id.to_owned(),
                artifact: pharos_api::SurfaceArtifactBlob {
                    artifact_id: image_id,
                    path,
                    change: "added".to_owned(),
                    // Image bytes were actually read from the host, so `Some` here is
                    // real content (not a fabricated empty blob).
                    content: Some(probed.bytes),
                    diff: None,
                },
            });
        }
    }

    fn push_surface_item(&mut self, item: SurfaceIngestItem) {
        if self.surface_items.len() >= MAX_SURFACE_INGEST_ITEMS {
            let _ = self.surface_items.pop_front();
        }
        self.surface_items.push_back(item);
    }

    fn push_surface_items(&mut self, items: Vec<SurfaceIngestItem>) {
        for item in items {
            self.push_surface_item(item);
        }
    }
}

fn is_benign_thread_read_race(message: &str) -> bool {
    message.contains("list_turns is not supported yet")
        || (message.contains("rollout") && message.contains("empty"))
        || message.contains("failed to read session metadata")
}

fn extract_vendor_error(error: &Value) -> Option<String> {
    if error.is_null() {
        return None;
    }
    if let Some(message) = error.as_str() {
        return Some(message.to_owned());
    }
    if let Some(message) = error.get("message").and_then(Value::as_str) {
        return Some(message.to_owned());
    }
    Some(error.to_string())
}

/// Approval policy for a session mode.
///
/// `"yolo"` (or its `danger-full-access` alias) opts out of interactive
/// approvals; every other mode (including `None`/`safe`) must keep
/// `on-request` so Codex app-server still surfaces permission and question
/// frames for the web HITL cards.
pub fn approval_policy_for_mode(mode: Option<&str>) -> &'static str {
    match mode.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("yolo") | Some("danger-full-access") => "never",
        _ => "on-request",
    }
}

impl SessionAdapter for CodexSessionAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Codex
    }

    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.codex".to_string(),
            kind: AdapterKind::Codex,
            capabilities: {
                let mut capabilities: Vec<String> = vec![
                    "delivery.poll".into(),
                    "session.list".into(),
                    "message.send".into(),
                    "session.observe".into(),
                    "turn.interrupt".into(),
                ];
                // Visible right-panel sections only (REPORT §8; capability honesty).
                capabilities.extend(pharos_api::surface_manifest_capabilities(
                    SurfaceAdapterKind::Codex,
                ));
                capabilities
            },
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        // Live web/HITL sessions must not suppress permission frames: Codex
        // only emits `item/*/requestApproval` when the policy is `on-request`
        // (a global `approval_policy = "never"` would starve the approval card).
        // `yolo` is the explicit opt-out; everything else asks first.
        // The user's global ~/.codex/config.toml is never rewritten.
        let approval_policy = approval_policy_for_mode(request.mode.as_deref());
        // Codex 0.167 `ThreadStartParams` accepts `sandbox`. A read-only
        // sandbox is what actually forces `item/*/requestApproval` for a
        // harmless command; approvalPolicy alone is not enough if the user's
        // default sandbox is already full-access.
        let mut params = json!({
            "cwd": request.workspace_path,
            "approvalPolicy": approval_policy,
            "approvalsReviewer": "user",
        });
        if approval_policy == "on-request" {
            params["sandbox"] = Value::from("read-only");
        }
        if let Some(model) = request
            .model
            .as_ref()
            .filter(|m| !m.is_empty() && *m != "default")
        {
            params["model"] = Value::from(model.clone());
        }
        let result = self
            .transport
            .request(Value::from("thread-start"), "thread/start", params)?;
        let thread = result.get("thread").cloned().unwrap_or(result);
        let vendor_thread_id = thread
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("thread/start missing thread id"))?
            .to_owned();
        let session_id = vendor_thread_id.clone();
        self.sessions
            .insert(session_id.clone(), vendor_thread_id.clone());
        // Right-panel surface: thread-derived sections first, then the metadata the
        // 0.167 capture proves (mcp inventory, model catalog, current goal), then any
        // notifications the transport already queued (thread/started, mcp statuses).
        self.ingest_thread_for_surface(&session_id, &thread);
        self.fetch_surface_metadata(&session_id, &vendor_thread_id);
        self.drain_notifications_for_surface();
        Ok(StartedSession {
            session_id,
            vendor_thread_id,
        })
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let (method, params) = match mode {
            PromptMode::Queue => {
                // Queue turns require an idle thread; starting while active is a
                // known Codex race (empty rollout / immediate failed turn).
                self.wait_until_idle(session_id, Duration::from_secs(45))?;
                (
                    "turn/start",
                    json!({
                        "threadId": thread_id,
                        "input": [{"type": "text", "text": prompt}],
                    }),
                )
            }
            PromptMode::Steer => {
                if let Some(active) = self.active_turns.get(session_id).cloned() {
                    (
                        "turn/steer",
                        json!({
                            "threadId": thread_id,
                            "expectedTurnId": active,
                            "input": [{"type": "text", "text": prompt}],
                        }),
                    )
                } else {
                    self.wait_until_idle(session_id, Duration::from_secs(45))?;
                    (
                        "turn/start",
                        json!({
                            "threadId": thread_id,
                            "input": [{"type": "text", "text": prompt}],
                        }),
                    )
                }
            }
        };
        let result = self.transport.request(
            Value::from(format!("turn-{}", uuid::Uuid::new_v4())),
            method,
            params,
        )?;
        let turn = result.get("turn").cloned().unwrap_or(result);
        let turn_id = turn
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("turn/start missing turn id"))?
            .to_owned();
        self.active_turns
            .insert(session_id.to_owned(), turn_id.clone());
        // turn/started et al. are pumped while the transport waits for the response.
        self.drain_notifications_for_surface();
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let Some(turn_id) = self.active_turns.get(session_id).cloned() else {
            return Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            });
        };
        match self.transport.request(
            Value::from(format!("interrupt-{turn_id}")),
            "turn/interrupt",
            json!({"threadId": thread_id, "turnId": turn_id}),
        ) {
            Ok(_) => {}
            Err(error) if error.message.contains("no active turn to interrupt") => {}
            Err(error) => return Err(error),
        }
        self.active_turns.remove(session_id);
        // Observe terminal status; must not be Completed.
        let outcome = self
            .wait_turn(session_id, &turn_id, Duration::from_secs(60))
            .ok();
        let turn_status = outcome.as_ref().map(|o| o.status);
        if turn_status == Some(TurnStatus::Completed) {
            return Err(AdapterError::new(
                "interrupt reported completed (protocol violation)",
            ));
        }
        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: Some(turn_id),
            turn_status,
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let deadline = Instant::now() + timeout;
        let mut last_error: Option<String> = None;
        while Instant::now() < deadline {
            match self.read_thread(&thread_id, true) {
                Ok(thread) => {
                    self.ingest_thread_for_surface(session_id, &thread);
                    let turns = Self::parse_turns(&thread);
                    if let Some(found) = turns.into_iter().find(|t| t.turn_id == turn_id)
                        && found.status.is_terminal()
                    {
                        if found.status == TurnStatus::Completed {
                            self.active_turns.remove(session_id);
                        }
                        self.drain_notifications_for_surface();
                        return Ok(found);
                    }
                }
                Err(error) => {
                    // Codex can race an empty rollout right after thread/start /
                    // turn/start; keep polling.
                    last_error = Some(error.message);
                }
            }
            // Drain notifications so the transport buffer stays bounded.
            self.drain_notifications_for_surface();
            thread::sleep(Duration::from_millis(400));
        }
        Err(AdapterError::new(format!(
            "timed out waiting for turn {turn_id}{}",
            last_error
                .map(|e| format!(" (last read error: {e})"))
                .unwrap_or_default()
        )))
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let thread = self.read_thread(&thread_id, true)?;
        self.ingest_thread_for_surface(session_id, &thread);
        Ok(Self::parse_turns(&thread))
    }

    fn take_native_questions(&mut self) -> Vec<pharos_api::NativeQuestionRequest> {
        // The app-server transport records the request while it waits for its
        // own JSON-RPC response; surface it with the adapter's session id.
        let session_id = self.sessions.keys().next().cloned().unwrap_or_default();
        self.transport
            .take_native_question_frames()
            .into_iter()
            .map(
                |(native_id, method, payload)| pharos_api::NativeQuestionRequest {
                    native_id,
                    method,
                    payload,
                    session_id: session_id.clone(),
                },
            )
            .collect()
    }

    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        // Frames received after the last read/request may still sit on the transport;
        // map them before draining so a turn's final notifications are not lost.
        self.drain_notifications_for_surface();
        self.surface_items.drain(..).collect()
    }

    fn respond_native_question(
        &mut self,
        request: &pharos_api::NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        // The mapper normally embeds the JSON-RPC id; add it when a provider
        // reply body is bare so the app-server can correlate the answer.
        let payload = if reply.get("id").is_some() || request.native_id.is_null() {
            reply
        } else {
            json!({ "id": request.native_id, "result": reply })
        };
        self.transport.write_native_reply(&payload)
    }

    fn close(&mut self) {
        self.transport.close();
        self.sessions.clear();
        self.active_turns.clear();
        self.surface_items.clear();
        self.surface_state.clear();
        self.surface_thread_fingerprints.clear();
    }
}

impl DeliveryWorker for CodexSessionAdapter {
    fn dispatch(&mut self, job: DeliveryJob) -> Result<DeliveryDispatchResult, AdapterError> {
        // Bind delivery conversation session if needed.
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
                    format!("Codex turn/start failed before dispatch: {error}"),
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
                        format!("Codex wait_turn failed: {error}"),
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
                        format!("Codex turn completed without assistant text; {detail}"),
                    ))
                } else {
                    Ok(DeliveryDispatchResult::completed(
                        job.delivery_id,
                        outcome.turn_id,
                        outcome.assistant_text,
                    ))
                }
            }
            TurnStatus::Interrupted => Ok(DeliveryDispatchResult::interrupted(
                job.delivery_id,
                outcome.turn_id,
                format!("Codex turn interrupted; {detail}"),
            )),
            TurnStatus::Failed => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("Codex turn failed; {detail}"),
            )),
            other => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("Codex turn ended in non-success status {other:?}; {detail}"),
            )),
        }
    }
}

impl Drop for CodexSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

/// Helper used by the JSONL stdio binary (`pharos-codex-adapter`).
pub fn run_jsonl_daemon_proxy_bridge() -> Result<(), String> {
    use pharos_agent_core::{AdapterRequest, AdapterResponse};
    use std::io::{self, BufRead, Write};

    let executable = resolve_codex_executable()?;
    let mut app_server = DaemonProxyAppServer::connect(&executable).map_err(|e| e.message)?;
    app_server
        .request(
            Value::from("pharos-initialize"),
            "initialize",
            json!({
                "clientInfo": {"name": "pharos", "title": "Pharos", "version": "0.1.0"},
                "capabilities": {"experimentalApi": false}
            }),
        )
        .map_err(|e| e.message)?;

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<AdapterRequest>(&line) {
            Ok(request) if request.method == "codex.events" => {
                let poll_id = Value::from(format!("pharos-events-{}", request.id));
                match app_server.request(poll_id, "thread/list", json!({"limit": 1})) {
                    Ok(_) => AdapterResponse::success(
                        request.id,
                        json!({"events": app_server.take_notifications()}),
                    ),
                    Err(error) => AdapterResponse::failure(request.id, error.message),
                }
            }
            Ok(request) => {
                // codex-cli 0.167 elides/errors `thread/read includeTurns:true`
                // depending on connection/thread history state; normalize it via
                // the supported thread/turns/list fallback so reply correlation
                // reads real final answers instead of polling to turn-timeout.
                let result =
                    if crate::thread_turns::is_include_turns_read(&request.method, &request.params)
                    {
                        crate::thread_turns::thread_read_include_turns(
                            &mut app_server,
                            request.id.clone(),
                            request.params,
                        )
                    } else {
                        app_server.request(request.id.clone(), &request.method, request.params)
                    };
                match result {
                    Ok(result) => AdapterResponse::success(request.id, result),
                    Err(error) => AdapterResponse::failure(request.id, error.message),
                }
            }
            Err(error) => {
                AdapterResponse::failure(Value::Null, format!("invalid request: {error}"))
            }
        };
        serde_json::to_writer(&mut stdout, &response).map_err(|error| error.to_string())?;
        stdout.write_all(b"\n").map_err(|error| error.to_string())?;
        stdout.flush().map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Convenience: msg-test data directory root for live evidence.
pub fn msg_test_root() -> PathBuf {
    crate::resolve::home_dir().join("personal/pharos-msg-test")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{CodexTransport, RecordedAppServer};

    fn adapter() -> CodexSessionAdapter {
        let server =
            RecordedAppServer::new().respond("thread/start", json!({"thread": {"id": "thr-1"}}));
        CodexSessionAdapter::from_transport(CodexTransport::recorded(server))
    }

    fn started_params(mode: Option<&str>) -> Value {
        let mut adapter = adapter();
        adapter
            .start_session(StartSessionRequest {
                workspace_path: "/tmp/pharos-codex-policy".into(),
                model: None,
                mode: mode.map(str::to_owned),
            })
            .expect("thread/start");
        let transport = adapter.transport();
        let recorded = transport
            .as_recorded()
            .expect("recorded transport")
            .request_for("thread/start")
            .expect("thread/start request");
        recorded.params.clone()
    }

    #[test]
    fn live_web_sessions_request_approvals_unless_yolo() {
        // Default / safe must keep on-request so HITL frames are emitted.
        for mode in [None, Some("safe"), Some("ask"), Some("default")] {
            let params = started_params(mode);
            assert_eq!(
                params["approvalPolicy"], "on-request",
                "mode {mode:?} must not suppress approvals"
            );
            assert_eq!(
                params["sandbox"], "read-only",
                "mode {mode:?} must send a read-only sandbox so command approvals fire"
            );
            assert_eq!(params["approvalsReviewer"], "user");
        }
        // Only the explicit yolo opt-out maps to never.
        for mode in [Some("yolo"), Some("YOLO")] {
            let params = started_params(mode);
            assert_eq!(params["approvalPolicy"], "never");
            assert!(
                params.get("sandbox").is_none() || params["sandbox"].is_null(),
                "yolo must not force a read-only sandbox, got {}",
                params["sandbox"]
            );
        }
        assert_eq!(approval_policy_for_mode(None), "on-request");
        assert_eq!(approval_policy_for_mode(Some("yolo")), "never");
    }

    fn command_completed_notification(thread_id: &str) -> Value {
        json!({
            "method": "item/completed",
            "params": {
                "threadId": thread_id,
                "turnId": "turn-1",
                "item": {
                    "type": "commandExecution",
                    "id": "exec-test-1",
                    "command": "/bin/bash -lc 'pwd'",
                    "cwd": "/tmp/pharos-codex-surface",
                    "status": "completed",
                    "aggregatedOutput": "/tmp/pharos-codex-surface\n",
                    "exitCode": 0,
                    "startedAtMs": 1794525752236i64,
                    "completedAtMs": 1794525752237i64
                }
            }
        })
    }

    #[test]
    fn manifest_advertises_only_visible_surface_sections() {
        let adapter = adapter();
        let manifest = adapter.manifest();
        for expected in ["surface:terminal", "surface:projectTree", "surface:git"] {
            assert!(
                manifest.capabilities.contains(&expected.to_string()),
                "missing {expected}: {:?}",
                manifest.capabilities
            );
        }
        for hidden in [
            "surface:todos",
            "surface:chrome",
            "surface:documents",
            "surface:preview",
        ] {
            assert!(
                !manifest.capabilities.contains(&hidden.to_string()),
                "{hidden}"
            );
        }
        // Existing capabilities stay untouched (additive manifest extension only).
        assert!(manifest.capabilities.contains(&"message.send".to_string()));
        assert!(
            manifest
                .capabilities
                .contains(&"turn.interrupt".to_string())
        );
        // Contracts the mapper never emits are also never advertised.
        for hidden in [
            "surface:todos",
            "surface:chrome",
            "surface:documents",
            "surface:preview",
        ] {
            assert!(
                !pharos_api::surface_manifest_capabilities(SurfaceAdapterKind::Codex)
                    .contains(&hidden.to_string()),
                "{hidden}"
            );
        }
    }

    #[test]
    fn take_surface_ingest_maps_queued_notifications_and_drains() {
        use pharos_protocol::session_surface::SurfaceSectionKind;

        let server = RecordedAppServer::new()
            .respond("thread/start", json!({"thread": {"id": "thr-1"}}))
            .with_notification(command_completed_notification("thr-1"));
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        adapter
            .start_session(StartSessionRequest {
                workspace_path: "/tmp/pharos-codex-surface".into(),
                model: None,
                mode: None,
            })
            .expect("thread/start");

        let items = adapter.take_surface_ingest();
        assert!(items.iter().any(|item| matches!(
            item,
            SurfaceIngestItem::Event(event)
                if event.kind.kind() == SurfaceSectionKind::Terminal
        )));
        assert!(
            items
                .iter()
                .any(|item| matches!(item, SurfaceIngestItem::CommandOutput { .. }))
        );
        // Drained exactly once.
        assert!(adapter.take_surface_ingest().is_empty());
    }

    #[test]
    fn start_session_maps_thread_surface_sections() {
        use pharos_protocol::session_surface::SurfaceSectionKind;

        let server = RecordedAppServer::new().respond(
            "thread/start",
            json!({
                "thread": {
                    "id": "thr-2",
                    "cwd": "/tmp/pharos-codex-surface",
                    "model": "gpt-6.1-sol",
                    "modelProvider": "openai",
                    "status": {"type": "idle"},
                    "gitInfo": {"sha": "3370a6ed", "branch": "master", "originUrl": null},
                    "environments": [{
                        "environmentId": "local",
                        "cwd": "/tmp/pharos-codex-surface",
                        "runtimeWorkspaceRoots": ["/tmp/pharos-codex-surface"]
                    }],
                    "turns": []
                }
            }),
        );
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        adapter
            .start_session(StartSessionRequest {
                workspace_path: "/tmp/pharos-codex-surface".into(),
                model: None,
                mode: None,
            })
            .expect("thread/start");
        let items = adapter.take_surface_ingest();
        let kinds: Vec<SurfaceSectionKind> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Event(event) => Some(event.kind.kind()),
                _ => None,
            })
            .collect();
        for expected in [
            SurfaceSectionKind::ProjectTree,
            SurfaceSectionKind::Git,
            SurfaceSectionKind::Model,
            SurfaceSectionKind::SessionStatus,
        ] {
            assert!(kinds.contains(&expected), "missing {expected:?}: {kinds:?}");
        }
        assert!(
            !kinds.contains(&SurfaceSectionKind::Todos),
            "codex todos are unverified and must stay hidden"
        );
    }

    #[test]
    fn threadless_rate_limit_notification_maps_to_cost_for_one_session() {
        use pharos_protocol::session_surface::SurfaceSectionKind;

        let rate_limits: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/surface/frame-rate-limits-updated.json"
        ))
        .expect("rate-limit fixture is valid JSON");
        let server = RecordedAppServer::new()
            .respond("thread/start", json!({"thread": {"id": "thr-3"}}))
            .with_notification(rate_limits);
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        adapter
            .start_session(StartSessionRequest {
                workspace_path: "/tmp/pharos-codex-surface".into(),
                model: None,
                mode: None,
            })
            .expect("thread/start");

        let items = adapter.take_surface_ingest();
        assert!(items.iter().any(|item| matches!(
            item,
            SurfaceIngestItem::Event(event)
                if event.kind.kind() == SurfaceSectionKind::Cost
        )));
    }
}
