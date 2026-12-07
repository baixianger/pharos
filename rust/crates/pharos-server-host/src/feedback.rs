//! Host-only feedback publication worker. Mount and start only after explicit
//! operator configuration and tenant schema initialization; no credentials are
//! accepted from the HTTP feedback request or written to the journal.
use pharos_server::collaboration::ChatActor;
use pharos_server::{
    Error, Result, TenantRuntime,
    feedback::{Authority, Candidate, Ledger, Target},
};
use rig_reqwest::reqwest::{self, redirect::Policy};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Host-supplied validated operator configuration. Only a secret reference is
/// stored here; resolve credentials in memory and never format them into logs.
#[derive(Clone)]
pub struct Binding {
    pub tenant: String,
    pub channel: String,
    pub target: Target,
    pub credential_ref: String,
    pub review_required: bool,
}
/// Validated immutable operator snapshot. Empty configuration is disabled.
/// Duplicate tenant/channel bindings fail startup instead of choosing a target.
#[derive(Clone, Default)]
pub struct ConfiguredBindings(Vec<Binding>);
impl ConfiguredBindings {
    pub fn new(bindings: Vec<Binding>) -> Result<Self> {
        let mut seen = std::collections::HashSet::new();
        for b in &bindings {
            if pharos_server::TenantId::parse(&b.tenant).is_err()
                || b.channel.is_empty()
                || b.channel.len() > 256
                || b.channel.chars().any(char::is_control)
                || !repo_part(&b.target.owner)
                || !repo_part(&b.target.repo)
                || b.target.repository_id <= 0
                || b.review_required != b.target.review_required
                || b.target.revision.is_empty()
                || b.target.revision.len() > 256
                || b.target.revision.chars().any(char::is_control)
                || b.credential_ref.is_empty()
                || b.credential_ref.len() > 512
                || b.credential_ref.chars().any(char::is_control)
                || !seen.insert((b.tenant.clone(), b.channel.clone()))
            {
                return Err(Error::InvalidPath);
            }
        }
        Ok(Self(bindings))
    }
    pub fn get(&self, tenant: &str, channel: &str) -> Option<Binding> {
        self.0
            .iter()
            .find(|b| b.tenant == tenant && b.channel == channel)
            .cloned()
    }
}
pub trait HostPolicy: Authority {
    /// None means disabled. This must consult current configuration every time.
    fn binding(&self, tenant: &str, channel: &str) -> Option<Binding>;
    /// Resolve through the host secret provider, not a personal registry script.
    fn credential(&self, reference: &str) -> Option<String>;
    /// Must check exact payload hash/target revision, current human responder,
    /// expiration and the source actor's current tenant/channel permissions.
    /// Missing, rejected or unconfirmed approval is false. No implicit grant.
    /// Verify the human responder's current tenant membership instance.
    fn responder_current(&self, _tenant: &str, _principal: &str, _membership: &str) -> bool {
        false
    }
    /// Resolve the operator-configured Agent from its live credential registry,
    /// checking current membership, channel role and channel.post capability.
    /// None disables public source returns.
    fn return_agent(&self, _tenant: &str, _channel: &str) -> Option<ChatActor> {
        None
    }
}
struct ReviewApproval {
    request_id: String,
    source: pharos_server::human_requests::Source,
    decision_id: String,
    approved: bool,
}
fn source_actor(actor: &pharos_server::feedback::Actor) -> Option<ChatActor> {
    let kind = match actor.kind.as_str() {
        "user" if actor.id == actor.owner => pharos_server::collaboration::ChatActorKind::User,
        "agent" => pharos_server::collaboration::ChatActorKind::Agent,
        _ => return None,
    };
    Some(ChatActor {
        kind,
        actor_id: actor.id.clone(),
        owner_principal_id: actor.owner.clone(),
        membership_instance: actor.membership.clone(),
        session_ref: None,
    })
}
fn review_approval(
    rt: &TenantRuntime,
    host: &impl HostPolicy,
    c: &Candidate,
    effect_check: bool,
    security: bool,
) -> Option<ReviewApproval> {
    use pharos_server::human_requests::{OptionItem, Source, Spec};
    if !host.allowed(
        rt.id().as_str(),
        &c.actor,
        &c.channel,
        c.source_thread.as_deref(),
    ) || (!security
        && !host.allowed(
            rt.id().as_str(),
            &c.actor,
            &c.channel,
            c.review_thread.as_deref(),
        ))
    {
        return None;
    }
    let actor = source_actor(&c.actor)?;
    let source = Source {
        kind: if security {
            "feedback_security_release"
        } else {
            "feedback"
        }
        .into(),
        id: c.receipt.clone(),
        revision: c.target.revision.clone(),
        hash: hex::encode(&c.payload_hash),
    };
    let spec = Spec {
        kind: "approval".into(),
        question: if security {
            "Review this private security feedback before allowing public publication."
        } else {
            "Review the complete feedback and publication target before deciding."
        }
        .into(),
        options: vec![
            OptionItem {
                id: if security { "publish" } else { "approve" }.into(),
                label: if security { "Publish" } else { "Approve" }.into(),
            },
            OptionItem {
                id: if security { "keep_private" } else { "reject" }.into(),
                label: if security { "Keep private" } else { "Reject" }.into(),
            },
        ],
        eligible: "reviewers".into(),
        // This release's feedback policy has no time deadline. Generic
        // HumanRequest expiry is checked if future configurations add one.
        expires_at: None,
    };
    let request = if security {
        let attempt = Ledger::open(rt).ok()?.security_attempt(&c.receipt).ok()??;
        if attempt.channel != c.channel
            || attempt.payload_hash != c.payload_hash
            || attempt.config_revision != c.target.revision
        {
            return None;
        }
        let key = format!("feedback-security-release-v3-{}", attempt.id);
        let request = rt
            .collaboration()
            .ok()?
            .human_request_by_key(&actor, &c.channel, &key, &source)
            .ok()??;
        if attempt.human_request.as_deref() != Some(request.id.as_str())
            || attempt.review_thread != request.thread_id
        {
            return None;
        }
        request
    } else {
        let key = format!(
            "feedback-review-{}-{}",
            c.receipt,
            hex::encode(&c.payload_hash)
        );
        rt.create_human_request(
            &actor,
            &c.channel,
            c.review_thread.as_deref()?,
            &key,
            &spec,
            &source,
        )
        .ok()?
    };
    if request.spec != spec
        || !host.allowed(
            rt.id().as_str(),
            &c.actor,
            &c.channel,
            Some(&request.thread_id),
        )
    {
        return None;
    }
    if effect_check
        && request.spec.expires_at.is_some_and(|deadline| {
            deadline <= 0
                || std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(true, |now| now.as_secs() >= deadline as u64)
        })
    {
        return None;
    }
    let decision = rt
        .human_source_decision(&actor, &c.channel, &request.id, &source)
        .ok()??;
    if request.state != "answered"
        || decision.revision.checked_add(1) != Some(request.revision)
        || !(if security {
            matches!(
                decision.answer.option_id.as_deref(),
                Some("publish" | "keep_private")
            )
        } else {
            matches!(
                decision.answer.option_id.as_deref(),
                Some("approve" | "reject")
            )
        })
    {
        return None;
    }
    if effect_check {
        let (principal, membership) = rt
            .human_decision_responder(&actor, &c.channel, &request.id, &source)
            .ok()??;
        if !host.responder_current(rt.id().as_str(), &principal, &membership)
            || !Ledger::open(rt)
                .ok()?
                .review_viewed(
                    &c.receipt,
                    &request.id,
                    &principal,
                    &membership,
                    &c.payload_hash,
                )
                .ok()?
        {
            return None;
        }
    }
    Some(ReviewApproval {
        request_id: request.id,
        source,
        approved: decision.answer.option_id.as_deref()
            == Some(if security { "publish" } else { "approve" }),
        decision_id: decision.id,
    })
}
fn repo_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}
fn target_ok(b: &Binding, c: &Candidate, tenant: &str) -> bool {
    b.tenant == tenant
        && b.review_required == b.target.review_required
        && b.channel == c.channel
        && b.target == c.target
        && repo_part(&b.target.owner)
        && repo_part(&b.target.repo)
        && b.target.repository_id > 0
        && !b.credential_ref.is_empty()
        && b.credential_ref.len() <= 512
        && !b.credential_ref.chars().any(char::is_control)
}
/// Exact marker is public and opaque. It never contains an actor, tenant,
/// channel, Thread, local path, credential or conversation content.
pub fn marker(receipt: &str) -> String {
    format!("<!-- pharos-feedback:{receipt} -->")
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    Published,
    Uncertain,
    Deferred,
    Rejected,
}
pub struct GithubPublisher {
    client: reqwest::Client,
    base: String,
    #[cfg(test)]
    poll_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl GithubPublisher {
    pub fn new() -> std::result::Result<Self, reqwest::Error> {
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .build()?,
            base: "https://api.github.com".into(),
            #[cfg(test)]
            poll_count: std::sync::Arc::default(),
        })
    }
    #[cfg(test)]
    pub(crate) fn test_endpoint(base: String) -> Self {
        let uri: axum::http::Uri = base.parse().expect("valid fixture endpoint");
        let authority = uri.authority().expect("fixture authority");
        assert!(uri.scheme_str() == Some("http") && authority.host() == "127.0.0.1"
            && authority.port_u16().is_some_and(|p| p != 0)
            && base == format!("http://{authority}"), "fixture endpoint must be exact IPv4 loopback");
        Self {
            client: reqwest::Client::builder()
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            base,
            poll_count: std::sync::Arc::default(),
        }
    }
    #[cfg(test)]
    pub(crate) fn poll_counter(&self) -> std::sync::Arc<std::sync::atomic::AtomicUsize> { self.poll_count.clone() }
    #[cfg(test)]
    pub(crate) async fn probe_transport(&self) -> Result<()> {
        self.client.get(format!("{}/fixture-probe", self.base)).send().await.map_err(|_| Error::InvalidPath)?;
        Ok(())
    }
    /// One scheduler pass. Each candidate is independently reauthorized; a
    /// missing config or unconfirmed review remains pending without network I/O.
    pub async fn dispatch_ready(
        &self,
        rt: &TenantRuntime,
        host: &impl HostPolicy,
        limit: u32,
    ) -> Result<Vec<(String, Dispatch)>> {
        let candidates = Ledger::open(rt)?.accepted(limit)?;
        let mut result = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let outcome = self.dispatch(rt, host, &candidate).await?;
            result.push((candidate.receipt, outcome));
        }
        #[cfg(test)]
        self.poll_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(result)
    }
    /// Trusted integration adapter: call only after signature, subscription and
    /// repository verification in the existing GitHub webhook boundary. The
    /// caller may replay a page after lost ACK; ledger delivery keys deduplicate.
    /// This records wake/return intent and never creates another GitHub issue.
    pub fn record_verified_issue_event(
        &self,
        rt: &TenantRuntime,
        target: &Target,
        number: u64,
        delivery: &str,
        digest: &[u8],
        kind: &str,
        action: &str,
    ) -> Result<()> {
        if !repo_part(&target.owner)
            || !repo_part(&target.repo)
            || target.repository_id <= 0
            || !matches!(kind, "issue" | "pull_request")
        {
            return Err(Error::InvalidPath);
        }
        let mut ledger = Ledger::open(rt)?;
        ledger.store_verified_event(
            &target.owner,
            &target.repo,
            target.repository_id,
            number,
            delivery,
            digest,
            kind,
            action,
        )?;
        // Remaining pages stay durable for worker processing.
        ledger.link_verified_event(100)?;
        Ok(())
    }
    pub fn link_verified_events(&self, rt: &TenantRuntime, limit: u32) -> Result<bool> {
        Ledger::open(rt)?.link_verified_event(limit)
    }
    /// One bounded fair source-return pass. Unauthorized entries remain pending.
    pub fn deliver_ready_returns(
        &self,
        rt: &TenantRuntime,
        host: &impl HostPolicy,
        limit: u32,
    ) -> Result<usize> {
        let candidates = Ledger::open(rt)?.return_candidates(limit)?;
        let mut total = 0;
        for candidate in candidates {
            match self.deliver_returns(rt, host, &candidate) {
                Ok(n) => total += n,
                Err(Error::NotFound) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }
    /// Replay-safe delivery through the existing shared chat ledger. Consent
    /// was persisted with the submission; source and Agent authorization are
    /// rechecked immediately before each post. No requester impersonation.
    pub fn deliver_returns(
        &self,
        rt: &TenantRuntime,
        host: &impl HostPolicy,
        candidate: &Candidate,
    ) -> Result<usize> {
        let tenant = rt.id().as_str();
        let Some(thread) = candidate.source_thread.as_deref() else {
            return Ok(0);
        };
        let mut ledger = Ledger::open(rt)?;
        let receipt = ledger.get(
            host,
            &candidate.actor,
            &candidate.channel,
            &candidate.receipt,
        )?;
        let Some(url) = receipt.issue_url else {
            return Ok(0);
        };
        let deliveries = ledger.pending_returns(
            host,
            &candidate.actor,
            &candidate.channel,
            &candidate.receipt,
        )?;
        let mut delivered = 0;
        for delivery in deliveries {
            if !host
                .binding(tenant, &candidate.channel)
                .is_some_and(|b| target_ok(&b, candidate, tenant))
                || !host.allowed(tenant, &candidate.actor, &candidate.channel, Some(thread))
            {
                break;
            }
            let Some(agent) = host.return_agent(tenant, &candidate.channel) else {
                break;
            };
            if !matches!(
                agent.kind,
                pharos_server::collaboration::ChatActorKind::Agent
            ) {
                break;
            }
            // Hash bounds the idempotency key without disclosing source ids.
            let mut digest = Sha256::new();
            digest.update(candidate.receipt.as_bytes());
            digest.update([0]);
            digest.update(delivery.as_bytes());
            let key = format!("feedback-return-{}", hex::encode(digest.finalize()));
            let body = format!("Feedback issue updated: {}", url);
            // post_message rechecks current Channel membership and uses the
            // existing conversation/sender-scoped durable idempotency record.
            rt.collaboration()?
                .post_message(&agent, &key, &candidate.channel, thread, &body)?;
            ledger.ack_return(
                host,
                &candidate.actor,
                &candidate.channel,
                &candidate.receipt,
                &delivery,
            )?;
            delivered += 1;
        }
        Ok(delivered)
    }
    /// Reconcile ACK after a crash between publication and HumanRequest ACK;
    /// this path never calls GitHub and preserves pending on revocation.
    pub fn reconcile_approval_acks(
        &self,
        rt: &TenantRuntime,
        host: &impl HostPolicy,
        limit: u32,
    ) -> Result<usize> {
        let mut ledger = Ledger::open(rt)?;
        let candidates = ledger.approval_ack_candidates(limit)?;
        let mut count = 0;
        for candidate in candidates {
            let Some(a) = review_approval(
                rt,
                host,
                &candidate,
                false,
                Ledger::open(rt)
                    .ok()
                    .and_then(|l| {
                        l.review_payload(&candidate.channel, &candidate.receipt)
                            .ok()
                    })
                    .is_some_and(|p| {
                        p.security_class == pharos_server::feedback::SecurityClass::PrivateSecurity
                    }),
            ) else {
                continue;
            };
            let Some(actor) = source_actor(&candidate.actor) else {
                continue;
            };
            if rt
                .human_source_ack(
                    &actor,
                    &candidate.channel,
                    &a.request_id,
                    &a.source,
                    &a.decision_id,
                )
                .is_ok()
                && ledger.approval_acknowledged(&candidate.receipt).is_ok()
            {
                count += 1
            }
        }
        Ok(count)
    }
    /// Process one accepted candidate. On every ambiguous response the recorded
    /// state is uncertain; an external_start can never be sent again. The host
    /// must run recover_interrupted on exclusive worker startup, not mid-flight.
    pub async fn dispatch(
        &self,
        rt: &TenantRuntime,
        host: &impl HostPolicy,
        candidate: &Candidate,
    ) -> Result<Dispatch> {
        let tenant = rt.id().as_str();
        let Some(binding) = host.binding(tenant, &candidate.channel) else {
            return Ok(Dispatch::Deferred);
        };
        if !target_ok(&binding, candidate, tenant)
            || !host.allowed(
                tenant,
                &candidate.actor,
                &candidate.channel,
                candidate.source_thread.as_deref(),
            )
        {
            return Ok(Dispatch::Deferred);
        }
        let payload = Ledger::open(rt)?.review_payload(&candidate.channel, &candidate.receipt)?;
        let private =
            payload.security_class == pharos_server::feedback::SecurityClass::PrivateSecurity;
        if binding.review_required || private {
            let Some(review) = review_approval(rt, host, candidate, true, private) else {
                return Ok(Dispatch::Deferred);
            };
            if !review.approved && private {
                if let Some(actor) = source_actor(&candidate.actor) {
                    let _ = rt.human_source_ack(
                        &actor,
                        &candidate.channel,
                        &review.request_id,
                        &review.source,
                        &review.decision_id,
                    );
                }
                return Ok(Dispatch::Deferred);
            }
            if !review.approved {
                let mut ledger = Ledger::open(rt)?;
                ledger.reject(
                    host,
                    &candidate.actor,
                    &candidate.channel,
                    &candidate.receipt,
                    &candidate.target,
                )?;
                let Some(actor) = source_actor(&candidate.actor) else {
                    return Ok(Dispatch::Deferred);
                };
                if rt
                    .human_source_ack(
                        &actor,
                        &candidate.channel,
                        &review.request_id,
                        &review.source,
                        &review.decision_id,
                    )
                    .is_ok()
                {
                    let _ = ledger.approval_acknowledged(&candidate.receipt);
                }
                return Ok(Dispatch::Rejected);
            }
        }
        let Some(token) = host.credential(&binding.credential_ref) else {
            return Ok(Dispatch::Deferred);
        };
        if token.is_empty() || token.chars().any(char::is_control) {
            return Ok(Dispatch::Deferred);
        }
        // Verify the immutable GitHub repository ID before publication. A
        // failed or mismatched read is safe to defer; no POST has started.
        let repo_endpoint = format!(
            "{}/repos/{}/{}",
            self.base, binding.target.owner, binding.target.repo
        );
        let verified = self
            .client
            .get(repo_endpoint)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "Pharos-feedback")
            .bearer_auth(&token)
            .send()
            .await;
        let verified = match verified {
            Ok(r) if r.status() == reqwest::StatusCode::OK => match r
                .json::<serde_json::Value>()
                .await
            {
                Ok(v) => v.get("id").and_then(|x| x.as_i64()) == Some(binding.target.repository_id),
                Err(_) => false,
            },
            _ => false,
        };
        if !verified {
            return Ok(Dispatch::Deferred);
        }
        // A second live check immediately before the irreversible admission.
        let Some(current) = host.binding(tenant, &candidate.channel) else {
            return Ok(Dispatch::Deferred);
        };
        if !target_ok(&current, candidate, tenant)
            || current.credential_ref != binding.credential_ref
            || current.review_required != binding.review_required
            || !host.allowed(
                tenant,
                &candidate.actor,
                &candidate.channel,
                candidate.source_thread.as_deref(),
            )
            || ((current.review_required || private)
                && !review_approval(rt, host, candidate, true, private).is_some_and(|r| r.approved))
        {
            return Ok(Dispatch::Deferred);
        }
        let mut ledger = Ledger::open(rt)?;
        let admitted = if private {
            let Some(review) =
                review_approval(rt, host, candidate, true, true).filter(|r| r.approved)
            else {
                return Ok(Dispatch::Deferred);
            };
            ledger.begin_security(
                host,
                &candidate.actor,
                &candidate.channel,
                &candidate.receipt,
                &binding.target,
                &review.request_id,
                &review.decision_id,
            )
        } else {
            ledger.begin(
                host,
                &candidate.actor,
                &candidate.channel,
                &candidate.receipt,
                &binding.target,
            )
        };
        let p = match admitted {
            Ok(p) => p,
            Err(Error::NotFound | Error::Conflict) => return Ok(Dispatch::Deferred),
            Err(e) => return Err(e),
        };
        // Recheck immediately after durable admission and before network I/O.
        // Once external_start is recorded, conservatively keep uncertainty even
        // if the authority disappears before this call is made.
        let current = host.binding(tenant, &candidate.channel);
        let permitted = current.as_ref().is_some_and(|b| {
            target_ok(b, candidate, tenant)
                && b.credential_ref == binding.credential_ref
                && b.review_required == binding.review_required
        }) && host.allowed(
            tenant,
            &candidate.actor,
            &candidate.channel,
            candidate.source_thread.as_deref(),
        ) && (!(binding.review_required || private)
            || review_approval(rt, host, candidate, true, private).is_some_and(|r| r.approved));
        if !permitted {
            let _ = ledger.uncertain(&p.receipt);
            return Ok(Dispatch::Uncertain);
        }
        let approval = if binding.review_required || private {
            match review_approval(rt, host, candidate, true, private) {
                Some(a) if a.approved => Some(a),
                _ => {
                    let _ = ledger.uncertain(&p.receipt);
                    return Ok(Dispatch::Uncertain);
                }
            }
        } else {
            None
        };
        let endpoint = format!(
            "{}/repos/{}/{}/issues",
            self.base, p.target.owner, p.target.repo
        );
        let body = format!("{}\n\n{}", p.body, marker(&p.receipt));
        let result = self
            .client
            .post(endpoint)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "Pharos-feedback")
            .bearer_auth(token)
            .json(&serde_json::json!({"title":p.title,"body":body}))
            .send()
            .await;
        let issue = match result {
            Ok(r) if r.status() == reqwest::StatusCode::CREATED => {
                match r.json::<serde_json::Value>().await {
                    Ok(v) => v
                        .get("number")
                        .and_then(|v| v.as_u64())
                        .zip(
                            v.get("html_url")
                                .and_then(|v| v.as_str())
                                .map(str::to_owned),
                        )
                        .zip(v.get("node_id").and_then(|v| v.as_str()).map(str::to_owned)),
                    Err(_) => None,
                }
            }
            _ => None,
        };
        if let Some(((number, url), node_id)) = issue {
            if ledger
                .published(
                    &p.receipt,
                    &p.target,
                    number,
                    &url,
                    &node_id,
                    binding.review_required || private,
                )
                .is_ok()
            {
                if let Some(a) = approval {
                    let Some(actor) = source_actor(&candidate.actor) else {
                        return Ok(Dispatch::Deferred);
                    };
                    // Failure remains visible as pending and must be reconciled
                    // by the host; it never triggers another GitHub POST.
                    if rt
                        .human_source_ack(
                            &actor,
                            &candidate.channel,
                            &a.request_id,
                            &a.source,
                            &a.decision_id,
                        )
                        .is_ok()
                    {
                        let _ = ledger.approval_acknowledged(&p.receipt);
                    }
                }
                return Ok(Dispatch::Published);
            }
        }
        // If the database became unavailable the persisted external_start still
        // fences all retries; next exclusive startup marks it uncertain.
        let _ = ledger.uncertain(&p.receipt);
        Ok(Dispatch::Uncertain)
    }
}
impl Default for GithubPublisher {
    fn default() -> Self {
        Self::new().expect("construct GitHub HTTP client")
    }
}

