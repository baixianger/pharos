//! Unmounted candidate. Requires the reviewed same-transaction coordinator waiting seam.
//! Never accept caller-selected actor, SQL, pool, policy or source as authorization.
use super::*;
use super::superagent_adapter::Epoch;
use crate::superagent::{human_input, Call, Scope};
use pharos_chat::human_requests::{Spec, Answer, validation};
use serde_json::Value;

impl PgAgentTx<'_> {
    /// Policy is read from the locked owner-issued subscription and run snapshot.
    /// This entry is only for a previously persisted, uniquely identified model call.
    pub(super) async fn request_human(mut self, proof:&PgAgentProof, lease:&Epoch, call_id:&str)->Result<String> {
        let (scope,_source)=self.authorize_checked_run(proof,lease).await?;
        human_guard_from_agent(&self.tx,&self.authority.tenant).await?;
        let policy=self.human_policy(&scope,lease).await?;
        let tool=self.lock_persisted_fixed_tool(&scope,lease,call_id).await?;
        if tool.name!="request_human_input" || tool.terminal.is_some(){return Err(Error::Conflict)}
        let persisted=self.tx.query_one_raw(stmt("SELECT id,intent::text AS intent FROM pharos_human.requests WHERE tenant=$1 AND operation_id=$2 FOR SHARE",vec![scope.tenant.clone().into(),tool.operation.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let source_scope=Scope{tenant:scope.tenant.clone(),channel:scope.channel.clone(),principal:scope.principal.clone(),member_instance:scope.member.clone(),model_ref:scope.model.clone(),agent:scope.agent.clone()};
        let call=Call{id:tool.call_id.clone(),name:tool.name.clone(),arguments:tool.arguments.clone()};
        if let Some(row)=persisted {
            let id:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;
            let raw:String=row.try_get("","intent").map_err(|_|Error::Unavailable)?;
            let intent:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
            if !human_input::verify(&source_scope,&lease.run,&tool.operation,&call,policy,&intent){return Err(Error::Conflict)}
            let _=id;
            // A request cannot coexist with an unknown tool after one atomic commit.
            // Recovery must use the checked waiting seam, not recreate it.
            return Err(Error::Conflict)
        }
        let clock=self.tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now_seconds, floor(extract(epoch FROM (deadline_at-clock_timestamp()))*1000)::bigint AS remaining FROM pharos_superagent.run WHERE tenant=$1 AND id=$2",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let now:i64=clock.try_get("","now_seconds").map_err(|_|Error::Unavailable)?;let remaining:i64=clock.try_get("","remaining").map_err(|_|Error::Unavailable)?;
        let intent=human_input::prepare(&source_scope,&lease.run,&tool.operation,&call,policy,remaining,now).map_err(|_|Error::Invalid)?;
        let spec:Spec=serde_json::from_value(intent["spec"].clone()).map_err(|_|Error::Invalid)?;
        if !validation::valid_spec(&spec){return Err(Error::Invalid)}
        let thread=intent["threadId"].as_str().ok_or(Error::Invalid)?;
        let hash=intent["source"]["hash"].as_str().ok_or(Error::Invalid)?;
        let expires=spec.expires_at.ok_or(Error::Invalid)?;
        let active=self.tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND status='open' FOR SHARE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
        if active.is_none(){return Err(Error::Denied)}
        let id=uuid::Uuid::new_v4().to_string();
        self.tx.execute_raw(stmt("INSERT INTO pharos_human.requests(tenant,channel,thread,id,creator_principal,creator_membership,creator_agent,run_id,operation_id,call_id,source_hash,intent,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12::jsonb,$13)",vec![scope.tenant.clone().into(),scope.channel.clone().into(),thread.into(),id.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),lease.run.clone().into(),tool.operation.clone().into(),tool.call_id.clone().into(),hash.into(),intent.to_string().into(),expires.into()])).await.map_err(|_|Error::Unavailable)?;
        self.tx.execute_raw(stmt("INSERT INTO pharos_human.outbox(tenant,request_id,event_kind,run_id,operation_id,source_hash) VALUES($1,$2,'request_created',$3,$4,$5)",vec![scope.tenant.clone().into(),id.clone().into(),lease.run.clone().into(),tool.operation.clone().into(),hash.into()])).await.map_err(|_|Error::Unavailable)?;
        // The coordinator seam checks the locked request/source and atomically
        // moves both tool and run to their waiting states without extending budget.
        self.mark_waiting_human(&scope,lease,&tool).await?;
        self.commit().await?;Ok(id)
    }
}

// Lock all relations until commit: DDL cannot invalidate a successful physical check.
async fn human_catalog_guard(tx:&DatabaseTransaction,binding:&(String,String,String,String))->Result<()> {
    tx.execute_unprepared("LOCK TABLE pharos_human.manifest, pharos_human.requests, pharos_human.views, pharos_human.decisions, pharos_human.outbox IN ACCESS SHARE MODE").await.map_err(|_|Error::Unavailable)?;
    crate::business::human_catalog::validate(tx,&binding.1,&binding.2).await?;
    crate::business::human_catalog::validate_manifest(tx,&binding.1,&binding.2,&binding.0,&binding.3).await
}

fn human_binding_matches(binding:&(String,String,String,String),nonce:&str,database:&str,role:&str)->bool {
    binding.3==nonce && binding.0==database && binding.2==role
}

// The authority was opened on this checked pool. Recheck its nonce and exact
// Business manifest in the effect transaction before trusting Human metadata.
pub(super) async fn human_guard_from_agent(tx:&DatabaseTransaction,tenant:&CheckedTenant)->Result<()> {
    tx.execute_unprepared("LOCK TABLE pharos_business.manifest IN ACCESS SHARE MODE").await.map_err(|_|Error::Unavailable)?;
    let rows=tx.query_all_raw(stmt("SELECT identity_database,owner_role,app_role,identity_nonce::text AS nonce,current_database()::text AS current_database,current_user::text AS current_role FROM pharos_business.manifest",vec![])).await.map_err(|_|Error::Unavailable)?;
    if rows.len()!=1{return Err(Error::Unavailable)}
    let r=&rows[0]; let binding:(String,String,String,String)=(r.try_get("","identity_database").map_err(|_|Error::Unavailable)?,r.try_get("","owner_role").map_err(|_|Error::Unavailable)?,r.try_get("","app_role").map_err(|_|Error::Unavailable)?,r.try_get("","nonce").map_err(|_|Error::Unavailable)?);
    let database:String=r.try_get("","current_database").map_err(|_|Error::Unavailable)?; let role:String=r.try_get("","current_role").map_err(|_|Error::Unavailable)?;
    if !human_binding_matches(&binding,&tenant.nonce,&database,&role) {return Err(Error::Unavailable)}
    human_catalog_guard(tx,&binding).await
}

impl CheckedTenant {
    /// Read only coordinator requests visible to this current human session.
    pub(in crate::business) async fn human_list(&self, actor:&Actor, binding:&(String,String,String,String), channel:&str)->Result<Vec<pharos_chat::human_requests::Request>> {
        use pharos_chat::human_requests::Request;
        if self.session.is_none() || !valid(channel) {return Err(Error::Denied)}
        with_tx!(self,tx,{
            self.authorize(tx,actor).await?; self.channel(tx,actor,channel).await?;
            human_catalog_guard(tx,binding).await?;
            let role:String=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?.try_get("","role").map_err(|_|Error::Unavailable)?;
            let rows=tx.query_all_raw(stmt("SELECT h.id,h.channel,h.thread,h.intent::text AS intent,h.revision,h.state,h.run_id,h.operation_id,h.source_hash,h.expires_at>extract(epoch FROM clock_timestamp()) AS live FROM pharos_human.requests h JOIN pharos_business.threads t ON (t.tenant_id,t.channel_id,t.thread_id)=(h.tenant,h.channel,h.thread) WHERE h.tenant=$1 AND h.channel=$2 AND t.status='open' ORDER BY h.id LIMIT 101 FOR SHARE OF h,t",vec![self.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()>100{return Err(Error::Unavailable)}
            let mut output=Vec::new();
            for row in rows {
                let intent:Value=serde_json::from_str(&row.try_get::<String>("","intent").map_err(|_|Error::Unavailable)?).map_err(|_|Error::Unavailable)?;
                let spec:Spec=serde_json::from_value(intent.get("spec").cloned().ok_or(Error::Unavailable)?).map_err(|_|Error::Unavailable)?;
                if !validation::valid_spec(&spec){return Err(Error::Unavailable)}
                if spec.eligible=="reviewers" && !matches!(role.as_str(),"owner"|"reviewer"){continue}
                let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
                let live:bool=row.try_get("","live").map_err(|_|Error::Unavailable)?;
                output.push(Request{id:row.try_get("","id").map_err(|_|Error::Unavailable)?,channel_id:row.try_get("","channel").map_err(|_|Error::Unavailable)?,thread_id:row.try_get("","thread").map_err(|_|Error::Unavailable)?,spec,revision:row.try_get("","revision").map_err(|_|Error::Unavailable)?,state:if state=="pending"&&!live {"expired".into()} else {state},delivery:None,source_kind:"coordinator".into(),source_id:row.try_get("","run_id").map_err(|_|Error::Unavailable)?,source_revision:row.try_get("","operation_id").map_err(|_|Error::Unavailable)?,source_hash:row.try_get("","source_hash").map_err(|_|Error::Unavailable)?});
            }
            Ok(output)
        })
    }
    /// Human-only caller must be backed by a current checked session; exact source
    /// and current revision are captured in the immutable view record.
    pub(in crate::business) async fn human_view(&self, actor:&Actor, binding:&(String,String,String,String), channel:&str, id:&str, revision:i64, source_hash:&str)->Result<()> {
        if self.session.is_none() || !valid(id) || revision<=0 || source_hash.len()!=64 {return Err(Error::Denied)}
        with_tx!(self,tx,{
            self.authorize(tx,actor).await?;self.channel(tx,actor,channel).await?;human_catalog_guard(tx,binding).await?;
            let row=tx.query_one_raw(stmt("SELECT thread,source_hash,revision,state,expires_at,intent::text AS intent FROM pharos_human.requests WHERE tenant=$1 AND channel=$2 AND id=$3 FOR UPDATE",vec![self.tenant.clone().into(),channel.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let hash:String=row.try_get("","source_hash").map_err(|_|Error::Unavailable)?;let rev:i64=row.try_get("","revision").map_err(|_|Error::Unavailable)?;let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let thread:String=row.try_get("","thread").map_err(|_|Error::Unavailable)?;let raw:String=row.try_get("","intent").map_err(|_|Error::Unavailable)?;
            let intent:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;let spec:Spec=serde_json::from_value(intent["spec"].clone()).map_err(|_|Error::Unavailable)?;
            let role=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;let role:String=role.try_get("","role").map_err(|_|Error::Unavailable)?;
            if !validation::valid_spec(&spec)||(spec.eligible=="reviewers"&&!matches!(role.as_str(),"owner"|"reviewer")){return Err(Error::Denied)}
            let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_human.requests h JOIN pharos_business.threads t ON (t.tenant_id,t.channel_id,t.thread_id)=(h.tenant,h.channel,h.thread) WHERE h.tenant=$1 AND h.id=$2 AND h.expires_at>extract(epoch FROM clock_timestamp()) AND t.status='open' FOR SHARE OF t",vec![self.tenant.clone().into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
            if hash!=source_hash||rev!=revision||state!="pending"||live.is_none(){return Err(Error::Denied)}
            let _=thread;
            tx.execute_raw(stmt("INSERT INTO pharos_human.views(tenant,request_id,reviewer_principal,reviewer_membership,request_revision,source_hash) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",vec![self.tenant.clone().into(),id.into(),actor.principal.clone().into(),actor.membership.clone().into(),revision.into(),source_hash.into()])).await.map_err(|_|Error::Unavailable)?;Ok(())
        })
    }
    /// Decision is exact-view-bound, unique, and emits a durable wake in the same transaction.
    pub(in crate::business) async fn human_decide(&self, actor:&Actor, binding:&(String,String,String,String), channel:&str, id:&str, revision:i64, source_hash:&str, key:&str, answer:&Answer)->Result<String> {
        if self.session.is_none() || !valid(id) || !valid(key) || revision<=0 {return Err(Error::Denied)}
        with_tx!(self,tx,{
            self.authorize(tx,actor).await?;self.channel(tx,actor,channel).await?;human_catalog_guard(tx,binding).await?;
            let row=tx.query_one_raw(stmt("SELECT thread,source_hash,revision,state,expires_at,intent::text AS intent,run_id,operation_id FROM pharos_human.requests WHERE tenant=$1 AND channel=$2 AND id=$3 FOR UPDATE",vec![self.tenant.clone().into(),channel.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let hash:String=row.try_get("","source_hash").map_err(|_|Error::Unavailable)?;let rev:i64=row.try_get("","revision").map_err(|_|Error::Unavailable)?;let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let raw:String=row.try_get("","intent").map_err(|_|Error::Unavailable)?;let run:String=row.try_get("","run_id").map_err(|_|Error::Unavailable)?;let operation:String=row.try_get("","operation_id").map_err(|_|Error::Unavailable)?;
            let intent:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;let spec:Spec=serde_json::from_value(intent["spec"].clone()).map_err(|_|Error::Unavailable)?;
            let role=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;let role:String=role.try_get("","role").map_err(|_|Error::Unavailable)?;
            let viewed=tx.query_one_raw(stmt("SELECT request_id FROM pharos_human.views WHERE tenant=$1 AND request_id=$2 AND reviewer_principal=$3 AND reviewer_membership=$4 AND request_revision=$5 AND source_hash=$6",vec![self.tenant.clone().into(),id.into(),actor.principal.clone().into(),actor.membership.clone().into(),revision.into(),source_hash.into()])).await.map_err(|_|Error::Unavailable)?;
            let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_human.requests h JOIN pharos_business.threads t ON (t.tenant_id,t.channel_id,t.thread_id)=(h.tenant,h.channel,h.thread) WHERE h.tenant=$1 AND h.id=$2 AND h.expires_at>extract(epoch FROM clock_timestamp()) AND t.status='open' FOR SHARE OF t",vec![self.tenant.clone().into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
            if hash!=source_hash||viewed.is_none()||live.is_none()|| (spec.eligible=="reviewers" && !matches!(role.as_str(),"owner"|"reviewer")){return Err(Error::Denied)}
            let prior=tx.query_one_raw(stmt("SELECT decision_id,request_id,request_revision,reviewer_membership,answer::text AS answer FROM pharos_human.decisions WHERE tenant=$1 AND reviewer_principal=$2 AND operation_key=$3 FOR SHARE",vec![self.tenant.clone().into(),actor.principal.clone().into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
            if let Some(previous)=prior {
                let prior_id:String=previous.try_get("","decision_id").map_err(|_|Error::Unavailable)?;let prior_request:String=previous.try_get("","request_id").map_err(|_|Error::Unavailable)?;let prior_revision:i64=previous.try_get("","request_revision").map_err(|_|Error::Unavailable)?;let prior_member:String=previous.try_get("","reviewer_membership").map_err(|_|Error::Unavailable)?;let prior_answer:String=previous.try_get("","answer").map_err(|_|Error::Unavailable)?;
                let decoded:Answer=serde_json::from_str(&prior_answer).map_err(|_|Error::Unavailable)?;
                if prior_request!=id||prior_revision!=revision||prior_member!=actor.membership||decoded!=*answer{return Err(Error::Conflict)}
                return Ok(prior_id)
            }
            if rev!=revision||state!="pending" {return Err(Error::Conflict)}
            if !validation::valid_spec(&spec)||!validation::valid_answer(&spec,answer){return Err(Error::Invalid)}
            let did=uuid::Uuid::new_v4().to_string();
            tx.execute_raw(stmt("INSERT INTO pharos_human.decisions(tenant,request_id,decision_id,reviewer_principal,reviewer_membership,operation_key,request_revision,answer) VALUES($1,$2,$3,$4,$5,$6,$7,$8::jsonb)",vec![self.tenant.clone().into(),id.into(),did.clone().into(),actor.principal.clone().into(),actor.membership.clone().into(),key.into(),revision.into(),serde_json::to_string(answer).map_err(|_|Error::Invalid)?.into()])).await.map_err(|_|Error::Unavailable)?;
            let changed=tx.execute_raw(stmt("UPDATE pharos_human.requests SET state='decided',revision=revision+1 WHERE tenant=$1 AND id=$2 AND state='pending' AND revision=$3",vec![self.tenant.clone().into(),id.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if changed!=1{return Err(Error::Conflict)}
            tx.execute_raw(stmt("INSERT INTO pharos_human.outbox(tenant,request_id,decision_id,event_kind,run_id,operation_id,source_hash) VALUES($1,$2,$3,'decision_recorded',$4,$5,$6)",vec![self.tenant.clone().into(),id.into(),did.clone().into(),run.into(),operation.into(),hash.into()])).await.map_err(|_|Error::Unavailable)?;Ok(did)
        })
    }
}

#[cfg(test)]
mod source_contract_tests {
    use super::*;
    fn fixture()->(Scope,Call,human_input::Policy){
        (Scope{tenant:"tenant-a".into(),channel:"channel-a".into(),principal:"owner-a".into(),member_instance:"member-a".into(),agent:"agent-a".into(),model_ref:"model-v1".into()},
         Call{id:"call-a".into(),name:"request_human_input".into(),arguments:serde_json::json!({"threadId":"thread-a","kind":"choice","question":"Choose","options":[{"id":"yes","label":"Yes"}]}).to_string()},
         human_input::Policy{allow_members:false,max_wait_seconds:60})
    }
    #[test]
    fn exact_identity_binding_rejects_foreign_nonce_database_and_role(){
        let b=("db".into(),"owner".into(),"app".into(),"nonce".into());
        assert!(human_binding_matches(&b,"nonce","db","app"));
        assert!(!human_binding_matches(&b,"other","db","app"));
        assert!(!human_binding_matches(&b,"nonce","other","app"));
        assert!(!human_binding_matches(&b,"nonce","db","owner"));
    }
    #[test]
    fn persisted_intent_keeps_original_expiry_and_rejects_changed_source(){
        let (scope,call,policy)=fixture();let intent=human_input::prepare(&scope,"run-a","op-a",&call,policy,50_000,1_000).unwrap();
        assert_eq!(intent["spec"]["expiresAt"],1060);assert!(human_input::verify(&scope,"run-a","op-a",&call,policy,&intent));
        assert!(!human_input::verify(&scope,"run-a","op-b",&call,policy,&intent));
        let mut tampered=intent.clone();tampered["spec"]["expiresAt"]=1061.into();assert!(!human_input::verify(&scope,"run-a","op-a",&call,policy,&tampered));
        let spec:Spec=serde_json::from_value(intent["spec"].clone()).unwrap();assert!(validation::valid_spec(&spec));
        assert!(validation::valid_answer(&spec,&Answer{option_id:Some("yes".into()),text:None}));
        assert!(!validation::valid_answer(&spec,&Answer{option_id:Some("other".into()),text:None}));
    }
}
