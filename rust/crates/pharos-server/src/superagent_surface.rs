//! Trusted host boundary for the SuperAgent information desk.
//!
//! The host supplies only validated, active worker bindings. Implementations of
//! `DirectStore` must commit the private message, source and wake atomically.
use crate::{Result, TenantRuntime, collaboration::ChatActor, orchestration::Binding};

/// Ephemeral public-text projection for one active private model turn.
/// It is never a durable message or a source of model work.
#[derive(Clone, Debug, Default)]
pub struct LiveTextSnapshot {
    pub run: String,
    pub turn: u64,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct LiveText {
    state: std::sync::Arc<std::sync::Mutex<LiveTextSnapshot>>,
    notify: tokio::sync::watch::Sender<u64>,
}
impl Default for LiveText {
    fn default() -> Self {
        let (notify, _) = tokio::sync::watch::channel(0);
        Self { state: Default::default(), notify }
    }
}
impl LiveText {
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> { self.notify.subscribe() }
    pub fn snapshot(&self) -> Option<LiveTextSnapshot> { self.state.lock().ok().map(|s| s.clone()) }
    pub fn begin(&self, run: &str) -> crate::superagent::TextSink {
        let turn = if let Ok(mut state) = self.state.lock() {
            state.turn = state.turn.wrapping_add(1);
            state.run = run.to_owned();
            state.text.clear();
            state.turn
        } else { 0 };
        self.notify.send_modify(|n| *n = n.wrapping_add(1));
        let live = self.clone();
        std::sync::Arc::new(move |text| {
            if text.is_empty() { return; }
            if let Ok(mut state) = live.state.lock() {
                if state.turn != turn || turn == 0 { return; }
                if state.text.len().saturating_add(text.len()) > 65536 {
                    state.run.clear(); state.text.clear(); state.turn = state.turn.wrapping_add(1);
                    drop(state); live.notify.send_modify(|n| *n = n.wrapping_add(1)); return;
                }
                state.text.push_str(text);
                drop(state);
                live.notify.send_modify(|n| *n = n.wrapping_add(1));
            }
        })
    }
    pub fn end(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.run.clear(); state.text.clear(); state.turn = state.turn.wrapping_add(1);
        }
        self.notify.send_modify(|n| *n = n.wrapping_add(1));
    }
}

#[derive(Clone, Debug)]
pub struct ConfiguredAgent {
    pub binding: Binding,
    /// Host-configured model name; provider credentials and model references stay private.
    pub model: Option<String>,
    pub model_choices: Vec<(String, String)>,
    /// The host has observed the scheduler, rather than inferred its state.
    pub availability: LiveAvailability,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Ready,
    Unavailable,
    Unknown,
}
/// Shared with the actual worker lifetime; dropping/stopping the worker must
/// set Unavailable before the host continues serving requests.
#[derive(Clone, Debug)]
pub struct LiveAvailability {
    state: std::sync::Arc<std::sync::atomic::AtomicU8>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    health: std::sync::Arc<std::sync::Mutex<SchedulerHealth>>,
    pub live_text: LiveText,
}
#[derive(Clone, Debug, Default)]
pub struct SchedulerHealth {
    pub last_progress_ms: Option<i64>,
    pub last_cron_success_ms: Option<i64>,
    pub last_cron_error_ms: Option<i64>,
    pub last_cron_error: Option<&'static str>,
}

impl LiveAvailability {
    pub fn new(value: Availability) -> Self {
        let v = Self::with_cancel(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )));
        v.set(value);
        v
    }
    pub fn with_cancel(cancel: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            state: std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
            cancel,
            health: Default::default(),
            live_text: Default::default(),
        }
    }
    pub fn set(&self, value: Availability) {
        self.state.store(
            match value {
                Availability::Unknown => 0,
                Availability::Ready => 1,
                Availability::Unavailable => 2,
            },
            std::sync::atomic::Ordering::SeqCst,
        );
    }
    pub fn progress(&self, now: i64) {
        if let Ok(mut health) = self.health.lock() {
            health.last_progress_ms = Some(now);
        }
    }
    pub fn cron_result(&self, now: i64, result: std::result::Result<(), &'static str>) {
        if let Ok(mut health) = self.health.lock() {
            match result {
                Ok(()) => health.last_cron_success_ms = Some(now),
                Err(error) => {
                    health.last_cron_error_ms = Some(now);
                    health.last_cron_error = Some(error);
                }
            }
        }
    }
    pub fn health(&self) -> SchedulerHealth {
        self.health.lock().map(|h| h.clone()).unwrap_or_default()
    }
    pub fn get(&self) -> Availability {
        if self.cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Availability::Unavailable;
        }
        match self.state.load(std::sync::atomic::Ordering::SeqCst) {
            1 => Availability::Ready,
            2 => Availability::Unavailable,
            _ => Availability::Unknown,
        }
    }
}

