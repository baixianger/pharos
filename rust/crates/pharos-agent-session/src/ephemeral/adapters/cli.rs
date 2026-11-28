//! Shared CLI spawn helpers for ephemeral vendors.

use crate::error::AdapterError;
use crate::ephemeral::runner::{EphemeralRunRequest, VendorRunOutput};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn resolve_on_path(name: &str) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var(format!("PHAROS_{}_BIN", name.to_ascii_uppercase())) {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn run_command(
    executable: &Path,
    args: &[String],
    request: &EphemeralRunRequest,
    stdin_text: Option<&str>,
) -> Result<VendorRunOutput, AdapterError> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .current_dir(&request.workspace)
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| AdapterError::new(format!("spawn {}: {error}", executable.display())))?;
    if let Some(text) = stdin_text {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|error| AdapterError::new(format!("write stdin: {error}")))?;
        }
    }
    let deadline = Instant::now() + request.timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stdout = String::new();
                let mut stderr = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut stdout);
                }
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_string(&mut stderr);
                }
                return Ok(VendorRunOutput {
                    stdout,
                    stderr,
                    exit_code: status.code(),
                    recent_tools: Vec::new(),
                    context_percent: None,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(AdapterError::new(format!(
                        "{} timed out after {:?}",
                        executable.display(),
                        request.timeout
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                return Err(AdapterError::new(format!("wait {}: {error}", executable.display())));
            }
        }
    }
}
