//! ACP stdio JSON-RPC transport for `agy acp --stdio`.
//!
//! A background reader thread owns stdout so `session/prompt` can run without
//! blocking the adapter while still allowing `session/cancel` mid-turn.

use crate::error::AdapterError;
use serde_json::{Value, json};
use pharos_protocol::session_config::NativeSessionCommand;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

#[derive(Debug, Clone)]
pub struct PromptTerminal {
    pub stop_reason: String,
    pub assistant_text: String,
    pub error: Option<String>,
    pub parts: Vec<pharos_api::TurnPart>,
}

struct SharedState {
    /// Completed JSON-RPC responses keyed by numeric id.
    responses: HashMap<u64, Result<Value, AdapterError>>,
    /// In-flight prompt request id → accumulated assistant text.
    assistant_text: HashMap<u64, String>,
    parts: HashMap<u64, pharos_adapter_acp::projection::AcpTurnParts>,
    /// Terminal prompt outcomes keyed by request id.
    prompt_terminals: HashMap<u64, PromptTerminal>,
    /// sessionId → currently active prompt request id.
    active_prompt_by_session: HashMap<String, u64>,
    notifications: VecDeque<Value>,
    commands: HashMap<String, Vec<NativeSessionCommand>>,
    child_error: Option<String>,
    reader_done: bool,
}

impl SharedState {
    fn native_commands(&self, session_id: &str) -> Option<Vec<NativeSessionCommand>> {
        if self.reader_done { return None; }
        self.commands.get(session_id).cloned()
    }
}

/// Long-running `agy acp --stdio` child.
pub struct AcpTransport {
    child: Child,
    stdin: ChildStdin,
    shared: Arc<Mutex<SharedState>>,
    cv: Arc<Condvar>,
    next_id: u64,
    closed: Arc<AtomicBool>,
    /// Retained `initialize` result for additive consumers (surface ingestion:
    /// capability/chrome evidence). Purely informational — never alters the
    /// handshake or retry behaviour.
    initialize_result: Option<Value>,
}

#[derive(Clone)]
pub struct AcpSpawnOptions {
    pub executable: PathBuf,
    pub workspace_hint: Option<PathBuf>,
    /// When set, pass `--gemini-dir` + relative `--app-data-dir` for isolation.
    pub isolated_gemini_dir: Option<PathBuf>,
    pub app_data_dir_name: String,
    pub dangerously_skip_permissions: bool,
}

impl Default for AcpSpawnOptions {
    fn default() -> Self {
        Self {
            executable: PathBuf::from("agy"),
            workspace_hint: None,
            isolated_gemini_dir: None,
            app_data_dir_name: "antigravity-cli".into(),
            dangerously_skip_permissions: false,
        }
    }
}

impl AcpTransport {
    pub fn native_commands(&self, session_id: &str) -> Option<Vec<NativeSessionCommand>> {
        let state = self.shared.lock().ok()?;
        if self.closed.load(Ordering::Acquire) { return None; }
        state.native_commands(session_id)
    }

