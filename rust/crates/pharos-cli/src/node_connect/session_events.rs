//! Bounded, transient owner event subscriptions. History remains authoritative.
use super::*;
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc::SyncSender, Arc};
use tungstenite::{client::IntoClientRequest, Message};

const MAX_WATCHES: usize = 16;
const MAX_EVENT: usize = 64 * 1024;

pub(super) struct Watches {
    active: HashMap<String, Arc<AtomicBool>>,
    sender: SyncSender<NodeStreamClientFrame>,
}
impl Watches {
    pub fn new(sender: SyncSender<NodeStreamClientFrame>) -> Self { Self { active: HashMap::new(), sender } }
    pub fn unwatch(&mut self, id: &str) { if let Some(flag) = self.active.remove(id) { flag.store(false, Ordering::Release); } }
    pub fn clear(&mut self) { for (_, flag) in self.active.drain() { flag.store(false, Ordering::Release); } }
    pub fn watch(&mut self, id: String, session: String, owner: Option<OwnerEndpoint>, policy_file: PathBuf) -> Option<NodeStreamClientFrame> {
        self.active.retain(|_, f| f.load(Ordering::Acquire));
        let valid = |v: &str| !v.is_empty() && v.len() <= 128 && v.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c));
        let valid_session = !session.is_empty() && session.len() <= 128 && session != "." && session != ".." && !session.chars().any(|c| c.is_control() || matches!(c, '/' | '\\'));
        if !valid(&id) || !valid_session || self.active.len() >= MAX_WATCHES || self.active.contains_key(&id) || owner.is_none() {
            return Some(NodeStreamClientFrame::SessionEventClosed { subscription_id: id, session_id: session, reason: "unavailable".into() });
        }
        let flag = Arc::new(AtomicBool::new(true)); self.active.insert(id.clone(), flag.clone());
        let sender = self.sender.clone(); let owner = owner.unwrap();
        std::thread::spawn(move || {
            let result = run(&id, &session, &owner, &policy_file, &flag, &sender);
            flag.store(false, Ordering::Release);
            let _ = sender.send(NodeStreamClientFrame::SessionEventClosed { subscription_id: id, session_id: session, reason: result.err().unwrap_or("closed").into() });
        });
        None
    }
}
impl Drop for Watches { fn drop(&mut self) { self.clear(); } }

fn run(id: &str, session: &str, owner: &OwnerEndpoint, policy: &Path, flag: &AtomicBool, sender: &SyncSender<NodeStreamClientFrame>) -> Result<(), &'static str> {
    let allowed = || load_or_default_policy(policy).is_ok_and(|p| p.allows(Capability::SessionChat));
    if !allowed() { return Err("capability_disabled"); }
    let token_raw = private_read(&owner.token_file, true).map_err(|_| "authentication")?;
    let token = std::str::from_utf8(&token_raw).map_err(|_| "authentication")?.trim();
    if token.is_empty() || token.contains(['\r','\n']) { return Err("authentication"); }
    let mut url = owner.base.clone();
    url.path_segments_mut().map_err(|_| "owner_url")?.pop_if_empty().extend(["api", "v1", "sessions", session, "events"]);
    url.set_scheme("ws").map_err(|_| "owner_url")?;
    let host = url.host_str().ok_or("owner_url")?;
    let port = url.port_or_known_default().ok_or("owner_url")?;
    let addr = (host.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|_| "owner_unavailable")?.find(|a| a.ip().is_loopback()).ok_or("owner_url")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| "owner_unavailable")?;
    tcp.set_read_timeout(Some(Duration::from_millis(250))).map_err(|_| "owner_unavailable")?;
    tcp.set_write_timeout(Some(Duration::from_secs(3))).map_err(|_| "owner_unavailable")?;
    let mut request = url.as_str().into_client_request().map_err(|_| "owner_url")?;
    request.headers_mut().insert("Authorization", format!("Bearer {token}").parse().map_err(|_| "authentication")?);
    let config = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(MAX_EVENT)).max_frame_size(Some(MAX_EVENT));
    let (mut socket, _) = tungstenite::client::client_with_config(request, tcp, Some(config)).map_err(|_| "owner_unavailable")?;
    let mut seq = 0u64;
    while flag.load(Ordering::Acquire) {
        if !allowed() { return Err("capability_disabled"); }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let event: Value = serde_json::from_str(&text).map_err(|_| "invalid_event")?;
                if !matches_session(&event, session) { return Err("invalid_event"); }
                seq = seq.checked_add(1).ok_or("sequence_exhausted")?;
                if sender.send(NodeStreamClientFrame::SessionEvent { subscription_id: id.into(), session_id: session.into(), seq, event }).is_err() { return Ok(()); }
            }
            Ok(Message::Close(_)) => return Err("owner_disconnected"),
            Ok(_) => {},
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {},
            Err(_) => return Err("owner_disconnected"),
        }
    }
    Ok(())
}
fn matches_session(event: &Value, id: &str) -> bool {
    match event.get("eventType").and_then(Value::as_str) {
        Some("sessionResyncRequired") => event.get("sessionId").and_then(Value::as_str) == Some(id),
        Some("sessionUpdated") => event.pointer("/session/sessionId").and_then(Value::as_str) == Some(id),
        Some("turnUpdated" | "turnCompleted") => event.pointer("/turn/sessionId").and_then(Value::as_str) == Some(id),
        _ => false,
    }
}
#[cfg(test)] mod tests { use super::*; #[test] fn rejects_cross_session_events() { assert!(matches_session(&json!({"eventType":"sessionResyncRequired","sessionId":"a"}), "a")); assert!(!matches_session(&json!({"eventType":"sessionUpdated","session":{"sessionId":"b"}}), "a")); } }

