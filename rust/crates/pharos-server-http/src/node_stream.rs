//! Outbound WSS Execution Node stream + ADR-0016 agent-status mirror (Server side).
//!
//! Node credentials open `/nodes/me/stream`. Client frames may include `agentStatus`,
//! `machineUsage`, and `machineInventory` (display-only). Server stores the latest
//! status per `(tenant, node, session)` and machine mirrors per `(tenant, node)`.
//! Status / usage never authorize delivery.
#[path = "node_commands.rs"]
mod node_commands;
#[path = "owner_operation_store.rs"]
pub mod owner_operation_store;
#[path = "node_owner_operations.rs"]
mod node_owner_operations;
#[path = "node_session_relay.rs"]
mod node_session_relay;
#[path = "node_session_events.rs"]
mod node_session_events;
#[path = "node_inventory.rs"]
mod node_inventory;
use crate::nodes::verify_node_membership;
use crate::server_identity::{
    ReadError,
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use pharos_api::{CONTRACTS_VERSION, MACHINE_INVENTORY_MAX_BYTES, MachineSessionsResponse};
use pharos_protocol::node_stream::{
    NodeCapability, NodeCapabilityPolicySummary, NodeDesktopControlRequest,
    NodeDesktopControlResult, NodeOperationKind, NodeStreamClientFrame, NodeStreamErrorCode,
    NodeStreamServerFrame, NODE_STREAM_PROTOCOL_VERSION,
};
use pharos_protocol::session_intent::{
    MachineProjectsSnapshot, MachineSystemMetrics, MachineUsageSnapshot,
};
use pharos_server::{
    TenantId,
    nodes::{NodeBinding, NodeError, NodeStore},
    tenant_access::{AccessError, MembershipAuthority, TenantAccess},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{broadcast, oneshot};

pub const STATUS_STALE: Duration = Duration::from_secs(120);
/// Mirrored machine usage older than this is served with observation.status=stale.
pub const MACHINE_MIRROR_STALE: Duration = Duration::from_secs(180);
const MACHINE_USAGE_MAX_BYTES: usize = 256 * 1024;
const USAGE_RING_CAP: usize = 32;
const USAGE_BROADCAST_CAP: usize = 16;
/// Cadence advertised to the Node while at least one browser watches usage.
const USAGE_WATCH_INTERVAL_MS: u64 = 3_000;
const MACHINE_PROJECTS_MAX_BYTES: usize = 256 * 1024;
const INVENTORY_SNAPSHOT_MAX_BYTES: usize = 8 * 1024 * 1024;
const INVENTORY_SNAPSHOT_MAX_PAGES: usize = 64;
use crate::connection_hub::{
    ConnectionHub, DEFAULT_HEARTBEAT_INTERVAL_MS, InboundHandler, InboundNodeFrame,
    MemoryConnectionHub, PresenceEvent,
};

const HEARTBEAT_INTERVAL_MS: u64 = DEFAULT_HEARTBEAT_INTERVAL_MS;

#[derive(Debug, Clone)]
struct StatusRecord {
    state: String,
    observed_at_ms: i64,
    context_used_tokens: Option<u64>,
    context_window_tokens: Option<u64>,
    context_percent: Option<u8>,
}

#[derive(Debug, Clone)]
struct MachineUsageRecord {
    observed_at_ms: i64,
    received_at_ms: i64,
    snapshot: MachineUsageSnapshot,
    /// Recent hardware samples, oldest first. Capped at [`USAGE_RING_CAP`].
    ring: VecDeque<(i64, MachineSystemMetrics)>,
}

#[derive(Debug, Clone)]
struct MachineProjectsRecord {
    observed_at_ms: i64,
    received_at_ms: i64,
    snapshot: MachineProjectsSnapshot,
}

#[derive(Debug, Clone)]
struct MachineInventoryRecord {
    observed_at_ms: i64,
    received_at_ms: i64,
    snapshot_id: u64,
    rows: usize,
    pages: Vec<InventoryPage>,
    index: node_inventory::InventoryIndex,
}

#[derive(Debug, Clone)]
struct InventoryPage {
    inventory: MachineSessionsResponse,
    source_complete: Option<bool>,
    as_of: Option<String>,
}

struct PendingInventory {
    observed_at_ms: i64,
    bytes: usize,
    rows: usize,
    pages: Vec<InventoryPage>,
}

#[derive(Default)]
struct HubInner {
    /// Enrollment identity that produced the in-memory mirrors.
    mirror_bindings: HashMap<(String, String), (String, String)>,
    /// Online nodes currently holding a stream (advisory).
    online: HashSet<(String, String)>,
    last_seen: HashMap<(String, String), i64>,
    /// Advisory policy summaries from Hello / PolicyUpdate.
    policies: HashMap<(String, String), NodeCapabilityPolicySummary>,
    pending_operations:
        HashMap<(String, String, String), Option<oneshot::Sender<NodeStreamClientFrame>>>,
    /// Latest agent status: (tenant, node_id, pharos_session_id) → record.
    statuses: HashMap<(String, String, String), StatusRecord>,
    /// Latest machine usage: (tenant, node_id) → record.
    machine_usage: HashMap<(String, String), MachineUsageRecord>,
    /// Latest machine inventory: (tenant, node_id) → record.
    machine_inventory: HashMap<(String, String), Arc<MachineInventoryRecord>>,
    previous_inventory: HashMap<(String, String), Arc<MachineInventoryRecord>>,
    pending_inventory: HashMap<(String, String), PendingInventory>,
    next_inventory_snapshot: u64,
    inventory_reservations: HashMap<(String, String), u64>,
    binding_generation: u64,
    binding_generations: HashMap<(String, String), u64>,
    /// Latest discovered projects: (tenant, node_id) → record.
    machine_projects: HashMap<(String, String), MachineProjectsRecord>,
    /// Live browser fan-out for machine usage. Capacity [`USAGE_BROADCAST_CAP`].
    usage_watchers: HashMap<(String, String), broadcast::Sender<serde_json::Value>>,
    /// Browser sockets currently subscribed to usage for (tenant, node_id).
    watch_refcount: HashMap<(String, String), u32>,
}

/// Shared Server-side mirror for Node stream advisory state + agent display status.
#[derive(Clone, Default)]
pub struct NodeStreamHub {
    inner: Arc<Mutex<HubInner>>,
    /// Serializes Watch/Unwatch so a departing browser cannot Unwatch after a new one Watch'd.
    usage_fanout: Arc<Mutex<()>>,
    events: Arc<node_session_events::Events>,
}

/// A transport outcome after a separately authorized Server operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeOperationBridgeError {
    NodeOffline,
    BindingMismatch,
    CapabilityDisabled,
    DuplicateOperation,
    InvalidResult,
    NodeRejected {
        code: Option<NodeStreamErrorCode>,
        message: Option<String>,
    },
    /// Delivery may have happened. The caller must not automatically retry.
    OutcomeUnknown,
}

struct PendingOperation {
    hub: NodeStreamHub,
    key: (String, String, String),
}

impl Drop for PendingOperation {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.hub.inner.lock() {
            inner.pending_operations.remove(&self.key);
        }
    }
}

impl NodeStreamHub {
    pub fn new() -> Self {
        Self::default()
    }

    async fn session_request(&self, connections: &MemoryConnectionHub, binding: &NodeBinding, operation_id: &str, request: pharos_protocol::node_session::NodeSessionRequest) -> Result<serde_json::Value, NodeOperationBridgeError> {
        let key = (binding.tenant.clone(), binding.node_id.clone(), operation_id.to_owned());
        let (sender, receiver) = oneshot::channel();
        let frame = NodeStreamServerFrame::Dispatch { operation_id: operation_id.to_owned(), idempotency_key: operation_id.to_owned(), kind: NodeOperationKind::SessionRelay, payload: serde_json::to_value(request).map_err(|_| NodeOperationBridgeError::InvalidResult)? };
        connections.with_node(&binding.tenant, &binding.node_id, |outbound| {
            let mut inner = self.inner.lock().map_err(|_| NodeOperationBridgeError::NodeOffline)?;
            let node_key = (binding.tenant.clone(), binding.node_id.clone());
            if !inner.online.contains(&node_key) { return Err(NodeOperationBridgeError::NodeOffline); }
            if inner.mirror_bindings.get(&node_key) != Some(&(binding.principal.clone(), binding.membership_id.clone())) { return Err(NodeOperationBridgeError::BindingMismatch); }
            if !inner.policies.get(&node_key).is_some_and(|p| p.enabled_capabilities.contains(&NodeCapability::SessionChat)) { return Err(NodeOperationBridgeError::CapabilityDisabled); }
            if inner.pending_operations.keys().filter(|(tenant, node, _)| tenant == &binding.tenant && node == &binding.node_id).count() >= 32 { return Err(NodeOperationBridgeError::NodeOffline); }
            if inner.pending_operations.contains_key(&key) { return Err(NodeOperationBridgeError::DuplicateOperation); }
            inner.pending_operations.insert(key.clone(), Some(sender));
            if outbound.try_send(frame).is_err() { inner.pending_operations.remove(&key); return Err(NodeOperationBridgeError::NodeOffline); }
            Ok(())
        }).ok_or(NodeOperationBridgeError::NodeOffline)??;
        let _pending = PendingOperation { hub: self.clone(), key };
        let receipt = tokio::time::timeout(Duration::from_secs(70), receiver).await.map_err(|_| NodeOperationBridgeError::OutcomeUnknown)?.map_err(|_| NodeOperationBridgeError::OutcomeUnknown)?;
        match receipt {
            NodeStreamClientFrame::OperationReceipt { ok: true, result: Some(value), .. } => Ok(value),
            NodeStreamClientFrame::OperationReceipt { ok: false, error_code: Some(NodeStreamErrorCode::OutcomeUnknown), .. } => Err(NodeOperationBridgeError::OutcomeUnknown),
            NodeStreamClientFrame::OperationReceipt { ok: false, error_code, error_message, .. } => Err(NodeOperationBridgeError::NodeRejected { code: error_code, message: error_message }),
            _ => Err(NodeOperationBridgeError::InvalidResult),
        }
    }

