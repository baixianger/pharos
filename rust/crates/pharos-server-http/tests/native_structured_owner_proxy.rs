//! Staging-only test helper: forward authenticated loopback HTTP without logging
//! request/response bytes, and withhold one selected upstream response.
//! It can pause the owner answer before forwarding or drop its complete response.
//! This demonstrates no race between the Node core guards.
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

pub struct OwnerProxy {
    pub base: String,
    pub entered: Receiver<()>,
    pub release: Sender<()>,
    pub forwarded_status: Receiver<u16>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl OwnerProxy {
    pub fn start(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_matching(upstream, target_path, None)
    }
    pub fn start_answer(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_matching(upstream, target_path, Some("answer"))
    }
    pub fn start_held_request(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_mode(upstream, target_path, Some("answer"), true, false, false)
    }
    pub fn start_drop_response(upstream: SocketAddr, target_path: String) -> std::io::Result<Self> {
        Self::start_mode(upstream, target_path, Some("answer"), false, true, false)
    }
    pub fn start_observed(upstream: SocketAddr) -> std::io::Result<Self> {
        Self::start_mode(upstream, String::new(), None, false, false, true)
    }
    fn start_matching(
        upstream: SocketAddr,
        target_path: String,
        action: Option<&'static str>,
    ) -> std::io::Result<Self> {
        Self::start_mode(upstream, target_path, action, false, false, false)
    }
    fn start_mode(
        upstream: SocketAddr,
        target_path: String,
        action: Option<&'static str>,
        hold_request: bool,
        drop_response: bool,
        observe: bool,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let base = format!("http://{}/", listener.local_addr()?);
        let (entered_tx, entered) = mpsc::channel();
        let (release, released_rx) = mpsc::channel();
        let (status_tx, forwarded_status) = mpsc::channel();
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
                if prepare_client(&client).is_err() { continue; }
                let Some(request) = read_request(&mut client) else {
                    if observe { eprintln!("fixture_owner_transport=request_read_failed"); }
                    continue;
                };
                let Some(first_end) = request.windows(2).position(|w| w == b"\r\n") else {
                    continue;
                };
                let first = &request[..first_end];
                let endpoint = match first.split(|b| *b == b' ').nth(1) {
                    Some(b"/api/v1/node/hitl/bridge") => "owner_bridge",
                    _ => "other",
                };
                let body_matches = action.is_none_or(|expected| {
                    request
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .and_then(|end| {
                            serde_json::from_slice::<serde_json::Value>(&request[end + 4..]).ok()
                        })
                        .and_then(|value| {
                            value
                                .get("action")
                                .and_then(|action| action.as_str())
                                .map(|action| action == expected)
                        })
                        .unwrap_or(false)
                });
                let should_hold = !held
                    && body_matches
                    && first.split(|b| *b == b' ').nth(1) == Some(target_path.as_bytes());
                if should_hold && hold_request {
                    held = true;
                    if entered_tx.send(()).is_err()
                        || released_rx.recv_timeout(Duration::from_secs(15)).is_err()
                    {
                        break;
                    }
                }
                let Ok(mut remote) = TcpStream::connect_timeout(&upstream, Duration::from_secs(5))
                else {
                    if observe { eprintln!("fixture_owner_transport=upstream_connect_failed"); }
                    continue;
                };
                remote.set_read_timeout(Some(Duration::from_secs(5))).ok();
                remote.set_write_timeout(Some(Duration::from_secs(5))).ok();
                // Request was reconstructed with Connection: close, so a complete
                // response is obtained at EOF. Bodies are never printed or saved.
                if remote.write_all(&request).is_err() {
                    if observe { eprintln!("fixture_owner_transport=upstream_write_failed"); }
                    continue;
                }
                let mut response = Vec::new();
                if remote.take(65537).read_to_end(&mut response).is_err() || response.len() > 65536
                {
                    if observe { eprintln!("fixture_owner_transport=upstream_read_failed"); }
                    continue;
                }
                if observe {
                    let code = framed_response(&response).map(|(code, _)| code).unwrap_or(0);
                    eprintln!("fixture_owner_http endpoint={endpoint} status={code}");
                }
                if should_hold {
                    let code = if drop_response {
                        acknowledged_response(&response)
                    } else {
                        framed_response(&response).map(|(code, _)| code)
                    };
                    let _ = status_tx.send(code.unwrap_or(0));
                }
                if should_hold && !hold_request {
                    held = true;
                    if entered_tx.send(()).is_err() {
                        break;
                    }
                    if drop_response {
                        continue;
                    }
                    // A failed test cannot keep a detached thread alive forever.
                    if released_rx.recv_timeout(Duration::from_secs(15)).is_err() {
                        break;
                    }
                }
                if client.write_all(&response).is_err() && observe { eprintln!("fixture_owner_transport=client_write_failed"); }
            }
        });
        Ok(Self {
            base,
            entered,
            release,
            forwarded_status,
            stop,
            thread: Some(thread),
        })
    }
}

