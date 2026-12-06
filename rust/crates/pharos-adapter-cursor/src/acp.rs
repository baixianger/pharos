//! Cursor **ACP** adapter (`agent acp`, JSON-RPC 2.0 over stdio).
//!
//! This is a *separate transport* from [`crate::cursor`] (the `agent --print`
//! argv adapter). ACP is bidirectional, so it carries real HITL:
//!
//! - `session/request_permission` — permission approval (option ids preserved);
//! - `cursor/ask_question` — blocking question (`allowMultiple`, option ids,
//!   `answered` / `skipped` / `cancelled` outcomes);
//! - `cursor/create_plan` — plan approval.
//!
//! Mapper/delivery is in `pharos-hitl::provider_questions`; this module only
//! owns the process + JSON-RPC seam and never invents a reply the CLI did not
//! ask for. Documented Cursor ACP payload envelopes are unverified in places
//! (REPORT §3.6/§5.1) — the mapper preserves ids and fails closed.
//!
//! The argv adapter remains the default `cursor` choice and claims no HITL.

use crate::resolve::resolve_agent_executable;
use crate::surface_ingest::{
    CapturedDiff, CursorSurfaceMapper, captured_diff, render_unified_diff,
};
use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{InitializeRequest, InitializeResponse},
};
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{
    AdapterManifest, NativeQuestionRequest, SurfaceAdapterKind, SurfaceIngestItem, ToolCallStatus,
    TurnPart,
};
use pharos_protocol::AdapterKind;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

/// One chunk stream observed inside a prompt turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkKind {
    Text,
    Reasoning,
}

/// Ordered [`TurnPart`] accumulation for **one** Cursor ACP prompt turn.
///
/// Fed from the real `session/update` notification stream (agent message and
/// thought chunks, `tool_call` / `tool_call_update`, `usage_update`). Contiguous
/// chunks of the same kind become one part; a tool call or any other boundary
/// closes the current chunk part, matching the real capture's event order.
/// Vendor field names (`sessionUpdate`, `toolCallId`, `rawInput`, `rawOutput`,
/// `content[].type == "diff"`, `used`/`size`) live here only and every value is
/// taken from the frame — nothing is invented, and cost is never derived.
#[derive(Debug, Default)]
struct AcpTurnParts {
    parts: Vec<TurnPart>,
    /// `toolCallId` → index into `parts` (tool_call then tool_call_update).
    tools: HashMap<String, usize>,
    open_text: Option<usize>,
    open_reasoning: Option<usize>,
    usage: Option<TurnPart>,
}

impl AcpTurnParts {
    fn ingest_update(&mut self, update: &Value) {
        let Some(session_update) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return;
        };
        match session_update {
            "agent_message_chunk" => {
                let text = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.append_chunk(ChunkKind::Text, text);
            }
            "agent_thought_chunk" => {
                let text = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.append_chunk(ChunkKind::Reasoning, text);
            }
            "tool_call" => self.on_tool_call(update),
            "tool_call_update" => self.on_tool_call_update(update),
            "usage_update" => self.on_usage(update),
            // `user_message_chunk` (replayed user input — the session layer owns
            // UserText), plan/config/session-info updates: boundaries only. Plan
            // data is a right-panel section, not a turn part.
            _ => self.close_chunks(),
        }
    }

    fn close_chunks(&mut self) {
        self.open_text = None;
        self.open_reasoning = None;
    }

    fn append_chunk(&mut self, kind: ChunkKind, text: &str) {
        if text.is_empty() {
            return;
        }
        let open = match kind {
            ChunkKind::Text => self.open_text,
            ChunkKind::Reasoning => self.open_reasoning,
        };
        if let Some(index) = open {
            match &mut self.parts[index] {
                TurnPart::Text { text: slot } if kind == ChunkKind::Text => {
                    slot.push_str(text);
                    return;
                }
                TurnPart::Reasoning { text: slot, .. } if kind == ChunkKind::Reasoning => {
                    slot.push_str(text);
                    return;
                }
                _ => {}
            }
        }
        let index = self.parts.len();
        match kind {
            ChunkKind::Text => {
                self.parts.push(TurnPart::Text {
                    text: text.to_owned(),
                });
                self.open_text = Some(index);
                self.open_reasoning = None;
            }
            ChunkKind::Reasoning => {
                self.parts.push(TurnPart::Reasoning {
                    text: text.to_owned(),
                    summary: None,
                });
                self.open_reasoning = Some(index);
                self.open_text = None;
            }
        }
    }

    fn on_tool_call(&mut self, update: &Value) {
        let Some(tool_call_id) = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.close_chunks();
        let kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
        let name = acp_tool_name(kind);
        let status = acp_tool_status(update.get("status").and_then(Value::as_str))
            .unwrap_or(ToolCallStatus::Preparing);
        let index = match self.tools.get(tool_call_id).copied() {
            Some(index) => index,
            None => {
                let index = self.parts.len();
                self.parts.push(TurnPart::ToolCall {
                    call_id: tool_call_id.to_owned(),
                    name: name.clone(),
                    status,
                    input: None,
                    output: None,
                    exit_code: None,
                    diff: None,
                    error: None,
                    meta: None,
                });
                self.tools.insert(tool_call_id.to_owned(), index);
                index
            }
        };
        if let TurnPart::ToolCall {
            name: name_slot,
            status: status_slot,
            input: input_slot,
            ..
        } = &mut self.parts[index]
        {
            *name_slot = name;
            *status_slot = status;
            if let Some(input) = raw_input(update) {
                *input_slot = Some(input);
            }
        }
    }

    fn on_tool_call_update(&mut self, update: &Value) {
        let Some(tool_call_id) = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.close_chunks();
        let kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
        let index = match self.tools.get(tool_call_id).copied() {
            Some(index) => index,
            None => {
                let index = self.parts.len();
                self.parts.push(TurnPart::ToolCall {
                    call_id: tool_call_id.to_owned(),
                    name: acp_tool_name(kind),
                    status: ToolCallStatus::Preparing,
                    input: None,
                    output: None,
                    exit_code: None,
                    diff: None,
                    error: None,
                    meta: None,
                });
                self.tools.insert(tool_call_id.to_owned(), index);
                index
            }
        };
        let status = acp_tool_status(update.get("status").and_then(Value::as_str));
        let input = raw_input(update);
        let (output, exit_code) = raw_output(update);
        // Captured ACP diff block(s) → the provider's old/new file contents. The
        // unified rendering reuses the right-panel mapper so both surfaces agree;
        // the raw block values also ride along as opaque `meta`.
        let captured = captured_diff(update);
        let diff = captured
            .as_ref()
            .and_then(|diff| render_unified_diff(diff.path.unwrap_or_default(), diff));
        let meta = captured.as_ref().map(captured_diff_meta);
        if let TurnPart::ToolCall {
            name,
            status: status_slot,
            input: input_slot,
            output: output_slot,
            exit_code: exit_code_slot,
            diff: diff_slot,
            meta: meta_slot,
            ..
        } = &mut self.parts[index]
        {
            if !kind.is_empty() {
                *name = acp_tool_name(kind);
            }
            if let Some(status) = status {
                *status_slot = status;
            }
            if let Some(input) = input {
                *input_slot = Some(input);
            }
            if let Some(output) = output {
                *output_slot = Some(output);
            }
            if let Some(exit_code) = exit_code {
                *exit_code_slot = Some(exit_code);
            }
            if let Some(diff) = diff {
                *diff_slot = Some(diff);
            }
            if let Some(meta) = meta {
                *meta_slot = Some(meta);
            }
        }
    }

    fn on_usage(&mut self, update: &Value) {
        let used = update.get("used").and_then(Value::as_u64);
        let size = update.get("size").and_then(Value::as_u64);
        if used.is_none() && size.is_none() {
            return;
        }
        // Cursor's `usage_update.cost` is a vendor USD amount, not a token count:
        // the turn-part model has no money field, so it is deliberately not mapped
        // here (cost is right-panel section data, never token-derived).
        self.usage = Some(TurnPart::Usage {
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            context_window: size,
            used_tokens: used,
            provider: None,
            model: None,
        });
    }

    /// Final ordered part list for the turn (one trailing `usage` part when the
    /// vendor reported token usage).
    fn finish(&self) -> Vec<TurnPart> {
        let mut parts = self.parts.clone();
        if let Some(usage) = &self.usage {
            parts.push(usage.clone());
        }
        parts
    }
}

