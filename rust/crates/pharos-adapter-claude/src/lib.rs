//! Thin Claude Code adapter over the CLI **stdio control protocol**.
//!
//! The real `canUseTool` / `AskUserQuestion` channel is a
//! `control_request` / `control_response` JSON-line protocol (REPORT §3.2):
//!
//! - `{type:"control_request", request_id, request:{subtype:"can_use_tool",
//!   tool_name, input, ...}}` — permissions and `AskUserQuestion` questions;
//! - `{type:"control_response", response:{subtype:"success", request_id,
//!   response:<PermissionResult|ElicitResult>}}` — our reply;
//! - `control_cancel_request` withdraws a pending prompt.
//!
//! A missing binary is an explicit startup error (`connect()`), never a
//! fabricated session. Each logical session owns its own CLI process. Question
//! replies are keyed by question text with comma-joined multi-select (handled by
//! `pharos-hitl::provider_questions::outbound_claude`); secrets are not a Claude
//! question feature and are never invented.

pub mod history;

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest};
use pharos_protocol::AdapterKind;
use pharos_protocol::session_config::NativeSessionCommand;
use serde_json::{Value, json};

const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

/// Fresh identities must not collide with persisted sessions after a restart.
fn local_id(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4())
}

fn claude_permission_mode(mode: Option<&str>) -> &'static str {
    match mode
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("yolo" | "full-access" | "bypass" | "bypasspermissions") => "bypassPermissions",
        _ => "default",
    }
}

// Project only native message blocks; match tool results to the exact call id.
fn project_message(parts: &mut Vec<pharos_api::TurnPart>, message: &Value, user: bool) {
    use pharos_api::{ToolCallStatus, TurnPart};
    let content = &message["content"];
    if user && let Some(text) = content.as_str() { parts.push(TurnPart::UserText { text: text.into() }); }
    if let Some(blocks) = content.as_array() {
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => if let Some(text) = block["text"].as_str() {
                    parts.push(if user { TurnPart::UserText { text: text.into() } } else { TurnPart::Text { text: text.into() } });
                },
                Some("thinking") if !user => if let Some(text) = block["thinking"].as_str() {
                    parts.push(TurnPart::Reasoning { text: text.into(), summary: None });
                },
                Some("tool_use") if !user => if let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) {
                    parts.push(TurnPart::ToolCall { call_id: id.into(), name: name.into(), status: ToolCallStatus::Preparing,
                        input: block.get("input").map(Value::to_string), output: None, exit_code: None, diff: None, error: None, meta: None, subagent: None });
                },
                Some("tool_result") if user => if let Some(id) = block["tool_use_id"].as_str() {
                    let output = match &block["content"] { Value::String(s) => Some(s.clone()), Value::Array(a) => {
                        let lines: Vec<_> = a.iter().filter(|v| v["type"] == "text").filter_map(|v| v["text"].as_str()).collect();
                        (!lines.is_empty()).then(|| lines.join("\n"))
                    }, _ => None };
                    if let Some(TurnPart::ToolCall { status, output: target, error, .. }) = parts.iter_mut().rev().find(|p| matches!(p, TurnPart::ToolCall { call_id, .. } if call_id == id)) {
                        if block["is_error"] == true { *status = ToolCallStatus::Failed; *error = output; }
                        else { *status = ToolCallStatus::Completed; *target = output; }
                    }
                },
                _ => {}
            }
        }
    }
    if !user && let Some(usage) = message.get("usage").filter(|v| v.is_object()) {
        let input = usage["input_tokens"].as_u64(); let output = usage["output_tokens"].as_u64();
        let cached = usage["cache_read_input_tokens"].as_u64();
        if input.is_some() || output.is_some() || cached.is_some() {
            parts.push(TurnPart::Usage { input_tokens: input, output_tokens: output, cached_input_tokens: cached, reasoning_tokens: None, context_window: None, used_tokens: None, provider: None, model: message["model"].as_str().map(str::to_owned) });
        }
    }
}

#[cfg(test)]
#[test]
fn native_blocks_keep_order_and_correlate_parallel_tool_results() {
    use pharos_api::{ToolCallStatus, TurnPart};
    let mut parts = Vec::new();
    project_message(&mut parts, &json!({"content":[{"type":"thinking","thinking":"reason"},{"type":"tool_use","id":"a","name":"Read","input":{"path":"a"}},{"type":"tool_use","id":"b","name":"Bash","input":{}}],"usage":{"input_tokens":12,"output_tokens":3}}), false);
    project_message(&mut parts, &json!({"content":[{"type":"tool_result","tool_use_id":"b","is_error":true,"content":"failed"},{"type":"tool_result","tool_use_id":"a","content":"ok"}]}), true);
    assert!(matches!(&parts[0], TurnPart::Reasoning { text, .. } if text == "reason"));
    assert!(matches!(&parts[1], TurnPart::ToolCall { call_id, status: ToolCallStatus::Completed, output: Some(output), .. } if call_id == "a" && output == "ok"));
    assert!(matches!(&parts[2], TurnPart::ToolCall { call_id, status: ToolCallStatus::Failed, error: Some(error), .. } if call_id == "b" && error == "failed"));
    assert!(matches!(&parts[3], TurnPart::Usage { input_tokens: Some(12), output_tokens: Some(3), context_window: None, .. }));
}

struct Shared {
    /// `control_request` frames awaiting a human answer.
    native_requests: VecDeque<Value>,
    withdrawn: Vec<Value>,
    /// Completed result events (oldest first).
    results: VecDeque<Value>,
    /// Assistant text accumulated for the current prompt.
    assistant_text: String,
    parts: Vec<pharos_api::TurnPart>,
    preview: std::collections::BTreeMap<u64, pharos_api::TurnPart>,
    /// Latest Claude CLI `session_id` captured from init/system/reset/result frames.
    native_session_id: Option<String>,
    native_commands: Option<Vec<NativeSessionCommand>>,
    child_error: Option<String>,
    reader_done: bool,
}

/// Long-lived `claude` CLI child.
struct ClaudeProcess {
    child: Child,
    stdin: ChildStdin,
    shared: Arc<Mutex<Shared>>,
    cv: Arc<Condvar>,
    closed: Arc<AtomicBool>,
    cwd: PathBuf,
    message_uuid: Option<String>,
    interrupt_requested: bool,
}

