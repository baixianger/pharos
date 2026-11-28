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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresenceEvent {
    Online {
        tenant: String,
        node_id: String,
    },
    Offline {
        tenant: String,
        node_id: String,
    },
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
}

/// Outbound + presence + inbound queue. No sockets here.
pub trait ConnectionHub: Send + Sync {
    fn register_node(
        &self,
        tenant: &str,
        node_id: &str,
        outbound: mpsc::UnboundedSender<NodeStreamServerFrame>,
    ) -> Result<(), ConnectionError>;

    fn unregister_node(&self, tenant: &str, node_id: &str);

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
    outbound: HashMap<(String, String), mpsc::UnboundedSender<NodeStreamServerFrame>>,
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

    fn key(tenant: &str, node_id: &str) -> (String, String) {
        (tenant.to_owned(), node_id.to_owned())
    }
}

impl ConnectionHub for MemoryConnectionHub {
    fn register_node(
        &self,
        tenant: &str,
        node_id: &str,
        outbound: mpsc::UnboundedSender<NodeStreamServerFrame>,
    ) -> Result<(), ConnectionError> {
        let Ok(mut g) = self.inner.lock() else {
            return Err(ConnectionError::Closed);
        };
        let key = Self::key(tenant, node_id);
        g.outbound.insert(key.clone(), outbound);
        g.online.insert(key.clone());
        g.presence.push_back(PresenceEvent::Online {
            tenant: key.0,
            node_id: key.1,
        });
        Ok(())
    }

    fn unregister_node(&self, tenant: &str, node_id: &str) {
        let Ok(mut g) = self.inner.lock() else {
            return;
        };
        let key = Self::key(tenant, node_id);
        g.outbound.remove(&key);
        if g.online.remove(&key) {
            g.presence.push_back(PresenceEvent::Offline {
                tenant: key.0,
                node_id: key.1,
            });
        }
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
        let Some(tx) = g.outbound.get(&(tenant.to_owned(), node_id.to_owned())) else {
            return Err(ConnectionError::NodeOffline);
        };
        tx.send(frame).map_err(|_| ConnectionError::Closed)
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
        let mut failed = false;
        for ((t, _), tx) in &g.outbound {
            if t == tenant {
                any = true;
                if tx.send(frame.clone()).is_err() {
                    failed = true;
                }
            }
        }
        if !any {
            return Err(ConnectionError::NodeOffline);
        }
        if failed {
            return Err(ConnectionError::Closed);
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
        g.online
            .contains(&(tenant.to_owned(), node_id.to_owned()))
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
            self.frames
                .lock()
                .unwrap()
                .push(frame.node_id.clone());
            true
        }
        fn on_presence(&self, event: &PresenceEvent) {
            self.presence.lock().unwrap().push(event.clone());
        }
    }

    #[test]
    fn send_broadcast_and_presence_without_sockets() {
        let hub = MemoryConnectionHub::new();
        let (tx_a, mut rx_a) = mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = mpsc::unbounded_channel();
        hub.register_node("t", "n1", tx_a).unwrap();
        hub.register_node("t", "n2", tx_b).unwrap();
        assert!(hub.is_online("t", "n1"));

        hub.send_to_node(
            "t",
            "n1",
            NodeStreamServerFrame::Ping { ts: 1 },
        )
        .unwrap();
        assert!(matches!(
            rx_a.try_recv().unwrap(),
            NodeStreamServerFrame::Ping { ts: 1 }
        ));
        assert!(rx_b.try_recv().is_err());

        hub.broadcast_tenant(
            "t",
            NodeStreamServerFrame::Ping { ts: 2 },
        )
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

        hub.unregister_node("t", "n1");
        assert!(!hub.is_online("t", "n1"));
        assert_eq!(
            hub.send_to_node("t", "n1", NodeStreamServerFrame::Ping { ts: 3 }),
            Err(ConnectionError::NodeOffline)
        );
    }

    #[test]
    fn heartbeat_interval_is_in_30_60s_band() {
        assert!((30_000..=60_000).contains(&DEFAULT_HEARTBEAT_INTERVAL_MS));
    }
}