    /// Send an already authorized operation once over the authenticated Node stream.
    /// Grant checks and durable unknown-outcome fencing belong to the caller.
    pub async fn desktop_control(
        &self,
        connections: &MemoryConnectionHub,
        tenant: &str,
        node_id: &str,
        owner_principal: &str,
        owner_membership: &str,
        operation_id: &str,
        request: NodeDesktopControlRequest,
    ) -> Result<NodeDesktopControlResult, NodeOperationBridgeError> {
        let key = (
            tenant.to_owned(),
            node_id.to_owned(),
            operation_id.to_owned(),
        );
        let (sender, receiver) = oneshot::channel();
        let frame = NodeStreamServerFrame::Dispatch {
            operation_id: operation_id.to_owned(),
            idempotency_key: operation_id.to_owned(),
            kind: NodeOperationKind::DesktopControl,
            payload: serde_json::to_value(request)
                .map_err(|_| NodeOperationBridgeError::InvalidResult)?,
        };
        connections
            .with_node(tenant, node_id, |outbound| {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| NodeOperationBridgeError::NodeOffline)?;
                let node_key = (tenant.to_owned(), node_id.to_owned());
                if !inner.online.contains(&node_key) {
                    return Err(NodeOperationBridgeError::NodeOffline);
                }
                if inner.mirror_bindings.get(&node_key)
                    != Some(&(owner_principal.to_owned(), owner_membership.to_owned()))
                {
                    return Err(NodeOperationBridgeError::BindingMismatch);
                }
                if !inner.policies.get(&node_key).is_some_and(|policy| {
                    policy
                        .enabled_capabilities
                        .contains(&NodeCapability::DesktopControl)
                }) {
                    return Err(NodeOperationBridgeError::CapabilityDisabled);
                }
                if inner.pending_operations.contains_key(&key) {
                    return Err(NodeOperationBridgeError::DuplicateOperation);
                }
                inner.pending_operations.insert(key.clone(), Some(sender));
                if outbound.try_send(frame).is_err() {
                    inner.pending_operations.remove(&key);
                    return Err(NodeOperationBridgeError::NodeOffline);
                }
                Ok(())
            })
            .ok_or(NodeOperationBridgeError::NodeOffline)??;
        let _pending = PendingOperation {
            hub: self.clone(),
            key,
        };
        let receipt = tokio::time::timeout(Duration::from_secs(130), receiver)
            .await
            .map_err(|_| NodeOperationBridgeError::OutcomeUnknown)?
            .map_err(|_| NodeOperationBridgeError::OutcomeUnknown)?;
        match receipt {
            NodeStreamClientFrame::OperationReceipt {
                ok: true,
                result: Some(value),
                ..
            } => serde_json::from_value(value).map_err(|_| NodeOperationBridgeError::InvalidResult),
            NodeStreamClientFrame::OperationReceipt {
                ok: false,
                error_code,
                error_message,
                ..
            } => Err(NodeOperationBridgeError::NodeRejected {
                code: error_code,
                message: error_message,
            }),
            _ => Err(NodeOperationBridgeError::InvalidResult),
        }
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    /// Map raw ADR wire state; reject unknown values.
    pub fn parse_state(raw: &str) -> Option<&'static str> {
        match raw.trim() {
            "idle" => Some("idle"),
            "working" => Some("working"),
            "waiting_human" => Some("waiting_human"),
            "offline" => Some("offline"),
            "unknown" => Some("unknown"),
            _ => None,
        }
    }

    /// Non-`offline` observations older than [`STATUS_STALE`] display as `unknown`.
    pub fn display_state(state: &str, observed_at_ms: i64, now_ms: i64) -> &'static str {
        if state == "offline" {
            return "offline";
        }
        if now_ms.saturating_sub(observed_at_ms) >= STATUS_STALE.as_millis() as i64 {
            "unknown"
        } else {
            Self::parse_state(state).unwrap_or("unknown")
        }
    }

    fn bind_mirror(&self, binding: &NodeBinding) {
        self.events.clear_node(&binding.tenant, &binding.node_id);
        if let Ok(mut g) = self.inner.lock() {
            let key = (binding.tenant.clone(), binding.node_id.clone());
            let identity = (binding.principal.clone(), binding.membership_id.clone());
            if g.mirror_bindings.get(&key) != Some(&identity) {
                for ((tenant, node, _), sender) in &mut g.pending_operations {
                    if tenant == &binding.tenant && node == &binding.node_id {
                        sender.take();
                    }
                }
                g.policies.remove(&key);
                g.machine_usage.remove(&key);
                g.machine_inventory.remove(&key);
                g.previous_inventory.remove(&key);
                g.pending_inventory.remove(&key);
                g.machine_projects.remove(&key);
                g.statuses.retain(|(tenant, node, _), _| {
                    tenant != &binding.tenant || node != &binding.node_id
                });
                g.binding_generation = g.binding_generation.checked_add(1).expect("binding generation exhausted");
                let generation = g.binding_generation;
                g.binding_generations.insert(key.clone(), generation);
                g.inventory_reservations.remove(&key);
                g.mirror_bindings.insert(key, identity);
            }
        }
    }

    fn mirror_matches(&self, binding: &NodeBinding) -> bool {
        self.inner.lock().ok().is_some_and(|g| {
            g.mirror_bindings
                .get(&(binding.tenant.clone(), binding.node_id.clone()))
                == Some(&(binding.principal.clone(), binding.membership_id.clone()))
        })
    }

    pub fn mark_online(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            let key = (tenant.to_owned(), node_id.to_owned());
            g.last_seen.insert(key.clone(), Self::now_ms() / 1000);
            g.online.insert(key);
        }
    }

    fn discard_pending_inventory(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.pending_inventory
                .remove(&(tenant.to_owned(), node_id.to_owned()));
        }
    }

    pub fn mark_offline(&self, tenant: &str, node_id: &str) {
        self.events.clear_node(tenant, node_id);
        if let Ok(mut g) = self.inner.lock() {
            g.online.remove(&(tenant.to_owned(), node_id.to_owned()));
            for ((pending_tenant, pending_node, _), sender) in &mut g.pending_operations {
                if pending_tenant == tenant && pending_node == node_id {
                    sender.take();
                }
            }
        }
    }

    fn touch_node(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(last_seen) = g
                .last_seen
                .get_mut(&(tenant.to_owned(), node_id.to_owned()))
        {
            *last_seen = Self::now_ms() / 1000;
        }
    }

    pub(crate) fn directory_presence(
        &self,
        tenant: &str,
        node_id: &str,
    ) -> Option<(bool, i64, Option<String>)> {
        let g = self.inner.lock().ok()?;
        let key = (tenant.to_owned(), node_id.to_owned());
        let last_seen = *g.last_seen.get(&key)?;
        let name = g
            .machine_usage
            .get(&key)
            .map(|row| row.snapshot.display_name.trim())
            .filter(|name| {
                !name.is_empty()
                    && *name != node_id
                    && name.len() <= 200
                    && !name.chars().any(char::is_control)
            })
            .map(str::to_owned);
        Some((g.online.contains(&key), last_seen, name))
    }

    pub fn set_policy(&self, tenant: &str, node_id: &str, summary: NodeCapabilityPolicySummary) {
        if !summary.enabled_capabilities.contains(&NodeCapability::SessionChat) { self.events.clear_node(tenant, node_id); }
        if let Ok(mut g) = self.inner.lock() {
            g.policies
                .insert((tenant.to_owned(), node_id.to_owned()), summary);
        }
    }

    fn session_events_allowed(&self, binding: &NodeBinding) -> bool {
        self.inner.lock().ok().is_some_and(|g| {
            let key = (binding.tenant.clone(), binding.node_id.clone());
            g.online.contains(&key) && g.mirror_bindings.get(&key) == Some(&(binding.principal.clone(), binding.membership_id.clone()))
                && g.policies.get(&key).is_some_and(|p| p.enabled_capabilities.contains(&NodeCapability::SessionChat))
        })
    }

    /// Upsert display status.
    ///
    /// Returns `Ok(true)` when the stored **state fingerprint** changed
    /// (`state` + `contextPercent`) and a push should fire; `Ok(false)` when
    /// accepted but unchanged (token jitter alone must not push); `Err(())`
    /// when the frame is rejected.
    pub fn upsert_agent_status(
        &self,
        tenant: &str,
        node_id: &str,
        pharos_session_id: &str,
        state: &str,
        observed_at_ms: i64,
        context_used_tokens: Option<u64>,
        context_window_tokens: Option<u64>,
        context_percent: Option<u8>,
    ) -> Result<bool, ()> {
        let Some(state) = Self::parse_state(state) else {
            return Err(());
        };
        if pharos_session_id.is_empty()
            || pharos_session_id.len() > 256
            || pharos_session_id.chars().any(|c| c.is_control())
        {
            return Err(());
        }
        let observed_at_ms = observed_at_ms.min(Self::now_ms());
        let Ok(mut g) = self.inner.lock() else {
            return Err(());
        };
        let key = (
            tenant.to_owned(),
            node_id.to_owned(),
            pharos_session_id.to_owned(),
        );
        if let Some(prev) = g.statuses.get(&key)
            && prev.observed_at_ms > observed_at_ms
        {
            // Keep newer observation (multi-source: latest wins).
            return Ok(false);
        }
        // Unknown context: store none when used or window missing (do not invent).
        let (used, window, percent) =
            match (context_used_tokens, context_window_tokens, context_percent) {
                (Some(u), Some(w), p) if w > 0 => (
                    Some(u),
                    Some(w),
                    p.or_else(|| {
                        pharos_protocol::session_surface::context_fill_percent(Some(u), Some(w))
                    }),
                ),
                _ => (None, None, None),
            };
        let changed = match g.statuses.get(&key) {
            Some(prev) => prev.state != state || prev.context_percent != percent,
            None => true,
        };
        g.statuses.insert(
            key,
            StatusRecord {
                state: state.to_owned(),
                observed_at_ms,
                context_used_tokens: used,
                context_window_tokens: window,
                context_percent: percent,
            },
        );
        Ok(changed)
    }

    pub fn upsert_machine_usage(
        &self,
        tenant: &str,
        node_id: &str,
        observed_at_ms: i64,
        mut snapshot: MachineUsageSnapshot,
    ) -> Result<(), ()> {
        if tenant.is_empty() || node_id.is_empty() || node_id.len() > 512 {
            return Err(());
        }
        if observed_at_ms < 0 {
            return Err(());
        }
        // Canonicalize id to the enrolled Server nodeId (Node may report "local").
        snapshot.machine_id = node_id.to_owned();
        let encoded = serde_json::to_vec(&snapshot).map_err(|_| ())?;
        if encoded.len() > MACHINE_USAGE_MAX_BYTES {
            return Err(());
        }
        let observed_at_ms = observed_at_ms.min(Self::now_ms());
        let Ok(mut g) = self.inner.lock() else {
            return Err(());
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        let mut ring = VecDeque::new();
        if let Some(prev) = g.machine_usage.get(&key) {
            if prev.observed_at_ms > observed_at_ms {
                return Ok(());
            }
            ring = prev.ring.clone();
        }
        let received_at_ms = Self::now_ms();
        if let Some(metrics) = snapshot.system_metrics.clone() {
            ring.push_back((received_at_ms, metrics));
            while ring.len() > USAGE_RING_CAP {
                ring.pop_front();
            }
        }
        let frame = machine_usage_frame(received_at_ms, &snapshot);
        g.machine_usage.insert(
            key.clone(),
            MachineUsageRecord {
                observed_at_ms,
                received_at_ms,
                snapshot,
                ring,
            },
        );
        if let Some(sender) = g.usage_watchers.get(&key) {
            let _ = sender.send(frame);
        }
        Ok(())
    }

    /// Subscribe a browser to live usage. `started` is true on the 0→1 refcount edge.
    pub fn subscribe_machine_usage(
        &self,
        tenant: &str,
        node_id: &str,
    ) -> (broadcast::Receiver<serde_json::Value>, bool) {
        let Ok(mut g) = self.inner.lock() else {
            return (broadcast::channel(1).1, false);
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        let count = g.watch_refcount.entry(key.clone()).or_insert(0);
        let started = *count == 0;
        *count = count.saturating_add(1);
        let sender = g
            .usage_watchers
            .entry(key)
            .or_insert_with(|| broadcast::channel(USAGE_BROADCAST_CAP).0)
            .clone();
        (sender.subscribe(), started)
    }

    /// Drop one browser subscription. `true` when the refcount falls 1→0.
    pub fn unsubscribe_machine_usage(&self, tenant: &str, node_id: &str) -> bool {
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        let stopped = {
            let Some(count) = g.watch_refcount.get_mut(&key) else {
                return false;
            };
            *count = count.saturating_sub(1);
            *count == 0
        };
        if stopped {
            g.watch_refcount.remove(&key);
            g.usage_watchers.remove(&key);
        }
        stopped
    }

    pub fn upsert_machine_inventory(
        &self,
        tenant: &str,
        node_id: &str,
        observed_at_ms: i64,
        inventory: serde_json::Value,
    ) -> Result<(), ()> {
        self.stage_inventory_page(tenant, node_id, observed_at_ms, 0, true, inventory)
    }

    fn stage_inventory_page(
        &self,
        tenant: &str,
        node_id: &str,
        observed_at_ms: i64,
        page_index: u32,
        is_last: bool,
        inventory: serde_json::Value,
    ) -> Result<(), ()> {
        let index = page_index as usize;
        if tenant.is_empty()
            || node_id.is_empty()
            || node_id.len() > 512
            || observed_at_ms < 0
            || index >= INVENTORY_SNAPSHOT_MAX_PAGES
        {
            return Err(());
        }
        let bytes = serde_json::to_vec(&inventory).map_err(|_| ())?.len();
        if bytes > MACHINE_INVENTORY_MAX_BYTES {
            return Err(());
        }
        let source_complete = inventory.get("sourceComplete").and_then(|v| v.as_bool());
        let as_of = inventory
            .get("asOf")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let mut inventory: MachineSessionsResponse =
            serde_json::from_value(inventory).map_err(|_| ())?;
        inventory.machine_id = node_id.to_owned();
        for session in &mut inventory.sessions {
            session.machine_id = node_id.to_owned();
        }
        let page = InventoryPage {
            inventory,
            source_complete,
            as_of,
        };
        let mut g = self.inner.lock().map_err(|_| ())?;
        let key = (tenant.to_owned(), node_id.to_owned());
        if index == 0 {
            g.pending_inventory.insert(
                key.clone(),
                PendingInventory {
                    observed_at_ms,
                    bytes: 0,
                    rows: 0,
                    pages: Vec::new(),
                },
            );
        }
        let pending = g.pending_inventory.get_mut(&key).ok_or(())?;
        let rows = pending.rows + page.inventory.sessions.len();
        if pending.observed_at_ms != observed_at_ms
            || pending.pages.len() != index
            || pending.bytes + bytes > INVENTORY_SNAPSHOT_MAX_BYTES
            || (page.inventory.sessions.is_empty() && (!is_last || index > 0))
            || pending.pages.first().is_some_and(|first| {
                first.source_complete != page.source_complete
                    || first.as_of != page.as_of
                    || first.inventory.total_sessions != page.inventory.total_sessions
            })
            || page
                .inventory
                .total_sessions
                .is_some_and(|total| total <= rows)
        {
            return Err(());
        }
        pending.rows = rows;
        pending.bytes += bytes;
        pending.pages.push(page);
        if is_last {
            let pending = g.pending_inventory.remove(&key).ok_or(())?;
            g.next_inventory_snapshot = g.next_inventory_snapshot.checked_add(1).ok_or(())?;
            let snapshot_id = g.next_inventory_snapshot;
            let generation = g.binding_generations.get(&key).copied();
            g.inventory_reservations.insert(key.clone(), snapshot_id);
            drop(g);
            let index = node_inventory::InventoryIndex::new(&pending.pages)?;
            let now = Self::now_ms();
            let record = Arc::new(MachineInventoryRecord {
                observed_at_ms: observed_at_ms.min(now),
                received_at_ms: now,
                snapshot_id,
                rows: pending.rows,
                pages: pending.pages,
                index,
            });
            self.publish_inventory(key, generation, record)?;
        }
        Ok(())
    }

    fn publish_inventory(
        &self, key: (String, String), generation: Option<u64>, record: Arc<MachineInventoryRecord>,
    ) -> Result<(), ()> {
        let mut g = self.inner.lock().map_err(|_| ())?;
        if g.binding_generations.get(&key).copied() != generation
            || g.inventory_reservations.get(&key) != Some(&record.snapshot_id)
        {
            return Err(());
        }
        if let Some(previous) = g.machine_inventory.insert(key.clone(), record) {
            g.previous_inventory.insert(key, previous);
        }
        Ok(())
    }

    pub fn upsert_machine_projects(
        &self,
        tenant: &str,
        node_id: &str,
        observed_at_ms: i64,
        mut snapshot: MachineProjectsSnapshot,
    ) -> Result<(), ()> {
        if tenant.is_empty() || node_id.is_empty() || node_id.len() > 512 || observed_at_ms < 0 {
            return Err(());
        }
        snapshot.machine_id = node_id.to_owned();
        let encoded = serde_json::to_vec(&snapshot).map_err(|_| ())?;
        if encoded.len() > MACHINE_PROJECTS_MAX_BYTES {
            return Err(());
        }
        // Display metadata only: absolute paths, credential-free remotes.
        if snapshot.projects.iter().any(|p| {
            !p.path.starts_with('/') || p.remote_url.as_deref().is_some_and(|u| u.contains('@'))
        }) {
            return Err(());
        }
        let observed_at_ms = observed_at_ms.min(Self::now_ms());
        let Ok(mut g) = self.inner.lock() else {
            return Err(());
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        if g.machine_projects
            .get(&key)
            .is_some_and(|prev| prev.observed_at_ms > observed_at_ms)
        {
            return Ok(());
        }
        g.machine_projects.insert(
            key,
            MachineProjectsRecord {
                observed_at_ms,
                received_at_ms: Self::now_ms(),
                snapshot,
            },
        );
        Ok(())
    }

    pub fn get_machine_projects(&self, tenant: &str, node_id: &str) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g
            .machine_projects
            .get(&(tenant.to_owned(), node_id.to_owned()))?;
        let mut snapshot = rec.snapshot.clone();
        if Self::now_ms().saturating_sub(rec.received_at_ms.min(rec.observed_at_ms))
            >= MACHINE_MIRROR_STALE.as_millis() as i64
        {
            let mut obs = snapshot.observation.unwrap_or(
                pharos_protocol::session_intent::MachineObservation {
                    status: "stale".into(),
                    source: "server_mirror".into(),
                    sampled_at: None,
                    reason: None,
                },
            );
            obs.status = "stale".into();
            snapshot.observation = Some(obs);
        }
        serde_json::to_value(snapshot).ok()
    }

    pub fn get_machine_usage(&self, tenant: &str, node_id: &str) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g
            .machine_usage
            .get(&(tenant.to_owned(), node_id.to_owned()))?;
        let connected = g.online.contains(&(tenant.to_owned(), node_id.to_owned()));
        let mirror_at = if connected { rec.received_at_ms.min(rec.observed_at_ms) } else { 0 };
        let snapshot = staleness_adjusted_usage(mirror_at, rec.snapshot.clone());
        let mut value = serde_json::to_value(&snapshot).ok()?;
        let stale = Self::now_ms().saturating_sub(mirror_at) >= MACHINE_MIRROR_STALE.as_millis() as i64;
        value["transportStale"] = json!(stale);
        if stale {
            value["sourceObservation"] = json!(rec.snapshot.observation);
            if let Some(metrics) = rec.snapshot.system_metrics.as_ref() {
                value["systemMetrics"]["sourceObservation"] = json!(metrics.observation);
            }
        }
        Some(value)
    }

    /// Latest usage as a browser stream frame, if the Node has reported one.
    pub fn latest_machine_usage_frame(
        &self,
        tenant: &str,
        node_id: &str,
    ) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g
            .machine_usage
            .get(&(tenant.to_owned(), node_id.to_owned()))?;
        let connected = g.online.contains(&(tenant.to_owned(), node_id.to_owned()));
        let mirror_at = if connected { rec.received_at_ms.min(rec.observed_at_ms) } else { 0 };
        let snapshot = staleness_adjusted_usage(mirror_at, rec.snapshot.clone());
        let mut frame = machine_usage_frame(rec.received_at_ms, &snapshot);
        let stale = Self::now_ms().saturating_sub(mirror_at) >= MACHINE_MIRROR_STALE.as_millis() as i64;
        frame["snapshot"]["transportStale"] = json!(stale);
        if stale {
            frame["snapshot"]["sourceObservation"] = json!(rec.snapshot.observation);
            if let Some(metrics) = rec.snapshot.system_metrics.as_ref() {
                frame["snapshot"]["systemMetrics"]["sourceObservation"] = json!(metrics.observation);
            }
        }
        Some(frame)
    }

    pub fn get_machine_inventory(&self, tenant: &str, node_id: &str) -> Option<serde_json::Value> {
        self.get_inventory_page(tenant, node_id, None)
            .ok()
            .flatten()
    }

    fn get_inventory_page(
        &self,
        tenant: &str,
        node_id: &str,
        cursor: Option<&str>,
    ) -> Result<Option<serde_json::Value>, E> {
        self.get_inventory_page_for(tenant, node_id, cursor, None)
    }

    fn get_inventory_page_for(
        &self, tenant: &str, node_id: &str, cursor: Option<&str>, binding: Option<&NodeBinding>,
    ) -> Result<Option<serde_json::Value>, E> {
        let g = self.inner.lock().map_err(|_| E::Unavailable)?;
        let key = (tenant.to_owned(), node_id.to_owned());
        if binding.is_some_and(|b| g.mirror_bindings.get(&key) != Some(&(b.principal.clone(), b.membership_id.clone()))) {
            return if cursor.is_some() { Err(E::InventoryExpired) } else { Ok(None) };
        }
        let current = g.machine_inventory.get(&key);
        let (record, index) = if let Some(cursor) = cursor {
            let (id, index) = cursor.split_once('.').ok_or(E::Invalid)?;
            let id: u64 = id.parse().map_err(|_| E::Invalid)?;
            let index: usize = index.parse().map_err(|_| E::Invalid)?;
            if index == 0 {
                return Err(E::Invalid);
            }
            let record = current
                .into_iter()
                .chain(g.previous_inventory.get(&key))
                .find(|record| record.snapshot_id == id)
                .ok_or(E::InventoryExpired)?;
            (record, index)
        } else if let Some(record) = current {
            (record, 0)
        } else {
            return Ok(None);
        };
        let record = Arc::clone(record);
        let online = g.online.contains(&key);
        drop(g);
        let page = record.pages.get(index).ok_or(E::Invalid)?;
        let inventory = page.inventory.clone();
        let now = Self::now_ms();
        let transport_stale = !online || now.saturating_sub(record.received_at_ms.min(record.observed_at_ms))
            >= MACHINE_MIRROR_STALE.as_millis() as i64;
        let transport_truncated = inventory.total_sessions.is_some();
        let mut response = serde_json::to_value(inventory).map_err(|_| E::Unavailable)?;
        response["transportTruncated"] = json!(transport_truncated);
        response["transportStale"] = json!(transport_stale);
        response["snapshotRows"] = json!(record.rows);
        response["snapshotId"] = json!(record.snapshot_id.to_string());
        response["nextCursor"] = if index + 1 < record.pages.len() {
            json!(format!("{}.{}", record.snapshot_id, index + 1))
        } else {
            serde_json::Value::Null
        };
        if let Some(source_complete) = page.source_complete {
            response["sourceComplete"] = json!(source_complete);
        }
        if let Some(as_of) = &page.as_of {
            response["asOf"] = json!(as_of);
        }
        Ok(Some(response))
    }

    pub fn get_agent_status(
        &self,
        tenant: &str,
        node_id: &str,
        pharos_session_id: &str,
    ) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g.statuses.get(&(
            tenant.to_owned(),
            node_id.to_owned(),
            pharos_session_id.to_owned(),
        ))?;
        let now = Self::now_ms();
        let display = Self::display_state(&rec.state, rec.observed_at_ms, now);
        let mut body = json!({
            "tenant": tenant,
            "nodeId": node_id,
            "sessionId": pharos_session_id,
            "state": rec.state,
            "displayState": display,
            "observedAtMs": rec.observed_at_ms,
        });
        if let (Some(used), Some(window), Some(percent)) = (
            rec.context_used_tokens,
            rec.context_window_tokens,
            rec.context_percent,
        ) {
            body["contextUsedTokens"] = json!(used);
            body["contextWindowTokens"] = json!(window);
            body["contextPercent"] = json!(percent);
        }
        Some(body)
    }

    pub fn capabilities(&self, tenant: &str, node_id: &str) -> serde_json::Value {
        let g = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => {
                return json!({
                    "nodeId": node_id,
                    "online": false,
                    "policySummary": null
                });
            }
        };
        let online = g.online.contains(&(tenant.to_owned(), node_id.to_owned()));
        let policy = g
            .policies
            .get(&(tenant.to_owned(), node_id.to_owned()))
            .cloned();
        json!({
            "nodeId": node_id,
            "online": online,
            "policySummary": policy,
        })
    }

    /// Apply a decoded client frame for an authenticated Node binding.
    pub fn apply_client_frame(&self, binding: &NodeBinding, frame: NodeStreamClientFrame) -> bool {
        match frame {
            NodeStreamClientFrame::SessionEvent { subscription_id, session_id, seq, event } => {
                self.session_events_allowed(binding) && self.events.receive(binding, &subscription_id, &session_id, seq, event)
            }
            NodeStreamClientFrame::SessionEventClosed { subscription_id, session_id, .. } => {
                self.events.closed(binding, &subscription_id, &session_id); true
            }
            NodeStreamClientFrame::Hello {
                node_id,
                policy_summary,
                protocol_version,
            } => {
                if node_id != binding.node_id || protocol_version != NODE_STREAM_PROTOCOL_VERSION {
                    return false;
                }
                self.mark_online(&binding.tenant, &binding.node_id);
                self.set_policy(&binding.tenant, &binding.node_id, policy_summary);
                true
            }
            NodeStreamClientFrame::PolicyUpdate { policy_summary } => {
                self.set_policy(&binding.tenant, &binding.node_id, policy_summary);
                true
            }
            NodeStreamClientFrame::AgentStatus {
                pharos_session_id,
                state,
                observed_at_ms,
                context_used_tokens,
                context_window_tokens,
                context_percent,
            } => self
                .upsert_agent_status(
                    &binding.tenant,
                    &binding.node_id,
                    &pharos_session_id,
                    &state,
                    observed_at_ms,
                    context_used_tokens,
                    context_window_tokens,
                    context_percent,
                )
                .is_ok(),
            NodeStreamClientFrame::MachineUsage {
                observed_at_ms,
                snapshot,
            } => self
                .upsert_machine_usage(&binding.tenant, &binding.node_id, observed_at_ms, snapshot)
                .is_ok(),
            NodeStreamClientFrame::MachineInventory {
                observed_at_ms,
                inventory,
            } => self
                .upsert_machine_inventory(
                    &binding.tenant,
                    &binding.node_id,
                    observed_at_ms,
                    inventory,
                )
                .is_ok(),
            NodeStreamClientFrame::MachineInventoryPage {
                observed_at_ms,
                page_index,
                is_last,
                inventory,
            } => self
                .stage_inventory_page(
                    &binding.tenant,
                    &binding.node_id,
                    observed_at_ms,
                    page_index,
                    is_last,
                    inventory,
                )
                .is_ok(),
            NodeStreamClientFrame::MachineProjects {
                observed_at_ms,
                snapshot,
            } => self
                .upsert_machine_projects(
                    &binding.tenant,
                    &binding.node_id,
                    observed_at_ms,
                    snapshot,
                )
                .is_ok(),
            receipt @ NodeStreamClientFrame::OperationReceipt { .. } => {
                let NodeStreamClientFrame::OperationReceipt {
                    ref operation_id, ..
                } = receipt
                else {
                    unreachable!()
                };
                let key = (
                    binding.tenant.clone(),
                    binding.node_id.clone(),
                    operation_id.clone(),
                );
                if let Ok(mut inner) = self.inner.lock() {
                    if let Some(sender) = inner
                        .pending_operations
                        .get_mut(&key)
                        .and_then(Option::take)
                    {
                        let _ = sender.send(receipt);
                    }
                }
                true
            }
            NodeStreamClientFrame::CommandReady { .. } | NodeStreamClientFrame::CommandRequest { .. } => false,
            NodeStreamClientFrame::Pong { .. }
            | NodeStreamClientFrame::OperationAck { .. }
            | NodeStreamClientFrame::StreamChunk { .. } => true,
        }
    }
}