impl ClaudeProcess {
    fn spawn(
        executable: &Path,
        cwd: Option<&Path>,
        permission_mode: &str,
        resume_session_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<Self, AdapterError> {
        if let Some(dir) = cwd
            && !dir.is_dir()
        {
            return Err(AdapterError::new(format!(
                "claude session directory does not exist: {}",
                dir.display()
            )));
        }
        // The documented headless streaming mode that exposes the control
        // protocol (`control_request`/`control_response`) on stdio.
        let mut command = Command::new(executable);
        command
            .arg("--print")
            .arg("--verbose")
            .arg("--input-format")
            .arg("stream-json")
            .arg("--output-format")
            .arg("stream-json")
            .arg("--include-partial-messages")
            .arg("--permission-prompt-tool")
            .arg("stdio")
            .arg("--permission-mode")
            .arg(permission_mode);
        if let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) { command.arg("--model").arg(model); }
        if let Some(resume) = resume_session_id.map(str::trim).filter(|s| !s.is_empty()) {
            command.arg("--resume").arg(resume);
        }
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Raw CLI diagnostics may contain private provider data. They are
            // not protocol messages, and an unread pipe can block the CLI.
            .stderr(Stdio::null());
        let mut child =
            pharos_agent_session::process::spawn_retrying_busy(&mut command).map_err(|error| {
                AdapterError::new(format!(
                    "start claude CLI ({}) failed: {error}; the `claude` binary is not installed",
                    executable.display()
                ))
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("claude stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("claude stdout unavailable"))?;
        let shared = Arc::new(Mutex::new(Shared {
            native_requests: VecDeque::new(),
            withdrawn: Vec::new(),
            results: VecDeque::new(),
            assistant_text: String::new(),
            parts: Vec::new(),
            preview: Default::default(),
            native_session_id: resume_session_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            native_commands: None,
            child_error: None,
            reader_done: false,
        }));
        let cv = Arc::new(Condvar::new());
        let closed = Arc::new(AtomicBool::new(false));
        let reader_shared = Arc::clone(&shared);
        let reader_cv = Arc::clone(&cv);
        let reader_closed = Arc::clone(&closed);
        thread::Builder::new()
            .name("claude-reader".into())
            .spawn(move || read_loop(stdout, reader_shared, reader_cv, reader_closed))
            .map_err(|error| AdapterError::new(format!("spawn claude reader: {error}")))?;
        Ok(Self {
            child,
            stdin,
            shared,
            cv,
            closed,
            cwd: cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default(),
            message_uuid: None,
            interrupt_requested: false,
        })
    }

    fn write_json(&mut self, value: &Value) -> Result<(), AdapterError> {
        let bytes =
            serde_json::to_vec(value).map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&bytes)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(format!("claude write: {error}")))
    }

    fn send_user_message(&mut self, text: &str) -> Result<(), AdapterError> {
        let uuid = uuid::Uuid::new_v4().to_string();
        if let Ok(mut state) = self.shared.lock() { state.preview.clear(); }
        self.write_json(&json!({
            "type": "user", "uuid": uuid,
            "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        }))?;
        self.message_uuid = Some(uuid);
        self.interrupt_requested = false;
        Ok(())
    }

    fn respond(&mut self, request_id: &Value, response: Value) -> Result<(), AdapterError> {
        self.write_json(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response,
            }
        }))
    }

    fn interrupt(&mut self) -> Result<(), AdapterError> {
        self.write_json(&json!({
            "type": "control_request",
            "request_id": local_id("interrupt"),
            "request": {"subtype": "interrupt"},
        }))?;
        self.interrupt_requested = true;
        Ok(())
    }

    fn journal_confirms_interruption(&self) -> bool {
        let Some(message_uuid) = self.message_uuid.as_deref() else { return false; };
        let native_id = self.shared.lock().ok().and_then(|state| state.native_session_id.clone());
        let Some(native_id) = native_id.filter(|id| uuid::Uuid::parse_str(id).is_ok()) else { return false; };
        let Some(config) = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude"))) else { return false; };
        let project: String = self.cwd.to_string_lossy().chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let path = config.join("projects").join(project).join(format!("{native_id}.jsonl"));
        // Bound both allocation and scanning; incomplete or unavailable evidence fails closed.
        if std::fs::metadata(&path).ok().is_none_or(|m| m.len() > 16 * 1024 * 1024) { return false; }
        let Ok(bytes) = std::fs::read(path) else { return false; };
        claude_journal_has_interrupt(&bytes, message_uuid)
    }

    fn take_native_requests(&mut self) -> Vec<Value> {
        self.shared
            .lock()
            .map(|mut state| state.native_requests.drain(..).collect())
            .unwrap_or_default()
    }

    fn wait_result(&mut self, timeout: Duration) -> Result<Value, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut state = self
                    .shared
                    .lock()
                    .map_err(|_| AdapterError::new("claude lock poisoned"))?;
                if let Some(result) = state.results.pop_front() {
                    let text = std::mem::take(&mut state.assistant_text);
                    state.preview.clear();
                    let mut result = result;
                    if let Some(object) = result.as_object_mut() {
                        object.insert("__assistantText".into(), Value::String(text));
                        object.insert("__parts".into(), serde_json::to_value(std::mem::take(&mut state.parts)).unwrap_or_default());
                    }
                    return Ok(result);
                }
                if let Some(error) = state.child_error.as_ref() {
                    return Err(AdapterError::new(error.clone()));
                }
                if state.reader_done {
                    return Err(AdapterError::new(
                        "claude CLI exited before the turn completed",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new(
                    "timed out waiting for claude turn result",
                ));
            }
            let state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("claude lock poisoned"))?;
            let (state, _) = self
                .cv
                .wait_timeout(state, remaining.min(Duration::from_millis(500)))
                .map_err(|_| AdapterError::new("claude wait poisoned"))?;
            drop(state);
        }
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

impl Drop for ClaudeProcess {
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
    let msg_type = message.get("type").and_then(Value::as_str).unwrap_or("");
    if let Some(captured) = message
        .get("new_session_id")
        .or_else(|| message.get("session_id"))
        .or_else(|| message.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        state.native_session_id = Some(captured.to_owned());
    }
    match msg_type {
        "system" | "conversation_reset" => {
            if msg_type == "system" && message.get("subtype").and_then(Value::as_str) == Some("init") {
                state.native_commands = message.get("slash_commands").and_then(Value::as_array).and_then(|commands| {
                    if commands.len() > 512 { return None; }
                    let mut result = Vec::new();
                    for value in commands {
                        let name = value.as_str()?;
                        if name.is_empty() || name.len() > 128
                            || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
                            || result.iter().any(|command: &NativeSessionCommand| command.name == name)
                        {
                            return None;
                        }
                        result.push(NativeSessionCommand { name: name.to_owned(), description: String::new(), input_hint: None });
                    }
                    Some(result)
                });
            }
            if msg_type == "conversation_reset" {
                state.assistant_text.clear();
                state.parts.clear();
                state.preview.clear();
            }
            cv.notify_all();
        }
        "control_request" => {
            let subtype = message
                .pointer("/request/subtype")
                .and_then(Value::as_str)
                .unwrap_or("");
            // Permissions and AskUserQuestion/elicitation need a human. Other
            // control requests (hook callbacks, MCP connect) are not supported
            // by this thin adapter: fail them explicitly instead of faking.
            if matches!(subtype, "can_use_tool" | "elicitation") {
                push(&mut state.native_requests, message);
            } else if let Some(request_id) = message.get("request_id").cloned() {
                let response = json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "error",
                        "request_id": request_id,
                        "error": format!("pharos does not handle control subtype {subtype:?}"),
                    }
                });
                // The reader cannot write stdin; the adapter writes this on its
                // next poll through `respond_unsupported` compatibility below.
                push(&mut state.native_requests, response);
            }
            cv.notify_all();
        }
        "control_cancel_request" => {
            let request_id = message.get("request_id").cloned();
            state
                .native_requests
                .retain(|item| item.get("request_id") != request_id.as_ref());
            if let Some(request_id) = request_id {
                state.withdrawn.push(request_id);
            }
            cv.notify_all();
        }
        "stream_event" => {
            use pharos_api::TurnPart;
            let event = &message["event"];
            match event["type"].as_str() {
                Some("message_start") => state.preview.clear(),
                Some("content_block_start") => if let Some(index) = event["index"].as_u64() {
                    let block = &event["content_block"];
                    let part = match block["type"].as_str() {
                        Some("text") => Some(TurnPart::Text { text: block["text"].as_str().unwrap_or("").into() }),
                        Some("thinking") => Some(TurnPart::Reasoning { text: block["thinking"].as_str().unwrap_or("").into(), summary: None }),
                        _ => None,
                    };
                    if let Some(part) = part { state.preview.insert(index, part); }
                },
                Some("content_block_delta") => if let Some(index) = event["index"].as_u64() {
                    let delta = &event["delta"];
                    match (state.preview.get_mut(&index), delta["type"].as_str()) {
                        (Some(TurnPart::Text { text }), Some("text_delta")) => if let Some(fragment) = delta["text"].as_str() { text.push_str(fragment); },
                        (Some(TurnPart::Reasoning { text, .. }), Some("thinking_delta")) => if let Some(fragment) = delta["thinking"].as_str() { text.push_str(fragment); },
                        _ => {}
                    }
                },
                _ => {}
            }
            cv.notify_all();
        }
        "user" => {
            if let Some(blocks) = message.pointer("/message/content").and_then(Value::as_array) {
                let results: Vec<_> = blocks.iter().filter(|v| v["type"] == "tool_result").cloned().collect();
                project_message(&mut state.parts, &json!({"content":results}), true);
            }
            cv.notify_all();
        }
        "assistant" => {
            state.preview.clear();
            project_message(&mut state.parts, &message["message"], false);
            if let Some(text) = message
                .pointer("/message/content")
                .and_then(Value::as_array)
            {
                for item in text {
                    if item.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(text) = item.get("text").and_then(Value::as_str)
                    {
                        state.assistant_text.push_str(text);
                    }
                }
            }
            cv.notify_all();
        }
        "result" => {
            push(&mut state.results, message);
            cv.notify_all();
        }
        _ => {}
    }
}

