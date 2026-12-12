//! Unmounted child of business::store. Candidate; catalog and issuers remain gated.
use super::*;
#[cfg(test)]
tokio::task_local! { pub(super) static FIRST_ADMISSION_BARRIER: std::sync::Arc<tokio::sync::Barrier>; }


/// Opaque, transaction-bound result; no caller can construct the source actor.
pub(super) struct CheckedSource { tx:std::sync::Arc<()>, intent: String, actor: Actor, kind: String, message: Option<String>, consent: Option<(String,i64)> }
impl PgAgentTx<'_> {
    /// `intent` is only a lookup key: scope comes from the authenticated agent
    /// and the stored immutable record. Discovery is never authorization.
    pub(super) async fn authorize_with_source(&mut self, proof: &PgAgentProof, intent: &str) -> Result<(PgAgentScope, CheckedSource)> {
        if self.authorized || !valid(intent) || !std::sync::Arc::ptr_eq(&self.authority.binding,&proof.binding) || proof.tenant!=self.authority.tenant.tenant { return Err(Error::Denied) }
        self.authorized=true;
        let p=vec![proof.tenant.clone().into(),proof.channel.clone().into(),intent.into(),proof.agent.clone().into()];
        let discovered=self.tx.query_one_raw(stmt("SELECT actor_principal,actor_member FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND id=$3 AND agent=$4",p.clone())).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let actor=Actor{principal:discovered.try_get("","actor_principal").map_err(|_|Error::Unavailable)?,membership:discovered.try_get("","actor_member").map_err(|_|Error::Unavailable)?};
        let agent=Actor{principal:proof.principal.clone(),membership:proof.member.clone()};
        let owner=&self.authority.tenant;
        owner.lock_discovered_members(&self.tx,None,&[agent.clone(),actor.clone()]).await?;
        let tenant=self.tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![owner.tenant.clone().into(),owner.org.clone().into(),owner.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if tenant.is_none(){return Err(Error::Denied)}
        let credential=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND principal_id=$3 AND membership_id=$4 AND digest=$5 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.principal.clone().into(),proof.member.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if credential.is_none(){return Err(Error::Denied)}
        owner.channel(&self.tx,&agent,&proof.channel).await?;
        owner.channel(&self.tx,&actor,&proof.channel).await?;
        let binding=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.bindings WHERE tenant_id=$1 AND agent_id=$2 AND channel_id=$3 AND model_ref=$4 AND config_revision=$5 AND active FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.channel.clone().into(),proof.model.clone().into(),proof.revision.into()])).await.map_err(|_|Error::Unavailable)?;
        if binding.is_none(){return Err(Error::Denied)}
        let row=self.tx.query_one_raw(stmt("SELECT kind,actor_principal,actor_member,source_message,consent_id,consent_version FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND id=$3 AND agent=$4 FOR SHARE",p)).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let principal:String=row.try_get("","actor_principal").map_err(|_|Error::Unavailable)?;
        let member:String=row.try_get("","actor_member").map_err(|_|Error::Unavailable)?;
        if principal!=actor.principal || member!=actor.membership {return Err(Error::Denied)}
        let kind:String=row.try_get("","kind").map_err(|_|Error::Unavailable)?;
        let message:Option<String>=row.try_get("","source_message").map_err(|_|Error::Unavailable)?;
        let id:Option<String>=row.try_get("","consent_id").map_err(|_|Error::Unavailable)?;
        let version:Option<i64>=row.try_get("","consent_version").map_err(|_|Error::Unavailable)?;
        let consent=match kind.as_str() {
            "channel_main" => {
                let msg=message.as_ref().ok_or(Error::Denied)?;
                // Local origin requires a trusted immutable provenance record,
                // not the absence of a guest flag in the business message.
                let verified=self.tx.query_one_raw(stmt("SELECT m.message_id FROM pharos_business.messages m JOIN pharos_superagent.local_message_provenance p ON (p.tenant,p.channel,p.message)=(m.tenant_id,m.channel_id,m.message_id) WHERE m.tenant_id=$1 AND m.channel_id=$2 AND m.message_id=$3 AND m.thread_id IS NULL AND m.author_kind='human' AND m.author_actor_id=$4 AND m.author_principal=$4 AND m.author_membership=$5 AND p.principal=$4 AND p.member=$5 FOR SHARE OF m,p",vec![proof.tenant.clone().into(),proof.channel.clone().into(),msg.clone().into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                if verified.is_none(){return Err(Error::Denied)} None
            },
            "direct" => {
                let own=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![proof.tenant.clone().into(),proof.channel.clone().into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                if own.is_none(){return Err(Error::Denied)}
                let (id,version)=(id.ok_or(Error::Denied)?,version.ok_or(Error::Denied)?);
                let row=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.source_consent WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=$4 AND agent=$5 AND owner_principal=$6 AND owner_member=$7 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![proof.tenant.clone().into(),proof.channel.clone().into(),id.clone().into(),version.into(),proof.agent.clone().into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                if row.is_none(){return Err(Error::Denied)} Some((id,version))
            }, _=>return Err(Error::Denied),
        };
        // Re-evaluate the database clock after the consent row lock returned;
        // the original WHERE can have been evaluated before a lock wait.
        if let Some((id,version))=&consent {
            let live=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.source_consent WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=$4 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.channel.clone().into(),id.clone().into(),(*version).into()])).await.map_err(|_|Error::Unavailable)?;
            if live.is_none(){return Err(Error::Denied)}
        }
        // Expiry must still hold after every potentially blocking lock.
        let current=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if current.is_none(){return Err(Error::Denied)}
        self.validated=true;
        Ok((PgAgentScope{tenant:proof.tenant.clone(),principal:proof.principal.clone(),member:proof.member.clone(),agent:proof.agent.clone(),channel:proof.channel.clone(),model:proof.model.clone(),revision:proof.revision},CheckedSource{tx:self.source_tx.clone(),intent:intent.to_owned(),actor,kind,message,consent}))
    }
}
impl PgAgentTx<'_> {
    /// Called within the run insertion transaction, before commit.
    pub(super) async fn bind_source_to_run(&self,scope:&PgAgentScope,run:&str,intent:&str,source:&CheckedSource)->Result<()> {
        if !self.validated || !std::sync::Arc::ptr_eq(&self.source_tx,&source.tx) || !valid(run) || intent!=source.intent {return Err(Error::Denied)}
        let row=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.run WHERE tenant=$1 AND channel=$2 AND id=$3 AND agent=$4 AND principal=$5 AND member=$6 AND model_ref=$7 AND config_revision=$8 AND source_kind=$9 AND source_message_id IS NOT DISTINCT FROM $10 AND direct_owner IS NOT DISTINCT FROM $11 AND direct_member IS NOT DISTINCT FROM $12 FOR UPDATE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),run.into(),scope.agent.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.model.clone().into(),scope.revision.to_string().into(),source.kind.clone().into(),source.message.clone().into(),(if source.kind=="direct" {Some(source.actor.principal.clone())} else {None}).into(),(if source.kind=="direct" {Some(source.actor.membership.clone())} else {None}).into()])).await.map_err(|_|Error::Unavailable)?;
        if row.is_none(){return Err(Error::Denied)}
        self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.run_source(tenant,channel,run,intent) VALUES($1,$2,$3,$4)",vec![scope.tenant.clone().into(),scope.channel.clone().into(),run.into(),intent.into()])).await.map_err(|_|Error::Conflict)?;Ok(())
    }
    /// A checked current consent only covers the literal action and explicit
    /// thread, or a thread durably created by this same run.
    pub(super) async fn check_source_action(&self,scope:&PgAgentScope,run:&str,source:&CheckedSource,action:&str,thread:Option<&str>)->Result<()> {
        if !self.validated || !std::sync::Arc::ptr_eq(&self.source_tx,&source.tx) || !matches!((action,thread),("create_thread",None)|("publish_message",Some(_))|("create_task",Some(_))|("dispatch_task",Some(_))) {return Err(Error::Denied)}
        let (id,version)=source.consent.as_ref().ok_or(Error::Denied)?;
        let row=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.source_consent c JOIN pharos_superagent.run_source r ON (r.tenant,r.channel)= (c.tenant,c.channel) JOIN pharos_superagent.source_intent i ON (i.tenant,i.channel,i.id)=(r.tenant,r.channel,r.intent) WHERE r.tenant=$1 AND r.channel=$2 AND r.run=$3 AND i.consent_id=c.id AND i.consent_version=c.version AND c.id=$4 AND c.version=$5 AND c.agent=$6 AND c.owner_principal=$7 AND c.owner_member=$8 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND $9=ANY(c.actions) AND ($10::text IS NULL OR $10=ANY(c.thread_ids) OR EXISTS(SELECT 1 FROM pharos_superagent.run_thread t WHERE t.tenant=r.tenant AND t.channel=r.channel AND t.run=r.run AND t.thread=$10)) FOR SHARE OF c",vec![scope.tenant.clone().into(),scope.channel.clone().into(),run.into(),id.clone().into(),(*version).into(),scope.agent.clone().into(),source.actor.principal.clone().into(),source.actor.membership.clone().into(),action.into(),thread.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?;
        if row.is_none(){return Err(Error::Denied)} Ok(())
    }
}
impl PgAgentAuthority {
    /// Only an authority opened with the framework's same-pool human session
    /// can enter. `owner.authorize` binds the supplied actor to that session.
    /// The direct intent is created atomically with its consent version.
    pub(super) async fn issue_direct_source(&self,actor:&Actor,channel:&str,agent:&str,intent:&str,consent:&str,body:&str,actions:&[String],threads:&[String],ttl_seconds:i64)->Result<()> {
        if self.tenant.session.is_none() || ![channel,agent,intent,consent].iter().all(|s|valid(s)) || body.is_empty() || body.len()>16384 || !(1..=86400).contains(&ttl_seconds) || actions.len()>4 || threads.len()>32 || actions.iter().any(|a| !matches!(a.as_str(),"publish_message"|"create_task"|"create_thread"|"dispatch_task")) || threads.iter().any(|t|!valid(t)) {return Err(Error::Invalid)}
        let actions=serde_json::to_string(actions).map_err(|_|Error::Invalid)?;
        let threads=serde_json::to_string(threads).map_err(|_|Error::Invalid)?;
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,actor).await?;
            let credential=tx.query_one_raw(stmt("SELECT c.agent_id FROM pharos_agents.credentials c JOIN pharos_agents.bindings b USING(tenant_id,agent_id) WHERE c.tenant_id=$1 AND c.agent_id=$2 AND b.channel_id=$3 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND b.active FOR SHARE OF c,b",vec![owner.tenant.clone().into(),agent.into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            if credential.is_none(){return Err(Error::Denied)}
            owner.channel(tx,actor,channel).await?;
            let own=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if own.is_none(){return Err(Error::Denied)}
            let current=tx.query_one_raw(stmt("SELECT c.agent_id FROM pharos_agents.credentials c JOIN pharos_agents.bindings b USING(tenant_id,agent_id) WHERE c.tenant_id=$1 AND c.agent_id=$2 AND b.channel_id=$3 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND b.active",vec![owner.tenant.clone().into(),agent.into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;if current.is_none(){return Err(Error::Denied)}
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![owner.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.source_consent(tenant,channel,id,version,agent,owner_principal,owner_member,actions,thread_ids,expires_at) VALUES($1,$2,$3,1,$4,$5,$6,ARRAY(SELECT jsonb_array_elements_text($7::text::jsonb)),ARRAY(SELECT jsonb_array_elements_text($8::text::jsonb)),clock_timestamp()+($9::bigint * interval '1 second'))",vec![owner.tenant.clone().into(),channel.into(),consent.into(),agent.into(),actor.principal.clone().into(),actor.membership.clone().into(),actions.into(),threads.into(),ttl_seconds.into()])).await.map_err(|_|Error::Conflict)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.source_intent(tenant,channel,id,agent,kind,actor_principal,actor_member,consent_id,consent_version,direct_body) VALUES($1,$2,$3,$4,'direct',$5,$6,$7,1,$8)",vec![owner.tenant.clone().into(),channel.into(),intent.into(),agent.into(),actor.principal.clone().into(),actor.membership.clone().into(),consent.into(),body.into()])).await.map_err(|_|Error::Conflict)?;
            Ok(())
        })
    }
}
impl PgAgentAuthority {
    pub(super) async fn revoke_direct_source(&self,actor:&Actor,channel:&str,id:&str,version:i64)->Result<()> {
        if self.tenant.session.is_none() || !valid(channel) || !valid(id) || version<=0{return Err(Error::Invalid)}
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,actor).await?;owner.channel(tx,actor,channel).await?;
            let own=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if own.is_none(){return Err(Error::Denied)}
            let n=tx.execute_raw(stmt("UPDATE pharos_superagent.source_consent SET revoked=true WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=$4 AND owner_principal=$5 AND owner_member=$6 AND NOT revoked",vec![owner.tenant.clone().into(),channel.into(),id.into(),version.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
            if n!=1{return Err(Error::Denied)}Ok(())
        })
    }
}
impl PgAgentTx<'_> {
    /// Untrusted message ID only locates a persisted author. All authority is
    /// derived again under the sorted member and channel locks in this tx.
    pub(super) async fn admit_channel_main_source(&mut self,proof:&PgAgentProof,message:&str,intent:&str)->Result<(PgAgentScope,CheckedSource,String,bool)> {
        if self.authorized || !valid(message) || !valid(intent) || !std::sync::Arc::ptr_eq(&self.authority.binding,&proof.binding) || proof.tenant!=self.authority.tenant.tenant {return Err(Error::Denied)}
        let row=self.tx.query_one_raw(stmt("SELECT author_principal,author_membership FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL AND author_kind='human'",vec![proof.tenant.clone().into(),proof.channel.clone().into(),message.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let actor=Actor{principal:row.try_get("","author_principal").map_err(|_|Error::Unavailable)?,membership:row.try_get("","author_membership").map_err(|_|Error::Unavailable)?};
        let agent=Actor{principal:proof.principal.clone(),membership:proof.member.clone()};let owner=&self.authority.tenant;
        owner.lock_discovered_members(&self.tx,None,&[agent.clone(),actor.clone()]).await?;
        let row=self.tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![owner.tenant.clone().into(),owner.org.clone().into(),owner.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;if row.is_none(){return Err(Error::Denied)}
        let credential=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND principal_id=$3 AND membership_id=$4 AND digest=$5 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.principal.clone().into(),proof.member.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;if credential.is_none(){return Err(Error::Denied)}
        owner.channel(&self.tx,&agent,&proof.channel).await?;owner.channel(&self.tx,&actor,&proof.channel).await?;
        let binding=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.bindings WHERE tenant_id=$1 AND agent_id=$2 AND channel_id=$3 AND model_ref=$4 AND config_revision=$5 AND active FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.channel.clone().into(),proof.model.clone().into(),proof.revision.into()])).await.map_err(|_|Error::Unavailable)?;if binding.is_none(){return Err(Error::Denied)}
        self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![proof.tenant.clone().into(),proof.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        // Tenant and channel locks serialize first admission. Re-read after
        // those locks, because the pre-lock discovery may have seen no row.
        let old=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND agent=$3 AND kind='channel_main' AND source_message=$4",vec![proof.tenant.clone().into(),proof.channel.clone().into(),proof.agent.clone().into(),message.into()])).await.map_err(|_|Error::Unavailable)?;
        let (actual,replay)=if let Some(row)=old {(row.try_get::<String>("","id").map_err(|_|Error::Unavailable)?,true)} else {
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.source_intent(tenant,channel,id,agent,kind,actor_principal,actor_member,source_message) VALUES($1,$2,$3,$4,'channel_main',$5,$6,$7)",vec![proof.tenant.clone().into(),proof.channel.clone().into(),intent.into(),proof.agent.clone().into(),actor.principal.into(),actor.membership.into(),message.into()])).await.map_err(|_|Error::Conflict)?;
            (intent.to_owned(),false)
        };
        let (scope,source)=self.authorize_with_source(proof,&actual).await?;
        Ok((scope,source,actual,replay))
    }
}
impl PgAgentTx<'_> {
    /// The only user content comes from the checked, persisted channel message.
    /// All run and source writes commit together; conflicts are not retried.
    pub(super) async fn enqueue_channel_main(mut self,proof:&PgAgentProof,message:&str,subscription:&str,version:i64)->Result<String> {
        let result=async {
            if !valid(subscription)||version<=0{return Err(Error::Invalid)}
            let old=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND agent=$3 AND kind='channel_main' AND source_message=$4",vec![proof.tenant.clone().into(),proof.channel.clone().into(),proof.agent.clone().into(),message.into()])).await.map_err(|_|Error::Unavailable)?;
            // Test-only rendezvous after both reads; production has no hook.
            #[cfg(test)]
            if old.is_none() {
                if let Ok(barrier)=FIRST_ADMISSION_BARRIER.try_with(std::clone::Clone::clone) {barrier.wait().await;}
            }
            let (scope,source,intent,replay)=match old {
                Some(row)=>{let id:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;let (scope,source)=self.authorize_with_source(proof,&id).await?;(scope,source,id,true)},
                None=>self.admit_channel_main_source(proof,message,&uuid::Uuid::new_v4().to_string()).await?,
            };
            let row=self.tx.query_one_raw(stmt("SELECT channel FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![scope.tenant.clone().into(),scope.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;let _:String=row.try_get("","channel").map_err(|_|Error::Unavailable)?;
            self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.subscription_head WHERE tenant=$1 AND id=$2 FOR UPDATE",vec![scope.tenant.clone().into(),subscription.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let sub=self.tx.query_one_raw(stmt("SELECT model_config_digest,human_allow_members,human_max_wait_seconds,max_steps,max_tools,budget_ms FROM pharos_superagent.subscription WHERE tenant=$1 AND id=$2 AND version=$3 AND channel=$4 AND principal=$5 AND member=$6 AND agent=$7 AND model_ref=$8 AND config_revision=$9 AND state='active' FOR UPDATE",vec![scope.tenant.clone().into(),subscription.into(),version.into(),scope.channel.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let current=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;if current.is_none(){return Err(Error::Denied)}
            let digest:String=sub.try_get("","model_config_digest").map_err(|_|Error::Unavailable)?;let allow:bool=sub.try_get("","human_allow_members").map_err(|_|Error::Unavailable)?;let wait:i32=sub.try_get("","human_max_wait_seconds").map_err(|_|Error::Unavailable)?;let steps:i32=sub.try_get("","max_steps").map_err(|_|Error::Unavailable)?;let tools:i32=sub.try_get("","max_tools").map_err(|_|Error::Unavailable)?;let budget:i64=sub.try_get("","budget_ms").map_err(|_|Error::Unavailable)?;
            if replay {
                let prior=self.tx.query_one_raw(stmt("SELECT r.id FROM pharos_superagent.run_source x JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(x.tenant,x.channel,x.run) WHERE x.tenant=$1 AND x.channel=$2 AND x.intent=$3 AND r.subscription_id=$4 AND r.subscription_version=$5 AND r.agent=$6 AND r.source_kind='channel_main' AND r.source_message_id=$7",vec![scope.tenant.clone().into(),scope.channel.clone().into(),intent.clone().into(),subscription.into(),version.into(),scope.agent.clone().into(),message.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
                return prior.try_get("","id").map_err(|_|Error::Unavailable);
            }
            let body=self.tx.query_one_raw(stmt("SELECT body FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL FOR SHARE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),message.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;let body:String=body.try_get("","body").map_err(|_|Error::Unavailable)?;
            if body.is_empty()||body.len()>16384||!(1..=32).contains(&steps)||!(0..=64).contains(&tools)||!(1..=3_600_000).contains(&budget){return Err(Error::Invalid)}
            let rig=crate::superagent::rig_adapter::user_message(&body).map_err(|_|Error::Invalid)?;let run=uuid::Uuid::new_v4().to_string();
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.run(tenant,id,channel,subscription_id,subscription_version,principal,member,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,source_kind,source_message_id,status,max_steps,max_tools,budget_ms,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$16,$17,'channel_main',$12,'ready',$13,$14,$15,clock_timestamp()+($15::bigint*interval '1 millisecond'))",vec![scope.tenant.clone().into(),run.clone().into(),scope.channel.clone().into(),subscription.into(),version.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into(),digest.into(),message.into(),steps.into(),tools.into(),budget.into(),allow.into(),wait.into()])).await.map_err(|_|Error::Unavailable)?;

            self.tx.execute_unprepared("SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;
            let counted=self.tx.execute_raw(stmt("INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) VALUES($1,(EXTRACT(YEAR FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int*12 + EXTRACT(MONTH FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int - 1),1,0,0,0) ON CONFLICT(tenant_id,month) DO UPDATE SET runs=pharos_model_keys.usage.runs+1",vec![scope.tenant.clone().into()])).await;
            match counted { Ok(_)=>{self.tx.execute_unprepared("RELEASE SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;}, Err(_)=>{self.tx.execute_unprepared("ROLLBACK TO SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;} }
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.inbox(tenant,run,body) VALUES($1,$2,$3)",vec![scope.tenant.clone().into(),run.clone().into(),body.into()])).await.map_err(|_|Error::Unavailable)?;
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.message(tenant,run,body) VALUES($1,$2,$3)",vec![scope.tenant.clone().into(),run.clone().into(),rig.into()])).await.map_err(|_|Error::Unavailable)?;
            self.bind_source_to_run(&scope,&run,&intent,&source).await?;Ok(run)
        }.await;
        match result {Ok(run)=>{self.commit().await?;Ok(run)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
    /// Called only after typed_create_thread succeeded, in that same effect tx.
    async fn bind_created_thread(&self,scope:&PgAgentScope,run:&str,source:&CheckedSource,thread:&str)->Result<()> {
        if !self.validated || !std::sync::Arc::ptr_eq(&self.source_tx,&source.tx) || !valid(run)||!valid(thread){return Err(Error::Denied)}
        self.check_source_action(scope,run,source,"create_thread",None).await?;
        let row=self.tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;if row.is_none(){return Err(Error::Denied)}
        self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.run_thread(tenant,channel,run,thread) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",vec![scope.tenant.clone().into(),scope.channel.clone().into(),run.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;Ok(())
    }
}
impl PgAgentTx<'_> {
    /// Direct content is the immutable owner-issued intent, not Agent input.
    pub(super) async fn enqueue_direct_source(mut self,proof:&PgAgentProof,intent:&str,subscription:&str,version:i64)->Result<String> {
        let result=async {
            if !valid(subscription)||version<=0{return Err(Error::Invalid)}
            let (scope,source)=self.authorize_with_source(proof,intent).await?;
            if source.kind!="direct" {return Err(Error::Denied)}
            self.tx.query_one_raw(stmt("SELECT channel FROM pharos_superagent.channel WHERE tenant=$1 AND channel=$2 FOR UPDATE",vec![scope.tenant.clone().into(),scope.channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.subscription_head WHERE tenant=$1 AND id=$2 FOR UPDATE",vec![scope.tenant.clone().into(),subscription.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let sub=self.tx.query_one_raw(stmt("SELECT model_config_digest,human_allow_members,human_max_wait_seconds,max_steps,max_tools,budget_ms FROM pharos_superagent.subscription WHERE tenant=$1 AND id=$2 AND version=$3 AND channel=$4 AND principal=$5 AND member=$6 AND agent=$7 AND model_ref=$8 AND config_revision=$9 AND state='active' FOR UPDATE",vec![scope.tenant.clone().into(),subscription.into(),version.into(),scope.channel.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let current=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;if current.is_none(){return Err(Error::Denied)}
            let digest:String=sub.try_get("","model_config_digest").map_err(|_|Error::Unavailable)?;let allow:bool=sub.try_get("","human_allow_members").map_err(|_|Error::Unavailable)?;let wait:i32=sub.try_get("","human_max_wait_seconds").map_err(|_|Error::Unavailable)?;let steps:i32=sub.try_get("","max_steps").map_err(|_|Error::Unavailable)?;let tools:i32=sub.try_get("","max_tools").map_err(|_|Error::Unavailable)?;let budget:i64=sub.try_get("","budget_ms").map_err(|_|Error::Unavailable)?;
            if !(1..=32).contains(&steps)||!(0..=64).contains(&tools)||!(1..=3_600_000).contains(&budget){return Err(Error::Invalid)}
            let (consent,consent_version)=source.consent.as_ref().ok_or(Error::Denied)?;
            let row=self.tx.query_one_raw(stmt("SELECT i.direct_body, jsonb_build_object('channelId',c.channel,'actions',c.actions,'threadIds',c.thread_ids,'consentId',c.id,'version',c.version)::text AS snapshot FROM pharos_superagent.source_intent i JOIN pharos_superagent.source_consent c ON (c.tenant,c.channel,c.id,c.version)=(i.tenant,i.channel,i.consent_id,i.consent_version) WHERE i.tenant=$1 AND i.channel=$2 AND i.id=$3 AND i.agent=$4 AND c.id=$5 AND c.version=$6 AND NOT c.revoked AND c.expires_at>clock_timestamp() FOR SHARE OF i,c",vec![scope.tenant.clone().into(),scope.channel.clone().into(),intent.into(),scope.agent.clone().into(),consent.clone().into(),(*consent_version).into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let body:String=row.try_get("","direct_body").map_err(|_|Error::Unavailable)?;let snapshot:String=row.try_get("","snapshot").map_err(|_|Error::Unavailable)?;
            if let Some(prior)=self.tx.query_one_raw(stmt("SELECT r.id,r.subscription_id,r.subscription_version FROM pharos_superagent.run_source x JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(x.tenant,x.channel,x.run) WHERE x.tenant=$1 AND x.channel=$2 AND x.intent=$3",vec![scope.tenant.clone().into(),scope.channel.clone().into(),intent.into()])).await.map_err(|_|Error::Unavailable)? {
                let old_subscription:String=prior.try_get("","subscription_id").map_err(|_|Error::Unavailable)?;let old_version:i64=prior.try_get("","subscription_version").map_err(|_|Error::Unavailable)?;
                if old_subscription!=subscription || old_version!=version{return Err(Error::Conflict)}
                return prior.try_get("","id").map_err(|_|Error::Unavailable)
            }
            let rig=crate::superagent::rig_adapter::user_message(&body).map_err(|_|Error::Invalid)?;let run=uuid::Uuid::new_v4().to_string();
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.run(tenant,id,channel,subscription_id,subscription_version,principal,member,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,source_kind,direct_owner,direct_member,direct_consent,status,max_steps,max_tools,budget_ms,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$18,$19,'direct',$12,$13,$14::text::jsonb,'ready',$15,$16,$17,clock_timestamp()+($17::bigint*interval '1 millisecond'))",vec![scope.tenant.clone().into(),run.clone().into(),scope.channel.clone().into(),subscription.into(),version.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into(),digest.into(),source.actor.principal.clone().into(),source.actor.membership.clone().into(),snapshot.into(),steps.into(),tools.into(),budget.into(),allow.into(),wait.into()])).await.map_err(|_|Error::Unavailable)?;

            self.tx.execute_unprepared("SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;
            let counted=self.tx.execute_raw(stmt("INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) VALUES($1,(EXTRACT(YEAR FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int*12 + EXTRACT(MONTH FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int - 1),1,0,0,0) ON CONFLICT(tenant_id,month) DO UPDATE SET runs=pharos_model_keys.usage.runs+1",vec![scope.tenant.clone().into()])).await;
            match counted { Ok(_)=>{self.tx.execute_unprepared("RELEASE SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;}, Err(_)=>{self.tx.execute_unprepared("ROLLBACK TO SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;} }
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.inbox(tenant,run,body) VALUES($1,$2,$3)",vec![scope.tenant.clone().into(),run.clone().into(),body.into()])).await.map_err(|_|Error::Unavailable)?;
            self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.message(tenant,run,body) VALUES($1,$2,$3)",vec![scope.tenant.clone().into(),run.clone().into(),rig.into()])).await.map_err(|_|Error::Unavailable)?;
            self.bind_source_to_run(&scope,&run,intent,&source).await?;Ok(run)
        }.await;
        match result {Ok(run)=>{self.commit().await?;Ok(run)},Err(e)=>{self.rollback().await?;Err(e)}}
    }
}

impl PgAgentTx<'_> {
    /// The business thread and source binding share the checked effect tx.
    pub(super) async fn create_bound_thread(&self,scope:&PgAgentScope,run:&str,source:&CheckedSource,operation:&str,title:&str)->Result<String> {
        if !valid(operation)||!valid(title){return Err(Error::Invalid)}
        self.check_source_action(scope,run,source,"create_thread",None).await?;
        let actor=Actor{principal:scope.principal.clone(),membership:scope.member.clone()};
        let id=self.authority.tenant.create_thread_checked(&self.tx,&actor,&scope.channel,title,operation).await?;
        self.bind_created_thread(scope,run,source,&id).await?;Ok(id)
    }
}
impl PgAgentTx<'_> {
    /// Rebind the discovered source to the locked run; the lookup before
    /// authorization is not itself evidence. Requires the same transaction.
    pub(super) async fn check_persisted_source(&self,scope:&PgAgentScope,run:&str,source:&CheckedSource)->Result<()> {
        if !self.validated || !std::sync::Arc::ptr_eq(&self.source_tx,&source.tx){return Err(Error::Denied)}
        let row=self.tx.query_one_raw(stmt("SELECT r.id FROM pharos_superagent.run r JOIN pharos_superagent.run_source x ON (x.tenant,x.channel,x.run)=(r.tenant,r.channel,r.id) JOIN pharos_superagent.source_intent i ON (i.tenant,i.channel,i.id)=(x.tenant,x.channel,x.intent) WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3 AND x.intent=$4 AND i.agent=$5 AND i.kind=$6 AND i.actor_principal=$7 AND i.actor_member=$8 AND r.source_kind=i.kind AND r.source_message_id IS NOT DISTINCT FROM i.source_message AND ((i.kind='channel_main' AND r.direct_owner IS NULL AND r.direct_member IS NULL AND r.direct_consent IS NULL) OR (i.kind='direct' AND r.direct_owner=i.actor_principal AND r.direct_member=i.actor_member AND r.direct_consent->>'consentId'=i.consent_id AND r.direct_consent->>'version'=i.consent_version::text)) FOR SHARE OF i,x",vec![scope.tenant.clone().into(),scope.channel.clone().into(),run.into(),source.intent.clone().into(),scope.agent.clone().into(),source.kind.clone().into(),source.actor.principal.clone().into(),source.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if row.is_none(){return Err(Error::Denied)}
        if let Some((id,version))=&source.consent {
            let current=self.tx.query_one_raw(stmt("SELECT id FROM pharos_superagent.source_consent WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=$4 AND agent=$5 AND owner_principal=$6 AND owner_member=$7 AND NOT revoked AND expires_at>clock_timestamp()",vec![scope.tenant.clone().into(),scope.channel.clone().into(),id.clone().into(),(*version).into(),scope.agent.clone().into(),source.actor.principal.clone().into(),source.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if current.is_none(){return Err(Error::Denied)}
        }
        Ok(())
    }
}
impl PgAgentAuthority {
    /// The owner session is same-pool and is rechecked inside the transaction.
    /// Grant and revoke use the same lock order as effect authorization.
    pub(super) async fn set_channel_post(&self,actor:&Actor,channel:&str,agent:&str,enabled:bool)->Result<()> {
        if self.tenant.session.is_none() || !valid(channel) || !valid(agent){return Err(Error::Invalid)}
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,actor).await?;
            let credential=tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![owner.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
            if credential.is_none(){return Err(Error::Denied)}
            owner.channel(tx,actor,channel).await?;
            let channel_owner=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if channel_owner.is_none(){return Err(Error::Denied)}
            let n=tx.execute_raw(stmt("UPDATE pharos_agents.bindings SET channel_post=$4 WHERE tenant_id=$1 AND agent_id=$2 AND channel_id=$3 AND active",vec![owner.tenant.clone().into(),agent.into(),channel.into(),enabled.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
            if n!=1{return Err(Error::Denied)}
            let current=tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND NOT revoked AND expires_at>clock_timestamp()",vec![owner.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
            if current.is_none(){return Err(Error::Denied)}Ok(())
        })
    }
}
