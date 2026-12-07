//! Bounded, read-only session event subscriptions. History remains authoritative.
use std::{io::{Read, Write}, net::{TcpStream, ToSocketAddrs}, path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc::{self, Receiver, TryRecvError}}, time::Duration};
use serde_json::Value;
use tungstenite::{client::IntoClientRequest, Message};
use url::Url;

const MAX_FRAME: usize = 512 * 1024;
static WORKERS: AtomicUsize = AtomicUsize::new(0);
trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target { pub generation: u64, pub session: String, pub route: Route }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route { Local, Remote { node: String, tenant: String } }
#[derive(Clone)]
pub(crate) struct RemoteAuth { pub base: Url, pub origin: Url, pub session_file: PathBuf }
pub(crate) enum Update { Event(Value), Resync, AccessDenied }
pub(crate) struct Stream { stop: Arc<AtomicBool>, denied: Arc<AtomicBool>, rx: Receiver<Update> }
impl Stream {
    pub(crate) fn start(target: Target, remote: Option<RemoteAuth>, token_file: PathBuf) -> Option<Self> {
        WORKERS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < 2).then_some(n + 1)).ok()?;
        let stop = Arc::new(AtomicBool::new(false)); let flag = stop.clone();
        let denied = Arc::new(AtomicBool::new(false)); let worker_denied = denied.clone();
        let (tx, rx) = mpsc::sync_channel(32); let owned = target.clone();
        let spawned = std::thread::Builder::new().name("pharos-session-events".into()).spawn(move || {
            struct Permit;
            impl Drop for Permit { fn drop(&mut self) { WORKERS.fetch_sub(1, Ordering::AcqRel); } }
            let _permit = Permit;
            let _ = run(&owned, remote, token_file, &flag, &worker_denied, &tx);
            if !worker_denied.load(Ordering::Acquire) { let _ = tx.try_send(Update::Resync); }
        });
        if spawned.is_err() { WORKERS.fetch_sub(1, Ordering::AcqRel); return None; }
        Some(Self { stop, denied, rx })
    }
    pub(crate) fn poll(&self) -> Result<Option<Update>, ()> { if self.denied.swap(false, Ordering::AcqRel) { return Ok(Some(Update::AccessDenied)); } match self.rx.try_recv() { Ok(v) => Ok(Some(v)), Err(TryRecvError::Empty) => Ok(None), Err(TryRecvError::Disconnected) => Err(()) } }
}
impl Drop for Stream { fn drop(&mut self) { self.stop.store(true, Ordering::Release); } }

