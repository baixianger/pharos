//! Operator-bound product feedback cadence. This is not a task orchestrator:
//! it only admits verified feedback and delivers projections of canonical tasks.
use pharos_server::{
    TenantRuntime,
    collaboration::ChatActor,
    feedback::{Authority, Candidate, Ledger},
    product_feedback::{self, Config, Policy},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Explicit operator entries; there is no implicit tenant/channel fallback.
#[derive(Clone)]
pub struct Binding {
    pub source_tenant: String,
    pub source_channel: String,
    pub config: Config,
    pub maintainer: ChatActor,
    pub return_agent: Option<ChatActor>,
}

/// Host implementation resolves existing tenant runtimes, current live
/// authority, and the existing ledger's bounded, channel-scoped candidates.
/// It must not return model-selected tenants, channels or credentials.
pub trait Provider: Policy + Clone + Send + Sync + 'static {
    fn tenant(&self, id: &str) -> Option<TenantRuntime>;
    fn approval_request(
        &self,
        source: &TenantRuntime,
        ledger: &Ledger,
        candidate: &Candidate,
    ) -> Option<String>;
    /// Return only pointers to existing trusted decisions; the domain rechecks
    /// the signed event and exact HumanRequest before any effect.
    fn pending_reopen(
        &self,
        _source: &TenantRuntime,
        _ledger: &Ledger,
        _candidate: &Candidate,
    ) -> Result<Option<(String, String)>, &'static str>;
    /// At most one bounded page of existing HR/evidence references. Actual
    /// release/verification bytes are checked by fixed operator file paths.
    fn complete_decision(
        &self,
        source: &TenantRuntime,
        candidate: &Candidate,
        kind: &str,
        request: &str,
    ) -> Result<(), &'static str>;
    fn pending_evidence(
        &self,
        _source: &TenantRuntime,
        _ledger: &Ledger,
        _candidate: &Candidate,
    ) -> Result<Vec<(product_feedback::EvidenceKind, String, String)>, &'static str>;
}

