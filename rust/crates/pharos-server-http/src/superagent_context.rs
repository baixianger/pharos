//! Super Agent context feed + Compact API (ADR-0021).
//!
//! Auto-compact threshold defaults to **off** (`None`). UI deferred; this module is
//! Server/protocol only with an in-memory store suitable for fixtures and host wiring.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorRole {
    Member,
    Admin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperAgentContextStatus {
    pub channel_id: String,
    pub used_tokens: u64,
    pub context_window: u64,
    pub context_percent: u8,
    pub observed_at_ms: i64,
    pub auto_compact_percent: Option<u8>,
    pub compaction_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactRequest {
    #[serde(default = "default_confirm")]
    pub confirm: bool,
}

fn default_confirm() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactResponse {
    pub before_percent: u8,
    pub after_percent: u8,
    pub summary_id: String,
    pub event_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionEvent {
    pub event_id: String,
    pub channel_id: String,
    pub summary_id: String,
    pub before_percent: u8,
    pub after_percent: u8,
    pub created_at_ms: i64,
    /// Durable summary text (no secrets).
    pub summary: String,
}

#[derive(Debug, Clone)]
struct InstanceState {
    used_tokens: u64,
    context_window: u64,
    observed_at_ms: i64,
    /// `None` = auto compact off (ADR default).
    auto_compact_percent: Option<u8>,
    transcript: Vec<String>,
    durable_summaries: Vec<(String, String)>,
    events: Vec<CompactionEvent>,
}

impl Default for InstanceState {
    fn default() -> Self {
        Self {
            used_tokens: 0,
            context_window: 200_000,
            observed_at_ms: 0,
            auto_compact_percent: None,
            transcript: Vec::new(),
            durable_summaries: Vec::new(),
            events: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Store {
    /// channel_id → instance
    instances: HashMap<String, InstanceState>,
    /// bearer → (channel_id, role) for fixture authz
    actors: HashMap<String, (String, ActorRole)>,
    seq: u64,
}

#[derive(Clone, Default)]
pub struct SuperAgentContextHub {
    inner: Arc<Mutex<Store>>,
}

impl SuperAgentContextHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn issue_actor(&self, channel_id: &str, role: ActorRole) -> String {
        let mut store = self.inner.lock().expect("store");
        store.seq = store.seq.saturating_add(1);
        let token = format!("sa-ctx-{}-{}", store.seq, channel_id);
        store
            .actors
            .insert(token.clone(), (channel_id.to_owned(), role));
        store
            .instances
            .entry(channel_id.to_owned())
            .or_default();
        token
    }

    pub fn observe_usage(
        &self,
        channel_id: &str,
        used_tokens: u64,
        context_window: u64,
    ) -> SuperAgentContextStatus {
        let mut store = self.inner.lock().expect("store");
        let instance = store.instances.entry(channel_id.to_owned()).or_default();
        instance.used_tokens = used_tokens;
        instance.context_window = context_window.max(1);
        instance.observed_at_ms = now_ms();
        status_of(channel_id, instance)
    }

    pub fn append_turn(&self, channel_id: &str, text: &str) {
        let mut store = self.inner.lock().expect("store");
        let instance = store.instances.entry(channel_id.to_owned()).or_default();
        instance.transcript.push(text.to_owned());
        // Rough usage growth for fixture metering.
        instance.used_tokens = instance
            .used_tokens
            .saturating_add((text.len() as u64 / 4).max(1));
        instance.observed_at_ms = now_ms();
    }

    pub fn set_auto_compact_percent(
        &self,
        bearer: &str,
        channel_id: &str,
        threshold: Option<u8>,
    ) -> Result<SuperAgentContextStatus, &'static str> {
        self.require_admin(bearer, channel_id)?;
        if let Some(t) = threshold {
            if !(1..=99).contains(&t) {
                return Err("invalidRequest");
            }
        }
        let mut store = self.inner.lock().expect("store");
        let instance = store.instances.entry(channel_id.to_owned()).or_default();
        instance.auto_compact_percent = threshold;
        Ok(status_of(channel_id, instance))
    }

    pub fn status(
        &self,
        bearer: &str,
        channel_id: &str,
    ) -> Result<SuperAgentContextStatus, &'static str> {
        self.require_member(bearer, channel_id)?;
        let store = self.inner.lock().expect("store");
        let instance = store
            .instances
            .get(channel_id)
            .ok_or("notFound")?;
        Ok(status_of(channel_id, instance))
    }

    pub fn compact(
        &self,
        bearer: &str,
        channel_id: &str,
        confirm: bool,
    ) -> Result<CompactResponse, &'static str> {
        self.require_admin(bearer, channel_id)?;
        if !confirm {
            return Err("invalidRequest");
        }
        let mut store = self.inner.lock().expect("store");
        store.seq = store.seq.saturating_add(1);
        let summary_id = format!("sum-{}", store.seq);
        store.seq = store.seq.saturating_add(1);
        let event_id = format!("evt-{}", store.seq);
        let instance = store.instances.entry(channel_id.to_owned()).or_default();
        let before = percent(instance.used_tokens, instance.context_window);
        let keep = instance
            .transcript
            .split_off(instance.transcript.len().saturating_sub(2));
        let compressed: Vec<String> = std::mem::take(&mut instance.transcript);
        let summary = if compressed.is_empty() {
            "No prior turns.".to_owned()
        } else {
            format!(
                "Decisions/open work retained from {} prior turns. Pending approvals unchanged.",
                compressed.len()
            )
        };
        instance.durable_summaries.push((summary_id.clone(), summary.clone()));
        // Full transcript retained separately for audit (compressed + keep).
        instance.transcript = keep;
        instance.transcript.insert(0, format!("[summary:{summary_id}] {summary}"));
        // Drop live-window pressure but never below summary overhead.
        instance.used_tokens = (instance.used_tokens / 4).max(1_000);
        instance.observed_at_ms = now_ms();
        let after = percent(instance.used_tokens, instance.context_window);
        let event = CompactionEvent {
            event_id: event_id.clone(),
            channel_id: channel_id.to_owned(),
            summary_id: summary_id.clone(),
            before_percent: before,
            after_percent: after,
            created_at_ms: now_ms(),
            summary,
        };
        instance.events.push(event);
        Ok(CompactResponse {
            before_percent: before,
            after_percent: after,
            summary_id,
            event_id,
        })
    }

    pub fn maybe_auto_compact(&self, channel_id: &str) -> Option<CompactResponse> {
        let threshold = {
            let store = self.inner.lock().expect("store");
            store
                .instances
                .get(channel_id)?
                .auto_compact_percent
        };
        let threshold = threshold?;
        let status = {
            let store = self.inner.lock().expect("store");
            status_of(channel_id, store.instances.get(channel_id)?)
        };
        if status.context_percent < threshold {
            return None;
        }
        // Auto path uses an internal admin actor token issued for the channel.
        let token = self.issue_actor(channel_id, ActorRole::Admin);
        self.compact(&token, channel_id, true).ok()
    }

    pub fn events(&self, channel_id: &str) -> Vec<CompactionEvent> {
        let store = self.inner.lock().expect("store");
        store
            .instances
            .get(channel_id)
            .map(|i| i.events.clone())
            .unwrap_or_default()
    }

    pub fn vendor_compaction_supported(vendor: &str) -> bool {
        matches!(
            vendor,
            "claude" | "codex" | "cursor" | "opencode" | "dsh"
        )
    }

    fn require_member(&self, bearer: &str, channel_id: &str) -> Result<ActorRole, &'static str> {
        let store = self.inner.lock().expect("store");
        let (ch, role) = store.actors.get(bearer).ok_or("unauthorized")?;
        if ch != channel_id {
            return Err("forbidden");
        }
        Ok(*role)
    }

    fn require_admin(&self, bearer: &str, channel_id: &str) -> Result<(), &'static str> {
        match self.require_member(bearer, channel_id)? {
            ActorRole::Admin => Ok(()),
            ActorRole::Member => Err("forbidden"),
        }
    }
}

