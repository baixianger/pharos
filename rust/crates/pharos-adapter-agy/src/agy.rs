use crate::delivery::{
    DeliveryDispatchResult, DeliveryJob, DeliveryWorker, format_delivery_prompt,
};
use crate::error::AdapterError;
use crate::resolve::resolve_agy_executable;
use crate::session::{
    InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn,
    TurnOutcome, TurnStatus,
};
use crate::surface_ingest::AgySurfaceMapper;
use crate::transport::{AcpSpawnOptions, AcpTransport};
use pharos_api::{AdapterManifest, NativeQuestionRequest, SurfaceAdapterKind, SurfaceIngestItem};
use pharos_protocol::AdapterKind;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Bound on frames buffered while one poller runs between drains (the transport
/// queue itself is already capped).
const MAX_BUFFERED_FRAMES: usize = 4_096;

#[derive(Clone)]
struct ActiveTurn {
    request_id: u64,
    turn_id: String,
}

/// Agy ACP (`agy acp --stdio`) session + delivery adapter (S5c).
pub struct AgySessionAdapter {
    transport: AcpTransport,
    spawn_options: AcpSpawnOptions,
    /// Pharos session id → vendor ACP sessionId
    sessions: HashMap<String, String>,
    /// session id → active turn
    active_turns: HashMap<String, ActiveTurn>,
    /// Completed turn outcomes retained for `read_turns`.
    turn_history: HashMap<String, Vec<TurnOutcome>>,
    /// Right-panel mappers, one per session id.
    surface_mappers: HashMap<String, AgySurfaceMapper>,
    /// Right-panel ingest items waiting for the session layer to drain them.
    surface_ingest: Vec<SurfaceIngestItem>,
    /// HITL server requests waiting for `take_native_questions`.
    pending_native_frames: Vec<Value>,
    /// Non-HITL notification frames waiting for surface normalization.
    pending_surface_frames: Vec<Value>,
}

impl AgySessionAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_agy_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable, None, false)
    }

    pub fn connect_executable(
        executable: &Path,
        isolated_gemini_dir: Option<&Path>,
        dangerously_skip_permissions: bool,
    ) -> Result<Self, AdapterError> {
        let spawn_options = AcpSpawnOptions {
            executable: executable.to_path_buf(),
            workspace_hint: None,
            isolated_gemini_dir: isolated_gemini_dir.map(Path::to_path_buf),
            app_data_dir_name: "antigravity-cli".into(),
            dangerously_skip_permissions,
        };
        let transport = AcpTransport::spawn(spawn_options.clone())?;
        Ok(Self {
            transport,
            spawn_options,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            turn_history: HashMap::new(),
            surface_mappers: HashMap::new(),
            surface_ingest: Vec::new(),
            pending_native_frames: Vec::new(),
            pending_surface_frames: Vec::new(),
        })
    }

    /// Isolated gemini-dir under msg-test (auth seeded; never logs secrets).
    pub fn connect_isolated(gemini_dir: &Path) -> Result<Self, AdapterError> {
        let executable = resolve_agy_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable, Some(gemini_dir), false)
    }

    fn vendor_session(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    fn push_history(&mut self, session_id: &str, outcome: TurnOutcome) {
        self.turn_history
            .entry(session_id.to_owned())
            .or_default()
            .push(outcome);
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        self.transport.take_notifications()
    }

    /// Split transport notifications into HITL server requests and surface
    /// frames without dropping either family: both pollers share one queue.
    fn absorb_notifications(&mut self) {
        for message in self.transport.take_notifications() {
            let queue = if is_native_request(&message) {
                &mut self.pending_native_frames
            } else {
                &mut self.pending_surface_frames
            };
            if queue.len() >= MAX_BUFFERED_FRAMES {
                queue.remove(0);
            }
            queue.push(message);
        }
    }

    /// Normalize buffered `session/update` frames into surface ingest items.
    fn map_surface_frames(&mut self) {
        let frames = std::mem::take(&mut self.pending_surface_frames);
        for message in frames {
            let session_id = message
                .pointer("/params/sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| self.sessions.keys().next().cloned());
            let Some(session_id) = session_id else {
                continue;
            };
            let Some(update) = message.pointer("/params/update").cloned() else {
                continue;
            };
            let mapper = self
                .surface_mappers
                .entry(session_id.clone())
                .or_insert_with(|| AgySurfaceMapper::new(&session_id));
            let mut items = mapper.ingest_update(&update);
            self.surface_ingest.append(&mut items);
        }
    }

    fn finish_session_registration(
        &mut self,
        vendor_session_id: String,
        cwd: &str,
        model: Option<&str>,
        result: &Value,
    ) -> Result<StartedSession, AdapterError> {
        // Hot-swap model via ACP config option. Shape is configId/value
        // (agy 1.5.5); the older `config: {model}` object is rejected.
        if let Some(model) = model.filter(|m| !m.is_empty() && *m != "default") {
            self.transport.request(
                "session/set_config_option",
                json!({
                    "sessionId": vendor_session_id,
                    "configId": "model",
                    "value": model,
                }),
            )?;
        }

        let session_id = vendor_session_id.clone();
        self.sessions
            .insert(session_id.clone(), vendor_session_id.clone());
        self.turn_history.entry(session_id.clone()).or_default();
        // Right-panel surface: model/mode (when the result carries them) + cwd.
        let mut mapper = AgySurfaceMapper::new(&session_id);
        let mut items = mapper.ingest_session_new(result, Some(cwd));
        // Host-owned panel chrome from the retained ACP `initialize` capabilities
        // (the transport keeps the result for exactly this additive consumer).
        if let Some(initialize) = self.transport.initialize_result().cloned() {
            let mut chrome = mapper.ingest_initialize_response(&initialize);
            items.append(&mut chrome);
        }
        self.surface_ingest.append(&mut items);
        self.surface_mappers.insert(session_id.clone(), mapper);
        Ok(StartedSession {
            session_id,
            vendor_thread_id: vendor_session_id,
        })
    }

    pub fn wait_until_idle(
        &mut self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<(), AdapterError> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.active_turns.contains_key(session_id) {
                self.absorb_notifications();
                return Ok(());
            }
            if let Some(active) = self.active_turns.get(session_id).cloned() {
                // Non-blocking peek: try a very short wait.
                match self
                    .transport
                    .wait_prompt(active.request_id, Duration::from_millis(50))
                {
                    Ok(terminal) => {
                        let status = TurnStatus::from_stop_reason(&terminal.stop_reason);
                        let outcome = TurnOutcome {
                            turn_id: active.turn_id.clone(),
                            status,
                            raw_status: terminal.stop_reason,
                            assistant_text: terminal.assistant_text,
                            vendor_error: terminal.error,
                            parts: terminal.parts,
                        };
                        self.active_turns.remove(session_id);
                        self.push_history(session_id, outcome);
                        return Ok(());
                    }
                    Err(error) if error.message.contains("timed out") => {
                        // still in flight
                    }
                    Err(error) => return Err(error),
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(AdapterError::new(
            "timed out waiting for Agy session idle before next prompt",
        ))
    }
}

impl AgySessionAdapter {
    fn send_prompt_checked(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
        native_command: bool,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        match mode {
            PromptMode::Queue => {
                self.wait_until_idle(session_id, Duration::from_secs(45))?;
            }
            PromptMode::Steer => {
                if self.active_turns.contains_key(session_id) {
                    return Err(AdapterError::new("AGY ACP in-turn steer is not verified")
                        .with_code("unsupportedOperation")
                        .with_pre_send(true));
                }
            }
        }
        let (request_id, turn_id) = self.transport.start_prompt_checked(&vendor, prompt, native_command)?;
        self.active_turns.insert(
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

impl SessionAdapter for AgySessionAdapter {
    fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        self.transport.native_commands(self.sessions.get(session_id)?)
    }

    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        self.transport.is_disconnected()
    }
    fn kind(&self) -> AdapterKind {
        AdapterKind::Agy
    }

    fn manifest(&self) -> AdapterManifest {
        let mut capabilities = vec![
            "delivery.poll".into(),
            "session.list".into(),
            "message.send".into(),
            "session.observe".into(),
            "turn.interrupt".into(),
        ];
        // Visible right-panel sections only (`surface:<section>`); the helper is
        // fed by the frozen agy matrix row, so the unverified `todos` section is
        // never advertised.
        capabilities.extend(pharos_api::surface_manifest_capabilities(
            SurfaceAdapterKind::Agy,
        ));
        AdapterManifest {
            id: "pharos.agy".to_string(),
            kind: AdapterKind::Agy,
            capabilities,
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        let cwd = request.workspace_path.clone();
        std::fs::create_dir_all(&cwd)
            .map_err(|error| AdapterError::new(format!("create workspace: {error}")))?;

        let params = json!({
            "cwd": cwd.clone(),
            "mcpServers": [],
        });

        let result = self.transport.request("session/new", params)?;
        let vendor_session_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("session/new missing sessionId"))?
            .to_owned();

        self.finish_session_registration(vendor_session_id, &cwd, request.model.as_deref(), &result)
    }

    fn supports_resume(&self) -> bool {
        self.transport.supports_restore()
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        let vendor_id = vendor_session_id.trim().to_owned();
        if vendor_id.is_empty() {
            return Err(AdapterError::new(
                "agy resume_session received empty vendor_session_id",
            ));
        }
        let cwd = request.workspace_path.clone();
        std::fs::create_dir_all(&cwd)
            .map_err(|error| AdapterError::new(format!("create workspace: {error}")))?;

        let params = json!({
            "sessionId": vendor_id,
            "cwd": cwd.clone(),
            "mcpServers": [],
        });
        let mut load_res = self.transport.restore_session(params.clone());
        if let Err(ref err) = load_res {
            let lower = err.message.to_ascii_lowercase();
            if lower.contains("broken pipe")
                || lower.contains("eof")
                || lower.contains("reader exited")
                || lower.contains("closed")
                || lower.contains("not running")
            {
                self.transport = AcpTransport::spawn(self.spawn_options.clone())?;
                load_res = self.transport.restore_session(params.clone());
            }
        }
        let result = load_res?;

        let resolved_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or(vendor_id);

        self.active_turns.remove(vendor_session_id);
        self.active_turns.remove(&resolved_id);

        self.finish_session_registration(resolved_id, &cwd, request.model.as_deref(), &result)
    }

    fn send_prompt(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.send_prompt_checked(session_id, prompt, mode, false)
    }

    fn send_native_command(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.send_prompt_checked(session_id, prompt, mode, true)
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active_turns.get(session_id).map(|turn| turn.turn_id.clone())
    }

    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        true
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let Some(active) = self.active_turns.get(session_id).cloned() else {
            return Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            });
        };
        self.transport.cancel_session(&vendor)?;
        let outcome = self.wait_turn(session_id, &active.turn_id, Duration::from_secs(60))?;
        // Hard rule: the interrupt path must never surface Completed.
        // If cancel races a natural `end_turn`, remap to Failed (vendor already
        // finished; interrupt did not "succeed as completed").
        let turn_status = match outcome.status {
            TurnStatus::Completed => {
                return Err(AdapterError::new(format!(
                    "interrupt reported completed (protocol violation); raw={}",
                    outcome.raw_status
                )));
            }
            other => other,
        };
        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: Some(active.turn_id),
            turn_status: Some(turn_status),
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        // Already finished and recorded?
        if let Some(history) = self.turn_history.get(session_id)
            && let Some(found) = history.iter().find(|t| t.turn_id == turn_id).cloned()
            && found.status.is_terminal()
        {
            return Ok(found);
        }

        let active =
            self.active_turns.get(session_id).cloned().ok_or_else(|| {
                AdapterError::new(format!("no active turn for session {session_id}"))
            })?;
        if active.turn_id != turn_id {
            return Err(AdapterError::new(format!(
                "turn mismatch: waiting for {turn_id}, active is {}",
                active.turn_id
            )));
        }

        let terminal = self.transport.wait_prompt(active.request_id, timeout)?;
        let status = TurnStatus::from_stop_reason(&terminal.stop_reason);
        let outcome = TurnOutcome {
            turn_id: turn_id.to_owned(),
            status,
            raw_status: terminal.stop_reason,
            assistant_text: terminal.assistant_text,
            vendor_error: terminal.error,
            parts: terminal.parts,
        };
        self.active_turns.remove(session_id);
        self.push_history(session_id, outcome.clone());
        self.absorb_notifications();
        self.map_surface_frames();
        if let Some(mapper) = self.surface_mappers.get_mut(session_id) {
            let mut items =
                mapper.ingest_turn_outcome(&outcome.raw_status, outcome.vendor_error.as_deref());
            self.surface_ingest.append(&mut items);
        }
        Ok(outcome)
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let _ = self.vendor_session(session_id)?;
        Ok(self
            .turn_history
            .get(session_id)
            .cloned()
            .unwrap_or_default())
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        let active = self.active_turns.get(session_id)?;
        let (assistant_text, parts) = self.transport.peek_prompt(active.request_id)?;
        if parts.is_empty() { return None; }
        Some(TurnOutcome { turn_id: active.turn_id.clone(), status: TurnStatus::InProgress,
            raw_status: "inProgress".into(), assistant_text, vendor_error: None, parts })
    }

    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        self.absorb_notifications();
        self.map_surface_frames();
        std::mem::take(&mut self.surface_ingest)
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        self.absorb_notifications();
        let session_id = self.sessions.keys().next().cloned().unwrap_or_default();
        let frames = std::mem::take(&mut self.pending_native_frames);
        frames
            .iter()
            .filter_map(|message| native_frame_from_message(message, &session_id))
            .collect()
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        // The mapper embeds the JSON-RPC id for codex-style replies; ACP wants
        // the provider's original id passed explicitly.
        let result = match reply.get("result") {
            Some(result) => result.clone(),
            None => reply,
        };
        self.transport.respond(request.native_id.clone(), result)
    }

    fn close(&mut self) {
        self.transport.close();
        self.sessions.clear();
        self.active_turns.clear();
        self.turn_history.clear();
        self.surface_mappers.clear();
        self.surface_ingest.clear();
        self.pending_native_frames.clear();
        self.pending_surface_frames.clear();
    }
}

