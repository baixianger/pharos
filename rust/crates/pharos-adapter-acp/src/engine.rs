//! Shared ACP session engine (JSON-RPC 2.0 over stdio).
//!
//! One implementation for every configured ACP command: initialize/load,
//! correlated requests, ordered turn projection, permission and elicitation
//! forms, native command catalogs, timeouts, reconnects and interaction
//! ownership. Vendor-only behaviour is supplied through the small
//! [`crate::extension::AcpSurfaceExtension`] seam; the engine never imports a
//! vendor crate and never claims a vendor surface on its own.
//!
//! Standard interaction methods (`session/request_permission`,
//! `elicitation/create`) are decoded here; a vendor may add its own methods
//! through the extension. The engine never invents a reply the agent did not
//! ask for and never retries a prompt whose outcome is unknown.

use crate::extension::AcpSurfaceExtension;
use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{InitializeRequest, InitializeResponse},
};
use crate::{AcpChild, projection::AcpTurnParts};
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{
    AdapterManifest, NativeQuestionRequest, SurfaceIngestItem, TurnPart,
};
use pharos_protocol::AdapterKind;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_PENDING_NOTIFICATIONS: usize = 1_024;

struct Shared {
    native_commands: HashMap<String, Vec<pharos_protocol::session_config::NativeSessionCommand>>,
    config_options: HashMap<String, (u64, Value)>,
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
    child: AcpChild,
    shared: Arc<Mutex<Shared>>,
    cv: Arc<Condvar>,
    next_id: u64,
    closed: Arc<AtomicBool>,
    /// Advertised by `agentCapabilities.loadSession`.
    supports_load: bool,
    /// Advertised independently by `agentCapabilities.sessionCapabilities.resume`.
    supports_resume: bool,
    /// Raw initialize result. Kept so agent identity/auth/capabilities are not
    /// silently discarded; product capabilities are not inferred from it.
    initialize: Value,
}

