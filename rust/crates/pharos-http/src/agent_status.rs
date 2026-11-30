//! ADR-0016 agent display-status intake on the owner/Node HTTP surface.
//!
//! Hooks report `(vendor?, vendorSessionId, state)`. This module resolves a
//! local Session by `native_id`, drops unbound reports, coalesces per-session
//! writes (~1s), caps Node-wide rate, and overlays ~2 minute staleness as
//! `unknown`. Status is display-only and never authorizes delivery.
use crate::error::{ApiError, ApiResult};
use crate::services::{ProviderHookRequest, SessionService};
use crate::state::{AppState, NodeState};
use axum::extract::{Query, State};
use axum::routing::post;
use axum::{Json, Router};
use pharos_api::{PharosApiError, SessionActivityStatus, SessionSummary};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STATUS_STALE: Duration = Duration::from_secs(120);
pub const SESSION_COALESCE: Duration = Duration::from_secs(1);
pub const NODE_RATE_WINDOW: Duration = Duration::from_secs(1);
pub const NODE_RATE_MAX: usize = 30;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentStatusReport {
    pub vendor_session_id: String,
    pub state: String,
    #[serde(default)]
    pub hook_event_name: Option<String>,
    #[serde(default)]
    pub vendor: Option<String>,
    /// Display-only; omit when unknown. Never authorizes delivery.
    #[serde(default)]
    pub used_tokens: Option<u64>,
    #[serde(default)]
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatusResponse {
    pub accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coalesced: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_event_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_used_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentStatusQuery {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub vendor_session_id: Option<String>,
}

#[derive(Debug, Clone)]
struct Observation {
    session_id: String,
    vendor_session_id: String,
    status: SessionActivityStatus,
    observed_at: Instant,
    last_write: Instant,
    context_used_tokens: Option<u64>,
    context_window_tokens: Option<u64>,
    context_percent: Option<u8>,
}

/// Accepted status waiting for Node→Server `agentStatus` frame sync.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundAgentStatus {
    pub session_id: String,
    pub state: String,
    pub observed_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_used_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<u8>,
}

fn normalize_context(
    used: Option<u64>,
    window: Option<u64>,
) -> (Option<u64>, Option<u64>, Option<u8>) {
    match pharos_protocol::session_surface::context_fill_percent(used, window) {
        Some(percent) => (used, window, Some(percent)),
        None => (None, None, None),
    }
}

#[derive(Default)]
struct GateInner {
    by_session: HashMap<String, Observation>,
    by_vendor: HashMap<String, String>,
    node_writes: VecDeque<Instant>,
    pending_outbound: VecDeque<OutboundAgentStatus>,
}

/// Per-Node coalesce / rate-limit / observation clock for ADR-0016.
#[derive(Clone, Default)]
pub struct AgentStatusGate {
    inner: Arc<Mutex<GateInner>>,
    durable: Option<Arc<Mutex<rusqlite::Connection>>>,
}

impl AgentStatusGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let db = rusqlite::Connection::open(path).map_err(|error| error.to_string())?;
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS status_outbox (session_id TEXT PRIMARY KEY, observed_at_ms INTEGER NOT NULL, payload TEXT NOT NULL, pending INTEGER NOT NULL);")
            .map_err(|error| error.to_string())?;
        Ok(Self {
            inner: Arc::new(Mutex::new(GateInner::default())),
            durable: Some(Arc::new(Mutex::new(db))),
        })
    }

    fn persist_outbound(&self, item: &mut OutboundAgentStatus) -> Result<(), String> {
        let Some(db) = &self.durable else {
            return Ok(());
        };
        let mut db = db.lock().map_err(|_| "status outbox lock failed")?;
        let tx = db.transaction().map_err(|error| error.to_string())?;
        tx.execute("DELETE FROM status_outbox WHERE session_id IN (SELECT session_id FROM status_outbox WHERE pending = 0 AND session_id != ?1 ORDER BY observed_at_ms LIMIT MAX((SELECT COUNT(*) FROM status_outbox) - 19999, 0))", [&item.session_id]).map_err(|error| error.to_string())?;
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM status_outbox WHERE session_id != ?1",
                [&item.session_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if count >= 20_000 {
            return Err("status outbox capacity reached".into());
        }
        let previous: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(observed_at_ms), -1) FROM status_outbox WHERE session_id=?1",
                [&item.session_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let observed_at_ms = i64::try_from(item.observed_at_ms)
            .map_err(|_| "status timestamp out of range")?
            .max(
                previous
                    .checked_add(1)
                    .ok_or("status timestamp exhausted")?,
            );
        item.observed_at_ms = observed_at_ms as u64;
        let payload = serde_json::to_string(item).map_err(|error| error.to_string())?;
        tx.execute("INSERT INTO status_outbox (session_id, observed_at_ms, payload, pending) VALUES (?1, ?2, ?3, 1) ON CONFLICT(session_id) DO UPDATE SET observed_at_ms=excluded.observed_at_ms, payload=excluded.payload, pending=1", rusqlite::params![item.session_id, observed_at_ms, payload]).map_err(|error| error.to_string())?;
        tx.commit().map_err(|error| error.to_string())
    }

    fn map_state(raw: &str) -> Result<SessionActivityStatus, PharosApiError> {
        match raw.trim() {
            "idle" => Ok(SessionActivityStatus::Idle),
            "working" => Ok(SessionActivityStatus::Working),
            "waiting_human" => Ok(SessionActivityStatus::NeedsHuman),
            "offline" => Ok(SessionActivityStatus::Stopped),
            "unknown" => Ok(SessionActivityStatus::Unknown),
            other => Err(PharosApiError::InvalidRequest {
                message: format!(
                    "state must be idle|working|waiting_human|offline|unknown; got `{other}`"
                ),
            }),
        }
    }

    pub fn wire_state(status: SessionActivityStatus) -> &'static str {
        match status {
            SessionActivityStatus::Idle => "idle",
            SessionActivityStatus::Working => "working",
            SessionActivityStatus::NeedsHuman => "waiting_human",
            SessionActivityStatus::Stopped => "offline",
            SessionActivityStatus::Unknown => "unknown",
        }
    }

    pub fn display_status(
        status: SessionActivityStatus,
        observed_at: Instant,
        now: Instant,
    ) -> SessionActivityStatus {
        if status == SessionActivityStatus::Stopped {
            return status;
        }
        if now.saturating_duration_since(observed_at) >= STATUS_STALE {
            SessionActivityStatus::Unknown
        } else {
            status
        }
    }

    pub fn overlay_summary(&self, mut summary: SessionSummary) -> SessionSummary {
        let Ok(guard) = self.inner.lock() else {
            return summary;
        };
        let Some(obs) = guard.by_session.get(&summary.session_id) else {
            return summary;
        };
        summary.status = Self::display_status(obs.status, obs.observed_at, Instant::now());
        summary
    }

    /// Return pending observations until the Server acknowledges them.
    pub fn take_outbound(&self, max: usize) -> Result<Vec<OutboundAgentStatus>, String> {
        if let Some(db) = &self.durable {
            let db = db.lock().map_err(|_| "status outbox lock failed")?;
            let mut statement = db.prepare(
                "SELECT payload FROM status_outbox WHERE pending=1 ORDER BY observed_at_ms, session_id LIMIT ?1",
            ).map_err(|_| "status outbox query failed")?;
            let rows = statement
                .query_map([max.min(i64::MAX as usize) as i64], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|_| "status outbox query failed")?;
            return rows
                .map(|row| {
                    let payload = row.map_err(|_| "status outbox read failed")?;
                    serde_json::from_str(&payload)
                        .map_err(|_| "status outbox payload is invalid".into())
                })
                .collect();
        }
        let guard = self.inner.lock().map_err(|_| "status outbox lock failed")?;
        Ok(guard.pending_outbound.iter().take(max).cloned().collect())
    }

    pub fn replay_outbound(&self) -> Result<(), String> {
        if let Some(db) = &self.durable {
            let db = db.lock().map_err(|_| "status outbox lock failed")?;
            db.execute("UPDATE status_outbox SET pending=1", [])
                .map_err(|error| error.to_string())?;
            return Ok(());
        }
        if let Ok(mut guard) = self.inner.lock() {
            let observations: Vec<_> = guard
                .by_session
                .values()
                .map(|obs| OutboundAgentStatus {
                    session_id: obs.session_id.clone(),
                    state: Self::wire_state(obs.status).to_owned(),
                    observed_at_ms: instant_to_epoch_ms(obs.observed_at),
                    context_used_tokens: obs.context_used_tokens,
                    context_window_tokens: obs.context_window_tokens,
                    context_percent: obs.context_percent,
                })
                .collect();
            for item in observations {
                if !guard
                    .pending_outbound
                    .iter()
                    .any(|pending| pending.session_id == item.session_id)
                {
                    guard.pending_outbound.push_back(item);
                }
            }
        }
        Ok(())
    }

    pub fn acknowledge_outbound(
        &self,
        session_id: &str,
        observed_at_ms: u64,
    ) -> Result<(), String> {
        if let Some(db) = &self.durable {
            let db = db.lock().map_err(|_| "status outbox lock failed")?;
            let observed_at_ms =
                i64::try_from(observed_at_ms).map_err(|_| "status timestamp out of range")?;
            db.execute(
                "UPDATE status_outbox SET pending=0 WHERE session_id=?1 AND observed_at_ms=?2",
                rusqlite::params![session_id, observed_at_ms],
            )
            .map_err(|error| error.to_string())?;
            return Ok(());
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending_outbound.retain(|item| {
                item.session_id != session_id || item.observed_at_ms != observed_at_ms
            });
        }
        Ok(())
    }

    pub fn read(
        &self,
        session_id: Option<&str>,
        vendor_session_id: Option<&str>,
    ) -> Option<AgentStatusResponse> {
        let guard = self.inner.lock().ok()?;
        let session_id = session_id
            .map(str::to_owned)
            .or_else(|| vendor_session_id.and_then(|v| guard.by_vendor.get(v).cloned()))?;
        let obs = guard.by_session.get(&session_id)?;
        let now = Instant::now();
        let display = Self::display_status(obs.status, obs.observed_at, now);
        Some(AgentStatusResponse {
            accepted: true,
            reason: None,
            coalesced: None,
            session_id: Some(obs.session_id.clone()),
            vendor_session_id: Some(obs.vendor_session_id.clone()),
            state: Some(Self::wire_state(obs.status)),
            display_state: Some(Self::wire_state(display)),
            observed_at_ms: Some(instant_to_epoch_ms(obs.observed_at)),
            hook_event_name: None,
            context_used_tokens: obs.context_used_tokens,
            context_window_tokens: obs.context_window_tokens,
            context_percent: obs.context_percent,
        })
    }
}

