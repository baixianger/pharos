//! Connection management separated from business logic (ADR-0024).
//!
//! Business code talks to [`ConnectionHub`] / [`InboundHandler`] only — never to
//! WebSocket types. Heartbeat interval is advertised in Welcome and enforced by
//! the socket task (axum/tungstenite do not auto-generate server pings).
use pharos_protocol::node_stream::{NodeStreamClientFrame, NodeStreamServerFrame};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

/// Default heartbeat for Node streams (within the 30–60s NOW band).
pub const DEFAULT_HEARTBEAT_INTERVAL_MS: u64 = 45_000;
/// Maximum queued outbound frames for one connected Node.
pub const NODE_OUTBOUND_CAPACITY: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresenceEvent {
    Online { tenant: String, node_id: String },
    Offline { tenant: String, node_id: String },
}

#[derive(Debug, Clone)]
pub struct InboundNodeFrame {
    pub tenant: String,
    pub node_id: String,
    pub frame: NodeStreamClientFrame,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionError {
    NodeOffline,
    Closed,
    Full,
}

/// Outbound + presence + inbound queue. No sockets here.
pub trait ConnectionHub: Send + Sync {
    fn register_node(
        &self,
        tenant: &str,
        node_id: &str,
        outbound: mpsc::Sender<NodeStreamServerFrame>,
    ) -> Result<u64, ConnectionError>;

    fn unregister_node(&self, tenant: &str, node_id: &str, generation: u64) -> bool;

    fn send_to_node(
        &self,
        tenant: &str,
        node_id: &str,
        frame: NodeStreamServerFrame,
    ) -> Result<(), ConnectionError>;

    fn broadcast_tenant(
        &self,
        tenant: &str,
        frame: NodeStreamServerFrame,
    ) -> Result<(), ConnectionError>;

    fn push_presence(&self, event: PresenceEvent);

    fn drain_presence(&self) -> Vec<PresenceEvent>;

    fn push_inbound(&self, frame: InboundNodeFrame);

    fn drain_inbound(&self) -> Vec<InboundNodeFrame>;

    fn is_online(&self, tenant: &str, node_id: &str) -> bool;
}

/// Business-side sink for frames already accepted by the connection layer.
pub trait InboundHandler: Send + Sync {
    fn on_inbound(&self, frame: &InboundNodeFrame) -> bool;
    fn on_presence(&self, event: &PresenceEvent);
}

#[derive(Default)]
struct HubInner {
    outbound: HashMap<(String, String), (u64, mpsc::Sender<NodeStreamServerFrame>)>,
    next_generation: u64,
    online: HashSet<(String, String)>,
    presence: VecDeque<PresenceEvent>,
    inbound: VecDeque<InboundNodeFrame>,
}

/// In-process hub for today's single-VPS Server.
#[derive(Clone, Default)]
pub struct MemoryConnectionHub {
    inner: Arc<Mutex<HubInner>>,
}

impl MemoryConnectionHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_with(
        &self,
        tenant: &str,
        node_id: &str,
        outbound: mpsc::Sender<NodeStreamServerFrame>,
        f: impl FnOnce(),
    ) -> Option<u64> {
        let mut g = self.inner.lock().ok()?;
        let key = Self::key(tenant, node_id);
        g.next_generation = g.next_generation.wrapping_add(1).max(1);
        let generation = g.next_generation;
        g.outbound.insert(key.clone(), (generation, outbound));
        g.online.insert(key);
        f();
        Some(generation)
    }

    pub fn with_current<T>(
        &self,
        tenant: &str,
        node_id: &str,
        generation: u64,
        f: impl FnOnce() -> T,
    ) -> Option<T> {
        let g = self.inner.lock().ok()?;
        let (current, _) = g.outbound.get(&Self::key(tenant, node_id))?;
        if *current != generation {
            return None;
        }
        Some(f())
    }

