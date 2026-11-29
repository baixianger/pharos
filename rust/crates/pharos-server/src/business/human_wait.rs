//! Checked waiting state. This is a private transaction seam, not a HumanRequest
//! ledger and not permission to renew the original run deadline.
use super::superagent_adapter::Epoch;
use super::*;

pub(super) struct LockedHumanWait<'a, 'db> {
    tx: &'a mut PgAgentTx<'db>,
    pub(super) scope: PgAgentScope,
    run: String,
    epoch: i64,
    call: crate::superagent::Call,
    intent: serde_json::Value,
    pub(super) call_id: String,
    pub(super) operation: String,
    pub(super) request_id: String,
    pub(super) source_hash: String,
    pub(super) budget_live: bool,
    pub(super) request_live: bool,
}
impl<'db> PgAgentTx<'db> {
    /// The returned value only exists while this AgentTx owns its row locks.
    /// Caller must not export it or use it after transaction completion.
    pub(super) async fn authorize_waiting_human<'a>(
        &'a mut self,
        proof: &PgAgentProof,
        lease: &Epoch,
        call_id: &str,
    ) -> Result<LockedHumanWait<'a, 'db>> {
        if !valid(call_id) || lease.epoch <= 0 {
            return Err(Error::Invalid);
        }
        let scope = self
            .authorize(proof, &proof.channel, &proof.model, proof.revision)
            .await?;
        super::human_ledger::human_guard_from_agent(&self.tx,&self.authority.tenant).await?;
        let run=self.tx.query_one_raw(stmt("SELECT r.subscription_id FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status='waiting_human' AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR UPDATE OF c,r",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let _: String = run
            .try_get("", "subscription_id")
            .map_err(|_| Error::Unavailable)?;
        let subscription=self.tx.query_one_raw(stmt("SELECT s.id FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.id=$2 AND s.state='active' AND (s.channel,s.principal,s.member,s.agent,s.model_ref,s.config_revision,s.model_config_digest,s.human_allow_members,s.human_max_wait_seconds)=(r.channel,r.principal,r.member,r.agent,r.model_ref,r.config_revision,r.model_config_digest,r.human_allow_members,r.human_max_wait_seconds) FOR SHARE OF s",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let _: String = subscription
            .try_get("", "id")
            .map_err(|_| Error::Unavailable)?;
        let tool=self.tx.query_one_raw(stmt("SELECT operation_id,arguments FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND call_id=$3 AND name='request_human_input' AND state='waiting' AND result_message IS NULL FOR UPDATE",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let operation: String = tool
            .try_get("", "operation_id")
            .map_err(|_| Error::Unavailable)?;
        let arguments: String = tool
            .try_get("", "arguments")
            .map_err(|_| Error::Unavailable)?;
        let call = crate::superagent::Call {
            id: call_id.into(),
            name: "request_human_input".into(),
            arguments,
        };
        let request=self.tx.query_one_raw(stmt("SELECT id,source_hash,intent::text AS intent FROM pharos_human.requests WHERE tenant=$1 AND channel=$2 AND run_id=$3 AND operation_id=$4 AND call_id=$5 AND creator_principal=$6 AND creator_membership=$7 AND creator_agent=$8 AND intent->'source'->>'kind'='coordinator' AND intent->'source'->>'id'=run_id AND intent->'source'->>'revision'=operation_id AND intent->'source'->>'hash'=source_hash AND intent->>'threadId'=thread AND expires_at=(intent->'spec'->>'expiresAt')::bigint FOR UPDATE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),operation.clone().into(),call_id.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let request_id: String = request.try_get("", "id").map_err(|_| Error::Unavailable)?;
        let intent_raw: String = request
            .try_get("", "intent")
            .map_err(|_| Error::Unavailable)?;
        let intent: serde_json::Value =
            serde_json::from_str(&intent_raw).map_err(|_| Error::Unavailable)?;
        let policy = self.human_policy(&scope, lease).await?;
        let source_scope = crate::superagent::Scope {
            tenant: scope.tenant.clone(),
            channel: scope.channel.clone(),
            principal: scope.principal.clone(),
            member_instance: scope.member.clone(),
            model_ref: scope.model.clone(),
            agent: scope.agent.clone(),
        };
        if !crate::superagent::human_input::verify(
            &source_scope,
            &lease.run,
            &operation,
            &call,
            policy,
            &intent,
        ) {
            return Err(Error::Conflict);
        }
        let source_hash: String = request
            .try_get("", "source_hash")
            .map_err(|_| Error::Unavailable)?;
        if source_hash.len() != 64
            || !source_hash
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Conflict);
        }
        // Evaluate both clocks only after all authority, run, tool and request
        // locks are held; the locking query itself may have waited.
        let clock=self.tx.query_one_raw(stmt("SELECT r.deadline_at>clock_timestamp() AS budget_live,h.expires_at>extract(epoch FROM clock_timestamp()) AS request_live FROM pharos_superagent.run r JOIN pharos_human.requests h ON (h.tenant,h.run_id)=(r.tenant,r.id) WHERE r.tenant=$1 AND r.id=$2 AND h.id=$3",vec![scope.tenant.clone().into(),lease.run.clone().into(),request_id.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let budget_live: bool = clock
            .try_get("", "budget_live")
            .map_err(|_| Error::Unavailable)?;
        let request_live: bool = clock
            .try_get("", "request_live")
            .map_err(|_| Error::Unavailable)?;
        Ok(LockedHumanWait {
            tx: self,
            scope,
            run: lease.run.clone(),
            epoch: lease.epoch,
            call,
            intent,
            call_id: call_id.into(),
            operation,
            request_id,
            source_hash,
            budget_live,
            request_live,
        })
    }
}
impl PgAgentTx<'_> {
    /// Called after the exact HumanRequest and immutable intent have been
    /// inserted in this transaction, under authorize_persisted_run's locks.
    /// Any error rolls back both writes; this never extends the deadline.
    pub(super) async fn mark_waiting_human(
        &mut self,
        scope: &PgAgentScope,
        lease: &Epoch,
        tool: &super::fixed_tools::LockedTool,
    ) -> Result<()> {
        if !self.authorized
            || !self.validated
            || tool.name != "request_human_input"
            || tool.terminal.is_some()
        {
            return Err(Error::Conflict);
        }
        let request=self.tx.query_one_raw(stmt("SELECT id FROM pharos_human.requests WHERE tenant=$1 AND channel=$2 AND run_id=$3 AND operation_id=$4 AND call_id=$5 AND creator_principal=$6 AND creator_membership=$7 AND creator_agent=$8 AND intent->'source'->>'kind'='coordinator' AND intent->'source'->>'id'=run_id AND intent->'source'->>'revision'=operation_id AND intent->'source'->>'hash'=source_hash FOR UPDATE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),tool.operation.clone().into(),tool.call_id.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if request.is_none() {
            return Err(Error::Conflict);
        }
        let live=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3 AND status='running' AND deadline_at>clock_timestamp()",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if live.is_none() {
            return Err(Error::Conflict);
        }
        let changed=self.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='waiting' WHERE tenant=$1 AND run=$2 AND call_id=$3 AND operation_id=$4 AND state='unknown' AND result_message IS NULL",vec![scope.tenant.clone().into(),lease.run.clone().into(),tool.call_id.clone().into(),tool.operation.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let changed=self.tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='waiting_human' WHERE tenant=$1 AND channel=$2 AND id=$3 AND status='running'",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
impl PgAgentTx<'_> {
    /// Only after a same-transaction authorization and run lock. Policy is
    /// copied from owner-issued subscription into the immutable run; recheck
    /// both copies and exact configuration before creating or verifying intent.
    pub(super) async fn human_policy(
        &self,
        scope: &PgAgentScope,
        lease: &Epoch,
    ) -> Result<crate::superagent::human_input::Policy> {
        if !self.authorized || !self.validated {
            return Err(Error::Denied);
        }
        let row=self.tx.query_one_raw(stmt("SELECT r.human_allow_members,r.human_max_wait_seconds FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3 AND r.principal=$4 AND r.member=$5 AND r.agent=$6 AND r.model_ref=$7 AND r.config_revision=$8 AND s.state='active' AND (s.channel,s.principal,s.member,s.agent,s.model_ref,s.config_revision,s.model_config_digest,s.human_allow_members,s.human_max_wait_seconds)=(r.channel,r.principal,r.member,r.agent,r.model_ref,r.config_revision,r.model_config_digest,r.human_allow_members,r.human_max_wait_seconds) FOR SHARE OF s",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let allow_members: bool = row
            .try_get("", "human_allow_members")
            .map_err(|_| Error::Unavailable)?;
        let max: i32 = row
            .try_get("", "human_max_wait_seconds")
            .map_err(|_| Error::Unavailable)?;
        if !(60..=604800).contains(&max) {
            return Err(Error::Conflict);
        }
        Ok(crate::superagent::human_input::Policy {
            allow_members,
            max_wait_seconds: max as u32,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HumanWaitOutcome {
    Waiting,
    Expired,
    Consumed,
}
impl LockedHumanWait<'_, '_> {
    async fn refresh_clocks(&mut self) -> Result<()> {
        let row=self.tx.tx.query_one_raw(stmt("SELECT r.deadline_at>clock_timestamp() AS budget_live,h.expires_at>extract(epoch FROM clock_timestamp()) AS request_live FROM pharos_superagent.run r JOIN pharos_human.requests h ON (h.tenant,h.run_id)=(r.tenant,r.id) WHERE r.tenant=$1 AND r.id=$2 AND h.id=$3",vec![self.scope.tenant.clone().into(),self.run.clone().into(),self.request_id.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        self.budget_live = row
            .try_get("", "budget_live")
            .map_err(|_| Error::Unavailable)?;
        self.request_live = row
            .try_get("", "request_live")
            .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
    /// Only this fixed operation can use the borrowed transaction. It consumes
    /// a canonical, viewed decision and never extends the original deadline.
    pub(super) async fn consume_decision(&mut self) -> Result<HumanWaitOutcome> {
        let decision=self.tx.tx.query_one_raw(stmt("SELECT h.state,h.revision,d.decision_id,d.request_revision,d.answer::text AS answer,d.reviewer_principal FROM pharos_human.requests h LEFT JOIN pharos_human.decisions d ON (d.tenant,d.request_id)=(h.tenant,h.id) WHERE h.tenant=$1 AND h.id=$2 AND h.run_id=$3 AND h.operation_id=$4 AND h.call_id=$5 AND h.source_hash=$6",vec![self.scope.tenant.clone().into(),self.request_id.clone().into(),self.run.clone().into(),self.operation.clone().into(),self.call_id.clone().into(),self.source_hash.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let state: String = decision
            .try_get("", "state")
            .map_err(|_| Error::Unavailable)?;
        let decision_id: Option<String> = decision
            .try_get("", "decision_id")
            .map_err(|_| Error::Unavailable)?;
        if state == "pending" && decision_id.is_none() {
            self.refresh_clocks().await?;
            return Ok(if self.budget_live && self.request_live {
                HumanWaitOutcome::Waiting
            } else {
                HumanWaitOutcome::Expired
            });
        }
        if state != "decided" {
            return Err(Error::Conflict);
        }
        let id = decision_id.ok_or(Error::Conflict)?;
        let locked=self.tx.tx.query_one_raw(stmt("SELECT d.request_revision,d.answer::text AS answer,d.reviewer_principal FROM pharos_human.decisions d JOIN pharos_human.requests h ON (h.tenant,h.id)=(d.tenant,d.request_id) JOIN pharos_human.views v ON (v.tenant,v.request_id,v.reviewer_principal,v.reviewer_membership,v.request_revision,v.source_hash)=(d.tenant,d.request_id,d.reviewer_principal,d.reviewer_membership,d.request_revision,h.source_hash) WHERE d.tenant=$1 AND d.request_id=$2 AND d.decision_id=$3 AND h.state='decided' AND h.revision=d.request_revision+1 FOR SHARE OF d,v",vec![self.scope.tenant.clone().into(),self.request_id.clone().into(),id.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        // A decision-row lock can wait: both clocks are read after it is held.
        self.refresh_clocks().await?;
        if !self.budget_live || !self.request_live {
            return Ok(HumanWaitOutcome::Expired);
        }
        let answer_raw: String = locked
            .try_get("", "answer")
            .map_err(|_| Error::Unavailable)?;
        let answer: pharos_chat::human_requests::Answer =
            serde_json::from_str(&answer_raw).map_err(|_| Error::Unavailable)?;
        let spec: pharos_chat::human_requests::Spec =
            serde_json::from_value(self.intent["spec"].clone()).map_err(|_| Error::Unavailable)?;
        if !pharos_chat::human_requests::validation::valid_spec(&spec)
            || !pharos_chat::human_requests::validation::valid_answer(&spec, &answer)
        {
            return Err(Error::Conflict);
        }
        let revision: i64 = locked
            .try_get("", "request_revision")
            .map_err(|_| Error::Unavailable)?;
        let reviewer: String = locked
            .try_get("", "reviewer_principal")
            .map_err(|_| Error::Unavailable)?;
        let receipt=serde_json::json!({"version":1,"requestId":self.request_id.clone(),"decisionId":id,"requestRevision":revision,"answer":answer,"responderId":reviewer,"intent":self.intent.clone()}).to_string();
        let result = crate::superagent::rig_adapter::result_message(&self.call, &receipt)
            .map_err(|_| Error::Invalid)?;
        let changed=self.tx.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='terminal',result_message=$5 WHERE tenant=$1 AND run=$2 AND call_id=$3 AND operation_id=$4 AND state='waiting' AND result_message IS NULL",vec![self.scope.tenant.clone().into(),self.run.clone().into(),self.call_id.clone().into(),self.operation.clone().into(),result.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let changed=self.tx.tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='running' WHERE tenant=$1 AND channel=$2 AND id=$3 AND status='waiting_human' AND deadline_at>clock_timestamp() AND EXISTS(SELECT 1 FROM pharos_human.requests h WHERE h.tenant=$1 AND h.run_id=$3 AND h.id=$5 AND h.expires_at>extract(epoch FROM clock_timestamp())) AND EXISTS(SELECT 1 FROM pharos_superagent.channel c WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4)",vec![self.scope.tenant.clone().into(),self.scope.channel.clone().into(),self.run.clone().into(),self.epoch.into(),self.request_id.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed != 1 {
            return Err(Error::Conflict);
        }
        Ok(HumanWaitOutcome::Consumed)
    }
}