/// True for a JSON-RPC server→client request (the HITL family).
fn is_native_request(message: &Value) -> bool {
    message.get("method").is_some()
        && message.get("id").is_some()
        && message.get("result").is_none()
        && message.get("error").is_none()
}

/// Build a normalized frame from one server→client ACP request.
///
/// Only `session/request_permission` is evidenced in this workspace. The
/// Antigravity question/elicitation path is **gated off** until a real frame is
/// captured — no card and no outbound reply is invented for it.
pub fn native_frame_from_message(
    message: &Value,
    session_id: &str,
) -> Option<NativeQuestionRequest> {
    let method = message.get("method").and_then(Value::as_str)?;
    let id = message.get("id").cloned()?;
    if method != "session/request_permission" {
        return None;
    }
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

impl DeliveryWorker for AgySessionAdapter {
    fn dispatch(&mut self, job: DeliveryJob) -> Result<DeliveryDispatchResult, AdapterError> {
        if !self.sessions.contains_key(&job.session_id) {
            return Ok(DeliveryDispatchResult::failed(
                job.delivery_id,
                format!("unknown Agy session {}", job.session_id),
            ));
        }
        let prompt = format_delivery_prompt(&job.payload, &job.session_id);
        let started = match self.send_prompt(&job.session_id, &prompt, PromptMode::Queue) {
            Ok(started) => started,
            Err(error) => {
                return Ok(DeliveryDispatchResult::failed(
                    job.delivery_id,
                    format!("Agy session/prompt failed before dispatch: {error}"),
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
                        format!("Agy wait_turn failed: {error}"),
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
                        format!("Agy turn completed without assistant text; {detail}"),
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
                format!("Agy turn interrupted; {detail}"),
            )),
            TurnStatus::Failed => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("Agy turn failed; {detail}"),
            )),
            other => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("Agy turn ended in non-success status {other:?}; {detail}"),
            )),
        }
    }
}