#[derive(Clone)]
pub struct ProductFeedbackRuntime<P> {
    enabled: bool,
    bindings: Vec<Binding>,
    page_size: u32,
    poll_seconds: u64,
    provider: P,
    cursors: Arc<Mutex<HashMap<(String, String, u8), String>>>,
    next_binding: Arc<Mutex<usize>>,
}
impl<P: Provider> ProductFeedbackRuntime<P> {
    pub fn new(
        enabled: bool,
        bindings: Vec<Binding>,
        page_size: u32,
        poll_seconds: u64,
        provider: P,
    ) -> Result<Self, &'static str> {
        if !(1..=100).contains(&page_size)
            || !(1..=3600).contains(&poll_seconds)
            || bindings.len() > 100
        {
            return Err("invalid product feedback bounds");
        }
        let mut seen = HashSet::new();
        for b in &bindings {
            if b.source_tenant.is_empty()
                || b.source_channel.is_empty()
                || b.config.maintenance_tenant == b.source_tenant
                || b.config.maintenance_channel.is_empty()
                || b.config.security_channel.is_empty()
                || b.config.maintenance_channel == b.config.security_channel
                || b.config.max_per_day == 0
                || b.config.max_bytes_per_day == 0
                || b.config.target.owner.is_empty()
                || b.config.target.repo.is_empty()
                || b.config.target.repository_id <= 0
                || b.config.target.revision.is_empty()
                || !b.config.evidence_files.release_receipt.is_absolute()
                || !b.config.evidence_files.verification_receipt.is_absolute()
                || !seen.insert((b.source_tenant.clone(), b.source_channel.clone()))
            {
                return Err("invalid product feedback binding");
            }
        }
        if enabled && bindings.is_empty() {
            return Err("enabled product feedback needs bindings");
        }
        Ok(Self {
            enabled,
            bindings,
            page_size,
            poll_seconds,
            provider,
            cursors: Arc::new(Mutex::new(HashMap::new())),
            next_binding: Arc::new(Mutex::new(0)),
        })
    }
    pub fn preflight(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        for b in &self.bindings {
            if !self
                .provider
                .binding_current(&b.source_tenant, &b.source_channel, &b.config)
                || !self.provider.security_binding_current(
                    &b.source_tenant,
                    &b.source_channel,
                    &b.config,
                )
                || b.return_agent.as_ref().is_some_and(|agent| {
                    !self
                        .provider
                        .return_agent_current(&b.source_tenant, &b.source_channel, agent)
                })
            {
                return Err("product feedback authority unavailable");
            }
            let source = self
                .provider
                .tenant(&b.source_tenant)
                .ok_or("product feedback source unavailable")?;
            let destination = self
                .provider
                .tenant(&b.config.maintenance_tenant)
                .ok_or("product feedback destination unavailable")?;
            if source.id().as_str() != b.source_tenant
                || destination.id().as_str() != b.config.maintenance_tenant
            {
                return Err("product feedback tenant mismatch");
            }
            Ledger::open(&source).map_err(|_| "feedback ledger unavailable")?;
            product_feedback::open(&source).map_err(|_| "product feedback store unavailable")?;
            let source_chat = source
                .collaboration()
                .map_err(|_| "source collaboration unavailable")?;
            if let Some(agent) = &b.return_agent {
                source_chat
                    .threads(agent, &b.source_channel)
                    .map_err(|_| "source return agent unavailable")?;
            }
            destination
                .collaboration()
                .map_err(|_| "maintenance collaboration unavailable")?
                .threads(&b.maintainer, &b.config.maintenance_channel)
                .map_err(|_| "maintenance channel unavailable")?;
            destination
                .collaboration()
                .map_err(|_| "maintenance collaboration unavailable")?
                .threads(&b.maintainer, &b.config.security_channel)
                .map_err(|_| "security channel unavailable")?;
        }
        Ok(())
    }
    /// One bounded pass: advancing past a denied item keeps other receipts fair;
    /// wraparound revisits it after permissions recover. No secret is logged.
    pub fn run_once(&self, cancel: &AtomicBool) -> Result<usize, &'static str> {
        if !self.enabled || cancel.load(Ordering::Acquire) {
            return Ok(0);
        }
        let mut count = 0;
        let selected = {
            let mut next = self
                .next_binding
                .lock()
                .map_err(|_| "binding cursor unavailable")?;
            let selected = *next % self.bindings.len();
            *next = (selected + 1) % self.bindings.len();
            selected
        };
        // One binding per tick bounds work and rotates fairly across tenants.
        for b in self.bindings.iter().skip(selected).take(1) {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            if !self
                .provider
                .binding_current(&b.source_tenant, &b.source_channel, &b.config)
                || !self.provider.security_binding_current(
                    &b.source_tenant,
                    &b.source_channel,
                    &b.config,
                )
            {
                continue;
            }
            let Some(source) = self.provider.tenant(&b.source_tenant) else {
                continue;
            };
            let Some(destination) = self.provider.tenant(&b.config.maintenance_tenant) else {
                continue;
            };
            if source.id().as_str() != b.source_tenant
                || destination.id().as_str() != b.config.maintenance_tenant
            {
                continue;
            }
            let Ok(ledger) = Ledger::open(&source) else {
                continue;
            };
            let Ok(maintenance) = destination.collaboration() else {
                continue;
            };
            let key = (b.source_tenant.clone(), b.source_channel.clone(), 0);
            let after = self
                .cursors
                .lock()
                .map_err(|_| "cursor unavailable")?
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let mut candidates = ledger
                .product_candidates(
                    &b.source_channel,
                    if after.is_empty() {
                        None
                    } else {
                        Some(after.as_str())
                    },
                    self.page_size,
                )
                .map_err(|_| "candidate scan unavailable")?;
            let mut wrapped = false;
            if candidates.is_empty() && !after.is_empty() {
                wrapped = true;
                candidates = ledger
                    .product_candidates(&b.source_channel, None, self.page_size)
                    .map_err(|_| "candidate scan unavailable")?;
            }
            if candidates.len() > self.page_size as usize
                || candidates.iter().any(|c| c.receipt.is_empty())
                || (!wrapped && candidates.first().is_some_and(|c| c.receipt <= after))
                || candidates
                    .windows(2)
                    .any(|pair| pair[0].receipt >= pair[1].receipt)
            {
                return Err("invalid candidate page");
            }
            for item in candidates {
                let Ok(payload) = ledger.review_payload(&b.source_channel, &item.receipt) else {
                    continue;
                };
                if payload.payload_hash != item.payload_hash {
                    continue;
                }
                let candidate = Candidate {
                    receipt: item.receipt,
                    channel: b.source_channel.clone(),
                    actor: payload.actor,
                    source_thread: payload.source_thread,
                    review_thread: payload.review_thread,
                    payload_hash: payload.payload_hash,
                    target: payload.target,
                };
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                self.cursors
                    .lock()
                    .map_err(|_| "cursor unavailable")?
                    .insert(key.clone(), candidate.receipt.clone());
                if !self
                    .provider
                    .binding_current(&b.source_tenant, &b.source_channel, &b.config)
                {
                    continue;
                }
                let approval = self.provider.approval_request(&source, &ledger, &candidate);
                let _ = product_feedback::intake(
                    &source,
                    &ledger,
                    &self.provider,
                    &candidate.actor,
                    &b.source_channel,
                    &candidate.receipt,
                    &b.config,
                    &maintenance,
                    &b.maintainer,
                    approval.as_deref(),
                );
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                if let Some((delivery, approval)) =
                    self.provider.pending_reopen(&source, &ledger, &candidate)?
                {
                    if product_feedback::reopen(
                        &source,
                        &ledger,
                        &self.provider,
                        &candidate.actor,
                        &b.source_channel,
                        &candidate.receipt,
                        &b.config,
                        &maintenance,
                        &b.maintainer,
                        &delivery,
                        &approval,
                    )
                    .is_ok()
                    {
                        self.provider.complete_decision(
                            &source,
                            &candidate,
                            "product_feedback_reopen",
                            &approval,
                        )?;
                    }
                }
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let evidence = self
                    .provider
                    .pending_evidence(&source, &ledger, &candidate)?;
                if evidence.len() > 2 {
                    return Err("invalid evidence page");
                }
                for (kind, artifact, approval) in evidence {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    if product_feedback::record_evidence(
                        &source,
                        &candidate.receipt,
                        &b.config,
                        &maintenance,
                        &b.maintainer,
                        &self.provider,
                        kind,
                        &artifact,
                        &approval,
                    )
                    .is_ok()
                    {
                        self.provider.complete_decision(
                            &source,
                            &candidate,
                            "product_feedback_evidence",
                            &approval,
                        )?;
                    }
                }
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                if product_feedback::enqueue_return(
                    &source,
                    &ledger,
                    &self.provider,
                    &candidate.actor,
                    &b.source_channel,
                    &candidate.receipt,
                    &b.config,
                    &maintenance,
                    &b.maintainer,
                )
                .is_ok()
                {
                    if let Some(agent) = &b.return_agent {
                        let _ = product_feedback::deliver_return(
                            &source,
                            &ledger,
                            &self.provider,
                            &candidate.actor,
                            &b.source_channel,
                            &candidate.receipt,
                            &b.config,
                            agent,
                            1,
                            cancel,
                        );
                    }
                    count += 1;
                }
            }
            // Already-correlated receipts remain visible even when the source
            // candidate scan no longer includes their webhook event.
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let return_key = (b.source_tenant.clone(), b.source_channel.clone(), 1);
            let return_after = self
                .cursors
                .lock()
                .map_err(|_| "cursor unavailable")?
                .get(&return_key)
                .cloned()
                .unwrap_or_default();
            let mut page = product_feedback::receipt_page(
                &source,
                &b.source_channel,
                &return_after,
                self.page_size,
            )
            .map_err(|_| "return scan unavailable")?;
            if page.is_empty() && !return_after.is_empty() {
                page =
                    product_feedback::receipt_page(&source, &b.source_channel, "", self.page_size)
                        .map_err(|_| "return scan unavailable")?;
            }
            for receipt in page {
                self.cursors
                    .lock()
                    .map_err(|_| "cursor unavailable")?
                    .insert(return_key.clone(), receipt.clone());
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let Ok(payload) = ledger.review_payload(&b.source_channel, &receipt) else {
                    continue;
                };
                if product_feedback::enqueue_return(
                    &source,
                    &ledger,
                    &self.provider,
                    &payload.actor,
                    &b.source_channel,
                    &receipt,
                    &b.config,
                    &maintenance,
                    &b.maintainer,
                )
                .is_ok()
                {
                    if let Some(agent) = &b.return_agent {
                        let _ = product_feedback::deliver_return(
                            &source,
                            &ledger,
                            &self.provider,
                            &payload.actor,
                            &b.source_channel,
                            &receipt,
                            &b.config,
                            agent,
                            1,
                            cancel,
                        );
                    }
                }
            }
        }
        Ok(count)
    }
}