/// Provider-native ACP tool kind → the part's tool name.
///
/// The real capture only proves `execute` and `edit`; the edit family names are
/// the ones the task fixes (`str_replace` behaves as an edit), everything else
/// keeps the provider's own kind verbatim.
fn acp_tool_name(kind: &str) -> String {
    match kind {
        "execute" | "terminal" => "bash".to_owned(),
        "edit" | "str_replace" => "edit".to_owned(),
        "write" => "write".to_owned(),
        "read" => "read".to_owned(),
        "search" => "search".to_owned(),
        "" => "tool".to_owned(),
        other => other.to_owned(),
    }
}

/// ACP tool status → provider-neutral status (`None` when the frame carries none,
/// so an update never resets a known status).
fn acp_tool_status(raw: Option<&str>) -> Option<ToolCallStatus> {
    match raw {
        Some("pending") => Some(ToolCallStatus::Preparing),
        Some("in_progress") | Some("inProgress") | Some("running") => Some(ToolCallStatus::Running),
        Some("completed") | Some("complete") | Some("done") => Some(ToolCallStatus::Completed),
        Some("failed") | Some("error") | Some("errored") => Some(ToolCallStatus::Failed),
        Some("cancelled") | Some("canceled") | Some("interrupted") => {
            Some(ToolCallStatus::Interrupted)
        }
        _ => None,
    }
}

/// Serialized captured `rawInput` (the provider's own tool arguments) as the raw
/// JSON arguments string.
fn raw_input(update: &Value) -> Option<String> {
    update.get("rawInput").map(Value::to_string)
}

/// Captured `rawOutput` → `(stdout ++ stderr verbatim, exitCode)`.
fn raw_output(update: &Value) -> (Option<String>, Option<i64>) {
    let Some(raw_output) = update.get("rawOutput") else {
        return (None, None);
    };
    let stdout = raw_output
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or("");
    let stderr = raw_output
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut combined = String::with_capacity(stdout.len() + stderr.len());
    combined.push_str(stdout);
    combined.push_str(stderr);
    (
        Some(combined),
        raw_output.get("exitCode").and_then(Value::as_i64),
    )
}

/// Verbatim captured diff values (`path`/`oldText`/`newText`) as opaque meta; only
/// fields the frame actually carries are included.
fn captured_diff_meta(diff: &CapturedDiff<'_>) -> Value {
    let mut entry = serde_json::Map::new();
    if let Some(path) = diff.path {
        entry.insert("path".to_owned(), Value::from(path));
    }
    if let Some(old_text) = diff.old_text {
        entry.insert("oldText".to_owned(), Value::from(old_text));
    }
    if let Some(new_text) = diff.new_text {
        entry.insert("newText".to_owned(), Value::from(new_text));
    }
    json!({ "diffs": [Value::Object(entry)] })
}

struct Shared {
    native_commands: HashMap<String, Vec<pharos_protocol::session_config::NativeSessionCommand>>,
    /// Completed JSON-RPC responses keyed by numeric id.
    responses: HashMap<u64, Result<Value, String>>,
    /// Assistant text accumulated per in-flight prompt id.
    assistant_text: HashMap<u64, String>,
    /// Ordered turn parts accumulated per in-flight prompt id.
    parts: HashMap<u64, AcpTurnParts>,
    /// sessionId -> active prompt request id.
    active_prompt: HashMap<String, u64>,
    notifications: VecDeque<Value>,
    /// Parsed `session/update` notifications awaiting surface normalization.
    /// Kept separate from `notifications` so the HITL poll and the surface ingest
    /// poll never steal each other's frames.
    surface_updates: VecDeque<Value>,
    child_error: Option<String>,
    reader_done: bool,
}

/// Long-lived `agent acp` child process.
struct AcpStdio {
    /// Opaque identity of this stdio connection, never a provider RPC id.
    connection_id: String,
    retired_connections: Vec<String>,
    child: Child,
    stdin: ChildStdin,
    shared: Arc<Mutex<Shared>>,
    cv: Arc<Condvar>,
    next_id: u64,
    closed: Arc<AtomicBool>,
    supports_load: bool,
}