    pub fn is_disconnected(&mut self) -> bool {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return true;
        }
        self.shared
            .lock()
            .map(|state| state.reader_done)
            .unwrap_or(false)
    }
    pub fn spawn(options: AcpSpawnOptions) -> Result<Self, AdapterError> {
        if let Some(dir) = options.isolated_gemini_dir.as_ref() {
            seed_isolated_gemini(dir, &options.app_data_dir_name)?;
        }

        let mut command = Command::new(&options.executable);
        command
            .arg("acp")
            .arg("--stdio")
            .arg("--disable-telemetry")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if options.dangerously_skip_permissions {
            command.arg("--dangerously-skip-permissions");
        }
        if let Some(gemini_dir) = options.isolated_gemini_dir.as_ref() {
            command.arg("--gemini-dir").arg(gemini_dir);
            command
                .arg("--app-data-dir")
                .arg(&options.app_data_dir_name);
        }
        let _ = options.workspace_hint;

        let mut child = command
            .spawn()
            .map_err(|error| AdapterError::new(format!("start agy acp: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("agy acp stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("agy acp stdout unavailable"))?;

        let shared = Arc::new(Mutex::new(SharedState {
            responses: HashMap::new(),
            assistant_text: HashMap::new(),
            parts: HashMap::new(),
            prompt_terminals: HashMap::new(),
            active_prompt_by_session: HashMap::new(),
            notifications: VecDeque::new(),
            commands: HashMap::new(),
            child_error: None,
            reader_done: false,
        }));
        let cv = Arc::new(Condvar::new());
        let closed = Arc::new(AtomicBool::new(false));

        let reader_shared = Arc::clone(&shared);
        let reader_cv = Arc::clone(&cv);
        let reader_closed = Arc::clone(&closed);
        thread::Builder::new()
            .name("agy-acp-reader".into())
            .spawn(move || {
                read_loop(stdout, reader_shared, reader_cv, reader_closed);
            })
            .map_err(|error| AdapterError::new(format!("spawn agy reader: {error}")))?;

        let mut transport = Self {
            child,
            stdin,
            shared,
            cv,
            next_id: 1,
            closed,
            initialize_result: None,
        };
        transport.handshake()?;
        Ok(transport)
    }

    fn handshake(&mut self) -> Result<(), AdapterError> {
        let result = self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name": "pharos", "version": "0.1.0"}
            }),
        )?;
        if result.get("protocolVersion").and_then(Value::as_u64) != Some(1) {
            return Err(AdapterError::new("AGY did not negotiate ACP protocol version 1"));
        }
        self.initialize_result = Some(result);
        self.notify("initialized", json!({}))?;
        Ok(())
    }

    /// Captured `initialize` result (ACP capabilities/`agentInfo`), if the
    /// handshake completed. Additive accessor for surface ingestion.
    pub fn initialize_result(&self) -> Option<&Value> {
        self.initialize_result.as_ref()
    }

    pub fn supports_restore(&self) -> bool {
        self.supports_load() || self.supports_resume()
    }

    fn supports_load(&self) -> bool {
        self.initialize_result.as_ref().and_then(|v| v.pointer("/agentCapabilities/loadSession"))
            .and_then(Value::as_bool) == Some(true)
    }

    fn supports_resume(&self) -> bool {
        self.initialize_result.as_ref().and_then(|v| v.pointer("/agentCapabilities/sessionCapabilities/resume"))
            .is_some_and(Value::is_object)
    }

    pub fn restore_session(&mut self, params: Value) -> Result<Value, AdapterError> {
        if self.supports_load() {
            match self.request("session/load", params.clone()) {
                Err(error) if self.supports_resume()
                    && error.code == Some("rpcMethodNotFound") => {
                        self.request("session/resume", params)
                    }
                result => result,
            }
        } else if self.supports_resume() {
            self.request("session/resume", params)
        } else {
            Err(AdapterError::new("AGY did not advertise session restoration")
                .with_code("unsupportedOperation").with_pre_send(true))
        }
    }

    fn reject_unsupported_requests(&mut self) -> Result<(), AdapterError> {
        let failure = self.shared.lock().ok().and_then(|state| state.child_error.clone());
        if let Some(error) = failure { self.close(); return Err(AdapterError::new(error)); }
        let unsupported = {
            let mut state = self.shared.lock().map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
            let mut unsupported = Vec::new();
            state.notifications.retain(|message| {
                let request = message.get("id").is_some() && message.get("method").is_some()
                    && message.get("result").is_none() && message.get("error").is_none();
                if request && message["method"] != "session/request_permission" {
                    unsupported.push(message["id"].clone());
                    false
                } else { true }
            });
            unsupported
        };
        for id in unsupported {
            self.write_json(&json!({"jsonrpc":"2.0", "id":id,
                "error":{"code":-32601,"message":"Method not found"}}))?;
        }
        Ok(())
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn write_json(&mut self, value: &Value) -> Result<(), AdapterError> {
        let mut frame =
            serde_json::to_vec(value).map_err(|error| AdapterError::new(error.to_string()))?;
        frame.push(b'\n');
        let first_written = loop {
            match self.stdin.write(&frame) {
                Ok(0) => {
                    return Err(
                        AdapterError::new("agy acp write: zero bytes written").with_pre_send(true)
                    );
                }
                Ok(n) => break n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(AdapterError::new(format!("agy acp write: {error}"))
                        .with_pre_send(error.kind() == std::io::ErrorKind::BrokenPipe));
                }
            }
        };
        if first_written < frame.len() {
            self.stdin
                .write_all(&frame[first_written..])
                .map_err(|error| {
                    AdapterError::new(format!("agy acp write: {error}")).with_pre_send(false)
                })?;
        }
        self.stdin.flush().map_err(|error| {
            AdapterError::new(format!("agy acp write: {error}")).with_pre_send(false)
        })
    }

    /// Write the reply to a server→client request (question elicitation,
    /// permission request) using the provider's original JSON-RPC id.
    pub fn respond(&mut self, id: Value, result: Value) -> Result<(), AdapterError> {
        self.write_json(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    pub fn notify(&mut self, method: &str, params: Value) -> Result<(), AdapterError> {
        self.write_json(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, AdapterError> {
        let id = self.alloc_id();
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.wait_response(id, Duration::from_secs(120))
    }

    /// Start a long-running `session/prompt` without blocking until completion.
    pub fn start_prompt_checked(
        &mut self,
        session_id: &str,
        prompt: &str,
        native_command: bool,
    ) -> Result<(u64, String), AdapterError> {
        let id = self.alloc_id();
        // Request IDs restart with each ACP process; public turn IDs must not.
        let turn_id = format!("agy-turn-{}", uuid::Uuid::new_v4());
        {
            let mut state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
            if native_command {
                let name = prompt.strip_prefix('/').and_then(|s| s.split_whitespace().next()).unwrap_or("");
                if state.reader_done || !state.commands.get(session_id).is_some_and(|commands| commands.iter().any(|command| command.name == name)) {
                    return Err(AdapterError::new("command is not available in this native session")
                        .with_code("unsupportedOperation").with_pre_send(true));
                }
            }
            state.assistant_text.insert(id, String::new());
            state.parts.insert(id, Default::default());
            state
                .active_prompt_by_session
                .insert(session_id.to_owned(), id);
        }
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": [{"type": "text", "text": prompt}]
            }
        }))?;
        Ok((id, turn_id))
    }

    pub fn cancel_session(&mut self, session_id: &str) -> Result<(), AdapterError> {
        // ACP cancel is a notification (no id); the in-flight prompt returns
        // with stopReason=cancelled.
        self.notify("session/cancel", json!({"sessionId": session_id}))
    }

    pub fn wait_prompt(
        &mut self,
        request_id: u64,
        timeout: Duration,
    ) -> Result<PromptTerminal, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.reject_unsupported_requests()?;
            {
                let state = self
                    .shared
                    .lock()
                    .map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
                if let Some(terminal) = state.prompt_terminals.get(&request_id).cloned() {
                    return Ok(terminal);
                }
                if let Some(err) = state.child_error.as_ref() {
                    return Err(AdapterError::new(err.clone()));
                }
                // Fallback: raw response without prompt_terminals (e.g. error).
                if let Some(result) = state.responses.get(&request_id) {
                    match result {
                        Ok(value) => {
                            let stop_reason = value
                                .get("stopReason")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let assistant_text = state
                                .assistant_text
                                .get(&request_id)
                                .cloned()
                                .unwrap_or_default();
                            return Ok(PromptTerminal {
                                stop_reason,
                                assistant_text,
                                error: None,
                                parts: state.parts.get(&request_id).map(|p| p.finish()).unwrap_or_default(),
                            });
                        }
                        Err(error) => return Err(error.clone()),
                    }
                }
                if state.reader_done {
                    return Err(AdapterError::new(
                        "agy acp reader exited before prompt completed",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new(format!(
                    "timed out waiting for agy prompt id={request_id}"
                )));
            }
            let state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
            let (state, _) = self
                .cv
                .wait_timeout(state, remaining.min(Duration::from_millis(500)))
                .map_err(|_| AdapterError::new("agy wait poisoned"))?;
            drop(state);
        }
    }

    /// Snapshot only the in-flight provider events for this prompt.
    pub fn peek_prompt(&self, request_id: u64) -> Option<(String, Vec<pharos_api::TurnPart>)> {
        let state = self.shared.lock().ok()?;
        if state.reader_done || !state.active_prompt_by_session.values().any(|id| *id == request_id) { return None; }
        Some((state.assistant_text.get(&request_id).cloned().unwrap_or_default(),
            state.parts.get(&request_id).map(|p| p.finish()).unwrap_or_default()))
    }

    fn wait_response(&mut self, id: u64, timeout: Duration) -> Result<Value, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.reject_unsupported_requests()?;
            // Setup RPCs have no registered Session to deliver approval UI to.
            // Decline rather than hang or silently grant an unknown request.
            let setup_permissions = {
                let mut state = self.shared.lock().map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
                let mut ids = Vec::new();
                state.notifications.retain(|message| {
                    if is_permission_request(message) { ids.push(message["id"].clone()); false } else { true }
                });
                ids
            };
            for id in setup_permissions {
                self.respond(id, json!({"outcome":{"outcome":"cancelled"}}))?;
            }

            {
                let state = self
                    .shared
                    .lock()
                    .map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
                if let Some(result) = state.responses.get(&id) {
                    return match result {
                        Ok(value) => Ok(value.clone()),
                        Err(error) => Err(error.clone()),
                    };
                }
                if let Some(err) = state.child_error.as_ref() {
                    return Err(AdapterError::new(err.clone()));
                }
                if state.reader_done {
                    return Err(AdapterError::new(
                        "agy acp reader exited before response arrived",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new(format!(
                    "timed out waiting for agy response id={id}"
                )));
            }
            let state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("agy shared lock poisoned"))?;
            let (state, _) = self
                .cv
                .wait_timeout(state, remaining.min(Duration::from_millis(500)))
                .map_err(|_| AdapterError::new("agy wait poisoned"))?;
            drop(state);
        }
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        if self.reject_unsupported_requests().is_err() { self.close(); return Vec::new(); }
        self.shared
            .lock()
            .map(|mut state| state.notifications.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn close(&mut self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Ok(mut state) = self.shared.lock() {
            state.reader_done = true;
        }
        self.cv.notify_all();
    }
}

