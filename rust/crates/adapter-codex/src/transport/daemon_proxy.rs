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
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
const IO_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_FRAME: usize = 8 * 1024 * 1024;

struct ProxyStream {
    reader: ChildStdout,
    writer: ChildStdin,
    deadline: Option<Instant>,
}

impl Read for ProxyStream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        #[cfg(unix)]
        if self.deadline.is_some() {
            loop {
                wait_fd(self.reader.as_raw_fd(), libc::POLLIN, self.deadline)?;
                match self.reader.read(buffer) {
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    result => return result,
                }
            }
        }
        self.reader.read(buffer)
    }
}

impl Write for ProxyStream {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        #[cfg(unix)]
        if self.deadline.is_some() {
            loop {
                wait_fd(self.writer.as_raw_fd(), libc::POLLOUT, self.deadline)?;
                match self.writer.write(buffer) {
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    result => return result,
                }
            }
        }
        self.writer.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

#[cfg(unix)]
fn wait_fd(fd: i32, events: i16, deadline: Option<Instant>) -> std::io::Result<()> {
    let deadline = deadline.expect("bounded stream deadline");
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "proxy deadline exceeded",
            ));
        }
        let mut pollfd = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let ms = remaining.as_millis().min(i32::MAX as u128).max(1) as i32;
        let rc = unsafe { libc::poll(&mut pollfd, 1, ms) };
        if rc > 0 {
            return Ok(());
        }
        if rc == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "proxy deadline exceeded",
            ));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
#[cfg(unix)]
fn nonblocking(fd: i32) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Shared-daemon transport: `codex app-server daemon start` + `proxy` WebSocket.
/// Used by the JSONL helper binary that `pharos-meshd` spawns today.
pub struct DaemonProxyAppServer {
    _proxy: Child,
    stream: ProxyStream,
    fragment: Vec<u8>,
    notifications: VecDeque<Value>,
}