fn push(queue: &mut VecDeque<Value>, value: Value) {
    if queue.len() == MAX_PENDING_NOTIFICATIONS {
        let _ = queue.pop_front();
    }
    queue.push_back(value);
}

// Only the exact native journal marker descended from this submitted UUID is
// evidence; messages from another turn, meta messages and broken chains fail closed.
fn claude_journal_has_interrupt(bytes: &[u8], message_uuid: &str) -> bool {
    let records: Vec<Value> = bytes.split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok()).collect();
    let by_id: HashMap<&str, &Value> = records.iter().filter_map(|r| Some((r.get("uuid")?.as_str()?, r))).collect();
    if !by_id.get(message_uuid).is_some_and(|r| r.get("type").and_then(Value::as_str) == Some("user")) { return false; }
    records.iter().any(|r| {
        let marker = r.get("type").and_then(Value::as_str) == Some("user")
            && r.get("isMeta").and_then(Value::as_bool) != Some(true)
            && r.pointer("/message/role").and_then(Value::as_str) == Some("user")
            && r.pointer("/message/content").and_then(Value::as_array).is_some_and(|parts|
                parts.len() == 1 && parts[0].get("type").and_then(Value::as_str) == Some("text")
                    && matches!(parts[0].get("text").and_then(Value::as_str), Some("[Request interrupted by user]" | "[Request interrupted by user for tool use]")));
        if !marker { return false; }
        let mut parent = r.get("parentUuid").and_then(Value::as_str);
        for _ in 0..records.len() {
            let Some(id) = parent else { return false; };
            if id == message_uuid { return true; }
            let Some(entry) = by_id.get(id) else { return false; };
            // A later ordinary user prompt is a different turn, even though
            // its parent chain still reaches the older prompt.
            if entry.get("type").and_then(Value::as_str) == Some("user")
                && entry.get("isMeta").and_then(Value::as_bool) != Some(true)
                && entry.pointer("/message/content").and_then(Value::as_array).is_some_and(|parts|
                    parts.iter().any(|part| part.get("type").and_then(Value::as_str) == Some("text")))
            { return false; }
            parent = entry.get("parentUuid").and_then(Value::as_str);
        }
        false
    })
}

// A provider-authored interruption subtype remains an interruption even when
// the provider also sets is_error. Generic execution errors stay failures.
fn classify_claude_result(subtype: &str, is_error: bool) -> (TurnStatus, &str) {
    if matches!(subtype, "interrupted" | "cancelled") {
        (TurnStatus::Interrupted, subtype)
    } else if is_error || subtype.starts_with("error") {
        (TurnStatus::Failed, if subtype.is_empty() { "error" } else { subtype })
    } else {
        (TurnStatus::Completed, "completed")
    }
}

/// Thin Claude Code session driver.
pub struct ClaudeCliAdapter {
    executable: PathBuf,
    processes: HashMap<String, ClaudeProcess>,
    sessions: HashMap<String, String>,
    native_sessions: HashMap<String, String>,
    active: HashMap<String, String>,
    history: HashMap<String, Vec<TurnOutcome>>,
    /// Host correlations are unique across processes, including when native
    /// request IDs collide. The original wire ID never determines the route.
    pending: HashMap<String, (String, Value)>,
}

impl ClaudeCliAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_claude_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable)
    }

    pub fn connect_executable(executable: &Path) -> Result<Self, AdapterError> {
        if !executable.is_file() {
            return Err(AdapterError::new(
                "claude CLI is not installed or not available",
            ));
        }
        Ok(Self {
            executable: executable.to_path_buf(),
            processes: HashMap::new(),
            sessions: HashMap::new(),
            native_sessions: HashMap::new(),
            active: HashMap::new(),
            history: HashMap::new(),
            pending: HashMap::new(),
        })
    }

    fn process(&mut self, session_id: &str) -> Result<&mut ClaudeProcess, AdapterError> {
        self.processes
            .get_mut(session_id)
            .ok_or_else(|| AdapterError::new(format!("unknown claude session: {session_id}")))
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    fn vendor(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    fn sync_native_id(&mut self, session_id: &str) {
        if let Some(process) = self.processes.get(session_id)
            && let Ok(state) = process.shared.lock()
            && let Some(id) = state.native_session_id.as_ref()
        {
            self.native_sessions
                .insert(session_id.to_owned(), id.clone());
        }
    }

    fn start_session_internal(
        &mut self,
        request: StartSessionRequest,
        resume_session_id: Option<&str>,
    ) -> Result<StartedSession, AdapterError> {
        let requested_dir = request.workspace_path.trim();
        let dir_path = if requested_dir.is_empty() {
            None
        } else {
            let dir = PathBuf::from(requested_dir);
            if !dir.is_dir() {
                return Err(AdapterError::new(format!(
                    "claude session directory does not exist: {}",
                    dir.display()
                )));
            }
            Some(dir)
        };
        let requested_mode = claude_permission_mode(request.mode.as_deref()).to_owned();
        let resume_opt = resume_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let process = ClaudeProcess::spawn(
            &self.executable,
            dir_path.as_deref(),
            &requested_mode,
            resume_opt.as_deref(),
            request.model.as_deref(),
        )?;

        // The CLI keeps one conversation per process; keep a stable Pharos-side
        // logical key while updating `native_sessions` when Claude emits a real id.
        let vendor = local_id("claude");
        self.processes.insert(vendor.clone(), process);
        self.sessions.insert(vendor.clone(), vendor.clone());
        if let Some(ref resume_id) = resume_opt {
            self.native_sessions
                .insert(vendor.clone(), resume_id.clone());
        }
        self.history.entry(vendor.clone()).or_default();
        Ok(StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: resume_opt.unwrap_or(vendor),
        })
    }
}