impl InboundHandler for NodeStreamHub {
    fn on_inbound(&self, frame: &InboundNodeFrame) -> bool {
        let binding = NodeBinding {
            tenant: frame.tenant.clone(),
            principal: String::new(),
            node_id: frame.node_id.clone(),
            local_node_id: String::new(),
            membership_id: String::new(),
        };
        self.apply_client_frame(&binding, frame.frame.clone())
    }

    fn on_presence(&self, event: &PresenceEvent) {
        match event {
            PresenceEvent::Online { tenant, node_id } => self.mark_online(tenant, node_id),
            PresenceEvent::Offline { tenant, node_id } => self.mark_offline(tenant, node_id),
        }
    }
}

fn rejected_report_key(text: &str) -> Option<(&'static str, String)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let timestamp = value.get("observedAtMs")?.as_i64()?;
    match value.get("type")?.as_str()? {
        "agentStatus" => {
            let session = value.get("pharosSessionId")?.as_str()?;
            (session.len() <= 256).then(|| ("agentStatus", format!("{session}:{timestamp}")))
        }
        "machineUsage" => Some(("machineUsage", timestamp.to_string())),
        "machineInventory" => Some(("machineInventory", timestamp.to_string())),
        "machineInventoryPage" => {
            let index = value.get("pageIndex")?.as_u64()?;
            Some(("machineInventoryPage", format!("{timestamp}:{index}")))
        }
        "machineProjects" => Some(("machineProjects", timestamp.to_string())),
        _ => None,
    }
}