impl AcpStdio {
    fn spawn(executable: &Path, args: &[String]) -> Result<Self, AdapterError> {
        let mut child = Command::new(executable)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Never leave a child's stderr pipe undrained: a verbose long
            // turn can otherwise block the provider when the pipe fills.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                AdapterError::new(format!(
                    "start cursor agent acp ({}) failed: {error}; the Cursor CLI is not available",
                    executable.display()
                ))
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("cursor acp stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("cursor acp stdout unavailable"))?;
        let shared = Arc::new(Mutex::new(Shared {
            native_commands: HashMap::new(),
            responses: HashMap::new(),
            assistant_text: HashMap::new(),
            parts: HashMap::new(),
            active_prompt: HashMap::new(),
            notifications: VecDeque::new(),
            surface_updates: VecDeque::new(),
            child_error: None,
            reader_done: false,
        }));
        let cv = Arc::new(Condvar::new());
        let closed = Arc::new(AtomicBool::new(false));
        let reader_shared = Arc::clone(&shared);
        let reader_cv = Arc::clone(&cv);
        let reader_closed = Arc::clone(&closed);
        thread::Builder::new()
            .name("cursor-acp-reader".into())
            .spawn(move || read_loop(stdout, reader_shared, reader_cv, reader_closed))
            .map_err(|error| AdapterError::new(format!("spawn cursor acp reader: {error}")))?;
        let mut transport = Self {
            connection_id: format!("acp-connection:{}", uuid::Uuid::new_v4()),
            retired_connections: Vec::new(),
            child,
            stdin,
            shared,
            cv,
            next_id: 1,
            closed,
            supports_load: false,
        };
        transport.handshake()?;
        Ok(transport)
    }

    fn handshake(&mut self) -> Result<(), AdapterError> {
        let mut params = serde_json::to_value(InitializeRequest::new(ProtocolVersion::V1))
            .map_err(|error| AdapterError::new(format!("encode ACP initialize: {error}")))?;
        params["clientCapabilities"]["elicitation"] = json!({"form": {}});
        let response = self.request("initialize", params)?;
        let response: InitializeResponse = serde_json::from_value(response).map_err(|error| {
            AdapterError::new(format!("invalid ACP initialize response: {error}"))
        })?;
        if response.protocol_version != ProtocolVersion::V1 {
            return Err(AdapterError::new(
                "ACP agent did not negotiate protocol version 1",
            ));
        }
        self.supports_load = response.agent_capabilities.load_session;
        self.notify("initialized", json!({}))?;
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
                    return Err(AdapterError::new("cursor acp write: zero bytes written")
                        .with_pre_send(true));
                }
                Ok(n) => break n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(AdapterError::new(format!("cursor acp write: {error}"))
                        .with_pre_send(error.kind() == std::io::ErrorKind::BrokenPipe));
                }
            }
        };
        if first_written < frame.len() {
            self.stdin
                .write_all(&frame[first_written..])
                .map_err(|error| {
                    AdapterError::new(format!("cursor acp write: {error}")).with_pre_send(false)
                })?;
        }
        self.stdin.flush().map_err(|error| {
            AdapterError::new(format!("cursor acp write: {error}")).with_pre_send(false)
        })
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), AdapterError> {
        self.write_json(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn respond(&mut self, id: Value, result: Value) -> Result<(), AdapterError> {
        self.write_json(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, AdapterError> {
        let id = self.alloc_id();
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.wait_response(id, Duration::from_secs(120))
    }

    /// Start a long-running prompt without blocking until completion.
    fn start_prompt_checked(
        &mut self,
        session_id: &str,
        prompt: &str,
        native_command: bool,
    ) -> Result<(u64, String), AdapterError> {
        let id = self.alloc_id();
        // A restarted ACP process reuses JSON-RPC ids, but history turn ids
        // must remain unique across reconnects and service restarts.
        let turn_id = format!("cursor-acp-turn-{}", uuid::Uuid::new_v4());
        {
            let mut state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("cursor acp lock poisoned"))?;
            if native_command {
                let name = prompt.strip_prefix('/').and_then(|s| s.split_whitespace().next()).unwrap_or("");
                if state.reader_done || !state.native_commands.get(session_id).is_some_and(|commands| commands.iter().any(|command| command.name == name)) {
                    return Err(AdapterError::new("command is not available in this native session")
                        .with_code("unsupportedOperation").with_pre_send(true));
                }
            }
            state.assistant_text.insert(id, String::new());
            state.parts.insert(id, AcpTurnParts::default());
            state.active_prompt.insert(session_id.to_owned(), id);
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

    fn cancel_session(&mut self, session_id: &str) -> Result<(), AdapterError> {
        self.notify("session/cancel", json!({"sessionId": session_id}))
    }

    fn wait_response(&mut self, id: u64, timeout: Duration) -> Result<Value, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let state = self
                    .shared
                    .lock()
                    .map_err(|_| AdapterError::new("cursor acp lock poisoned"))?;
                if let Some(result) = state.responses.get(&id) {
                    return match result {
                        Ok(value) => Ok(value.clone()),
                        Err(message) => Err(AdapterError::new(message.clone())),
                    };
                }
                if let Some(err) = state.child_error.as_ref() {
                    return Err(AdapterError::new(err.clone()));
                }
                if state.reader_done {
                    return Err(AdapterError::new(
                        "cursor acp reader exited before response arrived",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new(format!(
                    "timed out waiting for cursor acp response id={id}"
                )));
            }
            let state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("cursor acp lock poisoned"))?;
            let (state, _) = self
                .cv
                .wait_timeout(state, remaining.min(Duration::from_millis(500)))
                .map_err(|_| AdapterError::new("cursor acp wait poisoned"))?;
            drop(state);
        }
    }

    fn take_assistant_text(&mut self, id: u64) -> String {
        self.shared
            .lock()
            .map(|mut state| state.assistant_text.remove(&id).unwrap_or_default())
            .unwrap_or_default()
    }

    /// Take the accumulated ordered parts of a finished prompt turn.
    fn take_parts(&mut self, id: u64) -> Vec<TurnPart> {
        self.shared
            .lock()
            .map(|mut state| {
                state
                    .parts
                    .remove(&id)
                    .map(|parts| parts.finish())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// Peek the accumulated ordered parts of an in-flight prompt turn (no drain).
    fn peek_parts(&mut self, id: u64) -> Vec<TurnPart> {
        self.shared
            .lock()
            .map(|state| {
                state
                    .parts
                    .get(&id)
                    .map(AcpTurnParts::finish)
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// Peek the assistant text accumulated so far for an in-flight prompt turn.
    fn peek_assistant_text(&mut self, id: u64) -> String {
        self.shared
            .lock()
            .map(|state| state.assistant_text.get(&id).cloned().unwrap_or_default())
            .unwrap_or_default()
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        self.shared
            .lock()
            .map(|mut state| state.notifications.drain(..).collect())
            .unwrap_or_default()
    }

    /// Drain parsed `session/update` notifications for surface ingestion.
    fn take_surface_updates(&mut self) -> Vec<Value> {
        self.shared
            .lock()
            .map(|mut state| state.surface_updates.drain(..).collect())
            .unwrap_or_default()
    }

    fn close(&mut self) {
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

impl Drop for AcpStdio {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_loop(
    stdout: impl std::io::Read + Send + 'static,
    shared: Arc<Mutex<Shared>>,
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
            }
            Err(_) => break,
        }
    }
    if let Ok(mut state) = shared.lock() {
        state.reader_done = true;
    }
    cv.notify_all();
}

fn handle_incoming(shared: &Arc<Mutex<Shared>>, cv: &Arc<Condvar>, message: Value) {
    let Ok(mut state) = shared.lock() else {
        return;
    };
    // Server -> client request: never auto-answer. Stash it so the adapter can
    // surface the real permission/question/plan frame to a human.
    if message.get("method").is_some()
        && message.get("id").is_some()
        && message.get("result").is_none()
        && message.get("error").is_none()
    {
        capture(&mut state.notifications, &message);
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
            state.active_prompt.retain(|_, active| *active != id);
            state.responses.insert(id, Err(detail));
        } else {
            state.responses.insert(
                id,
                Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            );
            if message
                .get("result")
                .and_then(|result| result.get("stopReason"))
                .is_some()
            {
                state.active_prompt.retain(|_, active| *active != id);
            }
        }
        cv.notify_all();
        return;
    }
    if let Some(method) = message.get("method").and_then(Value::as_str) {
        if method == "session/update" {
            update_native_commands(&mut state.native_commands, &message);
            accumulate_update(&mut state, &message);
            // ACP surface state is carried by session/update only.
            capture(&mut state.surface_updates, &message);
        } else {
            capture(&mut state.notifications, &message);
        }
        cv.notify_all();
    }
}

fn update_native_commands(catalogs: &mut HashMap<String, Vec<pharos_protocol::session_config::NativeSessionCommand>>, message: &Value) {
    use pharos_protocol::session_config::NativeSessionCommand;
    let Some(params) = message.get("params") else { return };
    let Some(session) = params.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 512) else { return };
    if !catalogs.contains_key(session) && catalogs.len() >= 512 { return; }
    let Some(update) = params.get("update") else { return };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("available_commands_update") { return; }
    let Some(items) = update.get("availableCommands").and_then(Value::as_array).filter(|a| a.len() <= 512) else { catalogs.remove(session); return };
    let mut commands = Vec::new();
    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/')) else { catalogs.remove(session); return };
        let Some(description) = item.get("description").and_then(Value::as_str).filter(|s| s.len() <= 4096 && !s.chars().any(char::is_control)) else { catalogs.remove(session); return };
        let hint = item.pointer("/input/hint").and_then(Value::as_str).filter(|s| s.len() <= 1024 && !s.chars().any(char::is_control)).map(str::to_owned);
        if commands.iter().any(|c: &NativeSessionCommand| c.name == name) { catalogs.remove(session); return; }
        commands.push(NativeSessionCommand { name: name.into(), description: description.into(), input_hint: hint });
    }
    catalogs.insert(session.into(), commands);
}

/// Fold one real `session/update` frame into the in-flight prompt turn: the
/// assistant-text buffer (legacy reply contract) and the ordered turn parts.
///
/// Frames that belong to no in-flight prompt (e.g. the `session/load` replay the
/// CLI sends after the prompt result) are ignored for parts and never become a
/// turn.
fn accumulate_update(state: &mut Shared, message: &Value) {
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(update) = params.get("update").cloned() else {
        return;
    };
    let Some(request_id) = state.active_prompt.get(session_id).copied() else {
        return;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) == Some("agent_message_chunk") {
        let chunk = update
            .pointer("/content/text")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !chunk.is_empty()
            && let Some(buf) = state.assistant_text.get_mut(&request_id)
        {
            buf.push_str(chunk);
        }
    }
    if let Some(parts) = state.parts.get_mut(&request_id) {
        parts.ingest_update(&update);
    }
}

fn capture(queue: &mut VecDeque<Value>, message: &Value) {
    if queue.len() == MAX_PENDING_NOTIFICATIONS {
        let _ = queue.pop_front();
    }
    queue.push_back(message.clone());
}

/// One active prompt id + pharos turn id.
#[derive(Debug, Clone)]
struct ActiveTurn {
    request_id: u64,
    turn_id: String,
}

/// Cursor ACP session driver.
pub struct CursorAcpSessionAdapter {
    executable: PathBuf,
    args: Vec<String>,
    generic: bool,
    generic_kind: Option<AdapterKind>,
    transport: Option<AcpStdio>,
    sessions: HashMap<String, String>,
    active: HashMap<String, ActiveTurn>,
    history: HashMap<String, Vec<TurnOutcome>>,
    /// Right-panel mappers, one per session id.
    surface_mappers: HashMap<String, CursorSurfaceMapper>,
    /// Right-panel ingest items waiting for the session layer to drain them.
    surface_ingest: Vec<SurfaceIngestItem>,
}

impl CursorAcpSessionAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_agent_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable)
    }

    pub fn connect_executable(executable: &Path) -> Result<Self, AdapterError> {
        Self::connect_command(executable, vec!["acp".into()], false)
    }

    /// Connect a configured ACP v1 command without invoking a shell.
    pub fn connect_generic(executable: &Path, args: Vec<String>) -> Result<Self, AdapterError> {
        Self::connect_command(executable, args, true)
    }

    /// Reuse ACP transport while preserving the provider's public identity.
    pub fn connect_generic_for(
        executable: &Path,
        args: Vec<String>,
        kind: AdapterKind,
    ) -> Result<Self, AdapterError> {
        let mut adapter = Self::connect_command(executable, args, true)?;
        adapter.generic_kind = Some(kind);
        Ok(adapter)
    }

    fn connect_command(
        executable: &Path,
        args: Vec<String>,
        generic: bool,
    ) -> Result<Self, AdapterError> {
        let transport = AcpStdio::spawn(executable, &args)?;
        Ok(Self {
            executable: executable.to_path_buf(),
            args,
            generic,
            generic_kind: None,
            transport: Some(transport),
            sessions: HashMap::new(),
            active: HashMap::new(),
            history: HashMap::new(),
            surface_mappers: HashMap::new(),
            surface_ingest: Vec::new(),
        })
    }

    fn transport(&mut self) -> Result<&mut AcpStdio, AdapterError> {
        self.transport
            .as_mut()
            .ok_or_else(|| AdapterError::new("cursor acp transport is closed"))
    }

    fn vendor(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    fn finish_session_registration(
        &mut self,
        vendor: String,
        workspace_path: &str,
        result: &Value,
        mcp_servers: &Value,
    ) -> StartedSession {
        self.sessions.insert(vendor.clone(), vendor.clone());
        self.history.entry(vendor.clone()).or_default();
        // Right-panel surface: models/modes + the workspace root we asked for.
        let mut mapper = CursorSurfaceMapper::new(&vendor);
        let mut items = mapper.ingest_session_new(result, Some(workspace_path));
        items.extend(mapper.ingest_mcp_servers(mcp_servers));
        self.surface_ingest.append(&mut items);
        self.surface_mappers.insert(vendor.clone(), mapper);
        StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: vendor,
        }
    }
}

impl CursorAcpSessionAdapter {
    fn send_prompt_checked(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
        native_command: bool,
    ) -> Result<StartedTurn, AdapterError> {
        if self.active.contains_key(session_id) {
            let message = if matches!(mode, PromptMode::Steer) {
                "Cursor ACP does not advertise an in-turn steer operation"
            } else {
                "Cursor ACP session already has an active prompt"
            };
            return Err(AdapterError::new(message)
                .with_code("unsupportedOperation")
                .with_pre_send(true));
        }
        let vendor = self.vendor(session_id)?;
        let (request_id, turn_id) = self.transport()?.start_prompt_checked(&vendor, prompt, native_command)?;
        self.active.insert(
            session_id.to_owned(),
            ActiveTurn {
                request_id,
                turn_id: turn_id.clone(),
            },
        );
        if let Some(mapper) = self.surface_mappers.get_mut(session_id) {
            let mut items = mapper.ingest_turn_started();
            self.surface_ingest.append(&mut items);
        }
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

}

impl SessionAdapter for CursorAcpSessionAdapter {
    fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        let vendor = self.sessions.get(session_id)?;
        let state = self.transport.as_ref()?.shared.lock().ok()?;
        if state.reader_done { return None; }
        state.native_commands.get(vendor).cloned()
    }
    fn kind(&self) -> AdapterKind {
        if self.generic {
            self.generic_kind.unwrap_or(AdapterKind::Acp)
        } else {
            AdapterKind::CursorAcp
        }
    }

    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        let Some(transport) = self.transport.as_mut() else {
            return true;
        };
        if matches!(transport.child.try_wait(), Ok(Some(_))) {
            return true;
        }
        transport
            .shared
            .lock()
            .map(|state| state.reader_done)
            .unwrap_or(false)
    }

    fn manifest(&self) -> AdapterManifest {
        let mut capabilities = vec![
            "session.list".into(),
            "message.send".into(),
            "session.observe".into(),
            "turn.interrupt".into(),
        ];
        // Visible right-panel sections only (`surface:<section>`); the helper is
        // fed by the frozen cursor-acp matrix row, so unsupported sections
        // (chrome/git/documents/goal/preview) are never advertised.
        if !self.generic {
            capabilities.extend(pharos_api::surface_manifest_capabilities(
                SurfaceAdapterKind::CursorAcp,
            ));
        }
        AdapterManifest {
            id: if self.generic {
                "pharos.acp"
            } else {
                "pharos.cursor-acp"
            }
            .into(),
            kind: self.kind(),
            capabilities,
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        let workspace_path = request.workspace_path.clone();
        std::fs::create_dir_all(&workspace_path)
            .map_err(|error| AdapterError::new(format!("create workspace: {error}")))?;
        // Cursor only accepts client-supplied MCP servers (it never enumerates
        // the connected set back), so the request param is the only source.
        let mcp_servers = json!([]);
        let result = self.transport()?.request(
            "session/new",
            json!({"cwd": workspace_path.clone(), "mcpServers": mcp_servers.clone()}),
        )?;
        let vendor = result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("session/new missing sessionId"))?
            .to_owned();
        if let Some(model) = request
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            self.transport()?.request(
                "session/set_config_option",
                json!({"sessionId":vendor,"configId":"model","value":model}),
            )?;
        }
        Ok(self.finish_session_registration(vendor, &workspace_path, &result, &mcp_servers))
    }

    fn supports_resume(&self) -> bool {
        !self.generic
            || self
                .transport
                .as_ref()
                .is_some_and(|transport| transport.supports_load)
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        if self.generic && !self.supports_resume() {
            return Err(
                AdapterError::new("ACP agent did not advertise session/load")
                    .with_code("unsupportedOperation"),
            );
        }
        let vendor_id = vendor_session_id.trim().to_owned();
        if vendor_id.is_empty() {
            return Err(AdapterError::new(
                "cursor acp resume_session received empty vendor_session_id",
            ));
        }
        let workspace_path = request.workspace_path.clone();
        std::fs::create_dir_all(&workspace_path)
            .map_err(|error| AdapterError::new(format!("create workspace: {error}")))?;
        let mcp_servers = json!([]);
        let params = json!({
            "sessionId": vendor_id,
            "cwd": workspace_path.clone(),
            "mcpServers": mcp_servers.clone(),
        });
        let mut load_res = self.transport()?.request("session/load", params.clone());
        if let Err(ref err) = load_res {
            let lower = err.message.to_ascii_lowercase();
            if (lower.contains("broken pipe")
                || lower.contains("eof")
                || lower.contains("reader exited")
                || lower.contains("closed")
                || lower.contains("not running"))
                && !self.executable.as_os_str().is_empty()
            {
                let mut replacement = AcpStdio::spawn(&self.executable, &self.args)?;
                if let Some(previous) = self.transport.as_mut() {
                    replacement
                        .retired_connections
                        .append(&mut previous.retired_connections);
                    replacement
                        .retired_connections
                        .push(previous.connection_id.clone());
                }
                self.transport = Some(replacement);
                load_res = self.transport()?.request("session/load", params.clone());
            }
        }
        let result = match load_res {
            Ok(value) => value,
            Err(load_err) => {
                let lower = load_err.message.to_ascii_lowercase();
                if self.generic_kind == Some(AdapterKind::OpenCode)
                    && lower.contains("does not belong to cwd")
                {
                    return Err(AdapterError::new(format!(
                        "OpenCode refused to resume because its original workspace differs from the workspace recorded by Pharos; verify the original directory before migrating this session: {}", load_err.message
                    )).with_code("workspaceMismatch"));
                }
                if lower.contains("method not found")
                    || lower.contains("-32601")
                    || lower.contains("unsupported")
                {
                    self.transport()?.request("session/resume", params)?
                } else {
                    return Err(load_err);
                }
            }
        };
        let resolved_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or(vendor_id);
        self.active.remove(&resolved_id);
        self.active.remove(vendor_session_id);
        if let Some(mode) = request
            .mode
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            let _ = self.transport()?.request(
                "session/set_mode",
                json!({ "sessionId": resolved_id, "modeId": mode }),
            );
        }
        Ok(self.finish_session_registration(resolved_id, &workspace_path, &result, &mcp_servers))
    }

    fn send_prompt(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.send_prompt_checked(session_id, prompt, mode, false)
    }

    fn send_native_command(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.send_prompt_checked(session_id, prompt, mode, true)
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active.get(session_id).map(|turn| turn.turn_id.clone())
    }

    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        true
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let vendor = self.vendor(session_id)?;
        let Some(active) = self.active.get(session_id).cloned() else {
            return Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            });
        };
        self.transport()?.cancel_session(&vendor)?;
        let outcome = self.wait_turn(session_id, &active.turn_id, Duration::from_secs(60))?;
        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: Some(active.turn_id),
            turn_status: Some(match outcome.status {
                TurnStatus::Completed => TurnStatus::Interrupted,
                other => other,
            }),
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        // An interrupt may have consumed the prompt response while holding the
        // adapter lock. Return that same outcome to the original send waiter.
        if let Some(outcome) = self.history.get(session_id)
            .and_then(|turns| turns.iter().find(|turn| turn.turn_id == turn_id))
        {
            return Ok(outcome.clone());
        }
        let active =
            self.active.get(session_id).cloned().ok_or_else(|| {
                AdapterError::new(format!("no active turn for session {session_id}"))
            })?;
        if active.turn_id != turn_id {
            return Err(AdapterError::new(format!(
                "turn mismatch: waiting for {turn_id}, active is {}",
                active.turn_id
            )));
        }
        let result = self
            .transport()?
            .wait_response(active.request_id, timeout)?;
        let accumulated = self.transport()?.take_assistant_text(active.request_id);
        let mut parts = self.transport()?.take_parts(active.request_id);
        // A captured prompt-result error is the only honest source for an `error`
        // part; a stop reason alone is status, not an invented message.
        let result_error = match result.get("error") {
            Some(Value::String(message)) if !message.is_empty() => Some(message.clone()),
            Some(error) if error.is_object() => error
                .get("message")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .map(str::to_owned),
            _ => None,
        };
        if let Some(message) = &result_error {
            parts.push(TurnPart::Error {
                code: None,
                message: message.clone(),
            });
        }
        let stop_reason = result
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let status = map_stop_reason(&stop_reason);
        // Assistant text was accumulated by the reader thread into a buffer we
        // cannot read while the adapter owns the transport; use the final prompt
        // result's text when the CLI includes it, otherwise empty (never fake).
        let assistant_text = result
            .get("assistantText")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(accumulated);
        let outcome = TurnOutcome {
            turn_id: turn_id.to_owned(),
            status,
            raw_status: stop_reason,
            assistant_text,
            vendor_error: result_error,
            parts,
        };
        self.active.remove(session_id);
        if let Some(mapper) = self.surface_mappers.get_mut(session_id) {
            let mut items = mapper.ingest_prompt_result(&result);
            self.surface_ingest.append(&mut items);
        }
        self.history
            .entry(session_id.to_owned())
            .or_default()
            .push(outcome.clone());
        Ok(outcome)
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let _ = self.vendor(session_id)?;
        Ok(self.history.get(session_id).cloned().unwrap_or_default())
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        // Honest preview of the in-flight prompt: only the real `session/update`
        // frames received so far.
        let active = self.active.get(session_id)?.clone();
        let transport = self.transport.as_mut()?;
        let parts = transport.peek_parts(active.request_id);
        if parts.is_empty() {
            return None;
        }
        let assistant_text = transport.peek_assistant_text(active.request_id);
        Some(TurnOutcome {
            turn_id: active.turn_id,
            status: TurnStatus::InProgress,
            raw_status: "inProgress".to_owned(),
            assistant_text,
            vendor_error: None,
            parts,
        })
    }

    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        let frames = match self.transport.as_mut() {
            Some(transport) => transport.take_surface_updates(),
            None => Vec::new(),
        };
        if self.generic {
            self.surface_ingest.clear();
            return Vec::new();
        }
        for message in frames {
            let Some(session_id) = message
                .pointer("/params/sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            let Some(update) = message.pointer("/params/update").cloned() else {
                continue;
            };
            let m = self
                .surface_mappers
                .entry(session_id.clone())
                .or_insert_with(|| CursorSurfaceMapper::new(&session_id));
            let mut items = m.ingest_update(&update);
            self.surface_ingest.append(&mut items);
        }
        std::mem::take(&mut self.surface_ingest)
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        let session_id = self.sessions.keys().next().cloned().unwrap_or_default();
        let Some(transport) = self.transport.as_mut() else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        for message in transport.take_notifications() {
            if let Some(mut frame) = native_frame(&message, &session_id) {
                // Adapter-owned correlation, overwrite any vendor-supplied value.
                let Some(params) = frame.payload.as_object_mut() else {
                    continue;
                };
                params.insert(
                    "_pharosAcpConnectionId".into(),
                    json!(transport.connection_id),
                );
                if frame.method == "elicitation/create"
                    && !supported_elicitation_form(&frame.payload)
                {
                    // Never leave an unsupported form hanging or invent an answer.
                    let _ = transport.respond(frame.native_id, json!({"action": "cancel"}));
                } else {
                    frames.push(frame);
                }
            }
        }
        frames
    }

    fn take_withdrawn_native(&mut self) -> Vec<String> {
        self.transport
            .as_mut()
            .map(|transport| std::mem::take(&mut transport.retired_connections))
            .unwrap_or_default()
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        // Check at the write boundary: a resolve may race the withdrawal poll.
        // Never correlate an old card with a new connection's reused RPC id.
        let transport = self.transport()?;
        if request
            .payload
            .get("_pharosAcpConnectionId")
            .and_then(Value::as_str)
            != Some(transport.connection_id.as_str())
        {
            return Err(AdapterError::new(
                "ACP interaction belongs to a retired or unknown connection",
            )
            .with_code("staleInteraction")
            .with_pre_send(true));
        }
        // The mapper normally embeds the original JSON-RPC id; strip that
        // wrapper and pass the provider id explicitly.
        let result = match reply.get("result") {
            Some(result) => result.clone(),
            None => reply,
        };
        transport.respond(request.native_id.clone(), result)
    }

    fn close(&mut self) {
        if let Some(mut transport) = self.transport.take() {
            transport.close();
        }
        self.sessions.clear();
        self.active.clear();
        self.history.clear();
        self.surface_mappers.clear();
        self.surface_ingest.clear();
    }
}