impl DaemonProxyAppServer {
    pub fn connect(executable: &Path) -> Result<Self, AdapterError> {
        let daemon = Command::new(executable)
            .args(["app-server", "daemon", "start"])
            .output()
            .map_err(|error| AdapterError::new(format!("start daemon: {error}")))?;
        if !daemon.status.success() {
            let detail = String::from_utf8_lossy(&daemon.stderr).trim().to_string();
            return Err(AdapterError::new(if detail.is_empty() {
                "daemon start failed".to_string()
            } else {
                detail
            }));
        }
        let mut proxy = Command::new(executable)
            .args(["app-server", "proxy"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| AdapterError::new(format!("start proxy: {error}")))?;
        let writer = proxy
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("proxy stdin unavailable"))?;
        let reader = proxy
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("proxy stdout unavailable"))?;
        let mut server = Self {
            _proxy: proxy,
            stream: ProxyStream {
                reader,
                writer,
                deadline: None,
            },
            fragment: Vec::new(),
            notifications: VecDeque::new(),
        };
        server.handshake()?;
        Ok(server)
    }

    /// Connect only to an already-running default daemon in the given CODEX_HOME.
    #[cfg(unix)]
    pub fn connect_existing_with_env(
        executable: &Path,
        env: &[(String, String)],
    ) -> Result<Self, AdapterError> {
        Self::connect_existing_with_timeout(executable, env, IO_TIMEOUT)
    }
    #[cfg(unix)]
    fn connect_existing_with_timeout(
        executable: &Path,
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<Self, AdapterError> {
        let homes: Vec<_> = env.iter().filter(|(k, _)| k == "CODEX_HOME").collect();
        if homes.len() != 1 || !Path::new(&homes[0].1).is_absolute() {
            return Err(AdapterError::new("one absolute CODEX_HOME is required"));
        }
        let mut proxy = Command::new(executable)
            .args(["app-server", "proxy"])
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| AdapterError::new("cannot start Codex proxy"))?;
        let writer = proxy
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("proxy stdin unavailable"))?;
        let reader = proxy
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("proxy stdout unavailable"))?;
        if nonblocking(writer.as_raw_fd())
            .and_then(|_| nonblocking(reader.as_raw_fd()))
            .is_err()
        {
            let _ = proxy.kill();
            let _ = proxy.wait();
            return Err(AdapterError::new("cannot set proxy I/O deadline"));
        }
        let mut server = Self {
            _proxy: proxy,
            stream: ProxyStream {
                reader,
                writer,
                deadline: Some(Instant::now() + timeout),
            },
            fragment: Vec::new(),
            notifications: VecDeque::new(),
        };
        server.handshake()?;
        Ok(server)
    }
    #[cfg(not(unix))]
    pub fn connect_existing_with_env(
        _executable: &Path,
        _env: &[(String, String)],
    ) -> Result<Self, AdapterError> {
        Err(AdapterError::new(
            "existing Codex daemon proxy is unsupported on this platform",
        ))
    }

    /// Send an app-server notification without expecting a JSON-RPC response.
    pub fn notify(&mut self, method: &str, params: Value) -> Result<(), AdapterError> {
        if self.stream.deadline.is_some() {
            self.stream.deadline = Some(Instant::now() + IO_TIMEOUT);
        }
        let payload = serde_json::to_vec(&json!({"method": method, "params": params}))
            .map_err(|_| AdapterError::new("invalid notification"))?;
        self.write_frame(1, &payload)
    }

    fn handshake(&mut self) -> Result<(), AdapterError> {
        let key = tungstenite::handshake::client::generate_key();
        let expected_accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
        let request = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        self.stream
            .write_all(request.as_bytes())
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.stream
            .flush()
            .map_err(|error| AdapterError::new(error.to_string()))?;
        let mut response = Vec::new();
        let mut byte = [0_u8; 1];
        while !response.ends_with(b"\r\n\r\n") && response.len() < 16 * 1024 {
            self.stream
                .read_exact(&mut byte)
                .map_err(|error| AdapterError::new(error.to_string()))?;
            response.push(byte[0]);
        }
        let header = String::from_utf8_lossy(&response);
        let token = |name: &str, expected: &str| {
            header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .any(|(key, value)| {
                    key.eq_ignore_ascii_case(name)
                        && value
                            .split(',')
                            .any(|item| item.trim().eq_ignore_ascii_case(expected))
                })
        };
        let accept = header
            .lines()
            .filter_map(|line| line.split_once(':'))
            .any(|(key, value)| {
                key.eq_ignore_ascii_case("sec-websocket-accept") && value.trim() == expected_accept
            });
        if !response.ends_with(b"\r\n\r\n")
            || !header
                .lines()
                .next()
                .is_some_and(|line| line.starts_with("HTTP/1.1 101 "))
            || !token("upgrade", "websocket")
            || !token("connection", "upgrade")
            || !accept
        {
            return Err(AdapterError::new(
                "Codex App Server rejected WebSocket upgrade",
            ));
        }
        Ok(())
    }

    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), AdapterError> {
        if payload.len() > MAX_FRAME {
            return Err(AdapterError::new("WebSocket frame too large"));
        }
        let mut frame = vec![0x80 | opcode];
        match payload.len() {
            length if length < 126 => frame.push(0x80 | length as u8),
            length if length <= u16::MAX as usize => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(length as u16).to_be_bytes());
            }
            length => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(length as u64).to_be_bytes());
            }
        }
        let mut mask = [0_u8; 4];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut mask))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        self.stream
            .write_all(&frame)
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.stream
            .flush()
            .map_err(|error| AdapterError::new(error.to_string()))
    }

    fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>), AdapterError> {
        let mut header = [0_u8; 2];
        self.stream
            .read_exact(&mut header)
            .map_err(|error| AdapterError::new(error.to_string()))?;
        let finished = header[0] & 0x80 != 0;
        let opcode = header[0] & 0x0f;
        let masked = header[1] & 0x80 != 0;
        let mut length = u64::from(header[1] & 0x7f);
        if length == 126 {
            let mut extended = [0_u8; 2];
            self.stream
                .read_exact(&mut extended)
                .map_err(|error| AdapterError::new(error.to_string()))?;
            length = u64::from(u16::from_be_bytes(extended));
        } else if length == 127 {
            let mut extended = [0_u8; 8];
            self.stream
                .read_exact(&mut extended)
                .map_err(|error| AdapterError::new(error.to_string()))?;
            length = u64::from_be_bytes(extended);
        }
        let length =
            usize::try_from(length).map_err(|_| AdapterError::new("WebSocket frame too large"))?;
        if length > MAX_FRAME {
            return Err(AdapterError::new("WebSocket frame too large"));
        }
        let mut mask = [0_u8; 4];
        if masked {
            self.stream
                .read_exact(&mut mask)
                .map_err(|error| AdapterError::new(error.to_string()))?;
        }
        let mut payload = vec![0_u8; length];
        self.stream
            .read_exact(&mut payload)
            .map_err(|error| AdapterError::new(error.to_string()))?;
        if masked {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        Ok((finished, opcode, payload))
    }

    fn capture_payload(&mut self, payload: &[u8]) -> Result<(), AdapterError> {
        let message: Value = serde_json::from_slice(payload)
            .map_err(|error| AdapterError::new(error.to_string()))?;
        capture_notification_into(&mut self.notifications, &message, MAX_PENDING_NOTIFICATIONS);
        Ok(())
    }
}