fn machine_usage_frame(observed_at_ms: i64, snapshot: &MachineUsageSnapshot) -> serde_json::Value {
    json!({
        "type": "machineUsage",
        "observedAtMs": observed_at_ms,
        "snapshot": snapshot,
    })
}

fn staleness_adjusted_usage(
    observed_at_ms: i64,
    mut snapshot: MachineUsageSnapshot,
) -> MachineUsageSnapshot {
    if NodeStreamHub::now_ms().saturating_sub(observed_at_ms)
        >= MACHINE_MIRROR_STALE.as_millis() as i64
    {
        let mut obs =
            snapshot
                .observation
                .unwrap_or(pharos_protocol::session_intent::MachineObservation {
                    status: "stale".into(),
                    source: "server_mirror".into(),
                    sampled_at: None,
                    reason: None,
                });
        obs.status = "stale".into();
        if obs.source.is_empty() {
            obs.source = "server_mirror".into();
        }
        snapshot.observation = Some(obs);
        if let Some(metrics) = snapshot.system_metrics.as_mut() {
            let obs = metrics.observation.get_or_insert_with(|| pharos_protocol::session_intent::MachineObservation {
                status: "stale".into(), source: "server_mirror".into(), sampled_at: None, reason: None,
            });
            obs.status = "stale".into();
        }
    }
    snapshot
}

struct StreamState<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    origins: HashSet<String>,
    owner_operations: Option<Arc<owner_operation_store::OwnerOperationStore>>,
}

#[derive(Debug, Clone, Copy)]
enum E {
    Unauthorized,
    Invalid,
    Forbidden,
    NotFound,
    InventoryExpired,
    Unavailable,
}

fn error(e: E) -> Response {
    let (status, code, message) = match e {
        E::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Authentication required",
        ),
        E::Invalid => (StatusCode::BAD_REQUEST, "invalidRequest", "Invalid request"),
        E::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "Access denied"),
        E::NotFound => (StatusCode::NOT_FOUND, "notFound", "Not found"),
        E::InventoryExpired => (
            StatusCode::CONFLICT,
            "inventorySnapshotExpired",
            "Inventory snapshot expired",
        ),
        E::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Identity or Node service unavailable",
        ),
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":message},"contractsVersion":CONTRACTS_VERSION})),
    )
        .into_response()
}

fn success(value: serde_json::Value) -> Response {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(value),
    )
        .into_response()
}

fn origin_allowed(h: &HeaderMap, origins: &HashSet<String>) -> bool {
    let mut it = h.get_all(header::ORIGIN).iter();
    match (it.next(), it.next()) {
        (Some(v), None) => v
            .to_str()
            .ok()
            .filter(|s| s.is_ascii() && *s != "null")
            .is_some_and(|s| origins.contains(s)),
        // Same-origin browser GETs often omit Origin; require Host to match an allowed origin.
        (None, None) => (crate::human_client::human_headers(h) && h.contains_key(header::AUTHORIZATION)) || host_matches_allowed_origins(h, origins),
        _ => false,
    }
}

fn host_matches_allowed_origins(h: &HeaderMap, origins: &HashSet<String>) -> bool {
    let mut hosts = h.get_all(header::HOST).iter();
    let (Some(raw), None) = (hosts.next(), hosts.next()) else {
        return false;
    };
    let Ok(host) = raw.to_str() else {
        return false;
    };
    if !host.is_ascii() || host.is_empty() {
        return false;
    }
    origins.iter().any(|origin| {
        let Some(rest) = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
        else {
            return false;
        };
        let expected = rest.split('/').next().unwrap_or(rest);
        expected.eq_ignore_ascii_case(host)
    })
}

fn node_bearer(headers: &HeaderMap) -> Result<&str, E> {
    if headers.contains_key(header::COOKIE) {
        return Err(E::Unauthorized);
    }
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    match (all.next(), all.next()) {
        (Some(v), None) => v
            .to_str()
            .ok()
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(E::Unauthorized),
        _ => Err(E::Unauthorized),
    }
}

async fn user_principal<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    state: &StreamState<S, A>,
    headers: &HeaderMap,
    tenant: &str,
) -> Result<String, E> {
    if !crate::human_client::human_headers(headers) { return Err(E::Unauthorized); }
    let principal = state
        .bridge
        .sessions
        .authenticate(headers)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => E::Unauthorized,
            ReadError::Invalid => E::Invalid,
            ReadError::Denied => E::Forbidden,
            ReadError::Unavailable => E::Unavailable,
        })?;
    let id = TenantId::parse(tenant).map_err(|_| E::Forbidden)?;
    state
        .bridge
        .tenants
        .resolve(&principal.id, &id)
        .await
        .map_err(|e| match e {
            AccessError::Denied => E::Forbidden,
            AccessError::Unavailable => E::Unavailable,
        })?;
    Ok(principal.id)
}

/// Mount Node stream WebSocket + advisory read APIs (capabilities + agent status).
pub fn node_stream_router<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    hub: NodeStreamHub,
    origins: HashSet<String>,
) -> Router
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    node_stream_router_with_connections(
        bridge,
        nodes,
        hub,
        Arc::new(MemoryConnectionHub::new()),
        origins,
    )
}

pub fn node_stream_router_with_connections<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    origins: HashSet<String>,
) -> Router
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    node_stream_router_with_operations(bridge, nodes, hub, connections, origins, None)
}