fn instant_to_epoch_ms(at: Instant) -> u64 {
    let now = Instant::now();
    let wall = std::time::SystemTime::now();
    let elapsed = now.saturating_duration_since(at);
    wall.duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_sub(elapsed)
        .as_millis() as u64
}

/// Mount on the Node-local router (`Router<NodeState>`).
pub fn routes() -> Router<NodeState> {
    Router::new()
        .route(
            "/api/v1/sessions/status",
            post(post_agent_status).get(get_agent_status),
        )
        .route(
            "/api/v1/sessions/status/outbound",
            axum::routing::get(get_outbound_agent_status).post(acknowledge_outbound_agent_status),
        )
        .route(
            "/api/v1/sessions/status/outbound/replay",
            post(replay_outbound_agent_status),
        )
}

/// Mount on the combined owner router (`Router<AppState>`); handlers extract
/// [`NodeState`] through [`axum::extract::FromRef`].
pub fn app_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/sessions/status",
            post(post_agent_status).get(get_agent_status),
        )
        .route(
            "/api/v1/sessions/status/outbound",
            axum::routing::get(get_outbound_agent_status).post(acknowledge_outbound_agent_status),
        )
        .route(
            "/api/v1/sessions/status/outbound/replay",
            post(replay_outbound_agent_status),
        )
}