impl Drop for AcpTransport {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_loop(
    stdout: impl std::io::Read + Send + 'static,
    shared: Arc<Mutex<SharedState>>,
    cv: Arc<Condvar>,
    closed: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        if closed.load(Ordering::SeqCst) {
            break;
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                handle_incoming(&shared, &cv, message);
                if shared.lock().map(|state| state.reader_done).unwrap_or(true) { break; }
            }
            Err(_) => break,
        }
    }
    if let Ok(mut state) = shared.lock() {
        state.reader_done = true;
    }
    cv.notify_all();
}

fn handle_incoming(shared: &Arc<Mutex<SharedState>>, cv: &Arc<Condvar>, message: Value) {
    let Ok(mut state) = shared.lock() else {
        return;
    };

    // Server→client requests are handed to the adapter for user resolution.
    if message.get("method").is_some()
        && message.get("id").is_some()
        && message.get("result").is_none()
        && message.get("error").is_none()
    {
        // Reader cannot write stdin; stash the request for the adapter.
        capture_notification(&mut state, &message);
        cv.notify_all();
        return;
    }

    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        if let Some(error) = message.get("error") {
            let detail = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string());
            let assistant_text = state.assistant_text.remove(&id).unwrap_or_default();
            let parts = state.parts.remove(&id).map(|p| p.finish()).unwrap_or_default();
            state.prompt_terminals.insert(
                id,
                PromptTerminal {
                    stop_reason: "error".into(),
                    assistant_text,
                    error: Some(detail.clone()),
                    parts,
                },
            );
            let mut adapter_error = AdapterError::new(detail);
            if error.get("code").and_then(Value::as_i64) == Some(-32601) {
                adapter_error = adapter_error.with_code("rpcMethodNotFound");
            }
            state.responses.insert(id, Err(adapter_error));
            clear_active_prompt(&mut state, id);
            cv.notify_all();
            return;
        }
        let result = message.get("result").cloned().unwrap_or(Value::Null);
        if let Some(stop_reason) = result.get("stopReason").and_then(Value::as_str) {
            let assistant_text = state.assistant_text.remove(&id).unwrap_or_default();
            let parts = state.parts.remove(&id).map(|p| p.finish()).unwrap_or_default();
            state.prompt_terminals.insert(
                id,
                PromptTerminal {
                    stop_reason: stop_reason.to_owned(),
                    assistant_text,
                    error: None,
                    parts,
                },
            );
            clear_active_prompt(&mut state, id);
        }
        state.responses.insert(id, Ok(result));
        cv.notify_all();
        return;
    }

    // Notifications (no id).
    if let Some(method) = message.get("method").and_then(Value::as_str) {
        if method == "session/update" {
            accumulate_agent_chunk(&mut state, &message);
            capture_commands(&mut state, &message);
        }
        capture_notification(&mut state, &message);
        cv.notify_all();
    }
}