/// A snapshot taken from the active worker configuration, not the agent registry.
#[derive(Clone, Default)]
pub struct ConfiguredAgents(Vec<ConfiguredAgent>);
impl ConfiguredAgents {
    pub fn new(bindings: Vec<ConfiguredAgent>) -> Result<Self> {
        let mut seen = std::collections::HashSet::new();
        for item in &bindings {
            let b = &item.binding;
            if b.tenant.is_empty()
                || b.channel.is_empty()
                || b.agent.is_empty()
                || !seen.insert((b.tenant.clone(), b.channel.clone()))
            {
                return Err(crate::Error::Conflict);
            }
        }
        Ok(Self(bindings))
    }
    pub fn get(&self, tenant: &str, channel: &str) -> Option<&ConfiguredAgent> {
        self.0
            .iter()
            .find(|b| b.binding.tenant == tenant && b.binding.channel == channel)
    }
    pub fn for_tenant<'a>(
        &'a self,
        tenant: &'a str,
    ) -> impl Iterator<Item = &'a ConfiguredAgent> + 'a {
        self.0.iter().filter(move |b| b.binding.tenant == tenant)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicConsent {
    pub actions: Vec<String>,
    pub thread_ids: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub message_id: String,
    pub run_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleMessage {
    pub id: String,
    pub run_id: String,
    pub role: VisibleRole,
    pub body: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibleRole {
    User,
    Assistant,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestReceipt {
    pub message_id: String,
    pub run_id: String,
    pub status: RunStatus,
    pub blocked_reason: Option<&'static str>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    pub status: RunStatus,
    pub blocked_reason: Option<&'static str>,
    /// Ledger facts for this run, independent of the model's visible answer.
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub operation_id: String,
    pub tool: String,
    pub state: String,
    /// Tool outcome only: dispatch success means admission, not Node completion.
    pub outcome: &'static str,
    /// Bounded resource references; never tool arguments or conversation content.
    pub references: serde_json::Value,
}

impl Effect {
    pub fn from_record(
        operation_id: String,
        tool: String,
        state: String,
        receipt: Option<String>,
    ) -> Result<Self> {
        let value = receipt
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
        let outcome = match state.as_str() {
            "pending" => "pending",
            "waiting" => "waiting",
            "unknown" => "uncertain",
            "complete" => match value
                .as_ref()
                .and_then(|v| v.get("ok"))
                .and_then(|v| v.as_bool())
            {
                Some(true) => "succeeded",
                Some(false) => "rejected",
                None => "unclassified",
            },
            _ => return Err(crate::Error::Conflict),
        };
        let mut references = serde_json::Map::new();
        if let Some(result) = value
            .as_ref()
            .and_then(|v| v.get("result"))
            .and_then(|v| v.as_object())
        {
            for key in [
                "id",
                "messageId",
                "channelId",
                "threadId",
                "operationId",
                "requestId",
                "decisionId",
                "resultDigest",
                "state",
            ] {
                if let Some(s) = result
                    .get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
                {
                    references.insert(key.into(), serde_json::Value::String(s.into()));
                }
            }
            if let Some(revision) = result.get("revision").and_then(|v| v.as_u64()) {
                references.insert("revision".into(), revision.into());
            }
        }
        Ok(Self {
            operation_id,
            tool,
            state,
            outcome,
            references: references.into(),
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Accepted,
    Blocked,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    Uncertain,
}

/// Durable, owner-scoped private interaction. Authorization must be checked in
/// the storage transaction as well as at the HTTP boundary. Idempotency keys are
/// scoped to the actor membership and channel; mismatched replay is Conflict.
/// A successful send proves a committed wake, never that the model completed.
pub trait DirectStore: Send + Sync + 'static {
    fn send(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        key: &str,
        body: &str,
        model_selection: Option<&str>,
        consent: &PublicConsent,
    ) -> Result<Accepted>;
    fn messages(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        after: i64,
        limit: u32,
    ) -> Result<Vec<VisibleMessage>>;
    fn recent(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<VisibleMessage>>;
    fn request(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        request_id: &str,
    ) -> Result<RequestReceipt>;
    /// Fence this owner's active run; unknown external effects remain uncertain.
    fn cancel(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        run_id: &str,
    ) -> Result<Run>;
    fn run(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        run_id: &str,
    ) -> Result<Run>;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn agent(tenant: &str, channel: &str) -> ConfiguredAgent {
        ConfiguredAgent {
            model: None,
            model_choices: vec![],
            availability: LiveAvailability::new(Availability::Unknown),
            binding: Binding {
                tenant: tenant.into(),
                channel: channel.into(),
                principal: "owner".into(),
                member_instance: "membership".into(),
                agent: "agent".into(),
                model_ref: "private".into(),
                model_config_revision: "revision".into(),
                max_steps: 1,
                max_tools: 0,
                budget_ms: 1000,
                human_input_allow_members: false,
                human_input_max_wait_seconds: 86400,
            },
        }
    }
    #[test]
    fn cron_and_progress_health_are_independent_of_admission() {
        let live = LiveAvailability::new(Availability::Ready);
        live.progress(100);
        live.cron_result(101, Err("routine claim unavailable"));
        assert_eq!(live.get(), Availability::Ready);
        assert_eq!(live.health().last_progress_ms, Some(100));
        assert_eq!(live.health().last_cron_error_ms, Some(101));
        live.cron_result(102, Ok(()));
        assert_eq!(live.health().last_cron_success_ms, Some(102));
        assert_eq!(live.health().last_cron_error_ms, Some(101));
    }
    #[test]
    fn one_configured_agent_per_tenant_channel() {
        assert!(ConfiguredAgents::new(vec![agent("a", "one"), agent("a", "one")]).is_err());
        let configured = ConfiguredAgents::new(vec![agent("a", "one"), agent("b", "one")]).unwrap();
        assert!(configured.get("a", "one").is_some());
        assert!(configured.get("a", "other").is_none());
        assert_eq!(configured.for_tenant("a").count(), 1);
    }
}

#[cfg(test)]
mod live_text_tests {
    use super::LiveText;

    #[test]
    fn token_bursts_coalesce_for_multiple_subscribers() {
        let live = LiveText::default();
        let mut a = live.subscribe(); let mut b = live.subscribe();
        let sink = live.begin("run");
        for _ in 0..100 { sink("x"); }
        assert_eq!(live.snapshot().unwrap().text.len(), 100);
        assert!(a.has_changed().unwrap() && b.has_changed().unwrap());
        let _ = a.borrow_and_update(); let _ = b.borrow_and_update();
        assert!(!a.has_changed().unwrap() && !b.has_changed().unwrap());
    }

    #[test]
    fn live_text_is_bounded_and_stale_sinks_cannot_write_into_next_turn() {
        let live = LiveText::default();
        let first = live.begin("run-one");
        first("hello");
        assert_eq!(live.snapshot().unwrap().text, "hello");
        let second = live.begin("run-two");
        first("stale");
        second("new");
        let snapshot = live.snapshot().unwrap();
        assert_eq!((snapshot.run.as_str(), snapshot.text.as_str()), ("run-two", "new"));
        second(&"x".repeat(65536));
        assert!(live.snapshot().unwrap().text.is_empty());
        second("later");
        assert!(live.snapshot().unwrap().text.is_empty());
        live.end();
        second("late");
        let snapshot = live.snapshot().unwrap();
        assert!(snapshot.run.is_empty() && snapshot.text.is_empty());
    }
}
