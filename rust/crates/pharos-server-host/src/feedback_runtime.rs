//! Operator-owned feedback bindings and live authority. No secret is serialised.
use crate::{
    feedback,
    worker::{SecretRef, WorkerConfig},
};
use pharos_server::{
    TenantId,
    agents::{Authority as AgentAuthority, Registry},
    collaboration::{ChatActor, ChatActorKind},
    feedback::{Actor, Authority, Ledger, Target},
    identity::IdentityMembership,
};
use pharos_server_http::{
    agents::LiveAuthority,
    server_identity::tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
};
use serde::Deserialize;
use std::{collections::HashSet, sync::Arc};

type Bridge = IdentityTenantBridge<BetterAuthSessions, IdentityMembership>;
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeedbackBinding {
    pub tenant: String,
    pub channel: String,
    pub repository_owner: String,
    pub repository_name: String,
    pub repository_id: i64,
    pub revision: String,
    pub review_required: bool,
    pub github_secret: SecretRef,
    #[serde(default)]
    pub return_agent_id: Option<String>,
    #[serde(default)]
    pub return_agent_secret: Option<SecretRef>,
}
impl FeedbackBinding {
    fn target(&self) -> Target {
        Target {
            owner: self.repository_owner.clone(),
            repo: self.repository_name.clone(),
            repository_id: self.repository_id,
            revision: self.revision.clone(),
            review_required: self.review_required,
        }
    }
    fn key(&self) -> String {
        format!("{}/{}", self.tenant, self.channel)
    }
    pub fn publication_binding(&self) -> feedback::Binding {
        feedback::Binding {
            tenant: self.tenant.clone(),
            channel: self.channel.clone(),
            target: self.target(),
            credential_ref: self.key(),
            review_required: self.review_required,
        }
    }
}
pub fn validate_bindings(config: &WorkerConfig) -> Result<(), &'static str> {
    let mut seen = HashSet::new();
    let mut validated = Vec::new();
    for b in &config.feedback_bindings {
        if !seen.insert((b.tenant.clone(), b.channel.clone()))
            || !b.github_secret.validate()
            || b.return_agent_id.is_some() != b.return_agent_secret.is_some()
            || b.return_agent_id.as_ref().is_some_and(|id| {
                id.is_empty() || id.len() > 256 || id.chars().any(char::is_control)
            })
            || b.return_agent_secret
                .as_ref()
                .is_some_and(|s| !s.validate())
            || !config
                .bindings
                .iter()
                .any(|w| w.tenant == b.tenant && w.channel == b.channel)
            || !config.subscriptions.iter().any(|s| {
                s.tenant == b.tenant
                    && s.channel == b.channel
                    && s.provider == "github"
                    && s.repository_id == Some(b.repository_id)
            })
        {
            return Err("invalid feedback binding");
        }
        validated.push(b.publication_binding());
    }
    feedback::ConfiguredBindings::new(validated).map_err(|_| "invalid feedback binding")?;
    Ok(())
}
#[derive(Clone)]
pub struct FeedbackRuntime {
    pub entries: Vec<FeedbackBinding>,
    pub bridge: Arc<Bridge>,
}
impl FeedbackRuntime {
    fn entry(&self, t: &str, c: &str) -> Option<&FeedbackBinding> {
        self.entries
            .iter()
            .find(|b| b.tenant == t && b.channel == c)
    }
    fn runtime(&self, tenant: &str) -> Option<pharos_server::TenantRuntime> {
        let id = TenantId::parse(tenant).ok()?;
        self.bridge
            .tenants
            .authentication_runtime(&id)
            .ok()
            .map(|(_, rt)| rt)
    }
    pub fn preflight(&self) -> Result<(), &'static str> {
        for e in &self.entries {
            let rt = self
                .runtime(&e.tenant)
                .ok_or("feedback tenant unavailable")?;
            Ledger::open(&rt).map_err(|_| "feedback store unavailable")?;
            rt.collaboration()
                .map_err(|_| "feedback collaboration unavailable")?;
            e.github_secret.resolve()?;
            if e.return_agent_id.is_some() && self.return_actor(e).is_none() {
                return Err("feedback return agent unavailable");
            }
        }
        Ok(())
    }
    fn return_actor(&self, e: &FeedbackBinding) -> Option<ChatActor> {
        let secret = e.return_agent_secret.as_ref()?.resolve().ok()?;
        let rt = self.runtime(&e.tenant)?;
        let registry = Registry::open(&rt).ok()?;
        let authority = LiveAuthority {
            bridge: self.bridge.clone(),
        };
        let agent = registry.resolve(&authority, &secret).ok()?;
        if Some(&agent.id) != e.return_agent_id.as_ref()
            || !agent.capabilities.iter().any(|c| c == "channel.post")
        {
            return None;
        }
        let actor = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: agent.id,
            owner_principal_id: agent.owner,
            membership_instance: agent.membership,
            session_ref: agent.session_ref,
        };
        rt.collaboration().ok()?.threads(&actor, &e.channel).ok()?;
        Some(actor)
    }
}
impl pharos_server_http::feedback::FeedbackConfig for FeedbackRuntime {
    fn target(&self, t: &str, c: &str) -> Option<Target> {
        self.entry(t, c).map(FeedbackBinding::target)
    }
}
impl Authority for FeedbackRuntime {
    fn allowed(&self, tenant: &str, actor: &Actor, channel: &str, thread: Option<&str>) -> bool {
        if self.entry(tenant, channel).is_none() {
            return false;
        }
        let Some(rt) = self.runtime(tenant) else {
            return false;
        };
        let live = LiveAuthority {
            bridge: self.bridge.clone(),
        };
        let chat = if actor.kind == "user"
            && actor.id == actor.owner
            && live.membership_current(tenant, &actor.owner, &actor.membership)
        {
            ChatActor {
                kind: ChatActorKind::User,
                actor_id: actor.id.clone(),
                owner_principal_id: actor.owner.clone(),
                membership_instance: actor.membership.clone(),
                session_ref: None,
            }
        } else if actor.kind == "agent" {
            let Ok(registry) = Registry::open(&rt) else {
                return false;
            };
            let Ok(agent) = registry.candidate_by_id(&actor.id) else {
                return false;
            };
            if agent.owner != actor.owner
                || agent.membership != actor.membership
                || !agent
                    .capabilities
                    .iter()
                    .any(|cap| cap == "feedback.submit")
                || !live.membership_current(tenant, &agent.owner, &agent.membership)
            {
                return false;
            }
            ChatActor {
                kind: ChatActorKind::Agent,
                actor_id: agent.id,
                owner_principal_id: agent.owner,
                membership_instance: agent.membership,
                session_ref: agent.session_ref,
            }
        } else {
            return false;
        };
        let Ok(store) = rt.collaboration() else {
            return false;
        };
        store.threads(&chat, channel).is_ok()
            && thread.is_none_or(|id| store.thread_channel(id).is_ok_and(|c| c == channel))
    }
}
impl feedback::HostPolicy for FeedbackRuntime {
    fn binding(&self, t: &str, c: &str) -> Option<feedback::Binding> {
        self.entry(t, c).map(FeedbackBinding::publication_binding)
    }
    fn credential(&self, reference: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|e| e.key() == reference)?
            .github_secret
            .resolve()
            .ok()
    }
    fn responder_current(&self, t: &str, p: &str, m: &str) -> bool {
        LiveAuthority {
            bridge: self.bridge.clone(),
        }
        .membership_current(t, p, m)
    }
    fn return_agent(&self, t: &str, c: &str) -> Option<ChatActor> {
        self.return_actor(self.entry(t, c)?)
    }
}