/// Reuses the enclosing worker lease. The blocking operation owns a lease clone
/// even if the async task is aborted, fencing overlapping processes until it ends.
pub(crate) async fn start<P: Provider>(
    runtime: ProductFeedbackRuntime<P>,
    cancel: Arc<AtomicBool>,
    lease: Arc<crate::worker_lease::WorkerLease>,
) -> Result<Option<tokio::task::JoinHandle<()>>, &'static str> {
    if !runtime.enabled {
        return Ok(None);
    }
    let check = runtime.clone();
    let preflight_lease = lease.clone();
    tokio::task::spawn_blocking(move || {
        let _lease = preflight_lease;
        check.preflight()
    })
    .await
    .map_err(|_| "product feedback preflight unavailable")??;
    if cancel.load(Ordering::Acquire) {
        return Err("product feedback cancelled");
    }
    Ok(Some(tokio::spawn(async move {
        let _lease = lease;
        while !cancel.load(Ordering::Acquire) {
            let p = runtime.clone();
            let flag = cancel.clone();
            let held = _lease.clone();
            let result = tokio::task::spawn_blocking(move || {
                let _held = held;
                p.run_once(&flag)
            })
            .await;
            match result {
                Ok(Ok(_)) => (),
                Ok(Err(reason)) => eprintln!("product feedback iteration unavailable: {reason}"),
                Err(_) => eprintln!("product feedback blocking worker unavailable"),
            }
            for _ in 0..runtime.poll_seconds.saturating_mul(10) {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    })))
}

/// Exact operator-owned security audience; only current human memberships in
/// these exact roles are admitted. Unknown or extra members fail closed.
#[derive(Clone, PartialEq, Eq)]
pub struct SecurityAudience {
    pub principal: String,
    pub membership: String,
    pub role: String,
}
#[derive(Clone)]
pub struct OperatorBinding {
    pub binding: Binding,
    pub security_audience: Vec<SecurityAudience>,
}
#[derive(Clone)]
pub struct OperatorProvider {
    feedback: crate::feedback_runtime::FeedbackRuntime,
    bindings: Vec<OperatorBinding>,
    decision_cursors: Arc<Mutex<HashMap<(String, String, String, String), i64>>>,
    retry_cursors: Arc<Mutex<HashMap<(String, String, String), String>>>,
    #[cfg(test)]
    ack_fault: Arc<Mutex<Option<(String, std::path::PathBuf)>>>,
}
#[cfg(test)]
impl ProductFeedbackRuntime<OperatorProvider> {
    pub(crate) fn test_ack_fault(&self, request: Option<(String, std::path::PathBuf)>) {
        *self.provider.ack_fault.lock().unwrap() = request;
    }
}
impl OperatorProvider {
    pub fn new(
        feedback: crate::feedback_runtime::FeedbackRuntime,
        bindings: Vec<OperatorBinding>,
    ) -> Result<Self, &'static str> {
        if bindings.is_empty() || bindings.len() > 100 {
            return Err("invalid product feedback operator bindings");
        }
        let mut unique = HashSet::new();
        for entry in &bindings {
            if !unique.insert((
                entry.binding.source_tenant.clone(),
                entry.binding.source_channel.clone(),
            )) || entry.security_audience.is_empty()
                || entry.security_audience.len() > 32
            {
                return Err("invalid product feedback operator audience");
            }
            let mut audience = HashSet::new();
            for member in &entry.security_audience {
                if member.principal.is_empty()
                    || member.membership.is_empty()
                    || !matches!(member.role.as_str(), "owner" | "reviewer")
                    || !audience.insert((member.principal.clone(), member.membership.clone()))
                {
                    return Err("invalid product feedback operator audience");
                }
            }
        }
        Ok(Self {
            feedback,
            bindings,
            decision_cursors: Arc::new(Mutex::new(HashMap::new())),
            retry_cursors: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            ack_fault: Arc::new(Mutex::new(None)),
        })
    }
    fn entry(&self, tenant: &str, channel: &str) -> Option<&OperatorBinding> {
        self.bindings
            .iter()
            .find(|b| b.binding.source_tenant == tenant && b.binding.source_channel == channel)
    }
    fn tenant_runtime(&self, id: &str) -> Option<TenantRuntime> {
        let id = pharos_server::TenantId::parse(id).ok()?;
        self.feedback
            .bridge
            .tenants
            .authentication_runtime(&id)
            .ok()
            .map(|(_, rt)| rt)
    }
    fn live_member(&self, tenant: &str, channel: &str, principal: &str, membership: &str) -> bool {
        use crate::feedback::HostPolicy;
        if !self
            .feedback
            .responder_current(tenant, principal, membership)
        {
            return false;
        }
        let Some(rt) = self.tenant_runtime(tenant) else {
            return false;
        };
        let actor = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: principal.into(),
            owner_principal_id: principal.into(),
            membership_instance: membership.into(),
            session_ref: None,
        };
        rt.collaboration()
            .ok()
            .and_then(|chat| chat.members(&actor, channel).ok())
            .is_some_and(|members| {
                members.iter().any(|m| {
                    m.kind == pharos_server::collaboration::ChatActorKind::User
                        && m.actor_id == principal
                        && m.owner_principal_id == principal
                        && m.membership_instance == membership
                        && matches!(m.role.as_str(), "owner" | "reviewer")
                })
            })
    }
    fn maintainer_current(&self, binding: &Binding) -> bool {
        use crate::feedback::HostPolicy;
        use pharos_server::collaboration::ChatActorKind;
        let actor = &binding.maintainer;
        let tenant = &binding.config.maintenance_tenant;
        if !self.feedback.responder_current(
            tenant,
            &actor.owner_principal_id,
            &actor.membership_instance,
        ) {
            return false;
        }
        let Some(rt) = self.tenant_runtime(tenant) else {
            return false;
        };
        let identity_valid = match actor.kind {
            ChatActorKind::User => {
                actor.actor_id == actor.owner_principal_id && actor.session_ref.is_none()
            }
            ChatActorKind::Agent => pharos_server::agents::Registry::open(&rt)
                .and_then(|registry| registry.candidate_by_id(&actor.actor_id))
                .is_ok_and(|agent| {
                    agent.owner == actor.owner_principal_id
                        && agent.membership == actor.membership_instance
                        && agent.session_ref == actor.session_ref
                        && agent.capabilities.iter().any(|c| c == "channel.post")
                        && agent.capabilities.iter().any(|c| c == "task.create")
                }),
        };
        identity_valid
            && rt.collaboration().ok().is_some_and(|chat| {
                chat.threads(actor, &binding.config.maintenance_channel)
                    .is_ok()
            })
    }
}
impl pharos_server::feedback::Authority for OperatorProvider {
    fn allowed(
        &self,
        tenant: &str,
        actor: &pharos_server::feedback::Actor,
        channel: &str,
        thread: Option<&str>,
    ) -> bool {
        self.feedback.allowed(tenant, actor, channel, thread)
    }
}
impl Policy for OperatorProvider {
    fn reviewer_current(
        &self,
        tenant: &str,
        channel: &str,
        principal: &str,
        membership: &str,
    ) -> bool {
        self.live_member(tenant, channel, principal, membership)
    }
    fn binding_current(&self, tenant: &str, channel: &str, config: &Config) -> bool {
        use crate::feedback::HostPolicy;
        let Some(entry) = self.entry(tenant, channel) else {
            return false;
        };
        entry.binding.config == *config
            && self.maintainer_current(&entry.binding)
            && self
                .feedback
                .binding(tenant, channel)
                .is_some_and(|b| b.target == config.target)
    }
    fn security_binding_current(&self, tenant: &str, channel: &str, config: &Config) -> bool {
        let Some(entry) = self.entry(tenant, channel) else {
            return false;
        };
        if entry.binding.config != *config
            || entry.security_audience.is_empty()
            || entry.security_audience.len() > 32
        {
            return false;
        }
        let Some(rt) = self.tenant_runtime(&config.maintenance_tenant) else {
            return false;
        };
        let Ok(chat) = rt.collaboration() else {
            return false;
        };
        let Ok(members) = chat.members(&entry.binding.maintainer, &config.security_channel) else {
            return false;
        };
        if members.len() != entry.security_audience.len() {
            return false;
        }
        members.iter().all(|m| {
            m.kind == pharos_server::collaboration::ChatActorKind::User
                && m.actor_id == m.owner_principal_id
                && entry.security_audience.iter().any(|a| {
                    a.principal == m.owner_principal_id
                        && a.membership == m.membership_instance
                        && a.role == m.role
                })
                && self.live_member(
                    &config.maintenance_tenant,
                    &config.security_channel,
                    &m.owner_principal_id,
                    &m.membership_instance,
                )
        })
    }
    fn return_agent_current(&self, tenant: &str, channel: &str, agent: &ChatActor) -> bool {
        use crate::feedback::HostPolicy;
        self.feedback.return_agent(tenant, channel).as_ref() == Some(agent)
    }
}