    /// Run a synchronous dispatch check while the selected connection cannot be replaced.
    pub fn with_node<T>(
        &self,
        tenant: &str,
        node_id: &str,
        f: impl FnOnce(&mpsc::Sender<NodeStreamServerFrame>) -> T,
    ) -> Option<T> {
        let g = self.inner.lock().ok()?;
        let (_, sender) = g.outbound.get(&Self::key(tenant, node_id))?;
        Some(f(sender))
    }

    /// Obtain the generation together with a nonblocking enqueue while fencing replacement.
    pub fn with_node_generation<T>(&self, tenant: &str, node_id: &str,
        f: impl FnOnce(u64, &mpsc::Sender<NodeStreamServerFrame>) -> T) -> Option<T> {
        let g = self.inner.lock().ok()?;
        let (generation, sender) = g.outbound.get(&Self::key(tenant, node_id))?;
        Some(f(*generation, sender))
    }

    pub fn with_current_sender<T>(&self, tenant: &str, node_id: &str, generation: u64,
        f: impl FnOnce(&mpsc::Sender<NodeStreamServerFrame>) -> T) -> Option<T> {
        let g = self.inner.lock().ok()?;
        let (current, sender) = g.outbound.get(&Self::key(tenant, node_id))?;
        if *current != generation { return None; }
        Some(f(sender))
    }

    pub fn unregister_with(
        &self,
        tenant: &str,
        node_id: &str,
        generation: u64,
        f: impl FnOnce(),
    ) -> bool {
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        let key = Self::key(tenant, node_id);
        if !matches!(g.outbound.get(&key), Some((current, _)) if *current == generation) {
            return false;
        }
        g.outbound.remove(&key);
        g.online.remove(&key);
        f();
        true
    }

    pub fn revoke_with(&self, tenant: &str, node_id: &str, f: impl FnOnce()) {
        if let Ok(mut g) = self.inner.lock() {
            let key = Self::key(tenant, node_id);
            g.outbound.remove(&key);
            g.online.remove(&key);
            f();
        }
    }

    fn key(tenant: &str, node_id: &str) -> (String, String) {
        (tenant.to_owned(), node_id.to_owned())
    }
}

impl ConnectionHub for MemoryConnectionHub {
    fn register_node(
        &self,
        tenant: &str,
        node_id: &str,
        outbound: mpsc::Sender<NodeStreamServerFrame>,
    ) -> Result<u64, ConnectionError> {
        let Ok(mut g) = self.inner.lock() else {
            return Err(ConnectionError::Closed);
        };
        let key = Self::key(tenant, node_id);
        g.next_generation = g.next_generation.wrapping_add(1).max(1);
        let generation = g.next_generation;
        g.outbound.insert(key.clone(), (generation, outbound));
        g.online.insert(key.clone());
        g.presence.push_back(PresenceEvent::Online {
            tenant: key.0,
            node_id: key.1,
        });
        Ok(generation)
    }

    fn unregister_node(&self, tenant: &str, node_id: &str, generation: u64) -> bool {
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        let key = Self::key(tenant, node_id);
        if !matches!(g.outbound.get(&key), Some((current, _)) if *current == generation) {
            return false;
        }
        g.outbound.remove(&key);
        if g.online.remove(&key) {
            g.presence.push_back(PresenceEvent::Offline {
                tenant: key.0,
                node_id: key.1,
            });
        }
        true
    }

    fn send_to_node(
        &self,
        tenant: &str,
        node_id: &str,
        frame: NodeStreamServerFrame,
    ) -> Result<(), ConnectionError> {
        let Ok(g) = self.inner.lock() else {
            return Err(ConnectionError::Closed);
        };
        let Some((_, tx)) = g.outbound.get(&(tenant.to_owned(), node_id.to_owned())) else {
            return Err(ConnectionError::NodeOffline);
        };
        tx.try_send(frame).map_err(|e| match e { mpsc::error::TrySendError::Full(_) => ConnectionError::Full, mpsc::error::TrySendError::Closed(_) => ConnectionError::Closed })
    }