fn prepare_client(client: &TcpStream) -> std::io::Result<()> {
    // macOS may inherit O_NONBLOCK from the listener; read timeouts do not clear it.
    client.set_nonblocking(false)?;
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.set_write_timeout(Some(Duration::from_secs(5)))
}
impl Drop for OwnerProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.release.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Accept a complete length-delimited response, or a complete chunked body.
// Reject ambiguous framing, truncation, extra bytes, and chunk trailers.
fn framed_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = header.split("\r\n");
    let code = lines
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return None;
            }
            length = Some(value.trim().parse::<usize>().ok()?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        }
    }
    let body = &raw[end + 4..];
    if chunked {
        if length.is_some() {
            return None;
        }
        let mut offset = 0;
        let mut decoded = Vec::new();
        loop {
            let line_end = body.get(offset..)?.windows(2).position(|w| w == b"\r\n")? + offset;
            let size = usize::from_str_radix(
                std::str::from_utf8(&body[offset..line_end])
                    .ok()?
                    .split(';')
                    .next()?,
                16,
            )
            .ok()?;
            offset = line_end.checked_add(2)?;
            if size == 0 {
                if body.get(offset..)? != b"\r\n" {
                    return None;
                }
                return Some((code, decoded));
            }
            let next = offset.checked_add(size)?;
            decoded.extend_from_slice(body.get(offset..next)?);
            if body.get(next..next.checked_add(2)?)? != b"\r\n" {
                return None;
            }
            offset = next + 2;
        }
    }
    if length? != body.len() {
        return None;
    }
    Some((code, body.to_vec()))
}

fn acknowledged_response(raw: &[u8]) -> Option<u16> {
    let (code, body) = framed_response(raw)?;
    if code != 200
        || serde_json::from_slice::<serde_json::Value>(&body)
            .ok()?
            .get("status")?
            .as_str()?
            != "acknowledged"
    {
        return None;
    }
    Some(code)
}

// Called by the exact joint test too: its filter must not skip instrument controls.
pub fn assert_framing_controls() {
    let body = r#"{"status":"acknowledged"}"#;
    let length = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let chunk = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:X}\r\n{}\r\n0\r\n\r\n",
        body.len(),
        body
    );
    assert_eq!(acknowledged_response(length.as_bytes()), Some(200));
    assert_eq!(acknowledged_response(chunk.as_bytes()), Some(200));
    assert!(framed_response(&length.as_bytes()[..length.len() - 1]).is_none());
    assert!(framed_response(&chunk.as_bytes()[..chunk.len() - 1]).is_none());
    assert!(
        framed_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}")
            .is_none()
    );
    assert!(framed_response(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{}").is_none());
    assert!(
        framed_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}"
        )
        .is_none()
    );
    assert!(acknowledged_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").is_none());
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
    fn accepted_client_waits_for_delayed_header_and_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let (mut accepted, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => thread::yield_now(),
                Err(error) => panic!("accept failed: {error}"),
            }
        };
        prepare_client(&accepted).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            started_tx.send(()).unwrap();
            result_tx.send(read_request(&mut accepted)).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(result_rx.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout)));
        client.write_all(b"POST /fixture HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n").unwrap();
        assert!(matches!(result_rx.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout)));
        client.write_all(b"{}").unwrap();
        assert!(result_rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap().ends_with(b"{}"));
        worker.join().unwrap();
    }
    #[test]
    fn response_framing_controls() {
        assert_framing_controls();
    }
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
        let proxy = OwnerProxy::start(addr, "/hold".into()).unwrap();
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
    fn observed_proxy_forwards_error_without_holding() {
        let upstream=TcpListener::bind("127.0.0.1:0").unwrap();
        let address=upstream.local_addr().unwrap();
        let server=thread::spawn(move || {
            let (mut stream,_)=upstream.accept().unwrap();
            let request=read_request(&mut stream).unwrap();
            assert!(request.starts_with(b"POST /api/v1/node/hitl/bridge "));
            stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
        });
        let proxy=OwnerProxy::start_observed(address).unwrap();
        let addr=proxy.base.trim_start_matches("http://").trim_end_matches('/');
        let mut client=TcpStream::connect(addr).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.write_all(b"POST /api/v1/node/hitl/bridge HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n").unwrap();
        let mut result=Vec::new();client.read_to_end(&mut result).unwrap();
        assert_eq!(framed_response(&result).unwrap().0,403);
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
