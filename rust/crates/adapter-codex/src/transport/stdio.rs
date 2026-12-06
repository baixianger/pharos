use super::{
    AppServerTransport, MAX_PENDING_NOTIFICATIONS, capture_notification_into, response_result,
};
use crate::error::AdapterError;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// Isolated stdio App Server (`codex app-server`) — equivalent of Swift
/// `CodexStdioTransport`. Prefer this for product-path tests so the shared
/// daemon worker cannot steal deliveries.
pub struct StdioAppServer {
    executable: PathBuf,
    extra_env: Option<Vec<(String, String)>>,
    stderr_log: Option<PathBuf>,
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    fragment: Vec<u8>,
    notifications: VecDeque<Value>,
    /// Server→client requests deferred for a human answer (question and
    /// permission frames). Never auto-accepted: a fake accept would bypass the
    /// HITL contract.
    native_questions: Vec<(Value, String, Value)>,
    next_id: u64,
    request_timeout: Duration,
}

impl StdioAppServer {
    pub fn is_disconnected(&mut self) -> bool { !matches!(self.child.try_wait(), Ok(None)) }
    pub fn connect(executable: &Path) -> Result<Self, AdapterError> {
        Self::connect_with_env(executable, None)
    }

    pub fn connect_with_env(
        executable: &Path,
        extra_env: Option<&[(String, String)]>,
    ) -> Result<Self, AdapterError> {
        Self::connect_with_env_stderr(executable, extra_env, None, Duration::from_secs(120))
    }

    /// Dedicated bounded connection for short metadata-only probes.
    pub fn connect_with_env_timeout(executable: &Path, extra_env: Option<&[(String, String)]>, timeout: Duration) -> Result<Self, AdapterError> {
        Self::connect_with_env_stderr(executable, extra_env, None, timeout)
    }

