//! Private child module of business::store; no public SQL callbacks.
use super::*;
#[derive(Debug,PartialEq,Eq)] pub(in crate::business) struct Admission {pub run:String,pub duplicate:bool}
#[derive(Debug,PartialEq,Eq)] pub(in crate::business) struct Epoch {pub run:String,pub epoch:i64}
pub(in crate::business) struct Wake<'a> {pub subscription:&'a str,pub version:i64,pub config_revision:&'a str,pub delivery:&'a str,pub digest:&'a str,pub event:&'a str,pub message:&'a str,pub source_kind:&'a str,pub max_steps:i32,pub max_tools:i32,pub budget_ms:i64}
struct CheckedAuthority {tenant:String,channel:String,principal:String,member:String,agent:String,model_ref:String,revision:String}
struct Kernel<'a> {tx:&'a DatabaseTransaction,authority:CheckedAuthority}
fn valid_field(s:&str,max:usize)->bool {!s.is_empty()&&s.len()<=max&&!s.chars().any(char::is_control)}
impl Kernel<'_> {
    /// Private transaction kernel: never wire to a request until the missing
    /// authority fence is checked inside this same transaction.
    async fn admit(&self,w:Wake<'_>)->Result<Admission> {
        if w.version<=0||!matches!(w.source_kind,"webhook"|"cron")||!valid_field(w.config_revision,256)||!valid_field(w.subscription,256)||!valid_field(w.delivery,256)||w.digest.len()!=64||!w.digest.bytes().all(|b|b.is_ascii_hexdigit() && !b.is_ascii_uppercase())||!valid_field(w.event,256)||w.message.is_empty()||w.message.len()>16384||!(1..=32).contains(&w.max_steps)||!(0..=64).contains(&w.max_tools)||!(1..=3_600_000).contains(&w.budget_ms) { return Err(Error::Invalid) }
        let a=&self.authority;
        let mut hash=Sha256::new();hash.update(b"pharos-pg-wake-v1\0");
        for item in [&a.tenant[..],&a.channel,&a.principal,&a.member,&a.agent,&a.model_ref,w.subscription,w.config_revision,w.digest,w.event,w.message,w.source_kind] {hash.update((item.len() as u64).to_be_bytes());hash.update(item.as_bytes());}
        for n in [w.version,w.max_steps as i64,w.max_tools as i64,w.budget_ms] {hash.update(n.to_be_bytes());} let fingerprint=format!("{:x}",hash.finalize());
        let tx=self.tx;
        // Lock channel as the per-subscription admission serialization domain.
        tx.execute_raw(stmt("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![a.tenant.clone().into(),a.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        tx.query_one_raw(stmt("SELECT channel FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        // Separate subscription lock prevents cross-channel races for the same
        // subscription identity; durable binding cannot be changed by replay.
        // Admission cannot create an issuer record or activate a version.
        tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.subscription_head WHERE tenant=$1 AND id=$2 FOR UPDATE",vec![a.tenant.clone().into(),w.subscription.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::MissingCapability)?;
        let b=tx.query_one_raw(stmt("SELECT state,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,max_steps,max_tools,budget_ms,channel,principal,member,agent,model_ref FROM pharos_superagent.subscription WHERE tenant=$1 AND id=$2 AND version=$3 FOR UPDATE",vec![a.tenant.clone().into(),w.subscription.into(),w.version.into()])) .await.map_err(|_|Error::Unavailable)?.ok_or(Error::MissingCapability)?;
        let state:String=b.try_get("","state").map_err(|_|Error::Unavailable)?;if state!="active" {return Err(Error::Conflict)}
        let fields:Vec<String>=["config_revision","channel","principal","member","agent","model_ref"].iter().map(|k|b.try_get("",k).map_err(|_|Error::Unavailable)).collect::<Result<_>>()?;
        if fields!=vec![w.config_revision.to_owned(),a.channel.clone(),a.principal.clone(),a.member.clone(),a.agent.clone(),a.model_ref.clone()] {return Err(Error::Conflict)}
        let model_digest:String=b.try_get("","model_config_digest").map_err(|_|Error::Unavailable)?;
        let allow_members:bool=b.try_get("","human_allow_members").map_err(|_|Error::Unavailable)?;let max_wait:i32=b.try_get("","human_max_wait_seconds").map_err(|_|Error::Unavailable)?;
        let steps:i32=b.try_get("","max_steps").map_err(|_|Error::Unavailable)?;let tools:i32=b.try_get("","max_tools").map_err(|_|Error::Unavailable)?;let budget:i64=b.try_get("","budget_ms").map_err(|_|Error::Unavailable)?;
        if (steps,tools,budget)!=(w.max_steps,w.max_tools,w.budget_ms){return Err(Error::Conflict)}
        let old=tx.query_one_raw(stmt("SELECT digest,event,fingerprint,run FROM pharos_superagent.delivery WHERE tenant=$1 AND subscription=$2 AND delivery=$3",vec![a.tenant.clone().into(),w.subscription.into(),w.delivery.into()])).await.map_err(|_|Error::Unavailable)?;
        if let Some(row)=old {let digest:String=row.try_get("","digest").map_err(|_|Error::Unavailable)?;let event:String=row.try_get("","event").map_err(|_|Error::Unavailable)?;let fp:String=row.try_get("","fingerprint").map_err(|_|Error::Unavailable)?;let run:String=row.try_get("","run").map_err(|_|Error::Unavailable)?;if digest!=w.digest||event!=w.event||fp!=fingerprint{return Err(Error::Conflict)} return Ok(Admission{run,duplicate:true})}
        if let Some(row)=tx.query_one_raw(stmt("SELECT run,fingerprint FROM pharos_superagent.delivery WHERE tenant=$1 AND subscription=$2 AND version=$3 AND digest=$4",vec![a.tenant.clone().into(),w.subscription.into(),w.version.into(),w.digest.into()])).await.map_err(|_|Error::Unavailable)? {let fp:String=row.try_get("","fingerprint").map_err(|_|Error::Unavailable)?;if fp!=fingerprint{return Err(Error::Conflict)} return Ok(Admission{run:row.try_get("","run").map_err(|_|Error::Unavailable)?,duplicate:true})}
        let rig_user=crate::superagent::rig_adapter::user_message(w.message).map_err(|_|Error::Invalid)?;
        let run=uuid::Uuid::new_v4().to_string();
        tx.execute_raw(stmt("INSERT INTO pharos_superagent.run(tenant,id,channel,subscription_id,subscription_version,principal,member,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,source_kind,status,max_steps,max_tools,budget_ms,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$17,'ready',$14,$15,$16,clock_timestamp()+($16 * interval '1 millisecond'))",vec![a.tenant.clone().into(),run.clone().into(),a.channel.clone().into(),w.subscription.into(),w.version.into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into(),model_digest.into(),allow_members.into(),max_wait.into(),w.max_steps.into(),w.max_tools.into(),w.budget_ms.into(),w.source_kind.into()])).await.map_err(|_|Error::Unavailable)?;
                    tx.execute_unprepared("SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;
            let counted=tx.execute_raw(stmt("INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) VALUES($1,(EXTRACT(YEAR FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int*12 + EXTRACT(MONTH FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int - 1),1,0,0,0) ON CONFLICT(tenant_id,month) DO UPDATE SET runs=pharos_model_keys.usage.runs+1",vec![a.tenant.clone().into()])).await;
            match counted { Ok(_)=>{tx.execute_unprepared("RELEASE SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;}, Err(_)=>{tx.execute_unprepared("ROLLBACK TO SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;} }
tx.execute_raw(stmt("INSERT INTO pharos_superagent.inbox(tenant,run,body) VALUES($1,$2,$3)",vec![a.tenant.clone().into(),run.clone().into(),w.message.into()])).await.map_err(|_|Error::Unavailable)?;
        tx.execute_raw(stmt("INSERT INTO pharos_superagent.message(tenant,run,body) VALUES($1,$2,$3)",vec![a.tenant.clone().into(),run.clone().into(),rig_user.into()])).await.map_err(|_|Error::Unavailable)?;
        tx.execute_raw(stmt("INSERT INTO pharos_superagent.delivery(tenant,subscription,version,delivery,digest,event,fingerprint,run) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",vec![a.tenant.clone().into(),w.subscription.into(),w.version.into(),w.delivery.into(),w.digest.into(),w.event.into(),fingerprint.into(),run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        Ok(Admission{run,duplicate:false})
    }
    // Both paths require future live checked authority within their transactions.
    async fn expire_ready(&self)->Result<u64> {
        let a=&self.authority;
        let tx=self.tx;
        let changed=tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='expired' WHERE tenant=$1 AND channel=$2 AND principal=$3 AND member=$4 AND agent=$5 AND model_ref=$6 AND config_revision=$7 AND status='ready' AND deadline_at<=clock_timestamp()",vec![a.tenant.clone().into(),a.channel.clone().into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        Ok(changed)
    }
    /// Unknown external work retains the active channel fence. Only the
    /// validated zero-call model turn can complete and release a run.
    async fn mark_unknown(&self,lease:&Epoch)->Result<()> {
        let a=&self.authority;let tx=self.tx;
        let held=tx.query_one_raw(stmt("SELECT epoch FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 AND active_run=$3 AND epoch=$4 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into(),lease.run.clone().into(),lease.epoch.into()])).await.map_err(|_|Error::Unavailable)?;
        if held.is_none(){return Err(Error::Conflict)}
        let changed=tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='unknown' WHERE tenant=$1 AND channel=$2 AND id=$3 AND principal=$4 AND member=$5 AND agent=$6 AND model_ref=$7 AND config_revision=$8 AND status='running'",vec![a.tenant.clone().into(),a.channel.clone().into(),lease.run.clone().into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed!=1{return Err(Error::Conflict)}Ok(())
    }
    /// A running lease whose deadline passed is terminated here. It is safe to
    /// release the channel only when no tool reached an external-effect state;
    /// an unknown or dispatched tool keeps the fence for reconciliation.
    async fn expire_overdue_active(&self)->Result<bool> {
        let a=&self.authority;let tx=self.tx;
        let channel=tx.query_one_raw(stmt("SELECT active_run,epoch FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        let Some(run):Option<String>=channel.try_get("","active_run").map_err(|_|Error::Unavailable)? else {return Ok(false)};
        let epoch:i64=channel.try_get("","epoch").map_err(|_|Error::Unavailable)?;
        let row=tx.query_one_raw(stmt("SELECT status,deadline_at<=clock_timestamp() AS overdue FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3 AND principal=$4 AND member=$5 AND agent=$6 AND model_ref=$7 AND config_revision=$8 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let status:String=row.try_get("","status").map_err(|_|Error::Unavailable)?;
        let overdue:bool=row.try_get("","overdue").map_err(|_|Error::Unavailable)?;
        if !matches!(status.as_str(),"running"|"modeling") || !overdue {return Ok(false)}
        let effect=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state IN ('unknown','dispatched') LIMIT 1",vec![a.tenant.clone().into(),run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if effect.is_some(){return Ok(false)}
        let changed=tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='expired' WHERE tenant=$1 AND channel=$2 AND id=$3 AND status IN ('running','modeling') AND deadline_at<=clock_timestamp()",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed!=1{return Err(Error::Conflict)}
        let released=tx.execute_raw(stmt("UPDATE pharos_superagent.channel SET active_run=NULL,epoch=epoch+1 WHERE tenant=$1 AND channel=$2 AND active_run=$3 AND epoch=$4",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into(),epoch.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if released!=1{return Err(Error::Conflict)}
        Ok(true)
    }
    /// A model turn failed without any external effect: terminate the run as
    /// `failed` and release the channel. A dispatched/unknown tool keeps the
    /// fence for reconciliation instead of claiming a terminal outcome.
    async fn fail_active(&self,lease:&Epoch)->Result<bool> {
        let a=&self.authority;let tx=self.tx;
        let channel=tx.query_one_raw(stmt("SELECT active_run,epoch FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        let Some(run):Option<String>=channel.try_get("","active_run").map_err(|_|Error::Unavailable)? else {return Ok(false)};
        let epoch:i64=channel.try_get("","epoch").map_err(|_|Error::Unavailable)?;
        if run!=lease.run||epoch!=lease.epoch{return Ok(false)}
        let row=tx.query_one_raw(stmt("SELECT status FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3 AND principal=$4 AND member=$5 AND agent=$6 AND model_ref=$7 AND config_revision=$8 FOR UPDATE",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let status:String=row.try_get("","status").map_err(|_|Error::Unavailable)?;
        if !matches!(status.as_str(),"running"|"modeling") {return Ok(false)}
        let effect=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state IN ('unknown','dispatched') LIMIT 1",vec![a.tenant.clone().into(),run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if effect.is_some(){return Ok(false)}
        let changed=tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='failed' WHERE tenant=$1 AND channel=$2 AND id=$3 AND status IN ('running','modeling')",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if changed!=1{return Err(Error::Conflict)}
        let released=tx.execute_raw(stmt("UPDATE pharos_superagent.channel SET active_run=NULL,epoch=epoch+1 WHERE tenant=$1 AND channel=$2 AND active_run=$3 AND epoch=$4",vec![a.tenant.clone().into(),a.channel.clone().into(),run.clone().into(),epoch.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if released!=1{return Err(Error::Conflict)}
        Ok(true)
    }
    async fn ready(&self,limit:u32)->Result<Vec<String>> {
        if !(1..=100).contains(&limit){return Err(Error::Invalid)} let a=&self.authority;
        let rows=self.tx.query_all_raw(stmt("SELECT id FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND principal=$3 AND member=$4 AND agent=$5 AND model_ref=$6 AND config_revision=$7 AND status='ready' AND deadline_at>clock_timestamp() ORDER BY created_at,id LIMIT $8",vec![a.tenant.clone().into(),a.channel.clone().into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into(),(limit as i64).into()])).await.map_err(|_|Error::Unavailable)?;
        rows.iter().map(|r|r.try_get("","id").map_err(|_|Error::Unavailable)).collect()
    }
    async fn acquire(&self,run:&str)->Result<Epoch> {
        if !valid_field(run,256){return Err(Error::Invalid)} let a=&self.authority;let tx=self.tx;
        let row=tx.query_one_raw(stmt("UPDATE pharos_superagent.channel SET epoch=epoch+1,active_run=$3 WHERE tenant=$1 AND channel=$2 AND active_run IS NULL AND EXISTS(SELECT 1 FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3 AND principal=$4 AND member=$5 AND agent=$6 AND model_ref=$7 AND config_revision=$8 AND status='ready' AND deadline_at>clock_timestamp()) RETURNING epoch",vec![a.tenant.clone().into(),a.channel.clone().into(),run.into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let epoch:i64=row.try_get("","epoch").map_err(|_|Error::Unavailable)?;
        if tx.execute_raw(stmt("UPDATE pharos_superagent.run SET status='running' WHERE tenant=$1 AND channel=$2 AND id=$3 AND principal=$4 AND member=$5 AND agent=$6 AND model_ref=$7 AND config_revision=$8 AND status='ready' AND deadline_at>clock_timestamp()",vec![a.tenant.clone().into(),a.channel.clone().into(),run.into(),a.principal.clone().into(),a.member.clone().into(),a.agent.clone().into(),a.model_ref.clone().into(),a.revision.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected()!=1{return Err(Error::Conflict)}
        Ok(Epoch{run:run.into(),epoch})
    }
}

// Each fixed entry consumes the checked transaction; scope cannot escape as an
// authorization capability and no external callback or raw SQL is accepted.
impl PgAgentTx<'_> {
    fn kernel(&self,scope:PgAgentScope)->Kernel<'_> {
        Kernel{tx:&self.tx,authority:CheckedAuthority{tenant:scope.tenant,channel:scope.channel,principal:scope.principal,member:scope.member,agent:scope.agent,model_ref:scope.model,revision:scope.revision.to_string()}}
    }
    pub(in crate::business) async fn wake(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,w:Wake<'_>)->Result<Admission> {
        let result=async {
            let scope=self.authorize(proof,channel,model,revision).await?;
            if w.config_revision!=revision.to_string(){return Err(Error::Conflict)}
            self.kernel(scope).admit(w).await
        }.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    /// Webhook admission: callers cannot name a subscription or its version.
    /// The channel's latest active subscription for this exact agent binding is
    /// resolved under the same locks the admission kernel takes, then the same
    /// bounded `admit` runs. A delivery therefore has exactly one durable run.
    pub(in crate::business) async fn wake_delivery(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,delivery:&str,digest:&str,event:&str,message:&str,source_kind:&str)->Result<Admission> {
        let result=async {
            let scope=self.authorize(proof,channel,model,revision).await?;
            let mut stored_cron_message: Option<String> = None;
            // A cron label is not authority: the host must have persisted the
            // exact routine slot claim (channel, routine, slot, payload digest).
            if source_kind=="cron" {
                let Some(rest)=delivery.strip_prefix("routine:") else {return Err(Error::Denied)};
                let Some((routine,slot))=rest.rsplit_once(':') else {return Err(Error::Denied)};
                let Ok(slot)=slot.parse::<i64>() else {return Err(Error::Denied)};
                if !valid_field(routine,256)||slot<=0{return Err(Error::Denied)}
                let claim=self.tx.query_one_raw(stmt("SELECT payload FROM pharos_webhooks.routine_claims WHERE tenant_id=$1 AND channel_id=$2 AND routine_id=$3 AND slot_ms=$4 AND digest=$5 AND state IN ('pending','admitted')",vec![scope.tenant.clone().into(),scope.channel.clone().into(),routine.into(),slot.into(),digest.into()])).await.map_err(|_|Error::Unavailable)?;
                let Some(claim)=claim else {return Err(Error::Denied)};
                // The stored payload is the authority, never caller content.
                stored_cron_message=Some(claim.try_get::<String>("","payload").map_err(|_|Error::Unavailable)?);
            }
            // A crash between admission and claim acknowledgement, or a
            // subscription rotation, must not create a second run for the same
            // host delivery. The delivery id is stable across subscriptions.
            if source_kind=="cron" {
                if let Some(prior)=self.tx.query_one_raw(stmt("SELECT run FROM pharos_superagent.delivery WHERE tenant=$1 AND delivery=$2 LIMIT 1",vec![scope.tenant.clone().into(),delivery.into()])).await.map_err(|_|Error::Unavailable)? {
                    let run:String=prior.try_get("","run").map_err(|_|Error::Unavailable)?;
                    return Ok(Admission{run,duplicate:true});
                }
            }
            let authority=&self.authority;
            let tx=&self.tx;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![authority.tenant.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.query_one_raw(stmt("SELECT channel FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![authority.tenant.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            let row=tx.query_one_raw(stmt("SELECT id,version,config_revision,max_steps,max_tools,budget_ms FROM pharos_superagent.subscription WHERE tenant=$1 AND channel=$2 AND principal=$3 AND member=$4 AND agent=$5 AND model_ref=$6 AND config_revision=$7 AND state='active' ORDER BY version DESC LIMIT 1",vec![scope.tenant.clone().into(),scope.channel.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let subscription:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;
            let version:i64=row.try_get("","version").map_err(|_|Error::Unavailable)?;
            let config_revision:String=row.try_get("","config_revision").map_err(|_|Error::Unavailable)?;
            let max_steps:i32=row.try_get("","max_steps").map_err(|_|Error::Unavailable)?;
            let max_tools:i32=row.try_get("","max_tools").map_err(|_|Error::Unavailable)?;
            let budget_ms:i64=row.try_get("","budget_ms").map_err(|_|Error::Unavailable)?;
            let message=stored_cron_message.as_deref().unwrap_or(message);
            self.kernel(scope).admit(Wake{subscription:&subscription,version,config_revision:&config_revision,delivery,digest,event,message,source_kind,max_steps,max_tools,budget_ms}).await
        }.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn ready_runs(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,limit:u32)->Result<Vec<String>> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).ready(limit).await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn acquire_run(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,run:&str)->Result<Epoch> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).acquire(run).await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn expire_runs(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64)->Result<u64> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).expire_ready().await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn fail_active(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,lease:&Epoch)->Result<bool> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).fail_active(lease).await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn expire_overdue_active(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64)->Result<bool> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).expire_overdue_active().await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    pub(in crate::business) async fn mark_unknown(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,lease:&Epoch)->Result<()> {
        let result=async {let scope=self.authorize(proof,channel,model,revision).await?;self.kernel(scope).mark_unknown(lease).await}.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }

}

pub(in crate::business) struct SubscriptionVersion<'a> {pub id:&'a str,pub version:i64,pub channel:&'a str,pub principal:&'a str,pub member:&'a str,pub agent:&'a str,pub model:&'a str,pub revision:i64,pub human_allow_members:bool,pub human_max_wait_seconds:u32,pub model_config_digest:&'a str,pub steps:i32,pub tools:i32,pub budget_ms:i64}
impl PgAgentAuthority {
    /// Requires the checked same-pool human session already retained in tenant;
    /// authorize and owner checks remain locked through the owned transaction.
    pub(in crate::business) async fn issue_subscription(&self,owner_actor:&Actor,v:SubscriptionVersion<'_>)->Result<()> {
        if self.tenant.session.is_none()||!valid_field(v.id,256)||!valid_field(v.channel,256)||v.version<=0||v.revision<=0||!(60..=604800).contains(&v.human_max_wait_seconds)||v.model_config_digest.len()!=64||!v.model_config_digest.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase())||!(1..=32).contains(&v.steps)||!(0..=64).contains(&v.tools)||!(1..=3_600_000).contains(&v.budget_ms){return Err(Error::Invalid)}
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,owner_actor).await?;
            let agent=tx.query_one_raw(stmt("SELECT c.agent_id FROM pharos_agents.credentials c JOIN pharos_agents.bindings b USING(tenant_id,agent_id) WHERE c.tenant_id=$1 AND c.agent_id=$2 AND c.principal_id=$3 AND c.membership_id=$4 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND b.channel_id=$5 AND b.model_ref=$6 AND b.config_revision=$7 AND b.active FOR SHARE OF c,b",vec![owner.tenant.clone().into(),v.agent.into(),v.principal.into(),v.member.into(),v.channel.into(),v.model.into(),v.revision.into()])).await.map_err(|_|Error::Unavailable)?;
            if agent.is_none(){return Err(Error::Denied)}
            owner.channel(tx,owner_actor,v.channel).await?;
            let own=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),v.channel.into(),owner_actor.principal.clone().into(),owner_actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if own.is_none(){return Err(Error::Denied)}
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![owner.tenant.clone().into(),v.channel.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.subscription_head(tenant,id) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![owner.tenant.clone().into(),v.id.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.subscription_head WHERE tenant=$1 AND id=$2 FOR UPDATE",vec![owner.tenant.clone().into(),v.id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.subscription(tenant,id,version,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,state,max_steps,max_tools,budget_ms,channel,principal,member,agent,model_ref) VALUES($1,$2,$3,$4,$5,$6,$7,'active',$8,$9,$10,$11,$12,$13,$14,$15)",vec![owner.tenant.clone().into(),v.id.into(),v.version.into(),v.revision.to_string().into(),v.model_config_digest.into(),v.human_allow_members.into(),(v.human_max_wait_seconds as i32).into(),v.steps.into(),v.tools.into(),v.budget_ms.into(),v.channel.into(),v.principal.into(),v.member.into(),v.agent.into(),v.model.into()])).await.map_err(|_|Error::Conflict)?;
            Ok(())
        })
    }
    pub(in crate::business) async fn revoke_subscription(&self,owner_actor:&Actor,id:&str,version:i64,channel:&str)->Result<()> {
        if self.tenant.session.is_none()||!valid_field(id,256)||!valid_field(channel,256)||version<=0{return Err(Error::Invalid)}
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,owner_actor).await?;owner.channel(tx,owner_actor,channel).await?;
            let own=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),owner_actor.principal.clone().into(),owner_actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if own.is_none(){return Err(Error::Denied)}
            let current=tx.query_one_raw(stmt("SELECT state FROM pharos_superagent.subscription WHERE tenant=$1 AND id=$2 AND version=$3 AND channel=$4 FOR UPDATE",vec![owner.tenant.clone().into(),id.into(),version.into(),channel.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let state:String=current.try_get("","state").map_err(|_|Error::Unavailable)?;
            if state=="revoked" {return Ok(())}
            if state!="active" {return Err(Error::Conflict)}
            let changed=tx.execute_raw(stmt("UPDATE pharos_superagent.subscription SET state='revoked' WHERE tenant=$1 AND id=$2 AND version=$3 AND channel=$4 AND state='active'",vec![owner.tenant.clone().into(),id.into(),version.into(),channel.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
            if changed!=1{return Err(Error::Conflict)} Ok(())
        })
    }
}

// An unknown external Node effect remains fenced until a real termination or
// downstream fencing proof exists. No fabricated terminal-proof constructor or
// rollback-as-success recovery API is exposed here.

// Requires PG Worker09 + AgentTx + coordinator catalog and same-pool identity.

pub(in crate::business) struct Dispatch<'a> {pub call_id:&'a str,pub thread:&'a str,pub node:&'a str,pub grant:&'a str,pub task_revision:i64,pub grant_revision:i64}
impl PgAgentTx<'_> {
    /// One checked transaction writes both the Worker command and its precise
    /// Coordinator provenance. Operation ID is generated only by the server.
    pub(in crate::business) async fn dispatch_task(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,lease:&Epoch,d:Dispatch<'_>)->Result<String> {
        let result=async {
            if ![d.call_id,d.thread,d.node,d.grant].iter().all(|s|valid(s))||d.task_revision<=0||d.grant_revision<=0||lease.epoch<=0{return Err(Error::Invalid)}
            let owner=&self.authority.tenant;
            // Discovery grants nothing: lock both identities in deterministic
            // order before taking credential/channel/grant locks.
            let discovered=self.tx.query_one_raw(stmt("SELECT owner_principal,owner_membership FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 AND node_id=$4",vec![proof.tenant.clone().into(),channel.into(),d.grant.into(),d.node.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let resource_owner=Actor{principal:discovered.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,membership:discovered.try_get("","owner_membership").map_err(|_|Error::Unavailable)?};
            let agent_actor=Actor{principal:proof.principal.clone(),membership:proof.member.clone()};
            owner.lock_discovered_members(&self.tx,None,&[agent_actor.clone(),resource_owner.clone()]).await?;
            // Lock Node credential before AgentTx takes channel locks, matching
            // Worker09; membership discovery above is rechecked under lock.
            let creds=self.tx.query_all_raw(stmt("SELECT digest FROM pharos_nodes.credentials WHERE tenant=$1 AND node_id=$2 AND principal=$3 AND membership_id=$4 AND NOT revoked LIMIT 2 FOR SHARE",vec![proof.tenant.clone().into(),d.node.into(),resource_owner.principal.clone().into(),resource_owner.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if creds.len()!=1{return Err(if creds.is_empty(){Error::Denied}else{Error::Conflict})}
            let scope=self.authorize(proof,channel,model,revision).await?;
            let owner=&self.authority.tenant;
            owner.channel(&self.tx,&resource_owner,channel).await?;
            let grant=self.tx.query_one_raw(stmt("SELECT g.revision,g.session_ref,g.project_ref FROM pharos_business.worker_grants g JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_identity.member i ON i.id=g.owner_membership AND i.\"userId\"=g.owner_principal AND i.\"organizationId\"=$5 WHERE g.tenant_id=$1 AND g.channel_id=$2 AND g.grant_id=$3 AND g.node_id=$4 AND g.owner_principal=$6 AND g.owner_membership=$7 AND g.enabled AND g.expires_at>clock_timestamp() AND m.active FOR SHARE OF g,m,i",vec![scope.tenant.clone().into(),channel.into(),d.grant.into(),d.node.into(),owner.org.clone().into(),resource_owner.principal.clone().into(),resource_owner.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let grant_revision:i64=grant.try_get("","revision").map_err(|_|Error::Unavailable)?;if grant_revision!=d.grant_revision{return Err(Error::Conflict)}
            let session:String=grant.try_get("","session_ref").map_err(|_|Error::Unavailable)?;let project:Option<String>=grant.try_get("","project_ref").map_err(|_|Error::Unavailable)?;
            // Revalidate the grant's directory-session binding at dispatch time.
            let published=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_directory.sessions WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 FOR SHARE",vec![scope.tenant.clone().into(),d.node.into(),session.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if published.is_none(){return Err(Error::Denied)}
            let active=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status='running' AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR UPDATE OF c,r",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),model.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?;if active.is_none(){return Err(Error::Conflict)}
            // Evaluate only after FOR UPDATE has acquired both run/channel locks.
            let live=self.tx.query_one_raw(stmt("SELECT deadline_at>clock_timestamp() AS live FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?.try_get::<bool>("","live").map_err(|_|Error::Unavailable)?;
            // A dispatched task is an external effect: only an owner-issued
            // direct consent naming this thread, or a channel-main message
            // authored by an active channel owner, may trigger it. Webhook and
            // cron sources have no owner consent here and are denied.
            let source_kind:String=self.tx.query_one_raw(stmt("SELECT source_kind FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?.try_get("","source_kind").map_err(|_|Error::Unavailable)?;
            let subscription=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.id=$2 AND s.state='active' AND s.channel=r.channel AND s.principal=r.principal AND s.member=r.member AND s.agent=r.agent AND s.model_ref=r.model_ref AND s.config_revision=r.config_revision AND s.model_config_digest=r.model_config_digest AND s.human_allow_members=r.human_allow_members AND s.human_max_wait_seconds=r.human_max_wait_seconds FOR SHARE OF s",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if subscription.is_none(){return Err(Error::Denied)}
            match source_kind.as_str() {
                "direct" => {
                    let consent=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.run_source x ON (x.tenant,x.channel,x.run)=(r.tenant,r.channel,r.id) JOIN pharos_superagent.source_intent i ON (i.tenant,i.channel,i.id)=(x.tenant,x.channel,x.intent) JOIN pharos_superagent.source_consent c ON (c.tenant,c.channel,c.id,c.version)=(i.tenant,i.channel,i.consent_id,i.consent_version) WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3 AND r.source_kind='direct' AND i.kind='direct' AND i.agent=r.agent AND c.agent=r.agent AND c.owner_principal=r.direct_owner AND c.owner_member=r.direct_member AND NOT c.revoked AND c.expires_at>clock_timestamp() AND 'dispatch_task'=ANY(c.actions) AND ($4=ANY(c.thread_ids) OR EXISTS(SELECT 1 FROM pharos_superagent.run_thread t WHERE t.tenant=r.tenant AND t.channel=r.channel AND t.run=r.id AND t.thread=$4)) FOR SHARE OF c",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),d.thread.into()])).await.map_err(|_|Error::Unavailable)?;
                    if consent.is_none(){return Err(Error::Denied)}
                }
                "channel_main" => {
                    let owner=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.run_source x ON (x.tenant,x.channel,x.run)=(r.tenant,r.channel,r.id) JOIN pharos_superagent.source_intent i ON (i.tenant,i.channel,i.id)=(x.tenant,x.channel,x.intent) JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(r.tenant,r.channel,i.actor_principal,i.actor_member) WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3 AND r.source_kind='channel_main' AND i.kind='channel_main' AND m.active AND m.role='owner' FOR SHARE OF m",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                    if owner.is_none(){return Err(Error::Denied)}
                }
                _ => return Err(Error::Denied),
            }
            if !live{return Err(Error::Conflict)}
            let request_fp=fingerprint(&["agent-dispatch-v1",&scope.tenant,channel,&lease.run,&lease.epoch.to_string(),d.call_id,d.thread,d.node,d.grant,&d.grant_revision.to_string(),&d.task_revision.to_string(),&scope.principal,&scope.member,&scope.agent,model,&revision.to_string()]);
            if let Some(old)=self.tx.query_one_raw(stmt("SELECT operation_id,request_fingerprint FROM pharos_superagent.node_effect_intent WHERE tenant=$1 AND run=$2 AND call_id=$3",vec![scope.tenant.clone().into(),lease.run.clone().into(),d.call_id.into()])).await.map_err(|_|Error::Unavailable)? {let old_fp:String=old.try_get("","request_fingerprint").map_err(|_|Error::Unavailable)?;if old_fp!=request_fp{return Err(Error::Conflict)}return old.try_get("","operation_id").map_err(|_|Error::Unavailable)}
            // The model turn already reserved the shared tools budget. Only
            // its persisted, validated dispatch call may produce this effect.
            let call=self.tx.query_one_raw(stmt("SELECT name,arguments,operation_id FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state='pending' FOR UPDATE",vec![scope.tenant.clone().into(),lease.run.clone().into(),d.call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let name:String=call.try_get("","name").map_err(|_|Error::Unavailable)?;let args:String=call.try_get("","arguments").map_err(|_|Error::Unavailable)?;let reserved_operation:String=call.try_get("","operation_id").map_err(|_|Error::Unavailable)?;
            let args:serde_json::Value=serde_json::from_str(&args).map_err(|_|Error::Invalid)?;
            let object=args.as_object().ok_or(Error::Invalid)?;
            if name!="dispatch_task"||object.len()!=4||args["threadId"].as_str()!=Some(d.thread)||args["nodeId"].as_str()!=Some(d.node)||args["grantId"].as_str()!=Some(d.grant)||args["revision"].as_i64()!=Some(d.task_revision){return Err(Error::Conflict)}
            let record_key=format!("sa-{}",fingerprint(&["agent-call",&scope.tenant,&lease.run,d.call_id]));
            let worker_fp=fingerprint(&["dispatch",&scope.tenant,channel,d.thread,d.node,d.grant,&d.task_revision.to_string()]);
            let operation=owner.dispatch_checked(&self.tx,CheckedDispatch{actor:&agent_actor,key:&record_key,fp:&worker_fp,ch:channel,thread:d.thread,node:d.node,grant:d.grant,expected:d.task_revision,grant_revision,session:session.clone(),project,operation:Some(reserved_operation)}).await?;
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.node_effect_intent(tenant,run,channel,run_epoch,call_id,request_fingerprint,operation_id,node_id,thread_id,grant_id,grant_revision,session_ref,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,'queued')",vec![scope.tenant.clone().into(),lease.run.clone().into(),channel.into(),lease.epoch.into(),d.call_id.into(),request_fp.into(),operation.clone().into(),d.node.into(),d.thread.into(),d.grant.into(),grant_revision.into(),session.into()])).await.map_err(|_|Error::Unavailable)?;
            let marked=self.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='dispatched' WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state='pending'",vec![scope.tenant.clone().into(),lease.run.clone().into(),d.call_id.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if marked!=1{return Err(Error::Conflict)}
            Ok(operation)
        }.await;
        match result {Ok(value)=>{self.commit().await?;Ok(value)},Err(error)=>{self.rollback().await?;Err(error)}}
    }
}

#[derive(Debug,PartialEq,Eq)]
pub(in crate::business) enum NodeSettlement { Pending,Unknown,Terminal{result_digest:String,review_required:bool} }
impl PgAgentTx<'_> {
    /// Resolves only the operation created by this run/call's durable intent;
    /// no caller-selected operation is accepted and no effect is repeated.
    pub(in crate::business) async fn settle_node_effect(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,lease:&Epoch,call_id:&str)->Result<NodeSettlement> {
        let result=async {
            if !valid(call_id)||lease.epoch<=0{return Err(Error::Invalid)}
            let scope=self.authorize(proof,channel,model,revision).await?;
            let active=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status IN ('running','unknown') AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR UPDATE OF c,r",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.into(),scope.member.into(),scope.agent.into(),model.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?;
            if active.is_none(){return Err(Error::Conflict)}
            let row=self.tx.query_one_raw(stmt("SELECT i.operation_id,i.node_id,i.thread_id,i.grant_id,i.grant_revision,i.session_ref,a.state,a.result,a.lease_epoch,t.state AS task_state,t.review_policy FROM pharos_superagent.node_effect_intent i JOIN pharos_business.worker_attempts a ON (a.tenant_id,a.operation_id,a.channel_id,a.node_id,a.thread_id,a.grant_id,a.grant_revision,a.session_ref)=(i.tenant,i.operation_id,i.channel,i.node_id,i.thread_id,i.grant_id,i.grant_revision,i.session_ref) JOIN pharos_business.tasks t ON (t.tenant_id,t.channel_id,t.thread_id)=(a.tenant_id,a.channel_id,a.thread_id) WHERE i.tenant=$1 AND i.channel=$2 AND i.run=$3 AND i.run_epoch=$4 AND i.call_id=$5 FOR UPDATE OF i FOR SHARE OF a,t",vec![scope.tenant.clone().into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let task:String=row.try_get("","task_state").map_err(|_|Error::Unavailable)?;let policy:String=row.try_get("","review_policy").map_err(|_|Error::Unavailable)?;let value:Option<String>=row.try_get("","result").map_err(|_|Error::Unavailable)?;let worker_epoch:i64=row.try_get("","lease_epoch").map_err(|_|Error::Unavailable)?;
            if matches!(state.as_str(),"queued"|"leased"|"started"){return Ok(NodeSettlement::Pending)}
            // A failed node attempt is a known negative outcome, not an
            // ambiguous effect: settle the tool with an error the model can see.
            let failure=state=="failed";
            if !failure&&state!="completed"{return Ok(NodeSettlement::Unknown)}
            if worker_epoch<=0{return Ok(NodeSettlement::Unknown)}
            let text=value.filter(|v|!v.is_empty()).unwrap_or_else(||"node dispatch failed".into());
            let review_required=if failure{false}else{match (policy.as_str(),task.as_str()){("required","awaiting_review")=>true,("none","completed")=>false,_=>return Ok(NodeSettlement::Unknown)}};
            let digest=format!("{:x}",Sha256::digest(text.as_bytes()));
            let changed=self.tx.execute_raw(stmt("UPDATE pharos_superagent.node_effect_intent SET state='terminal',worker_epoch=$5,result_digest=$6,review_required=$7 WHERE tenant=$1 AND run=$2 AND run_epoch=$3 AND call_id=$4 AND (state IN ('queued','unknown') OR (state='terminal' AND worker_epoch=$5 AND result_digest=$6 AND review_required=$7))",vec![scope.tenant.clone().into(),lease.run.clone().into(),lease.epoch.into(),call_id.into(),worker_epoch.into(),digest.clone().into(),review_required.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if changed!=1{return Err(Error::Conflict)}
            let tool=self.tx.query_one_raw(stmt("SELECT name,arguments,state,result_message,operation_id FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND call_id=$3 FOR UPDATE",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let name:String=tool.try_get("","name").map_err(|_|Error::Unavailable)?;let arguments:String=tool.try_get("","arguments").map_err(|_|Error::Unavailable)?;let state:String=tool.try_get("","state").map_err(|_|Error::Unavailable)?;let prior:Option<String>=tool.try_get("","result_message").map_err(|_|Error::Unavailable)?;
            if name!="dispatch_task"{return Err(Error::Conflict)}let op:String=row.try_get("","operation_id").map_err(|_|Error::Unavailable)?;let model_op:String=tool.try_get("","operation_id").map_err(|_|Error::Unavailable)?;if op!=model_op{return Err(Error::Conflict)}
            let call=crate::superagent::Call{id:call_id.into(),name,arguments};let receipt=if failure{serde_json::json!({"error":text}).to_string()}else{serde_json::json!({"operationId":op}).to_string()};
            let message=crate::superagent::rig_adapter::result_message(&call,&receipt).map_err(|_|Error::Conflict)?;
            if state=="terminal" {if prior.as_deref()!=Some(message.as_str()){return Err(Error::Conflict)}} else {
                if state!="dispatched"{return Err(Error::Conflict)}
                let updated=self.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='terminal',result_message=$4 WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state='dispatched'",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into(),message.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if updated!=1{return Err(Error::Conflict)}
            }
            Ok(NodeSettlement::Terminal{result_digest:digest,review_required})
        }.await;
        match result {Ok(value)=>{self.commit().await?;Ok(value)},Err(error)=>{self.rollback().await?;Err(error)}}
    }
}

impl PgAgentTx<'_> {
    /// Read-only recovery after an ambiguous commit: authorization is current,
    /// but a revoked execution grant does not erase a previously committed op.
    /// This does not dispatch or reconcile the external effect.
    pub(in crate::business) async fn recover_dispatch(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64,lease:&Epoch,d:Dispatch<'_>)->Result<Option<String>> {
        let result=async {
            if ![d.call_id,d.thread,d.node,d.grant].iter().all(|s|valid(s))||d.task_revision<=0||d.grant_revision<=0||lease.epoch<=0{return Err(Error::Invalid)}
            let scope=self.authorize(proof,channel,model,revision).await?;
            let expected=fingerprint(&["agent-dispatch-v1",&scope.tenant,channel,&lease.run,&lease.epoch.to_string(),d.call_id,d.thread,d.node,d.grant,&d.grant_revision.to_string(),&d.task_revision.to_string(),&scope.principal,&scope.member,&scope.agent,model,&revision.to_string()]);
            let row=self.tx.query_one_raw(stmt("SELECT i.operation_id,i.request_fingerprint FROM pharos_superagent.node_effect_intent i JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(i.tenant,i.channel,i.run) WHERE i.tenant=$1 AND i.channel=$2 AND i.run=$3 AND i.run_epoch=$4 AND i.call_id=$5 AND r.principal=$6 AND r.member=$7 AND r.agent=$8 AND r.model_ref=$9 AND r.config_revision=$10 FOR SHARE OF i,r",vec![scope.tenant.into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),d.call_id.into(),scope.principal.into(),scope.member.into(),scope.agent.into(),model.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?;
            let Some(row)=row else{return Ok(None)};
            let stored:String=row.try_get("","request_fingerprint").map_err(|_|Error::Unavailable)?;if stored!=expected{return Err(Error::Conflict)}
            Ok(Some(row.try_get("","operation_id").map_err(|_|Error::Unavailable)?))
        }.await;
        match result {Ok(v)=>{self.commit().await?;Ok(v)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
}

/// Outcome of a fixed persisted model call. A recovered operation is never
/// dispatched a second time, including after an ambiguous commit.
pub(in crate::business) enum NextDispatch { None, Dispatched, Recovered }
impl PgAgentTx<'_> {
    pub(in crate::business) async fn dispatch_next(self, proof: &PgAgentProof, channel: &str, model: &str, revision: i64, lease: &Epoch) -> Result<NextDispatch> {
        // Discovery is not authorization. The chosen call is checked again by
        // dispatch_task under the same transaction and all effect locks.
        let row = self.tx.query_one_raw(stmt("SELECT t.call_id,t.arguments,t.state,i.operation_id FROM pharos_superagent.model_tools t LEFT JOIN pharos_superagent.node_effect_intent i ON (i.tenant,i.run,i.call_id,i.operation_id)=(t.tenant,t.run,t.call_id,t.operation_id) WHERE t.tenant=$1 AND t.run=$2 AND t.state IN ('pending','dispatched') ORDER BY t.turn_id,t.ordinal LIMIT 1",vec![proof.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let Some(row)=row else { self.rollback().await?; return Ok(NextDispatch::None) };
        let call:String=row.try_get("","call_id").map_err(|_|Error::Unavailable)?;
        let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
        let operation:Option<String>=row.try_get("","operation_id").map_err(|_|Error::Unavailable)?;
        if state=="dispatched" {
            // Read-only recovery verifies the exact persisted run/call/op and
            // current Agent authorization, with no current grant dependency.
            let mut this=self;
            let result=async {
                let scope=this.authorize(proof,channel,model,revision).await?;
                let found=this.tx.query_one_raw(stmt("SELECT i.operation_id FROM pharos_superagent.node_effect_intent i JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(i.tenant,i.channel,i.run) JOIN pharos_superagent.model_tools t ON (t.tenant,t.run,t.call_id,t.operation_id)=(i.tenant,i.run,i.call_id,i.operation_id) WHERE i.tenant=$1 AND i.channel=$2 AND i.run=$3 AND i.run_epoch=$4 AND i.call_id=$5 AND r.principal=$6 AND r.member=$7 AND r.agent=$8 AND r.model_ref=$9 AND r.config_revision=$10 FOR SHARE OF i,r,t",vec![scope.tenant.into(),channel.into(),lease.run.clone().into(),lease.epoch.into(),call.into(),scope.principal.into(),scope.member.into(),scope.agent.into(),model.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
                let stored:String=found.try_get("","operation_id").map_err(|_|Error::Unavailable)?;
                if operation.as_deref()!=Some(stored.as_str()){return Err(Error::Conflict)}
                Ok(NextDispatch::Recovered)
            }.await;
            return match result {Ok(value)=>{this.commit().await?;Ok(value)},Err(error)=>{this.rollback().await?;Err(error)}};
        }
        if operation.is_some(){self.rollback().await?;return Err(Error::Conflict)}
        let arguments:String=row.try_get("","arguments").map_err(|_|Error::Unavailable)?;
        let value:serde_json::Value=serde_json::from_str(&arguments).map_err(|_|Error::Invalid)?;
        let object=value.as_object().ok_or(Error::Invalid)?;
        if object.len()!=4{return Err(Error::Invalid)}
        let thread=value["threadId"].as_str().ok_or(Error::Invalid)?.to_owned();
        let node=value["nodeId"].as_str().ok_or(Error::Invalid)?.to_owned();
        let grant=value["grantId"].as_str().ok_or(Error::Invalid)?.to_owned();
        let task_revision=value["revision"].as_i64().ok_or(Error::Invalid)?;
        // Discovery is rechecked against the locked grant by dispatch_task.
        let grant_revision:i64=self.tx.query_one_raw(stmt("SELECT revision FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 AND node_id=$4",vec![proof.tenant.clone().into(),channel.into(),grant.clone().into(),node.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?.try_get("","revision").map_err(|_|Error::Unavailable)?;
        self.dispatch_task(proof,channel,model,revision,lease,Dispatch{call_id:&call,thread:&thread,node:&node,grant:&grant,task_revision,grant_revision}).await?;
        Ok(NextDispatch::Dispatched)
    }
}
impl PgAgentTx<'_> {
    pub(in crate::business) async fn settle_next(self, proof:&PgAgentProof, channel:&str, model:&str, revision:i64, lease:&Epoch)->Result<Option<NodeSettlement>> {
        let row=self.tx.query_one_raw(stmt("SELECT call_id FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state='dispatched' ORDER BY turn_id,ordinal LIMIT 1",vec![proof.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let Some(row)=row else {self.rollback().await?;return Ok(None)};
        let call:String=row.try_get("","call_id").map_err(|_|Error::Unavailable)?;
        Ok(Some(self.settle_node_effect(proof,channel,model,revision,lease,&call).await?))
    }
}
impl PgAgentTx<'_> {
    pub(in crate::business) async fn active_run(mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64)->Result<Option<Epoch>> {
        let result=async {
            let scope=self.authorize(proof,channel,model,revision).await?;
            let row=self.tx.query_one_raw(stmt("SELECT r.id,c.epoch FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND r.principal=$3 AND r.member=$4 AND r.agent=$5 AND r.model_ref=$6 AND r.config_revision=$7 FOR SHARE OF c,r",vec![scope.tenant.into(),channel.into(),scope.principal.into(),scope.member.into(),scope.agent.into(),model.into(),revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?;
            row.map(|r|Ok(Epoch{run:r.try_get("","id").map_err(|_|Error::Unavailable)?,epoch:r.try_get("","epoch").map_err(|_|Error::Unavailable)?})).transpose()
        }.await;
        match result {Ok(value)=>{self.commit().await?;Ok(value)},Err(error)=>{self.rollback().await?;Err(error)}}
    }
}