impl OperatorProvider {
    /// The bounded outbox is replayed on wrap or process restart; domain-side
    /// operation IDs make every effect idempotent. This cursor is not an ACK.
    fn next_decision(
        &self,
        source: &TenantRuntime,
        candidate: &Candidate,
        kind: &str,
    ) -> Result<
        Option<(
            product_feedback::DecisionRetry,
            pharos_server::collaboration::CollaborationStore,
            String,
            ChatActor,
        )>,
        &'static str,
    > {
        use pharos_server::collaboration::HumanDecisionCursor;
        let entry = self
            .entry(source.id().as_str(), &candidate.channel)
            .ok_or("decision binding unavailable")?;
        let config = &entry.binding.config;
        let Some((channel, thread)) = product_feedback::current_task_ref(
            source,
            &candidate.channel,
            &candidate.receipt,
            config,
        )
        .map_err(|_| "decision correlation unavailable")?
        else {
            return Ok(None);
        };
        if !self.binding_current(source.id().as_str(), &candidate.channel, config)
            || (channel == config.security_channel
                && !self.security_binding_current(source.id().as_str(), &candidate.channel, config))
        {
            return Err("decision authority unavailable");
        }
        let destination = self
            .tenant_runtime(&config.maintenance_tenant)
            .ok_or("decision tenant unavailable")?;
        let store = destination
            .collaboration()
            .map_err(|_| "decision store unavailable")?;
        let maintainer = entry.binding.maintainer.clone();
        let key = (
            config.maintenance_tenant.clone(),
            channel.clone(),
            thread.clone(),
            kind.to_owned(),
        );
        let saved = self
            .decision_cursors
            .lock()
            .map_err(|_| "decision cursor unavailable")?
            .get(&key)
            .copied();
        let cursor = saved.map(|sequence| HumanDecisionCursor {
            tenant_id: config.maintenance_tenant.clone(),
            channel_id: channel.clone(),
            thread_id: thread.clone(),
            source_kind: kind.into(),
            sequence,
        });
        let page = store
            .human_decision_events(&maintainer, &channel, &thread, kind, cursor.as_ref(), 1)
            .map_err(|e| {
                if matches!(e, pharos_server::Error::InvalidPath) {
                    "decision cursor expired or invalid"
                } else {
                    "decision authority unavailable"
                }
            })?;
        if page.has_more && page.next_cursor.is_none() {
            return Err("decision scan watermark unavailable");
        }
        // A sparse page with has_more is advanced and resumed on the next
        // bounded tick; idle never rewinds the canonical cursor.
        // Stage every pointer durably before moving the scan watermark.
        for event in &page.events {
            product_feedback::stage_decision(
                source,
                &candidate.channel,
                &candidate.receipt,
                &thread,
                kind,
                &event.request_id,
                &event.source_hash,
                &event.source_revision,
                event.sequence,
            )
            .map_err(|_| "decision retry staging unavailable")?;
        }
        if let Some(next) = page.next_cursor {
            let mut cursors = self
                .decision_cursors
                .lock()
                .map_err(|_| "decision cursor unavailable")?;
            if cursors.len() >= 4096 && !cursors.contains_key(&key) {
                cursors.clear();
            }
            cursors.insert(key, next.sequence);
        }
        let retry_key = (
            source.id().as_str().to_owned(),
            candidate.receipt.clone(),
            kind.to_owned(),
        );
        let after = self
            .retry_cursors
            .lock()
            .map_err(|_| "retry cursor unavailable")?
            .get(&retry_key)
            .cloned()
            .unwrap_or_default();
        let Some(event) = product_feedback::next_decision_retry(
            source,
            &candidate.receipt,
            &thread,
            kind,
            &after,
        )
        .map_err(|_| "decision retry unavailable")?
        else {
            return Ok(None);
        };
        let mut cursors = self
            .retry_cursors
            .lock()
            .map_err(|_| "retry cursor unavailable")?;
        if cursors.len() >= 4096 && !cursors.contains_key(&retry_key) {
            cursors.clear();
        }
        cursors.insert(retry_key, event.request_id.clone());
        Ok(Some((event, store, channel, maintainer)))
    }
}
impl Provider for OperatorProvider {
    fn tenant(&self, id: &str) -> Option<TenantRuntime> {
        self.tenant_runtime(id)
    }
    fn approval_request(
        &self,
        source: &TenantRuntime,
        ledger: &Ledger,
        candidate: &Candidate,
    ) -> Option<String> {
        if ledger.tenant_id() != source.id().as_str()
            || !self.allowed(
                source.id().as_str(),
                &candidate.actor,
                &candidate.channel,
                candidate.source_thread.as_deref(),
            )
        {
            return None;
        }
        let kind = match candidate.actor.kind.as_str() {
            "user" => pharos_server::collaboration::ChatActorKind::User,
            "agent" => pharos_server::collaboration::ChatActorKind::Agent,
            _ => return None,
        };
        let actor = ChatActor {
            kind,
            actor_id: candidate.actor.id.clone(),
            owner_principal_id: candidate.actor.owner.clone(),
            membership_instance: candidate.actor.membership.clone(),
            session_ref: None,
        };
        let source_ref = pharos_server::human_requests::Source {
            kind: "feedback".into(),
            id: candidate.receipt.clone(),
            revision: candidate.target.revision.clone(),
            hash: hex::encode(&candidate.payload_hash),
        };
        source
            .collaboration()
            .ok()?
            .human_request_by_key(
                &actor,
                &candidate.channel,
                &format!(
                    "feedback-review-{}-{}",
                    candidate.receipt,
                    hex::encode(&candidate.payload_hash)
                ),
                &source_ref,
            )
            .ok()?
            .map(|r| r.id)
    }
    fn pending_reopen(
        &self,
        source: &TenantRuntime,
        ledger: &Ledger,
        candidate: &Candidate,
    ) -> Result<Option<(String, String)>, &'static str> {
        let Some((event, _, _, _)) =
            self.next_decision(source, candidate, "product_feedback_reopen")?
        else {
            return Ok(None);
        };
        let hash = hex::decode(&event.source_hash).map_err(|_| "invalid decision hash")?;
        let Some(verified) = ledger
            .verified_issue_event_by_hash(&candidate.channel, &candidate.receipt, &hash)
            .map_err(|_| "verified event unavailable")?
        else {
            return Ok(None);
        };
        if verified.kind != "issue" || verified.action != "reopened" {
            return Ok(None);
        }
        Ok(Some((verified.delivery, event.request_id)))
    }
    fn complete_decision(
        &self,
        source: &TenantRuntime,
        candidate: &Candidate,
        kind: &str,
        request: &str,
    ) -> Result<(), &'static str> {
        use pharos_server::human_requests::Source;
        let entry = self.entry(source.id().as_str(), &candidate.channel).ok_or("decision binding unavailable")?;
        let (channel, _) = product_feedback::current_task_ref(source, &candidate.channel, &candidate.receipt, &entry.binding.config)
            .map_err(|_| "decision correlation unavailable")?.ok_or("decision correlation unavailable")?;
        let (thread, retry) = product_feedback::decision_retry_exact(source, &candidate.receipt, kind, request)
            .map_err(|_| "decision retry unavailable")?;
        let destination = self.tenant_runtime(&entry.binding.config.maintenance_tenant).ok_or("decision tenant unavailable")?;
        let store = destination.collaboration().map_err(|_| "decision store unavailable")?;
        let creator = &entry.binding.maintainer;
        let hr = store.human_request(creator, &channel, request).map_err(|_| "decision request unavailable")?;
        if hr.thread_id != thread || hr.source_kind != kind || hr.source_hash != retry.source_hash || hr.source_revision != retry.source_revision {
            return Err("decision source mismatch");
        }
        let source_ref = Source { kind: hr.source_kind, id: hr.source_id, revision: retry.source_revision, hash: retry.source_hash };
        let decision = store.human_source_decision(creator, &channel, request, &source_ref)
            .map_err(|_| "decision source unavailable")?.ok_or("decision unavailable")?;
        #[cfg(test)]
        let ack_lock = {
            let fault = self.ack_fault.lock().unwrap().clone();
            if let Some((id, path)) = fault.filter(|(id, _)| id == request) {
                let connection = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
                connection.execute_batch("BEGIN IMMEDIATE").unwrap();
                Some((id, connection))
            } else { None }
        };
        let ack_result = store.human_source_ack(creator, &channel, request, &source_ref, &decision.id);
        #[cfg(test)]
        if ack_lock.is_some() {
            assert!(ack_result.is_err(), "fault must reach and fail the actual ACK write");
            eprintln!("test ACK write failed under temporary SQLite write lock");
        }
        ack_result.map_err(|_| "decision acknowledgement unavailable")?;
        product_feedback::ack_decision(source, &candidate.receipt, kind, request).map_err(|_| "decision retry ack unavailable")
    }
    fn pending_evidence(
        &self,
        source: &TenantRuntime,
        _ledger: &Ledger,
        candidate: &Candidate,
    ) -> Result<Vec<(product_feedback::EvidenceKind, String, String)>, &'static str> {
        let Some((event, store, channel, maintainer)) =
            self.next_decision(source, candidate, "product_feedback_evidence")?
        else {
            return Ok(Vec::new());
        };
        let hr = store
            .human_request(&maintainer, &channel, &event.request_id)
            .map_err(|_| "evidence decision unavailable")?;
        let (kind, artifact) = if let Some(a) = hr
            .spec
            .question
            .strip_prefix("Approve product feedback release evidence: ")
        {
            (product_feedback::EvidenceKind::Release, a)
        } else if let Some(a) = hr
            .spec
            .question
            .strip_prefix("Approve product feedback verification evidence: ")
        {
            (product_feedback::EvidenceKind::Verification, a)
        } else {
            return Ok(Vec::new());
        };
        Ok(vec![(kind, artifact.to_owned(), event.request_id)])
    }
}