impl AcpStdio {
    fn spawn(executable: &Path, args: &[String]) -> Result<Self, AdapterError> {
        let (child, stdout) = AcpChild::spawn(executable, args)?;
        let shared = Arc::new(Mutex::new(Shared {
            native_commands: HashMap::new(),
            config_options: HashMap::new(),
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
            .name("acp-reader".into())
            .spawn(move || read_loop(stdout, reader_shared, reader_cv, reader_closed))
            .map_err(|error| AdapterError::new(format!("spawn acp reader: {error}")))?;
        let mut transport = Self {
            connection_id: format!("acp-connection:{}", uuid::Uuid::new_v4()),
            retired_connections: Vec::new(),
            child,
            shared,
            cv,
            next_id: 1,
            closed,
            supports_load: false,
            supports_resume: false,
            initialize: Value::Null,
        };
        transport.handshake()?;
        Ok(transport)
    }

    fn handshake(&mut self) -> Result<(), AdapterError> {
        let mut params = serde_json::to_value(InitializeRequest::new(ProtocolVersion::V1))
            .map_err(|error| AdapterError::new(format!("encode ACP initialize: {error}")))?;
        params["clientCapabilities"]["elicitation"] = json!({"form": {}});
        let raw = self.request("initialize", params)?;
        let response: InitializeResponse = serde_json::from_value(raw.clone()).map_err(|error| {
            AdapterError::new(format!("invalid ACP initialize response: {error}"))
        })?;
        if response.protocol_version != ProtocolVersion::V1 {
            return Err(AdapterError::new(
                "ACP agent did not negotiate protocol version 1",
            ));
        }
        // `session/load` and `session/resume` are advertised independently:
        // never infer one from the other, and never keep only one of them.
        self.supports_load = response.agent_capabilities.load_session;
        self.supports_resume = resume_advertised(&raw);
        self.initialize = raw;
        self.notify("initialized", json!({}))?;
        Ok(())
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn write_json(&mut self, value: &Value) -> Result<(), AdapterError> {
        self.child.write_json(value)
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
        let turn_id = format!("acp-turn-{}", uuid::Uuid::new_v4());
        {
            let mut state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("acp lock poisoned"))?;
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
                    .map_err(|_| AdapterError::new("acp lock poisoned"))?;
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
                        "acp reader exited before response arrived",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new(format!(
                    "timed out waiting for acp response id={id}"
                )));
            }
            let state = self
                .shared
                .lock()
                .map_err(|_| AdapterError::new("acp lock poisoned"))?;
            let (state, _) = self
                .cv
                .wait_timeout(state, remaining.min(Duration::from_millis(500)))
                .map_err(|_| AdapterError::new("acp wait poisoned"))?;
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
        self.child.close();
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
            if let (Some(id), Some(update)) = (message.pointer("/params/sessionId").and_then(Value::as_str), message.pointer("/params/update")) {
                if update.get("sessionUpdate").and_then(Value::as_str) == Some("config_option_update") {
                    let generation = state.config_options.get(id).map_or(1, |(n, _)| n.saturating_add(1));
                    if let Some(options) = update.get("configOptions").filter(|v| v.is_array()) {
                        state.config_options.insert(id.to_owned(), (generation, options.clone()));
                    } else {
                        state.config_options.remove(id);
                    }
                }
            }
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

/// One connected ACP session engine.
pub struct AcpSessionAdapter {
    executable: PathBuf,
    args: Vec<String>,
    generic: bool,
    kind: AdapterKind,
    transport: Option<AcpStdio>,
    sessions: HashMap<String, String>,
    active: HashMap<String, ActiveTurn>,
    history: HashMap<String, Vec<TurnOutcome>>,
    /// Surface items produced by the vendor extension since the last drain.
    surface_ingest: Vec<SurfaceIngestItem>,
    /// Optional vendor hooks; `None` keeps the engine standard-only.
    extension: Option<Box<dyn AcpSurfaceExtension>>,
}

/// Identity of one configured ACP instance.
#[derive(Clone, Copy, Debug)]
pub struct AcpIdentity {
    /// Provider kind reported to the session layer.
    pub kind: AdapterKind,
    /// A generic instance only advertises capabilities its agent actually
    /// negotiated (for example `session/load`); a vendor instance keeps its
    /// established resume behaviour.
    pub generic: bool,
}

impl AcpIdentity {
    /// A configured generic ACP command.
    pub fn generic(kind: AdapterKind) -> Self {
        Self { kind, generic: true }
    }
    /// A vendor's own ACP transport with its established behaviour.
    pub fn provider(kind: AdapterKind) -> Self {
        Self { kind, generic: false }
    }
}

impl AcpSessionAdapter {
    /// Connect one configured ACP v1 command, optionally with vendor hooks.
    ///
    /// The caller resolves the executable and owns any vendor home; the engine
    /// never invokes a shell and never reads a vendor directory on its own.
    pub fn connect_command(
        executable: &Path,
        args: Vec<String>,
        identity: AcpIdentity,
        extension: Option<Box<dyn AcpSurfaceExtension>>,
    ) -> Result<Self, AdapterError> {
        let transport = AcpStdio::spawn(executable, &args).map_err(|mut error| {
            // Cursor keeps its established wording; a generic instance reports
            // the protocol-neutral transport error.
            if identity.kind == AdapterKind::CursorAcp {
                error.message =
                    format!("Cursor ACP: {}; the Cursor CLI is not available", error.message);
            }
            error
        })?;
        Ok(Self {
            executable: executable.to_path_buf(),
            args,
            generic: identity.generic,
            kind: identity.kind,
            transport: Some(transport),
            sessions: HashMap::new(),
            active: HashMap::new(),
            history: HashMap::new(),
            surface_ingest: Vec::new(),
            extension,
        })
    }

    /// Connect a configured ACP v1 command without invoking a shell.
    pub fn connect_generic(executable: &Path, args: Vec<String>) -> Result<Self, AdapterError> {
        Self::connect_command(executable, args, AcpIdentity::generic(AdapterKind::Acp), None)
    }

    /// Reuse ACP transport while preserving the provider's public identity.
    pub fn connect_generic_for(
        executable: &Path,
        args: Vec<String>,
        kind: AdapterKind,
    ) -> Result<Self, AdapterError> {
        Self::connect_command(executable, args, AcpIdentity::generic(kind), None)
    }

    /// Send the resume request the agent actually advertised.
    ///
    /// Generic instances never probe an unadvertised method. Cursor keeps its
    /// established load-first behaviour and the narrow fallback in the caller.
    fn resume_method_request(&mut self, params: &Value) -> Result<Value, AdapterError> {
        let (load, resume) = self
            .transport
            .as_ref()
            .map(|transport| (transport.supports_load, transport.supports_resume))
            .unwrap_or((false, false));
        if self.generic {
            if load {
                return self.transport()?.request("session/load", params.clone());
            }
            if resume {
                return self.transport()?.request("session/resume", params.clone());
            }
            return Err(AdapterError::new(
                "ACP agent did not advertise session/load or session/resume",
            )
            .with_code("unsupportedOperation")
            .with_pre_send(true));
        }
        self.transport()?.request("session/load", params.clone())
    }

    fn transport(&mut self) -> Result<&mut AcpStdio, AdapterError> {
        self.transport
            .as_mut()
            .ok_or_else(|| AdapterError::new("acp transport is closed"))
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
        if let Some(options) = result.get("configOptions").filter(|v| v.is_array()) {
            if let Some(transport) = self.transport.as_ref() {
                if let Ok(mut state) = transport.shared.lock() {
                    state.config_options.entry(vendor.clone()).or_insert((0, options.clone()));
                }
            }
        }
        // Vendor surface hook: models/modes plus the workspace root we asked
        // for, when the vendor supplies one. The engine itself claims none.
        if let Some(extension) = self.extension.as_mut() {
            let mut items =
                extension.on_session_started(&vendor, workspace_path, result, mcp_servers);
            self.surface_ingest.append(&mut items);
        }
        StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: vendor,
        }
    }
}

impl AcpSessionAdapter {
    fn send_prompt_checked(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
        native_command: bool,
    ) -> Result<StartedTurn, AdapterError> {
        if self.active.contains_key(session_id) {
            let message = if matches!(mode, PromptMode::Steer) {
                "ACP does not advertise an in-turn steer operation"
            } else {
                "ACP session already has an active prompt"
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
        if let Some(extension) = self.extension.as_mut() {
            let mut items = extension.on_turn_started(session_id);
            self.surface_ingest.append(&mut items);
        }
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

}

/// Extract only a well-formed select explicitly identified by the agent.
fn acp_config_select(options: &Value, category: &str) -> Option<(String, String, Vec<String>)> {
    let entries = options.as_array()?;
    if entries.len() > 128 { return None; }
    let entry = entries.iter().find(|entry| entry.get("category").and_then(Value::as_str) == Some(category)
        && entry.get("type").and_then(Value::as_str) == Some("select"))?;
    let id = entry.get("id")?.as_str()?.to_owned();
    let current = entry.get("currentValue")?.as_str()?.to_owned();
    if id.is_empty() || id.len() > 128 || current.len() > 512 { return None; }
    let mut values = Vec::new();
    for item in entry.get("options")?.as_array()? {
        if let Some(value) = item.get("value").and_then(Value::as_str) {
            values.push(value.to_owned());
        } else if let Some(group) = item.get("options").and_then(Value::as_array) {
            for value in group { values.push(value.get("value")?.as_str()?.to_owned()); }
        } else { return None; }
        if values.len() > 256 { return None; }
    }
    if values.iter().any(|value| value.is_empty() || value.len() > 512) || !values.contains(&current) { return None; }
    Some((id, current, values))
}

impl SessionAdapter for AcpSessionAdapter {
    fn input_config(&mut self, session_id: &str) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, AdapterError> {
        use pharos_protocol::session_config::{InputConfigField, InputModelOption, SessionInputConfig};
        let vendor = self.vendor(session_id)?;
        let busy = self.active.contains_key(session_id);
        let state = self.transport()?.shared.lock().map_err(|_| AdapterError::new("acp lock poisoned"))?;
        if state.reader_done { return Ok(None); }
        let Some((_, options)) = state.config_options.get(&vendor) else { return Ok(None); };
        let select = |category: &str| -> InputConfigField {
            let entry = acp_config_select(options, category);
            let (current, values) = entry.map(|(_, c, v)| (Some(c), v)).unwrap_or_default();
            let writable = !values.is_empty() && !busy;
            InputConfigField { current, pending: None, options: values, writable,
                reason: if writable { None } else if busy { Some("sessionBusy".into()) } else { Some("notReportedByProvider".into()) }, scope: "session".into() }
        };
        let model = select("model");
        let effort = select("thought_level");
        let models = model.options.iter().map(|id| InputModelOption { id: id.clone(), reasoning_efforts: if model.current.as_ref() == Some(id) { effort.options.clone() } else { Vec::new() }, default_reasoning_effort: None }).collect();
        let unknown = || InputConfigField { current: None, pending: None, options: Vec::new(), writable: false, reason: Some("notReportedByProvider".into()), scope: "session".into() };
        Ok(Some(SessionInputConfig { supports_combined_model_and_effort: false, model, reasoning_effort: effort, approval_policy: unknown(), sandbox: unknown(), mode: unknown(), models }))
    }

    fn set_input_config(&mut self, session_id: &str, model: Option<&str>, effort: Option<&str>) -> Result<(), AdapterError> {
        if model.is_some() && effort.is_some() {
            return Err(AdapterError::new("ACP configuration options must be changed separately").with_code("unsupportedOperation").with_pre_send(true));
        }
        if self.active.contains_key(session_id) {
            return Err(AdapterError::new("session is busy").with_code("unsupportedOperation").with_pre_send(true));
        }
        let (category, value) = match (model, effort) {
            (Some(value), None) => ("model", value),
            (None, Some(value)) => ("thought_level", value),
            _ => return Err(AdapterError::new("no configuration option supplied").with_code("invalidRequest").with_pre_send(true)),
        };
        let vendor = self.vendor(session_id)?;
        let (generation, config_id) = {
            let state = self.transport()?.shared.lock().map_err(|_| AdapterError::new("acp lock poisoned"))?;
            if state.reader_done { return Err(AdapterError::new("ACP connection is closed").with_code("unsupportedOperation").with_pre_send(true)); }
            let (generation, options) = state.config_options.get(&vendor).ok_or_else(|| AdapterError::new("configuration unavailable").with_code("unsupportedOperation").with_pre_send(true))?;
            let (id, _, values) = acp_config_select(options, category).ok_or_else(|| AdapterError::new("option unavailable").with_code("unsupportedOperation").with_pre_send(true))?;
            if !values.iter().any(|entry| entry == value) { return Err(AdapterError::new("value not in current provider options").with_code("invalidRequest").with_pre_send(true)); }
            (*generation, id)
        };
        let result = self.transport()?.request("session/set_config_option", json!({"sessionId":vendor,"configId":config_id,"value":value}));
        let transport = self.transport()?;
        let mut state = transport.shared.lock().map_err(|_| AdapterError::new("acp lock poisoned"))?;
        match result {
            Ok(result) => {
                let Some(options) = result.get("configOptions").filter(|v| v.is_array()) else {
                    state.config_options.remove(&vendor);
                    return Err(AdapterError::new("provider did not return configuration state"));
                };
                if state.config_options.get(&vendor).is_some_and(|(current, _)| *current == generation) {
                    state.config_options.insert(vendor, (generation.saturating_add(1), options.clone()));
                }
                Ok(())
            }
            Err(error) => { state.config_options.remove(&vendor); Err(error) }
        }
    }

    fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        let vendor = self.sessions.get(session_id)?;
        let state = self.transport.as_ref()?.shared.lock().ok()?;
        if state.reader_done { return None; }
        state.native_commands.get(vendor).cloned()
    }
    fn kind(&self) -> AdapterKind {
        self.kind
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
        // A vendor extension may add visible right-panel sections
        // (`surface:<section>`). Standard ACP adds none, so a generic instance
        // never advertises a surface it cannot feed.
        if let Some(extension) = self.extension.as_ref() {
            capabilities.extend(extension.capabilities());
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
        // ACP agents accept client-supplied MCP servers and do not enumerate the
        // connected set back, so the request param is the only source.
        let mcp_servers = json!([]);
        let mut result = self.transport()?.request(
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
            let (id, _, values) = result.get("configOptions").and_then(|options| acp_config_select(options, "model"))
                .ok_or_else(|| AdapterError::new("provider did not advertise a model selector").with_code("unsupportedOperation"))?;
            if !values.iter().any(|value| value == model) {
                return Err(AdapterError::new("model not in current provider options").with_code("invalidRequest"));
            }
            let updated = self.transport().map_err(|error| error.with_pre_send(false))?.request(
                "session/set_config_option",
                json!({"sessionId":vendor,"configId":id,"value":model}),
            ).map_err(|error| error.with_pre_send(false))?;
            if let Some(options) = updated.get("configOptions").filter(|v| v.is_array()) {
                result["configOptions"] = options.clone();
            } else {
                return Err(AdapterError::new("provider did not return configuration state"));
            }
        }
        Ok(self.finish_session_registration(vendor, &workspace_path, &result, &mcp_servers))
    }

    fn supports_resume(&self) -> bool {
        !self.generic
            || self
                .transport
                .as_ref()
                .is_some_and(|transport| transport.supports_load || transport.supports_resume)
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        if self.generic && !self.supports_resume() {
            return Err(AdapterError::new(
                "ACP agent did not advertise session/load or session/resume",
            )
            .with_code("unsupportedOperation")
            .with_pre_send(true));
        }
        let vendor_id = vendor_session_id.trim().to_owned();
        if vendor_id.is_empty() {
            return Err(AdapterError::new(
                "acp resume_session received empty vendor_session_id",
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
        if let Ok(mut state) = self.transport()?.shared.lock() {
            state.config_options.remove(&vendor_id);
        }
        let mut attempt = self.resume_method_request(&params);
        let lost = attempt
            .as_ref()
            .err()
            .is_some_and(|error| transport_lost(&error.message.to_ascii_lowercase()));
        if lost && !self.executable.as_os_str().is_empty() {
            let first_error = attempt
                .as_ref()
                .err()
                .cloned()
                .expect("a transport failure is present");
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
            // The replacement performed its own initialize; select the method
            // again from that handshake instead of reusing the old one. If the
            // new handshake advertises nothing, report the original transport
            // failure rather than claiming the request was never sent.
            attempt = match self.resume_method_request(&params) {
                Err(retry) if retry.code.as_deref() == Some("unsupportedOperation") => {
                    Err(first_error)
                }
                other => other,
            };
        }
        let result = match attempt {
            Ok(value) => value,
            Err(load_err) => {
                let lower = load_err.message.to_ascii_lowercase();
                if self.generic
                    && self.kind == AdapterKind::OpenCode
                    && lower.contains("does not belong to cwd")
                {
                    return Err(AdapterError::new(format!(
                        "OpenCode refused to resume because its original workspace differs from the workspace recorded by Pharos; verify the original directory before migrating this session: {}", load_err.message
                    )).with_code("workspaceMismatch"));
                }
                // Blind "method not found" probing is Cursor's historical
                // compatibility policy only. A generic ACP instance sends what
                // its handshake advertised and reports anything else honestly.
                if !self.generic
                    && (lower.contains("method not found")
                        || lower.contains("-32601")
                        || lower.contains("unsupported"))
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
        if let Some(extension) = self.extension.as_mut() {
            let mut items = extension.on_prompt_result(session_id, &result);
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
        let Some(extension) = self.extension.as_mut() else {
            // Standard ACP has no right-panel surface. The frames are still
            // drained so the transport queue cannot grow without a consumer.
            return Vec::new();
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
            let mut items = extension.on_session_update(&session_id, &update);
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
            if let Some(mut frame) = native_frame(&message, &session_id, self.extension.as_deref()) {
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

impl Drop for AcpSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

/// `sessionCapabilities.resume` is advertised independently of `loadSession`.
/// A present object (even `{}`) means the agent implements `session/resume`; an
/// explicit `false` or `null` means it does not.
fn resume_advertised(initialize: &Value) -> bool {
    match initialize.pointer("/agentCapabilities/sessionCapabilities/resume") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => true,
    }
}

/// Connection-level failures where replacing the child and re-handshaking is
/// the only meaningful retry. The prompt outcome stays unknown.
fn transport_lost(lower: &str) -> bool {
    lower.contains("broken pipe")
        || lower.contains("eof")
        || lower.contains("reader exited")
        || lower.contains("closed")
        || lower.contains("not running")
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

/// Surface a standard ACP interaction frame, or one a vendor extension
/// explicitly claims, as a native request.
pub fn native_frame(
    message: &Value,
    session_id: &str,
    extension: Option<&dyn AcpSurfaceExtension>,
) -> Option<NativeQuestionRequest> {
    let method = message.get("method").and_then(Value::as_str)?;
    let lower = method.to_ascii_lowercase();
    let standard = lower.contains("session/request_permission") || lower == "elicitation/create";
    let vendor = extension.is_some_and(|extension| extension.recognizes_native_method(method));
    if !(standard || vendor) {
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
    fn config_select_uses_advertised_id_and_refuses_invalid_catalogs() {
        let catalog = json!([
            {"id":"actual-model-id","category":"model","type":"select","currentValue":"a","options":[{"value":"a"},{"value":"b"}]},
            {"id":"thinking","category":"thought_level","type":"select","currentValue":"low","options":[{"value":"low"},{"value":"high"}]}
        ]);
        assert_eq!(acp_config_select(&catalog, "model"), Some(("actual-model-id".into(), "a".into(), vec!["a".into(), "b".into()])));
        assert_eq!(acp_config_select(&catalog, "thought_level").unwrap().2, vec!["low", "high"]);
        assert!(acp_config_select(&json!([{"id":"m","category":"model","type":"select","currentValue":"missing","options":[{"value":"a"}]}]), "model").is_none());
    }

    #[test]
    fn acp_combined_config_is_rejected_before_provider_dispatch() {
        let mut adapter = AcpSessionAdapter {
            executable: PathBuf::new(), args: Vec::new(), generic: true,
            kind: AdapterKind::Acp, transport: None, sessions: HashMap::new(),
            active: HashMap::new(), history: HashMap::new(), surface_ingest: Vec::new(), extension: None,
        };
        let error = adapter.set_input_config("session", Some("model"), Some("high")).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("unsupportedOperation"));
        assert!(error.is_pre_send());
    }

    #[test]
    fn active_prompt_rejects_steer_without_overwriting_its_identity() {
        let mut adapter = AcpSessionAdapter {
            executable: PathBuf::new(),
            args: Vec::new(),
            generic: false,
            kind: AdapterKind::CursorAcp,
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
            surface_ingest: Vec::new(),
            extension: None,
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
        let mut adapter = AcpSessionAdapter {
            executable: PathBuf::new(), args: Vec::new(), generic: false,
            kind: AdapterKind::CursorAcp, transport: None, sessions: HashMap::new(),
            active: HashMap::new(),
            history: HashMap::from([("s".into(), vec![outcome])]),
            surface_ingest: Vec::new(), extension: None,
        };
        assert_eq!(adapter.wait_turn("s", "t", Duration::ZERO).unwrap().status, TurnStatus::Interrupted);
        assert!(adapter.wait_turn("other", "t", Duration::ZERO).is_err());
        assert!(adapter.wait_turn("s", "other", Duration::ZERO).is_err());
    }

    struct FakeVendorMethods;

    impl AcpSurfaceExtension for FakeVendorMethods {
        fn recognizes_native_method(&self, method: &str) -> bool {
            method == "vendor/ask"
        }
    }

    #[test]
    fn standard_hitl_frames_are_surfaced_and_vendor_methods_need_an_extension() {
        let permission = json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission", "params": {"toolName": "bash"}});
        let frame = native_frame(&permission, "pharos-1", None).expect("permission frame");
        assert_eq!(frame.native_id, json!(9));
        assert_eq!(frame.method, "session/request_permission");
        let elicitation = json!({"jsonrpc": "2.0", "id": 10, "method": "elicitation/create", "params": {}});
        assert!(native_frame(&elicitation, "s", None).is_some());
        // A vendor interaction is only a native frame when its own extension
        // claims the method; the engine alone must not invent one.
        let vendor = json!({"jsonrpc": "2.0", "id": 11, "method": "vendor/ask", "params": {}});
        assert!(native_frame(&vendor, "s", None).is_none());
        assert!(native_frame(&vendor, "s", Some(&FakeVendorMethods)).is_some());
        let update = json!({"jsonrpc": "2.0", "method": "session/update", "params": {}});
        assert!(native_frame(&update, "s", None).is_none());
    }

    #[test]
    fn generic_engine_claims_no_vendor_surface_or_manifest() {
        let adapter = AcpSessionAdapter {
            executable: PathBuf::new(), args: Vec::new(), generic: true,
            kind: AdapterKind::Acp, transport: None, sessions: HashMap::new(),
            active: HashMap::new(), history: HashMap::new(),
            surface_ingest: Vec::new(), extension: None,
        };
        let manifest = adapter.manifest();
        assert_eq!(manifest.id, "pharos.acp");
        assert_eq!(manifest.kind, AdapterKind::Acp);
        assert!(manifest.capabilities.iter().all(|value| !value.starts_with("surface:")));
    }

    struct FakeSurface;

    impl AcpSurfaceExtension for FakeSurface {
        fn capabilities(&self) -> Vec<String> {
            vec!["surface:test".into()]
        }
    }

    #[test]
    fn vendor_extension_capabilities_are_added_to_the_manifest() {
        let adapter = AcpSessionAdapter {
            executable: PathBuf::new(), args: Vec::new(), generic: false,
            kind: AdapterKind::CursorAcp, transport: None, sessions: HashMap::new(),
            active: HashMap::new(), history: HashMap::new(),
            surface_ingest: Vec::new(),
            extension: Some(Box::new(FakeSurface)),
        };
        let manifest = adapter.manifest();
        assert_eq!(manifest.id, "pharos.cursor-acp");
        assert!(manifest.capabilities.contains(&"surface:test".to_string()));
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
    fn stop_reasons_never_map_cancel_to_completed() {
        assert_eq!(map_stop_reason("end_turn"), TurnStatus::Completed);
        assert_eq!(map_stop_reason("cancelled"), TurnStatus::Interrupted);
        assert_eq!(map_stop_reason("failed"), TurnStatus::Failed);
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
        let mut adapter = AcpSessionAdapter::connect_command(
            &executable,
            vec!["acp".into()],
            AcpIdentity::generic(AdapterKind::Acp),
            None,
        )
        .unwrap();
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
    fn acp_resume_session_calls_session_load_and_runs_prompt() {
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

        let mut adapter = AcpSessionAdapter::connect_command(
            &bin_path,
            vec!["acp".into()],
            AcpIdentity::generic(AdapterKind::Acp),
            None,
        )
        .unwrap();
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

#[cfg(all(test, unix))]
mod config_roundtrip_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn advertised_config_roundtrip_refreshes_options_and_expires_on_disconnect() {
        let root = std::env::temp_dir().join(format!("pharos-acp-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let executable = root.join("fake-acp.py");
        let log = root.join("calls.jsonl");
        std::fs::write(&executable, r##"#!/usr/bin/env python3
import json,sys
log=open(sys.argv[1], 'a', buffering=1)
def catalog(model, effort):
  values=['low','high'] if model=='a' else ['medium','max']
  return [{'id':'native-model','category':'model','type':'select','currentValue':model,'options':[{'value':'a'},{'value':'b'}]}, {'id':'native-thinking','category':'thought_level','type':'select','currentValue':effort,'options':[{'value':x} for x in values]}]
def out(v): print(json.dumps(v),flush=True)
model='a'; effort='low'
for line in sys.stdin:
  m=json.loads(line); method=m.get('method'); mid=m.get('id'); p=m.get('params',{})
  log.write(json.dumps(m)+'\n')
  if mid is None: continue
  if method=='initialize': result={'protocolVersion':1,'agentCapabilities':{},'agentInfo':{'name':'fake'},'authMethods':[]}
  elif method=='session/new': result={'sessionId':'s','configOptions':catalog(model,effort)}
  elif method=='session/set_config_option':
    if p['configId']=='native-model': model=p['value']; effort='medium'
    elif p['configId']=='native-thinking': effort=p['value']
    else: raise Exception('wrong config id')
    result={'configOptions':catalog(model,effort)}
  else: result={}
  out({'jsonrpc':'2.0','id':mid,'result':result})
  if method=='session/set_config_option' and p['configId']=='native-model':
    effort='max'
    out({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'config_option_update','configOptions':catalog(model,effort)}}})
"##).unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let mut adapter = AcpSessionAdapter::connect_generic(&executable, vec![log.display().to_string()]).unwrap();
        let request = || StartSessionRequest { workspace_path: root.display().to_string(), model: None, mode: None };
        let session = adapter.start_session(request()).unwrap().session_id;
        let initial = adapter.input_config(&session).unwrap().unwrap();
        assert_eq!(initial.model.current.as_deref(), Some("a"));
        assert_eq!(initial.reasoning_effort.options, ["low", "high"]);
        assert!(!initial.supports_combined_model_and_effort);
        assert!(adapter.set_input_config(&session, Some("b"), Some("max")).unwrap_err().is_pre_send());
        assert!(adapter.set_input_config(&session, Some("invalid"), None).unwrap_err().is_pre_send());
        adapter.set_input_config(&session, Some("b"), None).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let current = adapter.input_config(&session).unwrap().unwrap();
            if current.reasoning_effort.current.as_deref() == Some("max") {
                assert_eq!(current.model.current.as_deref(), Some("b"));
                assert_eq!(current.reasoning_effort.options, ["medium", "max"]);
                break;
            }
            assert!(Instant::now() < deadline, "configuration notification was not observed");
            std::thread::sleep(Duration::from_millis(10));
        }
        adapter.set_input_config(&session, None, Some("medium")).unwrap();
        assert_eq!(adapter.input_config(&session).unwrap().unwrap().reasoning_effort.current.as_deref(), Some("medium"));
        adapter.transport.as_mut().unwrap().close();
        assert!(adapter.input_config(&session).unwrap().is_none());
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().filter(|line| line.contains("session/set_config_option")).count(), 2);
        let mut rejected = AcpSessionAdapter::connect_generic(&executable, vec![log.display().to_string()]).unwrap();
        let invalid = rejected.start_session(StartSessionRequest { model: Some("not-advertised".into()), ..request() }).unwrap_err();
        assert!(!invalid.is_pre_send(), "session/new has already been accepted");
        rejected.close();
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(all(test, unix))]
mod resume_capability_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("acp-resume-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A tiny ACP agent whose advertised capabilities and behaviours are chosen
    /// by argv, so no test races on process environment.
    fn mock(root: &Path, mode: &str, flags: &[&str]) -> (PathBuf, PathBuf) {
        let log = root.join(format!("methods-{mode}-{}.log", flags.join("-")));
        let executable = root.join(format!("mock-{mode}-{}.py", flags.join("-")));
        let script = r#"#!/usr/bin/env python3
import json, os, sys
mode = sys.argv[1]
log_path = sys.argv[2]
flags = set(sys.argv[3:])
marker = log_path + ".second"
second = os.path.exists(marker)
log = open(log_path, "a", buffering=1)
load = mode in ("load-only", "both")
resume = mode in ("resume-only", "both")
if "reconnect" in flags:
    load, resume = not second, second
caps = {"loadSession": load, "sessionCapabilities": {"resume": {} if resume else None}}
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    mid = message.get("id")
    if not method:
        continue
    log.write(method + "\n")
    if mid is None:
        continue
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": caps, "agentInfo": {"name": "mock"}, "authMethods": []}}), flush=True)
        continue
    if method == "session/load" and "reconnect" in flags and not second:
        open(marker, "w").close()
        sys.exit(0)
    if method == "session/load" and "fail-load" in flags:
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "method not found"}}), flush=True)
        continue
    if method in ("session/load", "session/resume"):
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": message["params"]["sessionId"]}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {}}), flush=True)
"#;
        std::fs::write(&executable, script).unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        (executable, log)
    }

    fn resume(
        identity: AcpIdentity,
        mode: &str,
        flags: &[&str],
    ) -> (Result<StartedSession, AdapterError>, Vec<String>) {
        let root = TempRoot::new();
        let dir = root.0.clone();
        let (executable, log) = mock(&dir, mode, flags);
        let args: Vec<String> = std::iter::once(mode.to_owned())
            .chain(std::iter::once(log.display().to_string()))
            .chain(flags.iter().map(|flag| (*flag).to_owned()))
            .collect();
        let mut adapter =
            AcpSessionAdapter::connect_command(&executable, args, identity, None).unwrap();
        let result = adapter.resume_session(
            StartSessionRequest {
                workspace_path: dir.display().to_string(),
                model: None,
                mode: None,
            },
            "native-1",
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let methods = loop {
            let methods: Vec<String> = std::fs::read_to_string(&log).unwrap_or_default()
                .lines().map(str::to_owned).collect();
            // A pre-send rejection can return before the child reads the
            // initialized notification; wait for its observed wire artifact.
            if methods.iter().filter(|m| *m == "initialize").count()
                == methods.iter().filter(|m| *m == "initialized").count()
                && methods.iter().any(|m| m == "initialized") { break methods; }
            assert!(Instant::now() < deadline, "mock did not observe initialized: {methods:?}");
            thread::sleep(Duration::from_millis(5));
        };
        (result, methods)
    }

    fn generic() -> AcpIdentity {
        AcpIdentity::generic(AdapterKind::Acp)
    }

    #[test]
    fn load_only_uses_session_load_and_never_probes_resume() {
        let (result, methods) = resume(generic(), "load-only", &[]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(methods, ["initialize", "initialized", "session/load"]);
    }

    #[test]
    fn resume_only_goes_straight_to_session_resume() {
        let (result, methods) = resume(generic(), "resume-only", &[]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(methods, ["initialize", "initialized", "session/resume"]);
    }

    #[test]
    fn neither_capability_fails_pre_send_without_sending_a_resume() {
        let (result, methods) = resume(generic(), "neither", &[]);
        let error = result.expect_err("an agent without load/resume must not be resumed");
        assert_eq!(error.code.as_deref(), Some("unsupportedOperation"));
        assert!(error.is_pre_send());
        assert_eq!(methods, ["initialize", "initialized"]);
    }

    #[test]
    fn both_capabilities_prefer_load_and_do_not_probe_resume() {
        let (result, methods) = resume(generic(), "both", &[]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(methods, ["initialize", "initialized", "session/load"]);
    }

    #[test]
    fn failed_advertised_load_never_probes_unadvertised_resume() {
        let (result, methods) = resume(generic(), "load-only", &["fail-load"]);
        assert!(result.is_err());
        assert_eq!(methods, ["initialize", "initialized", "session/load"]);
    }

    #[test]
    fn cursor_keeps_its_narrow_load_to_resume_fallback() {
        let (result, methods) = resume(
            AcpIdentity::provider(AdapterKind::CursorAcp),
            "neither",
            &["fail-load"],
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(methods, ["initialize", "initialized", "session/load", "session/resume"]);
    }

    #[test]
    fn reconnect_rehandshakes_and_reselects_the_advertised_method() {
        let (result, methods) = resume(generic(), "reconnect", &["reconnect"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            methods,
            ["initialize", "initialized", "session/load", "initialize", "initialized", "session/resume"]
        );
    }

    #[test]
    fn generic_transport_error_is_protocol_neutral() {
        let error = AcpSessionAdapter::connect_command(
            Path::new("/nonexistent/pharos-acp-agent"),
            Vec::new(),
            generic(),
            None,
        )
        .err().expect("missing command must fail");
        assert!(
            !error.message.to_ascii_lowercase().contains("cursor"),
            "{}",
            error.message
        );
    }

    #[test]
    fn initialize_keeps_agent_metadata_and_capabilities() {
        let root = TempRoot::new();
        let dir = root.0.clone();
        let (executable, log) = mock(&dir, "both", &[]);
        let adapter = AcpSessionAdapter::connect_command(
            &executable,
            vec!["both".to_owned(), log.display().to_string()],
            generic(),
            None,
        )
        .unwrap();
        let transport = adapter.transport.as_ref().unwrap();
        assert_eq!(transport.initialize["agentInfo"]["name"], "mock");
        assert!(transport.initialize["authMethods"].is_array());
        assert!(transport.supports_load);
        assert!(transport.supports_resume);
    }

    #[test]
    fn resume_advertisement_is_independent_of_load() {
        assert!(!resume_advertised(
            &json!({"agentCapabilities": {"loadSession": true}})
        ));
        assert!(resume_advertised(
            &json!({"agentCapabilities": {"sessionCapabilities": {"resume": {}}}})
        ));
        assert!(!resume_advertised(
            &json!({"agentCapabilities": {"sessionCapabilities": {"resume": null}}})
        ));
        assert!(!resume_advertised(
            &json!({"agentCapabilities": {"sessionCapabilities": {"resume": false}}})
        ));
    }
}