fn capture_commands(state: &mut SharedState, message: &Value) {
    let Some(params) = message.get("params") else { return };
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)) else { return };
    let Some(update) = params.get("update") else { return };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("available_commands_update") { return; }
    state.commands.remove(session_id);
    let Some(commands) = update.get("availableCommands").and_then(Value::as_array) else { return };
    // Reject oversized updates instead of presenting a misleading partial catalog.
    if commands.len() > 128 || (!state.commands.contains_key(session_id) && state.commands.len() >= 256) { return; }
    let mut result = Vec::new();
    for command in commands {
        let Some(name) = command.get("name").and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(|c| c.is_control() || c.is_whitespace())) else { return };
        let Some(description) = command.get("description").and_then(Value::as_str)
            .filter(|s| s.len() <= 4096 && !s.chars().any(char::is_control)) else { return };
        let input_hint = match command.get("input") {
            None | Some(Value::Null) => None,
            Some(input) => match input.get("hint").and_then(Value::as_str)
                .filter(|s| s.len() <= 1024 && !s.chars().any(char::is_control)) {
                    Some(hint) => Some(hint.to_owned()),
                    None => return,
                },
        };
        result.push(NativeSessionCommand { name: name.to_owned(), description: description.to_owned(), input_hint });
    }
    state.commands.insert(session_id.to_owned(), result);
}

