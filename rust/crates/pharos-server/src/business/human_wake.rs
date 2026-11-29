//! One bounded wake for an existing authenticated Agent binding and lease.
//! No tenant enumeration, model call, deadline extension or detached task.
use super::*;
use super::superagent_adapter::Epoch;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::business) enum HumanWake {
    Idle,
    Progress,
    Waiting { budget_live: bool, request_live: bool },
}

impl PgAgentAuthority {
    /// Caller retains the scheduler's existing proof and epoch. Each call
    /// examines at most the existing first outstanding persisted tool; the
    /// checked transaction revalidates every authority and both clocks.
    pub(in crate::business) async fn human_wake_once(
        &self,
        proof: &PgAgentProof,
        lease: &Epoch,
    ) -> Result<HumanWake> {
        let mut tx = self.begin(proof).await?;
        let row = tx.tx.query_one_raw(stmt("SELECT t.call_id FROM pharos_superagent.model_tools t JOIN pharos_superagent.channel c ON (c.tenant,c.active_run)=(t.tenant,t.run) JOIN pharos_superagent.run r ON (r.tenant,r.id,r.channel)=(c.tenant,c.active_run,c.channel) WHERE t.tenant=$1 AND t.run=$2 AND c.channel=$3 AND c.epoch=$4 AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND t.name='request_human_input' AND t.state='waiting' ORDER BY t.turn_id,t.ordinal LIMIT 1", vec![proof.tenant.clone().into(), lease.run.clone().into(),proof.channel.clone().into(),lease.epoch.into(),proof.principal.clone().into(),proof.member.clone().into(),proof.agent.clone().into()])).await.map_err(|_| Error::Unavailable)?;
        let Some(row) = row else { tx.authorize(proof, &proof.channel, &proof.model, proof.revision).await?; tx.rollback().await?; return Ok(HumanWake::Idle) };
        let call: String = row.try_get("", "call_id").map_err(|_| Error::Unavailable)?;
        let mut waiting = tx.authorize_waiting_human(proof, lease, &call).await?;
        let outcome = waiting.consume_decision().await?;
        let (budget_live, request_live) = (waiting.budget_live, waiting.request_live);
        drop(waiting);
        tx.commit().await?;
        Ok(match outcome {
            super::human_wait::HumanWaitOutcome::Consumed => HumanWake::Progress,
            super::human_wait::HumanWaitOutcome::Waiting | super::human_wait::HumanWaitOutcome::Expired => HumanWake::Waiting { budget_live, request_live },
        })
    }
}