async fn resolve_bound_session(
    sessions: &Arc<dyn SessionService>,
    vendor_session_id: &str,
    vendor: Option<&str>,
) -> ApiResult<Option<SessionSummary>> {
    let list = sessions
        .list_sessions()
        .await
        .map_err(ApiError::from_capability_error)?;
    let vendor = vendor.map(str::trim).filter(|s| !s.is_empty());
    let matches: Vec<_> = list
        .into_iter()
        .filter(|s| {
            s.native_id.as_deref() == Some(vendor_session_id)
                && vendor
                    .map(|v| s.agent_type.eq_ignore_ascii_case(v))
                    .unwrap_or(true)
        })
        .collect();
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.into_iter().next()),
        _ => Err(PharosApiError::InvalidRequest {
            message: "vendorSessionId matches multiple Sessions; pass --vendor to disambiguate"
                .into(),
        }
        .into()),
    }
}

async fn post_agent_status(
    State(state): State<NodeState>,
    Json(body): Json<AgentStatusReport>,
) -> ApiResult<Json<AgentStatusResponse>> {
    let vendor_session_id = body.vendor_session_id.trim();
    if vendor_session_id.is_empty()
        || vendor_session_id.len() > 256
        || vendor_session_id.chars().any(|c| c.is_control())
    {
        return Err(PharosApiError::InvalidRequest {
            message: "vendorSessionId is required and must be a short printable string".into(),
        }
        .into());
    }
    if body
        .hook_event_name
        .as_deref()
        .is_some_and(|e| e.len() > 128 || e.chars().any(|c| c.is_control()))
    {
        return Err(PharosApiError::InvalidRequest {
            message: "hookEventName is invalid".into(),
        }
        .into());
    }
    let status = AgentStatusGate::map_state(&body.state)?;
    let (ctx_used, ctx_window, ctx_percent) =
        normalize_context(body.used_tokens, body.context_window);
    let Some(bound) =
        resolve_bound_session(&state.sessions, vendor_session_id, body.vendor.as_deref()).await?
    else {
        // Unbound: drop silently for display intake; do not invent a Session.
        return Ok(Json(AgentStatusResponse {
            accepted: false,
            reason: Some("unbound"),
            coalesced: None,
            session_id: None,
            vendor_session_id: Some(vendor_session_id.to_owned()),
            state: Some(AgentStatusGate::wire_state(status)),
            display_state: None,
            observed_at_ms: None,
            hook_event_name: body.hook_event_name,
            context_used_tokens: None,
            context_window_tokens: None,
            context_percent: None,
        }));
    };

    let now = Instant::now();
    let decision = {
        let mut gate = state
            .agent_status
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        while gate
            .node_writes
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= NODE_RATE_WINDOW)
        {
            gate.node_writes.pop_front();
        }
        if gate.node_writes.len() >= NODE_RATE_MAX {
            return Ok(Json(AgentStatusResponse {
                accepted: false,
                reason: Some("rate_limited"),
                coalesced: None,
                session_id: Some(bound.session_id.clone()),
                vendor_session_id: Some(vendor_session_id.to_owned()),
                state: Some(AgentStatusGate::wire_state(status)),
                display_state: None,
                observed_at_ms: None,
                hook_event_name: body.hook_event_name,
                context_used_tokens: None,
                context_window_tokens: None,
                context_percent: None,
            }));
        }
        // Coalesce on display state + context_percent only. Raw used/window
        // tokens jitter every hook; comparing them defeats coalesce.
        if let Some(prev) = gate.by_session.get(&bound.session_id)
            && now.saturating_duration_since(prev.last_write) < SESSION_COALESCE
            && prev.status == status
            && prev.context_percent == ctx_percent
        {
            return Ok(Json(AgentStatusResponse {
                accepted: true,
                reason: None,
                coalesced: Some(true),
                session_id: Some(bound.session_id.clone()),
                vendor_session_id: Some(vendor_session_id.to_owned()),
                state: Some(AgentStatusGate::wire_state(status)),
                display_state: Some(AgentStatusGate::wire_state(status)),
                observed_at_ms: Some(instant_to_epoch_ms(prev.observed_at)),
                hook_event_name: body.hook_event_name,
                context_used_tokens: prev.context_used_tokens,
                context_window_tokens: prev.context_window_tokens,
                context_percent: prev.context_percent,
            }));
        }
        // Persist before acknowledging acceptance so a daemon restart can replay it.
        let mut outbound = OutboundAgentStatus {
            session_id: bound.session_id.clone(),
            state: AgentStatusGate::wire_state(status).to_owned(),
            observed_at_ms: instant_to_epoch_ms(now),
            context_used_tokens: ctx_used,
            context_window_tokens: ctx_window,
            context_percent: ctx_percent,
        };
        state
            .agent_status
            .persist_outbound(&mut outbound)
            .map_err(ApiError::backend_error)?;
        gate.node_writes.push_back(now);
        gate.by_vendor
            .insert(vendor_session_id.to_owned(), bound.session_id.clone());
        gate.by_session.insert(
            bound.session_id.clone(),
            Observation {
                session_id: bound.session_id.clone(),
                vendor_session_id: vendor_session_id.to_owned(),
                status,
                observed_at: now,
                last_write: now,
                context_used_tokens: ctx_used,
                context_window_tokens: ctx_window,
                context_percent: ctx_percent,
            },
        );
        if state.agent_status.durable.is_none() {
            gate.pending_outbound
                .retain(|item| item.session_id != bound.session_id);
            gate.pending_outbound.push_back(outbound);
        }
        bound.session_id.clone()
    };

    // Display-only: reuse the existing provider-hook recorder with ADR state names.
    // Never attach prompt/tool payloads (note stays None).
    let _ = state
        .sessions
        .record_provider_hook(
            &decision,
            ProviderHookRequest {
                provider: body.vendor.clone(),
                event: AgentStatusGate::wire_state(status).to_owned(),
                note: None,
            },
        )
        .await
        .map_err(ApiError::from_capability_error)?;

    Ok(Json(AgentStatusResponse {
        accepted: true,
        reason: None,
        coalesced: Some(false),
        session_id: Some(decision),
        vendor_session_id: Some(vendor_session_id.to_owned()),
        state: Some(AgentStatusGate::wire_state(status)),
        display_state: Some(AgentStatusGate::wire_state(status)),
        observed_at_ms: Some(instant_to_epoch_ms(now)),
        hook_event_name: body.hook_event_name,
        context_used_tokens: ctx_used,
        context_window_tokens: ctx_window,
        context_percent: ctx_percent,
    }))
}