/// Wrap the existing Coordinator inbox, not its verification boundary. This is
/// invoked by integrations::accept only after HMAC and repository-id checks.
/// Both durable writes must succeed before webhook ACK. Replays reach both
/// journals, so a crash after either commit does not lose the other.
pub struct FeedbackInbox<'a, I> {
    pub inner: I,
    pub runtime: &'a TenantRuntime,
    pub binding: &'a Binding,
    pub publisher: &'a GithubPublisher,
}
impl<I: pharos_server::integrations::DurableInbox> pharos_server::integrations::DurableInbox
    for FeedbackInbox<'_, I>
{
    fn record(
        &mut self,
        subscription: &pharos_server::integrations::Subscription,
        delivery: &str,
        digest: &[u8; 32],
        event: &str,
        body: &[u8],
    ) -> std::result::Result<
        pharos_server::integrations::Outcome,
        pharos_server::integrations::Rejection,
    > {
        use pharos_server::integrations::{Outcome, Rejection, Source};
        let repo_id = match &subscription.source {
            Source::Github { repository_id, .. } => *repository_id,
            _ => {
                return self
                    .inner
                    .record(subscription, delivery, digest, event, body);
            }
        };
        if self.runtime.id().as_str() != self.binding.tenant
            || subscription.tenant != self.binding.tenant
            || subscription.channel != self.binding.channel
            || repo_id != self.binding.target.repository_id
        {
            return Err(Rejection::Forbidden);
        }
        let outcome = self
            .inner
            .record(subscription, delivery, digest, event, body)?;
        let kind = match event {
            "issues" | "issue_comment" => "issue",
            "pull_request" | "pull_request_review" => "pull_request",
            _ => return Ok(outcome),
        };
        let summary: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| Rejection::Invalid)?;
        let number = summary
            .get("number")
            .and_then(|n| n.as_str())
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or(Rejection::Invalid)?;
        let action = match summary.get("action").and_then(|a| a.as_str()) {
            Some("opened") => "opened",
            Some("reopened") => "reopened",
            Some("closed") => "closed",
            Some("edited") => "edited",
            _ => "unknown",
        };
        self.publisher
            .record_verified_issue_event(
                self.runtime,
                &self.binding.target,
                number,
                delivery,
                digest,
                kind,
                action,
            )
            .map_err(|e| match e {
                Error::Conflict => Rejection::Conflict,
                Error::InvalidPath => Rejection::Invalid,
                _ => Rejection::Unavailable,
            })?;
        Ok(match outcome {
            Outcome::Accepted => Outcome::Accepted,
            Outcome::Duplicate => Outcome::Duplicate,
            Outcome::Ignored => Outcome::Ignored,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_server::{
        TenantCatalog, TenantId,
        feedback::{Actor, Submission},
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    struct FixtureWebhook {
        catalog: std::path::PathBuf,
        tenant: String,
        channel: String,
        binding: Binding,
    }
    impl pharos_server_http::integrations::Backend for FixtureWebhook {
        fn receive<'a, 'b, 'c, 'd, 'e, 'f, 'async_trait>(
            &'a self,
            provider: pharos_server_http::integrations::Provider,
            subscription: &'b str,
            signature: &'c str,
            delivery: &'d str,
            event: Option<&'e str>,
            raw: &'f [u8],
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = pharos_server_http::integrations::DeliveryResult>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            'b: 'async_trait,
            'c: 'async_trait,
            'd: 'async_trait,
            'e: 'async_trait,
            'f: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                use pharos_server::integrations::{
                    self, Delivery, DurableInbox, Outcome, Rejection, Source, Subscription,
                };
                use pharos_server_http::integrations::{DeliveryResult as D, Provider};
                if !matches!(provider, Provider::Github) || subscription != "sub" {
                    return D::Forbidden;
                }
                struct Inner;
                impl DurableInbox for Inner {
                    fn record(
                        &mut self,
                        _: &Subscription,
                        _: &str,
                        _: &[u8; 32],
                        _: &str,
                        _: &[u8],
                    ) -> std::result::Result<Outcome, Rejection> {
                        Ok(Outcome::Accepted)
                    }
                }
                let Some(rt) = TenantCatalog::open(&self.catalog).ok().and_then(|c| {
                    TenantId::parse(&self.tenant)
                        .ok()
                        .and_then(|t| c.resolve(&t).ok())
                }) else {
                    return D::Unavailable;
                };
                let Ok(publisher) = GithubPublisher::new() else {
                    return D::Unavailable;
                };
                let mut inbox = FeedbackInbox {
                    inner: Inner,
                    runtime: &rt,
                    binding: &self.binding,
                    publisher: &publisher,
                };
                let sub = Subscription {
                    id: "sub".into(),
                    tenant: self.tenant.clone(),
                    channel: self.channel.clone(),
                    principal: "alice".into(),
                    source: Source::Github {
                        repository_id: 1,
                        installation_id: None,
                    },
                    secret: b"0123456789abcdef0123456789abcdef".to_vec(),
                };
                match integrations::accept(
                    &mut inbox,
                    &sub,
                    &Delivery {
                        delivery_id: delivery,
                        signature,
                        event,
                        body: raw,
                    },
                    0,
                ) {
                    Ok(Outcome::Accepted) => D::Accepted,
                    Ok(Outcome::Duplicate) => D::Duplicate,
                    Ok(Outcome::Ignored) => D::Ignored,
                    Err(Rejection::Invalid) => D::Invalid,
                    Err(Rejection::Forbidden) => D::Forbidden,
                    Err(Rejection::Conflict) => D::Conflict,
                    Err(_) => D::Unavailable,
                }
            })
        }
    }
    struct Host {
        allow: bool,
        responder: bool,
        agent: Option<ChatActor>,
        denied: Option<String>,
        binding: Binding,
    }
    impl Authority for Host {
        fn allowed(&self, _: &str, actor: &Actor, _: &str, _: Option<&str>) -> bool {
            self.allow && self.denied.as_deref() != Some(actor.id.as_str())
        }
    }
    impl HostPolicy for Host {
        fn binding(&self, _: &str, _: &str) -> Option<Binding> {
            Some(self.binding.clone())
        }
        fn credential(&self, _: &str) -> Option<String> {
            Some("fixture-token".into())
        }
        fn responder_current(&self, _: &str, _: &str, _: &str) -> bool {
            self.responder
        }
        fn return_agent(&self, _: &str, _: &str) -> Option<ChatActor> {
            self.agent.clone()
        }
    }
    impl pharos_server::product_feedback::Policy for Host {
        fn reviewer_current(&self, _: &str, _: &str, _: &str, _: &str) -> bool {
            self.responder
        }
        fn binding_current(
            &self,
            _: &str,
            _: &str,
            c: &pharos_server::product_feedback::Config,
        ) -> bool {
            self.binding.target == c.target
        }
        fn security_binding_current(
            &self,
            _: &str,
            _: &str,
            _: &pharos_server::product_feedback::Config,
        ) -> bool {
            true
        }
        fn return_agent_current(&self, _: &str, _: &str, _: &ChatActor) -> bool {
            false
        }
    }
    fn fixture() -> (tempfile::TempDir, TenantRuntime, Actor, Target) {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let rt = catalog
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        Ledger::initialize(&rt).unwrap();
        (
            dir,
            rt,
            Actor {
                kind: "user".into(),
                id: "u".into(),
                owner: "u".into(),
                membership: "m".into(),
            },
            Target {
                owner: "pai".into(),
                repo: "pharos".into(),
                repository_id: 1,
                revision: "1".into(),
                review_required: false,
            },
        )
    }
    fn server(reply: bool) -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let task = std::thread::spawn(move || {
            for phase in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&data[..pos]);
                        let len = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|x| x.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&data);
                if phase == 0 {
                    assert!(request.starts_with("GET /repos/pai/pharos "));
                    let body = r#"{"id":1}"#;
                    write!(s,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                } else {
                    observed.fetch_add(1, Ordering::SeqCst);
                    assert!(request.starts_with("POST /repos/pai/pharos/issues "));
                    if reply {
                        let body = r#"{"number":4,"html_url":"https://github.com/pai/pharos/issues/4","node_id":"node"}"#;
                        write!(s,"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                    }
                }
            }
        });
        (url, count, task)
    }
    #[tokio::test]
    async fn real_http_receipt_and_lost_reply_are_fenced() {
        for reply in [true, false] {
            let (_dir, rt, actor, target) = fixture();
            let host = Host {
                allow: true,
                responder: true,
                agent: None,
                denied: None,
                binding: Binding {
                    tenant: "tenant-a".into(),
                    channel: "c".into(),
                    target: target.clone(),
                    credential_ref: "fixture".into(),
                    review_required: false,
                },
            };
            let mut ledger = Ledger::open(&rt).unwrap();
            let receipt = ledger
                .submit(
                    &host,
                    &actor,
                    "c",
                    &target,
                    "key",
                    &Submission {
                        security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
                        title: "Title".into(),
                        body: "Body".into(),
                        source_thread: None,
                        review_thread: None,
                        return_to_thread: false,
                    },
                )
                .unwrap();
            let candidate = ledger.accepted(10).unwrap().remove(0);
            drop(ledger);
            let (url, count, thread) = server(reply);
            let publisher = GithubPublisher::test_endpoint(url);
            assert_eq!(
                publisher.dispatch(&rt, &host, &candidate).await.unwrap(),
                if reply {
                    Dispatch::Published
                } else {
                    Dispatch::Uncertain
                }
            );
            thread.join().unwrap();
            assert_eq!(count.load(Ordering::SeqCst), 1);
            let mut ledger = Ledger::open(&rt).unwrap();
            assert_eq!(
                ledger.get(&host, &actor, "c", &receipt.id).unwrap().state,
                if reply { "published" } else { "uncertain" }
            );
            assert!(ledger.accepted(10).unwrap().is_empty());
        }
    }
    #[tokio::test]
    async fn revoked_source_or_required_review_never_starts_network() {
        let (_dir, rt, actor, target) = fixture();
        let mut host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: "c".into(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let r = ledger
            .submit(
                &host,
                &actor,
                "c",
                &target,
                "key",
                &Submission {
                    security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
                    title: "Title".into(),
                    body: "Body".into(),
                    source_thread: None,
                    review_thread: None,
                    return_to_thread: false,
                },
            )
            .unwrap();
        let candidate = ledger.accepted(10).unwrap().remove(0);
        drop(ledger);
        let publisher = GithubPublisher::test_endpoint("http://127.0.0.1:1".into());
        host.allow = false;
        assert_eq!(
            publisher.dispatch(&rt, &host, &candidate).await.unwrap(),
            Dispatch::Deferred
        );
        host.allow = true;
        host.binding.review_required = true;
        assert_eq!(
            publisher.dispatch(&rt, &host, &candidate).await.unwrap(),
            Dispatch::Deferred
        );
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .get(&host, &actor, "c", &r.id)
                .unwrap()
                .state,
            "accepted"
        );
    }
    #[tokio::test]
    async fn deferred_first_candidate_does_not_starve_next_after_restart() {
        let (_dir, rt, actor, target) = fixture();
        let mut host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: "c".into(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
            title: "Title".into(),
            body: "Body".into(),
            source_thread: None,
            review_thread: None,
            return_to_thread: false,
        };
        ledger
            .submit(&host, &actor, "c", &target, "first", &input)
            .unwrap();
        let mut second = actor.clone();
        second.id = "second".into();
        second.owner = "second".into();
        let receipt = ledger
            .submit(&host, &second, "c", &target, "second", &input)
            .unwrap();
        drop(ledger);
        host.denied = Some(actor.id.clone());
        let (url, count, thread) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        // Separate ledger opens simulate scheduler/process reconstruction.
        let next = publisher.dispatch_ready(&rt, &host, 1).await.unwrap();
        assert_eq!(next[0], (receipt.id, Dispatch::Published));
        thread.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn agent_http_real_identity_review_local_github_and_ack() {
        use crate::{
            feedback_runtime::{FeedbackBinding, FeedbackRuntime},
            worker::SecretRef,
        };
        use better_auth::integrations::axum::AxumIntegration;
        use pharos_server::{
            agents::{Authority as RegistryAuthority, Registry, User},
            bootstrap::{BootstrapOwner, initialize_new, open_ready},
            identity::build_auth,
        };
        use pharos_server_http::server_identity::tenant_bridge::{
            BetterAuthSessions, IdentityTenantBridge,
        };
        use std::os::unix::fs::PermissionsExt;
        struct Live {
            tenant: String,
            owner: String,
            membership: String,
        }
        impl RegistryAuthority for Live {
            fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
                t == self.tenant && p == self.owner && m == self.membership
            }
            fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
                self.membership_current(t, p, m)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let host_config = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
        let secret = "synthetic-test-secret-32-bytes-long";
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &host_config),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        let handles = open_ready(&root).await.unwrap();
        let tenant = status.tenant_id.unwrap();
        let owner = status.owner_id.unwrap();
        let tid = TenantId::parse(&tenant).unwrap();
        let membership = handles.tenants.membership_id(&owner, &tid).await.unwrap();
        let (_, rt) = handles.tenants.resolve(&owner, &tid).await.unwrap();
        let chat = rt.collaboration().unwrap();
        Ledger::open(&rt).unwrap();
        let owner_chat = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: owner.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let channel = chat
            .create_channel(&owner_chat, "channel", "Fixture")
            .unwrap()
            .channel_id;
        let thread = chat
            .create_thread(&owner_chat, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        let mut registry = Registry::open(&rt).unwrap();
        let authority = Live {
            tenant: tenant.clone(),
            owner: owner.clone(),
            membership: membership.clone(),
        };
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        let (agent, token) = registry
            .register(
                &authority,
                &User {
                    principal: &owner,
                    membership: &membership,
                },
                "Agent",
                None,
                None,
                expires,
                &["feedback.submit".into()],
            )
            .unwrap();
        let agent_chat = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::Agent,
            actor_id: agent.id.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", true)
            .unwrap();
        let auth = build_auth(
            crate::auth_config(secret.into(), &host_config),
            &handles.identity,
        )
        .await
        .unwrap();
        let bridge = Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth.clone()),
            tenants: handles.tenants,
        });
        let token_file = dir.path().join("fixture-token");
        std::fs::write(&token_file, "synthetic-token").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let runtime = FeedbackRuntime {
            entries: vec![FeedbackBinding {
                tenant: tenant.clone(),
                channel: channel.clone(),
                repository_owner: "pai".into(),
                repository_name: "pharos".into(),
                repository_id: 1,
                revision: "1".into(),
                review_required: true,
                github_secret: SecretRef::File {
                    path: token_file.to_string_lossy().into_owned(),
                },
                return_agent_id: None,
                return_agent_secret: None,
            }],
            bridge: bridge.clone(),
        };
        let origins = std::collections::HashSet::from(["https://pharos.constpi.com".into()]);
        let router = axum::Router::new()
            .nest("/auth", auth.clone().axum_router())
            .with_state(auth)
            .merge(pharos_server_http::feedback::feedback_router(
                bridge.clone(),
                runtime.clone(),
                origins.clone(),
            ))
            .merge(pharos_server_http::human_requests::human_requests_router(
                bridge, origins,
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::new();
        let base = format!("http://{address}");
        let login = client.post(format!("{base}/auth/sign-in/email")).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").json(&serde_json::json!({"email":"owner@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert_eq!(login.status(), 200);
        let cookie = login
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let channel_base = format!("{base}/api/v1/tenants/{tenant}/channels/{channel}");
        let response = client.post(format!("{channel_base}/agent-feedback")).bearer_auth(&token).header("Idempotency-Key", "agent-submit").json(&serde_json::json!({"title":"Public title","body":"Public details","securityClass":"public_feedback","configRevision":"1","reviewThreadId":thread,"returnToThread":false})).send().await.unwrap();
        assert_eq!(response.status(), 202);
        let receipt = response.json::<serde_json::Value>().await.unwrap()["receipt"]
            .as_str()
            .unwrap()
            .to_string();
        let recovered = client
            .get(format!(
                "{channel_base}/agent-feedback/requests/agent-submit"
            ))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(recovered.status(), 200);
        assert_eq!(
            recovered.json::<serde_json::Value>().await.unwrap()["receipt"],
            receipt
        );
        let (url, count, tcp) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &runtime, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        let request = rt
            .human_requests(&owner_chat, &channel, None)
            .unwrap()
            .remove(0);
        let review = format!("{channel_base}/feedback/{receipt}/reviews/{}", request.id);
        let response = client
            .get(&review)
            .header("Host", "pharos.constpi.com")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let payload = response.json::<serde_json::Value>().await.unwrap();
        assert_eq!(payload["title"], "Public title");
        assert_eq!(payload["body"], "Public details");
        assert_eq!(payload["repository"], "pai/pharos");
        let viewed = client.post(format!("{review}/view")).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").header("Cookie", &cookie).json(&serde_json::json!({"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(viewed.status(), 200);
        let decision = client.post(format!("{channel_base}/human-requests/{}/decisions", request.id)).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").header("Cookie", &cookie).header("Idempotency-Key", "approve").json(&serde_json::json!({"revision":request.revision,"answer":{"optionId":"approve","text":null}})).send().await.unwrap();
        assert_eq!(decision.status(), 200);
        assert_eq!(
            publisher.dispatch_ready(&rt, &runtime, 1).await.unwrap()[0].1,
            Dispatch::Published
        );
        tcp.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let source = pharos_server::human_requests::Source {
            kind: "feedback".into(),
            id: receipt,
            revision: "1".into(),
            hash: payload["payloadHash"].as_str().unwrap().into(),
        };
        assert_eq!(
            rt.human_source_decision(&agent_chat, &channel, &request.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        task.abort();
    }
    async fn capture_security(receipts: &mut Vec<serde_json::Value>, operation: &str, request: Option<serde_json::Value>, response: reqwest::Response) -> serde_json::Value {
        let status = response.status().as_u16();
        let cache_control = response.headers().get("cache-control").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let body = response.json::<serde_json::Value>().await.unwrap();
        receipts.push(serde_json::json!({"operationId": operation, "status": status, "cacheControl": cache_control, "request": request, "response": body}));
        body
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn private_security_release_http_human_approval_and_ack() {
        use crate::{
            feedback_runtime::{FeedbackBinding, FeedbackRuntime},
            worker::SecretRef,
        };
        use better_auth::integrations::axum::AxumIntegration;
        use pharos_server::{
            agents::{Authority as RegistryAuthority, Registry, User},
            bootstrap::{BootstrapOwner, initialize_new, open_ready},
            identity::build_auth,
        };
        use pharos_server_http::server_identity::tenant_bridge::{
            BetterAuthSessions, IdentityTenantBridge,
        };
        use std::os::unix::fs::PermissionsExt;
        struct Live {
            tenant: String,
            owner: String,
            membership: String,
        }
        impl RegistryAuthority for Live {
            fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
                t == self.tenant && p == self.owner && m == self.membership
            }
            fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
                self.membership_current(t, p, m)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let host_config = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
        let secret = "synthetic-test-secret-32-bytes-long";
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &host_config),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        let handles = open_ready(&root).await.unwrap();
        let tenant = status.tenant_id.unwrap();
        let owner = status.owner_id.unwrap();
        let tid = TenantId::parse(&tenant).unwrap();
        let membership = handles.tenants.membership_id(&owner, &tid).await.unwrap();
        let (_, rt) = handles.tenants.resolve(&owner, &tid).await.unwrap();
        let chat = rt.collaboration().unwrap();
        Ledger::open(&rt).unwrap();
        let owner_chat = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: owner.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let channel = chat
            .create_channel(&owner_chat, "channel", "Fixture")
            .unwrap()
            .channel_id;
        let thread = chat
            .create_thread(&owner_chat, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        let mut registry = Registry::open(&rt).unwrap();
        let authority = Live {
            tenant: tenant.clone(),
            owner: owner.clone(),
            membership: membership.clone(),
        };
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        let (agent, token) = registry
            .register(
                &authority,
                &User {
                    principal: &owner,
                    membership: &membership,
                },
                "Agent",
                None,
                None,
                expires,
                &["feedback.submit".into()],
            )
            .unwrap();
        let agent_chat = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::Agent,
            actor_id: agent.id.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", true)
            .unwrap();
        let auth = build_auth(
            crate::auth_config(secret.into(), &host_config),
            &handles.identity,
        )
        .await
        .unwrap();
        let bridge = Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth.clone()),
            tenants: handles.tenants,
        });
        let token_file = dir.path().join("fixture-token");
        std::fs::write(&token_file, "synthetic-token").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let runtime = FeedbackRuntime {
            entries: vec![FeedbackBinding {
                tenant: tenant.clone(),
                channel: channel.clone(),
                repository_owner: "pai".into(),
                repository_name: "pharos".into(),
                repository_id: 1,
                revision: "1".into(),
                review_required: true,
                github_secret: SecretRef::File {
                    path: token_file.to_string_lossy().into_owned(),
                },
                return_agent_id: None,
                return_agent_secret: None,
            }],
            bridge: bridge.clone(),
        };
        let origins = std::collections::HashSet::from(["https://pharos.constpi.com".into()]);
        let router = axum::Router::new()
            .nest("/auth", auth.clone().axum_router())
            .with_state(auth)
            .merge(pharos_server_http::feedback::feedback_router(
                bridge.clone(),
                runtime.clone(),
                origins.clone(),
            ))
            .merge(pharos_server_http::human_requests::human_requests_router(
                bridge, origins,
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::new();
        let base = format!("http://{address}");
        let login = client.post(format!("{base}/auth/sign-in/email")).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").json(&serde_json::json!({"email":"owner@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert_eq!(login.status(), 200);
        let cookie = login
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let channel_base = format!("{base}/api/v1/tenants/{tenant}/channels/{channel}");
        let response = client.post(format!("{channel_base}/agent-feedback")).bearer_auth(&token).header("Idempotency-Key", "agent-submit").json(&serde_json::json!({"title":"Public title","body":"Public details","securityClass":"private_security","configRevision":"1","returnToThread":false})).send().await.unwrap();
        assert_eq!(response.status(), 202);
        let receipt = response.json::<serde_json::Value>().await.unwrap()["receipt"]
            .as_str()
            .unwrap()
            .to_string();
        let recovered = client
            .get(format!(
                "{channel_base}/agent-feedback/requests/agent-submit"
            ))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(recovered.status(), 200);
        assert_eq!(
            recovered.json::<serde_json::Value>().await.unwrap()["receipt"],
            receipt
        );
        let (url, count, tcp) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &runtime, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        assert!(
            rt.human_requests(&owner_chat, &channel, None)
                .unwrap()
                .is_empty()
        );
        let mut receipts = Vec::new();
        let release = client
            .post(format!(
                "{channel_base}/feedback/{receipt}/security-releases"
            ))
            .header("Host", "pharos.constpi.com")
            .header("Origin", "https://pharos.constpi.com")
            .header("Cookie", &cookie)
            .header("Idempotency-Key", "release-attempt")
            .json(&serde_json::json!({"reviewThreadId":thread}))
            .send()
            .await
            .unwrap();
        assert_eq!(release.status(), 200);
        capture_security(&mut receipts, "requestFeedbackSecurityRelease", Some(serde_json::json!({"reviewThreadId":thread})), release).await;
        let second_thread = chat
            .create_thread(&owner_chat, "second-review", &channel, "Other review")
            .unwrap()
            .thread_id;
        let changed = client
            .post(format!(
                "{channel_base}/feedback/{receipt}/security-releases"
            ))
            .header("Host", "pharos.constpi.com")
            .header("Origin", "https://pharos.constpi.com")
            .header("Cookie", &cookie)
            .header("Idempotency-Key", "release-attempt")
            .json(&serde_json::json!({"reviewThreadId":second_thread}))
            .send()
            .await
            .unwrap();
        assert_eq!(changed.status(), 409);
        capture_security(&mut receipts, "requestFeedbackSecurityRelease", Some(serde_json::json!({"reviewThreadId":second_thread})), changed).await;
        let request = rt
            .human_requests(&owner_chat, &channel, None)
            .unwrap()
            .remove(0);
        let review = format!(
            "{channel_base}/feedback/{receipt}/security-reviews/{}",
            request.id
        );
        let other_source = client
            .get(format!(
                "{channel_base}/feedback/not-the-receipt/security-reviews/{}",
                request.id
            ))
            .header("Host", "pharos.constpi.com")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(other_source.status(), 404);
        capture_security(&mut receipts, "getFeedbackSecurityReview", None, other_source).await;
        let wrong = client
            .get(format!(
                "{channel_base}/feedback/{receipt}/reviews/{}",
                request.id
            ))
            .header("Host", "pharos.constpi.com")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 404);
        let response = client
            .get(&review)
            .header("Host", "pharos.constpi.com")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let payload = capture_security(&mut receipts, "getFeedbackSecurityReview", None, response).await;
        assert_eq!(payload["title"], "Public title");
        assert_eq!(payload["body"], "Public details");
        assert_eq!(payload["repository"], "pai/pharos");
        let before=client.post(format!("{review}/decision")).header("Host","pharos.constpi.com").header("Origin","https://pharos.constpi.com").header("Cookie",&cookie).header("Idempotency-Key","early").json(&serde_json::json!({"revision":request.revision,"answer":{"optionId":"publish","text":null},"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(before.status(), 403);
        capture_security(&mut receipts, "decideFeedbackSecurityReview", Some(serde_json::json!({"revision":request.revision,"answer":{"optionId":"publish","text":null},"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})), before).await;
        let bypass=client.post(format!("{channel_base}/human-requests/{}/decisions",request.id)).header("Host","pharos.constpi.com").header("Origin","https://pharos.constpi.com").header("Cookie",&cookie).header("Idempotency-Key","bypass").json(&serde_json::json!({"revision":request.revision,"answer":{"optionId":"publish","text":null}})).send().await.unwrap();
        assert_ne!(bypass.status(), 200);
        let viewed = client.post(format!("{review}/view")).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").header("Cookie", &cookie).json(&serde_json::json!({"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(viewed.status(), 200);
        capture_security(&mut receipts, "confirmFeedbackSecurityReviewView", Some(serde_json::json!({"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})), viewed).await;
        let kept=client.post(format!("{review}/decision")).header("Host","pharos.constpi.com").header("Origin","https://pharos.constpi.com").header("Cookie",&cookie).header("Idempotency-Key","keep").json(&serde_json::json!({"revision":request.revision,"answer":{"optionId":"keep_private","text":null},"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(kept.status(), 200);
        capture_security(&mut receipts, "decideFeedbackSecurityReview", Some(serde_json::json!({"revision":request.revision,"answer":{"optionId":"keep_private","text":null},"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})), kept).await;
        let previous_source = pharos_server::human_requests::Source {
            kind: "feedback_security_release".into(),
            id: receipt.clone(),
            revision: "1".into(),
            hash: payload["payloadHash"].as_str().unwrap().into(),
        };
        assert_eq!(
            rt.human_source_decision(&agent_chat, &channel, &request.id, &previous_source)
                .unwrap()
                .unwrap()
                .delivery,
            "pending"
        );
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", false)
            .unwrap();
        let denied = client
            .post(format!(
                "{channel_base}/feedback/{receipt}/security-releases"
            ))
            .header("Host", "pharos.constpi.com")
            .header("Origin", "https://pharos.constpi.com")
            .header("Cookie", &cookie)
            .header("Idempotency-Key", "new-attempt")
            .json(
                &serde_json::json!({"reviewThreadId":second_thread,"previousRequestId":request.id}),
            )
            .send()
            .await
            .unwrap();
        assert_ne!(denied.status(), 200);
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .security_attempt(&receipt)
                .unwrap()
                .unwrap()
                .human_request
                .as_deref(),
            Some(request.id.as_str())
        );
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", true)
            .unwrap();
        let next = client
            .post(format!(
                "{channel_base}/feedback/{receipt}/security-releases"
            ))
            .header("Host", "pharos.constpi.com")
            .header("Origin", "https://pharos.constpi.com")
            .header("Cookie", &cookie)
            .header("Idempotency-Key", "new-attempt")
            .json(
                &serde_json::json!({"reviewThreadId":second_thread,"previousRequestId":request.id}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(next.status(), 200);
        assert_eq!(
            rt.human_source_decision(&agent_chat, &channel, &request.id, &previous_source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        let next_id = next.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_string();
        let request = rt
            .human_requests(&owner_chat, &channel, None)
            .unwrap()
            .into_iter()
            .find(|r| r.id == next_id)
            .unwrap();
        let review = format!(
            "{channel_base}/feedback/{receipt}/security-reviews/{}",
            request.id
        );
        let payload = client
            .get(&review)
            .header("Host", "pharos.constpi.com")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        let viewed=client.post(format!("{review}/view")).header("Host","pharos.constpi.com").header("Origin","https://pharos.constpi.com").header("Cookie",&cookie).json(&serde_json::json!({"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(viewed.status(), 200);
        let decision = client.post(format!("{review}/decision")).header("Host", "pharos.constpi.com").header("Origin", "https://pharos.constpi.com").header("Cookie", &cookie).header("Idempotency-Key", "approve").json(&serde_json::json!({"revision":request.revision,"answer":{"optionId":"publish","text":null},"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(decision.status(), 200);
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", false)
            .unwrap();
        assert_eq!(
            publisher.dispatch_ready(&rt, &runtime, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        chat.set_member(&owner_chat, &channel, &agent_chat, "member", true)
            .unwrap();
        assert_eq!(
            publisher.dispatch_ready(&rt, &runtime, 1).await.unwrap()[0].1,
            Dispatch::Published
        );
        tcp.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let source = pharos_server::human_requests::Source {
            kind: "feedback_security_release".into(),
            id: receipt,
            revision: "1".into(),
            hash: payload["payloadHash"].as_str().unwrap().into(),
        };
        assert_eq!(
            rt.human_source_decision(&agent_chat, &channel, &request.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        if let Ok(path) = std::env::var("PHAROS_FEEDBACK_SECURITY_RECEIPTS") {
            std::fs::write(path, serde_json::to_vec_pretty(&receipts).unwrap()).unwrap();
        }
        task.abort();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_registry_revocation_capability_and_channel_remove_block_effect() {
        use crate::{
            feedback_runtime::{FeedbackBinding, FeedbackRuntime},
            worker::SecretRef,
        };
        use pharos_server::{
            agents::{Authority as RegistryAuthority, Registry, User},
            bootstrap::{BootstrapOwner, initialize_new, open_ready},
            identity::build_auth,
        };
        use pharos_server_http::server_identity::tenant_bridge::{
            BetterAuthSessions, IdentityTenantBridge,
        };
        use std::os::unix::fs::PermissionsExt;
        struct Live {
            tenant: String,
            owner: String,
            membership: String,
        }
        impl RegistryAuthority for Live {
            fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
                t == self.tenant && p == self.owner && m == self.membership
            }
            fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
                self.membership_current(t, p, m)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let host_config = crate::HostConfig::new("https://fixture.example.test").unwrap();
        let secret = "synthetic-test-secret-32-bytes-long";
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &host_config),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        let handles = open_ready(&root).await.unwrap();
        let tenant = status.tenant_id.unwrap();
        let owner = status.owner_id.unwrap();
        let tid = TenantId::parse(&tenant).unwrap();
        let membership = handles.tenants.membership_id(&owner, &tid).await.unwrap();
        let (_, rt) = handles.tenants.resolve(&owner, &tid).await.unwrap();
        let store = rt.collaboration().unwrap();
        Ledger::open(&rt).unwrap();
        let owner_chat = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: owner.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let channel = store
            .create_channel(&owner_chat, "channel", "Fixture")
            .unwrap()
            .channel_id;
        let mut registry = Registry::open(&rt).unwrap();
        let authority = Live {
            tenant: tenant.clone(),
            owner: owner.clone(),
            membership: membership.clone(),
        };
        let user = User {
            principal: &owner,
            membership: &membership,
        };
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        let mut agents = Vec::new();
        for i in 0..3 {
            let (agent, _) = registry
                .register(
                    &authority,
                    &user,
                    &format!("Agent {i}"),
                    None,
                    None,
                    expires,
                    &["feedback.submit".into()],
                )
                .unwrap();
            let chat = ChatActor {
                kind: pharos_server::collaboration::ChatActorKind::Agent,
                actor_id: agent.id.clone(),
                owner_principal_id: owner.clone(),
                membership_instance: membership.clone(),
                session_ref: None,
            };
            store
                .set_member(&owner_chat, &channel, &chat, "member", true)
                .unwrap();
            agents.push((agent, chat));
        }
        let auth = build_auth(
            crate::auth_config(secret.into(), &host_config),
            &handles.identity,
        )
        .await
        .unwrap();
        let bridge = Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth),
            tenants: handles.tenants,
        });
        let credential_file = dir.path().join("fixture-token");
        std::fs::write(&credential_file, "synthetic-token").unwrap();
        std::fs::set_permissions(&credential_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let runtime = FeedbackRuntime {
            entries: vec![FeedbackBinding {
                tenant: tenant.clone(),
                channel: channel.clone(),
                repository_owner: "pai".into(),
                repository_name: "pharos".into(),
                repository_id: 1,
                revision: "1".into(),
                review_required: false,
                github_secret: SecretRef::File {
                    path: credential_file.to_string_lossy().into_owned(),
                },
                return_agent_id: None,
                return_agent_secret: None,
            }],
            bridge,
        };
        let target = Target {
            owner: "pai".into(),
            repo: "pharos".into(),
            repository_id: 1,
            revision: "1".into(),
            review_required: false,
        };
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
            title: "Public".into(),
            body: "Details".into(),
            source_thread: None,
            review_thread: None,
            return_to_thread: false,
        };
        for (n, (a, _)) in agents.iter().enumerate() {
            let actor = Actor {
                kind: "agent".into(),
                id: a.id.clone(),
                owner: owner.clone(),
                membership: membership.clone(),
            };
            Ledger::open(&rt)
                .unwrap()
                .submit(
                    &runtime,
                    &actor,
                    &channel,
                    &target,
                    &format!("key-{n}"),
                    &input,
                )
                .unwrap();
        }
        for (agent, _) in &agents {
            let actor = Actor {
                kind: "agent".into(),
                id: agent.id.clone(),
                owner: owner.clone(),
                membership: membership.clone(),
            };
            assert!(runtime.allowed(&tenant, &actor, &channel, None));
        }
        registry.revoke(&authority, &user, &agents[0].0.id).unwrap();
        rt.open_database()
            .unwrap()
            .execute(
                "DELETE FROM ag_cap WHERE agent_id=?1 AND capability='feedback.submit'",
                [&agents[1].0.id],
            )
            .unwrap();
        store
            .set_member(&owner_chat, &channel, &agents[2].1, "member", false)
            .unwrap();
        for (agent, _) in &agents {
            let actor = Actor {
                kind: "agent".into(),
                id: agent.id.clone(),
                owner: owner.clone(),
                membership: membership.clone(),
            };
            assert!(!runtime.allowed(&tenant, &actor, &channel, None));
        }
        let publisher = GithubPublisher::test_endpoint("http://127.0.0.1:1".into());
        let results = publisher.dispatch_ready(&rt, &runtime, 3).await.unwrap();
        assert_eq!(results.len(), 3);
        assert!(
            results
                .iter()
                .all(|(_, state)| *state == Dispatch::Deferred)
        );
    }
    #[tokio::test]
    async fn security_keep_private_is_acknowledged_without_external_effect() {
        let (_dir, rt, actor, target) = fixture();
        let source_actor = source_actor(&actor).unwrap();
        let reviewer = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "reviewer".into(),
            owner_principal_id: "reviewer".into(),
            membership_instance: "reviewer-1".into(),
            session_ref: None,
        };
        let store = rt.initialize_collaboration().unwrap();
        let channel = store
            .create_channel(&source_actor, "create", "Shared")
            .unwrap()
            .channel_id;
        store
            .set_member(&source_actor, &channel, &reviewer, "reviewer", true)
            .unwrap();
        let thread = store
            .create_thread(&source_actor, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: channel.clone(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PrivateSecurity,
            title: "Sensitive".into(),
            body: "Details".into(),
            source_thread: None,
            review_thread: None,
            return_to_thread: false,
        };
        let receipt = Ledger::open(&rt)
            .unwrap()
            .submit(&host, &actor, &channel, &target, "key", &input)
            .unwrap();
        let hash = Ledger::open(&rt)
            .unwrap()
            .review_payload(&channel, &receipt.id)
            .unwrap()
            .payload_hash;
        let source = pharos_server::human_requests::Source {
            kind: "feedback_security_release".into(),
            id: receipt.id.clone(),
            revision: target.revision.clone(),
            hash: hex::encode(&hash),
        };
        let spec = pharos_server::human_requests::Spec {
            kind: "approval".into(),
            question: "Review this private security feedback before allowing public publication."
                .into(),
            options: vec![
                pharos_server::human_requests::OptionItem {
                    id: "publish".into(),
                    label: "Publish".into(),
                },
                pharos_server::human_requests::OptionItem {
                    id: "keep_private".into(),
                    label: "Keep private".into(),
                },
            ],
            eligible: "reviewers".into(),
            expires_at: None,
        };
        let attempt = Ledger::open(&rt)
            .unwrap()
            .reserve_security_attempt(
                &channel,
                &receipt.id,
                "reviewer",
                "reviewer-1",
                "attempt",
                &thread,
                None,
                &hash,
                &target.revision,
            )
            .unwrap();
        let request = rt
            .create_human_request(
                &source_actor,
                &channel,
                &thread,
                &format!("feedback-security-release-v3-{}", attempt.id),
                &spec,
                &source,
            )
            .unwrap();
        Ledger::open(&rt)
            .unwrap()
            .bind_security_request(&attempt.id, &request.id)
            .unwrap();
        Ledger::open(&rt)
            .unwrap()
            .record_review_view(&receipt.id, &request.id, "reviewer", "reviewer-1", &hash)
            .unwrap();
        let answer = pharos_server::human_requests::Answer {
            option_id: Some("keep_private".into()),
            text: None,
        };
        rt.human_decide_security_release(
            &reviewer,
            &channel,
            &request.id,
            request.revision,
            "deny",
            &answer,
            &source,
        )
        .unwrap();
        let publisher = GithubPublisher::test_endpoint("http://127.0.0.1:1".into());
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        assert_eq!(
            rt.human_source_decision(&source_actor, &channel, &request.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .get(&host, &actor, &channel, &receipt.id)
                .unwrap()
                .state,
            "accepted"
        );
        let next = Ledger::open(&rt)
            .unwrap()
            .reserve_security_attempt(
                &channel,
                &receipt.id,
                "reviewer",
                "reviewer-1",
                "new-attempt",
                &thread,
                Some(&request.id),
                &hash,
                &target.revision,
            )
            .unwrap();
        let retry = Ledger::open(&rt)
            .unwrap()
            .reserve_security_attempt(
                &channel,
                &receipt.id,
                "reviewer",
                "reviewer-1",
                "new-attempt",
                &thread,
                Some(&request.id),
                &hash,
                &target.revision,
            )
            .unwrap();
        assert_eq!(next.id, retry.id);
        assert!(
            Ledger::open(&rt)
                .unwrap()
                .reserve_security_attempt(
                    &channel,
                    &receipt.id,
                    "reviewer",
                    "reviewer-1",
                    "third",
                    &thread,
                    Some(&request.id),
                    &hash,
                    &target.revision
                )
                .is_err()
        );
    }
    #[tokio::test]
    async fn private_security_is_hash_bound_and_never_starts_publication() {
        let (_dir, rt, actor, target) = fixture();
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: "c".into(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PrivateSecurity,
            title: "Sensitive".into(),
            body: "Details".into(),
            source_thread: None,
            review_thread: None,
            return_to_thread: false,
        };
        let receipt = Ledger::open(&rt)
            .unwrap()
            .submit(&host, &actor, "c", &target, "same", &input)
            .unwrap();
        let mut public = input.clone();
        public.security_class = pharos_server::feedback::SecurityClass::PublicFeedback;
        assert!(matches!(
            Ledger::open(&rt)
                .unwrap()
                .submit(&host, &actor, "c", &target, "same", &public),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            Ledger::open(&rt).unwrap().submit(
                &host,
                &actor,
                "c",
                &target,
                "different-key",
                &public
            ),
            Err(Error::Conflict)
        ));
        let other = Actor {
            kind: "user".into(),
            id: "other".into(),
            owner: "other".into(),
            membership: "other-membership".into(),
        };
        assert!(
            Ledger::open(&rt)
                .unwrap()
                .submit(&host, &other, "c", &target, "other", &public)
                .is_ok()
        );
        let candidate = Ledger::open(&rt).unwrap().accepted(1).unwrap().remove(0);
        assert_eq!(
            GithubPublisher::test_endpoint("http://127.0.0.1:1".into())
                .dispatch(&rt, &host, &candidate)
                .await
                .unwrap(),
            Dispatch::Deferred
        );
        assert!(
            Ledger::open(&rt)
                .unwrap()
                .begin(&host, &actor, "c", &receipt.id, &target)
                .is_err()
        );
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .get(&host, &actor, "c", &receipt.id)
                .unwrap()
                .state,
            "accepted"
        );
    }
    #[tokio::test]
    async fn agent_submission_approval_preserves_creator_identity_and_ack() {
        let (_dir, rt, owner, mut target) = fixture();
        target.review_required = true;
        let owner_chat = source_actor(&owner).unwrap();
        let reviewer = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "reviewer".into(),
            owner_principal_id: "reviewer".into(),
            membership_instance: "reviewer-1".into(),
            session_ref: None,
        };
        let agent = Actor {
            kind: "agent".into(),
            id: "feedback-agent".into(),
            owner: owner.owner.clone(),
            membership: owner.membership.clone(),
        };
        let agent_chat = source_actor(&agent).unwrap();
        let store = rt.initialize_collaboration().unwrap();
        let channel = store
            .create_channel(&owner_chat, "create", "Shared")
            .unwrap()
            .channel_id;
        store
            .set_member(&owner_chat, &channel, &reviewer, "reviewer", true)
            .unwrap();
        store
            .set_member(&owner_chat, &channel, &agent_chat, "member", true)
            .unwrap();
        let thread = store
            .create_thread(&owner_chat, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: channel.clone(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: true,
            },
        };
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
            title: "Public title".into(),
            body: "Public body".into(),
            source_thread: None,
            review_thread: Some(thread),
            return_to_thread: false,
        };
        let receipt = Ledger::open(&rt)
            .unwrap()
            .submit(&host, &agent, &channel, &target, "agent-key", &input)
            .unwrap();
        let (url, count, tcp) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        let request = rt
            .human_requests(&reviewer, &channel, None)
            .unwrap()
            .remove(0);
        let hash = Ledger::open(&rt)
            .unwrap()
            .review_payload(&channel, &receipt.id)
            .unwrap()
            .payload_hash;
        Ledger::open(&rt)
            .unwrap()
            .record_review_view(&receipt.id, &request.id, "reviewer", "reviewer-1", &hash)
            .unwrap();
        let answer = pharos_server::human_requests::Answer {
            option_id: Some("approve".into()),
            text: None,
        };
        rt.decide_human_request(
            &reviewer,
            &channel,
            &request.id,
            request.revision,
            "approve",
            &answer,
        )
        .unwrap();
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Published
        );
        tcp.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let source = pharos_server::human_requests::Source {
            kind: "feedback".into(),
            id: receipt.id,
            revision: target.revision,
            hash: hex::encode(hash),
        };
        assert_eq!(
            rt.human_source_decision(&agent_chat, &channel, &request.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        assert!(
            rt.human_source_decision(&owner_chat, &channel, &request.id, &source)
                .is_err()
        );
    }
    #[tokio::test]
    async fn actual_human_approval_and_rejection_gate_publication() {
        let (_dir, rt, actor, mut target) = fixture();
        target.review_required = true;
        let alice = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: actor.id.clone(),
            owner_principal_id: actor.owner.clone(),
            membership_instance: actor.membership.clone(),
            session_ref: None,
        };
        let bob = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "reviewer".into(),
            owner_principal_id: "reviewer".into(),
            membership_instance: "reviewer-1".into(),
            session_ref: None,
        };
        let store = rt.initialize_collaboration().unwrap();
        let channel = store
            .create_channel(&alice, "create", "Shared")
            .unwrap()
            .channel_id;
        store
            .set_member(&alice, &channel, &bob, "reviewer", true)
            .unwrap();
        let thread = store
            .create_thread(&alice, "thread", &channel, "Issue")
            .unwrap()
            .thread_id;
        let mut host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: channel.clone(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: true,
            },
        };
        let input = Submission {
            security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
            title: "Title".into(),
            body: "Body".into(),
            source_thread: None,
            review_thread: Some(thread),
            return_to_thread: false,
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let first = ledger
            .submit(&host, &actor, &channel, &target, "first", &input)
            .unwrap();
        drop(ledger);
        let (url, count, tcp) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        let req = rt.human_requests(&bob, &channel, None).unwrap().remove(0);
        let hash = Ledger::open(&rt)
            .unwrap()
            .review_payload(&channel, &first.id)
            .unwrap()
            .payload_hash;
        Ledger::open(&rt)
            .unwrap()
            .record_review_view(&first.id, &req.id, "reviewer", "reviewer-1", &hash)
            .unwrap();
        let answer = pharos_server::human_requests::Answer {
            option_id: Some("approve".into()),
            text: None,
        };
        rt.decide_human_request(&bob, &channel, &req.id, req.revision, "approve", &answer)
            .unwrap();
        host.responder = false;
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        host.responder = true;
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Published
        );
        tcp.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let source = pharos_server::human_requests::Source {
            kind: "feedback".into(),
            id: first.id.clone(),
            revision: "1".into(),
            hash: hex::encode(hash),
        };
        assert_eq!(
            rt.human_source_decision(&alice, &channel, &req.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        // Simulate loss after the HumanRequest ACK committed but before the
        // feedback journal recorded it. Recovery must not issue another POST.
        rt.open_database()
            .unwrap()
            .execute(
                "UPDATE fb_submission SET approval_state='pending' WHERE receipt=?1",
                [&first.id],
            )
            .unwrap();
        assert_eq!(publisher.reconcile_approval_acks(&rt, &host, 1).unwrap(), 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let mut ledger = Ledger::open(&rt).unwrap();
        let second = ledger
            .submit(&host, &actor, &channel, &target, "second", &input)
            .unwrap();
        drop(ledger);
        let publisher = GithubPublisher::test_endpoint("http://127.0.0.1:1".into());
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        let req = rt
            .human_requests(&bob, &channel, None)
            .unwrap()
            .into_iter()
            .find(|r| r.source_id == second.id)
            .unwrap();
        let hash = Ledger::open(&rt)
            .unwrap()
            .review_payload(&channel, &second.id)
            .unwrap()
            .payload_hash;
        Ledger::open(&rt)
            .unwrap()
            .record_review_view(&second.id, &req.id, "reviewer", "reviewer-1", &hash)
            .unwrap();
        let reject = pharos_server::human_requests::Answer {
            option_id: Some("reject".into()),
            text: None,
        };
        rt.decide_human_request(&bob, &channel, &req.id, req.revision, "reject", &reject)
            .unwrap();
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Rejected
        );
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .get(&host, &actor, &channel, &second.id)
                .unwrap()
                .state,
            "rejected"
        );
    }
    #[derive(Clone, Default)]
    struct TestMembership(
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(String, String), String>>>,
    );
    impl pharos_server::tenant_access::MembershipAuthority for TestMembership {
        type Error = ();
        async fn membership_id(&self, p: &str, t: &str) -> std::result::Result<Option<String>, ()> {
            Ok(self.0.lock().unwrap().get(&(p.into(), t.into())).cloned())
        }
        async fn is_member(&self, p: &str, t: &str) -> std::result::Result<bool, ()> {
            Ok(self.0.lock().unwrap().contains_key(&(p.into(), t.into())))
        }
        async fn organizations_for(&self, p: &str) -> std::result::Result<Vec<String>, ()> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter(|(u, _)| u == p)
                .map(|(_, t)| t.clone())
                .collect())
        }
    }
    struct TestSessions;
    impl pharos_server_http::server_identity::tenant_bridge::SessionAuthenticator for TestSessions {
        fn authenticate<'a, 'b, 'c>(
            &'a self,
            h: &'b axum::http::HeaderMap,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = std::result::Result<
                            pharos_api::identity::ServerPrincipal,
                            pharos_server_http::server_identity::ReadError,
                        >,
                    > + Send
                    + 'c,
            >,
        >
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            Box::pin(async move {
                let value = h
                    .get(axum::http::header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.strip_prefix("fixture="))
                    .ok_or(pharos_server_http::server_identity::ReadError::Unauthenticated)?;
                if !["alice", "bob"].contains(&value) {
                    return Err(pharos_server_http::server_identity::ReadError::Unauthenticated);
                }
                Ok(pharos_api::identity::ServerPrincipal { id: value.into(), display_name: None })
            })
        }
    }
    struct HttpConfig(Target);
    impl pharos_server_http::feedback::FeedbackConfig for HttpConfig {
        fn target(&self, _: &str, _: &str) -> Option<Target> {
            Some(self.0.clone())
        }
    }
    #[tokio::test]
    async fn real_http_submission_review_approval_github_and_ack() {
        use pharos_server::tenant_access::TenantAccess;
        use pharos_server_http::server_identity::tenant_bridge::IdentityTenantBridge;
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let members = TestMembership::default();
        for p in ["alice", "bob"] {
            members
                .0
                .lock()
                .unwrap()
                .insert((p.into(), "org".into()), format!("{p}-1"));
        }
        let access =
            TenantAccess::initialize(catalog, dir.path().join("mapping.sqlite"), members).unwrap();
        let tenant = access.provision("org").unwrap();
        let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
        let alice = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "alice".into(),
            owner_principal_id: "alice".into(),
            membership_instance: "alice-1".into(),
            session_ref: None,
        };
        let bob = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "bob".into(),
            owner_principal_id: "bob".into(),
            membership_instance: "bob-1".into(),
            session_ref: None,
        };
        let chat = rt.collaboration().unwrap();
        let channel = chat
            .create_channel(&alice, "channel", "Shared")
            .unwrap()
            .channel_id;
        chat.set_member(&alice, &channel, &bob, "reviewer", true)
            .unwrap();
        let thread = chat
            .create_thread(&alice, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        Ledger::open(&rt).unwrap();
        let target = Target {
            owner: "pai".into(),
            repo: "pharos".into(),
            repository_id: 1,
            revision: "v1".into(),
            review_required: true,
        };
        let bridge = std::sync::Arc::new(IdentityTenantBridge {
            sessions: TestSessions,
            tenants: access,
        });
        let origins = std::collections::HashSet::from(["https://fixture.test".to_string()]);
        let router = pharos_server_http::feedback::feedback_router(
            bridge.clone(),
            HttpConfig(target.clone()),
            origins.clone(),
        )
        .merge(pharos_server_http::human_requests::human_requests_router(
            bridge, origins,
        ))
        .merge(pharos_server_http::integrations::router(Arc::new(
            FixtureWebhook {
                catalog: dir.path().join("catalog"),
                tenant: tenant.as_str().into(),
                channel: channel.clone(),
                binding: Binding {
                    tenant: tenant.as_str().into(),
                    channel: channel.clone(),
                    target: target.clone(),
                    credential_ref: "fixture".into(),
                    review_required: true,
                },
            },
        )));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::new();
        let base = format!(
            "http://{addr}/api/v1/tenants/{}/channels/{channel}",
            tenant.as_str()
        );
        let response=client.post(format!("{base}/feedback")).header("Origin","https://fixture.test").header("Cookie","fixture=alice").header("Idempotency-Key","submit").json(&serde_json::json!({"title":"Issue","body":"Public details","securityClass":"public_feedback","configRevision":"v1","reviewThreadId":thread,"returnToThread":false})).send().await.unwrap();
        assert_eq!(response.status(), 202);
        let receipt = response.json::<serde_json::Value>().await.unwrap()["receipt"]
            .as_str()
            .unwrap()
            .to_string();
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: tenant.as_str().into(),
                channel: channel.clone(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: true,
            },
        };
        let (url, count, tcp) = server(true);
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Deferred
        );
        let hr = rt.human_requests(&bob, &channel, None).unwrap().remove(0);
        let review = format!("{base}/feedback/{receipt}/reviews/{}", hr.id);
        let response = client
            .get(&review)
            .header("Cookie", "fixture=bob")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let payload = response.json::<serde_json::Value>().await.unwrap();
        assert_eq!(payload["body"], "Public details");
        assert_eq!(payload["reviewThreadId"], thread);
        assert_eq!(payload["sourceThreadId"], serde_json::Value::Null);
        let response=client.post(format!("{review}/view")).header("Origin","https://fixture.test").header("Cookie","fixture=bob").json(&serde_json::json!({"payloadHash":payload["payloadHash"],"sourceRevision":payload["sourceRevision"]})).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let response=client.post(format!("{base}/human-requests/{}/decisions",hr.id)).header("Origin","https://fixture.test").header("Cookie","fixture=bob").header("Idempotency-Key","decision").json(&serde_json::json!({"revision":hr.revision,"answer":{"optionId":"approve","text":null}})).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            publisher.dispatch_ready(&rt, &host, 1).await.unwrap()[0].1,
            Dispatch::Published
        );
        tcp.join().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        use pharos_server::product_feedback::{self, Config, FixedEvidenceFiles};
        let catalog = TenantCatalog::open(dir.path().join("catalog")).unwrap();
        let mrt = catalog
            .bootstrap(&TenantId::parse("maintenance").unwrap())
            .unwrap();
        let mstore = mrt.initialize_collaboration().unwrap();
        let maintainer = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: "maintainer".into(),
            owner_principal_id: "maintainer".into(),
            membership_instance: "m".into(),
            session_ref: None,
        };
        let mch = mstore
            .create_channel(&maintainer, "m", "Maintenance")
            .unwrap()
            .channel_id;
        let sec = mstore
            .create_channel(&maintainer, "s", "Security")
            .unwrap()
            .channel_id;
        let cfg = Config {
            maintenance_tenant: "maintenance".into(),
            maintenance_channel: mch.clone(),
            security_channel: sec,
            target: target.clone(),
            max_per_day: 10,
            max_bytes_per_day: 4096,
            evidence_files: FixedEvidenceFiles {
                release_receipt: dir.path().join("rel"),
                verification_receipt: dir.path().join("ver"),
            },
        };
        let fa = Actor {
            kind: "user".into(),
            id: "alice".into(),
            owner: "alice".into(),
            membership: "alice-1".into(),
        };
        let led = Ledger::open(&rt).unwrap();
        assert!(
            product_feedback::intake(
                &rt,
                &led,
                &host,
                &fa,
                &channel,
                &receipt,
                &cfg,
                &mstore,
                &maintainer,
                Some(&hr.id)
            )
            .is_err()
        );
        use hmac::{Hmac, Mac};
        let raw = br#"{"action":"opened","repository":{"id":1},"issue":{"number":4}}"#;
        let webhook = format!("http://{addr}/webhooks/github/sub");
        let bad = client
            .post(&webhook)
            .header(
                "x-hub-signature-256",
                "sha256=0000000000000000000000000000000000000000000000000000000000000000",
            )
            .header("x-github-delivery", "bad")
            .header("x-github-event", "issues")
            .body(raw.as_slice())
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 403);
        let foreign = br#"{"action":"opened","repository":{"id":2},"issue":{"number":4}}"#;
        let mut foreign_mac =
            Hmac::<Sha256>::new_from_slice(b"0123456789abcdef0123456789abcdef").unwrap();
        foreign_mac.update(foreign);
        let foreign_signature = format!(
            "sha256={}",
            hex::encode(foreign_mac.finalize().into_bytes())
        );
        let foreign_response = client
            .post(&webhook)
            .header("x-hub-signature-256", foreign_signature)
            .header("x-github-delivery", "foreign")
            .header("x-github-event", "issues")
            .body(foreign.as_slice())
            .send()
            .await
            .unwrap();
        assert_eq!(foreign_response.status(), 403);
        assert!(
            product_feedback::intake(
                &rt,
                &led,
                &host,
                &fa,
                &channel,
                &receipt,
                &cfg,
                &mstore,
                &maintainer,
                Some(&hr.id)
            )
            .is_err()
        );
        let mut mac = Hmac::<Sha256>::new_from_slice(b"0123456789abcdef0123456789abcdef").unwrap();
        mac.update(raw);
        let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        let event = client
            .post(&webhook)
            .header("x-hub-signature-256", &signature)
            .header("x-github-delivery", "signed-event")
            .header("x-github-event", "issues")
            .body(raw.as_slice())
            .send()
            .await
            .unwrap();
        assert_eq!(event.status(), 200);
        product_feedback::intake(
            &rt,
            &led,
            &host,
            &fa,
            &channel,
            &receipt,
            &cfg,
            &mstore,
            &maintainer,
            Some(&hr.id),
        )
        .unwrap();
        assert_eq!(mstore.tasks(&maintainer, &mch).unwrap().len(), 1);
        let replay = client
            .post(&webhook)
            .header("x-hub-signature-256", &signature)
            .header("x-github-delivery", "signed-event")
            .header("x-github-event", "issues")
            .body(raw.as_slice())
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), 200);
        product_feedback::intake(
            &rt,
            &led,
            &host,
            &fa,
            &channel,
            &receipt,
            &cfg,
            &mstore,
            &maintainer,
            Some(&hr.id),
        )
        .unwrap();
        assert_eq!(mstore.tasks(&maintainer, &mch).unwrap().len(), 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let source = pharos_server::human_requests::Source {
            kind: "feedback".into(),
            id: receipt,
            revision: "v1".into(),
            hash: payload["payloadHash"].as_str().unwrap().into(),
        };
        assert_eq!(
            rt.human_source_decision(&alice, &channel, &hr.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        task.abort();
    }
    #[test]
    fn signed_webhook_reaches_both_ledgers_and_replay_does_not_publish_again() {
        use hmac::{Hmac, Mac};
        use pharos_server::integrations::{
            self, Delivery, DurableInbox, Outcome, Rejection, Source, Subscription,
        };
        struct Inner(usize);
        impl DurableInbox for Inner {
            fn record(
                &mut self,
                _: &Subscription,
                _: &str,
                _: &[u8; 32],
                _: &str,
                _: &[u8],
            ) -> std::result::Result<Outcome, Rejection> {
                self.0 += 1;
                Ok(if self.0 == 1 {
                    Outcome::Accepted
                } else {
                    Outcome::Duplicate
                })
            }
        }
        let (_dir, rt, actor, target) = fixture();
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: "c".into(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let receipt = ledger
            .submit(
                &host,
                &actor,
                "c",
                &target,
                "key",
                &Submission {
                    security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
                    title: "Title".into(),
                    body: "Body".into(),
                    source_thread: Some("thread".into()),
                    review_thread: None,
                    return_to_thread: true,
                },
            )
            .unwrap();
        ledger
            .begin(&host, &actor, "c", &receipt.id, &target)
            .unwrap();
        ledger
            .published(
                &receipt.id,
                &target,
                4,
                "https://github.com/pai/pharos/issues/4",
                "node",
                false,
            )
            .unwrap();
        drop(ledger);
        let publisher = GithubPublisher::new().unwrap();
        let mut inbox = FeedbackInbox {
            inner: Inner(0),
            runtime: &rt,
            binding: &host.binding,
            publisher: &publisher,
        };
        let sub = Subscription {
            id: "sub".into(),
            tenant: "tenant-a".into(),
            channel: "c".into(),
            principal: "u".into(),
            source: Source::Github {
                repository_id: 1,
                installation_id: None,
            },
            secret: b"0123456789abcdef0123456789abcdef".to_vec(),
        };
        let raw = br#"{"action":"opened","repository":{"id":1},"issue":{"number":4}}"#;
        let mut mac = Hmac::<Sha256>::new_from_slice(&sub.secret).unwrap();
        mac.update(raw);
        let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        let d = Delivery {
            delivery_id: "delivery",
            signature: &signature,
            event: Some("issues"),
            body: raw,
        };
        assert_eq!(
            integrations::accept(&mut inbox, &sub, &d, 0).unwrap(),
            Outcome::Accepted
        );
        assert_eq!(
            integrations::accept(&mut inbox, &sub, &d, 0).unwrap(),
            Outcome::Duplicate
        );
        let ledger = Ledger::open(&rt).unwrap();
        let verified = ledger.verified_issue_events("c", &receipt.id, 10).unwrap();
        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].delivery, "delivery");
        assert_eq!(verified[0].repository_id, 1);
        assert_eq!(verified[0].issue_number, 4);
        assert_eq!(verified[0].config_revision, target.revision);
        assert!(
            ledger
                .verified_issue_events("other-channel", &receipt.id, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger
                .pending_returns(&host, &actor, "c", &receipt.id)
                .unwrap(),
            vec!["delivery"]
        );
        assert_eq!(
            ledger.get(&host, &actor, "c", &receipt.id).unwrap().state,
            "published"
        );
        let bad = Delivery {
            delivery_id: "other",
            signature: "sha256=0000000000000000000000000000000000000000000000000000000000000000",
            event: Some("issues"),
            body: raw,
        };
        assert_eq!(
            integrations::accept(&mut inbox, &sub, &bad, 0),
            Err(Rejection::Forbidden)
        );
        assert_eq!(inbox.inner.0, 2);
        let reopened = br#"{"action":"reopened","repository":{"id":1},"issue":{"number":4}}"#;
        let mut mac = Hmac::<Sha256>::new_from_slice(&sub.secret).unwrap();
        mac.update(reopened);
        let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        let delivery = Delivery {
            delivery_id: "reopened",
            signature: &signature,
            event: Some("issues"),
            body: reopened,
        };
        assert!(integrations::accept(&mut inbox, &sub, &delivery, 0).is_ok());
        let ledger = Ledger::open(&rt).unwrap();
        let event = ledger
            .verified_issue_event("c", &receipt.id, "reopened")
            .unwrap()
            .unwrap();
        assert_eq!(event.action, "reopened");
        assert_eq!(
            ledger
                .verified_issue_event_by_hash("c", &receipt.id, &event.event_hash)
                .unwrap()
                .unwrap(),
            event
        );
        assert!(
            ledger
                .verified_issue_event("c", &receipt.id, "other")
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn mismatched_repository_id_blocks_post() {
        let (_dir, rt, actor, target) = fixture();
        let host = Host {
            allow: true,
            responder: true,
            agent: None,
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: "c".into(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let r = ledger
            .submit(
                &host,
                &actor,
                "c",
                &target,
                "key",
                &Submission {
                    security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
                    title: "Title".into(),
                    body: "Body".into(),
                    source_thread: None,
                    review_thread: None,
                    return_to_thread: false,
                },
            )
            .unwrap();
        let candidate = ledger.accepted(1).unwrap().remove(0);
        drop(ledger);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut b = [0u8; 2048];
            let n = s.read(&mut b).unwrap();
            assert!(String::from_utf8_lossy(&b[..n]).starts_with("GET /repos/pai/pharos "));
            let body = r#"{"id":2}"#;
            write!(s,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let publisher = GithubPublisher::test_endpoint(url);
        assert_eq!(
            publisher.dispatch(&rt, &host, &candidate).await.unwrap(),
            Dispatch::Deferred
        );
        thread.join().unwrap();
        assert_eq!(
            Ledger::open(&rt)
                .unwrap()
                .get(&host, &actor, "c", &r.id)
                .unwrap()
                .state,
            "accepted"
        );
    }
    #[test]
    fn consented_returns_use_agent_identity_and_are_idempotent() {
        let (_dir, rt, actor, target) = fixture();
        let alice = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::User,
            actor_id: actor.id.clone(),
            owner_principal_id: actor.owner.clone(),
            membership_instance: actor.membership.clone(),
            session_ref: None,
        };
        let agent = ChatActor {
            kind: pharos_server::collaboration::ChatActorKind::Agent,
            actor_id: "configured-agent".into(),
            owner_principal_id: actor.owner.clone(),
            membership_instance: actor.membership.clone(),
            session_ref: None,
        };
        let chat = rt.initialize_collaboration().unwrap();
        let channel = chat
            .create_channel(&alice, "channel", "Shared")
            .unwrap()
            .channel_id;
        chat.set_member(&alice, &channel, &agent, "member", true)
            .unwrap();
        let thread = chat
            .create_thread(&alice, "thread", &channel, "Source")
            .unwrap()
            .thread_id;
        let mut host = Host {
            allow: true,
            responder: true,
            agent: Some(agent.clone()),
            denied: None,
            binding: Binding {
                tenant: "tenant-a".into(),
                channel: channel.clone(),
                target: target.clone(),
                credential_ref: "fixture".into(),
                review_required: false,
            },
        };
        let mut ledger = Ledger::open(&rt).unwrap();
        let receipt = ledger
            .submit(
                &host,
                &actor,
                &channel,
                &target,
                "first",
                &Submission {
                    security_class: pharos_server::feedback::SecurityClass::PublicFeedback,
                    title: "Issue".into(),
                    body: "Details".into(),
                    source_thread: Some(thread.clone()),
                    review_thread: None,
                    return_to_thread: true,
                },
            )
            .unwrap();
        ledger
            .begin(&host, &actor, &channel, &receipt.id, &target)
            .unwrap();
        ledger
            .published(
                &receipt.id,
                &target,
                4,
                "https://github.com/pai/pharos/issues/4",
                "node",
                false,
            )
            .unwrap();
        ledger
            .inbound(&receipt.id, &target, 4, "delivery", &[1; 32], "issue")
            .unwrap();
        drop(ledger);
        let publisher = GithubPublisher::new().unwrap();
        assert_eq!(publisher.deliver_ready_returns(&rt, &host, 1).unwrap(), 1);
        assert_eq!(publisher.deliver_ready_returns(&rt, &host, 1).unwrap(), 0);
        let messages = chat.messages(&alice, &channel, &thread).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].author.kind,
            pharos_server::collaboration::ChatActorKind::Agent
        );
        assert_eq!(messages[0].author.actor_id, agent.actor_id);
        let mut ledger = Ledger::open(&rt).unwrap();
        ledger
            .inbound(&receipt.id, &target, 4, "delivery-2", &[2; 32], "issue")
            .unwrap();
        drop(ledger);
        host.agent = None;
        assert_eq!(publisher.deliver_ready_returns(&rt, &host, 1).unwrap(), 0);
        assert_eq!(chat.messages(&alice, &channel, &thread).unwrap().len(), 1);
    }
}

#[cfg(all(test, feature = "worker"))]
#[path = "product_feedback_host_flow_test.rs"]
mod product_feedback_host_flow_test;

#[cfg(all(test, feature = "worker"))]
#[path = "product_feedback_fullchain_test.rs"]
mod product_feedback_fullchain_test;

#[cfg(all(test, feature = "worker"))]
#[path = "feedback_real_model_smoke_test.rs"]
mod feedback_real_model_smoke_test;
