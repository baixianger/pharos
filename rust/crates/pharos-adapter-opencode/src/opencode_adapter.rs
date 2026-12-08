//! Thin OpenCode session driver over `opencode run --format json`.
//!
//! Spawns per-turn headless `opencode run --format json` commands inside the
//! requested workspace, captures emitted `sessionID` values for follow-up
//! `--session <id>` continuity and cold-wake resumes, streams partial `text`
//! chunks through `peek_turn`, and supports turn interruption via child
//! process termination.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::AdapterManifest;
use pharos_protocol::AdapterKind;
use serde_json::Value;

fn local_id(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4())
}

#[derive(Default)]
struct TurnShared {
    assistant_text: String,
    native_session_id: Option<String>,
    error_message: Option<String>,
    interrupted: bool,
    done: bool,
    exit_ok: Option<bool>,
    terminated_by_signal: bool,
}

struct ActiveTurn {
    turn_id: String,
    child: Arc<Mutex<Option<Child>>>,
    shared: Arc<Mutex<TurnShared>>,
    cv: Arc<Condvar>,
    cancelled: Arc<AtomicBool>,
}

struct OpenCodeSession {
    workspace_path: PathBuf,
    model: Option<String>,
    native_session_id: Option<String>,
    active_turn: Option<ActiveTurn>,
}

/// Thin OpenCode CLI session driver.
pub struct OpenCodeCliAdapter {
    executable: PathBuf,
    sessions: HashMap<String, OpenCodeSession>,
    history: HashMap<String, Vec<TurnOutcome>>,
}

impl OpenCodeCliAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_opencode_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable)
    }

    pub fn connect_executable(executable: &Path) -> Result<Self, AdapterError> {
        if !executable.is_file() {
            return Err(AdapterError::new(format!(
                "opencode binary does not exist: {}; the `opencode` binary is not installed",
                executable.display()
            )));
        }
        Ok(Self {
            executable: executable.to_path_buf(),
            sessions: HashMap::new(),
            history: HashMap::new(),
        })
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    fn start_session_internal(
        &mut self,
        request: StartSessionRequest,
        resume_session_id: Option<&str>,
    ) -> Result<StartedSession, AdapterError> {
        let requested_dir = request.workspace_path.trim();
        let workspace_path = if requested_dir.is_empty() {
            std::env::current_dir().map_err(|e| AdapterError::new(e.to_string()))?
        } else {
            let dir = PathBuf::from(requested_dir);
            if !dir.is_dir() {
                return Err(AdapterError::new(format!(
                    "opencode session directory does not exist: {}",
                    dir.display()
                )));
            }
            dir
        };

        let resume_opt = resume_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let session_id = local_id("opencode");
        let vendor_thread_id = resume_opt.clone().unwrap_or_else(|| session_id.clone());
        self.sessions.insert(
            session_id.clone(),
            OpenCodeSession {
                workspace_path,
                model: request
                    .model
                    .map(|m| m.trim().to_owned())
                    .filter(|m| !m.is_empty()),
                native_session_id: resume_opt,
                active_turn: None,
            },
        );
        self.history.entry(session_id.clone()).or_default();
        Ok(StartedSession {
            session_id,
            vendor_thread_id,
        })
    }

    fn sync_native_id(&mut self, session_id: &str) {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return;
        };
        if let Some(turn) = &session.active_turn
            && let Ok(shared) = turn.shared.lock()
            && let Some(id) = shared.native_session_id.as_ref()
        {
            session.native_session_id = Some(id.clone());
        }
    }
}