impl Drop for AgySessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

/// Convenience re-export path helper.
pub fn msg_test_root() -> PathBuf {
    crate::resolve::msg_test_root()
}

#[cfg(test)]
mod tests {
    use super::native_frame_from_message;
    use crate::session::TurnStatus;

    #[test]
    fn stop_reason_cancelled_is_interrupted_not_completed() {
        let status = TurnStatus::from_stop_reason("cancelled");
        assert_eq!(status, TurnStatus::Interrupted);
        assert_ne!(status, TurnStatus::Completed);
    }

    #[test]
    fn stop_reason_end_turn_is_completed() {
        assert_eq!(
            TurnStatus::from_stop_reason("end_turn"),
            TurnStatus::Completed
        );
    }

    #[test]
    fn permission_request_becomes_a_native_frame() {
        use serde_json::json;
        let message = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "session/request_permission",
            "params": {"sessionId": "vendor-1", "toolName": "shell"}
        });
        let frame = native_frame_from_message(&message, "pharos-1").expect("frame");
        assert_eq!(frame.native_id, json!(4));
        assert_eq!(frame.method, "session/request_permission");
        assert_eq!(frame.session_id, "vendor-1");
        assert_eq!(frame.payload["toolName"], "shell");
    }

    #[test]
    fn elicitation_is_gated_until_a_real_frame_is_captured() {
        use serde_json::json;
        let elicitation = json!({
            "jsonrpc": "2.0", "id": 9, "method": "session/elicitation",
            "params": {"message": "Where?", "requestedSchema": {"properties": {}}}
        });
        // Unverified: never surfaced as a card or answered in production.
        assert!(native_frame_from_message(&elicitation, "s").is_none());
        let other = json!({"jsonrpc": "2.0", "id": 10, "method": "session/update", "params": {}});
        assert!(native_frame_from_message(&other, "s").is_none());
    }

    #[test]
    fn resume_session_calls_session_load_and_serves_prompts() {
        use super::{
            AgySessionAdapter, PromptMode, SessionAdapter, StartSessionRequest, TurnStatus,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("agy-resume-test-{stamp}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log_path = root.join("rpc-methods.log");
        let bin_path = root.join("mock-agy");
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
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"protocolVersion":1,"agentCapabilities": {{"loadSession": True}}}}}}
    elif method == "session/load":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"sessionId": params.get("sessionId")}}}}
    elif method == "session/prompt":
        sid = params.get("sessionId")
        prompt_text = params.get("prompt", [{{}}])[0].get("text", "")
        for update in [
            {{"sessionUpdate":"agent_thought_chunk","content":{{"type":"text","text":"thinking"}}}},
            {{"sessionUpdate":"tool_call","toolCallId":"call-1","kind":"read","status":"in_progress","rawInput":{{"path":"README.md"}}}},
            {{"sessionUpdate":"tool_call_update","toolCallId":"call-1","status":"completed","content":[{{"type":"content","content":{{"type":"text","text":"file contents"}}}}]}},
            {{"sessionUpdate":"usage_update","used":123,"size":1000}},
        ]:
            sys.stdout.write(json.dumps({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":sid,"update":update}}}}) + "\n")
        chunk = {{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{
                "sessionId": sid,
                "update": {{
                    "sessionUpdate": "agent_message_chunk",
                    "content": {{"type": "text", "text": f"loaded:{{sid}}:{{prompt_text}}"}}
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

        let mut adapter = AgySessionAdapter::connect_executable(&bin_path, None, false).unwrap();
        assert!(adapter.supports_resume());
        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: work.display().to_string(),
                    model: None,
                    mode: None,
                },
                "conv-agy-native-42",
            )
            .unwrap();
        assert_eq!(resumed.session_id, "conv-agy-native-42");
        assert_eq!(resumed.vendor_thread_id, "conv-agy-native-42");

        let denied = adapter.send_native_command(&resumed.session_id, "/missing secret-test-prompt", PromptMode::Queue);
        assert!(denied.is_err());

        let turn = adapter
            .send_prompt(&resumed.session_id, "continue work", PromptMode::Queue)
            .unwrap();
        let outcome = adapter
            .wait_turn(&resumed.session_id, &turn.turn_id, Duration::from_secs(10))
            .unwrap();
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(
            outcome.assistant_text,
            "loaded:conv-agy-native-42:continue work"
        );
        assert!(outcome.parts.iter().any(|part| matches!(part, pharos_api::TurnPart::Reasoning { text, .. } if text == "thinking")));
        assert!(outcome.parts.iter().any(|part| matches!(part, pharos_api::TurnPart::ToolCall { call_id, status: pharos_api::ToolCallStatus::Completed, output: Some(output), .. } if call_id == "call-1" && output == "file contents")));
        assert!(outcome.parts.iter().any(|part| matches!(part, pharos_api::TurnPart::Usage { used_tokens: Some(123), context_window: Some(1000), .. })));

        // A new ACP process reuses numeric JSON-RPC ids. It must never reuse
        // a public turn id and return the old cached outcome for a new prompt.
        adapter.transport.close();
        adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: work.display().to_string(),
                    model: None,
                    mode: None,
                },
                "conv-agy-native-42",
            )
            .unwrap();
        let next = adapter
            .send_prompt(&resumed.session_id, "new work", PromptMode::Queue)
            .unwrap();
        assert_ne!(next.turn_id, turn.turn_id);
        let next_outcome = adapter
            .wait_turn(&resumed.session_id, &next.turn_id, Duration::from_secs(10))
            .unwrap();
        assert_eq!(
            next_outcome.assistant_text,
            "loaded:conv-agy-native-42:new work"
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
            "must not call session/new on resume: {log}"
        );
        assert!(log.contains("\"conv-agy-native-42\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn active_turn_rejects_steer_with_unsupported_pre_send() {
        use super::{
            AgySessionAdapter, PromptMode, SessionAdapter, StartSessionRequest, TurnStatus,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("agy-steer-test-{stamp}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let bin_path = root.join("mock-agy-slow");
        let script = r#"#!/usr/bin/env python3
import json, sys, time
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    msg_id = msg.get("id")
    if msg_id is None:
        continue
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": msg_id, "result": {"protocolVersion":1}}
    elif method == "session/new":
        resp = {"jsonrpc": "2.0", "id": msg_id, "result": {"sessionId": "agy-steer-1"}}
    elif method == "session/prompt":
        time.sleep(0.5)
        resp = {"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}}
    else:
        resp = {"jsonrpc": "2.0", "id": msg_id, "result": {}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        std::fs::write(&bin_path, script).unwrap();
        let mut perms = std::fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin_path, perms).unwrap();

        let mut adapter = AgySessionAdapter::connect_executable(&bin_path, None, false).unwrap();
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: work.display().to_string(),
                model: None,
                mode: None,
            })
            .unwrap();
        let turn = adapter
            .send_prompt(&started.session_id, "first", PromptMode::Queue)
            .unwrap();
        assert!(adapter.supports_correlated_interrupt(&started.session_id));
        assert_eq!(adapter.active_turn_id(&started.session_id).as_deref(), Some(turn.turn_id.as_str()));
        assert_eq!(adapter.active_turn_id("other"), None);
        let steer_err = adapter
            .send_prompt(&started.session_id, "steer", PromptMode::Steer)
            .expect_err("AGY active-turn steer must be rejected");
        assert_eq!(steer_err.code, Some("unsupportedOperation"));
        assert!(steer_err.pre_send);
        let outcome = adapter
            .wait_turn(&started.session_id, &turn.turn_id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(outcome.status, TurnStatus::Completed);
        adapter.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn start_session_uses_config_id_model_and_resume_falls_back_to_session_resume() {
        use super::{AgySessionAdapter, SessionAdapter, StartSessionRequest};
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("agy-config-fallback-test-{stamp}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log_path = root.join("rpc.jsonl");
        let bin_path = root.join("mock-agy-cfg");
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
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"protocolVersion":1,"agentCapabilities":{{"loadSession":True,"sessionCapabilities":{{"resume":{{}}}}}}}}}}
    elif method == "session/new":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"sessionId": "agy-cfg-1"}}}}
    elif method == "session/set_config_option":
        assert params.get("configId") == "model", f"expected configId=model, got {{params}}"
        assert params.get("value") == "gemini-3.8-flash-low"
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{}}}}
    elif method == "session/load":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "error": {{"code": -32601, "message": "unsupported"}}}}
    elif method == "session/resume":
        resp = {{"jsonrpc": "2.0", "id": msg_id, "result": {{"sessionId": params.get("sessionId")}}}}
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

        let mut adapter = AgySessionAdapter::connect_executable(&bin_path, None, false).unwrap();
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: work.display().to_string(),
                model: Some("gemini-3.8-flash-low".into()),
                mode: None,
            })
            .unwrap();
        assert_eq!(started.session_id, "agy-cfg-1");
        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: work.display().to_string(),
                    model: Some("gemini-3.8-flash-low".into()),
                    mode: None,
                },
                "agy-cfg-1",
            )
            .unwrap();
        assert_eq!(resumed.session_id, "agy-cfg-1");
        adapter.close();
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("\"session/set_config_option\""));
        assert!(log.contains("\"configId\": \"model\""));
        assert!(log.contains("\"session/resume\""));
        let _ = std::fs::remove_dir_all(&root);
    }
}