pub fn node_stream_router_with_operations<S, A>(
    bridge: Arc<IdentityTenantBridge<S, A>>, nodes: NodeStore, hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>, origins: HashSet<String>,
    owner_operations: Option<Arc<owner_operation_store::OwnerOperationStore>>,
) -> Router
where S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static {
    let state = Arc::new(StreamState { bridge, nodes, hub, connections, origins, owner_operations });
    Router::new()
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/fs/list", axum::routing::post(node_owner_operations::fs::<S,A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/projects", axum::routing::post(node_owner_operations::project::<S,A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions", axum::routing::post(node_owner_operations::session::<S,A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/shell", axum::routing::post(node_owner_operations::shell::<S,A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/operations/{operation_id}", get(node_owner_operations::get_operation::<S,A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/operations/{operation_id}/stream", get(node_owner_operations::stream::<S,A>))
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/stream",
            get(connect_stream::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/capabilities",
            get(get_capabilities::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}",
            get(node_inventory::get_session::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/status",
            get(get_session_status::<S, A>),
        )
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/messages", axum::routing::post(node_session_relay::send::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/events", get(node_session_events::events::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/history", get(node_session_relay::history::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/history-page", get(node_session_relay::history_page::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/interactions", get(node_session_relay::interactions::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/delivery-options", get(node_session_relay::delivery_options::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/progress", get(node_session_relay::progress::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/queue/native/requests/{request_id}", get(node_session_relay::native_queue_receipt::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/config", get(node_session_relay::config::<S, A>).patch(node_session_relay::set_config::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/requests/{request_id}", get(node_session_relay::receipt::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/interrupt-request", axum::routing::post(node_session_relay::interrupt::<S, A>))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/interrupt-operations/{operation_id}", get(node_session_relay::interrupt_receipt::<S, A>))
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/usage",
            get(get_machine_usage::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/usage/stream",
            get(stream_machine_usage::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/inventory",
            get(get_machine_inventory::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/discovered-projects",
            get(get_machine_projects::<S, A>),
        )
        .with_state(state)
}

async fn connect_stream<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let token = match node_bearer(&headers) {
        Ok(t) => t.to_owned(),
        Err(e) => return error(e),
    };
    let binding = match state.nodes.credential(&token) {
        Ok(v) => v,
        Err(NodeError::Unavailable) => return error(E::Unavailable),
        Err(_) => return error(E::Unauthorized),
    };
    if binding.tenant != tenant {
        return error(E::Forbidden);
    }
    match verify_node_membership(&state.bridge.tenants, &binding).await {
        Ok(()) => {}
        Err(AccessError::Denied) => return error(E::Forbidden),
        Err(AccessError::Unavailable) => return error(E::Unavailable),
    }
    let hub = state.hub.clone();
    let connections = state.connections.clone();
    let nodes = state.nodes.clone();
    let tenants = state.bridge.clone();
    let owner_operations = state.owner_operations.clone();
    ws.on_upgrade(move |socket| {
        handle_socket(socket, binding, token, nodes, tenants, hub, connections, owner_operations)
    })
}

async fn stream_credential_valid<A: MembershipAuthority>(
    nodes: &NodeStore,
    tenants: &TenantAccess<A>,
    token: &str,
    binding: &NodeBinding,
) -> bool {
    if !matches!(nodes.credential(token), Ok(ref active)
        if active.tenant == binding.tenant && active.node_id == binding.node_id
            && active.principal == binding.principal && active.membership_id == binding.membership_id)
    {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_secs(5),
            verify_node_membership(tenants, binding)
        )
        .await,
        Ok(Ok(()))
    )
}

async fn send_node_frame(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(5), socket.send(message)).await,
        Ok(Ok(()))
    )
}

/// Connection-layer socket task: owns the WebSocket, heartbeats, and Hub I/O.
/// Business logic only sees frames via [`InboundHandler`] / [`NodeStreamHub`].
async fn handle_socket<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    mut socket: WebSocket,
    binding: NodeBinding,
    token: String,
    nodes: NodeStore,
    bridge: Arc<IdentityTenantBridge<S, A>>,
    business: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    owner_operations: Option<Arc<owner_operation_store::OwnerOperationStore>>,
) {
    if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await {
        return;
    }
    // Welcome precedes Hello for the existing Node handshake, but no connection
    // is registered or made dispatchable until authenticated v2 Hello arrives.
    let welcome = NodeStreamServerFrame::Welcome { heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS };
    let Ok(text) = serde_json::to_string(&welcome) else { return };
    if !send_node_frame(&mut socket, Message::Text(text.into())).await { return; }
    let hello = match tokio::time::timeout(Duration::from_secs(10), socket.recv()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<NodeStreamClientFrame>(&text).ok(),
        _ => None,
    };
    let policy = match hello {
        Some(NodeStreamClientFrame::Hello { protocol_version: NODE_STREAM_PROTOCOL_VERSION, node_id, policy_summary }) if node_id == binding.node_id => policy_summary,
        _ => {
            let _ = socket.send(Message::Close(Some(axum::extract::ws::CloseFrame { code: 1002, reason: "Node stream v2 Hello required".into() }))).await;
            return;
        }
    };
    if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { return; }
    let (outbound_tx, mut outbound_rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
    let Some(generation) = connections.register_with(
        &binding.tenant,
        &binding.node_id,
        outbound_tx.clone(),
        || {
            business.bind_mirror(&binding);
            business.set_policy(&binding.tenant, &binding.node_id, policy);
            business.mark_online(&binding.tenant, &binding.node_id);
        },
    ) else {
        return;
    };
    if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await {
        connections.unregister_with(&binding.tenant, &binding.node_id, generation, || {
            business.mark_offline(&binding.tenant, &binding.node_id)
        });
        return;
    }
    if connections
        .with_current(&binding.tenant, &binding.node_id, generation, || {
            business.bind_mirror(&binding);
            business.discard_pending_inventory(&binding.tenant, &binding.node_id);
        })
        .is_none()
    {
        return;
    }
    {
        let _fanout = business.usage_fanout.lock().ok();
        let queued = connections.with_current(&binding.tenant, &binding.node_id, generation, || {
            let watching = business.inner.lock().ok().is_some_and(|g| {
                g.watch_refcount
                    .get(&(binding.tenant.clone(), binding.node_id.clone()))
                    .is_some_and(|count| *count > 0)
            });
            !watching || outbound_tx.try_send(NodeStreamServerFrame::WatchMachineUsage {
                interval_ms: USAGE_WATCH_INTERVAL_MS,
            }).is_ok()
        }).unwrap_or(false);
        if !queued {
            eprintln!("Node initial usage watch could not be queued; disconnecting stream");
            connections.unregister_with(&binding.tenant, &binding.node_id, generation, || business.mark_offline(&binding.tenant, &binding.node_id));
            return;
        }
    }
    let command_store = match TenantId::parse(&binding.tenant) {
        Ok(id) => bridge.tenants.resolve(&binding.principal, &id).await.ok()
            .and_then(|(_, runtime)| runtime.collaboration().ok()),
        Err(_) => None,
    };
    let (command_wake, mut command_wakes) = tokio::sync::mpsc::unbounded_channel::<()>();
    let mut command_subscription = None;
    let mut command_grant: Option<String> = None;
    drop(outbound_tx);
    let mut heartbeat =
        tokio::time::interval(Duration::from_millis(HEARTBEAT_INTERVAL_MS.max(1_000)));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Skip the immediate first tick so Welcome is not followed by an instant Ping.
    heartbeat.tick().await;
    let mut last_activity = tokio::time::Instant::now();

    loop {
        tokio::select! {
            biased;
            Some(()) = command_wakes.recv() => {
                if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { break; }
                if let (Some(store), Some(grant)) = (&command_store, &command_grant) {
                    node_commands::deliver(store, &binding, grant, &connections, generation);
                }
            }
            outbound = outbound_rx.recv() => {
                let Some(frame) = outbound else { break; };
                if connections.with_current(&binding.tenant, &binding.node_id, generation, || ()).is_none() { break; }
                let Ok(text) = serde_json::to_string(&frame) else { break; };
                if !send_node_frame(&mut socket, Message::Text(text.into())).await {
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if last_activity.elapsed() >= STATUS_STALE {
                    break;
                }
                if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { break; }
                if command_grant.is_some() { let _ = command_wake.send(()); }
                let ts = NodeStreamHub::now_ms();
                let ping = NodeStreamServerFrame::Ping { ts };
                if connections.with_current(&binding.tenant, &binding.node_id, generation, || ()).is_none() { break; }
                let Ok(text) = serde_json::to_string(&ping) else { break; };
                if !send_node_frame(&mut socket, Message::Text(text.into())).await { break; }
            }
            inbound = socket.recv() => {
                let Some(Ok(msg)) = inbound else { break; };
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Close(_) => break,
                    Message::Ping(p) => {
                        if connections.with_current(&binding.tenant, &binding.node_id, generation, || ()).is_none() { break; }
                        if !send_node_frame(&mut socket, Message::Pong(p)).await { break; }
                        continue;
                    }
                    Message::Pong(_) | Message::Binary(_) => continue,
                };
                let frame = serde_json::from_str::<NodeStreamClientFrame>(&text);
                if matches!(frame, Ok(NodeStreamClientFrame::Hello { .. })) {
                    let _ = socket.send(Message::Close(Some(axum::extract::ws::CloseFrame { code: 1002, reason: "duplicate Hello".into() }))).await;
                    break;
                }
                let report = match &frame {
                    Ok(NodeStreamClientFrame::AgentStatus { pharos_session_id, observed_at_ms, .. }) => Some(("agentStatus", format!("{}:{}", pharos_session_id, observed_at_ms), false)),
                    Ok(NodeStreamClientFrame::MachineUsage { observed_at_ms, snapshot }) => Some(("machineUsage", observed_at_ms.to_string(), serde_json::to_vec(snapshot).map_or(true, |v| v.len() > MACHINE_USAGE_MAX_BYTES))),
                    Ok(NodeStreamClientFrame::MachineInventory { observed_at_ms, inventory }) => Some(("machineInventory", observed_at_ms.to_string(), serde_json::to_vec(inventory).map_or(true, |v| v.len() > MACHINE_INVENTORY_MAX_BYTES))),
                    Ok(NodeStreamClientFrame::MachineInventoryPage { observed_at_ms, page_index, inventory, .. }) => Some(("machineInventoryPage", format!("{observed_at_ms}:{page_index}"), serde_json::to_vec(inventory).map_or(true, |v| v.len() > MACHINE_INVENTORY_MAX_BYTES))),
                    Ok(NodeStreamClientFrame::MachineProjects { observed_at_ms, snapshot }) => Some(("machineProjects", observed_at_ms.to_string(), serde_json::to_vec(snapshot).map_or(true, |v| v.len() > MACHINE_PROJECTS_MAX_BYTES))),
                    Err(_) => rejected_report_key(&text).map(|(kind, id)| (kind, id, false)),
                    _ => None,
                };
                if frame.is_err() && report.is_none() {
                    continue;
                }
                if let Ok(NodeStreamClientFrame::CommandReady { grant_id }) = &frame {
                    if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { break; }
                    if let Some(store) = &command_store {
                        if store.grant(&binding.node_id, grant_id).is_ok_and(|g| g.owner_principal == binding.principal && g.member_key == node_commands::owner(&binding).member_key()) {
                            if connections.with_current(&binding.tenant, &binding.node_id, generation, || business.touch_node(&binding.tenant, &binding.node_id)).is_none() { break; }
                            last_activity = tokio::time::Instant::now();
                            let wake = command_wake.clone();
                            command_subscription = Some(store.subscribe_commands(&binding.node_id, grant_id, Arc::new(move || { let _ = wake.send(()); })));
                            command_grant = Some(grant_id.clone());
                            let _ = command_wake.send(());
                        }
                    }
                    continue;
                }
                let command_request = match &frame {
                    Ok(NodeStreamClientFrame::OperationReceipt { operation_id, ok:true, result:Some(value), .. }) => {
                        value.get("requestId").and_then(serde_json::Value::as_str).zip(value.get("commandReceipt"))
                            .map(|(id, body)| (id.to_owned(), operation_id.clone(), pharos_protocol::node_stream::CommandAction::Receipt, body.clone()))
                    }
                    Ok(NodeStreamClientFrame::CommandRequest { request_id, operation_id, action, body })
                        if *action != pharos_protocol::node_stream::CommandAction::Receipt => Some((request_id.clone(), operation_id.clone(), *action, body.clone())),
                    _ => None,
                };
                if let Some((request_id, operation_id, action, body)) = command_request {
                    if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { break; }
                    let result = connections.with_current(&binding.tenant, &binding.node_id, generation, || {
                        business.touch_node(&binding.tenant, &binding.node_id);
                        command_store.as_ref().and_then(|store| node_commands::request(store, &binding, &operation_id, action, body))
                    }).flatten();
                    last_activity = tokio::time::Instant::now();
                    let reply = NodeStreamServerFrame::CommandResult { request_id, result };
                    if !matches!(connections.with_current_sender(&binding.tenant, &binding.node_id, generation, |tx| tx.try_send(reply)), Some(Ok(()))) { eprintln!("Node command result could not be queued; disconnecting stream"); break; }
                    let _ = command_wake.send(());
                    continue;
                }
                if let (Some(store), Ok(inbound)) = (&owner_operations, &frame) {
                    if let Some((wire_op, op)) = node_owner_operations::inbound_key(&binding, inbound) {
                        if !stream_credential_valid(&nodes, &bridge.tenants, &token, &binding).await { break; }
                        let persisted = connections.with_current(&binding.tenant, &binding.node_id, generation, || node_owner_operations::persist_inbound(store, &binding, op, inbound));
                        match persisted {
                            Some(Ok(true)) => {
                                let ack = NodeStreamServerFrame::OperationReceiptAck { operation_id: wire_op.to_owned(), receipt: inbound.clone() };
                                if !matches!(connections.with_current_sender(&binding.tenant, &binding.node_id, generation, |tx| tx.try_send(ack)), Some(Ok(()))) { break; }
                            },
                            Some(Ok(false)) => {},
                            _ => break,
                        }
                    }
                }
                let Some(accepted) = connections.with_current(&binding.tenant, &binding.node_id, generation, || {
                    if let Ok(frame) = frame {
                        business.touch_node(&binding.tenant, &binding.node_id);
                        business.apply_client_frame(&binding, frame)
                    } else {
                        false
                    }
                }) else { break; };
                if let Some((kind, id, oversized)) = report {
                    let ack = NodeStreamServerFrame::ReportAck {
                        report_kind: kind.into(), report_id: id, accepted,
                        reason: (!accepted).then(|| if oversized { "too_large" } else { "invalid_data" }.into()),
                    };
                    if connections.with_current(&binding.tenant, &binding.node_id, generation, || ()).is_none() { break; }
                    let Ok(text) = serde_json::to_string(&ack) else { break; };
                    if !send_node_frame(&mut socket, Message::Text(text.into())).await { break; }
                }
                last_activity = tokio::time::Instant::now();
            }
        }
    }

    drop(command_subscription);
    connections.unregister_with(&binding.tenant, &binding.node_id, generation, || {
        business.mark_offline(&binding.tenant, &binding.node_id)
    });
}

async fn get_capabilities<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let (allowed, owner) = match crate::directory::visible_target(
        state.bridge.clone(),
        state.nodes.clone(),
        &tenant,
        &principal,
        &node_id,
        None,
    )
    .await
    {
        Ok(v) => v,
        Err(response) => return response,
    };
    if !allowed {
        return error(E::NotFound);
    }
    let mirror_current = state
        .nodes
        .active_binding(&tenant, &node_id)
        .ok()
        .is_some_and(|binding| state.hub.mirror_matches(&binding));
    let mut capabilities = if mirror_current {
        state.hub.capabilities(&tenant, &node_id)
    } else {
        json!({"nodeId": node_id, "online": false, "policySummary": null})
    };
    if !owner {
        if let Some(policy) = capabilities
            .get_mut("policySummary")
            .and_then(|v| v.as_object_mut())
        {
            policy.remove("authorizedRoots");
        }
    }
    success(capabilities)
}

async fn get_session_status<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id, session_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    // Node-mirrored status is scoped by the Node binding, not by the
    // collaboration directory: a Node-owned session may never appear there, and
    // checking it here turned every remote status read into 404. The response
    // still degrades to "unknown" when no mirrored state exists.
    match crate::directory::visible_target(
        state.bridge.clone(),
        state.nodes.clone(),
        &tenant,
        &principal,
        &node_id,
        None,
    )
    .await
    {
        Ok((true, _)) => {}
        Ok(_) => return error(E::NotFound),
        Err(response) => return response,
    }
    let mirror_current = state
        .nodes
        .active_binding(&tenant, &node_id)
        .ok()
        .is_some_and(|binding| state.hub.mirror_matches(&binding));
    match mirror_current
        .then(|| state.hub.get_agent_status(&tenant, &node_id, &session_id))
        .flatten()
    {
        Some(v) => success(v),
        None => success(json!({
            "tenant": tenant,
            "nodeId": node_id,
            "sessionId": session_id,
            "state": null,
            "displayState": "unknown",
            "observedAtMs": null,
        })),
    }
}

/// Only the enrolling principal may read mirrored machine usage / inventory.
async fn require_node_owner<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    state: &StreamState<S, A>,
    tenant: &str,
    node_id: &str,
    principal: &str,
) -> Result<NodeBinding, E> {
    match state.nodes.active_binding(tenant, node_id) {
        Ok(binding) if binding.principal == principal => {
            let id = TenantId::parse(tenant).map_err(|_| E::Forbidden)?;
            let membership = state
                .bridge
                .tenants
                .membership_id(principal, &id)
                .await
                .map_err(|e| match e {
                    AccessError::Denied => E::Forbidden,
                    AccessError::Unavailable => E::Unavailable,
                })?;
            if membership == binding.membership_id {
                Ok(binding)
            } else {
                Err(E::Forbidden)
            }
        }
        Ok(_) => Err(E::Forbidden),
        Err(NodeError::Denied) => Err(E::NotFound),
        Err(NodeError::Conflict) => Err(E::Forbidden),
        Err(_) => Err(E::Unavailable),
    }
}

async fn get_machine_usage<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let binding = match require_node_owner(&state, &tenant, &node_id, &principal).await {
        Ok(binding) => binding,
        Err(e) => return error(e),
    };
    match state
        .hub
        .mirror_matches(&binding)
        .then(|| state.hub.get_machine_usage(&tenant, &node_id))
        .flatten()
    {
        Some(v) => success(v),
        None => success(json!({
            "machineId": node_id,
            "displayName": node_id,
            "reachable": false,
            "updatedAt": "1970-01-01T00:00:00Z",
            "providers": [],
            "observation": {
                "status": "unavailable",
                "source": "server_mirror",
                "reason": "no_report"
            }
        })),
    }
}

