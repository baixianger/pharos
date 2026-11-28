//! Staging-only test helper: forward authenticated loopback HTTP without logging
//! request/response bytes, and withhold one selected upstream response.
//! A test uses the entered channel to SIGKILL its own worker child after the
//! real Server has processed claim/start, then releases the proxy and checks
//! server status + the synthetic provider's independent effect counter.
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct HeldResponseProxy {
    pub base: String,
    pub entered: Receiver<()>,
    pub release: Sender<()>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl HeldResponseProxy {
    pub fn start(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_matching(upstream, target_path, None)
    }
    pub fn start_answer(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_matching(upstream, target_path, Some("answer"))
    }
    fn start_matching(upstream: SocketAddr, target_path: String, action: Option<&'static str>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let base = format!("http://{}/", listener.local_addr()?);
        let (entered_tx, entered) = mpsc::channel();
        let (release, released_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let should_stop = stop.clone();
        let thread = thread::spawn(move || {
            let mut held = false;
            while !should_stop.load(Ordering::Acquire) {
                let (mut client, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => break,
                };
                client.set_read_timeout(Some(Duration::from_secs(5))).ok();
                client.set_write_timeout(Some(Duration::from_secs(5))).ok();
                let Some(request) = read_request(&mut client) else {
                    continue;
                };
                let Some(first_end) = request.windows(2).position(|w| w == b"\r\n") else {
                    continue;
                };
                let first = &request[..first_end];
                let body_matches = action.is_none_or(|expected| {
                    request.windows(4).position(|w| w == b"\r\n\r\n")
                        .and_then(|end| serde_json::from_slice::<serde_json::Value>(&request[end+4..]).ok())
                        .and_then(|value| value.get("action").and_then(|action| action.as_str()).map(|action| action == expected))
                        .unwrap_or(false)
                });
                let should_hold = !held && body_matches && first.split(|b| *b == b' ').nth(1) == Some(target_path.as_bytes());
                let Ok(mut remote) = TcpStream::connect_timeout(&upstream, Duration::from_secs(5))
                else {
                    continue;
                };
                remote.set_read_timeout(Some(Duration::from_secs(5))).ok();
                remote.set_write_timeout(Some(Duration::from_secs(5))).ok();
                // Request was reconstructed with Connection: close, so a complete
                // response is obtained at EOF. Bodies are never printed or saved.
                if remote.write_all(&request).is_err() {
                    continue;
                }
                let mut response = Vec::new();
                if remote.take(65537).read_to_end(&mut response).is_err() || response.len() > 65536
                {
                    continue;
                }
                if should_hold {
                    held = true;
                    if entered_tx.send(()).is_err() {
                        break;
                    }
                    // A failed test cannot keep a detached thread alive forever.
                    if released_rx.recv_timeout(Duration::from_secs(15)).is_err() {
                        break;
                    }
                }
                let _ = client.write_all(&response);
            }
        });
        Ok(Self {
            base,
            entered,
            release,
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for HeldResponseProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.release.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request(client: &mut TcpStream) -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    let mut block = [0; 4096];
    let (end, size) = loop {
        let n = client.read(&mut block).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&block[..n]);
        if raw.len() > 65536 {
            return None;
        }
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = std::str::from_utf8(&raw[..i]).ok()?;
            let size = header
                .lines()
                .skip(1)
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            break (i, size);
        }
    };
    if end + 4 + size > 65536 {
        return None;
    }
    while raw.len() < end + 4 + size {
        let n = client.read(&mut block).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&block[..n]);
        if raw.len() > 65536 {
            return None;
        }
    }
    let header = std::str::from_utf8(&raw[..end]).ok()?;
    let mut rebuilt = Vec::with_capacity(raw.len() + 32);
    for line in header.split("\r\n") {
        if line
            .split_once(':')
            .is_some_and(|(key, _)| key.eq_ignore_ascii_case("connection"))
        {
            continue;
        }
        rebuilt.extend_from_slice(line.as_bytes());
        rebuilt.extend_from_slice(b"\r\n");
    }
    rebuilt.extend_from_slice(b"Connection: close\r\n\r\n");
    rebuilt.extend_from_slice(&raw[end + 4..end + 4 + size]);
    Some(rebuilt)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forwards_other_requests_and_holds_only_selected_response() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = upstream.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = upstream.accept().unwrap();
                let _ = read_request(&mut stream).unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .unwrap();
            }
        });
        let proxy = HeldResponseProxy::start(addr, "/hold".into()).unwrap();
        let addr = proxy
            .base
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let mut control = TcpStream::connect(addr).unwrap();
        control
            .write_all(b"POST /control HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        let mut result = Vec::new();
        control.read_to_end(&mut result).unwrap();
        assert!(result.ends_with(b"{}"));
        let mut selected = TcpStream::connect(addr).unwrap();
        selected
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        selected
            .write_all(b"POST /hold HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        proxy.entered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(selected.read(&mut [0u8; 1]).is_err());
        proxy.release.send(()).unwrap();
        selected
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut result = Vec::new();
        selected.read_to_end(&mut result).unwrap();
        assert!(result.ends_with(b"{}"));
        server.join().unwrap();
    }
    #[test]
    fn truncated_or_invalid_requests_are_never_forwarded() {
        for payload in [
            b"POST /x HTTP/1.1\r\nContent-Length: 4\r\n\r\na".as_slice(),
            b"POST /x HTTP/1.1\r\nBad: \xff\r\n\r\n".as_slice(),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.write_all(payload).unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            server
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            assert!(read_request(&mut server).is_none());
        }
    }
}