fn supported_elicitation_form(params: &Value) -> bool {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return false;
    }
    let Some(properties) = params
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object)
    else {
        return false;
    };
    !properties.is_empty()
        && properties.values().all(|property| {
            let ty = property.get("type").and_then(Value::as_str);
            let options = if ty == Some("array") {
                property.get("items").unwrap_or(&Value::Null)
            } else {
                property
            };
            let valid_enum = options.get("enum").is_none_or(|v| {
                v.as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
            });
            let valid_oneof = options.get("oneOf").is_none_or(|v| {
                v.as_array().is_some_and(|items| {
                    items
                        .iter()
                        .all(|item| item.get("const").is_some_and(Value::is_string))
                })
            });
            let valid_anyof = options.get("anyOf").is_none_or(|v| {
                ty == Some("array")
                    && v.as_array().is_some_and(|items| {
                        items
                            .iter()
                            .all(|item| item.get("const").is_some_and(Value::is_string))
                    })
            });
            let unsupported = ["$ref", "$dynamicRef", "allOf", "not"];
            let no_unsupported = unsupported
                .iter()
                .all(|key| property.get(key).is_none() && options.get(key).is_none());
            no_unsupported
                && property.get("anyOf").is_none()
                && valid_enum
                && valid_oneof
                && valid_anyof
                && property
                    .get("format")
                    .and_then(Value::as_str)
                    .is_none_or(|format| matches!(format, "email" | "uri" | "date" | "date-time"))
                && (matches!(ty, Some("string" | "boolean" | "integer" | "number"))
                    || (ty == Some("array")
                        && (options.get("enum").is_some()
                            || options.get("anyOf").is_some()
                            || options.get("oneOf").is_some())
                        && property.pointer("/items/type").and_then(Value::as_str)
                            == Some("string")))
        })
}

