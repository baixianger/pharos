//! Private checked-store generic Agent registry. Catalog/initializer integration is pending.
use super::*;
use sha2::{Digest,Sha256};
use std::sync::Arc;
use zeroize::Zeroizing;
use rand::{RngCore,rngs::OsRng};
use crate::tenant_access::MembershipAuthority;

/// No raw token, serialization or public constructor. A proof alone is only preflight.
#[derive(Clone)]
pub(in crate::business) struct GenericAgentProof { binding:Arc<()>,tenant:String,agent:String,owner:String,member:String,session:Option<String>,digest:Vec<u8>,capability:String }
pub(in crate::business) struct GenericAgentRegistry { tenant:CheckedTenant,binding:Arc<()> }
impl GenericAgentProof {
 pub(in crate::business) fn owner(&self)->&str { &self.owner }
 pub(in crate::business) fn membership(&self)->&str { &self.member }
 pub(in crate::business) fn agent(&self)->&str { &self.agent }
 pub(in crate::business) fn session(&self)->Option<&str> { self.session.as_deref() }
 pub(in crate::business) fn digest(&self)->&[u8] { &self.digest }
 pub(in crate::business) fn capability(&self)->&str { &self.capability }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct GenericAgentView { pub id:String,pub name:String,pub owner_principal:String,pub provider:Option<String>,pub session_ref:Option<String>,pub expires_at:i64,pub revoked:bool,pub capabilities:Vec<String> }
fn agent_task_scope(agent:&str)->String {format!("generic-agent:{}:{}",agent.len(),agent)}
impl GenericAgentRegistry {
 #[cfg(test)]
 async fn open_user_fixture(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession,permit:&crate::control::initializer::GenericAgentFixturePermit)->Result<(Self,Actor)> {
  if !proof.matches(identity){return Err(Error::Denied)}
  super::super::generic_agent_catalog::validate_fixture(identity,permit).await?;
  let principal=proof.principal().to_owned();
  let control=crate::control::PgControlStore::open(identity).await.map_err(|_|Error::Unavailable)?;
  let mapping=control.lookup_reserved_tenant(&principal,tenant).await.map_err(|_|Error::Denied)?;
  let membership=crate::identity::IdentityMembership::new(&identity.clone().into()).membership_id(&principal,&mapping.organization_id).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let mut checked=CheckedTenant::open(identity,tenant,&principal).await?;checked.require_session(proof.session_id());
  Ok((Self{tenant:checked,binding:identity.identity_binding()},Actor{principal,membership}))
 }
 #[cfg(test)]
 async fn open_agent_fixture(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,token:&str,capability:&str,permit:&crate::control::initializer::GenericAgentFixturePermit)->Result<(Self,GenericAgentProof)> {
  super::super::generic_agent_catalog::validate_fixture(identity,permit).await?;
  let digest=Sha256::digest(token.as_bytes()).to_vec();
  let row=identity.database().query_one_raw(stmt("SELECT owner_principal FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND token_digest=$2 AND NOT revoked AND expires_at>clock_timestamp()",vec![tenant.as_str().into(),digest.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let principal:String=row.try_get("","owner_principal").map_err(|_|Error::Unavailable)?;
  let checked=CheckedTenant::open(identity,tenant,&principal).await?;
  let registry=Self{tenant:checked,binding:identity.identity_binding()};let proof=registry.credential_proof(token,capability).await?;Ok((registry,proof))
 }
 /// Construct the only human actor accepted by fixed registry operations from
 /// the checked session and current tenant membership, never caller strings.
 pub(in crate::business) async fn open_user(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession)->Result<(Self,Actor)> {
  if !proof.matches(identity){return Err(Error::Denied)}
  let principal=proof.principal().to_owned();
  let control=crate::control::PgControlStore::open(identity).await.map_err(|_|Error::Unavailable)?;
  let mapping=control.lookup_reserved_tenant(&principal,tenant).await.map_err(|e|match e{crate::control::ControlError::Denied=>Error::Denied,_=>Error::Unavailable})?;
  let membership=crate::identity::IdentityMembership::new(&identity.clone().into()).membership_id(&principal,&mapping.organization_id).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let registry=Self::open(identity,tenant,proof).await?;
  Ok((registry,Actor{principal,membership}))
 }
 pub(in crate::business) async fn open(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession)->Result<Self>{
  if !proof.matches(identity){return Err(Error::Denied)}
  // Strict physical+ACL/manifest validator is a required independent component;
  // this module is intentionally not wired until that validator is implemented.
  super::super::generic_agent_catalog::validate_namespace(identity).await?;
  let mut checked=CheckedTenant::open(identity,tenant,proof.principal()).await?;checked.require_session(proof.session_id());
  Ok(Self{tenant:checked,binding:identity.identity_binding()})
 }
 pub(in crate::business) async fn register(&self,actor:&Actor,name:&str,provider:Option<&str>,session:Option<&str>,expires:i64,capabilities:&[String])->Result<(String,Zeroizing<String>)>{
  let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|Error::Unavailable)?.as_secs() as i64;
  let caps=crate::agents::validate_registration(name,&actor.principal,&actor.membership,provider,session,expires,capabilities,now).map_err(|e|match e{crate::Error::Conflict=>Error::Conflict,_=>Error::Invalid})?;
  let id=uuid::Uuid::new_v4().to_string();let mut random=Zeroizing::new([0u8;32]);OsRng.fill_bytes(random.as_mut());let token=Zeroizing::new(format!("pha1_{}",hex::encode(random.as_ref())));let digest=Sha256::digest(token.as_bytes()).to_vec();
  with_tx!(&self.tenant,tx,{
   self.tenant.authorize(tx,actor).await?;
   // Check clock after locks, not merely before waiting.
   let current=tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get::<i64>("","now").map_err(|_|Error::Unavailable)?;
   if expires<=current||expires>current.checked_add(365*86400).ok_or(Error::Invalid)? {return Err(Error::Invalid)}
   tx.execute_raw(stmt("INSERT INTO pharos_agent_registry.agents(tenant_id,agent_id,owner_principal,owner_membership,name,provider,session_ref,expires_at,token_digest) VALUES($1,$2,$3,$4,$5,$6,$7,to_timestamp($8),$9)",vec![self.tenant.tenant.clone().into(),id.clone().into(),actor.principal.clone().into(),actor.membership.clone().into(),name.into(),provider.map(str::to_owned).into(),session.map(str::to_owned).into(),expires.into(),digest.into()])).await.map_err(|_|Error::Unavailable)?;
   for cap in caps {tx.execute_raw(stmt("INSERT INTO pharos_agent_registry.capabilities(tenant_id,agent_id,capability) VALUES($1,$2,$3)",vec![self.tenant.tenant.clone().into(),id.clone().into(),cap.into()])).await.map_err(|_|Error::Unavailable)?;}
   Ok((id,token))
  })
 }
 /// Agent entry is independent of a human session; caller cannot provide its owner.
 pub(in crate::business) async fn open_agent(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,token:&str,capability:&str)->Result<(Self,GenericAgentProof)> {
  if token.len()!=69||!token.starts_with("pha1_")||!token[5..].bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase())||!matches!(capability,"channel.read"|"channel.post"|"task.create"){return Err(Error::Denied)}
  super::super::generic_agent_catalog::validate_namespace(identity).await?;
  let digest=Sha256::digest(token.as_bytes()).to_vec();
  let row=identity.database().query_one_raw(stmt("SELECT owner_principal FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND token_digest=$2 AND NOT revoked AND expires_at>clock_timestamp()",vec![tenant.as_str().into(),digest.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let principal:String=row.try_get("","owner_principal").map_err(|_|Error::Unavailable)?;
  let checked=CheckedTenant::open(identity,tenant,&principal).await?;
  let registry=Self{tenant:checked,binding:identity.identity_binding()};let proof=registry.credential_proof(token,capability).await?;Ok((registry,proof))
 }
 /// Preflight only; the same digest and current membership are checked again in the effect transaction.
 pub(in crate::business) async fn credential_proof(&self,token:&str,capability:&str)->Result<GenericAgentProof>{
  if token.len()!=69||!token.starts_with("pha1_")||!token[5..].bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase())||!matches!(capability,"channel.read"|"channel.post"|"task.create"){return Err(Error::Denied)}
  let digest=Sha256::digest(token.as_bytes()).to_vec();
  let row=self.tenant.db.query_one_raw(stmt("SELECT a.agent_id,a.owner_principal,a.owner_membership,a.session_ref FROM pharos_agent_registry.agents a JOIN pharos_agent_registry.capabilities c USING(tenant_id,agent_id) WHERE a.tenant_id=$1 AND a.token_digest=$2 AND c.capability=$3 AND NOT a.revoked AND a.expires_at>clock_timestamp()",vec![self.tenant.tenant.clone().into(),digest.clone().into(),capability.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  Ok(GenericAgentProof{binding:self.binding.clone(),tenant:self.tenant.tenant.clone(),agent:row.try_get("","agent_id").map_err(|_|Error::Unavailable)?,owner:row.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,member:row.try_get("","owner_membership").map_err(|_|Error::Unavailable)?,session:row.try_get("","session_ref").map_err(|_|Error::Unavailable)?,digest,capability:capability.into()})
 }
}
impl GenericAgentRegistry {
 #[cfg(test)]
 async fn fixture_hold_effect(&self,proof:&GenericAgentProof,channel:&str,entered:tokio::sync::oneshot::Sender<i32>,release:tokio::sync::oneshot::Receiver<()>)->Result<()> {
  with_tx!(&self.tenant,tx,{
   self.check_effect(tx,proof,channel,"channel.post").await?;
   let row=tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
   let pid:i32=row.try_get("","pid").map_err(|_|Error::Unavailable)?;
   entered.send(pid).map_err(|_|Error::Unavailable)?;
   tokio::time::timeout(std::time::Duration::from_secs(5),release).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
   Ok(())
  })
 }
 /// Verifies an agent credential, its channel.post capability and its active
 /// channel membership inside one transaction, then posts as that agent.
 pub(in crate::business) async fn channel_send(&self,proof:&GenericAgentProof,ch:&str,body:&str,key:&str)->Result<super::channel_stream_domain::ChannelMessage> {
  if proof.capability()!="channel.post" {return Err(Error::Denied)}
  let actor=super::channel_stream_domain::AgentActor{agent:proof.agent().to_owned(),owner:proof.owner().to_owned(),membership:proof.membership().to_owned(),session_ref:proof.session().map(str::to_owned)};
  self.tenant.channel_send_agent_checked(&actor,proof.digest(),ch,body,key).await
 }
 /// Owner-session enrollment of one registered agent into a channel.
 pub(in crate::business) async fn put_channel_membership(&self,actor:&Actor,ch:&str,agent:&str,key:&str)->Result<()> {
  with_tx!(&self.tenant,tx,{
   self.tenant.authorize(tx,actor).await?;
   let owned=tx.query_one_raw(stmt("SELECT 1 FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND owner_principal=$3 AND owner_membership=$4 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![self.tenant.tenant.clone().into(),agent.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if owned.is_none(){return Err(Error::Denied)}
   let channel=tx.query_one_raw(stmt("SELECT 1 FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role IN ('owner','reviewer') FOR SHARE",vec![self.tenant.tenant.clone().into(),ch.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if channel.is_none(){return Err(Error::Denied)}
   tx.execute_raw(stmt("INSERT INTO pharos_agent_registry.channel_memberships(tenant_id,channel_id,agent_id,role) VALUES($1,$2,$3,'member') ON CONFLICT(tenant_id,channel_id,agent_id) DO UPDATE SET active=true",vec![self.tenant.tenant.clone().into(),ch.into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
   let _=key;
   Ok(())
  })
 }
 /// Owner-session removal; it only reduces authority.
 pub(in crate::business) async fn remove_channel_membership(&self,actor:&Actor,ch:&str,agent:&str)->Result<()> {
  with_tx!(&self.tenant,tx,{
   self.tenant.authorize(tx,actor).await?;
   let channel=tx.query_one_raw(stmt("SELECT 1 FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role IN ('owner','reviewer') FOR SHARE",vec![self.tenant.tenant.clone().into(),ch.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if channel.is_none(){return Err(Error::Denied)}
   tx.execute_raw(stmt("UPDATE pharos_agent_registry.channel_memberships SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND agent_id=$3",vec![self.tenant.tenant.clone().into(),ch.into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
   Ok(())
  })
 }
 /// Revoke only reduces authority. The original member instance may revoke
 /// its own credential; a current organization owner or admin may revoke it
 /// even if the credential's original member has since been removed.
 /// Owner-visible agents (all of them for an organization owner or admin).
 pub(in crate::business) async fn list(&self,actor:&Actor,admin:bool)->Result<Vec<GenericAgentView>> {
  with_tx!(&self.tenant,tx,{
   self.tenant.authorize(tx,actor).await?;
   let rows=tx.query_all_raw(stmt("SELECT a.agent_id,a.name,a.owner_principal,a.provider,a.session_ref,floor(extract(epoch FROM a.expires_at))::bigint AS expires,a.revoked,COALESCE(array_agg(c.capability ORDER BY c.capability) FILTER (WHERE c.capability IS NOT NULL),'{}') AS caps FROM pharos_agent_registry.agents a LEFT JOIN pharos_agent_registry.capabilities c USING(tenant_id,agent_id) WHERE a.tenant_id=$1 AND (a.owner_principal=$2 OR $3) GROUP BY a.agent_id,a.name,a.owner_principal,a.provider,a.session_ref,a.expires_at,a.revoked ORDER BY a.agent_id",vec![self.tenant.tenant.clone().into(),actor.principal.clone().into(),admin.into()])).await.map_err(|_|Error::Unavailable)?;
   let mut out=Vec::with_capacity(rows.len());
   for r in rows {out.push(GenericAgentView{id:r.try_get("","agent_id").map_err(|_|Error::Unavailable)?,name:r.try_get("","name").map_err(|_|Error::Unavailable)?,owner_principal:r.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,provider:r.try_get("","provider").ok(),session_ref:r.try_get("","session_ref").ok(),expires_at:r.try_get("","expires").map_err(|_|Error::Unavailable)?,revoked:r.try_get("","revoked").map_err(|_|Error::Unavailable)?,capabilities:r.try_get("","caps").unwrap_or_default()});}
   Ok(out)
  })
 }
 pub(in crate::business) async fn revoke(&self,actor:&Actor,agent:&str)->Result<()> {
  if !valid(agent){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{self.revoke_in_tx(tx,actor,agent).await})
 }
 async fn revoke_in_tx(&self,tx:&DatabaseTransaction,actor:&Actor,agent:&str)->Result<()> {
   self.tenant.authorize(tx,actor).await?;
   let member=tx.query_one_raw(stmt("SELECT role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 AND id=$3 FOR SHARE",vec![self.tenant.org.clone().into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
   let role:String=member.try_get("","role").map_err(|_|Error::Unavailable)?;
   let privileged=role.split(',').map(str::trim).any(|r|matches!(r,"owner"|"admin"));
   let row=tx.query_one_raw(stmt("SELECT owner_principal,owner_membership,revoked FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 FOR UPDATE",vec![self.tenant.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
   let owner:String=row.try_get("","owner_principal").map_err(|_|Error::Unavailable)?;
   let member:String=row.try_get("","owner_membership").map_err(|_|Error::Unavailable)?;
   if !privileged && (owner!=actor.principal || member!=actor.membership){return Err(Error::Denied)}
   let session=self.tenant.session.as_ref().ok_or(Error::Denied)?;
   let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp()",vec![session.clone().into(),actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if live.is_none(){return Err(Error::Denied)}
   tx.execute_raw(stmt("UPDATE pharos_agent_registry.agents SET revoked=true WHERE tenant_id=$1 AND agent_id=$2 AND NOT revoked",vec![self.tenant.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
   Ok(())
 }
 #[cfg(test)]
 async fn fixture_hold_revocation(&self,actor:&Actor,agent:&str,entered:tokio::sync::oneshot::Sender<i32>,release:tokio::sync::oneshot::Receiver<()>)->Result<()> {
  with_tx!(&self.tenant,tx,{
   self.revoke_in_tx(tx,actor,agent).await?;
   let row=tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
   let pid:i32=row.try_get("","pid").map_err(|_|Error::Unavailable)?;
   entered.send(pid).map_err(|_|Error::Unavailable)?;
   tokio::time::timeout(std::time::Duration::from_secs(5),release).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
   Ok(())
  })
 }
 /// Private fixed-domain gate: callers must keep `tx` alive through the fixed effect.
 /// No proof is a grant after this transaction ends.
 async fn check_base(&self,tx:&DatabaseTransaction,proof:&GenericAgentProof,required:&str)->Result<()> {
  if !Arc::ptr_eq(&self.binding,&proof.binding)||proof.tenant!=self.tenant.tenant||proof.capability!=required{return Err(Error::Denied)}
  let owner=Actor{principal:proof.owner.clone(),membership:proof.member.clone()};
  self.tenant.lock_discovered_members(tx,None,&[owner]).await?;
  let life=tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![proof.tenant.clone().into(),self.tenant.org.clone().into(),self.tenant.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  if life.is_none(){return Err(Error::Denied)}
  let credential=tx.query_one_raw(stmt("SELECT session_ref FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND owner_principal=$3 AND owner_membership=$4 AND token_digest=$5 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.owner.clone().into(),proof.member.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let session:Option<String>=credential.try_get("","session_ref").map_err(|_|Error::Unavailable)?;if session!=proof.session{return Err(Error::Denied)}
  // Capability rows are immutable under the restricted app ACL; credential
  // revocation takes the conflicting agents row lock held above.
  let cap=tx.query_one_raw(stmt("SELECT capability FROM pharos_agent_registry.capabilities WHERE tenant_id=$1 AND agent_id=$2 AND capability=$3",vec![proof.tenant.clone().into(),proof.agent.clone().into(),required.into()])).await.map_err(|_|Error::Unavailable)?;if cap.is_none(){return Err(Error::Denied)}
  Ok(())
 }
 async fn check_effect(&self,tx:&DatabaseTransaction,proof:&GenericAgentProof,channel:&str,required:&str)->Result<String>{
  if !valid(channel){return Err(Error::Denied)}
  self.check_base(tx,proof,required).await?;
  let channel_row=tx.query_one_raw(stmt("SELECT channel_id FROM pharos_business.channels WHERE tenant_id=$1 AND channel_id=$2 AND NOT deleted FOR UPDATE",vec![proof.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;if channel_row.is_none(){return Err(Error::Denied)}
  let member=tx.query_one_raw(stmt("SELECT role FROM pharos_agent_registry.channel_memberships WHERE tenant_id=$1 AND channel_id=$2 AND agent_id=$3 AND active FOR SHARE",vec![proof.tenant.clone().into(),channel.into(),proof.agent.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let role:String=member.try_get("","role").map_err(|_|Error::Unavailable)?;if !matches!(role.as_str(),"member"|"reviewer"){return Err(Error::Unavailable)}
  // Expiry must be rechecked after all waiting locks; a row lock cannot stop time.
  let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND token_digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  if live.is_none(){return Err(Error::Denied)}Ok(role)
 }
}
impl GenericAgentRegistry {
 /// Fixed owner operation. Initial discovery is rechecked under locks; it never
 /// trusts caller-supplied owner, membership, session reference or credentials.
 pub(in crate::business) async fn change_channel_member(&self,actor:&Actor,channel:&str,agent:&str,role:&str,enabled:bool,key:&str)->Result<()> {
  if !valid(channel)||!valid(agent)||!valid(key)||!matches!(role,"member"|"reviewer"){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{
   let discovered=tx.query_one_raw(stmt("SELECT owner_principal,owner_membership FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2",vec![self.tenant.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
   let target=Actor{principal:discovered.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,membership:discovered.try_get("","owner_membership").map_err(|_|Error::Unavailable)?};
   self.tenant.lock_discovered_members(tx,Some(actor),&[target.clone()]).await?;
   self.tenant.authorize(tx,actor).await?;
   let credential=tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND owner_principal=$3 AND owner_membership=$4 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![self.tenant.tenant.clone().into(),agent.into(),target.principal.clone().into(),target.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if credential.is_none(){return Err(Error::Denied)}
   self.tenant.channel(tx,actor,channel).await?;
   let owner=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![self.tenant.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;if owner.is_none(){return Err(Error::Denied)}
   let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_identity.session s JOIN pharos_agent_registry.agents a ON a.tenant_id=$3 AND a.agent_id=$4 WHERE s.id=$1 AND s.\"userId\"=$2 AND s.\"expiresAt\">clock_timestamp() AND NOT a.revoked AND a.expires_at>clock_timestamp()",vec![self.tenant.session.as_ref().ok_or(Error::Denied)?.clone().into(),actor.principal.clone().into(),self.tenant.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;if live.is_none(){return Err(Error::Denied)}
   let scope=format!("{}:{channel}",channel.len());let fp=fingerprint(&["agent-member",agent,&target.principal,&target.membership,role,if enabled{"add"}else{"remove"}]);
   if self.tenant.replay(tx,actor,"agent-member",&scope,key,&fp).await?.is_some(){return Ok(())}
   let old=tx.query_one_raw(stmt("SELECT role,active FROM pharos_agent_registry.channel_memberships WHERE tenant_id=$1 AND channel_id=$2 AND agent_id=$3 FOR UPDATE",vec![self.tenant.tenant.clone().into(),channel.into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
   let changed=if let Some(row)=old {let previous:String=row.try_get("","role").map_err(|_|Error::Unavailable)?;let active:bool=row.try_get("","active").map_err(|_|Error::Unavailable)?;
    if active==enabled&&(!enabled||previous==role){false}else{tx.execute_raw(stmt("UPDATE pharos_agent_registry.channel_memberships SET role=$4,active=$5 WHERE tenant_id=$1 AND channel_id=$2 AND agent_id=$3",vec![self.tenant.tenant.clone().into(),channel.into(),agent.into(),(if enabled {role} else {previous.as_str()}).into(),enabled.into()])).await.map_err(|_|Error::Unavailable)?;true}
   } else if enabled {tx.execute_raw(stmt("INSERT INTO pharos_agent_registry.channel_memberships(tenant_id,channel_id,agent_id,role,active) VALUES($1,$2,$3,$4,true)",vec![self.tenant.tenant.clone().into(),channel.into(),agent.into(),role.into()])).await.map_err(|_|Error::Unavailable)?;true}else{false};
   self.tenant.record(tx,actor,"agent-member",&scope,key,&fp,agent).await?;
   if changed{self.tenant.event(tx,actor,channel,"agent_member_changed",agent).await?}Ok(())
  })
 }
}
impl GenericAgentRegistry {
 /// Ordered discovery is only a candidate set: every binding is rechecked
 /// under the same transaction before any results are returned.
 pub(in crate::business) async fn channels(&self,proof:&GenericAgentProof)->Result<Vec<(String,String)>> {
  if !Arc::ptr_eq(&self.binding,&proof.binding)||proof.tenant!=self.tenant.tenant||proof.capability!="channel.read"{return Err(Error::Denied)}
  with_tx!(&self.tenant,tx,{
   self.check_base(tx,proof,"channel.read").await?;
   let candidates=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_agent_registry.channel_memberships WHERE tenant_id=$1 AND agent_id=$2 AND active ORDER BY channel_id COLLATE \"C\"",vec![proof.tenant.clone().into(),proof.agent.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   let mut result=Vec::with_capacity(candidates.len());
   for candidate in candidates {
    let channel:String=candidate.try_get("","channel_id").map_err(|_|Error::Unavailable)?;
    self.check_effect(tx,proof,&channel,"channel.read").await?;
    let row=tx.query_one_raw(stmt("SELECT title FROM pharos_business.channels WHERE tenant_id=$1 AND channel_id=$2 AND NOT deleted",vec![proof.tenant.clone().into(),channel.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
    result.push((channel,row.try_get("","title").map_err(|_|Error::Unavailable)?));
   }
   Ok(result)
  })
 }
 /// Reuse the canonical task transition under the Agent's live fence. The
 /// receipt key is namespaced by Agent identity so two credentials owned by
 /// one person cannot accidentally share a human or another Agent's key.
 pub(in crate::business) async fn create_task(&self,proof:&GenericAgentProof,channel:&str,thread:&str,key:&str,objective:&str,policy:&str)->Result<TaskRow> {
  if !valid(channel)||!valid(thread)||!valid(key){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{
   self.check_effect(tx,proof,channel,"task.create").await?;
   let open=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND status='open' FOR SHARE",vec![proof.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
   if open.is_none(){return Err(Error::Denied)}
   let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND token_digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if live.is_none(){return Err(Error::Denied)}
   let actor=Actor{principal:proof.owner.clone(),membership:proof.member.clone()};
   let scope=agent_task_scope(&proof.agent);
   self.tenant.create_task_checked_scoped(tx,&actor,channel,thread,key,objective,policy,&scope).await
  })
 }
 /// List only threads in a Channel whose current Agent binding is held for
 /// the duration of this transaction. No caller-supplied actor is accepted.
 pub(in crate::business) async fn threads(&self,proof:&GenericAgentProof,channel:&str)->Result<Vec<(String,String,String)>> {
  if !valid(channel){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{
   self.check_effect(tx,proof,channel,"channel.read").await?;
   let rows=tx.query_all_raw(stmt("SELECT thread_id,title FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 ORDER BY created_at,thread_id COLLATE \"C\"",vec![proof.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
   let mut result=Vec::with_capacity(rows.len());
   for row in rows {result.push((row.try_get("","thread_id").map_err(|_|Error::Unavailable)?,channel.to_owned(),row.try_get("","title").map_err(|_|Error::Unavailable)?));}
   Ok(result)
  })
 }
 /// The supplied Channel is checked against the Thread inside the same fence.
 pub(in crate::business) async fn messages(&self,proof:&GenericAgentProof,channel:&str,thread:&str)->Result<Vec<(String,String,String,String)>> {
  if !valid(channel)||!valid(thread){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{
   self.check_effect(tx,proof,channel,"channel.read").await?;
   let exists=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",vec![proof.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
   if exists.is_none(){return Err(Error::Denied)}
   let rows=tx.query_all_raw(stmt("SELECT message_id,body,author_principal FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 ORDER BY commit_cursor",vec![proof.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
   let mut result=Vec::with_capacity(rows.len());
   for row in rows {result.push((row.try_get("","message_id").map_err(|_|Error::Unavailable)?,channel.to_owned(),row.try_get("","body").map_err(|_|Error::Unavailable)?,row.try_get("","author_principal").map_err(|_|Error::Unavailable)?));}
   Ok(result)
  })
 }
 /// Fixed message effect: identity, credential, capability, Channel membership,
 /// receipt, message and outbox are held in one transaction.
 pub(in crate::business) async fn send(&self,proof:&GenericAgentProof,channel:&str,thread:Option<&str>,body:&str,key:&str)->Result<String>{
  let body=body.trim();if !valid(channel)||!valid(key)||body.is_empty()||body.len()>65536||thread.is_some_and(|x|!valid(x)){return Err(Error::Invalid)}
  with_tx!(&self.tenant,tx,{
   self.check_effect(tx,proof,channel,"channel.post").await?;
   let owner=Actor{principal:proof.owner.clone(),membership:proof.member.clone()};
   let scope=format!("{}:{}{}:{}{}",proof.agent.len(),proof.agent,channel.len(),channel,thread.unwrap_or(""));
   let fp=fingerprint(&["agent-send",&proof.agent,channel,thread.unwrap_or(""),body]);
   if let Some(thread)=thread {let row=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND status='open' FOR SHARE",vec![proof.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;if row.is_none(){return Err(Error::Denied)}}
   let old=self.tenant.replay(tx,&owner,"agent-send",&scope,key,&fp).await?;
   let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2 AND token_digest=$3 AND NOT revoked AND expires_at>clock_timestamp()",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;if live.is_none(){return Err(Error::Denied)}
   if let Some(id)=old{return Ok(id)}
   let cursor=self.tenant.reserve_event(tx,channel).await?;let id=uuid::Uuid::new_v4().to_string();
   tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,commit_cursor) VALUES($1,$2,$3,$4,$5,$6,$7,'agent',$8,$9,$10)",vec![proof.tenant.clone().into(),channel.into(),id.clone().into(),thread.map(str::to_owned).into(),body.into(),proof.owner.clone().into(),proof.member.clone().into(),proof.agent.clone().into(),proof.session.clone().into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
   self.tenant.record(tx,&owner,"agent-send",&scope,key,&fp,&id).await?;
   let entity=thread.map(|t|format!("{t}:{id}")).unwrap_or_else(||id.clone());
   self.tenant.event_at(tx,&owner,channel,cursor,if thread.is_some(){"message_posted"}else{"channel_message_posted"},&entity).await?;Ok(id)
  })
 }
}

#[cfg(test)]
mod contract_tests {
 use super::agent_task_scope;
 #[test]
 fn task_receipt_scope_distinguishes_human_and_each_agent() {
  assert_ne!(agent_task_scope("a"), "");
  assert_ne!(agent_task_scope("a"), agent_task_scope("aa"));
  assert_ne!(agent_task_scope("1:a"), agent_task_scope("a"));
 }
}

/// Fixture-only wrappers own the target lease; ordinary unchecked registry and
/// proof values never escape. A post-check failure is unknown, not rollback.
#[cfg(test)]
pub(in crate::business) struct FixtureOwner { registry:GenericAgentRegistry, actor:Actor, permit:Arc<crate::control::initializer::GenericAgentFixturePermit> }
#[cfg(test)]
pub(in crate::business) struct FixtureAgent { registry:GenericAgentRegistry, proof:GenericAgentProof, permit:Arc<crate::control::initializer::GenericAgentFixturePermit> }
#[cfg(test)]
impl FixtureOwner {
 pub(in crate::business) async fn open(permit:Arc<crate::control::initializer::GenericAgentFixturePermit>,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession)->Result<Self>{
  permit.check(permit.checked()).await.map_err(|_|Error::Unavailable)?;
  let (registry,actor)=GenericAgentRegistry::open_user_fixture(permit.checked(),tenant,proof,&permit).await?;
  permit.check(permit.checked()).await.map_err(|_|Error::Unavailable)?;Ok(Self{registry,actor,permit})
 }
 async fn check(&self)->Result<()> {self.permit.check(self.permit.checked()).await.map_err(|_|Error::Unavailable)}
 pub(in crate::business) async fn register(&self,name:&str,provider:Option<&str>,session:Option<&str>,expires:i64,caps:&[String])->Result<(String,Zeroizing<String>)>{self.check().await?;let value=self.registry.register(&self.actor,name,provider,session,expires,caps).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
 pub(in crate::business) async fn member(&self,channel:&str,agent:&str,role:&str,enabled:bool,key:&str)->Result<()>{self.check().await?;let value=self.registry.change_channel_member(&self.actor,channel,agent,role,enabled,key).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
 pub(in crate::business) async fn revoke(&self,agent:&str)->Result<()>{self.check().await?;let value=self.registry.revoke(&self.actor,agent).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
 pub(in crate::business) async fn hold_revocation(self,agent:&str,entered:tokio::sync::oneshot::Sender<i32>,release:tokio::sync::oneshot::Receiver<()>)->Result<()>{self.check().await?;let value=self.registry.fixture_hold_revocation(&self.actor,agent,entered,release).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
}
#[cfg(test)]
impl FixtureAgent {
 pub(in crate::business) async fn open(permit:Arc<crate::control::initializer::GenericAgentFixturePermit>,tenant:&crate::TenantId,token:&str,cap:&str)->Result<Self>{
  permit.check(permit.checked()).await.map_err(|_|Error::Unavailable)?;
  let (registry,proof)=GenericAgentRegistry::open_agent_fixture(permit.checked(),tenant,token,cap,&permit).await?;
  permit.check(permit.checked()).await.map_err(|_|Error::Unavailable)?;Ok(Self{registry,proof,permit})
 }
 async fn check(&self)->Result<()> {self.permit.check(self.permit.checked()).await.map_err(|_|Error::Unavailable)}
 pub(in crate::business) async fn threads(&self,channel:&str)->Result<Vec<(String,String,String)>>{self.check().await?;let value=self.registry.threads(&self.proof,channel).await;self.check().await?;value}
 pub(in crate::business) async fn messages(&self,channel:&str,thread:&str)->Result<Vec<(String,String,String,String)>>{self.check().await?;let value=self.registry.messages(&self.proof,channel,thread).await;self.check().await?;value}
 pub(in crate::business) async fn send(&self,channel:&str,thread:Option<&str>,body:&str,key:&str)->Result<String>{self.check().await?;let value=self.registry.send(&self.proof,channel,thread,body,key).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
 pub(in crate::business) async fn task(&self,channel:&str,thread:&str,key:&str,objective:&str,policy:&str)->Result<TaskRow>{self.check().await?;let value=self.registry.create_task(&self.proof,channel,thread,key,objective,policy).await;self.check().await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");Error::UnknownCommit})?;value}
 pub(in crate::business) async fn hold_effect(self,channel:&str,entered:tokio::sync::oneshot::Sender<i32>,release:tokio::sync::oneshot::Receiver<()>)->Result<()>{self.check().await?;let value=self.registry.fixture_hold_effect(&self.proof,channel,entered,release).await;self.check().await?;value}
 pub(in crate::business) async fn rejects_other_proof(&self,other:&FixtureAgent,channel:&str)->Result<bool>{self.check().await?;other.check().await?;let result=matches!(self.registry.threads(&other.proof,channel).await,Err(Error::Denied));self.check().await?;other.check().await?;Ok(result)}
}