    fn broadcast_tenant(
        &self,
        tenant: &str,
        frame: NodeStreamServerFrame,
    ) -> Result<(), ConnectionError> {
        let Ok(g) = self.inner.lock() else {
            return Err(ConnectionError::Closed);
        };
        let mut any = false;
        let mut failure = None;
        for ((t, _), (_, tx)) in &g.outbound {
            if t == tenant {
                any = true;
                if let Err(e) = tx.try_send(frame.clone()) {
                    failure = Some(match e { mpsc::error::TrySendError::Full(_) => ConnectionError::Full, mpsc::error::TrySendError::Closed(_) => ConnectionError::Closed });
                }
            }
        }
        if !any {
            return Err(ConnectionError::NodeOffline);
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(())
    }

    fn push_presence(&self, event: PresenceEvent) {
        if let Ok(mut g) = self.inner.lock() {
            g.presence.push_back(event);
        }
    }

    fn drain_presence(&self) -> Vec<PresenceEvent> {
        let Ok(mut g) = self.inner.lock() else {
            return Vec::new();
        };
        g.presence.drain(..).collect()
    }

    fn push_inbound(&self, frame: InboundNodeFrame) {
        if let Ok(mut g) = self.inner.lock() {
            g.inbound.push_back(frame);
        }
    }

    fn drain_inbound(&self) -> Vec<InboundNodeFrame> {
        let Ok(mut g) = self.inner.lock() else {
            return Vec::new();
        };
        g.inbound.drain(..).collect()
    }

    fn is_online(&self, tenant: &str, node_id: &str) -> bool {
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        g.online.contains(&(tenant.to_owned(), node_id.to_owned()))
    }
}

/// Deliver drained inbound/presence to a business handler (keeps business off sockets).
pub fn dispatch_pending(hub: &dyn ConnectionHub, handler: &dyn InboundHandler) {
    for event in hub.drain_presence() {
        handler.on_presence(&event);
    }
    for frame in hub.drain_inbound() {
        let _ = handler.on_inbound(&frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::node_stream::{
        NODE_STREAM_PROTOCOL_VERSION, NodeCapability, NodeCapabilityPolicySummary,
    };

    struct RecordingHandler {
        frames: Mutex<Vec<String>>,
        presence: Mutex<Vec<PresenceEvent>>,
    }

    impl InboundHandler for RecordingHandler {
        fn on_inbound(&self, frame: &InboundNodeFrame) -> bool {
            self.frames.lock().unwrap().push(frame.node_id.clone());
            true
        }
        fn on_presence(&self, event: &PresenceEvent) {
            self.presence.lock().unwrap().push(event.clone());
        }
    }

    #[test]
    fn send_broadcast_and_presence_without_sockets() {
        let hub = MemoryConnectionHub::new();
        let (tx_a, mut rx_a) = mpsc::channel(NODE_OUTBOUND_CAPACITY);
        let (tx_b, mut rx_b) = mpsc::channel(NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_node("t", "n1", tx_a).unwrap();
        hub.register_node("t", "n2", tx_b).unwrap();
        assert!(hub.is_online("t", "n1"));

        hub.send_to_node("t", "n1", NodeStreamServerFrame::Ping { ts: 1 })
            .unwrap();
        assert!(matches!(
            rx_a.try_recv().unwrap(),
            NodeStreamServerFrame::Ping { ts: 1 }
        ));
        assert!(rx_b.try_recv().is_err());

        hub.broadcast_tenant("t", NodeStreamServerFrame::Ping { ts: 2 })
            .unwrap();
        assert!(matches!(
            rx_a.try_recv().unwrap(),
            NodeStreamServerFrame::Ping { ts: 2 }
        ));
        assert!(matches!(
            rx_b.try_recv().unwrap(),
            NodeStreamServerFrame::Ping { ts: 2 }
        ));

        hub.push_inbound(InboundNodeFrame {
            tenant: "t".into(),
            node_id: "n1".into(),
            frame: NodeStreamClientFrame::Hello {
                protocol_version: NODE_STREAM_PROTOCOL_VERSION,
                node_id: "n1".into(),
                policy_summary: NodeCapabilityPolicySummary {
                    authorized_roots: vec![],
                    enabled_capabilities: vec![NodeCapability::SessionChat],
                    enabled_agents: vec![],
                    updated_at_ms: 0,
                },
            },
        });
        let handler = RecordingHandler {
            frames: Mutex::new(Vec::new()),
            presence: Mutex::new(Vec::new()),
        };
        dispatch_pending(&hub, &handler);
        assert_eq!(handler.frames.lock().unwrap().as_slice(), ["n1"]);
        assert!(
            handler
                .presence
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, PresenceEvent::Online { node_id, .. } if node_id == "n1"))
        );

        hub.unregister_node("t", "n1", generation);
        assert!(!hub.is_online("t", "n1"));
        assert_eq!(
            hub.send_to_node("t", "n1", NodeStreamServerFrame::Ping { ts: 3 }),
            Err(ConnectionError::NodeOffline)
        );
    }

    #[test]
    fn replaced_connection_cannot_apply_or_disconnect_successor() {
        let hub = MemoryConnectionHub::new();
        let (a, mut a_rx) = mpsc::channel(NODE_OUTBOUND_CAPACITY);
        let (b, mut b_rx) = mpsc::channel(NODE_OUTBOUND_CAPACITY);
        let first = hub.register_with("t", "n", a, || {}).unwrap();
        let second = hub.register_with("t", "n", b, || {}).unwrap();
        assert_ne!(first, second);
        assert!(matches!(
            a_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        assert!(
            hub.with_current("t", "n", first, || panic!("old frame applied"))
                .is_none()
        );
        assert!(!hub.unregister_with("t", "n", first, || panic!("old exit applied")));
        assert!(hub.is_online("t", "n"));
        hub.send_to_node("t", "n", NodeStreamServerFrame::Ping { ts: 7 })
            .unwrap();
        assert!(matches!(
            b_rx.try_recv(),
            Ok(NodeStreamServerFrame::Ping { ts: 7 })
        ));
        hub.revoke_with("t", "n", || {});
        assert!(!hub.is_online("t", "n"));
        assert!(hub.with_current("t", "n", second, || ()).is_none());
        assert!(matches!(
            b_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn slow_and_disconnected_nodes_return_errors_without_blocking_others() {
        let hub = MemoryConnectionHub::new();
        let (slow, mut slow_rx) = mpsc::channel(1);
        let (fast, mut fast_rx) = mpsc::channel(1);
        hub.register_node("t", "slow", slow).unwrap();
        hub.register_node("t", "fast", fast).unwrap();
        hub.send_to_node("t", "slow", NodeStreamServerFrame::Ping { ts: 1 }).unwrap();
        assert_eq!(hub.send_to_node("t", "slow", NodeStreamServerFrame::Ping { ts: 2 }), Err(ConnectionError::Full));
        hub.send_to_node("t", "fast", NodeStreamServerFrame::Ping { ts: 3 }).unwrap();
        assert!(matches!(fast_rx.try_recv(), Ok(NodeStreamServerFrame::Ping { ts: 3 })));
        assert!(matches!(slow_rx.try_recv(), Ok(NodeStreamServerFrame::Ping { ts: 1 })));
        assert!(slow_rx.try_recv().is_err());
        drop(slow_rx);
        assert_eq!(hub.send_to_node("t", "slow", NodeStreamServerFrame::Ping { ts: 4 }), Err(ConnectionError::Closed));
    }

    #[test]
    fn heartbeat_interval_is_in_30_60s_band() {
        assert!((30_000..=60_000).contains(&DEFAULT_HEARTBEAT_INTERVAL_MS));
    }
}