#[cfg(test)]
mod websocket_tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn relays_real_owner_websocket_and_stops_on_close() {
        let temp = tempfile::tempdir().unwrap();
        let token = temp.path().join("token");
        pharos_platform::create_private_file(&token).unwrap().write_all(b"synthetic-owner-token").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept_hdr(tcp, |req: &tungstenite::handshake::server::Request, response: tungstenite::handshake::server::Response| {
                assert_eq!(req.uri().path(), "/api/v1/sessions/s/events");
                assert_eq!(req.headers()["authorization"], "Bearer synthetic-owner-token"); Ok(response)
            }).unwrap();
            socket.send(Message::Text(json!({"eventType":"sessionResyncRequired","sessionId":"s"}).to_string().into())).unwrap();
            socket.send(Message::Text(json!({"eventType":"turnUpdated","turn":{"sessionId":"s"}}).to_string().into())).unwrap();
            socket.send(Message::Text(json!({"eventType":"turnCompleted","turn":{"sessionId":"s"}}).to_string().into())).unwrap();
            socket.send(Message::Text(json!({"eventType":"turnUpdated","turn":{"sessionId":"other"}}).to_string().into())).unwrap();
        });
        let owner = OwnerEndpoint { base: Url::parse(&format!("http://{addr}")).unwrap(), token_file: token };
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        assert_eq!(run("e-1", "s", &owner, &temp.path().join("missing-policy"), &AtomicBool::new(true), &tx), Err("invalid_event"));
        let frames: Vec<_> = rx.try_iter().collect();
        assert!(matches!(&frames[..], [NodeStreamClientFrame::SessionEvent { seq: 1, .. }, NodeStreamClientFrame::SessionEvent { seq: 2, .. }, NodeStreamClientFrame::SessionEvent { seq: 3, .. }]));
        assert!(matches!(&frames[1], NodeStreamClientFrame::SessionEvent { event, .. } if event["eventType"] == "turnUpdated"));
        assert!(matches!(&frames[2], NodeStreamClientFrame::SessionEvent { event, .. } if event["eventType"] == "turnCompleted"));
        server.join().unwrap();
    }

    #[test]
    fn oversized_owner_event_closes_without_forwarding() {
        let temp = tempfile::tempdir().unwrap();
        let token = temp.path().join("token");
        pharos_platform::create_private_file(&token).unwrap().write_all(b"synthetic-owner-token").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(tcp).unwrap();
            let event = json!({"eventType":"turnUpdated", "turn":{"sessionId":"s", "content":"x".repeat(MAX_EVENT)}});
            socket.send(Message::Text(event.to_string().into())).unwrap();
        });
        let owner = OwnerEndpoint { base: Url::parse(&format!("http://{addr}")).unwrap(), token_file: token };
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        assert_eq!(run("e-1", "s", &owner, &temp.path().join("missing-policy"), &AtomicBool::new(true), &tx), Err("owner_disconnected"));
        assert!(rx.try_iter().next().is_none());
        server.join().unwrap();
    }
}
