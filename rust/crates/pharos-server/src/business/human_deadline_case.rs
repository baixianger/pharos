//! Test-only execution helper for a genuinely issued Agent proof and waiting
//! request. The caller creates a fresh dedicated PG fixture and must invoke this
//! once per deadline with separate run/request/connection instances.
use super::*;
use super::superagent_adapter::Epoch;
use super::human_wait::HumanWaitOutcome;
use super::human_deadline_barrier::{Deadline, observe_blocked_past_deadline};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait};

async fn backend_identity<C:ConnectionTrait>(db:&C)->Result<(i32,i64)> {
    let row=db.query_one_raw(stmt("SELECT pg_backend_pid() AS pid,floor(extract(epoch FROM backend_start)*1000000)::bigint AS started FROM pg_stat_activity WHERE pid=pg_backend_pid()",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
    Ok((row.try_get("","pid").map_err(|_|Error::Unavailable)?,row.try_get("","started").map_err(|_|Error::Unavailable)?))
}
/// Precondition: the owner-created and canonically decided request and matching waiting run are
/// already committed via the real request_human path, not fabricated SQL. For
/// Request the original policy expiry must be >= now and original budget later;
/// no mutation of the intent or its hash is permitted.
pub(super) async fn run_deadline_case(
    authority:&PgAgentAuthority,proof:&PgAgentProof,lease:&Epoch,call_id:&str,
    tenant:&str,request_id:&str,holder_pool:&DatabaseConnection,
    observer:&DatabaseConnection,admin:&DatabaseConnection,deadline:Deadline,
)->Result<()> {
    if matches!(deadline,Deadline::Budget) {
        // Synthetic fixture can shorten, never extend, the original budget.
        let n=admin.execute_raw(stmt("UPDATE pharos_superagent.run SET deadline_at=LEAST(deadline_at,clock_timestamp()+interval '3 seconds') WHERE tenant=$1 AND id=$2 AND status='waiting_human'",vec![tenant.into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if n!=1{return Err(Error::Conflict)}
    }
    let before=admin.query_one_raw(stmt("SELECT h.state,h.revision,h.intent::text AS intent,r.deadline_at::text AS deadline FROM pharos_human.requests h JOIN pharos_superagent.run r ON (r.tenant,r.id)=(h.tenant,h.run_id) WHERE h.tenant=$1 AND h.id=$2",vec![tenant.into(),request_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
    let state:String=before.try_get("","state").map_err(|_|Error::Unavailable)?;let revision:i64=before.try_get("","revision").map_err(|_|Error::Unavailable)?;let intent:String=before.try_get("","intent").map_err(|_|Error::Unavailable)?;let before_deadline:String=before.try_get("","deadline").map_err(|_|Error::Unavailable)?;
    if state!="decided" || revision!=2 {return Err(Error::Conflict)}
    let held:DatabaseTransaction=holder_pool.begin().await.map_err(|_|Error::Unavailable)?;
    let held_row=held.query_one_raw(stmt("SELECT id FROM pharos_human.requests WHERE tenant=$1 AND id=$2 FOR UPDATE",vec![tenant.into(),request_id.into()])).await.map_err(|_|Error::Unavailable)?;
    if held_row.is_none(){return Err(Error::Conflict)}
    let (holder_pid,holder_start)=backend_identity(&held).await?;
    let mut waiter=authority.begin(proof).await?;
    let (waiter_pid,waiter_start)=backend_identity(&waiter.tx).await?;
    if holder_pid==waiter_pid{return Err(Error::Conflict)}
    let waiter_future=async {
        let mut locked=waiter.authorize_waiting_human(proof,lease,call_id).await?;
        let outcome=locked.consume_decision().await?;
        let expired=matches!(outcome,HumanWaitOutcome::Expired);
        let chosen=if matches!(deadline,Deadline::Budget){!locked.budget_live}else{!locked.request_live};
        drop(locked);waiter.rollback().await?;
        if !expired||!chosen{return Err(Error::Conflict)}Ok(())
    };
    let release_future=async {
        let observed=observe_blocked_past_deadline(observer,holder_pid,holder_start,waiter_pid,waiter_start,tenant,&lease.run,request_id,deadline).await;
        held.rollback().await.map_err(|_|Error::Unavailable)?;observed
    };
    let (waited,released)=tokio::join!(waiter_future,release_future);released?;waited?;
    let after=admin.query_one_raw(stmt("SELECT h.state,h.revision,h.intent::text AS intent,r.deadline_at::text AS deadline,t.state AS tool_state,(SELECT count(*) FROM pharos_human.decisions d WHERE d.tenant=h.tenant AND d.request_id=h.id) AS decisions FROM pharos_human.requests h JOIN pharos_superagent.run r ON (r.tenant,r.id)=(h.tenant,h.run_id) JOIN pharos_superagent.model_tools t ON (t.tenant,t.run,t.call_id)=(h.tenant,h.run_id,h.call_id) WHERE h.tenant=$1 AND h.id=$2 AND r.status='waiting_human'",vec![tenant.into(),request_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
    if after.try_get::<String>("","state").map_err(|_|Error::Unavailable)?!=state || after.try_get::<i64>("","revision").map_err(|_|Error::Unavailable)?!=revision || after.try_get::<String>("","intent").map_err(|_|Error::Unavailable)?!=intent || after.try_get::<String>("","deadline").map_err(|_|Error::Unavailable)?!=before_deadline || after.try_get::<String>("","tool_state").map_err(|_|Error::Unavailable)?!="waiting" || after.try_get::<i64>("","decisions").map_err(|_|Error::Unavailable)?!=1 {return Err(Error::Conflict)}
    Ok(())
}