impl SessionAdapter for OpenCodeCliAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::OpenCode
    }

    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.opencode".into(),
            kind: AdapterKind::OpenCode,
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
        let session = self.sessions.get(session_id)?;
        if let Some(turn) = &session.active_turn
            && let Ok(shared) = turn.shared.lock()
            && let Some(id) = shared.native_session_id.as_ref()
        {
            return Some(id.clone());
        }
        session.native_session_id.clone()
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        _mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let session = self
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))?;
        if session.active_turn.is_some() {
            return Err(AdapterError::new(format!(
                "opencode session {session_id} already has an active turn"
            )));
        }

        let mut command = Command::new(&self.executable);
        command.arg("run").arg("--format").arg("json");
        if let Some(ref native_id) = session.native_session_id {
            command.arg("--session").arg(native_id);
        }
        if let Some(ref model) = session.model {
            command.arg("--model").arg(model);
        }
        command.arg(prompt);
        command.current_dir(&session.workspace_path);

        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child =
            pharos_agent_session::process::spawn_retrying_busy(&mut command).map_err(|error| {
                AdapterError::new(format!(
                    "start opencode CLI ({}) failed: {error}",
                    self.executable.display()
                ))
            })?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("opencode stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AdapterError::new("opencode stderr unavailable"))?;

        let child_arc = Arc::new(Mutex::new(Some(child)));
        let shared = Arc::new(Mutex::new(TurnShared::default()));
        let cv = Arc::new(Condvar::new());
        let cancelled = Arc::new(AtomicBool::new(false));
        let turn_id = local_id("opencode-turn");

        let reader_child = Arc::clone(&child_arc);
        let reader_shared = Arc::clone(&shared);
        let reader_cv = Arc::clone(&cv);
        let reader_cancelled = Arc::clone(&cancelled);

        thread::Builder::new()
            .name("opencode-reader".into())
            .spawn(move || {
                read_opencode_turn(
                    stdout,
                    stderr,
                    reader_child,
                    reader_shared,
                    reader_cv,
                    reader_cancelled,
                );
            })
            .map_err(|error| AdapterError::new(format!("spawn opencode reader: {error}")))?;

        session.active_turn = Some(ActiveTurn {
            turn_id: turn_id.clone(),
            child: child_arc,
            shared,
            cv,
            cancelled,
        });

        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let session = self
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))?;
        let Some(turn) = session.active_turn.as_ref() else {
            return Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            });
        };
        turn.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut state) = turn.shared.lock() {
            state.interrupted = true;
        }
        if let Ok(mut guard) = turn.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
        turn.cv.notify_all();
        Ok(InterruptOutcome {
            session_id: session_id.to_owned(),
            turn_id: Some(turn.turn_id.clone()),
            turn_status: Some(TurnStatus::Interrupted),
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let (shared, cv) = {
            let session = self
                .sessions
                .get(session_id)
                .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))?;
            let Some(turn) = session.active_turn.as_ref() else {
                return Err(AdapterError::new(format!(
                    "no active turn {turn_id} for session {session_id}"
                )));
            };
            if turn.turn_id != turn_id {
                return Err(AdapterError::new(format!(
                    "no active turn {turn_id} for session {session_id}"
                )));
            }
            (Arc::clone(&turn.shared), Arc::clone(&turn.cv))
        };

        let deadline = Instant::now() + timeout;
        let mut guard = shared
            .lock()
            .map_err(|_| AdapterError::new("opencode state lock poisoned"))?;
        while !guard.done {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new("timed out waiting for opencode turn"));
            }
            let (next, _) = cv
                .wait_timeout(guard, remaining)
                .map_err(|_| AdapterError::new("opencode condvar wait failed"))?;
            guard = next;
        }

        let outcome = if guard.interrupted {
            TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: TurnStatus::Interrupted,
                raw_status: "interrupted".into(),
                assistant_text: guard.assistant_text.clone(),
                vendor_error: None,
                parts: Vec::new(),
            }
        } else if guard.terminated_by_signal {
            TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: TurnStatus::Unknown,
                raw_status: "process_terminated".into(),
                assistant_text: guard.assistant_text.clone(),
                vendor_error: guard.error_message.clone(),
                parts: Vec::new(),
            }
        } else if guard.exit_ok == Some(false) || guard.error_message.is_some() {
            TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: TurnStatus::Failed,
                raw_status: "error".into(),
                assistant_text: guard.assistant_text.clone(),
                vendor_error: guard.error_message.clone(),
                parts: Vec::new(),
            }
        } else {
            TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: TurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: guard.assistant_text.clone(),
                vendor_error: None,
                parts: Vec::new(),
            }
        };
        drop(guard);

        self.sync_native_id(session_id);
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.active_turn = None;
        }
        self.history
            .entry(session_id.to_owned())
            .or_default()
            .push(outcome.clone());
        Ok(outcome)
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        if !self.sessions.contains_key(session_id) {
            return Err(AdapterError::new(format!("unknown session: {session_id}")));
        }
        Ok(self.history.get(session_id).cloned().unwrap_or_default())
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        let session = self.sessions.get(session_id)?;
        let turn = session.active_turn.as_ref()?;
        let guard = turn.shared.lock().ok()?;
        Some(TurnOutcome {
            turn_id: turn.turn_id.clone(),
            status: if guard.done {
                if guard.interrupted {
                    TurnStatus::Interrupted
                } else if guard.terminated_by_signal {
                    TurnStatus::Unknown
                } else if guard.exit_ok == Some(false) || guard.error_message.is_some() {
                    TurnStatus::Failed
                } else {
                    TurnStatus::Completed
                }
            } else {
                TurnStatus::InProgress
            },
            raw_status: if guard.done {
                "completed"
            } else {
                "inProgress"
            }
            .into(),
            assistant_text: guard.assistant_text.clone(),
            vendor_error: guard.error_message.clone(),
            parts: Vec::new(),
        })
    }

    fn close(&mut self) {
        for (_, mut session) in self.sessions.drain() {
            if let Some(turn) = session.active_turn.take() {
                turn.cancelled.store(true, Ordering::SeqCst);
                if let Ok(mut guard) = turn.child.lock()
                    && let Some(child) = guard.as_mut()
                {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        self.history.clear();
    }
}

impl Drop for OpenCodeCliAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_opencode_turn(
    stdout: impl Read,
    mut stderr: impl Read,
    child_arc: Arc<Mutex<Option<Child>>>,
    shared: Arc<Mutex<TurnShared>>,
    cv: Arc<Condvar>,
    cancelled: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut plain_fallback = String::new();

    loop {
        if cancelled.load(Ordering::SeqCst) {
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
                if let Ok(event) = serde_json::from_str::<Value>(trimmed) {
                    apply_opencode_event(&shared, &cv, &event);
                } else {
                    if !plain_fallback.is_empty() {
                        plain_fallback.push('\n');
                    }
                    plain_fallback.push_str(trimmed);
                }
            }
            Err(_) => break,
        }
    }

    let mut stderr_buf = String::new();
    let _ = stderr.read_to_string(&mut stderr_buf);

    let exit_status = if let Ok(mut guard) = child_arc.lock()
        && let Some(mut child) = guard.take()
    {
        child.wait().ok()
    } else {
        None
    };
    let exit_ok = exit_status.is_some_and(|status| status.success());

    if let Ok(mut state) = shared.lock() {
        if state.assistant_text.is_empty() && !plain_fallback.trim().is_empty() {
            state.assistant_text = plain_fallback.trim().to_owned();
        }
        if !exit_ok && !state.interrupted && state.error_message.is_none() {
            let trimmed_err = stderr_buf.trim();
            if !trimmed_err.is_empty() {
                state.error_message = Some(trimmed_err.to_owned());
            } else {
                state.error_message = Some("opencode command failed".into());
            }
        }
        state.exit_ok = Some(exit_ok);
        state.terminated_by_signal = exit_status.is_none_or(|status| status.code().is_none());
        state.done = true;
    }
    cv.notify_all();
}

fn apply_opencode_event(shared: &Arc<Mutex<TurnShared>>, cv: &Arc<Condvar>, event: &Value) {
    let Ok(mut state) = shared.lock() else {
        return;
    };
    if let Some(session_id) = event
        .get("sessionID")
        .or_else(|| event.get("session_id"))
        .or_else(|| event.get("sessionId"))
        .or_else(|| event.pointer("/part/sessionID"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        state.native_session_id = Some(session_id.to_owned());
    }

    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "text" => {
            if let Some(text) = event
                .pointer("/part/text")
                .or_else(|| event.get("text"))
                .or_else(|| event.get("delta"))
                .and_then(Value::as_str)
            {
                state.assistant_text.push_str(text);
                cv.notify_all();
            }
        }
        "error" => {
            if let Some(err) = event
                .pointer("/error/message")
                .or_else(|| event.get("message"))
                .or_else(|| event.get("error"))
                .and_then(Value::as_str)
            {
                state.error_message = Some(err.to_owned());
                cv.notify_all();
            }
        }
        _ => {}
    }
}

pub fn resolve_opencode_executable() -> Result<PathBuf, String> {
    if let Some(raw) = std::env::var_os("PHAROS_OPENCODE_BIN") {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "PHAROS_OPENCODE_BIN={} is not an executable file",
            path.display()
        ));
    }
    for candidate in [
        "opencode",
        "/opt/homebrew/bin/opencode",
        "/usr/local/bin/opencode",
        "/Applications/OpenCode.app/Contents/Resources/opencode-cli",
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
    Err("`opencode` CLI not found on PATH (set PHAROS_OPENCODE_BIN)".into())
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
    fn missing_opencode_binary_is_an_explicit_error() {
        let err = match OpenCodeCliAdapter::connect_executable(Path::new(
            "/nonexistent/pharos-opencode-binary",
        )) {
            Ok(_) => panic!("missing opencode binary must error"),
            Err(err) => err,
        };
        assert!(err.message.contains("not installed") || err.message.contains("does not exist"));
    }

    #[test]
    fn opencode_adapter_runs_json_turn_and_tracks_session_for_followup_and_resume() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let argv_log = dir.path().join("opencode-argv.txt");
        let shim = dir.path().join("fake-opencode.sh");
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\n' \"$*\" >> \"{}\"\n\
             echo '{{\"type\":\"step_start\",\"sessionID\":\"ses_oc_1\"}}'\n\
             echo '{{\"type\":\"text\",\"sessionID\":\"ses_oc_1\",\"part\":{{\"text\":\"Hello from OpenCode\"}}}}'\n\
             echo '{{\"type\":\"step_finish\",\"sessionID\":\"ses_oc_1\"}}'\n",
            argv_log.display()
        );
        std::fs::write(&shim, script).unwrap();
        let mut perms = std::fs::metadata(&shim).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&shim, perms).unwrap();

        let mut adapter = OpenCodeCliAdapter::connect_executable(&shim).unwrap();
        let started = adapter
            .start_session(StartSessionRequest {
                workspace_path: workspace.display().to_string(),
                model: Some("anthropic/claude-sonnet-4".into()),
                mode: None,
            })
            .unwrap();
        assert!(started.session_id.starts_with("opencode-"));

        let turn1 = adapter
            .send_prompt(&started.session_id, "first prompt", PromptMode::Queue)
            .unwrap();
        let out1 = adapter
            .wait_turn(&started.session_id, &turn1.turn_id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(out1.status, TurnStatus::Completed);
        assert_eq!(out1.assistant_text, "Hello from OpenCode");
        assert_eq!(
            adapter.native_session_id(&started.session_id).as_deref(),
            Some("ses_oc_1")
        );

        let turn2 = adapter
            .send_prompt(&started.session_id, "follow up", PromptMode::Queue)
            .unwrap();
        let out2 = adapter
            .wait_turn(&started.session_id, &turn2.turn_id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(out2.status, TurnStatus::Completed);

        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: workspace.display().to_string(),
                    model: None,
                    mode: None,
                },
                "ses_oc_1",
            )
            .unwrap();
        let turn3 = adapter
            .send_prompt(&resumed.session_id, "after resume", PromptMode::Queue)
            .unwrap();
        let _ = adapter
            .wait_turn(&resumed.session_id, &turn3.turn_id, Duration::from_secs(5))
            .unwrap();

        let argv_dump = std::fs::read_to_string(&argv_log).unwrap();
        let lines: Vec<&str> = argv_dump.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("run --format json --model anthropic/claude-sonnet-4"));
        assert!(lines[1].contains("--session ses_oc_1"));
        assert!(lines[2].contains("--session ses_oc_1"));
    }
}
