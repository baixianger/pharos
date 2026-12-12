//! Sealed same-pool agent capability. Host readiness remains closed until the
//! catalog, fixed tool mapping, and all other Host capabilities are verified.
use super::store::fixed_tools::ToolAdvance;
use super::store::superagent_adapter::{Epoch, NextDispatch, NodeSettlement, SubscriptionVersion};
use super::store::superagent_model::{ModelSupervisor, ModelTurnError};
use super::store::{Actor, Error, PgAgentAuthority, PgAgentProof};
use crate::{
    TenantId,
    identity::PgIdentityStore,
    superagent::configured_model::{HostModelProfiles, InstalledModel},
};

#[derive(Debug, PartialEq, Eq)]
pub enum PgSuperAgentError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
    UnknownCommit,
    MissingCapability,
    ModelUnknown,
    ModelFailed,
}
impl From<Error> for PgSuperAgentError {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid => Self::Invalid,
            Error::Denied => Self::Denied,
            Error::Conflict => Self::Conflict,
            Error::Unavailable => Self::Unavailable,
            Error::UnknownCommit => Self::UnknownCommit,
            Error::MissingCapability => Self::MissingCapability,
        }
    }
}
/// Cannot be constructed from an application-supplied scope or transaction.
pub struct PgSuperAgentService {
    authority: PgAgentAuthority,
    proof: PgAgentProof,
    channel: String,
    model: String,
    revision: i64,
}
#[derive(Debug, PartialEq, Eq)]
pub enum PgToolDispatch {
    Progress,
    Waiting {
        budget_live: bool,
        request_live: bool,
    },
    Settled,
    None,
    Dispatched,
    Recovered,
}
#[derive(Debug, PartialEq, Eq)]
pub enum PgToolSettlement {
    None,
    Pending,
    Unknown,
    Terminal,
}
/// Bound to a particular channel epoch; fields cannot be supplied by callers.
pub struct PgRunLease {
    epoch: Epoch,
}
impl PgSuperAgentService {
    /// Authenticate a real bearer against the checked identity pool. The token
    /// is not retained. The measured-catalog release gate remains closed.
    pub async fn open(
        identity: &PgIdentityStore,
        tenant: &TenantId,
        token: &str,
        channel: &str,
    ) -> Result<Self, PgSuperAgentError> {
        if !super::measured_pg::superagent() {return Err(PgSuperAgentError::MissingCapability)}
        let id = crate::control::initializer::checked_identity(identity)
            .await
            .map_err(|_| PgSuperAgentError::Unavailable)?;
        let db = identity.database();
        super::superagent_catalog::validate(&db, &id.1, &id.2).await?;
        super::superagent_catalog::validate_manifest(&db, &id.1, &id.2, &id.0, &id.3).await?;
        let (authority, proof) =
            PgAgentAuthority::open_agent(identity, tenant, token, channel).await?;
        let (channel, model, revision) = proof.binding();
        let (channel, model) = (channel.to_owned(), model.to_owned());
        Ok(Self {
            authority,
            proof,
            channel,
            model,
            revision,
        })
    }
    /// Reject a trusted Host binding if its configured identity differs from
    /// the bearer-derived binding. This does not expose or mint authority.
    pub fn matches_host(
        &self,
        tenant: &str,
        channel: &str,
        principal: &str,
        member: &str,
        agent: &str,
        model: &str,
    ) -> bool {
        self.proof
            .matches_host(tenant, channel, principal, member, agent, model)
    }
    pub async fn ready(&self, limit: u32) -> Result<Vec<String>, PgSuperAgentError> {
        Ok(self
            .authority
            .begin(&self.proof)
            .await?
            .ready_runs(
                &self.proof,
                &self.channel,
                &self.model,
                self.revision,
                limit,
            )
            .await?)
    }
    pub async fn acquire(&self, run: &str) -> Result<PgRunLease, PgSuperAgentError> {
        let epoch = self
            .authority
            .begin(&self.proof)
            .await?
            .acquire_run(&self.proof, &self.channel, &self.model, self.revision, run)
            .await?;
        Ok(PgRunLease { epoch })
    }
    /// Reopen the same durable run and epoch after an interrupted request. This
    /// does not assert that a provider call has stopped or release its fence.
    pub async fn active(&self) -> Result<Option<PgRunLease>, PgSuperAgentError> {
        let epoch = self
            .authority
            .begin(&self.proof)
            .await?
            .active_run(&self.proof, &self.channel, &self.model, self.revision)
            .await?;
        Ok(epoch.map(|epoch| PgRunLease { epoch }))
    }
    /// The model is a trusted Host dependency; scope and history are constructed
    /// inside the checked capability. A timeout does not release the run fence.
    pub async fn run_turn(
        &self,
        lease: &PgRunLease,
        supervisor: &ModelSupervisor,
        profile: &InstalledModel,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
        credential: Option<&str>,
    ) -> Result<crate::superagent::ModelUsage, PgSuperAgentError> {
        let model = profile
            .create_with_credential(cancelled, credential)
            .map_err(|_| PgSuperAgentError::Invalid)?;
        let model_digest = model.digest().to_owned();
        self.authority
            .run_model_turn(
                &self.proof,
                &self.channel,
                &self.model,
                self.revision,
                &lease.epoch,
                supervisor,
                &model_digest,
                model,
            )
            .await
            .map_err(|error| match error {
                ModelTurnError::Store(error) => error.into(),
                ModelTurnError::ModelUnknown => PgSuperAgentError::ModelUnknown,
                ModelTurnError::ProviderFailed => PgSuperAgentError::ModelFailed,
            })
    }
    pub async fn advance_tool(
        &self,
        lease: &PgRunLease,
    ) -> Result<PgToolDispatch, PgSuperAgentError> {
        let value = self
            .authority
            .begin(&self.proof)
            .await?
            .advance_persisted_tool(&self.proof, &lease.epoch)
            .await?;
        Ok(match value {
            ToolAdvance::None => PgToolDispatch::None,
            ToolAdvance::Settled => PgToolDispatch::Settled,
            ToolAdvance::Progress => PgToolDispatch::Progress,
            ToolAdvance::Dispatched => PgToolDispatch::Dispatched,
            ToolAdvance::Waiting {
                budget_live,
                request_live,
            } => PgToolDispatch::Waiting {
                budget_live,
                request_live,
            },
        })
    }
    /// Admit a verified webhook delivery as a durable `webhook` run against the
    /// latest active subscription of this exact binding. The Host never names
    /// the subscription; discovery and admission share one locked transaction.
    /// The digest is the SHA-256 of the exact delivered body bytes.
    pub async fn wake_event(
        &self,
        delivery: &str,
        digest: &str,
        event: &str,
        message: &str,
        source_kind: &str,
    ) -> Result<(String, bool), PgSuperAgentError> {
        let plain = |value: &str| {
            !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
        };
        if !matches!(source_kind, "webhook" | "cron")
            || !plain(delivery)
            || !plain(event)
            || message.is_empty()
            || message.len() > 16384
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(PgSuperAgentError::Invalid);
        }
        let admission = self
            .authority
            .begin(&self.proof)
            .await?
            .wake_delivery(
                &self.proof,
                &self.channel,
                &self.model,
                self.revision,
                delivery,
                digest,
                event,
                message,
                source_kind,
            )
            .await?;
        Ok((admission.run, admission.duplicate))
    }
    /// Terminate a running lease whose deadline passed when no tool has an
    /// unresolved external effect. Returns true when the fence was released.
    pub async fn expire_overdue_active(&self) -> Result<bool, PgSuperAgentError> {
        Ok(self
            .authority
            .begin(&self.proof)
            .await?
            .expire_overdue_active(&self.proof, &self.channel, &self.model, self.revision)
            .await?)
    }
    /// Terminate the active run as `failed` when a model turn failed without an
    /// unresolved external effect. Returns true when the fence was released.
    pub async fn fail_active(&self, lease: &PgRunLease) -> Result<bool, PgSuperAgentError> {
        Ok(self
            .authority
            .begin(&self.proof)
            .await?
            .fail_active(&self.proof, &self.channel, &self.model, self.revision, &lease.epoch)
            .await?)
    }
    /// Expire ready runs whose deadline passed. This uses the agent proof and
    /// does not need a model credential, so a stalled worker still sheds stale
    /// work instead of leaving it claimable forever.
    pub async fn expire_ready(&self) -> Result<u64, PgSuperAgentError> {
        Ok(self
            .authority
            .begin(&self.proof)
            .await?
            .expire_runs(&self.proof, &self.channel, &self.model, self.revision)
            .await?)
    }
    /// Operate only on a persisted model call. Unknown commits must return to
    /// this fixed operation; a committed call is recovered without redispatch.
    pub async fn dispatch_next(
        &self,
        lease: &PgRunLease,
    ) -> Result<PgToolDispatch, PgSuperAgentError> {
        let value = self
            .authority
            .begin(&self.proof)
            .await?
            .dispatch_next(
                &self.proof,
                &self.channel,
                &self.model,
                self.revision,
                &lease.epoch,
            )
            .await?;
        Ok(match value {
            NextDispatch::None => PgToolDispatch::None,
            NextDispatch::Dispatched => PgToolDispatch::Dispatched,
            NextDispatch::Recovered => PgToolDispatch::Recovered,
        })
    }
    pub async fn settle_next(
        &self,
        lease: &PgRunLease,
    ) -> Result<PgToolSettlement, PgSuperAgentError> {
        let value = self
            .authority
            .begin(&self.proof)
            .await?
            .settle_next(
                &self.proof,
                &self.channel,
                &self.model,
                self.revision,
                &lease.epoch,
            )
            .await?;
        Ok(match value {
            None => PgToolSettlement::None,
            Some(NodeSettlement::Pending) => PgToolSettlement::Pending,
            Some(NodeSettlement::Unknown) => PgToolSettlement::Unknown,
            Some(NodeSettlement::Terminal { .. }) => PgToolSettlement::Terminal,
        })
    }
}