/// Evidence routes resolve every source from the fixed operator bindings.
#[derive(Clone)]
pub(crate) struct HostEvidenceIssuer {
    pub runtime: ProductFeedbackRuntime<OperatorProvider>,
    pub bridge: Arc<pharos_server_http::server_identity::tenant_bridge::IdentityTenantBridge<pharos_server_http::server_identity::tenant_bridge::BetterAuthSessions, pharos_server::identity::IdentityMembership>>,
}
impl HostEvidenceIssuer {
    fn resolve(&self, tenant: &str, channel: &str, thread: &str) -> pharos_server::Result<(TenantRuntime, Binding, String, pharos_server::collaboration::CollaborationStore)> {
        use pharos_server::{Error, TenantId};
        if self.runtime.bindings.len() > 100 { return Err(Error::Conflict); }
        let mut found = None;
        for binding in &self.runtime.bindings {
            if binding.config.maintenance_tenant != tenant || (binding.config.maintenance_channel != channel && binding.config.security_channel != channel) { continue; }
            let id = TenantId::parse(&binding.source_tenant)?;
            let (_, source) = self.bridge.tenants.authentication_runtime(&id).map_err(|_| Error::UnsupportedDatabase)?;
            let receipt = match product_feedback::resolve_receipt(&source, &binding.source_channel, &binding.config, channel, thread) {
                Ok(value) => value,
                Err(Error::NotFound) => continue,
                Err(error) => return Err(error),
            };
            if found.is_some() { return Err(Error::Conflict); }
            found = Some((source, binding.clone(), receipt));
        }
        let (source, binding, receipt) = found.ok_or(Error::NotFound)?;
        let id = TenantId::parse(tenant)?;
        let (_, maintenance) = self.bridge.tenants.authentication_runtime(&id).map_err(|_| Error::UnsupportedDatabase)?;
        Ok((source, binding, receipt, maintenance.collaboration()?))
    }
}
impl pharos_server_http::product_feedback_evidence::EvidenceIssuer for HostEvidenceIssuer {
    fn issue(&self, actor:&ChatActor, tenant:&str, channel:&str, thread:&str, kind:product_feedback::EvidenceKind, key:&str)->pharos_server::Result<pharos_server::human_requests::Request> {
        let (s,b,r,m)=self.resolve(tenant,channel,thread)?;
        pharos_server::product_feedback_evidence::issue_evidence_request(&s,&r,&b.config,&m,&b.maintainer,actor,channel,thread,kind,key,&self.runtime.provider)
    }
    fn preview(&self, actor:&ChatActor, tenant:&str, channel:&str, thread:&str, request:&str)->pharos_server::Result<pharos_server::product_feedback_evidence::EvidencePreview> {
        let (s,b,r,m)=self.resolve(tenant,channel,thread)?;
        pharos_server::product_feedback_evidence::preview_evidence(&s,&r,&b.config,&m,&b.maintainer,actor,channel,thread,request,&self.runtime.provider)
    }
    fn view(&self, actor:&ChatActor, tenant:&str, channel:&str, thread:&str, request:&str, hash:&str, revision:&str)->pharos_server::Result<pharos_server::product_feedback_evidence::EvidencePreview> {
        let (s,b,r,m)=self.resolve(tenant,channel,thread)?;
        pharos_server::product_feedback_evidence::confirm_evidence_view(&s,&r,&b.config,&m,&b.maintainer,actor,channel,thread,request,hash,revision,&self.runtime.provider)
    }
    fn decide(&self, actor:&ChatActor, tenant:&str, channel:&str, thread:&str, request:&str, revision:i64, key:&str, answer:&pharos_server::human_requests::Answer, hash:&str, source_revision:&str)->pharos_server::Result<pharos_server::human_requests::Decision> {
        let (s,b,r,m)=self.resolve(tenant,channel,thread)?;
        pharos_server::product_feedback_evidence::decide_evidence(&s,&r,&b.config,&m,&b.maintainer,actor,channel,thread,request,revision,key,answer,hash,source_revision,&self.runtime.provider)
    }
}