impl AppServerTransport for DaemonProxyAppServer {
    fn request(&mut self, id: Value, method: &str, params: Value) -> Result<Value, AdapterError> {
        if self.stream.deadline.is_some() {
            self.stream.deadline = Some(Instant::now() + IO_TIMEOUT);
        }
        let payload = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
            .map_err(|error| AdapterError::new(error.to_string()))?;
        self.write_frame(0x1, &payload)?;
        loop {
            let (finished, opcode, payload) = self.read_frame()?;
            match opcode {
                0x0 => {
                    if self.fragment.len().saturating_add(payload.len()) > MAX_FRAME {
                        return Err(AdapterError::new("WebSocket message too large"));
                    }
                    self.fragment.extend_from_slice(&payload);
                    if finished {
                        let message = std::mem::take(&mut self.fragment);
                        if let Some(result) = response_for_bytes(&message, &id)? {
                            return Ok(result);
                        }
                        self.capture_payload(&message)?;
                    }
                }
                0x1 if finished => {
                    if let Some(result) = response_for_bytes(&payload, &id)? {
                        return Ok(result);
                    }
                    self.capture_payload(&payload)?;
                }
                0x1 => {
                    self.fragment.clear();
                    self.fragment.extend_from_slice(&payload);
                }
                0x8 => {
                    return Err(AdapterError::new("Codex App Server closed the connection"));
                }
                0x9 => self.write_frame(0xA, &payload)?,
                _ => {}
            }
        }
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        self.notifications.drain(..).collect()
    }

    fn close(&mut self) {
        let _ = self._proxy.kill();
        let _ = self._proxy.wait();
    }
}

impl Drop for DaemonProxyAppServer {
    fn drop(&mut self) {
        let _ = self._proxy.kill();
        let _ = self._proxy.wait();
    }
}