fn clear_active_prompt(state: &mut SharedState, request_id: u64) {
    state
        .active_prompt_by_session
        .retain(|_, id| *id != request_id);
}

fn accumulate_agent_chunk(state: &mut SharedState, message: &Value) {
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let update = params.get("update").cloned().unwrap_or(params.clone());
    let Some(request_id) = state.active_prompt_by_session.get(session_id).copied() else { return; };
    if let Some(parts) = state.parts.get_mut(&request_id) { parts.ingest_update(&update); }
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    if kind != "agent_message_chunk" {
        return;
    }
    let chunk = update
        .pointer("/content/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    if chunk.is_empty() {
        return;
    }
    if let Some(buf) = state.assistant_text.get_mut(&request_id) {
        buf.push_str(chunk);
    }
}

fn is_permission_request(message: &Value) -> bool {
    message["method"] == "session/request_permission" && message.get("id").is_some()
        && message.get("result").is_none() && message.get("error").is_none()
}

fn capture_notification(state: &mut SharedState, message: &Value) {
    if state.notifications.len() == MAX_PENDING_NOTIFICATIONS {
        // Stream replay must never evict a question that still needs a reply.
        if let Some(index) = state.notifications.iter().position(|v| v.get("id").is_none()) {
            state.notifications.remove(index);
        } else if message.get("id").is_none() {
            return;
        } else {
            state.child_error = Some("AGY pending request capacity exceeded".into());
            state.reader_done = true;
            return;
        }
    }
    state.notifications.push_back(message.clone());
}

