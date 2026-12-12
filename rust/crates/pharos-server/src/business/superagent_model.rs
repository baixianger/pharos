//! Unmounted fixed same-pool AgentTx model lifecycle candidate.
//! The returned ModelPort turn is never accepted from a request or caller JSON.
use super::*;
use super::superagent_adapter::Epoch;
use crate::superagent::{ModelPort,ModelUsage,Scope,Turn,rig_adapter};
use std::time::Duration;

#[derive(Debug)] pub(in crate::business) enum ModelTurnError { Store(Error), ModelUnknown, ProviderFailed }
/// Provider call outcome. A provider error is a conclusive failure; a panic,
/// dropped channel or timeout leaves the outcome unknown (a late result must
/// never apply to another lease).
#[derive(Debug)] enum ModelFailure { Provider(String), Panic }
impl From<Error> for ModelTurnError {fn from(value:Error)->Self {Self::Store(value)}}
struct Reservation { id:String, scope:Scope, history:Vec<String> }
/// A Host-owned, fixed-purpose supervisor. A cancelled requester does not own
/// or abort the underlying blocking provider call. Host must retain this object
/// and explicitly drain it before releasing its own lifecycle lease.
pub struct ModelSupervisor { tasks:std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>> }
impl Default for ModelSupervisor {fn default()->Self {Self::new()}}
impl ModelSupervisor {
    pub fn new()->Self {Self{tasks:std::sync::Mutex::new(Vec::new())}}
    fn start<M:ModelPort+Send+'static>(&self,mut model:M,run:String,scope:Scope,history:Vec<String>)->tokio::sync::oneshot::Receiver<std::result::Result<(Turn,ModelUsage),ModelFailure>> {
        let (send,recv)=tokio::sync::oneshot::channel();
        let supervisor=tokio::spawn(async move {
            let worker=tokio::task::spawn_blocking(move || {
                let turn=model.set_run(&run).and_then(|()|model.turn(&scope,&history)).map_err(ModelFailure::Provider)?;
                rig_adapter::validate(&turn).map_err(ModelFailure::Provider)?;
                let usage=model.take_usage().unwrap_or_default();
                Ok::<(Turn,ModelUsage),ModelFailure>((turn,usage))
            });
            let outcome=match worker.await {Ok(v)=>v,Err(_)=>Err(ModelFailure::Panic)};
            let _=send.send(outcome);
        });
        // No await between spawning and transferring this exact handle into the
        // Host-owned supervisor; poison cannot discard ownership.
        self.tasks.lock().unwrap_or_else(|e|e.into_inner()).push(supervisor);recv
    }
    /// Reap completed supervisors during normal operation, preserving any
    /// unfinished handles; a panic is reported rather than silently discarded.
    async fn reap_finished(&self)->std::result::Result<(),()> {
        let finished={let mut tasks=self.tasks.lock().unwrap_or_else(|e|e.into_inner());let mut done=Vec::new();let mut i=0;while i<tasks.len(){if tasks[i].is_finished(){done.push(tasks.swap_remove(i))}else{i+=1}}done};
        let mut failed=false;for task in finished {failed |= task.await.is_err()}if failed{Err(())}else{Ok(())}
    }
    /// Host shutdown invokes this after stopping and joining worker producers.
    /// The owned lifecycle future retains every handle until actual terminal.
    pub async fn drain_all(&self)->std::result::Result<(),()> {
        let mut failed=false;
        loop {
            let finished={let mut tasks=self.tasks.lock().unwrap_or_else(|e|e.into_inner());let mut done=Vec::new();let mut i=0;while i<tasks.len(){if tasks[i].is_finished(){done.push(tasks.swap_remove(i))}else{i+=1}}done};
            for task in finished {failed |= task.await.is_err()}
            if self.tasks.lock().unwrap_or_else(|e|e.into_inner()).is_empty(){return if failed{Err(())}else{Ok(())}}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    /// Returns false at the deadline while keeping every unfinished handle.
    pub async fn drain(&self,deadline:tokio::time::Instant)->bool {
        loop {
            let finished={let mut tasks=self.tasks.lock().unwrap_or_else(|e|e.into_inner());let mut done=Vec::new();let mut i=0;while i<tasks.len(){if tasks[i].is_finished(){done.push(tasks.swap_remove(i))}else{i+=1}}done};
            for task in finished {if task.await.is_err(){return false}}
            if self.tasks.lock().unwrap_or_else(|e|e.into_inner()).is_empty(){return true}
            if tokio::time::Instant::now()>=deadline{return false}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
impl PgAgentAuthority {
    /// Owns the model across a bounded blocking task. Cancellation after commit
    /// leaves the reserved run fenced; callers must not replay on a timeout.
    pub(in crate::business) async fn run_model_turn<M:ModelPort+Send+'static>(&self,proof:&PgAgentProof,channel:&str,model_ref:&str,revision:i64,lease:&Epoch,supervisor:&ModelSupervisor,model_digest:&str,model:M)->std::result::Result<ModelUsage,ModelTurnError> {
        supervisor.reap_finished().await.map_err(|_|Error::Unavailable)?;
        let mut tx=self.begin(proof).await?;
        let reserved=async {
            let scope=tx.authorize(proof,channel,model_ref,revision).await?;
            let row=tx.tx.query_one_raw(stmt("SELECT r.steps,r.max_steps,r.model_config_digest,r.deadline_at>clock_timestamp() AS live FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status='running' AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR UPDATE OF c,r",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),model_ref.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            // Time is re-evaluated after lock acquisition, not in the locking query.
            let subscription=tx.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.id=$2 AND s.state='active' AND s.channel=r.channel AND s.principal=r.principal AND s.member=r.member AND s.agent=r.agent AND s.model_ref=r.model_ref AND s.config_revision=r.config_revision AND s.model_config_digest=r.model_config_digest AND s.human_allow_members=r.human_allow_members AND s.human_max_wait_seconds=r.human_max_wait_seconds FOR SHARE OF s",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if subscription.is_none(){return Err(Error::Denied)}
            let live=tx.tx.query_one_raw(stmt("SELECT deadline_at>clock_timestamp() AS live FROM pharos_superagent.run WHERE tenant=$1 AND id=$2",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?.try_get::<bool>("","live").map_err(|_|Error::Unavailable)?;
            let stored_digest:String=row.try_get("","model_config_digest").map_err(|_|Error::Unavailable)?;if stored_digest!=model_digest{return Err(Error::Denied)}
            let steps:i32=row.try_get("","steps").map_err(|_|Error::Unavailable)?;let max:i32=row.try_get("","max_steps").map_err(|_|Error::Unavailable)?;
            if !live||steps>=max{return Err(Error::Conflict)}
            let pending=tx.tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state<>'terminal') OR EXISTS(SELECT 1 FROM pharos_superagent.node_effect_intent WHERE tenant=$1 AND run=$2 AND state<>'terminal') AS pending",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get::<bool>("","pending").map_err(|_|Error::Unavailable)?;
            if pending{return Err(Error::Conflict)}
            let mut history=Vec::new();
            let initial=tx.tx.query_one_raw(stmt("SELECT body FROM pharos_superagent.message WHERE tenant=$1 AND run=$2",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            history.push(initial.try_get("","body").map_err(|_|Error::Unavailable)?);
            for row in tx.tx.query_all_raw(stmt("SELECT turn_id,assistant FROM pharos_superagent.model_turns WHERE tenant=$1 AND run=$2 AND state='applied' ORDER BY step",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)? {
                let turn_id:String=row.try_get("","turn_id").map_err(|_|Error::Unavailable)?;history.push(row.try_get("","assistant").map_err(|_|Error::Unavailable)?);
                for tool in tx.tx.query_all_raw(stmt("SELECT state,result_message FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND turn_id=$3 ORDER BY ordinal",vec![scope.tenant.clone().into(),lease.run.clone().into(),turn_id.into()])).await.map_err(|_|Error::Unavailable)? {
                    let state:String=tool.try_get("","state").map_err(|_|Error::Unavailable)?;let result:Option<String>=tool.try_get("","result_message").map_err(|_|Error::Unavailable)?;
                    if state!="terminal"{return Err(Error::Conflict)}history.push(result.ok_or(Error::Conflict)?);
                }
            }
            let id=uuid::Uuid::new_v4().to_string();let step=steps.checked_add(1).ok_or(Error::Conflict)?;
            tx.tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='modeling',steps=$3 WHERE tenant=$1 AND id=$2",vec![scope.tenant.clone().into(),lease.run.clone().into(),step.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.tx.execute_raw(stmt("INSERT INTO pharos_superagent.model_turns(tenant,run,turn_id,step,state) VALUES($1,$2,$3,$4,'reserved')",vec![scope.tenant.clone().into(),lease.run.clone().into(),id.clone().into(),step.into()])).await.map_err(|_|Error::Unavailable)?;
            Ok(Reservation{id,scope:Scope{tenant:scope.tenant,channel:scope.channel,principal:scope.principal,member_instance:scope.member,model_ref:scope.model,agent:scope.agent},history})
        }.await;
        let reserved=match reserved {Ok(v)=>{tx.commit().await?;v},Err(e)=>{tx.rollback().await?;return Err(e.into())}};
        let run=lease.run.clone();let call_scope=reserved.scope.clone();let history=reserved.history.clone();
        let receiver=supervisor.start(model,run,call_scope,history);
        // A timeout is not completion: the fixed supervisor still owns the
        // provider task and the durable reservation remains fenced.
        let (turn,usage)=match tokio::time::timeout(Duration::from_secs(60),receiver).await {
            Ok(Ok(Ok(value)))=>value,
            Ok(Ok(Err(ModelFailure::Provider(_))))=>return Err(ModelTurnError::ProviderFailed),
            _=>return Err(ModelTurnError::ModelUnknown),
        };
        self.apply_model_turn(proof,channel,model_ref,revision,lease,reserved,turn,usage.clone()).await?;
        Ok(usage)
    }
    // Private: only run_model_turn can supply the directly validated model turn.
    async fn apply_model_turn(&self,proof:&PgAgentProof,channel:&str,model_ref:&str,revision:i64,lease:&Epoch,reserved:Reservation,turn:Turn,usage:ModelUsage)->Result<()> {
        let mut tx=self.begin(proof).await?;
        let applied=async {
            let scope=tx.authorize(proof,channel,model_ref,revision).await?;
            if (scope.tenant.as_str(),scope.channel.as_str(),scope.principal.as_str(),scope.member.as_str(),scope.agent.as_str(),scope.model.as_str())!=(reserved.scope.tenant.as_str(),reserved.scope.channel.as_str(),reserved.scope.principal.as_str(),reserved.scope.member_instance.as_str(),reserved.scope.agent.as_str(),reserved.scope.model_ref.as_str()){return Err(Error::Conflict)}
            let row=tx.tx.query_one_raw(stmt("SELECT r.tools,r.max_tools FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) JOIN pharos_superagent.model_turns m ON (m.tenant,m.run)=(r.tenant,r.id) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status='modeling' AND m.turn_id=$5 AND m.state='reserved' FOR UPDATE OF c,r,m",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),reserved.id.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let subscription=tx.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.id=$2 AND s.state='active' AND s.channel=r.channel AND s.principal=r.principal AND s.member=r.member AND s.agent=r.agent AND s.model_ref=r.model_ref AND s.config_revision=r.config_revision AND s.model_config_digest=r.model_config_digest AND s.human_allow_members=r.human_allow_members AND s.human_max_wait_seconds=r.human_max_wait_seconds FOR SHARE OF s",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if subscription.is_none(){return Err(Error::Denied)}
            let live=tx.tx.query_one_raw(stmt("SELECT deadline_at>clock_timestamp() AS live FROM pharos_superagent.run WHERE tenant=$1 AND id=$2",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?.try_get::<bool>("","live").map_err(|_|Error::Unavailable)?;if !live{return Err(Error::Conflict)}
            let tools:i32=row.try_get("","tools").map_err(|_|Error::Unavailable)?;let max:i32=row.try_get("","max_tools").map_err(|_|Error::Unavailable)?;
            let n=i32::try_from(turn.calls.len()).map_err(|_|Error::Conflict)?;let total=tools.checked_add(n).ok_or(Error::Conflict)?;if total>max{return Err(Error::Conflict)}
            for (ordinal,call) in turn.calls.iter().enumerate() {
                let ordinal=i32::try_from(ordinal).map_err(|_|Error::Conflict)?;
                tx.tx.execute_raw(stmt("INSERT INTO pharos_superagent.model_tools(tenant,run,turn_id,call_id,ordinal,operation_id,name,arguments,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'pending')",vec![scope.tenant.clone().into(),lease.run.clone().into(),reserved.id.clone().into(),call.id.clone().into(),ordinal.into(),uuid::Uuid::new_v4().to_string().into(),call.name.clone().into(),call.arguments.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            }
            let changed=tx.tx.execute_raw(stmt("UPDATE pharos_superagent.model_turns SET state='applied',assistant=$4 WHERE tenant=$1 AND run=$2 AND turn_id=$3 AND state='reserved'",vec![scope.tenant.clone().into(),lease.run.clone().into(),reserved.id.clone().into(),turn.message.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if changed!=1{return Err(Error::Conflict)}
            if n==0 {
                let pending=tx.tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state<>'terminal') OR EXISTS(SELECT 1 FROM pharos_superagent.node_effect_intent WHERE tenant=$1 AND run=$2 AND state<>'terminal') AS pending",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get::<bool>("","pending").map_err(|_|Error::Unavailable)?;if pending{return Err(Error::Conflict)}
                tx.tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='completed',tools=$3 WHERE tenant=$1 AND id=$2 AND status='modeling'",vec![scope.tenant.clone().into(),lease.run.clone().into(),total.into()])).await.map_err(|_|Error::Unavailable)?;
                if tx.tx.execute_raw(stmt("UPDATE pharos_superagent.channel SET active_run=NULL WHERE tenant=$1 AND channel=$2 AND active_run=$3 AND epoch=$4",vec![scope.tenant.into(),channel.into(),lease.run.clone().into(),lease.epoch.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected()!=1{return Err(Error::Conflict)}
            } else {
                tx.tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='running',tools=$3 WHERE tenant=$1 AND id=$2 AND status='modeling'",vec![scope.tenant.into(),lease.run.clone().into(),total.into()])).await.map_err(|_|Error::Unavailable)?;
            }
            // Usage is written in the same transaction as the accepted turn, so a
            // crash cannot lose a billable call and a replay cannot double count.
            // It is isolated in a savepoint: a missing/misgranted ledger must not
            // roll back a provider result that was already accepted. Month is the
            // acceptance month (UTC), not the provider-call start.
            let input=usage.input_tokens.and_then(|v|i64::try_from(v).ok());
            let output=usage.output_tokens.and_then(|v|i64::try_from(v).ok());
            tx.tx.execute_unprepared("SAVEPOINT usage_ledger").await.map_err(|_|Error::Unavailable)?;
            // One immutable event per (tenant,run,turn); the aggregate is updated
            // only when the event is new, so a retry cannot double count.
            let ledger=tx.tx.execute_raw(stmt("WITH ins AS (INSERT INTO pharos_model_keys.usage_events(tenant_id,run,turn,input_tokens,output_tokens,created_at) VALUES($1,$2,$3,$4,$5,clock_timestamp()) ON CONFLICT(tenant_id,run,turn) DO NOTHING RETURNING created_at) INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) SELECT $1,(EXTRACT(YEAR FROM (created_at AT TIME ZONE 'UTC'))::int*12 + EXTRACT(MONTH FROM (created_at AT TIME ZONE 'UTC'))::int - 1),0,1,COALESCE($4,0),COALESCE($5,0) FROM ins ON CONFLICT(tenant_id,month) DO UPDATE SET turns=pharos_model_keys.usage.turns+1, input_tokens=pharos_model_keys.usage.input_tokens+EXCLUDED.input_tokens, output_tokens=pharos_model_keys.usage.output_tokens+EXCLUDED.output_tokens",vec![reserved.scope.tenant.clone().into(),lease.run.clone().into(),reserved.id.clone().into(),input.into(),output.into()])).await;
            match ledger {
                Ok(_) => { tx.tx.execute_unprepared("RELEASE SAVEPOINT usage_ledger").await.map_err(|_|Error::Unavailable)?; }
                Err(_) => { tx.tx.execute_unprepared("ROLLBACK TO SAVEPOINT usage_ledger").await.map_err(|_|Error::Unavailable)?; }
            }
            Ok(())
        }.await;
        match applied {Ok(())=>tx.commit().await,Err(e)=>{tx.rollback().await?;Err(e)}}
    }
}

#[cfg(test)]
mod supervisor_tests {
    use super::*;
    use std::sync::{Arc,atomic::{AtomicUsize,Ordering},mpsc};
    struct BlockingModel { calls:Arc<AtomicUsize>,release:mpsc::Receiver<()> }
    impl ModelPort for BlockingModel {
        fn turn(&mut self,_scope:&Scope,_history:&[String])->std::result::Result<Turn,String> {
            self.calls.fetch_add(1,Ordering::SeqCst);self.release.recv().map_err(|_|"fixture".to_owned())?;Err("fixture".into())
        }
    }
    #[tokio::test]
    async fn cancelled_waiter_keeps_blocking_call_owned_until_terminal() {
        let supervisor=ModelSupervisor::new();let calls=Arc::new(AtomicUsize::new(0));let (release,blocked)=mpsc::channel();
        let scope=Scope{tenant:"t".into(),channel:"c".into(),principal:"p".into(),member_instance:"m".into(),model_ref:"model".into(),agent:"agent".into()};
        let receiver=supervisor.start(BlockingModel{calls:calls.clone(),release:blocked},"run".into(),scope,vec![]);
        let waiter=tokio::spawn(async move {let _=receiver.await;});
        tokio::time::timeout(Duration::from_secs(2),async {while calls.load(Ordering::SeqCst)==0 {tokio::task::yield_now().await}}).await.unwrap();
        waiter.abort();let _=waiter.await;
        assert!(!supervisor.drain(tokio::time::Instant::now()+Duration::from_millis(30)).await);
        assert_eq!(calls.load(Ordering::SeqCst),1);release.send(()).unwrap();
        assert!(supervisor.drain(tokio::time::Instant::now()+Duration::from_secs(2)).await);
        assert_eq!(calls.load(Ordering::SeqCst),1);
    }
}
