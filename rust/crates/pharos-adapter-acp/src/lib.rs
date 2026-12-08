//! Shared ACP implementation: child lifecycle, JSON line writes and the session
//! engine (RPC correlation, prompts, interactions, native command catalogs).
//!
//! Vendor-only behaviour is injected through [`AcpSurfaceExtension`]; the crate
//! never depends on a provider crate, so every configured ACP command can use
//! one engine instead of a vendor copy.
pub mod diff;
pub mod engine;
pub mod extension;
pub mod projection;

pub use engine::{AcpIdentity, AcpSessionAdapter, native_frame};
pub use extension::AcpSurfaceExtension;

use pharos_agent_session::AdapterError;
use serde_json::Value;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::time::Duration;

/// Spawn attempts for a transient `ETXTBSY` (`ExecutableFileBusy`).
const BUSY_SPAWN_ATTEMPTS: u32 = 5;

fn spawn_child(executable: &Path, args: &[String]) -> std::io::Result<Child> {
    Command::new(executable)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // An undrained stderr pipe can block a long-running provider.
        .stderr(Stdio::null())
        .spawn()
}

pub struct AcpChild {
    child: Child,
    stdin: ChildStdin,
    closed: bool,
}

impl AcpChild {
    pub fn spawn(executable: &Path, args: &[String]) -> Result<(Self, ChildStdout), AdapterError> {
        let mut attempt = 1;
        let mut child = loop {
            match spawn_child(executable, args) {
                Ok(child) => break child,
                // A file that another writer has open cannot be executed: the
                // kernel answers ETXTBSY until that writer closes, which is a
                // transient state (binary replaced under exec, fixture written
                // by a concurrent test). Retry briefly instead of surfacing it.
                Err(error)
                    if error.kind() == ErrorKind::ExecutableFileBusy
                        && attempt < BUSY_SPAWN_ATTEMPTS =>
                {
                    std::thread::sleep(Duration::from_millis(10 * u64::from(attempt)));
                    attempt += 1;
                }
                Err(error) => {
                    return Err(AdapterError::new(format!(
                        "start ACP command ({}) failed: {error}",
                        executable.display()
                    )))
                }
            }
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("ACP stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("ACP stdout unavailable"))?;
        Ok((
            Self {
                child,
                stdin,
                closed: false,
            },
            stdout,
        ))
    }

    pub fn write_json(&mut self, value: &Value) -> Result<(), AdapterError> {
        let mut frame =
            serde_json::to_vec(value).map_err(|error| AdapterError::new(error.to_string()))?;
        frame.push(b'\n');
        let first = loop {
            match self.stdin.write(&frame) {
                Ok(0) => {
                    return Err(
                        AdapterError::new("ACP write: zero bytes written").with_pre_send(true)
                    );
                }
                Ok(n) => break n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(AdapterError::new(format!("ACP write: {error}"))
                        .with_pre_send(error.kind() == std::io::ErrorKind::BrokenPipe));
                }
            }
        };
        if first < frame.len() {
            self.stdin.write_all(&frame[first..]).map_err(|error| {
                AdapterError::new(format!("ACP write: {error}")).with_pre_send(false)
            })?;
        }
        self.stdin
            .flush()
            .map_err(|error| AdapterError::new(format!("ACP write: {error}")).with_pre_send(false))
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    pub fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for AcpChild {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;
    use std::time::Duration;

    fn read_line_bounded(stdout: ChildStdout) -> String {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("child stdout timed out")
            .unwrap()
    }

    #[test]
    fn drop_terminates_running_child() {
        let python = if cfg!(windows) {
            "python"
        } else {
            "/usr/bin/python3"
        };
        let args = vec![
            "-u".into(),
            "-c".into(),
            "import time; time.sleep(60)".into(),
        ];
        let (child, stdout) = AcpChild::spawn(Path::new(python), &args).unwrap();
        drop(child);
        assert_eq!(read_line_bounded(stdout), "");
    }

    #[test]
    fn stdio_instances_are_isolated_and_frames_roundtrip() {
        let args = vec![
            "-u".into(),
            "-c".into(),
            "import sys
for line in sys.stdin: print(line, end='', flush=True)"
                .into(),
        ];
        let python = if cfg!(windows) {
            "python"
        } else {
            "/usr/bin/python3"
        };
        let (mut first, first_out) = AcpChild::spawn(Path::new(python), &args).unwrap();
        let (mut second, second_out) = AcpChild::spawn(Path::new(python), &args).unwrap();
        first.write_json(&json!({"id": 1, "text": "中文"})).unwrap();
        second.write_json(&json!({"id": 2})).unwrap();
        let a = read_line_bounded(first_out);
        let b = read_line_bounded(second_out);
        assert_eq!(
            serde_json::from_str::<Value>(&a).unwrap(),
            json!({"id": 1, "text": "中文"})
        );
        assert_eq!(serde_json::from_str::<Value>(&b).unwrap(), json!({"id": 2}));
        first.close();
        assert!(first.try_wait().unwrap().is_some());
        assert!(second.try_wait().unwrap().is_none());
        second.close();
    }
}
