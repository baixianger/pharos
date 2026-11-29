//! Human-session scoped Worker capability; no caller-owned transaction or Node proof.
use super::*;
use crate::{identity::{PgAuthenticatedSession,PgIdentityStore},TenantId};
use crate::business::HumanBusinessError;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct PgExecutionTarget {pub node_id:String,pub grant_id:String,pub session_ref:String,pub project_ref:Option<String>,pub revision:i64,pub expires_at:i64}
pub struct PgHumanWorker {tenant:CheckedTenant,actor:Actor}
impl PgHumanWorker {
 pub async fn open(identity:&PgIdentityStore,tenant:&TenantId,session:&PgAuthenticatedSession)->std::result::Result<Self,HumanBusinessError>{
  if !session.matches(identity){return Err(Error::Denied.into())}
  let member=directory_pg::discover_member(identity,tenant,session).await?;
  let mut checked=CheckedTenant::open(identity,tenant,session.principal()).await?;checked.require_session(session.session_id());
  Ok(Self{tenant:checked,actor:Actor{principal:session.principal().into(),membership:member}})
 }
 pub async fn targets(&self,channel:&str)->std::result::Result<Vec<PgExecutionTarget>,HumanBusinessError>{Ok(self.targets_inner(channel).await?)}
 async fn targets_inner(&self,ch:&str)->Result<Vec<PgExecutionTarget>>{
  if !valid(ch){return Err(Error::Invalid)}let o=&self.tenant;let a=&self.actor;
  with_tx!(o,tx,{
   let read=|r:&better_auth::seaorm::sea_orm::QueryResult|->Result<(String,String,String,String)>{Ok((r.try_get("","node_id").map_err(|_|Error::Unavailable)?,r.try_get("","grant_id").map_err(|_|Error::Unavailable)?,r.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,r.try_get("","owner_membership").map_err(|_|Error::Unavailable)?))};
   let sql="SELECT node_id,grant_id,owner_principal,owner_membership FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND enabled AND expires_at>clock_timestamp() ORDER BY node_id COLLATE \"C\",grant_id COLLATE \"C\" LIMIT 1001";
   let discovered=tx.query_all_raw(stmt(sql,vec![o.tenant.clone().into(),ch.into()])).await.map_err(|_|Error::Unavailable)?;
   if discovered.len()>1000{return Err(Error::Unavailable)}let candidates:Vec<_>=discovered.iter().map(read).collect::<Result<_>>()?;
   let owners:Vec<Actor>=candidates.iter().map(|(_,_,p,m)|Actor{principal:p.clone(),membership:m.clone()}).collect();
   o.lock_discovered_members(tx,Some(a),&owners).await?;o.authorize(tx,a).await?;
   let current=tx.query_all_raw(stmt(sql,vec![o.tenant.clone().into(),ch.into()])).await.map_err(|_|Error::Unavailable)?;
   if current.iter().map(read).collect::<Result<Vec<_>>>()?!=candidates{return Err(Error::Conflict)}
   let mut principals:Vec<String>=owners.iter().map(|v|v.principal.clone()).collect();principals.sort();principals.dedup();
   for principal in principals {if tx.query_one_raw(stmt("SELECT principal FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",vec![o.tenant.clone().into(),principal.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}}
   let mut fenced=Vec::new();for (node,grant,principal,member) in candidates {
    let rows=tx.query_all_raw(stmt("SELECT digest FROM pharos_nodes.credentials WHERE tenant=$1 AND node_id=$2 AND principal=$3 AND membership_id=$4 AND NOT revoked ORDER BY digest LIMIT 2 FOR SHARE",vec![o.tenant.clone().into(),node.clone().into(),principal.clone().into(),member.clone().into()])).await.map_err(|_|Error::Unavailable)?;
    if rows.len()>1{return Err(Error::Conflict)}if let Some(row)=rows.first(){let digest:Vec<u8>=row.try_get("","digest").map_err(|_|Error::Unavailable)?;fenced.push((node,grant,principal,member,digest));}
   }
   o.channel(tx,a,ch).await?;let mut out=Vec::new();for (node,grant,principal,member,digest) in fenced {
    let row=tx.query_one_raw(stmt("SELECT g.session_ref,g.project_ref,g.revision,extract(epoch FROM g.expires_at)::bigint AS expires FROM pharos_business.worker_grants g JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_nodes.credentials n ON (n.tenant,n.node_id,n.principal,n.membership_id)=(g.tenant_id,g.node_id,g.owner_principal,g.owner_membership) JOIN pharos_identity.member i ON i.id=g.owner_membership AND i.\"userId\"=g.owner_principal AND i.\"organizationId\"=$7 WHERE g.tenant_id=$1 AND g.channel_id=$2 AND g.node_id=$3 AND g.grant_id=$4 AND g.owner_principal=$5 AND g.owner_membership=$6 AND g.enabled AND g.expires_at>clock_timestamp() AND m.active AND NOT n.revoked AND n.digest=$8 FOR SHARE OF g,m,n",vec![o.tenant.clone().into(),ch.into(),node.clone().into(),grant.clone().into(),principal.into(),member.into(),o.org.clone().into(),digest.into()])).await.map_err(|_|Error::Unavailable)?;
    if let Some(row)=row {out.push(PgExecutionTarget{node_id:node,grant_id:grant,session_ref:row.try_get("","session_ref").map_err(|_|Error::Unavailable)?,project_ref:row.try_get("","project_ref").map_err(|_|Error::Unavailable)?,revision:row.try_get("","revision").map_err(|_|Error::Unavailable)?,expires_at:row.try_get("","expires").map_err(|_|Error::Unavailable)?});}
   }Ok(out)
  })
 }
 /// Read only: recover the original operation for the exact request body and key.
 /// A missing receipt is not proof that an earlier transaction cannot still commit.
 pub async fn dispatch_receipt(&self,key:&str,thread:&str,node:&str,grant:&str,expected_revision:i64)->std::result::Result<Option<String>,HumanBusinessError>{
  Ok(self.dispatch_receipt_inner(key,thread,node,grant,expected_revision).await?)
 }
 async fn dispatch_receipt_inner(&self,key:&str,thread:&str,node:&str,grant:&str,expected_revision:i64)->Result<Option<String>>{
  if ![key,thread,node,grant].iter().all(|v|valid(v)) || expected_revision<=0{return Err(Error::Invalid)}
  let o=&self.tenant;let a=&self.actor;let revision=expected_revision.to_string();
  with_tx!(o,tx,{#[cfg(test)] observe_receipt_test(tx,&o.tenant,thread,key).await?;o.authorize(tx,a).await?;let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 LIMIT 2",vec![o.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;if rows.len()!=1{return Err(Error::Denied)}let ch:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;o.channel(tx,a,&ch).await?;let fp=fingerprint(&["dispatch",&o.tenant,&ch,thread,node,grant,&revision]);o.replay(tx,a,"task-operation","",key,&fp).await})
 }
 pub async fn dispatch(&self,key:&str,thread:&str,node:&str,grant:&str,expected_revision:i64)->std::result::Result<String,HumanBusinessError>{
  Ok(self.dispatch_inner(key,thread,node,grant,expected_revision).await?)
 }
 async fn dispatch_inner(&self,key:&str,thread:&str,node:&str,grant:&str,expected_revision:i64)->Result<String>{
  if !valid(thread){return Err(Error::Invalid)}let o=&self.tenant;let a=&self.actor;
  // Discovery does not authorize; worker_dispatch rechecks exact thread/channel,
  // membership, Node guard and grant again in the mutation transaction.
  let ch=with_tx!(o,tx,{o.authorize(tx,a).await?;let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 LIMIT 2",vec![o.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;if rows.len()!=1{return Err(Error::Denied)}let ch:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;o.channel(tx,a,&ch).await?;Ok(ch)})?;
  Ok(o.worker_dispatch(a,key,&ch,thread,node,grant,expected_revision).await?)
 }
}

#[cfg(test)]
pub(in crate::business) struct ReceiptObserve {pub tenant:String,pub thread:String,pub key:String,pub entered:tokio::sync::oneshot::Sender<i32>}
#[cfg(test)]
pub(in crate::business) fn receipt_observer()->&'static std::sync::Mutex<Option<ReceiptObserve>> {static OBS:std::sync::OnceLock<std::sync::Mutex<Option<ReceiptObserve>>>=std::sync::OnceLock::new();OBS.get_or_init(||std::sync::Mutex::new(None))}
#[cfg(test)]
async fn observe_receipt_test(tx:&DatabaseTransaction,tenant:&str,thread:&str,key:&str)->Result<()> {
 let observer={let mut slot=receipt_observer().lock().map_err(|_|Error::Unavailable)?;if slot.as_ref().is_some_and(|o|o.key==key && o.tenant==tenant && o.thread==thread){slot.take()}else{None}};
 if let Some(observer)=observer {let row=tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;let pid:i32=row.try_get("","pid").map_err(|_|Error::Unavailable)?;observer.entered.send(pid).map_err(|_|Error::Unavailable)?;}Ok(())
}