fn run(target: &Target, remote: Option<RemoteAuth>, token_file: PathBuf, stop: &AtomicBool, denied: &AtomicBool, tx: &mpsc::SyncSender<Update>) -> Result<(), ()> {
    let (mut url, auth, origin, sequenced) = match &target.route {
        Route::Local => {
            let url = Url::parse("http://127.0.0.1:18790").map_err(|_| ())?;
            let token = crate::chat_commands::token_file(token_file.to_str().ok_or(())?).map_err(|_| ())?;
            (url, format!("Bearer {token}"), None, false)
        }
        Route::Remote { node, tenant } => {
            let r = remote.ok_or(())?;
            let base = crate::tenant_commands::validated_url(r.base.as_str(), false).map_err(|_| ())?;
            let origin = crate::tenant_commands::validated_url(r.origin.as_str(), true).map_err(|_| ())?;
            let cookie = crate::tenant_commands::read_session(&r.session_file, &base, &origin).map_err(|_| ())?;
            let url = crate::tenant_commands::endpoint(&base, &["api", "v1", "tenants", tenant, "nodes", node, "sessions", &target.session, "events"]).map_err(|_| ())?;
            (url, cookie, Some(origin), true)
        }
    };
    if matches!(target.route, Route::Local) { url.path_segments_mut().map_err(|_| ())?.pop_if_empty().extend(["api", "v1", "sessions", &target.session, "events"]); }
    let scheme = match url.scheme() { "http" => "ws", "https" => "wss", _ => return Err(()) };
    url.set_scheme(scheme).map_err(|_| ())?;
    let host = url.host_str().ok_or(())?.trim_matches(['[', ']']).to_owned();
    let port = url.port_or_known_default().ok_or(())?;
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|_| ())?.next().ok_or(())?;
    if matches!(target.route, Route::Local) && !addr.ip().is_loopback() { return Err(()); }
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| ())?;
    tcp.set_read_timeout(Some(Duration::from_millis(250))).map_err(|_| ())?;
    tcp.set_write_timeout(Some(Duration::from_secs(3))).map_err(|_| ())?;
    let io: Box<dyn Transport> = if scheme == "wss" {
        let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider)).with_safe_default_protocol_versions().map_err(|_| ())?.with_root_certificates(roots).with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host).map_err(|_| ())?;
        Box::new(rustls::StreamOwned::new(rustls::ClientConnection::new(Arc::new(config), name).map_err(|_| ())?, tcp))
    } else { Box::new(tcp) };
    let mut request = url.as_str().into_client_request().map_err(|_| ())?;
    let header = auth_header(sequenced, &auth);
    request.headers_mut().insert(header, auth.parse().map_err(|_| ())?);
    if let Some(origin) = origin { request.headers_mut().insert("Origin", origin.origin().ascii_serialization().parse().map_err(|_| ())?); }
    let config = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(MAX_FRAME)).max_frame_size(Some(MAX_FRAME));
    let (mut ws, _) = tungstenite::client::client_with_config(request, io, Some(config)).map_err(|error| { if matches!(&error, tungstenite::HandshakeError::Failure(inner) if denied_handshake(inner)) { denied.store(true, Ordering::Release); } })?;
    let mut last: Option<u64> = None;
    while !stop.load(Ordering::Acquire) {
        match ws.read() {
            Ok(Message::Text(text)) => {
                let v: Value = serde_json::from_str(&text).map_err(|_| ())?;
                if !valid_event(&v, &target.session, sequenced, &mut last) { let _ = tx.try_send(Update::Resync); return Err(()); }
                let update = if v["eventType"] == "sessionResyncRequired" { Update::Resync } else { Update::Event(v) };
                tx.try_send(update).map_err(|_| ())?;
            }
            Ok(Message::Close(_)) => return Err(()),
            Ok(_) => {},
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {},
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

fn auth_header(remote: bool, auth: &str) -> &'static str { if !remote || auth.starts_with("Bearer ") { "Authorization" } else { "Cookie" } }
fn denied_handshake(error: &tungstenite::Error) -> bool { matches!(error, tungstenite::Error::Http(response) if matches!(response.status().as_u16(), 401 | 403)) }

fn valid_event(value: &Value, expected: &str, sequenced: bool, last: &mut Option<u64>) -> bool {
    let next = if sequenced {
        let Some(seq) = value["seq"].as_u64() else { return false };
        if last.map_or(seq != 0, |prev| prev.checked_add(1) != Some(seq)) { return false; }
        Some(seq)
    } else { None };
    let session = match value["eventType"].as_str() {
        Some("sessionResyncRequired") => value["sessionId"].as_str(),
        Some("turnUpdated" | "turnCompleted") => value["turn"]["sessionId"].as_str(),
        Some("sessionUpdated") => value["session"]["sessionId"].as_str(),
        _ => return false,
    };
    if session != Some(expected) { return false; }
    if sequenced { *last = next; }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn real_handshake_denials_and_remote_auth_header() {
        use std::{io::{Read, Write}, net::TcpListener};
        for (status, auth, expected) in [(401, "Bearer synthetic-test", "authorization"), (403, "sid=synthetic-test", "cookie")] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut request = Vec::new(); let mut bytes = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") { let n = tcp.read(&mut bytes).unwrap(); assert!(n > 0); request.extend_from_slice(&bytes[..n]); }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert!(request.lines().any(|line| line.starts_with(&format!("{expected}: "))));
                let unexpected = if expected == "cookie" { "authorization:" } else { "cookie:" };
                assert!(!request.lines().any(|line| line.starts_with(unexpected)));
                write!(tcp, "HTTP/1.1 {status} denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            });
            let url = format!("ws://{addr}/events");
            let mut request = url.as_str().into_client_request().unwrap();
            request.headers_mut().insert(auth_header(true, auth), auth.parse().unwrap());
            let tcp = TcpStream::connect(addr).unwrap();
            let error = tungstenite::client::client_with_config(request, tcp, None).unwrap_err();
            assert!(matches!(error, tungstenite::HandshakeError::Failure(ref inner) if denied_handshake(inner)));
            server.join().unwrap();
        }
    }

    #[test]
    fn remote_sequence_and_session_are_checked_before_acceptance() {
        let mut seq = None;
        assert!(valid_event(&json!({"eventType":"sessionResyncRequired","sessionId":"s","seq":0}), "s", true, &mut seq));
        assert!(valid_event(&json!({"eventType":"turnUpdated","turn":{"sessionId":"s"},"seq":1}), "s", true, &mut seq));
        assert!(!valid_event(&json!({"eventType":"turnCompleted","turn":{"sessionId":"other"},"seq":2}), "s", true, &mut seq));
        assert_eq!(seq, Some(1));
        assert!(!valid_event(&json!({"eventType":"turnCompleted","turn":{"sessionId":"s"},"seq":3}), "s", true, &mut seq));
        assert_eq!(seq, Some(1));
    }
}