async fn get_agent_status(
    State(state): State<NodeState>,
    Query(query): Query<AgentStatusQuery>,
) -> ApiResult<Json<AgentStatusResponse>> {
    if query.session_id.is_none() && query.vendor_session_id.is_none() {
        return Err(PharosApiError::InvalidRequest {
            message: "sessionId or vendorSessionId is required".into(),
        }
        .into());
    }
    let Some(mut response) = state.agent_status.read(
        query.session_id.as_deref(),
        query.vendor_session_id.as_deref(),
    ) else {
        return Ok(Json(AgentStatusResponse {
            accepted: false,
            reason: Some("unknown"),
            coalesced: None,
            session_id: query.session_id,
            vendor_session_id: query.vendor_session_id,
            state: None,
            display_state: Some("unknown"),
            observed_at_ms: None,
            hook_event_name: None,
            context_used_tokens: None,
            context_window_tokens: None,
            context_percent: None,
        }));
    };
    if let Some(session_id) = response.session_id.clone()
        && let Ok(summary) = state.sessions.get_session(&session_id).await
    {
        let overlaid = state.agent_status.overlay_summary(summary);
        response.display_state = Some(AgentStatusGate::wire_state(overlaid.status));
    }
    Ok(Json(response))
}

async fn get_outbound_agent_status(
    State(state): State<NodeState>,
) -> ApiResult<Json<serde_json::Value>> {
    let items = state
        .agent_status
        .take_outbound(128)
        .map_err(ApiError::backend_error)?;
    Ok(Json(serde_json::json!({ "items": items })))
}

