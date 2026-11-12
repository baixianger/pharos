use super::{
    AppServerTransport, MAX_PENDING_NOTIFICATIONS, capture_notification_into, response_result,
};
use crate::error::AdapterError;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// Isolated stdio App Server (`codex app-server`) — equivalent of Swift
/// `CodexStdioTransport`. Prefer this for product-path tests so the shared
/// daemon worker cannot steal deliveries.
pub struct StdioAppServer {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    notifications: VecDeque<Value>,
    /// Server→client requests deferred for a human answer (question and
    /// permission frames). Never auto-accepted: a fake accept would bypass the
    /// HITL contract.
    native_questions: Vec<(Value, String, Value)>,
    next_id: u64,
}

impl StdioAppServer {
    pub fn connect(executable: &Path) -> Result<Self, AdapterError> {
        Self::connect_with_env(executable, None)
    }

    pub fn connect_with_env(
        executable: &Path,
        extra_env: Option<&[(String, String)]>,
    ) -> Result<Self, AdapterError> {
        Self::connect_with_env_stderr(executable, extra_env, None)
    }

    fn connect_with_env_stderr(
        executable: &Path,
        extra_env: Option<&[(String, String)]>,
        stderr_log: Option<&Path>,
    ) -> Result<Self, AdapterError> {
        let mut command = Command::new(executable);
        command
            .arg("app-server")
            // Runtime overrides only — never written to the user's ~/.codex.
            // `item/tool/requestUserInput` is experimental on Codex 0.167 and is
            // not offered unless this feature is on (live E2E, 2026-11-12).
            .arg("--enable")
            .arg("default_mode_request_user_input")
            .arg("-c")
            .arg("approval_policy=\"on-request\"")
            .arg("-c")
            .arg("sandbox_mode=\"read-only\"")
            .arg("-c")
            .arg("approvals_reviewer=\"user\"")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        // A piped stderr that nobody drains will stall the child once the
        // kernel pipe fills — that is one way a live turn can sit in
        // "idle" with empty history for the whole suite timeout. Isolated
        // homes keep a log; otherwise discard.
        if let Some(path) = stderr_log {
            match File::create(path) {
                Ok(file) => {
                    command.stderr(Stdio::from(file));
                }
                Err(_) => {
                    command.stderr(Stdio::null());
                }
            }
        } else {
            command.stderr(Stdio::null());
        }
        // Never inherit a stale CODEX_HOME from the parent agent shell unless
        // the caller explicitly set one in extra_env.
        command.env_remove("CODEX_HOME");
        if let Some(pairs) = extra_env {
            for (key, value) in pairs {
                command.env(key, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|error| AdapterError::new(format!("start codex app-server: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("app-server stdin unavailable"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| AdapterError::new("app-server stdout unavailable"))?,
        );
        let mut server = Self {
            child,
            stdin,
            stdout,
            notifications: VecDeque::new(),
            native_questions: Vec::new(),
            next_id: 1,
        };
        server.request(
            Value::from("pharos-initialize"),
            "initialize",
            json!({
                "clientInfo": {"name": "pharos", "title": "Pharos", "version": "0.1.0"},
                "capabilities": {"experimentalApi": true}
            }),
        )?;
        // Best-effort initialized notification (some builds ignore it).
        let _ = server.notify("initialized", json!({}));
        Ok(server)
    }

    pub fn connect_isolated(executable: &Path, codex_home: &Path) -> Result<Self, AdapterError> {
        std::fs::create_dir_all(codex_home)
            .map_err(|error| AdapterError::new(format!("create CODEX_HOME: {error}")))?;
        // Auth only + HITL-forcing config (see `seed_codex_home`).
        seed_codex_home(codex_home)?;
        let stderr_log = codex_home.join("app-server.stderr.log");
        Self::connect_with_env_stderr(
            executable,
            Some(&[("CODEX_HOME".to_string(), codex_home.display().to_string())]),
            Some(&stderr_log),
        )
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), AdapterError> {
        let payload = serde_json::to_vec(&json!({"method": method, "params": params}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&payload)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(error.to_string()))
    }

    fn write_request(
        &mut self,
        id: &Value,
        method: &str,
        params: Value,
    ) -> Result<(), AdapterError> {
        let payload = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&payload)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(error.to_string()))
    }

    fn read_message(&mut self, timeout: Duration) -> Result<Value, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                return Err(AdapterError::new("Codex app-server read timed out"));
            }
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|error| AdapterError::new(error.to_string()))?
            {
                let mut stderr = String::new();
                if let Some(mut err) = self.child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut err, &mut stderr);
                }
                let detail = stderr.trim();
                return Err(AdapterError::new(if detail.is_empty() {
                    format!("Codex app-server exited ({status})")
                } else {
                    format!("Codex app-server exited ({status}): {detail}")
                }));
            }
            // BufReader has no native timeout; poll via non-blocking would need
            // nix. Use a short blocking read with try_wait checks between lines
            // by setting read timeout on the fd when available.
            let mut line = String::new();
            match self.stdout.read_line(&mut line) {
                Ok(0) => {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    return serde_json::from_str(trimmed)
                        .map_err(|error| AdapterError::new(error.to_string()));
                }
                Err(error) => return Err(AdapterError::new(error.to_string())),
            }
        }
    }

    fn answer_server_request(&mut self, message: &Value) -> Result<(), AdapterError> {
        let Some(id) = message.get("id").cloned() else {
            return Ok(());
        };
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let lower = method.to_ascii_lowercase();
        // Method name only — never log params (they can carry secrets).
        eprintln!("codex app-server request method={method}");
        // Agent-initiated questions and permission prompts must reach a human;
        // they are deferred to the session/web layer instead of auto-accepted.
        if lower.contains("requestuserinput")
            || lower.contains("request_user_input")
            || lower.contains("elicitation")
            || lower.contains("requestapproval")
        {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            self.native_questions.push((id, method.to_owned(), params));
            return Ok(());
        }
        let result = json!({});
        let payload = serde_json::to_vec(&json!({"id": id, "result": result}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&payload)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(error.to_string()))
    }

    /// Write a provider reply that was mapped from a normalized answer.
    pub fn write_native_reply(&mut self, reply: &Value) -> Result<(), AdapterError> {
        let payload =
            serde_json::to_vec(reply).map_err(|error| AdapterError::new(error.to_string()))?;
        self.stdin
            .write_all(&payload)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| AdapterError::new(error.to_string()))
    }
}

