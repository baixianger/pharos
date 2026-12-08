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
use pharos_api::{
    AdapterManifest, SurfaceAdapterKind, SurfaceIngestItem, ToolCallStatus, TurnPart,
};
use pharos_protocol::AdapterKind;
use pharos_protocol::session_surface::{SurfaceEvent, SurfaceSectionEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Only the verified Codex release is eligible for automatic source recovery.
/// A timeout, unexpected output or unsupported platform is always unknown.
pub fn source_bound_version_supported() -> bool {
    let Ok(executable) = resolve_codex_executable() else { return false };
    source_bound_version_at(&executable)
}

fn source_bound_version_at(executable: &Path) -> bool {
    if !cfg!(target_os = "macos") { return false; }
    let Ok(mut child) = std::process::Command::new(executable).arg("--version")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null()).spawn() else { return false };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                use std::io::Read;
                let mut output = String::new();
                let Some(stdout) = child.stdout.take() else { return false };
                return status.success() && stdout.take(4097).read_to_string(&mut output).is_ok()
                    && output.trim() == "codex-cli 0.174.0";
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => { let _ = child.kill(); let _ = child.wait(); return false; }
        }
    }
}

/// Codex CLI App Server session + delivery adapter (S5a).
pub struct CodexSessionAdapter {
    transport: CodexTransport,
    legacy_home: Option<PathBuf>,
    bound_home: Option<PathBuf>,
    bound_resume_attempted: bool,
    /// Pharos session id → vendor thread id
    sessions: HashMap<String, String>,
    pending_input: HashMap<String, (Option<String>, Option<String>)>,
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
    /// Vendor turn id → ordered message parts accumulated from the real
    /// App Server notification stream and `thread/read` snapshots.
    turn_parts: HashMap<String, CodexTurnParts>,
    /// Insertion order of `turn_parts` for bounded eviction.
    turn_parts_order: VecDeque<String>,
    /// Native terminal events, correlated by both provider Thread and Turn ID.
    terminal_events: HashMap<(String, String), Value>,
    terminal_order: VecDeque<(String, String)>,
}

/// Bounded surface-ingest item buffer drained by the session layer.
const MAX_SURFACE_INGEST_ITEMS: usize = 4_096;