/// Validate stores and credentials before exposing submission or starting work.
pub(crate) async fn start(
    _root: &std::path::Path,
    policy: FeedbackRuntime,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    poll_seconds: u64,
    lock: Arc<crate::worker_lease::WorkerLease>,
    origins: HashSet<String>,
    tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    #[cfg(test)] test_publisher: Option<Arc<feedback::GithubPublisher>>,
    #[cfg(test)] pass_gate: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)] preflight_gate: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)] recovery_gate: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    #[cfg(test)] busy_observer: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> Result<axum::Router, &'static str> {
    let check = policy.clone();
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some(gate) = preflight_gate { gate(); }
        check.preflight()
    })
        .await
        .map_err(|_| "feedback preflight unavailable")??;
    let recovery = policy.clone();
    let recovery_lock = lock.clone();
    tokio::task::spawn_blocking(move || {
        let _exclusive = recovery_lock;
        let mut tenants = HashSet::new();
        for entry in &recovery.entries {
            if !tenants.insert(entry.tenant.clone()) { continue; }
            let rt = recovery.runtime(&entry.tenant).ok_or("feedback tenant unavailable")?;
            let mut ledger = Ledger::open(&rt).map_err(|_| "feedback store unavailable")?;
            #[cfg(test)]
            if let Some(ref gate) = recovery_gate { gate(&entry.tenant); }
            let result = ledger.recover_interrupted();
            #[cfg(test)]
            if let Some(ref seen) = busy_observer {
                if matches!(&result, Err(pharos_server::Error::Sql(
                    rusqlite::Error::SqliteFailure(code, _)
                )) if code.code == rusqlite::ErrorCode::DatabaseBusy) {
                    seen.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            result.map_err(|_| "feedback recovery unavailable")?;
        }
        Ok::<(), &'static str>(())
    }).await.map_err(|_| "feedback recovery unavailable")??;
    let running = policy.clone();
    let task_lock = lock.clone();
    let task_cancel = cancel.clone();
    let mut registry = tasks.lock().map_err(|_| "worker task registry unavailable")?;
    registry.push(tokio::spawn(async move {
        let _lock = task_lock;
        while !task_cancel.load(std::sync::atomic::Ordering::Acquire) {
            let p = running.clone();
            let flag = task_cancel.clone();
            let operation_lease = _lock.clone();
            #[cfg(test)]
            let test_publisher = test_publisher.clone();
            #[cfg(test)]
            let pass_gate = pass_gate.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _lease = operation_lease;
                #[cfg(test)]
                if let Some(gate) = pass_gate { gate(); }
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async {
                    #[cfg(test)]
                    let publisher = match test_publisher {
                        Some(publisher) => publisher,
                        None => match feedback::GithubPublisher::new() { Ok(p) => Arc::new(p), Err(_) => return },
                    };
                    #[cfg(not(test))]
                    let publisher = match feedback::GithubPublisher::new() { Ok(p) => p, Err(_) => return };
                    let mut tenants = HashSet::new();
                    for e in &p.entries {
                        if flag.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        if !tenants.insert(e.tenant.clone()) {
                            continue;
                        }
                        let Some(rt) = p.runtime(&e.tenant) else {
                            continue;
                        };
                        let stop = async {
                            while !flag.load(std::sync::atomic::Ordering::Acquire) {
                                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            }
                        };
                        tokio::select! { _=stop=>break, _=publisher.dispatch_ready(&rt,&p,32)=>{} }
                        if flag.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        let _ = publisher.reconcile_approval_acks(&rt, &p, 32);
                        let _ = publisher.deliver_ready_returns(&rt, &p, 32);
                        let _ = Ledger::open(&rt).and_then(|mut l| l.link_verified_event(32));
                    }
                });
            })
            .await;
            for _ in 0..poll_seconds.saturating_mul(10) {
                if task_cancel.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }));
    drop(registry);
    Ok(
        pharos_server_http::feedback::feedback_router(policy.bridge.clone(), policy, origins)
            .layer(axum::Extension(lock)),
    )
}