impl SessionAdapter for ClaudeCliAdapter {
    fn native_commands(&self, session_id: &str) -> Option<Vec<NativeSessionCommand>> {
        if !self.sessions.contains_key(session_id) { return None; }
        let process = self.processes.get(session_id)?;
        if process.closed.load(Ordering::SeqCst) { return None; }
        let state = process.shared.lock().ok()?;
        if state.reader_done || state.child_error.is_some() { return None; }
        state.native_commands.clone()
    }

    fn is_disconnected(&mut self, session_id: &str) -> bool {
        self.processes.get_mut(session_id).is_none_or(|process| {
            process
                .child
                .try_wait()
                .map_or(true, |status| status.is_some())
                || process
                    .shared
                    .lock()
                    .map_or(true, |state| state.reader_done)
        })
    }

    fn kind(&self) -> AdapterKind {
        AdapterKind::Claude
    }

    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.claude".into(),
            kind: AdapterKind::Claude,
            capabilities: vec![
                "session.list".into(),
                "message.send".into(),
                "session.observe".into(),
                "turn.interrupt".into(),
            ],
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        self.start_session_internal(request, None)
    }

    fn supports_resume(&self) -> bool {
        true
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.start_session_internal(request, Some(vendor_session_id))
    }

    fn native_session_id(&self, session_id: &str) -> Option<String> {
        if self.sessions.contains_key(session_id)
            && let Some(process) = self.processes.get(session_id)
            && let Ok(state) = process.shared.lock()
            && let Some(id) = state.native_session_id.as_ref()
        {
            return Some(id.clone());
        }
        self.native_sessions.get(session_id).cloned()
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor(session_id)?;
        if mode == PromptMode::Steer {
            return Err(
                AdapterError::new("Claude does not support verified in-flight Steer")
                    .with_code("unsupportedOperation"),
            );
        }
        if self.is_disconnected(session_id) {
            // Nothing has been written for this new prompt. Let the shared
            // session service reopen the native session; old turns stay unknown.
            return Err(AdapterError::new("Claude CLI is unavailable").with_pre_send(true));
        }
        if self.active.contains_key(session_id) {
            return Err(AdapterError::new(
                "claude session already has an active turn",
            ));
        }
        let turn_id = local_id("claude-turn");
        self.process(session_id)?.send_user_message(prompt)?;
        self.active.insert(session_id.to_owned(), turn_id.clone());
        let _ = vendor;
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn send_native_command(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        let name = prompt.strip_prefix('/').and_then(|s| s.split_whitespace().next()).unwrap_or("");
        if !self.native_commands(session_id).is_some_and(|commands| commands.iter().any(|command| command.name == name)) {
            return Err(AdapterError::new("command is not available in this native session").with_code("unsupportedOperation").with_pre_send(true));
        }
        let vendor = self.vendor(session_id)?;
        if mode == PromptMode::Steer {
            return Err(AdapterError::new("Claude does not support verified in-flight Steer").with_code("unsupportedOperation").with_pre_send(true));
        }
        if self.is_disconnected(session_id) || self.active.contains_key(session_id) {
            return Err(AdapterError::new("Claude CLI is unavailable or busy").with_code("unsupportedOperation").with_pre_send(true));
        }
        // Recheck after all preflight work, immediately before the provider write.
        if !self.native_commands(session_id).is_some_and(|commands| commands.iter().any(|command| command.name == name)) {
            return Err(AdapterError::new("command is not available in this native session").with_code("unsupportedOperation").with_pre_send(true));
        }
        let turn_id = local_id("claude-turn");
        self.process(session_id)?.send_user_message(prompt)?;
        self.active.insert(session_id.to_owned(), turn_id.clone());
        let _ = vendor;
        Ok(StartedTurn { session_id: session_id.to_owned(), turn_id })
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active.get(session_id).cloned()
    }

    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        true
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let _ = self.vendor(session_id)?;
        let Some(turn_id) = self.active.get(session_id).cloned() else {
            return Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            });
        };
        self.process(session_id)?.interrupt()?;
        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: Some(turn_id),
            turn_status: Some(TurnStatus::Interrupted),
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let _ = self.vendor(session_id)?;
        if self.active.get(session_id).map(String::as_str) != Some(turn_id) {
            return Err(AdapterError::new(format!(
                "no active turn {turn_id} for session {session_id}"
            )));
        }
        let result = self.process(session_id)?.wait_result(timeout)?;
        let assistant_text = result
            .get("__assistantText")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let subtype = result.get("subtype").and_then(Value::as_str).unwrap_or("");
        let is_error = result
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (mut status, mut raw_status) = classify_claude_result(subtype, is_error);
        let diagnostic = subtype == "error_during_execution" && is_error
            && result.get("errors").and_then(Value::as_array).is_some_and(|errors|
                errors.iter().any(|error| error.as_str().is_some_and(|s|
                    s.starts_with("[ede_diagnostic] result_type=user "))));
        let process = self.process(session_id)?;
        if diagnostic && process.interrupt_requested {
            if process.journal_confirms_interruption() {
                status = TurnStatus::Interrupted;
                raw_status = "interrupted";
            } else {
                return Err(AdapterError::new("Claude interrupt outcome unknown: no correlated journal marker"));
            }
        }
        // Error-result variants carry descriptions in `errors`, rather than
        // the success-oriented `result` string. Preserve either wire shape.
        let vendor_error = (status == TurnStatus::Failed).then(|| {
            result
                .get("result")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    let text = result
                        .get("errors")?
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    (!text.is_empty()).then_some(text)
                })
                .unwrap_or_else(|| format!("Claude result failed ({subtype})"))
        });
        let outcome = TurnOutcome {
            turn_id: turn_id.to_owned(),
            status,
            raw_status: raw_status.to_owned(),
            assistant_text: if assistant_text.is_empty() {
                result
                    .get("result")
                    .and_then(Value::as_str)
                    .or(vendor_error.as_deref())
                    .unwrap_or("")
                    .to_owned()
            } else {
                assistant_text
            },
            vendor_error,
            parts: result.get("__parts").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
        };
        self.active.remove(session_id);
        self.sync_native_id(session_id);
        self.history
            .entry(session_id.to_owned())
            .or_default()
            .push(outcome.clone());
        Ok(outcome)
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        let turn_id = self.active.get(session_id)?.clone();
        let vendor = self.sessions.get(session_id)?;
        let process = self.processes.get(vendor)?;
        let state = process.shared.try_lock().ok()?;
        let mut parts = state.parts.clone();
        parts.extend(state.preview.values().cloned());
        let mut assistant_text = state.assistant_text.clone();
        for part in state.preview.values() { if let pharos_api::TurnPart::Text { text } = part { assistant_text.push_str(text); } }
        Some(TurnOutcome { turn_id, status: TurnStatus::InProgress, raw_status: "inProgress".into(), assistant_text, vendor_error: None, parts })
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let _ = self.vendor(session_id)?;
        Ok(self.history.get(session_id).cloned().unwrap_or_default())
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        let mut frames = Vec::new();
        for (session_id, process) in &mut self.processes {
            for message in process.take_native_requests() {
                if message.get("type").and_then(Value::as_str) == Some("control_response") {
                    let _ = process.write_json(&message);
                } else if let Some(mut frame) = native_frame(&message, session_id) {
                    let correlation = local_id("claude-request");
                    self.pending
                        .insert(correlation.clone(), (session_id.clone(), frame.native_id));
                    frame.native_id = Value::String(correlation);
                    frames.push(frame);
                }
            }
        }
        frames
    }

    fn take_withdrawn_native(&mut self) -> Vec<String> {
        let mut withdrawn = Vec::new();
        for (session_id, process) in &mut self.processes {
            let Ok(mut state) = process.shared.lock() else {
                continue;
            };
            let cancelled = std::mem::take(&mut state.withdrawn);
            let disconnected = state.reader_done
                || process
                    .child
                    .try_wait()
                    .map_or(true, |status| status.is_some());
            self.pending.retain(|correlation, (owner, native_id)| {
                if owner == session_id && (disconnected || cancelled.contains(native_id)) {
                    withdrawn.push(correlation.clone());
                    false
                } else {
                    true
                }
            });
        }
        withdrawn
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<(), AdapterError> {
        // Check cancellation/exit observations before accepting a late answer.
        // Keep their host correlations for the normal withdrawal poll below.
        let correlation = request
            .native_id
            .as_str()
            .ok_or_else(|| AdapterError::new("invalid Claude question correlation"))?;
        let (session_id, native_id) = self
            .pending
            .get(correlation)
            .filter(|(session_id, _)| session_id == &request.session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new("Claude question is no longer pending"))?;
        if self.is_disconnected(&session_id)
            || self.processes.get(&session_id).is_some_and(|process| {
                process
                    .shared
                    .lock()
                    .map_or(true, |state| state.withdrawn.contains(&native_id))
            })
        {
            return Err(AdapterError::new("Claude question is no longer available"));
        }
        let mut response = match reply.get("result") {
            Some(result) => result.clone(),
            None => reply,
        };
        // Claude pre-v2.1.207 rejected an allow without `updatedInput`; echo the
        // original tool input for permission/approval replies that omit it.
        if response.get("behavior").and_then(Value::as_str) == Some("allow")
            && response.get("updatedInput").is_none()
            && let Some(input) = request.payload.get("input")
            && let Some(object) = response.as_object_mut()
        {
            object.insert("updatedInput".into(), input.clone());
        }
        self.process(&session_id)?.respond(&native_id, response)?;
        self.pending.remove(correlation);
        Ok(())
    }

    fn close(&mut self) {
        for (_, mut process) in self.processes.drain() {
            process.close();
        }
        self.sessions.clear();
        self.native_sessions.clear();
        self.active.clear();
        self.history.clear();
        self.pending.clear();
    }
}