/// Seed an isolated gemini-dir with only the auth material the CLI needs.
/// Never logs token contents.
fn seed_isolated_gemini(gemini_dir: &Path, app_data_name: &str) -> Result<(), AdapterError> {
    let app_data = gemini_dir.join(app_data_name);
    std::fs::create_dir_all(&app_data)
        .map_err(|error| AdapterError::new(format!("create isolated gemini dir: {error}")))?;
    let src = crate::resolve::default_gemini_dir().join("antigravity-cli");
    for name in [
        "antigravity-oauth-token",
        "settings.json",
        "installation_id",
    ] {
        let from = src.join(name);
        let to = app_data.join(name);
        if from.is_file() {
            std::fs::copy(&from, &to)
                .map_err(|error| AdapterError::new(format!("seed {name}: {error}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&from) {
                    let _ = std::fs::set_permissions(&to, meta.permissions());
                } else {
                    let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600));
                }
            }
        } else if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        }
    }
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), AdapterError> {
    std::fs::create_dir_all(to)
        .map_err(|error| AdapterError::new(format!("mkdir {}: {error}", to.display())))?;
    for entry in std::fs::read_dir(from)
        .map_err(|error| AdapterError::new(format!("read_dir {}: {error}", from.display())))?
    {
        let entry = entry.map_err(|error| AdapterError::new(format!("read_dir entry: {error}")))?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else if src.is_file() {
            std::fs::copy(&src, &dst)
                .map_err(|error| AdapterError::new(format!("copy {}: {error}", src.display())))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn turn_projection_keeps_session_and_tool_identity_during_stream() {
        let state = Arc::new(Mutex::new(SharedState {
            responses: HashMap::new(), assistant_text: HashMap::from([(1, String::new())]),
            parts: HashMap::from([(1, Default::default())]), prompt_terminals: HashMap::new(),
            active_prompt_by_session: HashMap::from([("native-a".into(), 1)]),
            notifications: VecDeque::new(), commands: HashMap::new(), child_error: None, reader_done: false,
        }));
        let cv = Arc::new(Condvar::new());
        let update = |session: &str, body: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":body}});
        handle_incoming(&state, &cv, update("other", json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"wrong"}})));
        handle_incoming(&state, &cv, update("native-a", json!({"sessionUpdate":"tool_call","toolCallId":"t1","kind":"read","status":"in_progress"})));
        handle_incoming(&state, &cv, update("native-a", json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"result"}}]})));
        let guard = state.lock().unwrap();
        assert_eq!(guard.assistant_text[&1], "");
        let parts = guard.parts[&1].finish();
        assert!(matches!(&parts[..], [pharos_api::TurnPart::ToolCall { call_id, status: pharos_api::ToolCallStatus::Completed, output: Some(output), .. }] if call_id == "t1" && output == "result"));
    }

    #[test]
    #[cfg(unix)]
    fn handshake_is_honest_and_rejects_unimplemented_client_requests() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("fake-agy");
        std::fs::write(&executable, r#"#!/usr/bin/env python3
import json,sys
initial=json.loads(sys.stdin.readline())
assert initial['params']['clientCapabilities'] == {}
print(json.dumps({'jsonrpc':'2.0','id':initial['id'],'result':{
 'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'resume':{}}}}}),flush=True)
assert json.loads(sys.stdin.readline())['method']=='initialized'
request=json.loads(sys.stdin.readline())
assert request['method']=='session/resume'
print(json.dumps({'jsonrpc':'2.0','id':'fs-request','method':'fs/read_text_file','params':{'path':'/unread'}}),flush=True)
reply=json.loads(sys.stdin.readline())
assert reply['id']=='fs-request' and reply['error']['code']==-32601
print(json.dumps({'jsonrpc':'2.0','id':'setup-permission','method':'session/request_permission','params':{'sessionId':'same-id','options':[]}}),flush=True)
permission=json.loads(sys.stdin.readline())
assert permission['id']=='setup-permission' and permission['result']['outcome']['outcome']=='cancelled'
print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'sessionId':'same-id'}}),flush=True)
for line in sys.stdin: pass
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut transport = AcpTransport::spawn(AcpSpawnOptions { executable, ..Default::default() }).unwrap();
        assert!(transport.supports_restore());
        assert!(!transport.supports_load());
        let result = transport.restore_session(json!({"sessionId":"same-id","cwd":"/repo","mcpServers":[]})).unwrap();
        assert_eq!(result["sessionId"], "same-id");
        assert!(transport.take_notifications().is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn unsupported_protocol_is_rejected_before_initialized() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("fake-v2");
        std::fs::write(&executable, r#"#!/usr/bin/env python3
import json,sys
request=json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'protocolVersion':2}}),flush=True)
assert sys.stdin.readline()==''
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let error = match AcpTransport::spawn(AcpSpawnOptions { executable, ..Default::default() }) {
            Ok(_) => panic!("unsupported protocol must not initialize"), Err(error) => error,
        };
        assert!(error.message.contains("protocol version 1"));
    }

    #[test]
    fn acp_catalog_is_session_scoped_and_preserves_notifications() {
        let state = Arc::new(Mutex::new(SharedState {
            responses: HashMap::new(), assistant_text: HashMap::new(), parts: HashMap::new(),
            prompt_terminals: HashMap::new(), active_prompt_by_session: HashMap::new(),
            notifications: VecDeque::new(), commands: HashMap::new(),
            child_error: None, reader_done: false,
        }));
        let cv = Arc::new(Condvar::new());
        let permission = json!({"jsonrpc":"2.0","id":"pending-approval","method":"session/request_permission","params":{"sessionId":"native-a"}});
        handle_incoming(&state, &cv, permission.clone());
        for _ in 0..MAX_PENDING_NOTIFICATIONS + 5 {
            handle_incoming(&state, &cv, json!({"jsonrpc":"2.0","method":"session/update","params":{}}));
        }
        {
            let mut guard = state.lock().unwrap();
            assert!(guard.notifications.iter().any(|frame| frame == &permission));
            assert!(guard.child_error.is_none());
            guard.notifications.clear();
        }
        let update = json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"native-a","update":{"sessionUpdate":"available_commands_update",
                "availableCommands":[{"name":"review","description":"Review changes", "input":{"hint":"target"}}]}}});
        handle_incoming(&state, &cv, update.clone());
        {
            let guard = state.lock().unwrap();
            assert_eq!(guard.commands["native-a"][0].description, "Review changes");
            assert_eq!(guard.commands["native-a"][0].input_hint.as_deref(), Some("target"));
            assert!(!guard.commands.contains_key("native-b"));
            assert_eq!(guard.notifications[0], update);
        }
        handle_incoming(&state, &cv, json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"native-b","update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}));
        handle_incoming(&state, &cv, json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"native-a","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"bad name","description":"x"}]}}}));
        let guard = state.lock().unwrap();
        assert!(!guard.commands.contains_key("native-a"));
        assert_eq!(guard.commands["native-b"], vec![]);
        assert_eq!(guard.notifications.len(), 3);
        drop(guard);
        let mut guard = state.lock().unwrap();
        guard.reader_done = true;
        assert_eq!(guard.native_commands("native-b"), None);
    }
}
