//! Thin Unix JSON-RPC client against `pharos-meshd` / agent-runtime socket.

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeClientError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("runtime rpc: {0}")]
    Rpc(String),
}

#[derive(Debug, Clone)]
pub struct RuntimeClient {
    socket: PathBuf,
}

impl RuntimeClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Send one JSON-RPC request line and read one JSON response line.
    #[cfg(unix)]
    pub fn call_raw(&self, request_json: &str) -> Result<String, RuntimeClientError> {
        let mut stream = UnixStream::connect(&self.socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(15)))?;
        let mut line = request_json.trim().to_string();
        if !line.ends_with('\n') {
            line.push('\n');
        }
        stream.write_all(line.as_bytes())?;
        stream.flush()?;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.contains(&b'\n') {
                break;
            }
            if buf.len() > 4 * 1024 * 1024 {
                return Err(RuntimeClientError::Rpc("response too large".into()));
            }
        }
        let text = String::from_utf8_lossy(&buf);
        let response = text
            .lines()
            .next()
            .ok_or_else(|| RuntimeClientError::Rpc("empty response".into()))?
            .to_string();
        Ok(response)
    }

    #[cfg(not(unix))]
    pub fn call_raw(&self, _request_json: &str) -> Result<String, RuntimeClientError> {
        // This is the legacy agent-runtime Unix socket, never used by the
        // standalone Node (which explicitly rejects runtime_socket on open).
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "legacy agent-runtime Unix socket unavailable; use Node Session API",
        )
        .into())
    }
}