/// Bounded number of turns whose parts are retained per adapter instance.
const MAX_CACHED_TURN_PARTS: usize = 256;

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
            legacy_home: None,
            bound_home: None,
            bound_resume_attempted: false,
            sessions: HashMap::new(),
            pending_input: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
            turn_parts: HashMap::new(),
            turn_parts_order: VecDeque::new(),
            terminal_events: HashMap::new(),
            terminal_order: VecDeque::new(),
        })
    }

    /// Connect using an explicitly selected CODEX_HOME without copying credentials.
    pub fn connect_stdio_isolated(codex_home: &Path) -> Result<Self, AdapterError> {
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        let transport = StdioAppServer::connect_isolated(&executable, codex_home)?;
        Ok(Self {
            transport: CodexTransport::Stdio(transport),
            legacy_home: None,
            bound_home: None,
            bound_resume_attempted: false,
            sessions: HashMap::new(),
            pending_input: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
            turn_parts: HashMap::new(),
            turn_parts_order: VecDeque::new(),
            terminal_events: HashMap::new(),
            terminal_order: VecDeque::new(),
        })
    }

    /// Bind an existing home explicitly without creating our own stderr log there.
    pub fn connect_stdio_existing_home(codex_home: &Path) -> Result<Self, AdapterError> {
        let home = codex_home.canonicalize().map_err(|_| AdapterError::new("Codex home unavailable"))?;
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        if !source_bound_version_at(&executable) { return Err(AdapterError::new("Codex version does not support verified source recovery")); }
        let home_string = home.to_str().ok_or_else(|| AdapterError::new("Codex home path is not UTF-8"))?;
        let env = [("CODEX_HOME".to_owned(), home_string.to_owned())];
        let transport = StdioAppServer::connect_with_env(&executable, Some(&env))?;
        let mut adapter = Self::from_transport(CodexTransport::Stdio(transport));
        adapter.bound_home = Some(home);
        Ok(adapter)
    }

    pub fn connect_daemon_proxy() -> Result<Self, AdapterError> {
        let executable = resolve_codex_executable().map_err(AdapterError::new)?;
        let transport = DaemonProxyAppServer::connect(&executable)?;
        Ok(Self {
            transport: CodexTransport::DaemonProxy(transport),
            legacy_home: None,
            bound_home: None,
            bound_resume_attempted: false,
            sessions: HashMap::new(),
            pending_input: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
            turn_parts: HashMap::new(),
            turn_parts_order: VecDeque::new(),
            terminal_events: HashMap::new(),
            terminal_order: VecDeque::new(),
        })
    }

    /// Build an adapter over an arbitrary transport (recorded/fake in tests).
    pub fn from_transport(transport: CodexTransport) -> Self {
        Self {
            transport,
            legacy_home: None,
            bound_home: None,
            bound_resume_attempted: false,
            sessions: HashMap::new(),
            pending_input: HashMap::new(),
            active_turns: HashMap::new(),
            surface_items: VecDeque::new(),
            surface_state: HashMap::new(),
            surface_thread_fingerprints: HashMap::new(),
            turn_parts: HashMap::new(),
            turn_parts_order: VecDeque::new(),
            terminal_events: HashMap::new(),
            terminal_order: VecDeque::new(),
        }
    }

    fn resume_checked(&mut self, request: StartSessionRequest, vendor_session_id: &str, expected: Option<(&Path, &Path)>) -> Result<StartedSession, AdapterError> {
        if let Some(home) = &self.legacy_home {
            for dir in [home.join("sessions"), home.join("archived_sessions")] {
                if legacy_rollout_contains(&dir, vendor_session_id)
                    .map_err(|_| AdapterError::new("cannot inspect legacy Codex source; resume refused"))?
                {
                    return Err(AdapterError::new("Codex session belongs to the legacy Node home; source-aware recovery required"));
                }
            }
        }
        let approval_policy = approval_policy_for_mode(request.mode.as_deref());
        let mut params = json!({
            "threadId": vendor_session_id,
            "approvalPolicy": approval_policy,
            "approvalsReviewer": "user",
        });
        if !request.workspace_path.trim().is_empty() {
            params["cwd"] = Value::from(request.workspace_path);
        }
        if approval_policy == "on-request" {
            // Codex 0.174 expects the tagged single-key sandbox map; older
            // app-servers only accept the plain string. Try the map first and
            // fall back when the server reports an unknown variant.
            params["sandbox"] = json!({"read-only": {}});
        }
        if let Some(model) = request
            .model
            .as_ref()
            .filter(|m| !m.is_empty() && *m != "default")
        {
            params["model"] = Value::from(model.clone());
        }
        if expected.is_some() { params["excludeTurns"] = Value::Bool(true); }
        // A transport failure can occur after Codex acquired the writer. Never
        // replay a resume whose outcome is unknown on another connection.
        let response = match self.transport.request(
            Value::from("thread-resume"),
            "thread/resume",
            params.clone(),
        ) {
            Err(error) if error.message.contains("unknown variant") || error.message.contains("invalid type") => {
                let mut legacy = params;
                legacy["sandbox"] = Value::from("read-only");
                self.transport.request(Value::from("thread-resume"), "thread/resume", legacy)
            }
            other => other,
        };
        let result = match response {
            Ok(value) => value,
            Err(error) => {
                if expected.is_some() { self.transport.close(); }
                return Err(error);
            }
        };
        if expected.is_some() {
            let sandbox = result.pointer("/sandbox/type").and_then(Value::as_str);
            let profile = result.pointer("/activePermissionProfile/id").and_then(Value::as_str);
            let approvals_ok = result.get("approvalPolicy").and_then(Value::as_str) == Some("on-request")
                && result.get("approvalsReviewer").and_then(Value::as_str) == Some("user");
            // Codex 0.174 applies the thread's named permission profile and no
            // longer echoes the requested read-only sandbox. Accept read-only,
            // or a workspace policy only when the thread names the profile that
            // grants it; never accept a danger-full-access resume.
            let policy_ok = match sandbox {
                Some("readOnly") => true,
                Some("workspaceWrite") => profile.is_some(),
                _ => false,
            };
            if !approvals_ok || !policy_ok {
                self.transport.close();
                return Err(AdapterError::new("Codex resume returned an unverified permission policy"));
            }
        }
        let thread = result.get("thread").cloned().unwrap_or(result);
        let vendor_thread_id = match thread.get("id").and_then(Value::as_str).filter(|id| *id == vendor_session_id) {
            Some(id) => id.to_owned(),
            None => {
                if expected.is_some() { self.transport.close(); }
                return Err(AdapterError::new("Codex resume returned an unverified thread identity"));
            }
        };
        if let Some((source, cwd)) = expected {
            if let Err(error) = validate_bound_thread(&thread, vendor_session_id, source, cwd) {
                // The provider may already own the thread. Quarantine this
                // dedicated connection; do not make an unverified owner usable.
                self.transport.close();
                return Err(error);
            }
        }
        let session_id = vendor_thread_id.clone();
        self.sessions
            .insert(session_id.clone(), vendor_thread_id.clone());
        self.ingest_thread_for_surface(&session_id, &thread);
        self.drain_notifications_for_surface();
        Ok(StartedSession {
            session_id,
            vendor_thread_id,
        })
    }

    /// Attempt exactly one resume after verifying the selected local source.
    /// Callers must establish a durable cross-path request claim and a compatible
    /// provider writer-lock contract before invoking this primitive; this method
    /// alone does not provide either or perform automatic routing.
    pub fn resume_source_bound(&mut self, request: StartSessionRequest, native_id: &str, home: &Path, source: &Path, cwd: &Path) -> Result<StartedSession, AdapterError> {
        if self.bound_resume_attempted || !self.sessions.is_empty() || uuid::Uuid::parse_str(native_id).is_err() {
            return Err(AdapterError::new("Codex source requires a dedicated adapter and native UUID"));
        }
        if approval_policy_for_mode(request.mode.as_deref()) != "on-request" {
            return Err(AdapterError::new("Codex source resume requires the approved read-only policy"));
        }
        let home = home.canonicalize().map_err(|_| AdapterError::new("Codex home unavailable"))?;
        let source = source.canonicalize().map_err(|_| AdapterError::new("Codex source unavailable"))?;
        let cwd = cwd.canonicalize().map_err(|_| AdapterError::new("Codex workspace unavailable"))?;
        if self.bound_home.as_ref() != Some(&home) || !source.starts_with(home.join("sessions")) || request.workspace_path.is_empty() || Path::new(&request.workspace_path).canonicalize().ok().as_deref() != Some(cwd.as_path()) {
            return Err(AdapterError::new("Codex source binding mismatch"));
        }
        let metadata = self.transport.request(Value::from("source-read"), "thread/read", json!({"threadId":native_id,"includeTurns":false}))?;
        let thread = metadata.get("thread").ok_or_else(|| AdapterError::new("Codex source unavailable"))?;
        validate_bound_thread(thread, native_id, &source, &cwd)?;
        self.bound_resume_attempted = true;
        self.resume_checked(request, native_id, Some((&source, &cwd)))
    }

    /// Refuse ambiguous native IDs that exist in the former Node-owned home.
    pub fn guard_legacy_home(mut self, home: PathBuf) -> Self {
        self.legacy_home = Some(home);
        self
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

    /// Map a `thread/read` (or `turn/completed`) turn list to outcomes **and**
    /// fold every snapshot item into the per-turn parts accumulator.
    ///
    /// The snapshot is authoritative for item payloads (a poll can miss
    /// notifications), while notification-delivered `agentMessage` deltas keep
    /// the preview live. Accumulation is keyed by vendor item id, so re-reading an
    /// unchanged thread never duplicates or reorders parts.
    fn parse_turns(&mut self, thread: &Value) -> Vec<TurnOutcome> {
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
                self.with_turn_parts(&turn_id, |accumulator| {
                    for item in items {
                        accumulator.ingest_item(item);
                    }
                });
                if let Some(error) = turn.get("error").filter(|error| !error.is_null()) {
                    self.with_turn_parts(&turn_id, |accumulator| {
                        accumulator.ingest_turn_error(error);
                    });
                }
                // Only the final answer counts as the reply: never join every
                // agentMessage (that leaks streamed commentary into the reply).
                let assistant_text = crate::reply::assistant_reply_text(items).unwrap_or_default();
                let vendor_error = turn.get("error").and_then(extract_vendor_error);
                let parts = self
                    .turn_parts
                    .get(&turn_id)
                    .map(CodexTurnParts::parts)
                    .unwrap_or_default();
                Some(TurnOutcome {
                    turn_id,
                    status,
                    raw_status,
                    assistant_text,
                    vendor_error,
                    parts,
                })
            })
            .collect()
    }

    /// Run `f` against the parts accumulator for `turn_id`, creating it (and
    /// evicting the oldest cached turn) on first sight.
    fn with_turn_parts(&mut self, turn_id: &str, f: impl FnOnce(&mut CodexTurnParts)) {
        if !self.turn_parts.contains_key(turn_id) {
            self.turn_parts
                .insert(turn_id.to_owned(), CodexTurnParts::default());
            self.turn_parts_order.push_back(turn_id.to_owned());
            while self.turn_parts_order.len() > MAX_CACHED_TURN_PARTS {
                if let Some(evicted) = self.turn_parts_order.pop_front() {
                    self.turn_parts.remove(&evicted);
                }
            }
        }
        if let Some(accumulator) = self.turn_parts.get_mut(turn_id) {
            f(accumulator);
        }
    }

    /// Fold one already-decoded App Server notification into its turn's parts.
    ///
    /// Everything here is a field the real capture (or the vendor-generated
    /// protocol schema) actually carries; unknown methods/items are ignored.
    fn ingest_frame_for_parts(&mut self, frame: &Value) {
        let Some(method) = frame.get("method").and_then(Value::as_str) else {
            return;
        };
        // Cloned so the borrow of `frame` never outlives this statement.
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        let turn_id = params
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| params.pointer("/turn/id").and_then(Value::as_str))
            .map(str::to_owned);
        if method == "turn/completed" {
            let (Some(thread), Some(turn_id), Some(turn)) = (
                params.get("threadId").and_then(Value::as_str),
                turn_id.as_deref(),
                params.get("turn"),
            ) else {
                return;
            };
            // Never infer terminal ownership from a single connected Session.
            let owned = self.sessions.iter().any(|(session, native)| {
                native == thread
                    && self
                        .active_turns
                        .get(session)
                        .is_some_and(|active| active == turn_id)
            });
            if !owned
                || turn.get("id").and_then(Value::as_str) != Some(turn_id)
                || !TurnStatus::parse(turn.get("status").and_then(Value::as_str).unwrap_or(""))
                    .is_terminal()
            {
                return;
            }
            let key = (thread.to_owned(), turn_id.to_owned());
            if self.terminal_events.contains_key(&key) {
                return;
            }
            self.terminal_events.insert(key.clone(), turn.clone());
            self.terminal_order.push_back(key);
            while self.terminal_order.len() > MAX_CACHED_TURN_PARTS {
                if let Some(key) = self.terminal_order.pop_front() {
                    self.terminal_events.remove(&key);
                }
            }
        }
        if let Some(turn_id) = turn_id.as_deref()
            && !params
                .get("threadId")
                .and_then(Value::as_str)
                .is_some_and(|thread| {
                    self.sessions.iter().any(|(session, known)| {
                        known == thread
                            && self
                                .active_turns
                                .get(session)
                                .is_some_and(|active| active == turn_id)
                    })
                })
        {
            return;
        }
        match method {
            "item/started" | "item/updated" | "item/completed" => {
                let (Some(turn_id), Some(item)) = (turn_id, params.get("item")) else {
                    return;
                };
                self.with_turn_parts(&turn_id, |accumulator| accumulator.ingest_item(item));
            }
            "item/agentMessage/delta" => {
                let (Some(turn_id), Some(item_id), Some(delta)) = (
                    turn_id,
                    params.get("itemId").and_then(Value::as_str),
                    params.get("delta").and_then(Value::as_str),
                ) else {
                    return;
                };
                self.with_turn_parts(&turn_id, |accumulator| {
                    accumulator.append_agent_delta(item_id, delta);
                });
            }
            "item/commandExecution/outputDelta" => {
                let (Some(turn_id), Some(item_id), Some(delta)) = (
                    turn_id,
                    params.get("itemId").and_then(Value::as_str),
                    params.get("delta").and_then(Value::as_str),
                ) else {
                    return;
                };
                self.with_turn_parts(&turn_id, |accumulator| {
                    accumulator.append_command_output(item_id, delta);
                });
            }
            "thread/tokenUsage/updated" => {
                let (Some(turn_id), Some(token_usage)) = (turn_id, params.get("tokenUsage")) else {
                    return;
                };
                self.with_turn_parts(&turn_id, |accumulator| {
                    accumulator.ingest_token_usage(token_usage);
                });
            }
            "turn/completed" => {
                let turn = params.get("turn");
                let (Some(turn_id), Some(turn)) = (turn_id, turn) else {
                    return;
                };
                if let Some(items) = turn.get("items").and_then(Value::as_array) {
                    self.with_turn_parts(&turn_id, |accumulator| {
                        for item in items {
                            accumulator.ingest_item(item);
                        }
                    });
                }
                if let Some(error) = turn.get("error").filter(|error| !error.is_null()) {
                    self.with_turn_parts(&turn_id, |accumulator| {
                        accumulator.ingest_turn_error(error);
                    });
                }
            }
            _ => {}
        }
    }

    fn native_terminal_outcome(
        &mut self,
        session_id: &str,
        thread_id: &str,
        turn_id: &str,
    ) -> Option<TurnOutcome> {
        let turn = self
            .terminal_events
            .get(&(thread_id.to_owned(), turn_id.to_owned()))?
            .clone();
        let mut outcome = self.parse_turns(&json!({"turns":[turn]})).pop()?;
        // Codex terminal notifications often carry summary items only. The
        // matching final-answer item already observed on the stream fills text.
        if outcome.assistant_text.is_empty() {
            outcome.assistant_text = self
                .turn_parts
                .get(turn_id)
                .and_then(|parts| parts.final_text.clone())
                .unwrap_or_default();
        }
        if outcome.status != TurnStatus::Completed
            || std::env::var_os("PHAROS_CODEX_TRACE_TURN_STATUS").is_some()
        {
            eprintln!(
                "pharos_codex_terminal {}",
                json!({
                    "source":"native_event", "threadId":thread_id,
                    "turnId":turn_id, "status":outcome.raw_status,
                    "vendorErrorPresent":outcome.vendor_error.is_some()
                })
            );
        }
        if self
            .active_turns
            .get(session_id)
            .is_some_and(|active| active == turn_id)
        {
            self.active_turns.remove(session_id);
        }
        Some(outcome)
    }

    fn read_thread(&mut self, thread_id: &str, include_turns: bool) -> Result<Value, AdapterError> {
        let id = Value::from(format!("read-{thread_id}-{include_turns}"));
        let params = json!({"threadId": thread_id, "includeTurns": include_turns});
        let result = if include_turns {
            crate::thread_turns::thread_read_include_turns(&mut self.transport, id, params)
        } else {
            self.transport.request(id, "thread/read", params)
        }?;
        let snapshot = result.get("thread").cloned().unwrap_or(result);
        if std::env::var_os("PHAROS_CODEX_TRACE_TURN_STATUS").is_some() {
            let turns: Vec<Value> = snapshot
                .get("turns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|turn| json!({"id":turn.get("id"),"status":turn.get("status")}))
                .collect();
            eprintln!(
                "pharos_codex_status {}",
                json!({"threadId":thread_id,"includeTurns":include_turns,"threadStatus":snapshot.get("status"),"turns":turns})
            );
        }
        Ok(snapshot)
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
                    // This is a read-only probe: no prompt has been submitted yet.
                    // A broken connection can therefore be recovered without risking
                    // a duplicate user message, even if the probe itself was sent.
                    let lower = error.message.to_ascii_lowercase();
                    if lower.contains("broken pipe")
                        || lower.contains("eof")
                        || lower.contains("closed")
                    {
                        return Err(error.with_pre_send(true));
                    }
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
            // Message parts are accumulated from the *same* decoded frames that feed
            // the right-panel surface sections (one pass over the wire, one parser).
            for frame in &frames {
                self.ingest_frame_for_parts(frame);
            }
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

// ---------------------------------------------------------------------------
// Turn parts (DESIGN §2)
// ---------------------------------------------------------------------------

/// Ordered [`TurnPart`] accumulator for one Codex turn.
///
/// Fed from the same real App Server frames that feed the right-panel surface
/// (`item/started|updated|completed`, `item/agentMessage/delta`,
/// `item/commandExecution/outputDelta`, `thread/tokenUsage/updated`,
/// `turn/completed`) plus `thread/read` snapshots. Parts are keyed by the vendor
/// item id, so start/update/complete of one item stays one part in first-seen
/// order and re-reading a thread never duplicates parts.
///
/// Token usage comes from the latest `thread/tokenUsage/updated` frame as a
/// single trailing `usage` part. Context occupancy uses `last.totalTokens` (not
/// lifetime `total`) over `modelContextWindow` — integer counts only; the model
/// has no money field, and cost is never derived from tokens. A vendor turn
/// error becomes a trailing `error` part only when the capture actually carries
/// one.
#[derive(Debug, Default)]
pub(crate) struct CodexTurnParts {
    parts: Vec<TurnPart>,
    /// Vendor item id → index into `parts`.
    item_index: HashMap<String, usize>,
    /// Streaming state of `agentMessage` items (delta text vs. full item text).
    agents: HashMap<String, AgentTextState>,
    usage: Option<TurnPart>,
    error: Option<TurnPart>,
    last_text: Option<String>,
    final_text: Option<String>,
}

/// Streaming state for one `agentMessage` item.
#[derive(Debug, Default)]
struct AgentTextState {
    text: String,
    phase: Option<String>,
}

impl CodexTurnParts {
    fn ensure<F>(&mut self, item_id: &str, make: F) -> usize
    where
        F: FnOnce() -> TurnPart,
    {
        if let Some(index) = self.item_index.get(item_id) {
            return *index;
        }
        let index = self.parts.len();
        self.parts.push(make());
        self.item_index.insert(item_id.to_owned(), index);
        index
    }

    fn ingest_item(&mut self, item: &Value) {
        let (Some(item_type), Some(item_id)) = (
            item.get("type").and_then(Value::as_str),
            item.get("id").and_then(Value::as_str),
        ) else {
            return;
        };
        match item_type {
            "agentMessage" => self.ingest_agent_message(item_id, item),
            "reasoning" => self.ingest_reasoning(item_id, item),
            "commandExecution" => self.ingest_command(item_id, item),
            "fileChange" => self.ingest_file_change(item_id, item),
            "collabAgentToolCall" => {
                if let Some(part) = crate::history::projected_item(item) {
                    let index = self.ensure(item_id, || part.clone());
                    self.parts[index] = part;
                }
            }
            // `userMessage` is supplied as `UserText` by the session layer from the
            // request text; plan/image/MCP items belong to right-panel sections, not
            // turn parts. Unknown item kinds are ignored, never guessed.
            _ => {}
        }
    }

    fn ingest_agent_message(&mut self, item_id: &str, item: &Value) {
        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
        let phase = item.get("phase").and_then(Value::as_str);
        let state = self.agents.entry(item_id.to_owned()).or_default();
        if let Some(phase) = phase {
            state.phase = Some(phase.to_owned());
        }
        // A non-empty item text is the full text known so far (the started frame is
        // empty; item/completed carries the authoritative full text). Deltas are
        // appended in `append_agent_delta`.
        if !text.is_empty() {
            state.text = text.to_owned();
        }
        let text = state.text.clone();
        let phase = state.phase.clone();
        self.sync_agent_part(item_id, &text, phase.as_deref());
    }

    fn append_agent_delta(&mut self, item_id: &str, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let state = self.agents.entry(item_id.to_owned()).or_default();
        state.text.push_str(delta);
        let text = state.text.clone();
        let phase = state.phase.clone();
        self.sync_agent_part(item_id, &text, phase.as_deref());
    }

    fn sync_agent_part(&mut self, item_id: &str, text: &str, phase: Option<&str>) {
        let index = self.ensure(item_id, || TurnPart::Text {
            text: String::new(),
        });
        if let TurnPart::Text { text: slot } = &mut self.parts[index] {
            *slot = text.to_owned();
        }
        if !text.is_empty() {
            self.last_text = Some(text.to_owned());
            if phase == Some("final_answer") {
                self.final_text = Some(text.to_owned());
            }
        }
    }

    fn ingest_reasoning(&mut self, item_id: &str, item: &Value) {
        // Vendor schema (codex-cli 0.167 `ReasoningThreadItem`): `content` and
        // `summary` are arrays of strings, not objects.
        let text = joined_strings(item.get("content"));
        let summary = joined_strings(item.get("summary"));
        if text.is_empty() && summary.is_empty() {
            return;
        }
        let index = self.ensure(item_id, || TurnPart::Reasoning {
            text: String::new(),
            summary: None,
        });
        if let TurnPart::Reasoning {
            text: text_slot,
            summary: summary_slot,
        } = &mut self.parts[index]
        {
            if !text.is_empty() {
                *text_slot = text;
            }
            if !summary.is_empty() {
                *summary_slot = Some(summary);
            }
        }
    }

    fn ingest_command(&mut self, item_id: &str, item: &Value) {
        let status = tool_call_status(item.get("status").and_then(Value::as_str));
        let input = command_input(item);
        let output = item
            .get("aggregatedOutput")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let exit_code = item.get("exitCode").and_then(Value::as_i64);
        let index = self.ensure(item_id, || TurnPart::ToolCall {
            call_id: item_id.to_owned(),
            name: "bash".to_owned(),
            status,
            input: None,
            output: None,
            exit_code: None,
            diff: None,
            error: None,
            meta: None,

        subagent: None,});
        if let TurnPart::ToolCall {
            name,
            status: status_slot,
            input: input_slot,
            output: output_slot,
            exit_code: exit_code_slot,
            ..
        } = &mut self.parts[index]
        {
            *name = "bash".to_owned();
            *status_slot = status;
            if input.is_some() {
                *input_slot = input;
            }
            if let Some(output) = output {
                *output_slot = Some(output);
            }
            if let Some(exit_code) = exit_code {
                *exit_code_slot = Some(exit_code);
            }
        }
    }

    fn ingest_file_change(&mut self, item_id: &str, item: &Value) {
        let changes = item.get("changes").and_then(Value::as_array);
        // A single captured change carries the provider's own `diff` string; for an
        // `add` Codex puts the new file content there (not a unified patch), for
        // update/delete it is the patch. It is passed through verbatim — never
        // re-rendered from guessed old/new text.
        let diff = match changes {
            Some(changes) if changes.len() == 1 => changes[0]
                .get("diff")
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => None,
        };
        // Verbatim presentation metadata: the captured `changes` array.
        let meta = changes.map(|changes| json!({ "changes": Value::Array(changes.clone()) }));
        let status = tool_call_status(item.get("status").and_then(Value::as_str));
        let index = self.ensure(item_id, || TurnPart::ToolCall {
            call_id: item_id.to_owned(),
            name: "apply_patch".to_owned(),
            status,
            input: None,
            output: None,
            exit_code: None,
            diff: None,
            error: None,
            meta: None,

        subagent: None,});
        if let TurnPart::ToolCall {
            name,
            status: status_slot,
            diff: diff_slot,
            meta: meta_slot,
            ..
        } = &mut self.parts[index]
        {
            *name = "apply_patch".to_owned();
            *status_slot = status;
            if diff.is_some() {
                *diff_slot = diff;
            }
            if meta.is_some() {
                *meta_slot = meta;
            }
        }
    }

    fn append_command_output(&mut self, item_id: &str, delta: &str) {
        let Some(index) = self.item_index.get(item_id).copied() else {
            return;
        };
        if let TurnPart::ToolCall { output, .. } = &mut self.parts[index] {
            match output {
                Some(existing) => existing.push_str(delta),
                None => *output = Some(delta.to_owned()),
            }
        }
    }

    fn ingest_token_usage(&mut self, token_usage: &Value) {
        // Prefer last-turn occupancy (`last.totalTokens`) for context fill;
        // lifetime `total` overstates fill across multi-turn threads.
        let bucket = token_usage
            .get("last")
            .filter(|value| value.is_object())
            .or_else(|| token_usage.get("total").filter(|value| value.is_object()));
        let token = |key: &str| {
            bucket
                .and_then(|value| value.get(key))
                .and_then(Value::as_u64)
        };
        let usage = TurnPart::Usage {
            input_tokens: token("inputTokens"),
            output_tokens: token("outputTokens"),
            cached_input_tokens: token("cachedInputTokens"),
            reasoning_tokens: token("reasoningOutputTokens"),
            context_window: token_usage
                .get("modelContextWindow")
                .and_then(Value::as_u64)
                .filter(|window| *window > 0),
            used_tokens: token("totalTokens"),
            provider: None,
            model: None,
        };
        if usage_has_tokens(&usage) {
            self.usage = Some(usage);
        }
    }

    fn ingest_turn_error(&mut self, error: &Value) {
        let Some(message) = extract_vendor_error(error) else {
            return;
        };
        self.error = Some(TurnPart::Error {
            code: None,
            message,
        });
    }

    /// Final ordered part list (empty text placeholders dropped, usage/error last).
    fn parts(&self) -> Vec<TurnPart> {
        let mut parts: Vec<TurnPart> = self
            .parts
            .iter()
            .filter(|part| !part_is_empty(part))
            .cloned()
            .collect();
        if let Some(usage) = &self.usage {
            parts.push(usage.clone());
        }
        if let Some(error) = &self.error {
            parts.push(error.clone());
        }
        parts
    }

    /// Best honest assistant-text preview for `peek_turn` (final answer, else the
    /// latest streamed agent text).
    fn preview_text(&self) -> String {
        self.final_text
            .clone()
            .or_else(|| self.last_text.clone())
            .unwrap_or_default()
    }
}

fn part_is_empty(part: &TurnPart) -> bool {
    match part {
        TurnPart::Text { text } => text.is_empty(),
        TurnPart::Reasoning { text, summary } => {
            text.is_empty() && summary.as_deref().is_none_or(str::is_empty)
        }
        _ => false,
    }
}

fn usage_has_tokens(usage: &TurnPart) -> bool {
    match usage {
        TurnPart::Usage {
            input_tokens,
            output_tokens,
            cached_input_tokens,
            reasoning_tokens,
            context_window,
            used_tokens,
            ..
        } => {
            input_tokens.is_some()
                || output_tokens.is_some()
                || cached_input_tokens.is_some()
                || reasoning_tokens.is_some()
                || context_window.is_some()
                || used_tokens.is_some()
        }
        _ => false,
    }
}

/// Map a Codex item status (`inProgress|completed|failed|declined`) onto the
/// provider-neutral tool-call status.
fn tool_call_status(raw: Option<&str>) -> ToolCallStatus {
    match raw.unwrap_or("") {
        "pending" | "preparing" => ToolCallStatus::Preparing,
        "in_progress" | "inProgress" | "running" => ToolCallStatus::Running,
        "completed" | "complete" | "done" => ToolCallStatus::Completed,
        "declined" | "failed" | "error" | "errored" => ToolCallStatus::Failed,
        "cancelled" | "canceled" | "interrupted" => ToolCallStatus::Interrupted,
        _ => ToolCallStatus::Preparing,
    }
}

/// Raw JSON arguments string for a `commandExecution` item (captured `command`
/// and, when present, `cwd` — no other arguments are invented).
fn command_input(item: &Value) -> Option<String> {
    let command = item.get("command").and_then(Value::as_str)?;
    let mut input = serde_json::Map::new();
    input.insert("command".to_owned(), Value::from(command));
    if let Some(cwd) = item
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
    {
        input.insert("cwd".to_owned(), Value::from(cwd));
    }
    Some(Value::Object(input).to_string())
}

/// Concatenate a vendor array-of-strings field (reasoning `content`/`summary`).
fn joined_strings(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|entries| entries.iter().filter_map(Value::as_str).collect::<String>())
        .unwrap_or_default()
}

/// Ordered parts for one turn from a real `codex exec --json` event stream.
///
/// `codex exec` uses a different wire than the App Server (snake_case `item.*`
/// events with the aggregated item payload). Only item types proven by the real
/// capture are mapped: `agent_message` → [`TurnPart::Text`] and
/// `command_execution` → a `bash` [`TurnPart::ToolCall`]; the captured
/// `turn.completed.usage` becomes the trailing [`TurnPart::Usage`]. Unknown
/// event/item types are ignored, never guessed. (`cache_write_input_tokens` has no
/// field in the Pharos model and is intentionally dropped.)
pub fn codex_exec_turn_parts(events: &[Value]) -> Vec<TurnPart> {
    let mut parts: Vec<TurnPart> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut usage: Option<TurnPart> = None;
    for event in events {
        match event.get("type").and_then(Value::as_str) {
            Some("item.started") | Some("item.updated") | Some("item.completed") => {
                let Some(item) = event.get("item") else {
                    continue;
                };
                let Some(item_id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                match item.get("type").and_then(Value::as_str) {
                    Some("agent_message") => {
                        let Some(text) = item
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|text| !text.is_empty())
                        else {
                            continue;
                        };
                        let slot =
                            exec_part_slot(&mut parts, &mut index, item_id, || TurnPart::Text {
                                text: String::new(),
                            });
                        if let TurnPart::Text { text: text_slot } = &mut parts[slot] {
                            *text_slot = text.to_owned();
                        }
                    }
                    Some("command_execution") => {
                        let status = tool_call_status(item.get("status").and_then(Value::as_str));
                        let slot = exec_part_slot(&mut parts, &mut index, item_id, || {
                            TurnPart::ToolCall {
                                call_id: item_id.to_owned(),
                                name: "bash".to_owned(),
                                status,
                                input: None,
                                output: None,
                                exit_code: None,
                                diff: None,
                                error: None,
                                meta: None,

                            subagent: None,}
                        });
                        if let TurnPart::ToolCall {
                            status: status_slot,
                            input: input_slot,
                            output: output_slot,
                            exit_code: exit_code_slot,
                            ..
                        } = &mut parts[slot]
                        {
                            *status_slot = status;
                            if let Some(input) = command_input(item) {
                                *input_slot = Some(input);
                            }
                            if let Some(output) =
                                item.get("aggregated_output").and_then(Value::as_str)
                            {
                                *output_slot = Some(output.to_owned());
                            }
                            if let Some(exit_code) = item.get("exit_code").and_then(Value::as_i64) {
                                *exit_code_slot = Some(exit_code);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("turn.completed") => {
                let raw_usage = event.get("usage");
                let token = |key: &str| {
                    raw_usage
                        .and_then(|usage| usage.get(key))
                        .and_then(Value::as_u64)
                };
                let mapped = TurnPart::Usage {
                    input_tokens: token("input_tokens"),
                    output_tokens: token("output_tokens"),
                    cached_input_tokens: token("cached_input_tokens"),
                    reasoning_tokens: token("reasoning_output_tokens"),
                    context_window: None,
                    used_tokens: None,
                    provider: None,
                    model: None,
                };
                if usage_has_tokens(&mapped) {
                    usage = Some(mapped);
                }
            }
            _ => {}
        }
    }
    if let Some(usage) = usage {
        parts.push(usage);
    }
    parts
}

fn exec_part_slot<F>(
    parts: &mut Vec<TurnPart>,
    index: &mut HashMap<String, usize>,
    item_id: &str,
    make: F,
) -> usize
where
    F: FnOnce() -> TurnPart,
{
    if let Some(slot) = index.get(item_id) {
        return *slot;
    }
    let slot = parts.len();
    parts.push(make());
    index.insert(item_id.to_owned(), slot);
    slot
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
    fn native_session_id(&self, session_id: &str) -> Option<String> { self.sessions.get(session_id).cloned() }

    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        match &mut self.transport {
            CodexTransport::Stdio(server) => server.is_disconnected(),
            CodexTransport::DaemonProxy(_) => true,
            CodexTransport::Recorded(_) => false,
        }
    }
    fn input_config(
        &mut self,
        session_id: &str,
    ) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, AdapterError> {
        use pharos_protocol::session_config::{
            InputConfigField, InputModelOption, SessionInputConfig,
        };
        let thread_id = self.thread_id(session_id)?;
        let thread = self
            .transport
            .request(
                json!(format!("input-config-thread-{}", uuid::Uuid::new_v4())),
                "thread/read",
                json!({"threadId":thread_id,"includeTurns":false}),
            )
            .ok();
        let thread = thread
            .as_ref()
            .map(|v| v.get("thread").unwrap_or(v))
            .filter(|v| v.get("id").and_then(Value::as_str) == Some(thread_id.as_str()));
        let current = |key: &str| {
            thread
                .and_then(|v| v.get(key))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let catalog = self
            .transport
            .request(
                json!(format!("input-config-models-{}", uuid::Uuid::new_v4())),
                "model/list",
                json!({"limit":100}),
            )
            .ok();
        let complete = catalog.as_ref().is_some_and(|v| {
            v.get("data").and_then(Value::as_array).is_some()
                && v.get("nextCursor").is_some_and(Value::is_null)
        });
        let mut models = Vec::new();
        if complete {
            if let Some(entries) = catalog.as_ref().and_then(|v| v["data"].as_array()) {
                for item in entries {
                    if item.get("hidden").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    let Some(id) = item
                        .get("model")
                        .and_then(Value::as_str)
                        .filter(|x| !x.is_empty())
                    else {
                        continue;
                    };
                    let efforts = item
                        .get("supportedReasoningEfforts")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.get("reasoningEffort").and_then(Value::as_str))
                                .filter(|x| !x.is_empty())
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    let default_reasoning_effort = item
                        .get("defaultReasoningEffort")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    models.push(InputModelOption {
                        id: id.to_owned(),
                        reasoning_efforts: efforts,
                        default_reasoning_effort,
                    });
                }
            }
        }
        // Ambiguous provider identifiers cannot safely authorize a choice.
        let mut ids = std::collections::HashSet::new();
        if models.iter().any(|model| !ids.insert(&model.id)) {
            models.clear();
        }
        let pending = self
            .pending_input
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        let effective = pending.0.clone().or_else(|| current("model"));
        let efforts = effective
            .as_ref()
            .and_then(|id| models.iter().find(|m| &m.id == id))
            .map(|m| m.reasoning_efforts.clone())
            .unwrap_or_default();
        let field = |current: Option<String>,
                     pending: Option<String>,
                     options: Vec<String>,
                     reason: &str| {
            let writable = !options.is_empty();
            InputConfigField {
                current,
                pending,
                options,
                writable,
                reason: if writable { None } else { Some(reason.into()) },
                scope: "nextTurn".into(),
            }
        };
        let unknown = || field(None, None, Vec::new(), "notReportedByProvider");
        Ok(Some(SessionInputConfig {
            supports_combined_model_and_effort: true,
            model: field(
                current("model"),
                pending.0,
                models.iter().map(|m| m.id.clone()).collect(),
                "modelCatalogUnavailable",
            ),
            reasoning_effort: field(
                current("reasoningEffort"),
                pending.1,
                efforts,
                "reasoningOptionsUnavailable",
            ),
            approval_policy: unknown(),
            sandbox: unknown(),
            mode: unknown(),
            models,
        }))
    }
    fn set_input_config(
        &mut self,
        session_id: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), AdapterError> {
        let view = self
            .input_config(session_id)?
            .ok_or_else(|| AdapterError::new("input configuration unavailable"))?;
        if let Some(model) = model {
            if !view.models.iter().any(|m| m.id == model) {
                return Err(AdapterError::new("model not in current provider catalog")
                    .with_code("invalidRequest"));
            }
        }
        let chosen = model
            .map(str::to_owned)
            .or(view.model.pending.clone())
            .or(view.model.current.clone());
        let mut chosen_effort = effort
            .map(str::to_owned)
            .or(view.reasoning_effort.pending.clone());
        if model.is_some() && chosen_effort.is_none() {
            let choice = chosen
                .as_ref()
                .and_then(|id| view.models.iter().find(|m| &m.id == id))
                .ok_or_else(|| {
                    AdapterError::new("model unavailable").with_code("invalidRequest")
                })?;
            chosen_effort = view
                .reasoning_effort
                .current
                .clone()
                .filter(|v| choice.reasoning_efforts.contains(v))
                .or_else(|| {
                    choice
                        .default_reasoning_effort
                        .clone()
                        .filter(|v| choice.reasoning_efforts.contains(v))
                });
            if chosen_effort.is_none() && !choice.reasoning_efforts.is_empty() {
                return Err(AdapterError::new("select reasoning effort for this model")
                    .with_code("invalidRequest"));
            }
        }
        if let Some(value) = &chosen_effort {
            if !chosen
                .as_ref()
                .and_then(|id| view.models.iter().find(|m| &m.id == id))
                .is_some_and(|m| m.reasoning_efforts.contains(value))
            {
                return Err(
                    AdapterError::new("reasoning effort not supported by selected model")
                        .with_code("invalidRequest"),
                );
            }
        }
        let entry = self.pending_input.entry(session_id.to_owned()).or_default();
        if let Some(value) = model {
            entry.0 = Some(value.to_owned())
        }
        if chosen_effort.is_some() {
            entry.1 = chosen_effort
        }
        Ok(())
    }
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

    fn supports_resume(&self) -> bool {
        true
    }

    fn resume_session(&mut self, request: StartSessionRequest, vendor_session_id: &str) -> Result<StartedSession, AdapterError> {
        self.resume_checked(request, vendor_session_id, None)
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        let (method, mut params) = match mode {
            PromptMode::Queue => {
                // Queue turns require an idle thread; starting while active is a
                // known Codex race (empty rollout / immediate failed turn).
                self.wait_until_idle(session_id, Duration::from_secs(45)).map_err(|error| {
                    if error.is_pre_send() && self.pending_input.contains_key(session_id) { error.with_code("pendingInputNotDispatched") } else { error }
                })?;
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
                    self.wait_until_idle(session_id, Duration::from_secs(45)).map_err(|error| {
                        if error.is_pre_send() && self.pending_input.contains_key(session_id) { error.with_code("pendingInputNotDispatched") } else { error }
                    })?;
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
        if method == "turn/start" {
            if let Some((model, effort)) = self.pending_input.get(session_id) {
                if let Some(value) = model {
                    params["model"] = json!(value);
                }
                if let Some(value) = effort {
                    params["effort"] = json!(value);
                }
            }
        }
        let steered_turn = if method == "turn/steer" {
            self.active_turns.get(session_id).cloned()
        } else {
            None
        };
        let result = self.transport.request(
            Value::from(format!("turn-{}", uuid::Uuid::new_v4())),
            method,
            params,
        );
        // A transport failure can occur after the provider accepted the turn.
        // Never report the selection as certainly still pending in that case.
        if method == "turn/start" && !result.as_ref().is_err_and(|error| error.is_pre_send()) {
            self.pending_input.remove(session_id);
        }
        let result = result.map_err(|error| {
            if method == "turn/start" && error.is_pre_send() && self.pending_input.contains_key(session_id) {
                error.with_code("pendingInputNotDispatched")
            } else { error }
        })?;
        let turn = result.get("turn").cloned().unwrap_or(result);
        let turn_id = turn
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or(steered_turn)
            .ok_or_else(|| AdapterError::new("turn/start missing turn id"))?;
        self.active_turns
            .insert(session_id.to_owned(), turn_id.clone());
        // turn/started et al. are pumped while the transport waits for the response.
        self.drain_notifications_for_surface();
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active_turns.get(session_id).cloned()
    }

    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        true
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
        // An interrupt ACK is not a terminal event. Retain ownership until the
        // exact native terminal can be correlated by wait_turn.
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
            self.drain_notifications_for_surface();
            if let Some(outcome) = self.native_terminal_outcome(session_id, &thread_id, turn_id) {
                return Ok(outcome);
            }
            let read = self.read_thread(&thread_id, true);
            self.drain_notifications_for_surface();
            if let Some(outcome) = self.native_terminal_outcome(session_id, &thread_id, turn_id) {
                return Ok(outcome);
            }
            match read {
                Ok(thread) => {
                    // Fold notifications that arrived while the read was in flight
                    // before building the outcome, so the final deltas/usage are not
                    // dropped from `TurnOutcome.parts`.
                    self.drain_notifications_for_surface();
                    self.ingest_thread_for_surface(session_id, &thread);
                    let turns = self.parse_turns(&thread);
                    if let Some(found) = turns.into_iter().find(|t| t.turn_id == turn_id)
                        && found.status.is_terminal()
                        // Historical reads can reconstruct a just-started turn
                        // as interrupted before its native task begins. Only a
                        // matching native terminal event can finish submitted work.
                        && !self.active_turns.get(session_id).is_some_and(|active| active == turn_id)
                    {
                        if found.status != TurnStatus::Completed {
                            // Keep failure attribution even when optional verbose
                            // tracing is off. Metadata only: never prompt/output
                            // bodies or the vendor's potentially sensitive error.
                            eprintln!(
                                "pharos_codex_terminal {}",
                                json!({
                                    "source":"vendor_history", "threadId":thread_id,
                                    "turnId":found.turn_id, "status":found.raw_status,
                                    "threadStatus":thread.get("status"),
                                    "vendorErrorPresent":found.vendor_error.is_some()
                                })
                            );
                        }
                        self.active_turns.remove(session_id);
                        return Ok(found);
                    }
                }
                Err(error) if is_benign_thread_read_race(&error.message) => {
                    // A genuinely empty rollout can race the first read.
                    last_error = Some(error.message);
                }
                Err(error) => {
                    // A broken observer is not a slow provider turn. Otherwise
                    // the Session service retries its 250ms slices forever and
                    // leaves submitted work looking active after disconnection.
                    return Err(error.with_code("providerObservationFailed"));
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
        // Parts for turns whose notifications were already queued must be folded in
        // first; the thread snapshot then fills/overrides item payloads by item id.
        self.drain_notifications_for_surface();
        let thread = self.read_thread(&thread_id, true)?;
        self.ingest_thread_for_surface(session_id, &thread);
        self.drain_notifications_for_surface();
        let mut turns = self.parse_turns(&thread);
        for turn in &mut turns {
            if let Some(native) =
                self.native_terminal_outcome(session_id, &thread_id, &turn.turn_id)
            {
                *turn = native;
            } else if self
                .active_turns
                .get(session_id)
                .is_some_and(|active| active == &turn.turn_id)
            {
                // Retain raw history for diagnosis without terminalizing work.
                turn.status = TurnStatus::InProgress;
            }
        }
        Ok(turns)
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        // Honest streaming preview at provider-poll granularity: only what the real
        // App Server frames already proved for the in-flight turn.
        let turn_id = self.active_turns.get(session_id)?.clone();
        let accumulator = self.turn_parts.get(&turn_id)?;
        let parts = accumulator.parts();
        if parts.is_empty() {
            return None;
        }
        Some(TurnOutcome {
            turn_id,
            status: TurnStatus::InProgress,
            raw_status: "inProgress".to_owned(),
            assistant_text: accumulator.preview_text(),
            vendor_error: None,
            parts,
        })
    }

    fn take_native_questions(&mut self) -> Vec<pharos_api::NativeQuestionRequest> {
        // Every Session shares this connection. Only the provider's explicit
        // threadId can identify the owner of an approval/question. Missing,
        // unknown or ambiguous correlation stays unroutable; never borrow
        // another Session's authority merely because it is present in the map.
        let sessions = &self.sessions;
        self.transport
            .take_native_question_frames()
            .into_iter()
            .map(|(native_id, method, payload)| {
                let session_id = payload
                    .get("threadId")
                    .and_then(Value::as_str)
                    .filter(|thread| !thread.is_empty())
                    .and_then(|thread| {
                        let mut matches = sessions
                            .iter()
                            .filter(|(_, native)| native.as_str() == thread);
                        let (owner, _) = matches.next()?;
                        matches.next().is_none().then(|| owner.clone())
                    })
                    .unwrap_or_default();
                pharos_api::NativeQuestionRequest {
                    native_id,
                    method,
                    payload,
                    session_id,
                }
            })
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

    fn lifecycle_capabilities(
        &self,
    ) -> pharos_protocol::session_lifecycle::SessionLifecycleCapabilities {
        pharos_protocol::session_lifecycle::lifecycle_capabilities_for(AdapterKind::Codex)
    }

    fn set_archived(
        &mut self,
        session_id: &str,
        archived: bool,
        stop_activity: bool,
    ) -> Result<(), AdapterError> {
        let thread_id = self.thread_id(session_id)?;
        if !archived {
            let _ = self.transport.request(
                Value::from("thread-unarchive"),
                "thread/unarchive",
                json!({ "threadId": thread_id }),
            )?;
            return Ok(());
        }
        if self.active_turns.contains_key(session_id) && !stop_activity {
            return Err(AdapterError::new("session still has an active turn")
                .with_code("sessionActive")
                .with_activity(vec![
                    pharos_protocol::session_lifecycle::SessionActivityItem {
                        kind: "turn".into(),
                        id: self.active_turns.get(session_id).cloned(),
                        label: "The turn in progress".into(),
                    },
                ]));
        }
        if self.active_turns.contains_key(session_id) && stop_activity {
            let _ = self.interrupt(session_id);
        }
        let _ = self.transport.request(
            Value::from("thread-archive"),
            "thread/archive",
            json!({ "threadId": thread_id }),
        )?;
        Ok(())
    }

    fn delete_session(
        &mut self,
        session_id: &str,
        confirm_session_id: &str,
    ) -> Result<bool, AdapterError> {
        if confirm_session_id != session_id {
            return Err(
                AdapterError::new("confirmSessionId does not match sessionId")
                    .with_code("invalidRequest"),
            );
        }
        let thread_id = self.thread_id(session_id)?;
        let _ = self.transport.request(
            Value::from("thread-delete"),
            "thread/delete",
            json!({ "threadId": thread_id }),
        )?;
        self.sessions.remove(session_id);
        self.pending_input.remove(session_id);
        self.active_turns.remove(session_id);
        self.surface_state.remove(session_id);
        self.surface_thread_fingerprints.remove(session_id);
        Ok(true)
    }

    fn close(&mut self) {
        self.transport.close();
        self.sessions.clear();
        self.pending_input.clear();
        self.active_turns.clear();
        self.surface_items.clear();
        self.surface_state.clear();
        self.surface_thread_fingerprints.clear();
        self.turn_parts.clear();
        self.turn_parts_order.clear();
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

fn validate_bound_thread(thread: &Value, id: &str, source: &Path, cwd: &Path) -> Result<(), AdapterError> {
    let matches_path = |key: &str, expected: &Path| thread.get(key).and_then(Value::as_str).and_then(|v| Path::new(v).canonicalize().ok()).as_deref() == Some(expected);
    if thread.get("id").and_then(Value::as_str) != Some(id) || !matches_path("path", source) || !matches_path("cwd", cwd) {
        return Err(AdapterError::new("Codex source binding mismatch"));
    }
    Ok(())
}

// Inspect filenames only. A matching ID is ambiguous even if the new home also
// contains it, so do not issue thread/resume to either source automatically.
fn legacy_rollout_contains(root: &Path, id: &str) -> std::io::Result<bool> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && dir == root => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(std::io::Error::other("legacy source contains a symlink"));
            }
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("rollout-") && name.ends_with(".jsonl") && name.contains(id) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// Convenience: msg-test data directory root for live evidence.
pub fn msg_test_root() -> PathBuf {
    crate::resolve::home_dir().join("personal/pharos-msg-test")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{CodexTransport, RecordedAppServer};

    #[test]
    fn input_config_validates_catalog_and_applies_only_next_new_turn() {
        let server=RecordedAppServer::new()
            .respond("thread/read",json!({"thread":{"id":"thread-a","model":"model-a","reasoningEffort":"low","status":{"type":"idle"}}}))
            .respond("model/list",json!({"data":[{"model":"model-a","supportedReasoningEfforts":[{"reasoningEffort":"low"}]},{"model":"model-b","supportedReasoningEfforts":[{"reasoningEffort":"high"}]}],"nextCursor":null}))
            .respond("turn/start",json!({"turn":{"id":"turn-a"}}));
        let mut a = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        a.sessions.insert("session-a".into(), "thread-a".into());
        let view = a.input_config("session-a").unwrap().unwrap();
        assert_eq!(view.model.current.as_deref(), Some("model-a"));
        assert!(!view.approval_policy.writable);
        assert!(
            a.set_input_config("session-a", Some("model-b"), Some("low"))
                .is_err()
        );
        assert!(a.pending_input.is_empty());
        a.set_input_config("session-a", Some("model-b"), Some("high"))
            .unwrap();
        let pending = a.input_config("session-a").unwrap().unwrap();
        assert_eq!(pending.model.pending.as_deref(), Some("model-b"));
        assert_eq!(pending.reasoning_effort.options, vec!["high"]);
        a.send_prompt("session-a", "fixture", PromptMode::Queue)
            .unwrap();
        let request = a
            .transport()
            .as_recorded()
            .unwrap()
            .request_for("turn/start")
            .unwrap();
        assert_eq!(request.params["threadId"], "thread-a");
        assert_eq!(request.params["model"], "model-b");
        assert_eq!(request.params["effort"], "high");
        assert!(a.pending_input.is_empty());
    }

    #[test]
    fn incomplete_model_catalog_is_never_writable() {
        let server = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"thread-a"}}))
            .respond(
                "model/list",
                json!({"data":[{"model":"model-a"}],"nextCursor":"more"}),
            );
        let mut a = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        a.sessions.insert("session-a".into(), "thread-a".into());
        let view = a.input_config("session-a").unwrap().unwrap();
        assert!(!view.model.writable);
        assert!(
            a.set_input_config("session-a", Some("model-a"), None)
                .is_err()
        );
        assert!(a.input_config("unowned").is_err());
    }

    #[test]
    fn pending_input_stays_for_steer_but_not_an_uncertain_start() {
        let server = RecordedAppServer::new()
            .respond("turn/steer", json!({}))
            .respond("thread/read", json!({"thread":{"id":"thread-a","status":{"type":"idle"}}}))
            .respond_error("turn/start", "connection lost");
        let mut a = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        a.sessions.insert("session-a".into(), "thread-a".into());
        a.pending_input.insert("session-a".into(), (Some("model-a".into()), Some("high".into())));
        a.active_turns.insert("session-a".into(), "turn-a".into());
        a.send_prompt("session-a", "fixture", PromptMode::Steer).unwrap();
        assert!(a.pending_input.contains_key("session-a"));
        let steer = a.transport().as_recorded().unwrap().request_for("turn/steer").unwrap();
        assert!(steer.params.get("model").is_none());
        assert!(steer.params.get("effort").is_none());
        a.active_turns.remove("session-a");
        assert!(a.send_prompt("session-a", "fixture", PromptMode::Queue).is_err());
        assert!(!a.pending_input.contains_key("session-a"));
    }

    #[test]
    fn pending_input_survives_proven_pre_send_failure() {
        for fail_method in ["thread/read", "turn/start"] {
            let server = RecordedAppServer::new()
                .respond("thread/read", json!({"thread":{"id":"thread-a","status":{"type":"idle"}}}))
                .respond_pre_send_error(fail_method);
            let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
            adapter.sessions.insert("s".into(), "thread-a".into());
            adapter.pending_input.insert("s".into(), (Some("model-a".into()), Some("high".into())));
            let error = adapter.send_prompt("s", "fixture", PromptMode::Queue).unwrap_err();
            assert!(error.is_pre_send());
            assert_eq!(error.code, Some("pendingInputNotDispatched"));
            assert_eq!(adapter.pending_input.get("s"), Some(&(Some("model-a".into()), Some("high".into()))));
        }
    }

    fn adapter() -> CodexSessionAdapter {
        let server =
            RecordedAppServer::new().respond("thread/start", json!({"thread": {"id": "thr-1"}}));
        CodexSessionAdapter::from_transport(CodexTransport::recorded(server))
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn source_bound_version_requires_exact_verified_release() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-version-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("codex");
        std::fs::write(&exe, "#!/bin/sh\nprintf 'codex-cli 0.174.0\\n'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(source_bound_version_at(&exe));
        std::fs::write(&exe, "#!/bin/sh\nprintf 'codex-cli 0.175.0\\n'\n").unwrap();
        assert!(!source_bound_version_at(&exe));
        std::fs::write(&exe, "#!/bin/sh\nprintf 'codex-cli 0.174.0\\n'\nexit 1\n").unwrap();
        assert!(!source_bound_version_at(&exe));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn source_bound_resume_checks_home_path_cwd_and_provider_reply() {
        let root = std::env::temp_dir().join(format!("pharos-bound-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let sessions = home.join("sessions");
        let cwd = root.join("work");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        let source = sessions.join("rollout.jsonl");
        std::fs::write(&source, "{}").unwrap();
        let home = home.canonicalize().unwrap();
        let cwd = cwd.canonicalize().unwrap();
        let source = source.canonicalize().unwrap();
        let metadata = json!({"thread":{"id":"018f6cd0-1234-7123-8123-123456789abc","path":source,"cwd":cwd}});
        let resume_ok = json!({"thread":metadata["thread"],"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}});
        let request = StartSessionRequest {workspace_path:cwd.display().to_string(), model:None, mode:None};
        let make = |read: Value, resume: Value| {
            let server = RecordedAppServer::new().respond("thread/read",read).respond("thread/resume",resume);
            let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
            adapter.bound_home = Some(home.clone());
            adapter
        };
        let mut good = make(metadata.clone(), resume_ok.clone());
        assert_eq!(good.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).unwrap().vendor_thread_id, "018f6cd0-1234-7123-8123-123456789abc");
        assert_eq!(good.transport().as_recorded().unwrap().methods(), ["thread/read", "thread/resume"]);
        let resume = good.transport().as_recorded().unwrap().request_for("thread/resume").unwrap();
        assert_eq!(resume.params["approvalPolicy"], "on-request");
        assert_eq!(resume.params["sandbox"], json!({"read-only": {}}));
        assert_eq!(resume.params["excludeTurns"], true);
        assert_eq!(resume.params["cwd"], cwd.display().to_string());
        let mut wrong_home = make(metadata.clone(), metadata.clone());
        assert!(wrong_home.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &root, &source, &cwd).is_err());
        assert!(wrong_home.transport().as_recorded().unwrap().methods().is_empty());
        let mut unsafe_mode = make(metadata.clone(), metadata.clone());
        let mut unsafe_request = request.clone();
        unsafe_request.mode = Some("yolo".into());
        assert!(unsafe_mode.resume_source_bound(unsafe_request, "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
        assert!(unsafe_mode.transport().as_recorded().unwrap().methods().is_empty());
        let mut wrong_read = make(json!({"thread":{"id":"other","path":source,"cwd":cwd}}), metadata.clone());
        assert!(wrong_read.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
        assert_eq!(wrong_read.transport().as_recorded().unwrap().methods(), ["thread/read"]);
        let server = RecordedAppServer::new().respond("thread/read", metadata.clone()).respond_error("thread/resume", "EOF");
        let mut uncertain = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        uncertain.bound_home = Some(home.clone());
        assert!(uncertain.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
        assert_eq!(uncertain.transport().as_recorded().unwrap().methods(), ["thread/read", "thread/resume"]);
        assert!(uncertain.transport().as_recorded().unwrap().is_closed());
        assert!(uncertain.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
        assert_eq!(uncertain.transport().as_recorded().unwrap().methods(), ["thread/read", "thread/resume"]);
        // A named permission profile may widen the resumed session (Codex 0.174
        // applies it instead of the requested read-only sandbox); danger-full-access
        // and approval-policy drift stay refused.
        let mut widened = make(metadata.clone(), json!({"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"workspaceWrite","networkAccess":true},"activePermissionProfile":{"id":"abion_dev"},"thread":metadata["thread"].clone()}));
        assert!(widened.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_ok());
        for bad in [json!({"approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"readOnly"}}), json!({"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"workspaceWrite"}}), json!({"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"}}), json!({})] {
            let mut denied = make(metadata.clone(), bad);
            assert!(denied.resume_source_bound(request.clone(), "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
            assert!(denied.sessions.is_empty());
            assert!(denied.transport().as_recorded().unwrap().is_closed());
        }
        let mut wrong_result = make(metadata, json!({"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false},"thread":{"id":"018f6cd0-1234-7123-8123-123456789abc","path":source,"cwd":root}}));
        assert!(wrong_result.resume_source_bound(request, "018f6cd0-1234-7123-8123-123456789abc", &home, &source, &cwd).is_err());
        assert!(wrong_result.sessions.is_empty());
        assert!(wrong_result.transport().as_recorded().unwrap().is_closed());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_requires_matching_returned_identity() {
        for reply in [json!({"thread": {}}), json!({"thread": {"id":"other"}})] {
            let server = RecordedAppServer::new().respond("thread/resume", reply);
            let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
            let result = adapter.resume_session(
                StartSessionRequest {
                    workspace_path: "/tmp".into(),
                    model: None,
                    mode: None,
                },
                "expected",
            );
            assert!(result.is_err());
            assert!(adapter.sessions.is_empty());
            assert_eq!(
                adapter.transport().as_recorded().unwrap().methods(),
                ["thread/resume"]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn resume_eof_does_not_start_a_second_process_or_repeat_request() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-resume-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let executable = dir.join("fake-codex");
        let attempts = dir.join("attempts");
        let script = format!(
            r##"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *pharos-initialize*) printf '%s\n' '{{"jsonrpc":"2.0","id":"pharos-initialize","result":{{}}}}' ;;
    *thread-resume*) printf 'resume\n' >> '{}'; exit 0 ;;
  esac
done
"##,
            attempts.display()
        );
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let server = crate::transport::StdioAppServer::connect_with_env(&executable, None).unwrap();
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::Stdio(server));
        let result = adapter.resume_session(
            StartSessionRequest {
                workspace_path: "/tmp".into(),
                model: None,
                mode: None,
            },
            "expected",
        );
        assert!(result.is_err());
        assert!(adapter.sessions.is_empty());
        assert_eq!(std::fs::read_to_string(attempts).unwrap(), "resume\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_home_collision_refuses_before_default_home_resume() {
        let root = std::env::temp_dir().join(format!("pharos-legacy-{}", uuid::Uuid::new_v4()));
        let dir = root.join("sessions/2026/12/01");
        std::fs::create_dir_all(&dir).unwrap();
        let id = "01a233b0-55e4-7603-b96d-0866bd5333dc";
        std::fs::write(
            dir.join(format!("rollout-2026-12-01T22-18-00-{id}.jsonl")),
            "",
        )
        .unwrap();
        // Even when the default home would accept the same ID, no RPC may be sent.
        let server = RecordedAppServer::new().respond("thread/resume", json!({"thread":{"id":id}}));
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server))
            .guard_legacy_home(root.clone());
        let err = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: "/tmp".into(),
                    model: None,
                    mode: None,
                },
                id,
            )
            .unwrap_err();
        assert!(err.message.contains("legacy Node home"));
        if let CodexTransport::Recorded(server) = adapter.transport() {
            assert!(server.request_for("thread/resume").is_none());
        } else {
            panic!("expected recorded transport");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reading_cached_terminal_does_not_clear_a_newer_active_turn() {
        let mut adapter = adapter();
        adapter.sessions.insert("s".into(), "native".into());
        adapter.active_turns.insert("s".into(), "new-turn".into());
        adapter.terminal_events.insert(
            ("native".into(), "old-turn".into()),
            json!({"id":"old-turn","status":"completed","items":[]}),
        );
        assert!(
            adapter
                .native_terminal_outcome("s", "native", "old-turn")
                .is_some()
        );
        assert_eq!(
            adapter.active_turns.get("s").map(String::as_str),
            Some("new-turn")
        );
    }

    #[test]
    fn steer_accepts_success_without_a_new_turn_object() {
        let server = RecordedAppServer::new().respond("turn/steer", json!({}));
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        adapter.sessions.insert("s".into(), "native".into());
        adapter.active_turns.insert("s".into(), "current".into());
        let result = adapter
            .send_prompt("s", "continue", PromptMode::Steer)
            .unwrap();
        assert_eq!(result.turn_id, "current");
        let request = adapter
            .transport()
            .as_recorded()
            .unwrap()
            .request_for("turn/steer")
            .unwrap();
        assert_eq!(request.params["expectedTurnId"], "current");
    }

    #[test]
    fn disconnected_idle_probe_proves_prompt_was_not_sent() {
        let server = RecordedAppServer::new().respond_error("thread/read", "Broken pipe");
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        adapter.sessions.insert("s".into(), "native".into());
        let error = adapter
            .send_prompt("s", "must not duplicate", PromptMode::Queue)
            .unwrap_err();
        assert!(error.is_pre_send());
        assert!(
            adapter
                .transport()
                .as_recorded()
                .unwrap()
                .request_for("turn/start")
                .is_none()
        );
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

    #[test]
    fn codex_lifecycle_archive_restore_delete_and_session_active() {
        let server = RecordedAppServer::new()
            .respond("thread/start", json!({"thread": {"id": "thr-lc"}}))
            .respond("thread/archive", json!({}))
            .respond("thread/unarchive", json!({}))
            .respond("thread/delete", json!({}));
        let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(server));
        let caps = adapter.lifecycle_capabilities();
        assert!(caps.archive.supported && caps.restore.supported && caps.delete.supported);

        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: "/tmp/pharos-codex-lifecycle".into(),
                model: None,
                mode: None,
            })
            .expect("thread/start");

        // Running turn refuses archive unless stop_activity is true.
        adapter
            .active_turns
            .insert(started.session_id.clone(), "turn-1".into());
        let active_err = adapter
            .set_archived(&started.session_id, true, false)
            .unwrap_err();
        assert_eq!(active_err.code, Some("sessionActive"));
        assert!(!active_err.activity.is_empty());

        adapter.active_turns.remove(&started.session_id);
        adapter
            .set_archived(&started.session_id, true, false)
            .expect("archive");
        adapter
            .set_archived(&started.session_id, false, false)
            .expect("unarchive");
        assert!(
            adapter
                .delete_session(&started.session_id, &started.session_id)
                .expect("delete")
        );
        assert!(
            adapter
                .delete_session(&started.session_id, &started.session_id)
                .is_err()
        );
    }
}

#[cfg(test)]
mod native_question_attribution_tests {
    use super::*;
    use crate::transport::RecordedAppServer;
    use pharos_agent_session::SessionAdapter;

    fn adapter() -> CodexSessionAdapter {
        let mut adapter =
            CodexSessionAdapter::from_transport(CodexTransport::recorded(RecordedAppServer::new()));
        adapter
            .sessions
            .insert("public-a".into(), "native-a".into());
        adapter
            .sessions
            .insert("public-b".into(), "native-b".into());
        adapter
    }
    fn request(
        adapter: &mut CodexSessionAdapter,
        payload: Value,
    ) -> pharos_api::NativeQuestionRequest {
        adapter.transport =
            CodexTransport::recorded(RecordedAppServer::new().with_native_question(
                json!(17),
                "item/commandExecution/requestApproval",
                payload.clone(),
            ));
        let mut frames = adapter.take_native_questions();
        assert_eq!(frames.len(), 1);
        let frame = frames.pop().unwrap();
        assert_eq!(frame.native_id, json!(17));
        assert_eq!(frame.payload, payload);
        assert!(adapter.take_native_questions().is_empty());
        frame
    }
    #[test]
    fn native_questions_follow_explicit_thread_instead_of_first_session() {
        let mut adapter = adapter();
        let arbitrary = adapter.sessions.keys().next().unwrap().clone();
        let target = adapter
            .sessions
            .keys()
            .find(|key| **key != arbitrary)
            .unwrap()
            .clone();
        let native = adapter.sessions[&target].clone();
        let frame = request(
            &mut adapter,
            json!({"threadId":native,"turnId":"turn-1","itemId":"exec-1","command":"owned CLI"}),
        );
        assert_eq!(
            frame.session_id, target,
            "a permission must never acquire another Session's authority"
        );
    }
    #[test]
    fn unverifiable_native_question_never_falls_back_to_an_owned_session() {
        let mut adapter = adapter();
        for payload in [
            json!({}),
            json!({"threadId":"unknown-native"}),
            json!({"threadId":"public-a"}),
            json!({"threadId":42}),
        ] {
            assert!(request(&mut adapter, payload).session_id.is_empty());
        }
        adapter
            .sessions
            .insert("duplicate-alias".into(), "native-a".into());
        assert!(
            request(&mut adapter, json!({"threadId":"native-a"}))
                .session_id
                .is_empty()
        );
    }
    #[test]
    fn native_user_question_keeps_its_exact_thread_correlation() {
        let mut adapter = adapter();
        adapter.transport =
            CodexTransport::recorded(RecordedAppServer::new().with_native_question(
                json!(18),
                "item/tool/requestUserInput",
                json!({"threadId":"native-b","questions":[]}),
            ));
        let frame = adapter.take_native_questions().pop().unwrap();
        assert_eq!(frame.session_id, "public-b");
        assert_eq!(frame.method, "item/tool/requestUserInput");
        adapter.sessions.retain(|owner, _| owner == "public-b");
        assert!(
            request(&mut adapter, json!({"questions":[]}))
                .session_id
                .is_empty()
        );
    }
}

#[cfg(test)]
mod collaboration_projection_tests {
    use super::*;

    #[test]
    fn live_collab_updates_one_part_and_matches_history() {
        let mut acc = CodexTurnParts::default();
        let mut item = json!({"type":"collabAgentToolCall","id":"c","tool":"spawnAgent","status":"inProgress","senderThreadId":"parent","receiverThreadIds":[],"agentsStates":{}});
        acc.ingest_item(&item);
        item["status"] = json!("completed");
        item["receiverThreadIds"] = json!(["child"]);
        item["agentsStates"] = json!({"child":{"status":"running","message":null}});
        acc.ingest_item(&item);
        assert_eq!(acc.parts.len(), 1);
        assert_eq!(acc.parts[0], crate::history::projected_item(&item).unwrap());
        assert!(matches!(&acc.parts[0], TurnPart::ToolCall { status: ToolCallStatus::Completed, subagent: Some(call), .. } if call.children[0].status.as_deref() == Some("running")));
    }
}