impl Drop for ClaudeCliAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

/// Surface one Claude control request as a native frame. The whole request is
/// kept so the mapper can see `tool_name`, `input` and the real `request_id`.
pub fn native_frame(message: &Value, session_id: &str) -> Option<NativeQuestionRequest> {
    if message.get("type").and_then(Value::as_str) != Some("control_request") {
        return None;
    }
    let request = message.get("request")?;
    let subtype = request.get("subtype").and_then(Value::as_str)?;
    if !matches!(subtype, "can_use_tool" | "elicitation") {
        return None;
    }
    let tool = request
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let method = if tool.is_empty() {
        subtype.to_owned()
    } else {
        format!("{subtype}:{tool}")
    };
    Some(NativeQuestionRequest {
        native_id: message.get("request_id").cloned()?,
        method,
        payload: request.clone(),
        session_id: session_id.to_owned(),
    })
}

pub fn resolve_claude_executable() -> Result<PathBuf, String> {
    if let Some(raw) = std::env::var_os("PHAROS_CLAUDE_BIN") {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "PHAROS_CLAUDE_BIN={} is not an executable file",
            path.display()
        ));
    }
    if let Some(found) = which("claude") {
        return Ok(found);
    }
    // The official user installer uses ~/.local/bin, which Finder-launched
    // applications generally do not inherit through PATH.
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".local/bin/claude");
        if path.is_file() {
            return Ok(path);
        }
    }
    for candidate in ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"] {
        let path = PathBuf::from(candidate);
        if path.is_absolute() {
            if path.is_file() {
                return Ok(path);
            }
            continue;
        }
        if let Some(found) = which(candidate) {
            return Ok(found);
        }
    }
    Err("`claude` CLI not found on PATH (set PHAROS_CLAUDE_BIN); \
         the Claude adapter needs the CLI to exist, it never fakes a session"
        .into())
}