impl Drop for CursorAcpSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

fn map_stop_reason(stop_reason: &str) -> TurnStatus {
    match stop_reason {
        "end_turn" | "stop" | "completed" | "max_tokens" | "length" => TurnStatus::Completed,
        "cancelled" | "interrupted" | "cancel" => TurnStatus::Interrupted,
        "error" | "failed" | "refusal" => TurnStatus::Failed,
        "" => TurnStatus::Unknown,
        _ => TurnStatus::Unknown,
    }
}

/// Surface the three documented Cursor ACP HITL methods as native frames.
pub fn native_frame(message: &Value, session_id: &str) -> Option<NativeQuestionRequest> {
    let method = message.get("method").and_then(Value::as_str)?;
    let lower = method.to_ascii_lowercase();
    let hitl = lower.contains("cursor/ask_question")
        || lower.contains("cursor/create_plan")
        || lower.contains("session/request_permission")
        || lower == "elicitation/create";
    if !hitl {
        return None;
    }
    let id = message.get("id").cloned()?;
    let payload = message.get("params").cloned().unwrap_or(Value::Null);
    let session_id = payload
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or(session_id)
        .to_owned();
    Some(NativeQuestionRequest {
        native_id: id,
        method: method.to_owned(),
        payload,
        session_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_prompt_rejects_steer_without_overwriting_its_identity() {
        let mut adapter = CursorAcpSessionAdapter {
            executable: PathBuf::new(),
            args: Vec::new(),
            generic: false,
            generic_kind: None,
            transport: None,
            sessions: HashMap::new(),
            active: HashMap::from([(
                "s".into(),
                ActiveTurn {
                    request_id: 42,
                    turn_id: "old".into(),
                },
            )]),
            history: HashMap::new(),
            surface_mappers: HashMap::new(),
            surface_ingest: Vec::new(),
        };
        assert!(adapter.supports_correlated_interrupt("s"));
        assert_eq!(adapter.active_turn_id("s").as_deref(), Some("old"));
        assert_eq!(adapter.active_turn_id("other"), None);
        let error = adapter
            .send_prompt("s", "follow up", PromptMode::Steer)
            .unwrap_err();
        assert_eq!(error.code, Some("unsupportedOperation"));
        assert!(error.is_pre_send());
        assert_eq!(adapter.active["s"].turn_id, "old");
    }

    #[test]
    fn interrupted_prompt_remains_visible_to_send_waiter() {
        let outcome = TurnOutcome { turn_id: "t".into(), status: TurnStatus::Interrupted,
            raw_status: "cancelled".into(), assistant_text: String::new(),
            vendor_error: None, parts: Vec::new() };
        let mut adapter = CursorAcpSessionAdapter {
            executable: PathBuf::new(), args: Vec::new(), generic: false, generic_kind: None,
            transport: None, sessions: HashMap::new(), active: HashMap::new(),
            history: HashMap::from([("s".into(), vec![outcome])]),
            surface_mappers: HashMap::new(), surface_ingest: Vec::new(),
        };
        assert_eq!(adapter.wait_turn("s", "t", Duration::ZERO).unwrap().status, TurnStatus::Interrupted);
        assert!(adapter.wait_turn("other", "t", Duration::ZERO).is_err());
        assert!(adapter.wait_turn("s", "other", Duration::ZERO).is_err());
    }

    #[test]
    fn acp_hitl_methods_are_surfaced_and_others_are_not() {
        let question = json!({
            "jsonrpc": "2.0", "id": 7, "method": "cursor/ask_question",
            "params": {"callId": "call-1", "questions": [{"question": "Q?", "options": [{"id": "a", "label": "A"}]}]}
        });
        let frame = native_frame(&question, "pharos-1").expect("question frame");
        assert_eq!(frame.native_id, json!(7));
        assert_eq!(frame.method, "cursor/ask_question");
        assert_eq!(frame.payload["callId"], "call-1");

        let plan = json!({"jsonrpc": "2.0", "id": 8, "method": "cursor/create_plan", "params": {"plan": "# Plan"}});
        assert!(native_frame(&plan, "s").is_some());
        let permission = json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission", "params": {"toolName": "bash"}});
        assert!(native_frame(&permission, "s").is_some());
        let update = json!({"jsonrpc": "2.0", "method": "session/update", "params": {}});
        assert!(native_frame(&update, "s").is_none());
    }

    #[test]
    fn only_supported_form_fields_are_accepted() {
        assert!(supported_elicitation_form(
            &json!({"mode":"form", "requestedSchema":{"properties":{"q":{"type":"string"}, "m":{"type":"array","items":{"type":"string","anyOf":[{"const":"a","title":"A"}]}}}}})
        ));
        assert!(!supported_elicitation_form(
            &json!({"mode":"url", "requestedSchema":{"properties":{"q":{"type":"string"}}}})
        ));
        assert!(!supported_elicitation_form(
            &json!({"mode":"form", "requestedSchema":{"properties":{"q":{"type":"string", "format":"password"}}}})
        ));
        assert!(supported_elicitation_form(
            &json!({"mode":"form", "requestedSchema":{"properties":{"q":{"type":"integer","minimum":1}, "enabled":{"type":"boolean"}, "email":{"type":"string","format":"email"}}}})
        ));
        assert!(!supported_elicitation_form(
            &json!({"mode":"form", "requestedSchema":{"properties":{"q":{"type":"object"}}}})
        ));
    }

    #[test]
    fn missing_cursor_binary_is_an_explicit_error() {
        let error = match CursorAcpSessionAdapter::connect_executable(Path::new(
            "/nonexistent/pharos-cursor-agent",
        )) {
            Ok(_) => panic!("a missing binary must never produce a session"),
            Err(error) => error,
        };
        assert!(error.message.contains("not available"), "{}", error.message);
    }

    #[test]
    fn stop_reasons_never_map_cancel_to_completed() {
        assert_eq!(map_stop_reason("end_turn"), TurnStatus::Completed);
        assert_eq!(map_stop_reason("cancelled"), TurnStatus::Interrupted);
        assert_eq!(map_stop_reason("failed"), TurnStatus::Failed);
    }

    // -- Phase 3b: real ACP capture → ordered TurnParts ---------------------

    /// Trimmed real capture `live/cursor-acp/acp-events.jsonl`: every
    /// `session/update` frame of the one real `session/prompt` turn, in wire order,
    /// plus the real prompt result. The `session/load` replay frames that the CLI
    /// sends afterwards are deliberately not part of the prompt turn.
    const PHASE3B_CURSOR_TURN: &str =
        include_str!("../tests/fixtures/phase3b/cursor-acp-turn.jsonl");

    const EDIT_PATH: &str =
        "/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch/hello.txt";
    const EDIT_CALL_ID: &str =
        "call-5af45091-10d2-489f-b751-fb8c9c2bbe84-0\nfc_a48c83da-3d07-90f8-aa59-30fb5ff4b1d1_0";
    const EXEC_CALL_ID: &str =
        "call-5af45091-10d2-489f-b751-fb8c9c2bbe84-1\nfc_a48c83da-3d07-90f8-aa59-30fb5ff4b1d1_1";

    fn replay_real_acp_turn() -> (Vec<TurnPart>, Option<String>) {
        let mut parts = AcpTurnParts::default();
        let mut stop_reason = None;
        for line in PHASE3B_CURSOR_TURN
            .lines()
            .filter(|line| !line.trim().is_empty())
        {
            let frame: Value = serde_json::from_str(line).expect("captured ACP frame");
            if frame.get("method").and_then(Value::as_str) == Some("session/update") {
                let update = frame.pointer("/params/update").expect("captured update");
                parts.ingest_update(update);
            } else if let Some(reason) = frame.pointer("/result/stopReason").and_then(Value::as_str)
            {
                stop_reason = Some(reason.to_owned());
            }
        }
        (parts.finish(), stop_reason)
    }

    #[test]
    fn real_acp_turn_maps_ordered_reasoning_text_edit_bash_parts() {
        let (parts, stop_reason) = replay_real_acp_turn();
        assert_eq!(stop_reason.as_deref(), Some("end_turn"));
        // Contiguous chunk runs collapse into one part; the tool calls split them.
        assert_eq!(parts.len(), 6);
        assert_eq!(
            parts[0],
            TurnPart::Reasoning {
                text: "The user wants me to:\n1. Create hello.txt containing 'hi'\n\nThen run git status and pwd. Reply done.".to_owned(),
                summary: None,
            }
        );
        assert_eq!(
            parts[1],
            TurnPart::Text {
                text: "Creating `hello.txt`, then running `git status` and `pwd`.".to_owned(),
            }
        );
        match &parts[2] {
            TurnPart::ToolCall {
                call_id,
                name,
                status,
                input,
                output,
                exit_code,
                diff,
                meta,
                error,
            } => {
                assert_eq!(call_id, EDIT_CALL_ID);
                assert_eq!(name, "edit");
                assert_eq!(*status, ToolCallStatus::Completed);
                assert_eq!(
                    input.as_deref(),
                    Some(
                        "{\"path\":\"/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch/hello.txt\"}"
                    )
                );
                assert_eq!(*output, None);
                assert_eq!(*exit_code, None);
                assert_eq!(*error, None);
                // Faithful unified rendering of the captured `oldText`/`newText`
                // block (the same renderer the right-panel artifacts section uses):
                // headers/hunk markers only, no invented content lines.
                let expected_diff = format!(
                    "--- /dev/null\n+++ {EDIT_PATH}\n@@ -0,0 +1,2 @@\n+++ b/{EDIT_PATH}\n+hi\n"
                );
                assert_eq!(diff.as_deref(), Some(expected_diff.as_str()));
                // Verbatim captured diff values ride along as opaque meta.
                assert_eq!(
                    meta,
                    &Some(json!({
                        "diffs": [{
                            "path": EDIT_PATH,
                            "oldText": "-- /dev/null",
                            "newText": format!("++ b/{EDIT_PATH}\nhi"),
                        }]
                    }))
                );
            }
            other => panic!("expected edit tool call, got {other:?}"),
        }
        match &parts[3] {
            TurnPart::ToolCall {
                call_id,
                name,
                status,
                input,
                output,
                exit_code,
                ..
            } => {
                assert_eq!(call_id, EXEC_CALL_ID);
                assert_eq!(name, "bash");
                assert_eq!(*status, ToolCallStatus::Completed);
                assert_eq!(
                    input.as_deref(),
                    Some("{\"command\":\"git status && pwd\"}")
                );
                // Exact captured stdout, verbatim (stderr was empty in the capture).
                assert_eq!(
                    output.as_deref(),
                    Some(
                        "On branch master\nUntracked files:\n  (use \"git add <file>...\" to include in what will be committed)\n\thello.txt\n\nnothing added to commit but untracked files present (use \"git add\" to track)\n/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch\n"
                    )
                );
                assert_eq!(*exit_code, Some(0));
            }
            other => panic!("expected bash tool call, got {other:?}"),
        }
        assert_eq!(
            parts[4],
            TurnPart::Reasoning {
                text: "Done. User asked to reply \"done\" - keep it concise.".to_owned(),
                summary: None,
            }
        );
        assert_eq!(
            parts[5],
            TurnPart::Text {
                text: "done".to_owned(),
            }
        );
    }

    #[test]
    fn acp_usage_update_maps_token_counts_and_never_money() {
        // Mapper-only test: the committed `live/cursor-acp/acp-events.jsonl` turn
        // carries no `usage_update` frame, so this uses the same `used`/`size`
        // shape the already-committed right-panel mapper consumes. The vendor
        // USD `cost` block has no field in the turn-part model and is dropped
        // (never token-derived).
        let mut parts = AcpTurnParts::default();
        parts.ingest_update(&json!({
            "sessionUpdate": "usage_update",
            "used": 1234,
            "size": 200000,
            "cost": {"amount": 0.01, "currency": "USD"},
        }));
        assert_eq!(
            parts.finish(),
            vec![TurnPart::Usage {
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                reasoning_tokens: None,
                context_window: Some(200000),
                used_tokens: Some(1234),
                provider: None,
                model: None,
            }]
        );
    }

    #[test]
    fn acp_tool_errors_and_cancelled_status_are_never_completed() {
        // Tool status mapping is provider-vocabulary only; cancelled is not success.
        let mut parts = AcpTurnParts::default();
        parts.ingest_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "kind": "execute",
            "status": "pending",
            "rawInput": {"command": "false"},
        }));
        parts.ingest_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "cancelled",
        }));
        match parts.finish().as_slice() {
            [TurnPart::ToolCall { name, status, .. }] => {
                assert_eq!(name, "bash");
                assert_eq!(*status, ToolCallStatus::Interrupted);
            }
            other => panic!("expected one interrupted bash call, got {other:?}"),
        }
    }

    #[test]
    fn reconnect_rejects_old_permission_without_writing_to_new_process() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("acp-reconnect-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("replies.jsonl");
        let executable = root.join("agent");
        std::fs::write(&executable, format!(r#"#!/usr/bin/env python3
import json, sys
log = open({:?}, 'a', buffering=1)
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    if not method:
        log.write(json.dumps(m) + '\n')
        continue
    if method == 'initialize':
        result = {{'protocolVersion':1,'agentCapabilities':{{'loadSession':True}}}}
    elif method == 'session/load':
        # Reuse numeric RPC0 on each distinct process, including after an
        # unanswered permission on the previous connection.
        print(json.dumps({{'jsonrpc':'2.0','id':0,'method':'session/request_permission','params':{{'sessionId':'same-native','toolCall':{{'toolCallId':'tool','title':'different process tool'}},'options':[{{'optionId':'once','kind':'allow_once'}}]}}}}), flush=True)
        result = {{'sessionId':'same-native'}}
    else:
        result = {{}}
    print(json.dumps({{'jsonrpc':'2.0','id':m.get('id'),'result':result}}), flush=True)
"#, log.display().to_string())).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut adapter = CursorAcpSessionAdapter::connect_executable(&executable).unwrap();
        let load = || StartSessionRequest {
            workspace_path: root.display().to_string(),
            model: None,
            mode: None,
        };
        adapter.resume_session(load(), "same-native").unwrap();
        let old = adapter.take_native_questions().pop().unwrap();
        // Kill/wait only the process this adapter owns; preserve old unanswered frame.
        adapter.transport.as_mut().unwrap().close();
        adapter.resume_session(load(), "same-native").unwrap();
        let new = adapter.take_native_questions().pop().unwrap();
        assert_eq!(old.native_id, json!(0));
        assert_eq!(new.native_id, json!(0));
        let rejected = adapter.respond_native_question(
            &old,
            json!({"result":{"outcome":{"outcome":"selected","optionId":"once"}}}),
        );
        assert!(
            rejected.is_err(),
            "old approval was sent to replacement ACP process"
        );
        // Missing connection identity must fail closed too.
        let mut unscoped = new.clone();
        unscoped
            .payload
            .as_object_mut()
            .unwrap()
            .remove("_pharosAcpConnectionId");
        assert!(
            adapter
                .respond_native_question(&unscoped, json!({"result":{}}))
                .is_err()
        );
        let retired = adapter.take_withdrawn_native();
        assert_eq!(retired.len(), 1);
        assert_eq!(
            old.payload["_pharosAcpConnectionId"].as_str(),
            Some(retired[0].as_str())
        );
        assert_ne!(
            old.payload["_pharosAcpConnectionId"],
            new.payload["_pharosAcpConnectionId"]
        );
        let delivery = adapter
            .respond_native_question_delivery(
                &new,
                json!({"result":{"outcome":{"outcome":"selected","optionId":"once"}}}),
            )
            .unwrap();
        assert_eq!(
            delivery,
            pharos_agent_session::NativeReplyDelivery::SentUnconfirmed
        );
        // Ordered barrier proves the mock consumed the response before inspecting its log.
        adapter
            .transport()
            .unwrap()
            .request("test/barrier", json!({}))
            .unwrap();
        adapter.close();
        let replies: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            replies,
            vec![
                json!({"jsonrpc":"2.0","id":0,"result":{"outcome":{"outcome":"selected","optionId":"once"}}})
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cursor_acp_resume_session_calls_session_load_and_runs_prompt() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("cursor-acp-resume-test-{stamp}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log_path = root.join("rpc.log");
        let bin_path = root.join("mock-agent");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys

log_file = open({:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    msg_id = msg.get("id")
    params = msg.get("params") or {{}}
    log_file.write(json.dumps({{"method": method, "params": params}}) + "\n")
    log_file.flush()
    if msg_id is None:
        continue
    if method == "initialize":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": True}}}}}}
    elif method == "session/load":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"sessionId": params.get("sessionId")}}}}
    elif method == "session/prompt":
        sid = params.get("sessionId")
        prompt_text = params.get("prompt", [{{}}])[0].get("text", "")
        chunk = {{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{
                "sessionId": sid,
                "update": {{
                    "sessionUpdate": "agent_message_chunk",
                    "content": {{"type": "text", "text": f"cursor-loaded:{{sid}}:{{prompt_text}}"}}
                }}
            }}
        }}
        sys.stdout.write(json.dumps(chunk) + "\n")
        sys.stdout.flush()
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"stopReason": "end_turn"}}}}
    else:
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{}}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
            log_path.display().to_string()
        );
        std::fs::write(&bin_path, script).unwrap();
        let mut perms = std::fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin_path, perms).unwrap();

        let mut adapter = CursorAcpSessionAdapter::connect_executable(&bin_path).unwrap();
        assert!(adapter.supports_resume());
        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: work.display().to_string(),
                    model: None,
                    mode: None,
                },
                "cursor-acp-native-55",
            )
            .unwrap();
        assert_eq!(resumed.session_id, "cursor-acp-native-55");
        assert_eq!(resumed.vendor_thread_id, "cursor-acp-native-55");

        let denied = adapter.send_native_command(&resumed.session_id, "/missing secret-test-prompt", PromptMode::Queue);
        assert!(denied.is_err());

        let turn = adapter
            .send_prompt(&resumed.session_id, "wake up", PromptMode::Queue)
            .unwrap();
        let outcome = adapter
            .wait_turn(&resumed.session_id, &turn.turn_id, Duration::from_secs(10))
            .unwrap();
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(
            outcome.assistant_text,
            "cursor-loaded:cursor-acp-native-55:wake up"
        );

        adapter.close();
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(!log.contains("secret-test-prompt"), "rejected command must not reach stdin");
        assert!(
            log.contains("\"session/load\""),
            "expected session/load call, got {log}"
        );
        assert!(
            !log.contains("\"session/new\""),
            "must not call session/new: {log}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod native_command_catalog_tests {
    use super::*;

    #[test]
    fn updates_are_session_scoped_replace_stale_and_fail_closed() {
        let mut catalogs = HashMap::new();
        let frame = |session: &str, list: Value| json!({"params":{"sessionId":session,"update":{"sessionUpdate":"available_commands_update","availableCommands":list}}});
        update_native_commands(&mut catalogs, &frame("a", json!([{"name":"target","description":"Select target","input":{"hint":"name"}}])));
        assert_eq!(catalogs["a"][0].name, "target");
        assert_eq!(catalogs["a"][0].input_hint.as_deref(), Some("name"));
        assert!(!catalogs.contains_key("b"));
        update_native_commands(&mut catalogs, &frame("a", json!([])));
        assert!(catalogs["a"].is_empty());
        update_native_commands(&mut catalogs, &frame("a", json!([{"name":"bad/name","description":"bad"}])));
        assert!(!catalogs.contains_key("a"));
    }
}
