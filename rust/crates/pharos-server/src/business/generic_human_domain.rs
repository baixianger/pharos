//! WIP private child of `business::store`; no public pool or caller-supplied source.
//! Do not mount until the independent physical catalog/ACL validator is attached.
use super::*;
use pharos_chat::human_requests::{Answer, Decision, Request, Spec, validation};

fn read_request(r:&better_auth::seaorm::sea_orm::QueryResult,now:i64)->Result<Request> {
    let raw:String=r.try_get("","spec").map_err(|_|Error::Unavailable)?;
    let spec:Spec=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
    let stored:String=r.try_get("","state").map_err(|_|Error::Unavailable)?;
    let state=if stored=="pending" && spec.expires_at.is_some_and(|x|x<=now) {"expired".into()} else {stored};
    Ok(Request{id:r.try_get("","id").map_err(|_|Error::Unavailable)?,channel_id:r.try_get("","channel").map_err(|_|Error::Unavailable)?,thread_id:r.try_get("","thread").map_err(|_|Error::Unavailable)?,spec,revision:r.try_get("","revision").map_err(|_|Error::Unavailable)?,state,delivery:r.try_get("","delivery").map_err(|_|Error::Unavailable)?,source_kind:"thread".into(),source_id:r.try_get("","source_id").map_err(|_|Error::Unavailable)?,source_revision:"1".into(),source_hash:"thread".into()})
}
const SELECT_REQUEST:&str="SELECT r.id,r.channel,r.thread,r.spec::text AS spec,r.revision,r.state,r.source_id,d.delivery FROM pharos_human_thread.requests r LEFT JOIN pharos_human_thread.decisions d ON d.tenant=r.tenant AND d.request_id=r.id WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3";
async fn db_now(tx:&DatabaseTransaction)->Result<i64>{tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get("","now").map_err(|_|Error::Unavailable)}
async fn guard(tx:&DatabaseTransaction,id:&(String,String,String,String))->Result<()> {
    // Hold relation locks through the effect; concurrent DDL cannot invalidate
    // a successful physical check while this transaction commits.
    tx.execute_unprepared("LOCK TABLE pharos_human_thread.manifest, pharos_human_thread.requests, pharos_human_thread.decisions IN ACCESS SHARE MODE").await.map_err(|_|Error::Unavailable)?;
    crate::business::generic_human_catalog::validate(tx,&id.1,&id.2).await?;
    crate::business::generic_human_catalog::validate_manifest(tx,&id.1,&id.2,&id.0,&id.3).await
}
impl CheckedTenant {
    /// Thread source is generated internally; no caller can supply coordinator provenance.
    pub(in crate::business) async fn generic_human_create(&self,a:&Actor,id:&(String,String,String,String),ch:&str,thread:&str,key:&str,spec:&Spec)->Result<Request> {
        if !valid(ch)||!valid(thread)||!valid(key)||!validation::valid_spec(spec){return Err(Error::Invalid)}
        let encoded=serde_json::to_string(spec).map_err(|_|Error::Invalid)?;
        let fp=fingerprint(&["thread-human",ch,thread,&encoded]);
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;guard(tx,id).await?;
            let thread_row=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND status='open' FOR SHARE",vec![self.tenant.clone().into(),ch.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if thread_row.is_none(){return Err(Error::Denied)}
            let now=db_now(tx).await?;
            // Serialize the scoped key, including the initially empty-key case.
            // Hash collisions only serialize unrelated requests; the unique constraint
            // and exact fingerprint remain authoritative.
            tx.execute_raw(stmt("SELECT pg_advisory_xact_lock(hashtextextended($1,0))",vec![format!("human-create:{}:{}:{}:{}",self.tenant,a.principal,a.membership,key).into()])).await.map_err(|_|Error::Unavailable)?;
            let existing=tx.query_one_raw(stmt("SELECT id,fingerprint FROM pharos_human_thread.requests WHERE tenant=$1 AND creator_principal=$2 AND creator_membership=$3 AND create_key=$4 FOR SHARE",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
            let id=if let Some(row)=existing {
                let old:String=row.try_get("","fingerprint").map_err(|_|Error::Unavailable)?;if old!=fp{return Err(Error::Conflict)}
                row.try_get::<String>("","id").map_err(|_|Error::Unavailable)?
            } else {
                if spec.expires_at.is_some_and(|v|v<=now){return Err(Error::Invalid)}
                let id=uuid::Uuid::new_v4().to_string();
                tx.execute_raw(stmt("INSERT INTO pharos_human_thread.requests(tenant,channel,thread,id,creator_principal,creator_membership,create_key,fingerprint,spec,source_kind,source_id,source_revision,source_hash,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9::jsonb,'thread',$3,'1','thread',$10)",vec![self.tenant.clone().into(),ch.into(),thread.into(),id.clone().into(),a.principal.clone().into(),a.membership.clone().into(),key.into(),fp.into(),encoded.into(),now.into()])).await.map_err(|_|Error::Unavailable)?;
                self.event(tx,a,ch,"human_request_created",&id).await?;id
            };
            let row=tx.query_one_raw(stmt(SELECT_REQUEST,vec![self.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;read_request(&row,now)
        })
    }
    pub(in crate::business) async fn generic_human_list(&self,a:&Actor,id:&(String,String,String,String),ch:&str,thread:Option<&str>)->Result<Vec<Request>>{
        if !valid(ch)||thread.is_some_and(|x|!valid(x)){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;guard(tx,id).await?;let now=db_now(tx).await?;
            let rows=tx.query_all_raw(stmt("SELECT r.id,r.channel,r.thread,r.spec::text AS spec,r.revision,r.state,r.source_id,d.delivery FROM pharos_human_thread.requests r LEFT JOIN pharos_human_thread.decisions d ON d.tenant=r.tenant AND d.request_id=r.id WHERE r.tenant=$1 AND r.channel=$2 AND ($3::text IS NULL OR r.thread=$3) ORDER BY r.created_at,r.id",vec![self.tenant.clone().into(),ch.into(),thread.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?;
            rows.iter().map(|r|read_request(r,now)).collect()
        })
    }
    /// None is an authorized-scope missing request; replay requires exact actor/key/answer.
    pub(in crate::business) async fn generic_human_decide(&self,a:&Actor,binding:&(String,String,String,String),ch:&str,id:&str,revision:i64,key:&str,answer:&Answer)->Result<Option<Decision>>{
        if !valid(ch)||!valid(id)||!valid(key)||revision<=0{return Err(Error::Invalid)}
        let encoded=serde_json::to_string(answer).map_err(|_|Error::Invalid)?;
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;guard(tx,binding).await?;let now=db_now(tx).await?;
            tx.execute_raw(stmt("SELECT pg_advisory_xact_lock(hashtextextended($1,0))",vec![format!("human-decision:{}:{}:{}:{}",self.tenant,a.principal,a.membership,key).into()])).await.map_err(|_|Error::Unavailable)?;
            let row=tx.query_one_raw(stmt("SELECT id,thread,spec::text AS spec,revision,state FROM pharos_human_thread.requests WHERE tenant=$1 AND channel=$2 AND id=$3 FOR UPDATE",vec![self.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
            let Some(row)=row else{return Ok(None)};
            let raw:String=row.try_get("","spec").map_err(|_|Error::Unavailable)?;let spec:Spec=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
            let role=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),ch.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?.try_get::<String>("","role").map_err(|_|Error::Unavailable)?;
            if spec.eligible=="reviewers"&&!matches!(role.as_str(),"owner"|"reviewer"){return Ok(None)}
            let thread:String=row.try_get("","thread").map_err(|_|Error::Unavailable)?;
            if tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND status='open' FOR SHARE",vec![self.tenant.clone().into(),ch.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Ok(None)}
            let prior=tx.query_one_raw(stmt("SELECT id,request_id,request_revision,answer::text AS answer,delivery,decided_at FROM pharos_human_thread.decisions WHERE tenant=$1 AND actor_principal=$2 AND actor_membership=$3 AND operation_key=$4 FOR SHARE",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
            if let Some(p)=prior {
                let rid:String=p.try_get("","request_id").map_err(|_|Error::Unavailable)?;let rev:i64=p.try_get("","request_revision").map_err(|_|Error::Unavailable)?;let raw:String=p.try_get("","answer").map_err(|_|Error::Unavailable)?;let old:Answer=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
                if rid!=id||rev!=revision||old!=*answer{return Err(Error::Conflict)}
                return Ok(Some(Decision{id:p.try_get("","id").map_err(|_|Error::Unavailable)?,request_id:rid,revision:rev,answer:old,delivery:p.try_get("","delivery").map_err(|_|Error::Unavailable)?,decided_at:p.try_get("","decided_at").map_err(|_|Error::Unavailable)?}))
            }
            let actual:i64=row.try_get("","revision").map_err(|_|Error::Unavailable)?;let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
            if actual!=revision||state!="pending"||spec.expires_at.is_some_and(|x|x<=now){return Err(Error::Conflict)}
            if !validation::valid_spec(&spec)||!validation::valid_answer(&spec,answer){return Err(Error::Invalid)}
            let did=uuid::Uuid::new_v4().to_string();
            tx.execute_raw(stmt("INSERT INTO pharos_human_thread.decisions(tenant,request_id,id,actor_principal,actor_membership,operation_key,request_revision,answer,delivery,decided_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8::jsonb,'pending',$9)",vec![self.tenant.clone().into(),id.into(),did.clone().into(),a.principal.clone().into(),a.membership.clone().into(),key.into(),revision.into(),encoded.into(),now.into()])).await.map_err(|_|Error::Unavailable)?;
            let changed=tx.execute_raw(stmt("UPDATE pharos_human_thread.requests SET state='answered',revision=revision+1 WHERE tenant=$1 AND id=$2 AND revision=$3 AND state='pending'",vec![self.tenant.clone().into(),id.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if changed!=1{return Err(Error::Conflict)}
            self.event(tx,a,ch,"human_request_decided",&did).await?;
            Ok(Some(Decision{id:did,request_id:id.into(),revision,answer:answer.clone(),delivery:"pending".into(),decided_at:now}))
        })
    }
}

