//! Transient, owner-authorized session hint relay. Canonical history is separate.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;

const MAX_WATCHES: usize = 16;
const MAX_FRAME: usize = 64 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(1);
struct Watch { tenant: String, node: String, session: String, next: u64, tx: mpsc::Sender<serde_json::Value> }
#[derive(Default)]
pub(super) struct Events { inner: Mutex<HashMap<String, Watch>> }
impl Events {
    fn add(&self, binding: &NodeBinding, session: &str) -> Option<(String, mpsc::Receiver<serde_json::Value>)> {
        let mut map = self.inner.lock().ok()?;
        if map.values().filter(|w| w.tenant == binding.tenant && w.node == binding.node_id).count() >= MAX_WATCHES { return None; }
        let id = format!("e-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = mpsc::channel(32);
        map.insert(id.clone(), Watch { tenant: binding.tenant.clone(), node: binding.node_id.clone(), session: session.into(), next: 1, tx });
        Some((id, rx))
    }
    fn remove(&self, id: &str) { if let Ok(mut map) = self.inner.lock() { map.remove(id); } }
    pub fn clear_node(&self, tenant: &str, node: &str) {
        if let Ok(mut map) = self.inner.lock() { map.retain(|_, w| w.tenant != tenant || w.node != node); }
    }
    pub fn receive(&self, binding: &NodeBinding, id: &str, session: &str, seq: u64, event: serde_json::Value) -> bool {
        let Ok(mut map) = self.inner.lock() else { return false };
        let Some(w) = map.get_mut(id) else { return false };
        if w.tenant != binding.tenant || w.node != binding.node_id { return false; }
        if w.session != session { map.remove(id); return false; }
        let valid_event = match event.get("eventType").and_then(|v| v.as_str()) {
            Some("sessionResyncRequired") => event.get("sessionId").and_then(|v| v.as_str()) == Some(session),
            Some("sessionUpdated") => event.pointer("/session/sessionId").and_then(|v| v.as_str()) == Some(session),
            Some("turnCompleted" | "turnUpdated") => event.pointer("/turn/sessionId").and_then(|v| v.as_str()) == Some(session),
            _ => false,
        };
        if seq != w.next || !valid_event || serde_json::to_vec(&event).map_or(true, |v| v.len() > MAX_FRAME) || w.tx.try_send({ let mut frame = event; frame["seq"] = json!(seq); frame }).is_err() {
            map.remove(id); return false;
        }
        w.next += 1; true
    }
    pub fn closed(&self, binding: &NodeBinding, id: &str, _session: &str) {
        if let Ok(mut map) = self.inner.lock() {
            if map.get(id).is_some_and(|w| w.tenant == binding.tenant && w.node == binding.node_id) { map.remove(id); }
        }
    }
}

pub(super) async fn events<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(state): State<Arc<StreamState<S,A>>>, Path((tenant,node,session)): Path<(String,String,String)>, headers: HeaderMap, ws: WebSocketUpgrade,
) -> Response {
    if !crate::human_client::origin(&headers, &state.origins) { return error(E::Forbidden); }
    let binding = match node_session_relay::binding(&state, &headers, &tenant, &node, &session).await { Ok(v) => v, Err(e) => return e };
    ws.max_message_size(1024).on_upgrade(move |socket| run(socket, state, binding, session, headers))
}
async fn run<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(mut socket: WebSocket, state: Arc<StreamState<S,A>>, binding: NodeBinding, session: String, headers: HeaderMap) {
    let Some((id, mut rx)) = state.hub.events.add(&binding, &session) else {
        let _ = socket.send(Message::Text(json!({"eventType":"sessionResyncRequired", "sessionId":session, "seq":0}).to_string().into())).await;
        return;
    };
    let generation = state.connections.with_node_generation(&binding.tenant, &binding.node_id, |generation, tx| {
        if !state.hub.session_events_allowed(&binding) { return None; }
        tx.try_send(NodeStreamServerFrame::WatchSessionEvents { subscription_id: id.clone(), session_id: session.clone() }).ok().map(|_| generation)
    }).flatten();
    if generation.is_some() {
        let mut last_seq = 0u64;
        let resync = |seq| json!({"eventType":"sessionResyncRequired", "sessionId":session, "seq":seq});
        if socket.send(Message::Text(resync(0).to_string().into())).await.is_ok() {
            let mut auth = tokio::time::interval(Duration::from_secs(10));
            loop { tokio::select! {
                incoming = socket.recv() => match incoming { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break, _ => {} },
                item = rx.recv() => match item {
                    Some(item) => {
                        let current = tokio::time::timeout(Duration::from_secs(5), node_session_relay::binding(&state, &headers, &binding.tenant, &binding.node_id, &session)).await;
                        if !matches!(current, Ok(Ok(ref b)) if b.principal == binding.principal && b.membership_id == binding.membership_id) || !state.hub.session_events_allowed(&binding) { let _ = socket.send(Message::Text(resync(last_seq.saturating_add(1)).to_string().into())).await; break; }
                        last_seq = item["seq"].as_u64().unwrap_or(last_seq); if socket.send(Message::Text(item.to_string().into())).await.is_err() { break; }
                    },
                    None => { let _ = socket.send(Message::Text(resync(last_seq.saturating_add(1)).to_string().into())).await; break; }
                },
                _ = auth.tick() => {
                    let current = tokio::time::timeout(Duration::from_secs(5), node_session_relay::binding(&state, &headers, &binding.tenant, &binding.node_id, &session)).await;
                    if !matches!(current, Ok(Ok(ref b)) if b.principal == binding.principal && b.membership_id == binding.membership_id) || !state.hub.session_events_allowed(&binding) { let _ = socket.send(Message::Text(resync(last_seq.saturating_add(1)).to_string().into())).await; break; }
                }
            }}
        }
    }
    if generation.is_none() {
        let _ = socket.send(Message::Text(json!({"eventType":"sessionResyncRequired", "sessionId":session, "seq":0}).to_string().into())).await;
    }
    state.hub.events.remove(&id);
    if let Some(generation) = generation { unwatch(&state.connections, &state.hub, &binding, generation, id); }
}
fn unwatch(connections: &MemoryConnectionHub, hub: &NodeStreamHub, binding: &NodeBinding, generation: u64, id: String) {
    let result = connections.with_current_sender(&binding.tenant, &binding.node_id, generation, |tx| {
        tx.try_send(NodeStreamServerFrame::UnwatchSessionEvents { subscription_id: id })
    });
    if matches!(result, Some(Err(_))) {
        connections.unregister_with(&binding.tenant, &binding.node_id, generation, || {
            hub.mark_offline(&binding.tenant, &binding.node_id)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(tenant: &str, node: &str) -> NodeBinding { NodeBinding { tenant: tenant.into(), node_id: node.into(), principal: "p".into(), membership_id: "m".into(), local_node_id: "l".into() } }
    fn hint(session: &str) -> serde_json::Value { json!({"eventType":"sessionResyncRequired","sessionId":session}) }
    #[tokio::test]
    async fn isolation_gap_and_disconnect_force_resync() {
        let events = Events::default(); let owner = binding("t", "n");
        let (id, mut rx) = events.add(&owner, "a").unwrap();
        assert!(!events.receive(&binding("other", "n"), &id, "a", 1, hint("a")));
        assert!(events.receive(&owner, &id, "a", 1, hint("a")));
        assert_eq!(rx.recv().await.unwrap()["seq"], 1);
        assert!(!events.receive(&owner, &id, "a", 3, hint("a")));
        assert!(rx.recv().await.is_none());
        let (id, mut rx) = events.add(&owner, "a").unwrap();
        assert!(!events.receive(&owner, &id, "b", 1, hint("b")));
        assert!(rx.recv().await.is_none());
        let (_, mut rx) = events.add(&owner, "a").unwrap();
        events.clear_node("t", "n"); assert!(rx.recv().await.is_none());
    }
    #[tokio::test]
    async fn turn_updates_preserve_parts_and_enforce_identity_sequence_and_size() {
        let events = Events::default();
        let owner = binding("tenant", "node");
        let update = |session: &str| json!({
            "eventType":"turnUpdated", "turn": {"sessionId": session, "turnId":"turn-1",
                "parts":[{"type":"text", "text":"hello"}, {"type":"tool", "payload":{"answer":42}}]}
        });
        let (id, mut rx) = events.add(&owner, "session").unwrap();
        assert!(!events.receive(&binding("other", "node"), &id, "session", 1, update("session")));
        assert!(!events.receive(&binding("tenant", "other"), &id, "session", 1, update("session")));
        let frame = update("session");
        assert!(events.receive(&owner, &id, "session", 1, frame.clone()));
        let mut expected = frame;
        expected["seq"] = json!(1);
        assert_eq!(rx.recv().await.unwrap(), expected);
        assert!(!events.receive(&owner, &id, "session", 3, update("session")));
        assert!(rx.recv().await.is_none());

        let (id, mut rx) = events.add(&owner, "session").unwrap();
        assert!(!events.receive(&owner, &id, "session", 1, update("other-session")));
        assert!(rx.recv().await.is_none());

        let (id, mut rx) = events.add(&owner, "session").unwrap();
        let mut oversized = update("session");
        oversized["turn"]["parts"][0]["text"] = json!("x".repeat(MAX_FRAME));
        assert!(!events.receive(&owner, &id, "session", 1, oversized));
        assert!(rx.recv().await.is_none());
    }
    #[test]
    fn full_unwatch_queue_fences_only_its_node_generation() {
        let hub = NodeStreamHub::new(); let connections = MemoryConnectionHub::new(); let owner = binding("t", "n");
        let (tx, _rx) = mpsc::channel(1);
        let generation = connections.register_with("t", "n", tx.clone(), || hub.mark_online("t", "n")).unwrap();
        tx.try_send(NodeStreamServerFrame::Ping { ts: 1 }).unwrap();
        unwatch(&connections, &hub, &owner, generation, "e-1".into());
        assert!(!connections.is_online("t", "n"));
        let (tx2, _rx2) = mpsc::channel(1);
        let next = connections.register_with("t", "n", tx2, || hub.mark_online("t", "n")).unwrap();
        unwatch(&connections, &hub, &owner, generation, "e-1".into());
        assert_ne!(generation, next); assert!(connections.is_online("t", "n"));
    }
    #[tokio::test]
    async fn queue_overflow_closes_subscription_and_caps_watches() {
        let events = Events::default(); let owner = binding("t", "n");
        let (id, mut rx) = events.add(&owner, "a").unwrap();
        for seq in 1..=32 { assert!(events.receive(&owner, &id, "a", seq, hint("a"))); }
        assert!(!events.receive(&owner, &id, "a", 33, hint("a")));
        for _ in 0..32 { assert!(rx.recv().await.is_some()); }
        assert!(rx.recv().await.is_none());
        let mut receivers = vec![];
        for _ in 0..MAX_WATCHES { receivers.push(events.add(&owner, "a").unwrap()); }
        assert!(events.add(&owner, "a").is_none());
    }
}