impl AppServerTransport for StdioAppServer {
    fn request(&mut self, id: Value, method: &str, params: Value) -> Result<Value, AdapterError> {
        let id = if id.is_null() {
            let generated = Value::from(self.next_id);
            self.next_id = self.next_id.saturating_add(1);
            generated
        } else {
            id
        };
        self.write_request(&id, method, params)?;
        let deadline = Duration::from_secs(120);
        let started = Instant::now();
        loop {
            let remaining = deadline.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(AdapterError::new(format!(
                    "timed out waiting for Codex response to {method}"
                )));
            }
            let message = self.read_message(remaining.min(Duration::from_secs(30)))?;
            // Server→client request
            if message.get("method").is_some()
                && message.get("id").is_some()
                && message.get("result").is_none()
                && message.get("error").is_none()
            {
                self.answer_server_request(&message)?;
                continue;
            }
            if let Some(result) = response_result(&message, &id)? {
                return Ok(result);
            }
            capture_notification_into(&mut self.notifications, &message, MAX_PENDING_NOTIFICATIONS);
        }
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        self.notifications.drain(..).collect()
    }

    fn take_native_question_frames(&mut self) -> Vec<(Value, String, Value)> {
        std::mem::take(&mut self.native_questions)
    }

    fn write_native_reply(&mut self, reply: &Value) -> Result<(), AdapterError> {
        StdioAppServer::write_native_reply(self, reply)
    }

    fn close(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for StdioAppServer {
    fn drop(&mut self) {
        self.close();
    }
}

fn seed_codex_home(codex_home: &Path) -> Result<(), AdapterError> {
    let user_home = crate::resolve::home_dir().join(".codex");
    // Auth only — never copy the user's config.toml into the isolated home.
    let auth_src = user_home.join("auth.json");
    if auth_src.is_file() {
        let dst = codex_home.join("auth.json");
        std::fs::copy(&auth_src, &dst)
            .map_err(|error| AdapterError::new(format!("seed auth.json: {error}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600));
        }
    }
    // Force HITL: on-request approvals, read-only sandbox, and the 0.167
    // experimental `request_user_input` feature. The user's global config is
    // never rewritten.
    let config = concat!(
        "approval_policy = \"on-request\"\n",
        "approvals_reviewer = \"user\"\n",
        "sandbox_mode = \"read-only\"\n",
        "\n",
        "[features]\n",
        "default_mode_request_user_input = true\n",
    );
    let cfg_path = codex_home.join("config.toml");
    std::fs::write(&cfg_path, config)
        .map_err(|error| AdapterError::new(format!("write isolated config.toml: {error}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600));
    }
    // Ensure sessions dir exists so rollouts are not empty-race as often.
    let _ = std::fs::create_dir_all(codex_home.join("sessions"));
    Ok(())
}