struct UsageWatchGuard {
    hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    tenant: String,
    node_id: String,
}

impl Drop for UsageWatchGuard {
    fn drop(&mut self) {
        let _fanout = self
            .hub
            .usage_fanout
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self
            .hub
            .unsubscribe_machine_usage(&self.tenant, &self.node_id)
        {
            if let Err(error) = self.connections.send_to_node(
                &self.tenant,
                &self.node_id,
                NodeStreamServerFrame::UnwatchMachineUsage {},
            ) { eprintln!("Node usage unwatch could not be queued: {error:?}"); }
        }
    }
}

/// Browser WebSocket: cookie session, Origin, and the enrolling principal.
async fn stream_machine_usage<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !crate::human_client::origin(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let binding = match require_node_owner(&state, &tenant, &node_id, &principal).await {
        Ok(binding) => binding,
        Err(e) => return error(e),
    };
    ws.on_upgrade(move |socket| handle_usage_stream(socket, state, binding, headers))
}

async fn handle_usage_stream<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    mut socket: WebSocket,
    state: Arc<StreamState<S, A>>,
    binding: NodeBinding,
    headers: HeaderMap,
) {
    let hub = state.hub.clone();
    let connections = state.connections.clone();
    let tenant = binding.tenant.clone();
    let node_id = binding.node_id.clone();
    let mut rx = {
        let _fanout = hub
            .usage_fanout
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (rx, started) = hub.subscribe_machine_usage(&tenant, &node_id);
        if started {
            if let Err(error) = connections.send_to_node(
                &tenant,
                &node_id,
                NodeStreamServerFrame::WatchMachineUsage {
                    interval_ms: USAGE_WATCH_INTERVAL_MS,
                },
            ) { eprintln!("Node usage watch could not be queued: {error:?}"); }
        }
        rx
    };
    let _guard = UsageWatchGuard {
        hub: hub.clone(),
        connections,
        tenant: tenant.clone(),
        node_id: node_id.clone(),
    };
    if hub.mirror_matches(&binding)
        && let Some(frame) = hub.latest_machine_usage_frame(&tenant, &node_id)
        && let Ok(text) = serde_json::to_string(&frame)
        && socket.send(Message::Text(text.into())).await.is_err()
    {
        return;
    }
    let mut reauth = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            biased;
            inbound = socket.recv() => {
                match inbound {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Pong(_))) => {}
                }
            }
            _ = reauth.tick() => {
                let current = tokio::time::timeout(Duration::from_secs(5), async {
                    let principal = user_principal(&state, &headers, &tenant).await?;
                    require_node_owner(&state, &tenant, &node_id, &principal).await
                }).await;
                if !matches!(current, Ok(Ok(ref active)) if active.principal == binding.principal && active.membership_id == binding.membership_id) {
                    break;
                }
            }
            event = rx.recv() => {
                match event {
                    Ok(frame) => {
                        if !hub.mirror_matches(&binding) { break; }
                        let Ok(text) = serde_json::to_string(&frame) else { continue };
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn get_machine_inventory<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<node_inventory::InventoryQuery>,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let binding = match require_node_owner(&state, &tenant, &node_id, &principal).await {
        Ok(binding) => binding,
        Err(e) => return error(e),
    };
    if let Err(e) = query.validate() { return error(e); }
    let page = state.hub.read_inventory(&binding, &query);
    match page {
        Err(err) => error(err),
        Ok(Some(v)) => success(v),
        Ok(None) => success(json!({
            "machineId": node_id,
            "inventoryStale": false,
            "staleProviders": [],
            "sessions": [],
            "observation": {
                "status": "unavailable",
                "source": "server_mirror",
                "reason": "no_report"
            }
        })),
    }
}

/// Owner-only mirror of the Node's discovered project locations (ADR-0003).
async fn get_machine_projects<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let binding = match require_node_owner(&state, &tenant, &node_id, &principal).await {
        Ok(binding) => binding,
        Err(e) => return error(e),
    };
    match state
        .hub
        .mirror_matches(&binding)
        .then(|| state.hub.get_machine_projects(&tenant, &node_id))
        .flatten()
    {
        Some(v) => success(v),
        None => success(json!({
            "machineId": node_id,
            "projects": [],
            "observation": {
                "status": "unavailable",
                "source": "server_mirror",
                "reason": "no_report"
            }
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::node_stream::{NODE_STREAM_PROTOCOL_VERSION, NodeCapability};

    #[tokio::test]
    async fn session_bridge_requires_owner_binding_and_correlates_receipt() {
        use pharos_protocol::node_session::NodeSessionRequest;
        let hub = NodeStreamHub::new();
        let connections = MemoryConnectionHub::new();
        let (sender, mut outbound) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        connections.register_node("tenant", "node", sender).unwrap();
        let binding = NodeBinding { tenant: "tenant".into(), principal: "owner".into(), node_id: "node".into(), local_node_id: "local".into(), membership_id: "current".into() };
        hub.bind_mirror(&binding);
        hub.mark_online("tenant", "node");
        hub.set_policy("tenant", "node", NodeCapabilityPolicySummary { authorized_roots: vec![], enabled_capabilities: vec![NodeCapability::SessionChat], enabled_agents: vec![], updated_at_ms: 0 });
        let mut stale = binding.clone(); stale.membership_id = "old".into();
        let request = || NodeSessionRequest::History { session_id: "session".into() };
        assert_eq!(hub.session_request(&connections, &stale, "wrong", request()).await, Err(NodeOperationBridgeError::BindingMismatch));
        let waiting = hub.session_request(&connections, &binding, "operation", request());
        let reply = async {
            let frame = outbound.recv().await.unwrap();
            assert!(matches!(frame, NodeStreamServerFrame::Dispatch { ref operation_id, kind: NodeOperationKind::SessionRelay, .. } if operation_id == "operation"));
            hub.apply_client_frame(&binding, NodeStreamClientFrame::OperationReceipt { operation_id: "operation".into(), ok: true, result: Some(json!([{"turn":"canonical"}])), error_code: None, error_message: None });
        };
        let (result, ()) = tokio::join!(waiting, reply);
        assert_eq!(result.unwrap(), json!([{"turn":"canonical"}]));
        let waiting = hub.session_request(&connections, &binding, "uncertain", request());
        let reply = async {
            let _ = outbound.recv().await.unwrap();
            hub.apply_client_frame(&binding, NodeStreamClientFrame::OperationReceipt { operation_id: "uncertain".into(), ok: false, result: None, error_code: Some(NodeStreamErrorCode::OutcomeUnknown), error_message: None });
        };
        let (result, ()) = tokio::join!(waiting, reply);
        assert_eq!(result, Err(NodeOperationBridgeError::OutcomeUnknown));
    }

    #[tokio::test]
    async fn session_queue_full_and_closed_are_known_not_sent() {
        use pharos_protocol::node_session::NodeSessionRequest;
        let hub = NodeStreamHub::new();
        let connections = MemoryConnectionHub::new();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        sender.try_send(NodeStreamServerFrame::Ping { ts: 1 }).unwrap();
        connections.register_node("tenant", "node", sender).unwrap();
        let binding = NodeBinding { tenant: "tenant".into(), principal: "owner".into(), node_id: "node".into(), local_node_id: "local".into(), membership_id: "current".into() };
        hub.bind_mirror(&binding); hub.mark_online("tenant", "node");
        hub.set_policy("tenant", "node", NodeCapabilityPolicySummary { authorized_roots: vec![], enabled_capabilities: vec![NodeCapability::SessionChat], enabled_agents: vec![], updated_at_ms: 0 });
        let request = || NodeSessionRequest::Send { session_id: "session".into(), request_id: "request".into(), text: "hello".into() };
        assert_eq!(hub.session_request(&connections, &binding, "full", request()).await, Err(NodeOperationBridgeError::NodeOffline));
        assert!(!hub.inner.lock().unwrap().pending_operations.contains_key(&("tenant".into(), "node".into(), "full".into())));
        receiver.try_recv().unwrap();
        let pending = hub.session_request(&connections, &binding, "sent", request());
        let disconnect = async {
            assert!(matches!(receiver.recv().await, Some(NodeStreamServerFrame::Dispatch { .. })));
            hub.mark_offline("tenant", "node");
        };
        let (result, ()) = tokio::join!(pending, disconnect);
        assert_eq!(result, Err(NodeOperationBridgeError::OutcomeUnknown));
        hub.mark_online("tenant", "node");
        drop(receiver);
        assert_eq!(hub.session_request(&connections, &binding, "closed", request()).await, Err(NodeOperationBridgeError::NodeOffline));
    }

    #[tokio::test]
    async fn desktop_bridge_checks_capability_and_correlates_authenticated_receipt() {
        let hub = NodeStreamHub::new();
        let connections = MemoryConnectionHub::new();
        let (sender, mut outbound) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        connections.register_node("tenant", "node", sender).unwrap();
        let binding = NodeBinding {
            tenant: "tenant".into(),
            principal: "p".into(),
            node_id: "node".into(),
            local_node_id: "local".into(),
            membership_id: "m".into(),
        };
        hub.bind_mirror(&binding);
        hub.mark_online("tenant", "node");
        let request = NodeDesktopControlRequest {
            command: "version".into(),
            args: vec![],
            timeout_ms: None,
        };
        assert_eq!(
            hub.desktop_control(
                &connections,
                "tenant",
                "node",
                "p",
                "m",
                "op",
                request.clone()
            )
            .await,
            Err(NodeOperationBridgeError::CapabilityDisabled)
        );
        hub.set_policy(
            "tenant",
            "node",
            NodeCapabilityPolicySummary {
                authorized_roots: vec![],
                enabled_capabilities: vec![NodeCapability::DesktopControl],
                enabled_agents: vec![],
                updated_at_ms: 0,
            },
        );
        assert_eq!(
            hub.desktop_control(
                &connections,
                "tenant",
                "node",
                "other",
                "m",
                "op",
                request.clone()
            )
            .await,
            Err(NodeOperationBridgeError::BindingMismatch)
        );
        assert_eq!(
            hub.desktop_control(
                &connections,
                "tenant",
                "node",
                "p",
                "old-membership",
                "op",
                request.clone()
            )
            .await,
            Err(NodeOperationBridgeError::BindingMismatch)
        );
        let request_future =
            hub.desktop_control(&connections, "tenant", "node", "p", "m", "op", request);
        let node_future = async {
            let frame = outbound.recv().await.unwrap();
            assert!(matches!(frame, NodeStreamServerFrame::Dispatch {
                kind: NodeOperationKind::DesktopControl, ref operation_id, ..
            } if operation_id == "op"));
            let receipt = NodeStreamClientFrame::OperationReceipt {
                operation_id: "op".into(),
                ok: true,
                result: Some(
                    json!({"exitCode":0,"stdout":"1.3.1","stderr":"", "durationMs":2,"timedOut":false,"truncated":false}),
                ),
                error_code: None,
                error_message: None,
            };
            let mut other = binding.clone();
            other.node_id = "other".into();
            assert!(hub.apply_client_frame(&other, receipt.clone()));
            assert!(hub.apply_client_frame(&binding, receipt));
        };
        let (result, ()) = tokio::join!(request_future, node_future);
        assert_eq!(result.unwrap().stdout, "1.3.1");
    }

    #[test]
    fn origin_check_accepts_same_origin_get_without_origin_by_host_only() {
        let origins: HashSet<String> = ["https://mac-pro.example.ts.net".to_string()].into();
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "mac-pro.example.ts.net".parse().unwrap());
        assert!(origin_allowed(&h, &origins));
        h.insert(header::HOST, "evil.example".parse().unwrap());
        assert!(!origin_allowed(&h, &origins));
        h.insert(header::HOST, "mac-pro.example.ts.net".parse().unwrap());
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(
            !origin_allowed(&h, &origins),
            "explicit foreign Origin wins over Host"
        );
        h.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!origin_allowed(&h, &origins));
        assert!(!origin_allowed(&HeaderMap::new(), &origins));
    }

    #[test]
    fn machine_projects_mirror_rewrites_id_and_rejects_credentials() {
        use pharos_protocol::session_intent::{DiscoveredProject, MachineProjectsSnapshot};
        let hub = NodeStreamHub::new();
        let project = DiscoveredProject {
            path: "/work/pharos".into(),
            name: "pharos".into(),
            remote_key: Some("github.com/pai/pharos".into()),
            remote_url: Some("https://github.com/pai/pharos.git".into()),
            branch: Some("main".into()),
            kind: "git".into(),
            session_count: 3,
            last_active_at: None,
            agent_types: vec![],
        };
        let snapshot = MachineProjectsSnapshot {
            observation: None,
            machine_id: "local".into(),
            projects: vec![project.clone()],
        };
        assert!(hub.get_machine_projects("t", "n1").is_none());
        hub.upsert_machine_projects("t", "n1", NodeStreamHub::now_ms(), snapshot.clone())
            .unwrap();
        let read = hub.get_machine_projects("t", "n1").unwrap();
        assert_eq!(read["machineId"], "n1");
        assert_eq!(read["projects"][0]["remoteKey"], "github.com/pai/pharos");
        // Older observation does not replace newer.
        let mut older = snapshot.clone();
        older.projects.clear();
        hub.upsert_machine_projects("t", "n1", 1, older).unwrap();
        assert_eq!(
            hub.get_machine_projects("t", "n1").unwrap()["projects"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let mut leaky = snapshot.clone();
        leaky.projects[0].remote_url = Some("https://u:tok@github.com/pai/pharos.git".into());
        assert!(hub.upsert_machine_projects("t", "n2", 5, leaky).is_err());
        let mut relative = snapshot;
        relative.projects[0].path = "work/pharos".into();
        assert!(hub.upsert_machine_projects("t", "n2", 5, relative).is_err());
        assert!(hub.get_machine_projects("t", "n2").is_none());
        assert!(
            hub.get_machine_projects("other", "n1").is_none(),
            "tenant scoped"
        );
    }

    #[test]
    fn stale_non_offline_becomes_unknown() {
        let now = 1_000_000_i64;
        assert_eq!(
            NodeStreamHub::display_state("working", now - 121_000, now),
            "unknown"
        );
        assert_eq!(
            NodeStreamHub::display_state("offline", now - 500_000, now),
            "offline"
        );
        assert_eq!(
            NodeStreamHub::display_state("idle", now - 30_000, now),
            "idle"
        );
    }

    #[test]
    fn upsert_and_read_machine_usage_rewrites_local_id() {
        let hub = NodeStreamHub::new();
        let snapshot = MachineUsageSnapshot {
            observation: None,
            machine_id: "local".into(),
            display_name: "Desk".into(),
            reachable: true,
            updated_at: "2026-11-29T00:00:00Z".into(),
            providers: vec![],
            system_metrics: None,
        };
        assert!(hub.upsert_machine_usage("t", "n1", 100, snapshot).is_ok());
        let body = hub.get_machine_usage("t", "n1").unwrap();
        assert_eq!(body["machineId"], "n1");
        assert_eq!(body["displayName"], "Desk");
        assert!(
            hub.upsert_machine_inventory(
                "t",
                "n1",
                100,
                json!({"machineId":"local","inventoryStale":false,"sessions":[]})
            )
            .is_ok()
        );
        let inventory = hub.get_machine_inventory("t", "n1").unwrap();
        assert_eq!(inventory["machineId"], "n1");
    }

    fn usage_with_cpu(cpu: f64) -> MachineUsageSnapshot {
        MachineUsageSnapshot {
            observation: None,
            machine_id: "local".into(),
            display_name: "Desk".into(),
            reachable: true,
            updated_at: "2026-11-29T00:00:00Z".into(),
            providers: vec![],
            system_metrics: Some(MachineSystemMetrics {
                cpu_percent: Some(cpu),
                ..MachineSystemMetrics::default()
            }),
        }
    }

    #[test]
    fn usage_mirror_preserves_source_quality_when_aged_or_disconnected() {
        let hub = NodeStreamHub::new();
        let mut snapshot = usage_with_cpu(42.0);
        snapshot.observation = Some(pharos_protocol::session_intent::MachineObservation {
            status: "partial".into(), source: "owner".into(), sampled_at: None, reason: Some("partial_tokens".into()),
        });
        snapshot.system_metrics.as_mut().unwrap().observation = Some(pharos_protocol::session_intent::MachineObservation {
            status: "available".into(), source: "os".into(), sampled_at: None, reason: None,
        });
        hub.mark_online("t", "n");
        hub.upsert_machine_usage("t", "n", NodeStreamHub::now_ms(), snapshot.clone()).unwrap();
        let fresh = hub.get_machine_usage("t", "n").unwrap();
        assert_eq!(fresh["transportStale"], false);
        assert_eq!(fresh["observation"]["status"], "partial");
        assert_eq!(fresh["systemMetrics"]["observation"]["status"], "available");
        hub.mark_offline("t", "n");
        let disconnected = hub.get_machine_usage("t", "n").unwrap();
        assert_eq!(disconnected["transportStale"], true);
        assert_eq!(disconnected["observation"]["status"], "stale");
        assert_eq!(disconnected["sourceObservation"]["status"], "partial");
        assert_eq!(disconnected["systemMetrics"]["observation"]["status"], "stale");
        assert_eq!(disconnected["systemMetrics"]["sourceObservation"]["status"], "available");
        hub.upsert_machine_usage("t", "old", NodeStreamHub::now_ms() - 181_000, snapshot).unwrap();
        hub.mark_online("t", "old");
        assert_eq!(hub.get_machine_usage("t", "old").unwrap()["systemMetrics"]["observation"]["status"], "stale");
    }

    #[test]
    fn inventory_publication_and_reads_remain_bound_across_rebinding() {
        let hub = NodeStreamHub::new();
        let binding = |owner: &str| NodeBinding {
            tenant: "t".into(), node_id: "n".into(), local_node_id: "local".into(),
            principal: owner.into(), membership_id: format!("{owner}-membership"),
        };
        let a = binding("a");
        let b = binding("b");
        let report = |id: &str| json!({"machineId":"local", "inventoryStale":false,
            "sessions":[{"sessionId":id,"machineId":"local","agentType":"codex",
                "workspacePath":"/work","title":id,"status":"idle",
                "updatedAt":"2026-01-01T00:00:00Z","avatarSeed":id}]});
        hub.bind_mirror(&a);
        hub.upsert_machine_inventory("t", "n", 1, report("a-session")).unwrap();
        let key = ("t".to_owned(), "n".to_owned());
        let (old, generation) = {
            let g = hub.inner.lock().unwrap();
            (Arc::clone(g.machine_inventory.get(&key).unwrap()), g.binding_generations.get(&key).copied())
        };
        hub.bind_mirror(&b);
        hub.upsert_machine_inventory("t", "n", 2, report("b-session")).unwrap();
        let query: node_inventory::InventoryQuery = serde_json::from_value(json!({"limit":1})).unwrap();
        assert!(hub.read_inventory(&a, &query).unwrap().is_none());
        assert!(hub.inventory_session(&a, "b-session").unwrap().is_none());
        // Even returning to the same identity cannot revive an earlier in-flight build.
        hub.bind_mirror(&a);
        {
            let mut g = hub.inner.lock().unwrap();
            g.inventory_reservations.insert(key.clone(), old.snapshot_id);
        }
        assert!(hub.publish_inventory(key.clone(), generation, old.clone()).is_err());
        // A later reserved build must also prevent an older build publishing out of order.
        let current_generation = hub.inner.lock().unwrap().binding_generations.get(&key).copied();
        hub.inner.lock().unwrap().inventory_reservations.insert(key.clone(), old.snapshot_id + 1);
        assert!(hub.publish_inventory(key.clone(), current_generation, old).is_err());
        assert!(hub.inner.lock().unwrap().machine_inventory.get(&key).is_none());
    }

    #[test]
    fn inventory_pages_publish_atomically_and_cursor_stays_bound_to_snapshot() {
        let hub = NodeStreamHub::new();
        let page = |id: &str| {
            json!({
                "machineId": "local",
                "inventoryStale": false,
                "observation": {"status":"partial","source":"owner","reason":"unknown_provider"},
                "sourceComplete": false,
                "asOf": "2026-11-30T00:00:00Z",
                "sessions": [{
                    "sessionId": id, "machineId": "local", "agentType": "codex",
                    "workspacePath": "/work", "title": "Session", "status": "idle",
                    "updatedAt": "2026-11-30T00:00:00Z", "avatarSeed": "seed"
                }]
            })
        };
        let now = NodeStreamHub::now_ms();
        assert!(
            hub.stage_inventory_page("t", "n", now, 0, false, page("one"))
                .is_ok()
        );
        assert!(hub.get_machine_inventory("t", "n").is_none());
        assert!(
            hub.stage_inventory_page("t", "n", now, 2, true, page("gap"))
                .is_err()
        );
        assert!(
            hub.stage_inventory_page("t", "n", now, 1, true, page("two"))
                .is_ok()
        );
        let first = hub.get_machine_inventory("t", "n").unwrap();
        let cursor = first["nextCursor"].as_str().unwrap();
        assert_eq!(first["snapshotRows"], 2);
        assert!(first.get("totalSessions").is_none());
        assert_eq!(first["transportTruncated"], false);
        assert_eq!(first["observation"]["reason"], "unknown_provider");
        assert_eq!(first["sourceComplete"], false);
        assert!(matches!(
            hub.get_inventory_page("t", "other", Some(cursor)),
            Err(E::InventoryExpired)
        ));
        assert!(
            hub.stage_inventory_page("t", "n", now + 1, 0, true, page("new"))
                .is_ok()
        );
        let second = hub
            .get_inventory_page("t", "n", Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(second["sessions"][0]["sessionId"], "two");
        assert_eq!(second["snapshotId"], first["snapshotId"]);
        assert!(second["nextCursor"].is_null());
        assert!(
            hub.stage_inventory_page("t", "n", now + 2, 0, true, page("newest"))
                .is_ok()
        );
        assert!(matches!(
            hub.get_inventory_page("t", "n", Some(cursor)),
            Err(E::InventoryExpired)
        ));
    }

    #[test]
    fn rejects_typed_report_payload_with_correlatable_id() {
        let invalid =
            r#"{"type":"machineInventoryPage","observedAtMs":123,"pageIndex":1,"isLast":"bad"}"#;
        assert!(serde_json::from_str::<NodeStreamClientFrame>(invalid).is_err());
        assert_eq!(
            rejected_report_key(invalid),
            Some(("machineInventoryPage", "123:1".into()))
        );
        assert_eq!(rejected_report_key(r#"{"type":"machineUsage"}"#), None);
    }

    #[test]
    fn upsert_and_read_machine_usage_ring_caps_at_32() {
        let hub = NodeStreamHub::new();
        for i in 0..40 {
            hub.upsert_machine_usage("t", "n1", i, usage_with_cpu(i as f64))
                .unwrap();
        }
        let guard = hub.inner.lock().unwrap();
        let rec = guard.machine_usage.get(&("t".into(), "n1".into())).unwrap();
        assert_eq!(rec.ring.len(), USAGE_RING_CAP);
        assert!(rec.ring.front().unwrap().0 <= rec.ring.back().unwrap().0);
        assert_eq!(rec.ring.back().unwrap().0, rec.received_at_ms);
        assert_eq!(rec.ring.front().unwrap().1.cpu_percent, Some(8.0));
        drop(guard);

        let (mut rx, started) = hub.subscribe_machine_usage("t", "n1");
        assert!(started);
        hub.upsert_machine_usage("t", "n1", 40, usage_with_cpu(1.0))
            .unwrap();
        let frame = rx.try_recv().unwrap();
        assert_eq!(frame["type"], "machineUsage");
        assert!(frame["observedAtMs"].as_i64().unwrap() > 40);
        assert_eq!(frame["snapshot"]["machineId"], "n1");
        assert_eq!(frame["snapshot"]["systemMetrics"]["cpuPercent"], 1.0);
        let guard = hub.inner.lock().unwrap();
        let rec = guard.machine_usage.get(&("t".into(), "n1".into())).unwrap();
        assert_eq!(rec.ring.len(), USAGE_RING_CAP);
        assert_eq!(rec.ring.front().unwrap().1.cpu_percent, Some(9.0));
        assert_eq!(rec.ring.back().unwrap().0, rec.received_at_ms);
        assert_eq!(frame["observedAtMs"].as_i64(), Some(rec.received_at_ms));
    }

    #[test]
    fn upsert_and_read_machine_usage_watch_refcount_flips() {
        let hub = NodeStreamHub::new();
        let (rx_a, started) = hub.subscribe_machine_usage("t", "n1");
        assert!(started);
        let (rx_b, started) = hub.subscribe_machine_usage("t", "n1");
        assert!(!started);
        assert_eq!(
            *hub.inner
                .lock()
                .unwrap()
                .watch_refcount
                .get(&("t".into(), "n1".into()))
                .unwrap(),
            2
        );
        assert!(!hub.unsubscribe_machine_usage("t", "n1"));
        assert!(hub.unsubscribe_machine_usage("t", "n1"));
        assert!(
            hub.inner
                .lock()
                .unwrap()
                .watch_refcount
                .get(&("t".into(), "n1".into()))
                .is_none()
        );
        assert!(
            hub.inner
                .lock()
                .unwrap()
                .usage_watchers
                .get(&("t".into(), "n1".into()))
                .is_none()
        );
        drop(rx_a);
        drop(rx_b);
        let (_rx_c, started) = hub.subscribe_machine_usage("t", "n1");
        assert!(started);
        assert!(!hub.unsubscribe_machine_usage("t", "other"));
    }

    #[test]
    fn upsert_and_read_agent_status() {
        let hub = NodeStreamHub::new();
        assert_eq!(
            hub.upsert_agent_status("t", "n", "s1", "working", 100, None, None, None),
            Ok(true)
        );
        assert_eq!(
            hub.upsert_agent_status("t", "n", "s1", "bogus", 200, None, None, None),
            Err(())
        );
        // Older observation must not clobber and is not a push.
        assert_eq!(
            hub.upsert_agent_status("t", "n", "s1", "idle", 50, None, None, None),
            Ok(false)
        );
        let v = hub.get_agent_status("t", "n", "s1").unwrap();
        assert_eq!(v["state"], "working");
        assert_eq!(v["observedAtMs"], 100);
    }

    #[test]
    fn status_push_only_on_state_or_percent_change() {
        let hub = NodeStreamHub::new();
        assert_eq!(
            hub.upsert_agent_status(
                "t",
                "n",
                "s1",
                "working",
                100,
                Some(10),
                Some(100),
                Some(10)
            ),
            Ok(true)
        );
        // Same state + percent, newer tokens → no push.
        assert_eq!(
            hub.upsert_agent_status(
                "t",
                "n",
                "s1",
                "working",
                200,
                Some(11),
                Some(100),
                Some(10)
            ),
            Ok(false)
        );
        // Percent change → push.
        assert_eq!(
            hub.upsert_agent_status(
                "t",
                "n",
                "s1",
                "working",
                300,
                Some(40),
                Some(100),
                Some(40)
            ),
            Ok(true)
        );
        // State change → push.
        assert_eq!(
            hub.upsert_agent_status("t", "n", "s1", "idle", 400, None, None, None),
            Ok(true)
        );
    }

    #[test]
    fn apply_hello_and_agent_status_frame() {
        let hub = NodeStreamHub::new();
        let binding = NodeBinding {
            tenant: "t".into(),
            principal: "p".into(),
            node_id: "ed25519:abc".into(),
            local_node_id: "local".into(),
            membership_id: "m".into(),
        };
        let summary = NodeCapabilityPolicySummary {
            authorized_roots: vec!["/work".into()],
            enabled_capabilities: vec![NodeCapability::SessionChat],
            enabled_agents: vec!["codex".into()],
            updated_at_ms: 1,
        };
        assert!(hub.apply_client_frame(
            &binding,
            NodeStreamClientFrame::Hello {
                protocol_version: NODE_STREAM_PROTOCOL_VERSION,
                node_id: binding.node_id.clone(),
                policy_summary: summary,
            }
        ));
        let now = NodeStreamHub::now_ms();
        assert!(hub.apply_client_frame(
            &binding,
            NodeStreamClientFrame::AgentStatus {
                pharos_session_id: "sess".into(),
                state: "waiting_human".into(),
                observed_at_ms: now,
                context_used_tokens: Some(80_000),
                context_window_tokens: Some(200_000),
                context_percent: None,
            }
        ));
        let caps = hub.capabilities("t", &binding.node_id);
        assert_eq!(caps["online"], true);
        assert!(caps["policySummary"].is_object());
        let st = hub.get_agent_status("t", &binding.node_id, "sess").unwrap();
        assert_eq!(st["state"], "waiting_human");
        assert_eq!(st["displayState"], "waiting_human");
        assert_eq!(st["observedAtMs"], now);
        assert_eq!(st["contextUsedTokens"], 80_000);
        assert_eq!(st["contextWindowTokens"], 200_000);
        assert_eq!(st["contextPercent"], 40);
    }
}