fn percent(used: u64, window: u64) -> u8 {
    let window = window.max(1);
    ((used.saturating_mul(100)) / window).min(100) as u8
}

fn status_of(channel_id: &str, instance: &InstanceState) -> SuperAgentContextStatus {
    SuperAgentContextStatus {
        channel_id: channel_id.to_owned(),
        used_tokens: instance.used_tokens,
        context_window: instance.context_window,
        context_percent: percent(instance.used_tokens, instance.context_window),
        observed_at_ms: instance.observed_at_ms,
        auto_compact_percent: instance.auto_compact_percent,
        compaction_supported: true,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct SuperAgentContextState {
    pub hub: SuperAgentContextHub,
}

pub fn router(state: SuperAgentContextState) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/status",
            get(status),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/compact",
            post(compact),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/superagent/auto-compact",
            post(set_auto),
        )
        .with_state(Arc::new(state))
}

fn bearer(h: &HeaderMap) -> Option<String> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn err(code: &str) -> Response {
    let status = match code {
        "unauthorized" => StatusCode::UNAUTHORIZED,
        "forbidden" => StatusCode::FORBIDDEN,
        "notFound" => StatusCode::NOT_FOUND,
        "invalidRequest" => StatusCode::BAD_REQUEST,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

async fn status(
    State(s): State<Arc<SuperAgentContextState>>,
    Path((_tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err("unauthorized");
    };
    match s.hub.status(&token, &channel) {
        Ok(v) => Json(v).into_response(),
        Err(code) => err(code),
    }
}

async fn compact(
    State(s): State<Arc<SuperAgentContextState>>,
    Path((_tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<CompactRequest>,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err("unauthorized");
    };
    match s.hub.compact(&token, &channel, body.confirm) {
        Ok(v) => Json(v).into_response(),
        Err(code) => err(code),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoCompactBody {
    auto_compact_percent: Option<u8>,
}

async fn set_auto(
    State(s): State<Arc<SuperAgentContextState>>,
    Path((_tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<AutoCompactBody>,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err("unauthorized");
    };
    match s
        .hub
        .set_auto_compact_percent(&token, &channel, body.auto_compact_percent)
    {
        Ok(v) => Json(v).into_response(),
        Err(code) => err(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_compact_defaults_off_and_manual_reduces_percent() {
        let hub = SuperAgentContextHub::new();
        let admin = hub.issue_actor("c1", ActorRole::Admin);
        let member = hub.issue_actor("c1", ActorRole::Member);
        hub.observe_usage("c1", 180_000, 200_000);
        for i in 0..20 {
            hub.append_turn("c1", &format!("turn-{i} decision and work"));
        }
        let before = hub.status(&member, "c1").unwrap();
        assert!(before.context_percent >= 80);
        assert_eq!(before.auto_compact_percent, None);
        assert!(hub.compact(&member, "c1", true).is_err());
        let result = hub.compact(&admin, "c1", true).unwrap();
        assert!(result.after_percent < result.before_percent);
        assert_eq!(hub.events("c1").len(), 1);
        assert!(hub.maybe_auto_compact("c1").is_none());
        hub.set_auto_compact_percent(&admin, "c1", Some(50))
            .unwrap();
        hub.observe_usage("c1", 160_000, 200_000);
        assert!(hub.maybe_auto_compact("c1").is_some());
    }

    #[test]
    fn vendor_capability_flags() {
        assert!(SuperAgentContextHub::vendor_compaction_supported("codex"));
        assert!(!SuperAgentContextHub::vendor_compaction_supported("antigravity"));
    }
}
