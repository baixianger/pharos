//! Outbound WSS Execution Node stream + ADR-0016 agent-status mirror (Server side).
//!
//! Node credentials open `/nodes/me/stream`. Client frames may include `agentStatus`,
//! `machineUsage`, and `machineInventory` (display-only). Server stores the latest
//! status per `(tenant, node, session)` and machine mirrors per `(tenant, node)`.
//! Status / usage never authorize delivery.
use crate::nodes::verify_node_membership;
use crate::server_identity::{
    ReadError,
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use pharos_api::{CONTRACTS_VERSION, MACHINE_INVENTORY_MAX_BYTES, MachineSessionsResponse};
use pharos_protocol::node_stream::{
    NodeCapabilityPolicySummary, NodeStreamClientFrame, NodeStreamServerFrame,
};
use pharos_protocol::session_intent::{
    MachineProjectsSnapshot, MachineSystemMetrics, MachineUsageSnapshot,
};
use pharos_server::{
    nodes::{NodeBinding, NodeError, NodeStore},
    tenant_access::{AccessError, MembershipAuthority},
    TenantId,
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::broadcast;

pub const STATUS_STALE: Duration = Duration::from_secs(120);
/// Mirrored machine usage older than this is served with observation.status=stale.
pub const MACHINE_MIRROR_STALE: Duration = Duration::from_secs(180);
const MACHINE_USAGE_MAX_BYTES: usize = 256 * 1024;
const USAGE_RING_CAP: usize = 32;
const USAGE_BROADCAST_CAP: usize = 16;
/// Cadence advertised to the Node while at least one browser watches usage.
const USAGE_WATCH_INTERVAL_MS: u64 = 3_000;
const MACHINE_PROJECTS_MAX_BYTES: usize = 256 * 1024;
use crate::connection_hub::{
    ConnectionHub, DEFAULT_HEARTBEAT_INTERVAL_MS, InboundHandler, InboundNodeFrame,
    MemoryConnectionHub, PresenceEvent, dispatch_pending,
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
    snapshot: MachineUsageSnapshot,
    /// Recent hardware samples, oldest first. Capped at [`USAGE_RING_CAP`].
    ring: VecDeque<(i64, MachineSystemMetrics)>,
}

#[derive(Debug, Clone)]
struct MachineProjectsRecord {
    observed_at_ms: i64,
    snapshot: MachineProjectsSnapshot,
}

#[derive(Debug, Clone)]
struct MachineInventoryRecord {
    observed_at_ms: i64,
    inventory: MachineSessionsResponse,
}

#[derive(Default)]
struct HubInner {
    /// Online nodes currently holding a stream (advisory).
    online: HashSet<(String, String)>,
    last_seen: HashMap<(String, String), i64>,
    /// Advisory policy summaries from Hello / PolicyUpdate.
    policies: HashMap<(String, String), NodeCapabilityPolicySummary>,
    /// Latest agent status: (tenant, node_id, pharos_session_id) → record.
    statuses: HashMap<(String, String, String), StatusRecord>,
    /// Latest machine usage: (tenant, node_id) → record.
    machine_usage: HashMap<(String, String), MachineUsageRecord>,
    /// Latest machine inventory: (tenant, node_id) → record.
    machine_inventory: HashMap<(String, String), MachineInventoryRecord>,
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
}

impl NodeStreamHub {
    pub fn new() -> Self {
        Self::default()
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

    pub fn mark_online(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            let key = (tenant.to_owned(), node_id.to_owned());
            g.last_seen.insert(key.clone(), Self::now_ms() / 1000);
            g.online.insert(key);
        }
    }

    pub fn mark_offline(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.online.remove(&(tenant.to_owned(), node_id.to_owned()));
        }
    }

    fn touch_node(&self, tenant: &str, node_id: &str) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(last_seen) = g.last_seen.get_mut(&(tenant.to_owned(), node_id.to_owned()))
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
        let name = g.machine_usage.get(&key).map(|row| row.snapshot.display_name.trim())
            .filter(|name| !name.is_empty() && *name != node_id && name.len() <= 200
                && !name.chars().any(char::is_control))
            .map(str::to_owned);
        Some((g.online.contains(&key), last_seen, name))
    }

    pub fn set_policy(&self, tenant: &str, node_id: &str, summary: NodeCapabilityPolicySummary) {
        if let Ok(mut g) = self.inner.lock() {
            g.policies
                .insert((tenant.to_owned(), node_id.to_owned()), summary);
        }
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
        if let Some(metrics) = snapshot.system_metrics.clone() {
            ring.push_back((observed_at_ms, metrics));
            while ring.len() > USAGE_RING_CAP {
                ring.pop_front();
            }
        }
        let frame = machine_usage_frame(observed_at_ms, &snapshot);
        g.machine_usage.insert(
            key.clone(),
            MachineUsageRecord {
                observed_at_ms,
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
        if tenant.is_empty() || node_id.is_empty() || node_id.len() > 512 || observed_at_ms < 0 {
            return Err(());
        }
        let encoded = serde_json::to_vec(&inventory).map_err(|_| ())?;
        if encoded.len() > MACHINE_INVENTORY_MAX_BYTES {
            return Err(());
        }
        let mut parsed: MachineSessionsResponse = serde_json::from_value(inventory).map_err(|_| ())?;
        if parsed.total_sessions.is_some_and(|total| total <= parsed.sessions.len()) {
            return Err(());
        }
        parsed.machine_id = node_id.to_owned();
        for session in &mut parsed.sessions {
            session.machine_id = node_id.to_owned();
        }
        let Ok(mut g) = self.inner.lock() else {
            return Err(());
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        if let Some(prev) = g.machine_inventory.get(&key)
            && prev.observed_at_ms > observed_at_ms
        {
            return Ok(());
        }
        g.machine_inventory.insert(
            key,
            MachineInventoryRecord {
                observed_at_ms,
                inventory: parsed,
            },
        );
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
            !p.path.starts_with('/')
                || p.remote_url.as_deref().is_some_and(|u| u.contains('@'))
        }) {
            return Err(());
        }
        let Ok(mut g) = self.inner.lock() else {
            return Err(());
        };
        let key = (tenant.to_owned(), node_id.to_owned());
        if let Some(prev) = g.machine_projects.get(&key)
            && prev.observed_at_ms > observed_at_ms
        {
            return Ok(());
        }
        g.machine_projects.insert(
            key,
            MachineProjectsRecord {
                observed_at_ms,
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
        if Self::now_ms().saturating_sub(rec.observed_at_ms) >= MACHINE_MIRROR_STALE.as_millis() as i64 {
            let mut obs = snapshot.observation.unwrap_or(pharos_protocol::session_intent::MachineObservation {
                status: "stale".into(),
                source: "server_mirror".into(),
                sampled_at: None,
                reason: None,
            });
            obs.status = "stale".into();
            snapshot.observation = Some(obs);
        }
        serde_json::to_value(snapshot).ok()
    }

    pub fn get_machine_usage(&self, tenant: &str, node_id: &str) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g.machine_usage.get(&(tenant.to_owned(), node_id.to_owned()))?;
        let snapshot = staleness_adjusted_usage(rec.observed_at_ms, rec.snapshot.clone());
        serde_json::to_value(snapshot).ok()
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
        let snapshot = staleness_adjusted_usage(rec.observed_at_ms, rec.snapshot.clone());
        Some(machine_usage_frame(rec.observed_at_ms, &snapshot))
    }

    pub fn get_machine_inventory(&self, tenant: &str, node_id: &str) -> Option<serde_json::Value> {
        let g = self.inner.lock().ok()?;
        let rec = g
            .machine_inventory
            .get(&(tenant.to_owned(), node_id.to_owned()))?;
        let mut inventory = rec.inventory.clone();
        let now = Self::now_ms();
        if now.saturating_sub(rec.observed_at_ms) >= MACHINE_MIRROR_STALE.as_millis() as i64 {
            inventory.inventory_stale = true;
            let mut obs = inventory.observation.unwrap_or(pharos_protocol::session_intent::MachineObservation {
                status: "stale".into(),
                source: "server_mirror".into(),
                sampled_at: None,
                reason: None,
            });
            obs.status = "stale".into();
            inventory.observation = Some(obs);
        }
        serde_json::to_value(inventory).ok()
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
            NodeStreamClientFrame::Hello {
                node_id,
                policy_summary,
                ..
            } => {
                if node_id != binding.node_id {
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
            NodeStreamClientFrame::MachineProjects {
                observed_at_ms,
                snapshot,
            } => self
                .upsert_machine_projects(&binding.tenant, &binding.node_id, observed_at_ms, snapshot)
                .is_ok(),
            NodeStreamClientFrame::Pong { .. }
            | NodeStreamClientFrame::OperationAck { .. }
            | NodeStreamClientFrame::StreamChunk { .. }
            | NodeStreamClientFrame::OperationReceipt { .. } => true,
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
    if NodeStreamHub::now_ms().saturating_sub(observed_at_ms) >= MACHINE_MIRROR_STALE.as_millis() as i64
    {
        let mut obs = snapshot.observation.unwrap_or(pharos_protocol::session_intent::MachineObservation {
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
    }
    snapshot
}

struct StreamState<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    nodes: NodeStore,
    hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    origins: HashSet<String>,
}

#[derive(Clone, Copy)]
enum E {
    Unauthorized,
    Invalid,
    Forbidden,
    NotFound,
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
        (None, None) => host_matches_allowed_origins(h, origins),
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
    let state = Arc::new(StreamState {
        bridge,
        nodes,
        hub,
        connections: Arc::new(MemoryConnectionHub::new()),
        origins,
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/stream",
            get(connect_stream::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/capabilities",
            get(get_capabilities::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/{node_id}/sessions/{session_id}/status",
            get(get_session_status::<S, A>),
        )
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
    ws.on_upgrade(move |socket| handle_socket(socket, binding, hub, connections))
}

/// Connection-layer socket task: owns the WebSocket, heartbeats, and Hub I/O.
/// Business logic only sees frames via [`InboundHandler`] / [`NodeStreamHub`].
async fn handle_socket(
    mut socket: WebSocket,
    binding: NodeBinding,
    business: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
) {
    let (outbound_tx, mut outbound_rx) = tokio::sync::mpsc::unbounded_channel();
    if connections
        .register_node(&binding.tenant, &binding.node_id, outbound_tx)
        .is_err()
    {
        return;
    }
    dispatch_pending(connections.as_ref(), &business);

    let welcome = NodeStreamServerFrame::Welcome {
        heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
    };
    if connections
        .send_to_node(&binding.tenant, &binding.node_id, welcome)
        .is_err()
    {
        connections.unregister_node(&binding.tenant, &binding.node_id);
        dispatch_pending(connections.as_ref(), &business);
        return;
    }

    let mut heartbeat =
        tokio::time::interval(Duration::from_millis(HEARTBEAT_INTERVAL_MS.max(1_000)));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Skip the immediate first tick so Welcome is not followed by an instant Ping.
    heartbeat.tick().await;
    let mut last_activity = tokio::time::Instant::now();

    loop {
        tokio::select! {
            biased;
            outbound = outbound_rx.recv() => {
                let Some(frame) = outbound else { break; };
                let Ok(text) = serde_json::to_string(&frame) else { break; };
                if socket.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if last_activity.elapsed() >= STATUS_STALE {
                    break;
                }
                let ts = NodeStreamHub::now_ms();
                if connections
                    .send_to_node(
                        &binding.tenant,
                        &binding.node_id,
                        NodeStreamServerFrame::Ping { ts },
                    )
                    .is_err()
                {
                    break;
                }
            }
            inbound = socket.recv() => {
                let Some(Ok(msg)) = inbound else { break; };
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Close(_) => break,
                    Message::Ping(p) => {
                        let _ = socket.send(Message::Pong(p)).await;
                        continue;
                    }
                    Message::Pong(_) | Message::Binary(_) => continue,
                };
                let Ok(frame) = serde_json::from_str::<NodeStreamClientFrame>(&text) else {
                    continue;
                };
                last_activity = tokio::time::Instant::now();
                business.touch_node(&binding.tenant, &binding.node_id);
                if matches!(frame, NodeStreamClientFrame::Pong { .. }) {
                    continue;
                }
                connections.push_inbound(InboundNodeFrame {
                    tenant: binding.tenant.clone(),
                    node_id: binding.node_id.clone(),
                    frame,
                });
                dispatch_pending(connections.as_ref(), &business);
            }
        }
    }

    connections.unregister_node(&binding.tenant, &binding.node_id);
    dispatch_pending(connections.as_ref(), &business);
}

async fn get_capabilities<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = user_principal(&state, &headers, &tenant).await {
        return error(e);
    }
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    success(state.hub.capabilities(&tenant, &node_id))
}

async fn get_session_status<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node_id, session_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = user_principal(&state, &headers, &tenant).await {
        return error(e);
    }
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    match state.hub.get_agent_status(&tenant, &node_id, &session_id) {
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
fn require_node_owner<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    state: &StreamState<S, A>,
    tenant: &str,
    node_id: &str,
    principal: &str,
) -> Result<(), E> {
    match state.nodes.active_binding(tenant, node_id) {
        Ok(binding) if binding.principal == principal => Ok(()),
        Ok(_) => Err(E::Forbidden),
        Err(NodeError::Denied) => Err(E::NotFound),
        Err(NodeError::Conflict) => Err(E::Forbidden),
        Err(_) => Err(E::Unavailable),
    }
}

async fn get_machine_usage<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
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
    if let Err(e) = require_node_owner(&state, &tenant, &node_id, &principal) {
        return error(e);
    }
    match state.hub.get_machine_usage(&tenant, &node_id) {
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
            let _ = self.connections.send_to_node(
                &self.tenant,
                &self.node_id,
                NodeStreamServerFrame::UnwatchMachineUsage {},
            );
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
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    if let Err(e) = require_node_owner(&state, &tenant, &node_id, &principal) {
        return error(e);
    }
    let hub = state.hub.clone();
    let connections = state.connections.clone();
    ws.on_upgrade(move |socket| handle_usage_stream(socket, hub, connections, tenant, node_id))
}

async fn handle_usage_stream(
    mut socket: WebSocket,
    hub: NodeStreamHub,
    connections: Arc<MemoryConnectionHub>,
    tenant: String,
    node_id: String,
) {
    let mut rx = {
        let _fanout = hub
            .usage_fanout
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (rx, started) = hub.subscribe_machine_usage(&tenant, &node_id);
        if started {
            let _ = connections.send_to_node(
                &tenant,
                &node_id,
                NodeStreamServerFrame::WatchMachineUsage {
                    interval_ms: USAGE_WATCH_INTERVAL_MS,
                },
            );
        }
        rx
    };
    let _guard = UsageWatchGuard {
        hub: hub.clone(),
        connections,
        tenant: tenant.clone(),
        node_id: node_id.clone(),
    };
    if let Some(frame) = hub.latest_machine_usage_frame(&tenant, &node_id)
        && let Ok(text) = serde_json::to_string(&frame)
        && socket.send(Message::Text(text.into())).await.is_err()
    {
        return;
    }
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
            event = rx.recv() => {
                match event {
                    Ok(frame) => {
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
) -> Response {
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    if let Err(e) = require_node_owner(&state, &tenant, &node_id, &principal) {
        return error(e);
    }
    match state.hub.get_machine_inventory(&tenant, &node_id) {
        Some(v) => success(v),
        None => success(json!({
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
    if let Err(e) = require_node_owner(&state, &tenant, &node_id, &principal) {
        return error(e);
    }
    match state.hub.get_machine_projects(&tenant, &node_id) {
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
        assert!(!origin_allowed(&h, &origins), "explicit foreign Origin wins over Host");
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
        hub.upsert_machine_projects("t", "n1", NodeStreamHub::now_ms(), snapshot.clone()).unwrap();
        let read = hub.get_machine_projects("t", "n1").unwrap();
        assert_eq!(read["machineId"], "n1");
        assert_eq!(read["projects"][0]["remoteKey"], "github.com/pai/pharos");
        // Older observation does not replace newer.
        let mut older = snapshot.clone();
        older.projects.clear();
        hub.upsert_machine_projects("t", "n1", 1, older).unwrap();
        assert_eq!(hub.get_machine_projects("t", "n1").unwrap()["projects"].as_array().unwrap().len(), 1);
        let mut leaky = snapshot.clone();
        leaky.projects[0].remote_url = Some("https://u:tok@github.com/pai/pharos.git".into());
        assert!(hub.upsert_machine_projects("t", "n2", 5, leaky).is_err());
        let mut relative = snapshot;
        relative.projects[0].path = "work/pharos".into();
        assert!(hub.upsert_machine_projects("t", "n2", 5, relative).is_err());
        assert!(hub.get_machine_projects("t", "n2").is_none());
        assert!(hub.get_machine_projects("other", "n1").is_none(), "tenant scoped");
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
    fn upsert_and_read_machine_usage_ring_caps_at_32() {
        let hub = NodeStreamHub::new();
        for i in 0..40 {
            hub.upsert_machine_usage("t", "n1", i, usage_with_cpu(i as f64))
                .unwrap();
        }
        let guard = hub.inner.lock().unwrap();
        let rec = guard
            .machine_usage
            .get(&("t".into(), "n1".into()))
            .unwrap();
        assert_eq!(rec.ring.len(), USAGE_RING_CAP);
        assert_eq!(rec.ring.front().unwrap().0, 8);
        assert_eq!(rec.ring.back().unwrap().0, 39);
        assert_eq!(rec.ring.front().unwrap().1.cpu_percent, Some(8.0));
        drop(guard);

        let (mut rx, started) = hub.subscribe_machine_usage("t", "n1");
        assert!(started);
        hub.upsert_machine_usage("t", "n1", 40, usage_with_cpu(1.0))
            .unwrap();
        let frame = rx.try_recv().unwrap();
        assert_eq!(frame["type"], "machineUsage");
        assert_eq!(frame["observedAtMs"], 40);
        assert_eq!(frame["snapshot"]["machineId"], "n1");
        assert_eq!(frame["snapshot"]["systemMetrics"]["cpuPercent"], 1.0);
        let guard = hub.inner.lock().unwrap();
        let rec = guard
            .machine_usage
            .get(&("t".into(), "n1".into()))
            .unwrap();
        assert_eq!(rec.ring.len(), USAGE_RING_CAP);
        assert_eq!(rec.ring.front().unwrap().0, 9);
        assert_eq!(rec.ring.back().unwrap().0, 40);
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