fn which(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn native_commands_follow_live_session_initialization() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("claude");
        std::fs::write(&shim, "#!/bin/sh\nwhile read line; do :; done\n").unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let session = adapter.start_session(StartSessionRequest {
            workspace_path: root.path().display().to_string(), mode: None, model: None,
        }).unwrap().session_id;
        assert_eq!(adapter.native_commands(&session), None);
        assert_eq!(adapter.native_commands("other"), None);
        let process = adapter.processes.get(&session).unwrap();
        handle_incoming(&process.shared, &process.cv, json!({"type":"system", "subtype":"init", "slash_commands":["compact", "custom:one", "compact", "bad\nname", {}, "/bad"]}));
        assert_eq!(adapter.native_commands(&session), None);
        handle_incoming(&process.shared, &process.cv, json!({"type":"system", "subtype":"init", "slash_commands":["compact", "custom:one"]}));
        let commands = adapter.native_commands(&session).unwrap();
        assert_eq!(commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["compact", "custom:one"]);
        assert!(commands.iter().all(|c| c.description.is_empty() && c.input_hint.is_none()));
        let process = adapter.processes.get(&session).unwrap();
        handle_incoming(&process.shared, &process.cv, json!({"type":"system", "subtype":"init", "slash_commands":[]}));
        assert_eq!(adapter.native_commands(&session), Some(vec![]));
        adapter.processes.get_mut(&session).unwrap().close();
        assert_eq!(adapter.native_commands(&session), None);
    }

    #[test]
    fn journal_marker_requires_exact_turn_ancestry_and_non_meta_message() {
        let prompt = json!({"type":"user", "uuid":"target", "message":{"role":"user","content":[{"type":"text","text":"prompt"}]}});
        let assistant = json!({"type":"assistant", "uuid":"a", "parentUuid":"target"});
        let marker = json!({"type":"user", "uuid":"m", "parentUuid":"a", "message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}});
        let encode = |values: Vec<Value>| values.iter().map(Value::to_string).collect::<Vec<_>>().join("\n").into_bytes();
        assert!(claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), marker.clone()]), "target"));
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), marker.clone()]), "target"));
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), marker.clone()]), "wrong"));
        let tool_result = json!({"type":"user", "uuid":"tool-result", "parentUuid":"a", "message":{"role":"user","content":[{"type":"tool_result","is_error":true}]}});
        let mut tool_marker = marker.clone(); tool_marker["parentUuid"] = json!("tool-result");
        tool_marker["message"]["content"][0]["text"] = json!("[Request interrupted by user for tool use]");
        assert!(claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), tool_result.clone(), tool_marker.clone()]), "target"));
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), tool_result.clone(), tool_marker.clone()]), "wrong"));
        let mut near = tool_marker.clone(); near["message"]["content"][0]["text"] = json!("[Request interrupted by user for tool use] extra");
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), tool_result.clone(), near]), "target"));
        let mut meta_tool = tool_marker.clone(); meta_tool["isMeta"] = json!(true);
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), tool_result.clone(), meta_tool]), "target"));
        let mut meta = marker.clone(); meta["isMeta"] = json!(true);
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), meta]), "target"));
        let later = json!({"type":"user", "uuid":"later", "parentUuid":"a", "message":{"role":"user","content":[{"type":"text","text":"next"}]}});
        let mut stale = marker.clone(); stale["parentUuid"] = json!("later");
        let mut stale_tool = tool_marker; stale_tool["parentUuid"] = json!("later");
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt.clone(), assistant.clone(), later.clone(), stale_tool]), "target"));
        assert!(!claude_journal_has_interrupt(&encode(vec![prompt, assistant, later, stale]), "target"));
    }

    #[test]
    fn only_explicit_interruption_subtypes_override_error_flag() {
        assert_eq!(classify_claude_result("interrupted", true).0, TurnStatus::Interrupted);
        assert_eq!(classify_claude_result("cancelled", true).0, TurnStatus::Interrupted);
        assert_eq!(classify_claude_result("error_during_execution", true).0, TurnStatus::Failed);
        assert_eq!(classify_claude_result("success", false).0, TurnStatus::Completed);
    }

    #[test]
    fn correlated_interrupt_tracks_only_the_matching_active_session() {
        let mut adapter = ClaudeCliAdapter {
            executable: PathBuf::new(), processes: HashMap::new(), sessions: HashMap::new(),
            native_sessions: HashMap::new(), active: HashMap::new(), history: HashMap::new(),
            pending: HashMap::new(),
        };
        assert!(adapter.supports_correlated_interrupt("s"));
        assert_eq!(adapter.active_turn_id("s"), None);
        adapter.active.insert("s".into(), "turn".into());
        assert_eq!(adapter.active_turn_id("s").as_deref(), Some("turn"));
        assert_eq!(adapter.active_turn_id("other"), None);
    }

    #[test]
    fn generated_identities_are_unique_across_fresh_processes() {
        const CHILD: &str = "PHAROS_CLAUDE_ID_TEST_OUTPUT";
        let prefixes = ["claude", "claude-turn", "claude-request", "interrupt"];
        if let Some(path) = std::env::var_os(CHILD) {
            let ids: Vec<_> = prefixes.iter().map(|prefix| local_id(prefix)).collect();
            std::fs::write(path, serde_json::to_vec(&ids).unwrap()).unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut samples = Vec::new();
        for index in 0..2 {
            let path = dir.path().join(index.to_string());
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::generated_identities_are_unique_across_fresh_processes"])
                .env(CHILD, &path).status().unwrap();
            assert!(status.success());
            let ids: Vec<String> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            for (id, prefix) in ids.iter().zip(prefixes) {
                let suffix = id.strip_prefix(&format!("{prefix}-")).unwrap();
                assert_eq!(uuid::Uuid::parse_str(suffix).unwrap().get_version_num(), 4);
                assert_ne!(id, &format!("{prefix}-1"));
            }
            samples.push(ids);
        }
        assert!(samples[0].iter().zip(&samples[1]).all(|(a, b)| a != b));
    }

    #[test]
    fn error_result_preserves_descriptions_from_errors_array() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("claude-error.py");
        std::fs::write(&shim, r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    print(json.dumps({'type':'result','subtype':'error_during_execution','is_error':True,
                      'errors':['No conversation found with session ID: fixture-native']}), flush=True)
"#).unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let session = adapter
            .start_session(StartSessionRequest {
                workspace_path: root.path().display().to_string(),
                mode: None,
                model: None,
            })
            .unwrap();
        let turn = adapter
            .send_prompt(&session.session_id, "fixture error", PromptMode::Queue)
            .unwrap();
        let result = adapter
            .wait_turn(&session.session_id, &turn.turn_id, Duration::from_secs(3))
            .unwrap();
        assert_eq!(result.status, TurnStatus::Failed);
        assert_eq!(
            result.vendor_error.as_deref(),
            Some("No conversation found with session ID: fixture-native")
        );
        assert_eq!(
            result.assistant_text,
            "No conversation found with session ID: fixture-native"
        );
    }

    #[test]
    fn diagnostic_output_does_not_block_turn_completion() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("claude-stderr.py");
        std::fs::write(
            &shim,
            r#"#!/usr/bin/env python3
import json, sys
sys.stderr.write('diagnostic\n' * 100000)
sys.stderr.flush()
for line in sys.stdin:
    print(json.dumps({'type':'result','subtype':'success','result':'DONE'}), flush=True)
"#,
        )
        .unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let session = adapter
            .start_session(StartSessionRequest {
                workspace_path: root.path().display().to_string(),
                mode: None,
                model: None,
            })
            .unwrap();
        let turn = adapter
            .send_prompt(&session.session_id, "hello", PromptMode::Queue)
            .unwrap();
        let result = adapter
            .wait_turn(&session.session_id, &turn.turn_id, Duration::from_secs(2))
            .unwrap();
        assert_eq!(result.assistant_text, "DONE");
    }

    #[test]
    fn concurrent_sessions_keep_processes_native_ids_and_questions_separate() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("claude-protocol.py");
        std::fs::write(&shim, r#"#!/usr/bin/env python3
import json, os, sys
native = 'native-' + str(os.getpid())
label = None
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get('type') == 'user':
        label = frame['message']['content'][0]['text']
        print(json.dumps({'type':'system','subtype':'init','session_id':native}), flush=True)
        print(json.dumps({'type':'control_request','request_id':'same-native-request','request':{'subtype':'can_use_tool','tool_name':'AskUserQuestion','input':{'label':label}}}), flush=True)
    elif frame.get('type') == 'control_response':
        answer = frame['response']['response']['answer']
        print(json.dumps({'type':'result','subtype':'success','session_id':native,'result':label + ':' + answer}), flush=True)
"#).unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let mut sessions = Vec::new();
        let mut turns = Vec::new();
        for label in ["A", "B"] {
            let session = adapter
                .start_session(StartSessionRequest {
                    workspace_path: root.path().display().to_string(),
                    mode: None,
                    model: None,
                })
                .unwrap();
            let turn = adapter
                .send_prompt(&session.session_id, label, PromptMode::Queue)
                .unwrap();
            sessions.push(session);
            turns.push(turn);
        }
        let mut questions = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while questions.len() < 2 && Instant::now() < deadline {
            questions.extend(adapter.take_native_questions());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(questions.len(), 2);
        assert_ne!(
            questions[0].native_id, questions[1].native_id,
            "colliding provider IDs need distinct host correlations"
        );
        for (index, label) in ["A", "B"].into_iter().enumerate() {
            let question = questions
                .iter()
                .find(|q| q.payload["input"]["label"] == label)
                .unwrap();
            assert_eq!(
                question.session_id, sessions[index].session_id,
                "each question must retain its originating session"
            );
        }
        assert_ne!(
            adapter.native_session_id(&sessions[0].session_id),
            adapter.native_session_id(&sessions[1].session_id)
        );
        for index in [1, 0] {
            let question = questions
                .iter()
                .find(|q| q.session_id == sessions[index].session_id)
                .unwrap();
            adapter
                .respond_native_question(
                    question,
                    json!({"result":{"answer":format!("answer-{index}")}}),
                )
                .unwrap();
            let outcome = adapter
                .wait_turn(
                    &sessions[index].session_id,
                    &turns[index].turn_id,
                    Duration::from_secs(5),
                )
                .unwrap();
            assert_eq!(
                outcome.assistant_text,
                format!("{}:answer-{index}", ["A", "B"][index])
            );
        }
        let mut unknown = questions[0].clone();
        unknown.session_id = "unknown-session".into();
        assert!(
            adapter
                .respond_native_question(&unknown, json!({"result":{}}))
                .is_err()
        );

        for session in &sessions {
            adapter
                .send_prompt(&session.session_id, "again", PromptMode::Queue)
                .unwrap();
        }
        let mut pending = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while pending.len() < 2 && Instant::now() < deadline {
            pending.extend(adapter.take_native_questions());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(pending.len(), 2);
        let cancelled = pending
            .iter()
            .find(|q| q.session_id == sessions[0].session_id)
            .unwrap();
        let remaining = pending
            .iter()
            .find(|q| q.session_id == sessions[1].session_id)
            .unwrap();
        let process = adapter.processes.get(&sessions[0].session_id).unwrap();
        handle_incoming(
            &process.shared,
            &process.cv,
            json!({"type":"control_cancel_request","request_id":"same-native-request"}),
        );
        assert_eq!(
            adapter.take_withdrawn_native(),
            vec![cancelled.native_id.as_str().unwrap()]
        );
        assert!(
            adapter
                .respond_native_question(cancelled, json!({"result":{"answer":"stale"}}))
                .is_err()
        );
        adapter
            .respond_native_question(remaining, json!({"result":{"answer":"still-live"}}))
            .unwrap();
        adapter
            .processes
            .get_mut(&sessions[0].session_id)
            .unwrap()
            .child
            .kill()
            .unwrap();
        adapter
            .processes
            .get_mut(&sessions[0].session_id)
            .unwrap()
            .child
            .wait()
            .unwrap();
        assert!(adapter.is_disconnected(&sessions[0].session_id));
        assert!(!adapter.is_disconnected(&sessions[1].session_id));
        let error = adapter
            .send_prompt(&sessions[0].session_id, "after exit", PromptMode::Queue)
            .unwrap_err();
        assert!(
            error.is_pre_send(),
            "a known exited CLI must permit same-session recovery before sending: {error}"
        );
    }

    #[test]
    fn control_requests_are_surfaced_and_other_events_are_not() {
        let message = json!({
            "type": "control_request",
            "request_id": "req_01",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "input": {"questions": [{"question": "Which API?", "options": [{"label": "REST"}]}]}
            }
        });
        let frame = native_frame(&message, "claude-1").expect("frame");
        assert_eq!(frame.native_id, json!("req_01"));
        assert_eq!(frame.method, "can_use_tool:AskUserQuestion");
        assert_eq!(
            frame.payload["input"]["questions"][0]["question"],
            "Which API?"
        );

        let result = json!({"type": "result", "subtype": "success"});
        assert!(native_frame(&result, "s").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn session_peeks_are_isolated_and_model_reaches_child_argv() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("claude");
        let argv = root.path().join("argv");
        std::fs::write(&shim, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'; while read line; do :; done\n", argv.display())).unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let make = || StartSessionRequest { workspace_path: root.path().display().to_string(), mode: None, model: Some("mock-model".into()) };
        let a = adapter.start_session(make()).unwrap().session_id;
        let b = adapter.start_session(make()).unwrap().session_id;
        let ta = adapter.send_prompt(&a, "one", PromptMode::Queue).unwrap();
        let tb = adapter.send_prompt(&b, "two", PromptMode::Queue).unwrap();
        for (session, text) in [(&a, "alpha"), (&b, "beta")] {
            let process = adapter.processes.get(session).unwrap();
            handle_incoming(&process.shared, &process.cv, json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}}}));
        }
        let pa = adapter.peek_turn(&a).unwrap(); let pb = adapter.peek_turn(&b).unwrap();
        assert_eq!((pa.turn_id.as_str(), pa.assistant_text.as_str()), (ta.turn_id.as_str(), "alpha"));
        assert_eq!((pb.turn_id.as_str(), pb.assistant_text.as_str()), (tb.turn_id.as_str(), "beta"));
        assert!(adapter.peek_turn("wrong-session").is_none());
        assert!(adapter.wait_turn(&a, &tb.turn_id, Duration::from_millis(1)).is_err());
        let process = adapter.processes.get(&a).unwrap();
        handle_incoming(&process.shared, &process.cv, json!({"type":"assistant","message":{"content":[{"type":"text","text":"final"}]}}));
        handle_incoming(&process.shared, &process.cv, json!({"type":"result","subtype":"success","result":"final"}));
        assert_eq!(adapter.wait_turn(&a, &ta.turn_id, Duration::from_secs(1)).unwrap().assistant_text, "final");
        let process = adapter.processes.get(&a).unwrap();
        handle_incoming(&process.shared, &process.cv, json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"late"}}}));
        assert!(adapter.peek_turn(&a).is_none());
        assert_eq!(adapter.peek_turn(&b).unwrap().assistant_text, "beta");
        for _ in 0..100 { if argv.exists() { break; } std::thread::sleep(Duration::from_millis(10)); }
        let args = std::fs::read_to_string(argv).unwrap();
        assert!(args.lines().collect::<Vec<_>>().windows(2).any(|w| w == ["--model", "mock-model"]));
        assert!(args.lines().any(|a| a == "--include-partial-messages"));
    }

    #[test]
    fn partial_wire_preview_is_replaced_by_complete_assistant_frame() {
        let shared = Arc::new(Mutex::new(Shared { native_requests: VecDeque::new(), withdrawn: Vec::new(), results: VecDeque::new(), assistant_text: String::new(), parts: Vec::new(), preview: Default::default(), native_session_id: None, native_commands: None, child_error: None, reader_done: false }));
        let cv = Arc::new(Condvar::new());
        for event in [
            json!({"type":"message_start"}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}),
        ] { handle_incoming(&shared, &cv, json!({"type":"stream_event","event":event})); }
        assert!(matches!(shared.lock().unwrap().preview.get(&0), Some(pharos_api::TurnPart::Text { text }) if text == "hi"));
        handle_incoming(&shared, &cv, json!({"type":"assistant","message":{"content":[{"type":"text","text":"hi there"}]}}));
        let state = shared.lock().unwrap();
        assert!(state.preview.is_empty());
        assert_eq!(state.assistant_text, "hi there");
        assert_eq!(state.parts.len(), 1);
    }

    #[test]
    fn missing_claude_binary_is_an_explicit_error() {
        let error = match ClaudeCliAdapter::connect_executable(Path::new(
            "/nonexistent/pharos-claude-binary",
        )) {
            Ok(_) => panic!("a missing binary must never produce a session"),
            Err(error) => error,
        };
        assert!(error.message.contains("claude"), "{}", error.message);
        assert!(error.message.contains("not installed") || error.message.contains("not available"));
    }

    #[test]
    fn start_session_honors_workspace_cwd_and_rejects_missing_directory() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("project-ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let pwd_log = dir.path().join("spawn-pwd.txt");
        let shim = dir.path().join("fake-claude.sh");
        std::fs::write(
            &shim,
            format!("#!/bin/sh\npwd > \"{}\"\nsleep 2\n", pwd_log.display()),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&shim).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&shim, perms).unwrap();

        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let missing = adapter.start_session(StartSessionRequest {
            workspace_path: dir.path().join("missing-dir").display().to_string(),
            mode: None,
            model: None,
        });
        assert!(missing.is_err());

        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: workspace.display().to_string(),
                mode: Some("safe".into()),
                model: None,
            })
            .unwrap();
        assert!(started.session_id.starts_with("claude-"));
        // Wait for the observed child output, including under parallel-suite load.
        let deadline = Instant::now() + Duration::from_secs(5);
        let observed = loop {
            if let Ok(observed) = std::fs::read_to_string(&pwd_log)
                && !observed.trim().is_empty()
            {
                break observed;
            }
            assert!(
                Instant::now() < deadline,
                "child did not report its working directory"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        let expected = std::fs::canonicalize(&workspace).unwrap();
        let actual = std::fs::canonicalize(observed.trim()).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn yolo_mode_passes_bypass_permissions_and_tracks_clear_session_id_drift() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let argv_log = dir.path().join("claude-argv.txt");
        let shim = dir.path().join("fake-claude-yolo.sh");
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\n' \"$*\" >> \"{}\"\n\
             while IFS= read -r line; do\n\
               echo '{{\"type\":\"system\",\"session_id\":\"claude-real-1\"}}'\n\
               echo '{{\"type\":\"conversation_reset\",\"new_session_id\":\"claude-real-2\"}}'\n\
               echo '{{\"type\":\"assistant\",\"session_id\":\"claude-real-2\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"done\"}}]}}}}'\n\
               echo '{{\"type\":\"result\",\"subtype\":\"success\",\"session_id\":\"claude-real-2\"}}'\n\
             done\n",
            argv_log.display()
        );
        std::fs::write(&shim, script).unwrap();
        let mut perms = std::fs::metadata(&shim).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&shim, perms).unwrap();

        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: workspace.display().to_string(),
                mode: Some("yolo".into()),
                model: None,
            })
            .unwrap();
        let turn = adapter
            .send_prompt(&started.session_id, "/clear", PromptMode::Queue)
            .unwrap();
        let outcome = adapter
            .wait_turn(&started.session_id, &turn.turn_id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.assistant_text, "done");
        assert_eq!(
            adapter.native_session_id(&started.session_id).as_deref(),
            Some("claude-real-2")
        );
        let argv_dump = std::fs::read_to_string(&argv_log).unwrap();
        assert!(argv_dump.contains("--permission-mode bypassPermissions"));
        assert!(
            argv_dump.contains("--permission-prompt-tool stdio"),
            "human decisions must use the host's control channel"
        );

        let turn = adapter
            .send_prompt(&started.session_id, "next", PromptMode::Queue)
            .unwrap();
        assert!(
            adapter
                .send_prompt(&started.session_id, "duplicate", PromptMode::Queue)
                .is_err(),
            "a second prompt must not replace an in-flight turn"
        );
        assert!(
            adapter
                .send_prompt(&started.session_id, "steer", PromptMode::Steer)
                .is_err(),
            "Claude Steer has not been verified and must be rejected"
        );
        adapter
            .wait_turn(&started.session_id, &turn.turn_id, Duration::from_secs(5))
            .unwrap();

        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: workspace.display().to_string(),
                    mode: Some("yolo".into()),
                    model: None,
                },
                "claude-real-2",
            )
            .unwrap();
        assert_eq!(resumed.vendor_thread_id, "claude-real-2");
        let mut argv_dump = String::new();
        for _ in 0..20 {
            argv_dump = std::fs::read_to_string(&argv_log).unwrap_or_default();
            if argv_dump.contains("--resume claude-real-2") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            argv_dump.contains("--resume claude-real-2"),
            "unexpected argv log: {argv_dump}"
        );
    }

    #[test]
    fn control_cancel_request_withdraws_pending_and_eof_fails_honestly() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let release_flag = dir.path().join("release-cancel");
        let shim = dir.path().join("fake-claude-cancel-eof.sh");
        let script = format!(
            "#!/bin/sh\n\
             IFS= read -r line\n\
             echo '{{\"type\":\"system\",\"session_id\":\"claude-cancel-1\"}}'\n\
             echo '{{\"type\":\"control_request\",\"request_id\":\"req-cancel-9\",\"request\":{{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\",\"input\":{{\"command\":\"echo hi\"}}}}}}'\n\
             while [ ! -f \"{}\" ]; do sleep 0.02; done\n\
             echo '{{\"type\":\"control_cancel_request\",\"request_id\":\"req-cancel-9\"}}'\n\
             exit 1\n",
            release_flag.display()
        );
        std::fs::write(&shim, script).unwrap();
        let mut perms = std::fs::metadata(&shim).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&shim, perms).unwrap();

        let mut adapter = ClaudeCliAdapter::connect_executable(&shim).unwrap();
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: workspace.display().to_string(),
                mode: Some("safe".into()),
                model: None,
            })
            .unwrap();
        let turn = adapter
            .send_prompt(
                &started.session_id,
                "trigger cancel and exit",
                PromptMode::Queue,
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let surfaced = loop {
            let frames = adapter.take_native_questions();
            if let Some(frame) = frames.into_iter().next() {
                break frame;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for control_request"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let correlation = surfaced
            .native_id
            .as_str()
            .expect("correlation string")
            .to_owned();

        std::fs::write(&release_flag, b"go").unwrap();
        let err = adapter
            .wait_turn(&started.session_id, &turn.turn_id, Duration::from_secs(5))
            .expect_err("CLI EOF before result must never fabricate completion");
        assert!(
            err.message.contains("exited before the turn completed"),
            "{err}"
        );
        assert!(
            adapter
                .respond_native_question(&surfaced, json!({"behavior": "allow"}))
                .is_err(),
            "late reply to a cancelled/exited control request must be rejected"
        );
        let withdrawn = adapter.take_withdrawn_native();
        assert!(
            withdrawn.iter().any(|id| id == &correlation),
            "expected surfaced correlation {correlation} in withdrawn list, got {withdrawn:?}"
        );
    }
}


/// Provider-owned discovery layout for this vendor's session store.
    pub fn discovery_spec() -> pharos_agent_session::DiscoverySourceSpec {
        pharos_agent_session::DiscoverySourceSpec {
            agent: "claude",
            rel_dirs: &[".claude/projects"],
            extensions: &["jsonl"],
            max_depth: 3,
            env_dir: Some(("CLAUDE_CONFIG_DIR", "projects")),
            path_filter: None,
        }
    }

/// Display-only resume command for a discovered session. The core trims and
/// validates the id and owns the agent/alias routing; this never executes.
pub fn resume_command(native_id: &str) -> String {
    format!("claude --resume {native_id}")
}

#[cfg(test)]
mod discovery_spec_tests {
    #[test]
    fn claude_layout_is_unchanged() {
        let spec = super::discovery_spec();
        assert_eq!(spec.agent, "claude");
        assert_eq!(spec.rel_dirs, [".claude/projects"].as_slice());
        assert_eq!(spec.extensions, ["jsonl"].as_slice());
        assert_eq!(spec.max_depth, 3);
        assert_eq!(spec.env_dir, Some(("CLAUDE_CONFIG_DIR", "projects")));
    }

    #[test]
    fn resume_command_renders_the_existing_string() {
        assert_eq!(super::resume_command("native-1"), "claude --resume native-1");
    }
}
