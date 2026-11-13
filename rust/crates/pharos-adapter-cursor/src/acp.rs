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
use crate::surface_ingest::CursorSurfaceMapper;
use pharos_api::{
    AdapterManifest, NativeQuestionRequest, SurfaceAdapterKind, SurfaceIngestItem,
};
use pharos_codex_adapter::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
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

struct Shared {
    /// Completed JSON-RPC responses keyed by numeric id.
    responses: HashMap<u64, Result<Value, String>>,
    /// Assistant text accumulated per in-flight prompt id.
    assistant_text: HashMap<u64, String>,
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
    child: Child,
    stdin: ChildStdin,
    shared: Arc<Mutex<Shared>>,
    cv: Arc<Condvar>,
    next_id: u64,
    closed: Arc<AtomicBool>,
}

impl AcpStdio {
    fn spawn(executable: &Path) -> Result<Self, AdapterError> {
        let mut child = Command::new(executable)
            .arg("acp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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
            responses: HashMap::new(),
            assistant_text: HashMap::new(),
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
            child,
            stdin,
            shared,
            cv,
            next_id: 1,
            closed,
        };
        transport.handshake()?;
        Ok(transport)
    }

    fn handshake(&mut self) -> Result<(), AdapterError> {
        let _ = self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": true, "writeTextFile": true}},
                "clientInfo": {"name": "pharos", "version": "0.1.0"}
            }),
        )?;
        self.notify("initialized", json!({}))?;
        Ok(())
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn write_json(&mut self, value: &Value) -> Result<(), AdapterError> {
        let bytes =
            serde_json::to_vec(value).map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&bytes)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(format!("cursor acp write: {error}")))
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
    fn start_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
    ) -> Result<(u64, String), AdapterError> {
        let id = self.alloc_id();
        let turn_id = format!("cursor-acp-turn-{id}");
        {
            let mut state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("cursor acp lock poisoned"))?;
            state.assistant_text.insert(id, String::new());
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
            accumulate_chunk(&mut state, &message);
            // ACP surface state is carried by session/update only.
            capture(&mut state.surface_updates, &message);
        } else {
            capture(&mut state.notifications, &message);
        }
        cv.notify_all();
    }
}

fn accumulate_chunk(state: &mut Shared, message: &Value) {
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let update = params.get("update").cloned().unwrap_or(params.clone());
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("agent_message_chunk") {
        return;
    }
    let chunk = update
        .pointer("/content/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    if chunk.is_empty() {
        return;
    }
    let Some(request_id) = state.active_prompt.get(session_id).copied() else {
        return;
    };
    if let Some(buf) = state.assistant_text.get_mut(&request_id) {
        buf.push_str(chunk);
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
        let transport = AcpStdio::spawn(executable)?;
        Ok(Self {
            executable: executable.to_path_buf(),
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
}

impl SessionAdapter for CursorAcpSessionAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Cursor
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
        capabilities.extend(pharos_api::surface_manifest_capabilities(
            SurfaceAdapterKind::CursorAcp,
        ));
        AdapterManifest {
            id: "pharos.cursor-acp".into(),
            kind: AdapterKind::Cursor,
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
        self.sessions.insert(vendor.clone(), vendor.clone());
        self.history.entry(vendor.clone()).or_default();
        // Right-panel surface: models/modes + the workspace root we asked for.
        let mut mapper = CursorSurfaceMapper::new(&vendor);
        let mut items = mapper.ingest_session_new(&result, Some(workspace_path.as_str()));
        items.extend(mapper.ingest_mcp_servers(&mcp_servers));
        self.surface_ingest.append(&mut items);
        self.surface_mappers.insert(vendor.clone(), mapper);
        Ok(StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: vendor,
        })
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        _mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor(session_id)?;
        let (request_id, turn_id) = self.transport()?.start_prompt(&vendor, prompt)?;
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
            vendor_error: None,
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

    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        let frames = match self.transport.as_mut() {
            Some(transport) => transport.take_surface_updates(),
            None => Vec::new(),
        };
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
        transport
            .take_notifications()
            .iter()
            .filter_map(|message| native_frame(message, &session_id))
            .collect()
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        // The mapper normally embeds the original JSON-RPC id; strip that
        // wrapper and pass the provider id explicitly.
        let result = match reply.get("result") {
            Some(result) => result.clone(),
            None => reply,
        };
        self.transport()?.respond(request.native_id.clone(), result)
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
        || lower.contains("session/request_permission");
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
}