    fn connect_with_env_stderr(
        executable: &Path,
        extra_env: Option<&[(String, String)]>,
        stderr_log: Option<&Path>,
        request_timeout: Duration,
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
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("app-server stdout unavailable"))?;
        let mut server = Self {
            executable: executable.to_path_buf(),
            extra_env: extra_env.map(<[_]>::to_vec),
            stderr_log: stderr_log.map(Path::to_path_buf),
            child,
            stdin,
            stdout,
            fragment: Vec::new(),
            notifications: VecDeque::new(),
            native_questions: Vec::new(),
            next_id: 1,
            request_timeout,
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

    /// Reconnect with the original home and runtime configuration so native
    /// session files remain visible to the replacement process.
    pub fn reconnect(&self) -> Result<Self, AdapterError> {
        Self::connect_with_env_stderr(
            &self.executable,
            self.extra_env.as_deref(),
            self.stderr_log.as_deref(),
            self.request_timeout,
        )
    }

    pub fn connect_isolated(executable: &Path, codex_home: &Path) -> Result<Self, AdapterError> {
        std::fs::create_dir_all(codex_home)
            .map_err(|error| AdapterError::new(format!("create CODEX_HOME: {error}")))?;
        // An explicitly selected home owns its own authentication and config.
        // Runtime safety overrides are passed on the command line above.
        let stderr_log = codex_home.join("app-server.stderr.log");
        Self::connect_with_env_stderr(
            executable,
            Some(&[("CODEX_HOME".to_string(), codex_home.display().to_string())]),
            Some(&stderr_log),
            Duration::from_secs(120),
        )
    }

    fn write_frame(writer: &mut impl Write, mut frame: Vec<u8>) -> Result<(), AdapterError> {
        frame.push(b'\n');
        let first_written = loop {
            match writer.write(&frame) {
                Ok(0) => {
                    return Err(AdapterError::new("stdin write zero bytes before frame")
                        .with_pre_send(true));
                }
                Ok(n) => break n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    // Only a BrokenPipe on the very first write (0 bytes written) proves
                    // the frame never entered the provider pipe.
                    return Err(AdapterError::new(error.to_string())
                        .with_pre_send(error.kind() == std::io::ErrorKind::BrokenPipe));
                }
            }
        };
        if first_written < frame.len() {
            writer
                .write_all(&frame[first_written..])
                .map_err(|error| AdapterError::new(error.to_string()).with_pre_send(false))?;
        }
        writer
            .flush()
            .map_err(|error| AdapterError::new(error.to_string()).with_pre_send(false))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), AdapterError> {
        let payload = serde_json::to_vec(&json!({"method": method, "params": params}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        Self::write_frame(&mut self.stdin, payload)
    }

    fn write_request(
        &mut self,
        id: &Value,
        method: &str,
        params: Value,
    ) -> Result<(), AdapterError> {
        let payload = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        Self::write_frame(&mut self.stdin, payload)
    }

    fn read_message(&mut self, timeout: Duration) -> Result<Value, AdapterError> {
        let deadline = Instant::now() + timeout;
        let mut scanned = 0;
        loop {
            // Drain complete buffered frames before polling. Keep partial bytes
            // across timeouts: read_line on a blocking pipe can wait forever
            // even after the RPC deadline and while holding the adapter lock.
            if let Some(end) = self.fragment[scanned..].iter().position(|byte| *byte == b'\n').map(|n| n + scanned) {
                let frame: Vec<u8> = self.fragment.drain(..=end).collect();
                scanned = 0;
                if frame.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return serde_json::from_slice(&frame)
                    .map_err(|error| AdapterError::new(error.to_string()));
            }
            scanned = self.fragment.len();
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AdapterError::new("Codex app-server read timed out"));
            }
            #[cfg(unix)]
            {
                let mut descriptor = libc::pollfd {
                    fd: self.stdout.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let millis = remaining
                    .as_millis()
                    .saturating_add(1)
                    .min(i32::MAX as u128) as i32;
                // SAFETY: descriptor is a live single pollfd; stdout is owned by
                // this transport and has exactly one reader.
                let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
                if ready == 0 {
                    continue;
                }
                if ready < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(AdapterError::new(error.to_string()));
                }
            }
            #[cfg(not(unix))]
            return Err(AdapterError::new(
                "Codex stdio deadlines require a Unix host",
            ));

            let mut bytes = [0_u8; 8192];
            match self.stdout.read(&mut bytes) {
                Ok(0) => {
                    let status = self
                        .child
                        .try_wait()
                        .map_err(|error| AdapterError::new(error.to_string()))?;
                    return Err(AdapterError::new(format!(
                        "Codex app-server stdout closed (status={status:?}, partial_bytes={})",
                        self.fragment.len()
                    )));
                }
                Ok(count) => {
                    // Bound a single RPC frame, including history responses.
                    if self.fragment.len().saturating_add(count) > 16 * 1024 * 1024 {
                        return Err(AdapterError::new("Codex app-server frame exceeds limit"));
                    }
                    self.fragment.extend_from_slice(&bytes[..count]);
                },
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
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
        let deadline = self.request_timeout;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SendFailureStage;

    // Real pipes, not a mocked timeout: a silent or partially writing provider
    // must release the caller's observation deadline and adapter lock.
    fn pipe_server(script: &str) -> StdioAppServer {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("owned pipe fixture");
        StdioAppServer {
            executable: PathBuf::from("/bin/sh"),
            extra_env: None,
            stderr_log: None,
            stdin: child.stdin.take().unwrap(),
            stdout: child.stdout.take().unwrap(),
            fragment: Vec::new(),
            child,
            notifications: VecDeque::new(),
            native_questions: Vec::new(),
            next_id: 1,
            request_timeout: Duration::from_secs(120),
        }
    }

    #[test]
    fn metadata_request_obeys_its_own_deadline() {
        let mut server = pipe_server("exec sleep 2");
        server.request_timeout = Duration::from_millis(50);
        let started = Instant::now();
        assert!(server.request(json!("probe"), "thread/read", json!({})).is_err());
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    #[cfg(unix)]
    fn metadata_initialization_obeys_deadline() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("codex");
        std::fs::write(&path, "#!/bin/sh\nexec sleep 2\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        assert!(StdioAppServer::connect_with_env_timeout(&path, None, Duration::from_millis(50)).is_err());
        assert!(started.elapsed() < Duration::from_millis(500));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn silent_provider_pipe_obeys_read_deadline() {
        let mut server = pipe_server("exec sleep 2");
        let started = Instant::now();
        let error = server.read_message(Duration::from_millis(50)).unwrap_err();
        assert!(error.message.contains("timed out"), "{error}");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "silent pipe blocked observation for {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn oversized_provider_frame_fails_explicitly() {
        let mut server = pipe_server("head -c 16785408 /dev/zero");
        let error = server.read_message(Duration::from_secs(10)).unwrap_err();
        assert!(error.message.contains("frame exceeds limit"));
    }

    #[test]
    fn partial_provider_frame_obeys_deadline_and_survives_next_read() {
        let mut server =
            pipe_server(r#"printf '{"result":'; sleep 1; printf '1}\n{"result":2}\n'; sleep 1"#);
        let started = Instant::now();
        let error = server.read_message(Duration::from_millis(50)).unwrap_err();
        assert!(error.message.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(
            server.read_message(Duration::from_secs(2)).unwrap(),
            json!({"result":1})
        );
        assert_eq!(
            server.read_message(Duration::from_millis(50)).unwrap(),
            json!({"result":2})
        );
    }

    #[test]
    fn write_frame_distinguishes_zero_byte_pre_send_from_partial_and_flush_broken_pipe() {
        struct ScriptedWriter {
            mode: &'static str,
            calls: usize,
        }
        impl Write for ScriptedWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.calls += 1;
                match self.mode {
                    "zero_broken_pipe" => Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "pipe closed before byte 0",
                    )),
                    "partial_then_broken_pipe" => {
                        if self.calls == 1 {
                            Ok(buf.len().clamp(1, 3))
                        } else {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::BrokenPipe,
                                "pipe closed mid-frame",
                            ))
                        }
                    }
                    "full_then_flush_broken_pipe" => Ok(buf.len()),
                    _ => Ok(buf.len()),
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.mode == "full_then_flush_broken_pipe" {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "pipe closed on flush",
                    ))
                } else {
                    Ok(())
                }
            }
        }

        // 1. Zero bytes written before BrokenPipe -> PreSendNotDelivered.
        let mut w1 = ScriptedWriter {
            mode: "zero_broken_pipe",
            calls: 0,
        };
        let e1 = StdioAppServer::write_frame(&mut w1, b"{\"id\":1}".to_vec()).unwrap_err();
        assert_eq!(e1.stage, SendFailureStage::PreSendNotDelivered);
        assert!(e1.is_pre_send());

        // 2. Partial write then BrokenPipe -> UncertainInFlight (must NOT auto-retry!).
        let mut w2 = ScriptedWriter {
            mode: "partial_then_broken_pipe",
            calls: 0,
        };
        let e2 = StdioAppServer::write_frame(&mut w2, b"{\"id\":1}".to_vec()).unwrap_err();
        assert_eq!(e2.stage, SendFailureStage::UncertainInFlight);
        assert!(!e2.is_pre_send());

        // 3. Full frame written then flush BrokenPipe -> UncertainInFlight (must NOT auto-retry!).
        let mut w3 = ScriptedWriter {
            mode: "full_then_flush_broken_pipe",
            calls: 0,
        };
        let e3 = StdioAppServer::write_frame(&mut w3, b"{\"id\":1}".to_vec()).unwrap_err();
        assert_eq!(e3.stage, SendFailureStage::UncertainInFlight);
        assert!(!e3.is_pre_send());
    }