async fn replay_outbound_agent_status(
    State(state): State<NodeState>,
) -> ApiResult<Json<serde_json::Value>> {
    state
        .agent_status
        .replay_outbound()
        .map_err(ApiError::backend_error)?;
    Ok(Json(serde_json::json!({ "replayed": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutboundAck {
    session_id: String,
    observed_at_ms: u64,
}

async fn acknowledge_outbound_agent_status(
    State(state): State<NodeState>,
    Json(ack): Json<OutboundAck>,
) -> ApiResult<Json<serde_json::Value>> {
    state
        .agent_status
        .acknowledge_outbound(&ack.session_id, ack.observed_at_ms)
        .map_err(ApiError::backend_error)?;
    Ok(Json(serde_json::json!({ "acknowledged": true })))
}

/// Apply ADR-0016 staleness when a Session summary is returned for display.
pub fn overlay_node_session(state: &NodeState, summary: SessionSummary) -> SessionSummary {
    state.agent_status.overlay_summary(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_ack_does_not_remove_newer_observation() {
        let gate = AgentStatusGate::default();
        let item = OutboundAgentStatus {
            session_id: "session".into(),
            state: "working".into(),
            observed_at_ms: 2,
            context_used_tokens: None,
            context_window_tokens: None,
            context_percent: None,
        };
        gate.inner.lock().unwrap().pending_outbound.push_back(item);
        assert_eq!(gate.take_outbound(64).unwrap().len(), 1);
        assert_eq!(gate.take_outbound(64).unwrap().len(), 1);
        gate.acknowledge_outbound("session", 1).unwrap();
        assert_eq!(gate.take_outbound(64).unwrap().len(), 1);
        gate.acknowledge_outbound("session", 2).unwrap();
        assert!(gate.take_outbound(64).unwrap().is_empty());
    }

    #[test]
    fn reconnect_replays_latest_acknowledged_status() {
        let gate = AgentStatusGate::default();
        let now = Instant::now();
        gate.inner.lock().unwrap().by_session.insert(
            "session".into(),
            Observation {
                session_id: "session".into(),
                vendor_session_id: "vendor".into(),
                status: SessionActivityStatus::Working,
                observed_at: now,
                last_write: now,
                context_used_tokens: None,
                context_window_tokens: None,
                context_percent: None,
            },
        );
        gate.replay_outbound().unwrap();
        let first = gate.take_outbound(64).unwrap();
        assert_eq!(first.len(), 1);
        gate.acknowledge_outbound("session", first[0].observed_at_ms)
            .unwrap();
        assert!(gate.take_outbound(64).unwrap().is_empty());
        gate.replay_outbound().unwrap();
        assert_eq!(gate.take_outbound(64).unwrap()[0].state, "working");
    }

    #[test]
    fn durable_outbox_survives_restart_and_ack_replay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.sqlite3");
        let mut item = OutboundAgentStatus {
            session_id: "session".into(),
            state: "working".into(),
            observed_at_ms: 123,
            context_used_tokens: None,
            context_window_tokens: None,
            context_percent: None,
        };
        AgentStatusGate::open(&path)
            .unwrap()
            .persist_outbound(&mut item)
            .unwrap();
        let gate = AgentStatusGate::open(&path).unwrap();
        assert_eq!(gate.take_outbound(10).unwrap().len(), 1);
        gate.acknowledge_outbound("session", 122).unwrap();
        assert_eq!(gate.take_outbound(10).unwrap().len(), 1);
        gate.acknowledge_outbound("session", 123).unwrap();
        assert!(gate.take_outbound(10).unwrap().is_empty());
        drop(gate);
        let gate = AgentStatusGate::open(&path).unwrap();
        gate.replay_outbound().unwrap();
        assert_eq!(gate.take_outbound(10).unwrap()[0].observed_at_ms, 123);
    }

    #[test]
    fn old_ack_cannot_clear_a_status_with_the_same_clock_tick() {
        let temp = tempfile::tempdir().unwrap();
        let gate = AgentStatusGate::open(&temp.path().join("status.sqlite3")).unwrap();
        let mut first = OutboundAgentStatus {
            session_id: "session".into(),
            state: "working".into(),
            observed_at_ms: 123,
            context_used_tokens: None,
            context_window_tokens: None,
            context_percent: None,
        };
        let mut second = first.clone();
        gate.persist_outbound(&mut first).unwrap();
        second.state = "idle".into();
        gate.persist_outbound(&mut second).unwrap();
        assert_eq!(second.observed_at_ms, 124);
        gate.acknowledge_outbound("session", first.observed_at_ms)
            .unwrap();
        assert_eq!(gate.take_outbound(1).unwrap()[0].state, "idle");
    }

    #[test]
    fn maps_adr_states_and_expires_non_offline() {
        assert_eq!(
            AgentStatusGate::map_state("waiting_human").unwrap(),
            SessionActivityStatus::NeedsHuman
        );
        let now = Instant::now();
        assert_eq!(
            AgentStatusGate::display_status(
                SessionActivityStatus::Working,
                now - Duration::from_secs(121),
                now
            ),
            SessionActivityStatus::Unknown
        );
        assert_eq!(
            AgentStatusGate::display_status(
                SessionActivityStatus::Stopped,
                now - Duration::from_secs(500),
                now
            ),
            SessionActivityStatus::Stopped
        );
    }
}
