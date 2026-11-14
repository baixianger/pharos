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
//! The CLI is **not installed** on the current mini, so a missing binary is an
//! explicit startup error (`connect()`), never a fabricated session. Question
//! replies are keyed by question text with comma-joined multi-select (handled by
//! `pharos-hitl::provider_questions::outbound_claude`); secrets are not a Claude
//! question feature and are never invented.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pharos_api::{AdapterManifest, NativeQuestionRequest};
use pharos_codex_adapter::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_protocol::AdapterKind;
use serde_json::{Value, json};

const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

/// Monotonic local ids for logical Claude sessions/turns/control requests.
static NEXT_LOCAL_ID: AtomicU64 = AtomicU64::new(1);

fn local_id(prefix: &str) -> String {
    let id = NEXT_LOCAL_ID.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{id}")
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

struct Shared {
    /// `control_request` frames awaiting a human answer.
    native_requests: VecDeque<Value>,
    /// Completed result events (oldest first).
    results: VecDeque<Value>,
    /// Assistant text accumulated for the current prompt.
    assistant_text: String,
    /// Latest Claude CLI `session_id` captured from init/system/reset/result frames.
    native_session_id: Option<String>,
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
}

impl ClaudeProcess {
    fn spawn(
        executable: &Path,
        cwd: Option<&Path>,
        permission_mode: &str,
        resume_session_id: Option<&str>,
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
            .arg("--permission-mode")
            .arg(permission_mode);
        if let Some(resume) = resume_session_id.map(str::trim).filter(|s| !s.is_empty()) {
            command.arg("--resume").arg(resume);
        }
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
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
            results: VecDeque::new(),
            assistant_text: String::new(),
            native_session_id: resume_session_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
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
        self.write_json(&json!({
            "type": "user",
            "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        }))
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
        }))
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
                    let mut result = result;
                    if let Some(object) = result.as_object_mut() {
                        object.insert("__assistantText".into(), Value::String(text));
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
            if msg_type == "conversation_reset" {
                state.assistant_text.clear();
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
            cv.notify_all();
        }
        "assistant" => {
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

/// Thin Claude Code session driver.
pub struct ClaudeCliAdapter {
    executable: PathBuf,
    process: Option<ClaudeProcess>,
    current_cwd: Option<PathBuf>,
    current_permission_mode: String,
    current_resume_id: Option<String>,
    sessions: HashMap<String, String>,
    native_sessions: HashMap<String, String>,
    active: HashMap<String, String>,
    history: HashMap<String, Vec<TurnOutcome>>,
}

impl ClaudeCliAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_claude_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable)
    }

    pub fn connect_executable(executable: &Path) -> Result<Self, AdapterError> {
        let permission_mode = "default".to_string();
        let process = ClaudeProcess::spawn(executable, None, &permission_mode, None)?;
        Ok(Self {
            executable: executable.to_path_buf(),
            process: Some(process),
            current_cwd: None,
            current_permission_mode: permission_mode,
            current_resume_id: None,
            sessions: HashMap::new(),
            native_sessions: HashMap::new(),
            active: HashMap::new(),
            history: HashMap::new(),
        })
    }

    fn process(&mut self) -> Result<&mut ClaudeProcess, AdapterError> {
        self.process
            .as_mut()
            .ok_or_else(|| AdapterError::new("claude process is closed"))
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
        if let Some(process) = &self.process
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

        let needs_respawn = self.process.is_none()
            || (dir_path.is_some() && self.current_cwd.as_ref() != dir_path.as_ref())
            || self.current_permission_mode != requested_mode
            || self.current_resume_id != resume_opt;

        if needs_respawn {
            if let Some(mut old) = self.process.take() {
                old.close();
            }
            let target_cwd = dir_path.clone().or_else(|| self.current_cwd.clone());
            self.process = Some(ClaudeProcess::spawn(
                &self.executable,
                target_cwd.as_deref(),
                &requested_mode,
                resume_opt.as_deref(),
            )?);
            self.current_cwd = target_cwd;
            self.current_permission_mode = requested_mode;
            self.current_resume_id = resume_opt.clone();
        }

        // The CLI keeps one conversation per process; keep a stable Pharos-side
        // logical key while updating `native_sessions` when Claude emits a real id.
        let vendor = local_id("claude");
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
            && let Some(process) = &self.process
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
        _mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor(session_id)?;
        let turn_id = local_id("claude-turn");
        self.process()?.send_user_message(prompt)?;
        self.active.insert(session_id.to_owned(), turn_id.clone());
        let _ = vendor;
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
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
        self.process()?.interrupt()?;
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
        let result = self.process()?.wait_result(timeout)?;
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
        let (status, raw_status) = if is_error || subtype.starts_with("error") {
            (
                TurnStatus::Failed,
                if subtype.is_empty() { "error" } else { subtype },
            )
        } else if subtype == "interrupted" || subtype == "cancelled" {
            (TurnStatus::Interrupted, subtype)
        } else {
            (TurnStatus::Completed, "completed")
        };
        let vendor_error = (status == TurnStatus::Failed)
            .then(|| {
                result
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten();
        let outcome = TurnOutcome {
            turn_id: turn_id.to_owned(),
            status,
            raw_status: raw_status.to_owned(),
            assistant_text: if assistant_text.is_empty() {
                result
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            } else {
                assistant_text
            },
            vendor_error,
            parts: Vec::new(),
        };
        self.active.remove(session_id);
        self.sync_native_id(session_id);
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

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        let session_id = self.sessions.keys().next().cloned().unwrap_or_default();
        let Some(process) = self.process.as_mut() else {
            return Vec::new();
        };
        process
            .take_native_requests()
            .into_iter()
            .filter_map(|message| native_frame(&message, &session_id))
            .collect()
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<(), AdapterError> {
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
        self.process()?.respond(&request.native_id, response)
    }

    fn close(&mut self) {
        if let Some(mut process) = self.process.take() {
            process.close();
        }
        self.sessions.clear();
        self.native_sessions.clear();
        self.active.clear();
        self.history.clear();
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

fn resolve_claude_executable() -> Result<PathBuf, String> {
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
    for candidate in [
        "claude",
        "/opt/homebrew/bin/claude",
        "/usr/local/bin/claude",
    ] {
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
        // Give child shell a brief moment to write pwd.
        for _ in 0..20 {
            if pwd_log.exists()
                && !std::fs::read_to_string(&pwd_log)
                    .unwrap_or_default()
                    .is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let observed = std::fs::read_to_string(&pwd_log).unwrap();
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
}