    #[test]
    fn controllable_subprocess_pre_send_vs_post_frame_disconnect() {
        // Subprocess exits immediately before reading stdin -> first write hits BrokenPipe -> PreSendNotDelivered.
        let mut dead = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut dead_stdin = dead.stdin.take().unwrap();
        let _ = dead.wait().unwrap();
        let err = StdioAppServer::write_frame(&mut dead_stdin, b"{\"id\":1}".to_vec()).unwrap_err();
        assert!(
            err.is_pre_send(),
            "exited child before write must be pre_send: {err:?}"
        );

        // Subprocess reads full line and exits before replying -> write_frame succeeds, read_message fails -> UncertainInFlight!
        let mut child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("IFS= read -r line; exit 0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut server = StdioAppServer {
            executable: PathBuf::from("/bin/sh"),
            extra_env: None,
            stderr_log: None,
            child,
            stdin,
            stdout,
            fragment: Vec::new(),
            notifications: VecDeque::new(),
            native_questions: Vec::new(),
            next_id: 1,
            request_timeout: Duration::from_secs(120),
        };
        let post_err = server
            .request(Value::Null, "turn/start", json!({}))
            .unwrap_err();
        assert!(
            !post_err.is_pre_send(),
            "post-frame disconnect must be uncertain, never pre_send: {post_err:?}"
        );
        assert_eq!(post_err.stage, SendFailureStage::UncertainInFlight);
    }
}