fn response_for_bytes(payload: &[u8], expected_id: &Value) -> Result<Option<Value>, AdapterError> {
    let message: Value =
        serde_json::from_slice(payload).map_err(|error| AdapterError::new(error.to_string()))?;
    response_result(&message, expected_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn existing_proxy_does_not_start_daemon_and_rejects_bad_home() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-proxy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("proxy");
        let args = dir.join("args");
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\nprintf '%s\n' \"$@\" > '{}'; exit 0\n",
                args.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            DaemonProxyAppServer::connect_existing_with_env(
                &exe,
                &[("CODEX_HOME".into(), "relative".into())]
            )
            .is_err()
        );
        assert!(!args.exists());
        assert!(
            DaemonProxyAppServer::connect_existing_with_env(
                &exe,
                &[("CODEX_HOME".into(), dir.to_string_lossy().into())]
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(&args).unwrap(),
            "app-server\nproxy\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn proxy_handshake_uses_websocket_and_caps_remote_frame() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-proxy-frame-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("proxy");
        std::fs::write(&exe, r#"#!/usr/bin/python3
import sys,hashlib,base64
r=sys.stdin.buffer
headers={}
while True:
 line=r.readline()
 if line in (b'\r\n',b''): break
 if b':' in line:
  k,v=line.split(b':',1);headers[k.lower()]=v.strip()
accept=base64.b64encode(hashlib.sha1(headers[b'sec-websocket-key']+b'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest())
sys.stdout.buffer.write(b'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: '+accept+b'\r\n\r\n');sys.stdout.buffer.flush()
r.read(2)
sys.stdout.buffer.write(bytes([0x82,127])+(8388609).to_bytes(8,'big'));sys.stdout.buffer.flush()
"#).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut proxy = DaemonProxyAppServer::connect_existing_with_env(
            &exe,
            &[("CODEX_HOME".into(), dir.to_string_lossy().into())],
        )
        .unwrap();
        assert!(
            proxy
                .request(json!(1), "test", json!({}))
                .unwrap_err()
                .message
                .contains("frame too large")
        );
        drop(proxy);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn masked_request_roundtrip_partial_frame_and_child_reaped() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("pharos-proxy-roundtrip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("proxy");
        std::fs::write(&exe, r#"#!/usr/bin/python3
import json,sys,time,hashlib,base64
r=sys.stdin.buffer; w=sys.stdout.buffer; headers={}
while True:
 line=r.readline()
 if line in (b'\r\n',b''): break
 if b':' in line:
  k,v=line.split(b':',1);headers[k.lower()]=v.strip()
accept=base64.b64encode(hashlib.sha1(headers[b'sec-websocket-key']+b'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest())
w.write(b'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: '+accept+b'\r\n\r\n');w.flush()
h=r.read(2); n=h[1]&127
if not h[1]&128: sys.exit(3)
if n==126: n=int.from_bytes(r.read(2),'big')
mask=r.read(4); data=r.read(n); obj=json.loads(bytes(x^mask[i%4] for i,x in enumerate(data)))
reply=json.dumps({'id':obj['id'],'result':{'ok':True}}).encode();w.write(bytes([129,len(reply)])+reply);w.flush()
w.write(bytes([129,5])+b'x');w.flush();time.sleep(5)
"#).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let env = [("CODEX_HOME".into(), dir.to_string_lossy().into())];
        let mut proxy =
            DaemonProxyAppServer::connect_existing_with_timeout(&exe, &env, Duration::from_secs(2))
                .unwrap();
        assert_eq!(
            proxy.request(json!(7), "probe", json!({})).unwrap()["ok"],
            true
        );
        proxy.stream.deadline = Some(Instant::now() + Duration::from_millis(50));
        assert!(proxy.read_frame().is_err());
        let pid = proxy._proxy.id() as i32;
        drop(proxy);
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn rejects_wrong_accept_and_times_out_partial_handshake() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-proxy-invalid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("proxy");
        let env = [("CODEX_HOME".into(), dir.to_string_lossy().into())];
        std::fs::write(&exe, "#!/bin/sh\nprintf 'HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\nSec-WebSocket-Accept: wrong\\r\\n\\r\\n'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            DaemonProxyAppServer::connect_existing_with_timeout(
                &exe,
                &env,
                Duration::from_millis(100)
            )
            .is_err()
        );
        std::fs::write(&exe, "#!/bin/sh\nprintf 'HTTP/1.1 101'\nexec sleep 5\n").unwrap();
        let start = Instant::now();
        assert!(
            DaemonProxyAppServer::connect_existing_with_timeout(
                &exe,
                &env,
                Duration::from_millis(50)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn deadline_poll_times_out_without_readable_data() {
        use std::os::unix::net::UnixStream;
        let (reader, _writer) = UnixStream::pair().unwrap();
        let start = Instant::now();
        assert_eq!(
            wait_fd(
                reader.as_raw_fd(),
                libc::POLLIN,
                Some(start + Duration::from_millis(20))
            )
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn matches_only_expected_response_id() {
        assert!(
            response_for_bytes(br#"{"id":"other","result":1}"#, &Value::from("wanted"))
                .unwrap()
                .is_none()
        );
        let result = response_for_bytes(
            br#"{"id":"wanted","result":{"ok":true}}"#,
            &Value::from("wanted"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result["ok"], true);
    }

    #[test]
    fn surfaces_app_server_error_message() {
        let error = response_for_bytes(
            br#"{"id":1,"error":{"code":-1,"message":"not available"}}"#,
            &Value::from(1),
        )
        .unwrap_err();
        assert_eq!(error.message, "not available");
    }

    #[test]
    fn notification_capture_is_bounded_and_excludes_responses() {
        let mut queue = VecDeque::new();
        capture_notification_into(
            &mut queue,
            &json!({"method":"turn/started","params":{"threadId":"t1"}}),
            2,
        );
        capture_notification_into(&mut queue, &json!({"id":1,"result":{}}), 2);
        capture_notification_into(
            &mut queue,
            &json!({"method":"turn/completed","params":{"threadId":"t1"}}),
            2,
        );
        capture_notification_into(
            &mut queue,
            &json!({"method":"thread/status/changed","params":{"threadId":"t1"}}),
            2,
        );
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.front().unwrap()["method"], "turn/completed");
    }
}