/// Owner configuration issuer. The authenticated session is revalidated in
/// every issuance/revocation transaction; membership is never authority alone.
pub struct PgSuperAgentOwner {
    authority: PgAgentAuthority,
    actor: Actor,
    tenant: String,
    profiles: std::sync::Arc<HostModelProfiles>,
}
pub struct PgSubscriptionConfig<'a> {
    pub id: &'a str,
    pub version: i64,
    pub channel: &'a str,
    pub agent_principal: &'a str,
    pub agent_membership: &'a str,
    pub agent: &'a str,
    pub model_ref: &'a str,
    pub binding_revision: i64,
    pub max_steps: i32,
    pub max_tools: i32,
    pub budget_ms: i64,
}
impl PgSuperAgentOwner {
    pub async fn open(
        identity: &PgIdentityStore,
        tenant: &TenantId,
        session: &crate::identity::PgAuthenticatedSession,
        membership: &str,
        profiles: std::sync::Arc<HostModelProfiles>,
    ) -> Result<Self, PgSuperAgentError> {
        if membership.is_empty()
            || membership.len() > 256
            || membership.chars().any(char::is_control)
        {
            return Err(PgSuperAgentError::Invalid);
        }
        if !super::measured_pg::superagent() {return Err(PgSuperAgentError::MissingCapability)}
        let id = crate::control::initializer::checked_identity(identity).await.map_err(|_|PgSuperAgentError::Unavailable)?;
        let db=identity.database();
        super::superagent_catalog::validate(&db,&id.1,&id.2).await?;
        super::superagent_catalog::validate_manifest(&db,&id.1,&id.2,&id.0,&id.3).await?;
        let authority = PgAgentAuthority::open_owner(identity, tenant, session).await?;
        Ok(Self {
            authority,
            tenant: tenant.as_str().to_owned(),
            profiles,
            actor: Actor {
                principal: session.principal().into(),
                membership: membership.into(),
            },
        })
    }
    /// The digest is taken directly from the sealed real factory object; the
    /// authenticated owner transaction checks its agent/channel binding.
    pub async fn issue(
        &self,
        c: PgSubscriptionConfig<'_>,
        profile_id: &str,
    ) -> Result<(), PgSuperAgentError> {
        let factory = self
            .profiles
            .get(profile_id)
            .ok_or(PgSuperAgentError::Denied)?;
        if !factory.matches_issuer(&self.tenant, c.model_ref, c.budget_ms) {
            return Err(PgSuperAgentError::Denied);
        }
        let (human_allow_members, human_max_wait_seconds) = factory.human_policy();
        self.authority
            .issue_subscription(
                &self.actor,
                SubscriptionVersion {
                    id: c.id,
                    version: c.version,
                    channel: c.channel,
                    principal: c.agent_principal,
                    member: c.agent_membership,
                    agent: c.agent,
                    model: c.model_ref,
                    revision: c.binding_revision,
                    human_allow_members,
                    human_max_wait_seconds,
                    model_config_digest: &factory
                        .digest()
                        .map_err(|_| PgSuperAgentError::Invalid)?,
                    steps: c.max_steps,
                    tools: c.max_tools,
                    budget_ms: c.budget_ms,
                },
            )
            .await?;
        Ok(())
    }
    pub async fn revoke(
        &self,
        id: &str,
        version: i64,
        channel: &str,
    ) -> Result<(), PgSuperAgentError> {
        self.authority
            .revoke_subscription(&self.actor, id, version, channel)
            .await?;
        Ok(())
    }
}
