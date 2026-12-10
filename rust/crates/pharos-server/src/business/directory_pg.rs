//! Candidate private child of business::store. No public pool or caller NodeBinding.
use super::*;
use crate::identity::{PgAuthenticatedSession,PgIdentityStore};

#[derive(Clone)]
pub(crate) struct NodeView { pub id:String,pub display_name:String,pub owner:String,pub presence:&'static str,pub last_seen:Option<i64> }
#[derive(Clone)]
pub(crate) struct SessionView { pub node:String,pub session:String,pub owner:String,pub name:String,pub provider:Option<String>,pub project:Option<String>,pub channels:Vec<String>,pub presence:&'static str,pub last_seen:Option<i64> }
pub(crate) struct Publish<'a> {pub session:&'a str,pub name:&'a str,pub provider:Option<&'a str>,pub project:Option<&'a str>,pub channels:&'a [String]}
pub(crate) struct PgDirectory { owner:CheckedTenant, actor:Actor, node:Option<NodeCredential>, #[cfg(test)] fixture_projects:bool }
struct NodeCredential { id:String, digest:Vec<u8> }
fn valid_len(s:&str,n:usize)->bool {!s.is_empty() && s.len()<=n && !s.chars().any(char::is_control)}
fn node_token(s:&str)->bool {s.len()==69 && s.starts_with("phn1_") && hex::decode(&s[5..]).is_ok()}
fn opaque(s:&str)->bool {valid_len(s,128)&&s.bytes().all(|x|x.is_ascii_alphanumeric()||b"-_.~".contains(&x))}
pub(super) fn valid_session_channel(session:&str,channel:&str)->bool {opaque(session)&&opaque(channel)}
fn freshness(last:Option<i64>,now:i64)->&'static str {match last {None=>"unknown",Some(t) if t<=now && now-t<=120=>"recent",Some(_)=>"stale"}}
// Remains closed until exact namespace, privileges, ownership and physical catalog
// have been independently measured against the checked identity instance.
// This release seal remains false until PG18 physical rendering and ACLs have
// been measured independently; replacing it requires a reviewed source change.

async fn directory_catalog_measured_gate(identity:&PgIdentityStore)->Result<()> {
 if !crate::business::measured_pg::directory(){return Err(Error::MissingCapability)}
 let id=crate::control::initializer::checked_identity(identity).await.map_err(|_|Error::Unavailable)?;
 super::directory_catalog::validate(&identity.database(),&id.0,&id.3,&id.1,&id.2).await
}
// Must validate the separately versioned Projects namespace first.
fn projects_catalog_measured_gate()->Result<()> {if crate::business::measured_pg::projects() {Ok(())} else {Err(Error::MissingCapability)}}
impl PgDirectory {
 pub(crate) async fn human(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->Result<Self>{
  if !proof.matches(identity)||!valid(member){return Err(Error::Denied)}
  directory_catalog_measured_gate(identity).await?;Self::human_fixture_inner(identity,tenant,proof,member).await
 }
 async fn human_fixture_inner(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->Result<Self>{
  let mut owner=CheckedTenant::open(identity,tenant,proof.principal()).await?;owner.require_session(proof.session_id());
  Ok(Self{owner,actor:Actor{principal:proof.principal().into(),membership:member.into()},node:None,#[cfg(test)] fixture_projects:false})
 }
 pub(crate) async fn node(identity:&PgIdentityStore,tenant:&crate::TenantId,token:&str)->Result<Self>{
  if !node_token(token){return Err(Error::Denied)}directory_catalog_measured_gate(identity).await?;Self::node_fixture_inner(identity,tenant,token).await
 }
 async fn node_fixture_inner(identity:&PgIdentityStore,tenant:&crate::TenantId,token:&str)->Result<Self>{
  let digest=Sha256::digest(token.as_bytes()).to_vec();
  let rows=identity.database().query_all_raw(stmt("SELECT principal,membership_id,node_id FROM pharos_nodes.credentials WHERE digest=$1 AND tenant=$2 AND NOT revoked LIMIT 2",vec![digest.clone().into(),tenant.as_str().into()])).await.map_err(|_|Error::Unavailable)?;
  if rows.len()!=1{return Err(Error::Denied)}let r=&rows[0];
  let actor=Actor{principal:r.try_get("","principal").map_err(|_|Error::Unavailable)?,membership:r.try_get("","membership_id").map_err(|_|Error::Unavailable)?};
  let id:String=r.try_get("","node_id").map_err(|_|Error::Unavailable)?;
  let owner=CheckedTenant::open(identity,tenant,&actor.principal).await?;
  Ok(Self{owner,actor,node:Some(NodeCredential{id,digest}),#[cfg(test)] fixture_projects:false})
 }
 #[cfg(test)] pub(super) async fn fixture_human(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->Result<Self>{if !proof.matches(identity)||!valid(member){return Err(Error::Denied)}Self::human_fixture_inner(identity,tenant,proof,member).await}
 #[cfg(test)] pub(super) async fn fixture_node(identity:&PgIdentityStore,tenant:&crate::TenantId,token:&str)->Result<Self>{if !node_token(token){return Err(Error::Denied)}let mut value=Self::node_fixture_inner(identity,tenant,token).await?;value.fixture_projects=true;Ok(value)}
 async fn node_lock(&self,tx:&DatabaseTransaction)->Result<&NodeCredential>{
  let n=self.node.as_ref().ok_or(Error::Denied)?;let o=&self.owner;
  o.lock_discovered_members(tx,None,&[self.actor.clone()]).await?;
  let life=tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON (m.tenant_id,m.organization_id)=(t.tenant_id,t.organization_id) WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![o.tenant.clone().into(),o.org.clone().into(),o.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;if life.is_none(){return Err(Error::Denied)}
  let guard=tx.query_one_raw(stmt("SELECT tenant FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",vec![o.tenant.clone().into(),self.actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;if guard.is_none(){return Err(Error::Denied)}
  let cred=tx.query_one_raw(stmt("SELECT node_id FROM pharos_nodes.credentials WHERE digest=$1 AND tenant=$2 AND node_id=$3 AND principal=$4 AND membership_id=$5 AND NOT revoked FOR SHARE",vec![n.digest.clone().into(),o.tenant.clone().into(),n.id.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;if cred.is_none(){return Err(Error::Denied)}
  // Duplicate active node identities are excluded, as in the existing HTTP contract.
  let count:i64=tx.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_nodes.credentials c JOIN pharos_identity.member m ON m.\"organizationId\"=$3 AND m.\"userId\"=c.principal AND m.id=c.membership_id WHERE c.tenant=$1 AND c.node_id=$2 AND NOT c.revoked",vec![o.tenant.clone().into(),n.id.clone().into(),o.org.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get("","n").map_err(|_|Error::Unavailable)?;
  if count!=1{return Err(Error::Denied)}Ok(n)
 }
 pub(crate) async fn heartbeat(&self,name:&str)->Result<i64> {
  if !valid_len(name,200){return Err(Error::Invalid)}let o=&self.owner;
  with_tx!(o,tx,{let n=self.node_lock(tx).await?;
   let row=tx.query_one_raw(stmt("INSERT INTO pharos_directory.presence(tenant,node_id,owner_principal,owner_member,display_name,last_seen) VALUES($1,$2,$3,$4,$5,clock_timestamp()) ON CONFLICT(tenant,node_id) DO UPDATE SET owner_principal=excluded.owner_principal,owner_member=excluded.owner_member,display_name=excluded.display_name,last_seen=excluded.last_seen RETURNING floor(extract(epoch FROM last_seen))::bigint AS seen",vec![o.tenant.clone().into(),n.id.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into(),name.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;row.try_get("","seen").map_err(|_|Error::Unavailable)})
 }
 pub(crate) async fn publish(&self,v:Publish<'_>)->Result<SessionView> {
  if !opaque(v.session)||!valid_len(v.name,200)||v.provider.is_some_and(|p|!valid_len(p,128))||v.channels.len()>100||v.channels.iter().any(|c|!opaque(c)){return Err(Error::Invalid)}
  if let Some(project)=v.project {if !opaque(project){return Err(Error::Invalid)}
   #[cfg(not(test))] projects_catalog_measured_gate()?;
   #[cfg(test)] if !self.fixture_projects {projects_catalog_measured_gate()?;}
  }
  let mut channels=v.channels.to_vec();channels.sort();channels.dedup();if channels.len()!=v.channels.len(){return Err(Error::Invalid)}let o=&self.owner;
  with_tx!(o,tx,{let n=self.node_lock(tx).await?;
   for ch in &channels{o.channel(tx,&self.actor,ch).await?;}
   if let Some(project)=v.project {
    let found=tx.query_one_raw(stmt("SELECT project_id FROM pharos_projects.projects WHERE tenant=$1 AND project_id=$2",vec![o.tenant.clone().into(),project.into()])).await.map_err(|_|Error::Unavailable)?;
    if found.is_none(){return Err(Error::Invalid)}
   }
   tx.execute_raw(stmt("INSERT INTO pharos_directory.sessions(tenant,node_id,session_ref,owner_principal,owner_member,name,provider,project_ref) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(tenant,node_id,session_ref) DO UPDATE SET owner_principal=excluded.owner_principal,owner_member=excluded.owner_member,name=excluded.name,provider=excluded.provider,project_ref=excluded.project_ref",vec![o.tenant.clone().into(),n.id.clone().into(),v.session.into(),self.actor.principal.clone().into(),self.actor.membership.clone().into(),v.name.into(),v.provider.map(str::to_owned).into(),v.project.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?;
   tx.execute_raw(stmt("DELETE FROM pharos_directory.session_channels WHERE tenant=$1 AND node_id=$2 AND session_ref=$3",vec![o.tenant.clone().into(),n.id.clone().into(),v.session.into()])).await.map_err(|_|Error::Unavailable)?;
   for ch in &channels{tx.execute_raw(stmt("INSERT INTO pharos_directory.session_channels(tenant,node_id,session_ref,channel_id) VALUES($1,$2,$3,$4)",vec![o.tenant.clone().into(),n.id.clone().into(),v.session.into(),ch.clone().into()])).await.map_err(|_|Error::Unavailable)?;}
   let row=tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM p.last_seen))::bigint AS seen,floor(extract(epoch FROM clock_timestamp()))::bigint AS now FROM (SELECT 1) q LEFT JOIN pharos_directory.presence p ON p.tenant=$1 AND p.node_id=$2 AND p.owner_principal=$3 AND p.owner_member=$4",vec![o.tenant.clone().into(),n.id.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
   let seen:Option<i64>=row.try_get("","seen").map_err(|_|Error::Unavailable)?;let now:i64=row.try_get("","now").map_err(|_|Error::Unavailable)?;
   Ok(SessionView{node:n.id.clone(),session:v.session.into(),owner:self.actor.principal.clone(),name:v.name.into(),provider:v.provider.map(str::to_owned),project:v.project.map(str::to_owned),channels:channels.clone(),presence:freshness(seen,now),last_seen:seen})})
 }
 pub(crate) async fn remove(&self,session:&str)->Result<()> {
  if !opaque(session){return Err(Error::Invalid)}let o=&self.owner;
  with_tx!(o,tx,{let n=self.node_lock(tx).await?;tx.execute_raw(stmt("DELETE FROM pharos_directory.sessions WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 AND owner_principal=$4 AND owner_member=$5",vec![o.tenant.clone().into(),n.id.clone().into(),session.into(),self.actor.principal.clone().into(),self.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;Ok(())})
 }
}
impl PgDirectory {
 /// Discover candidate owners without authority, then lock every currently
 /// discovered identity in deterministic order together with the real session.
 async fn human_lock(&self,tx:&DatabaseTransaction)->Result<bool>{
  if self.node.is_some(){return Err(Error::Denied)}let o=&self.owner;
  let rows=tx.query_all_raw(stmt("SELECT DISTINCT c.principal,c.membership_id FROM pharos_nodes.credentials c JOIN pharos_identity.member m ON m.\"organizationId\"=$2 AND m.\"userId\"=c.principal AND m.id=c.membership_id WHERE c.tenant=$1 AND NOT c.revoked ORDER BY c.membership_id,c.principal",vec![o.tenant.clone().into(),o.org.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  let mut actors=Vec::new();for r in rows {actors.push(Actor{principal:r.try_get("","principal").map_err(|_|Error::Unavailable)?,membership:r.try_get("","membership_id").map_err(|_|Error::Unavailable)?})}
  o.lock_discovered_members(tx,Some(&self.actor),&actors).await?;
  let life=tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON (m.tenant_id,m.organization_id)=(t.tenant_id,t.organization_id) WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![o.tenant.clone().into(),o.org.clone().into(),o.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;if life.is_none(){return Err(Error::Denied)}
  // After acquiring the tenant fence, reject a changed discovery set rather
  // than using a newly enrolled owner whose membership was never locked.
  let current=tx.query_all_raw(stmt("SELECT DISTINCT c.principal,c.membership_id FROM pharos_nodes.credentials c JOIN pharos_identity.member m ON m.\"organizationId\"=$2 AND m.\"userId\"=c.principal AND m.id=c.membership_id WHERE c.tenant=$1 AND NOT c.revoked ORDER BY c.membership_id,c.principal",vec![o.tenant.clone().into(),o.org.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  let mut actual=Vec::new();for r in current {actual.push((r.try_get::<String>("","membership_id").map_err(|_|Error::Unavailable)?,r.try_get::<String>("","principal").map_err(|_|Error::Unavailable)?));}
  let expected:Vec<_>=actors.iter().map(|a|(a.membership.clone(),a.principal.clone())).collect();if actual!=expected{return Err(Error::Unavailable)}
  // Prevent current credential/channel visibility from changing mid-read.
  tx.query_all_raw(stmt("SELECT digest FROM pharos_nodes.credentials WHERE tenant=$1 AND NOT revoked ORDER BY node_id,principal FOR SHARE",vec![o.tenant.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.channel_members WHERE tenant_id=$1 AND active ORDER BY channel_id,principal_id,membership_id FOR SHARE",vec![o.tenant.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  let session=o.session.as_deref().ok_or(Error::Denied)?;
  let live=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp()",vec![session.into(),self.actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
  if live.is_none(){return Err(Error::Denied)}
  let row=tx.query_one_raw(stmt("SELECT role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 AND id=$3",vec![o.org.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
  let role:String=row.try_get("","role").map_err(|_|Error::Unavailable)?;Ok(role.split(',').map(str::trim).any(|r|matches!(r,"owner"|"admin")))
 }
 pub(crate) async fn node_sessions(&self)->Result<Vec<SessionView>>{
  let o=&self.owner;
  with_tx!(o,tx,{let n=self.node_lock(tx).await?;
   let rows=tx.query_all_raw(stmt("SELECT s.node_id,s.session_ref,s.owner_principal,s.name,s.provider,s.project_ref,floor(extract(epoch FROM p.last_seen))::bigint AS seen,floor(extract(epoch FROM clock_timestamp()))::bigint AS now FROM pharos_directory.sessions s LEFT JOIN pharos_directory.presence p ON (p.tenant,p.node_id)=(s.tenant,s.node_id) WHERE s.tenant=$1 AND s.node_id=$2 ORDER BY s.session_ref LIMIT 201",vec![o.tenant.clone().into(),n.id.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if rows.len()>200{return Err(Error::Unavailable)}
   let mut out=Vec::new();
   for r in rows {
    let session:String=r.try_get("","session_ref").map_err(|_|Error::Unavailable)?;
    let channels=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_directory.session_channels WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 ORDER BY channel_id",vec![o.tenant.clone().into(),n.id.clone().into(),session.clone().into()])).await.map_err(|_|Error::Unavailable)?;
    let mut list=Vec::new();for c in channels{list.push(c.try_get("","channel_id").map_err(|_|Error::Unavailable)?);}
    let seen:Option<i64>=r.try_get("","seen").map_err(|_|Error::Unavailable)?;let now:i64=r.try_get("","now").map_err(|_|Error::Unavailable)?;
    out.push(SessionView{node:r.try_get("","node_id").map_err(|_|Error::Unavailable)?,session,owner:r.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,name:r.try_get("","name").map_err(|_|Error::Unavailable)?,provider:r.try_get("","provider").map_err(|_|Error::Unavailable)?,project:r.try_get("","project_ref").map_err(|_|Error::Unavailable)?,channels:list,presence:freshness(seen,now),last_seen:seen});
   }
   Ok(out)
  })
 }
 pub(crate) async fn list_sessions(&self)->Result<Vec<SessionView>>{
  let o=&self.owner;with_tx!(o,tx,{self.human_lock(tx).await?;
   let rows=tx.query_all_raw(stmt(r#"WITH active AS (
    SELECT c.*,count(*) OVER(PARTITION BY c.node_id) AS copies FROM pharos_nodes.credentials c
    JOIN pharos_identity.member m ON m."organizationId"=$2 AND m."userId"=c.principal AND m.id=c.membership_id
    WHERE c.tenant=$1 AND NOT c.revoked
   ) SELECT s.node_id,s.session_ref,s.owner_principal,s.owner_member,s.name,s.provider,s.project_ref,
    COALESCE((SELECT json_agg(sc.channel_id ORDER BY sc.channel_id)::text FROM pharos_directory.session_channels sc
     JOIN pharos_business.channel_members a ON (a.tenant_id,a.channel_id)=(sc.tenant,sc.channel_id) AND a.principal_id=$3 AND a.membership_id=$4 AND a.active
     JOIN pharos_business.channel_members b ON (b.tenant_id,b.channel_id)=(sc.tenant,sc.channel_id) AND b.principal_id=s.owner_principal AND b.membership_id=s.owner_member AND b.active
     WHERE (sc.tenant,sc.node_id,sc.session_ref)=(s.tenant,s.node_id,s.session_ref)), '[]') AS shared,
    COALESCE((SELECT json_agg(sc.channel_id ORDER BY sc.channel_id)::text FROM pharos_directory.session_channels sc WHERE (sc.tenant,sc.node_id,sc.session_ref)=(s.tenant,s.node_id,s.session_ref)), '[]') AS all_channels,
    floor(extract(epoch FROM p.last_seen))::bigint AS last_seen, floor(extract(epoch FROM clock_timestamp()))::bigint AS now
    FROM pharos_directory.sessions s JOIN active c ON c.tenant=s.tenant AND c.node_id=s.node_id AND c.principal=s.owner_principal AND c.membership_id=s.owner_member AND c.copies=1
    LEFT JOIN pharos_directory.presence p ON (p.tenant,p.node_id,p.owner_principal,p.owner_member)=(s.tenant,s.node_id,s.owner_principal,s.owner_member)
    WHERE s.tenant=$1 ORDER BY s.node_id,s.session_ref"#,vec![o.tenant.clone().into(),o.org.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   let mut out=Vec::new();for r in rows {
    let owner:String=r.try_get("","owner_principal").map_err(|_|Error::Unavailable)?;
    let shared:String=r.try_get("","shared").map_err(|_|Error::Unavailable)?;
    let all:String=r.try_get("","all_channels").map_err(|_|Error::Unavailable)?;
    // Exact membership is checked below for own scope; principal reuse alone is insufficient.
    let owner_member:String=r.try_get("","owner_member").map_err(|_|Error::Unavailable)?;
    let own=owner==self.actor.principal && owner_member==self.actor.membership;
    let channels:Vec<String>=serde_json::from_str(if own {&all}else{&shared}).map_err(|_|Error::Unavailable)?;
    if !own && channels.is_empty(){continue}
    let last:Option<i64>=r.try_get("","last_seen").map_err(|_|Error::Unavailable)?;let now:i64=r.try_get("","now").map_err(|_|Error::Unavailable)?;
    out.push(SessionView{node:r.try_get("","node_id").map_err(|_|Error::Unavailable)?,session:r.try_get("","session_ref").map_err(|_|Error::Unavailable)?,owner,name:r.try_get("","name").map_err(|_|Error::Unavailable)?,provider:r.try_get("","provider").map_err(|_|Error::Unavailable)?,project:r.try_get("","project_ref").map_err(|_|Error::Unavailable)?,channels,presence:freshness(last,now),last_seen:last});
   }Ok(out)})
 }
}
impl PgDirectory {
 pub(crate) async fn list_nodes(&self)->Result<Vec<NodeView>>{
  let o=&self.owner;with_tx!(o,tx,{let admin=self.human_lock(tx).await?;
   let rows=tx.query_all_raw(stmt(r#"WITH active AS (
    SELECT c.*,count(*) OVER(PARTITION BY c.node_id) AS copies FROM pharos_nodes.credentials c
    JOIN pharos_identity.member m ON m."organizationId"=$2 AND m."userId"=c.principal AND m.id=c.membership_id
    WHERE c.tenant=$1 AND NOT c.revoked
   ) SELECT c.node_id,c.principal,COALESCE(p.display_name,c.local_id) AS display_name,
    floor(extract(epoch FROM p.last_seen))::bigint AS last_seen,floor(extract(epoch FROM clock_timestamp()))::bigint AS now
    FROM active c LEFT JOIN pharos_directory.presence p ON (p.tenant,p.node_id,p.owner_principal,p.owner_member)=(c.tenant,c.node_id,c.principal,c.membership_id)
    WHERE c.copies=1 AND ($5 OR (c.principal=$3 AND c.membership_id=$4) OR EXISTS(
     SELECT 1 FROM pharos_directory.sessions s JOIN pharos_directory.session_channels sc ON (sc.tenant,sc.node_id,sc.session_ref)=(s.tenant,s.node_id,s.session_ref)
     JOIN pharos_business.channel_members a ON (a.tenant_id,a.channel_id)=(sc.tenant,sc.channel_id) AND a.principal_id=$3 AND a.membership_id=$4 AND a.active
     JOIN pharos_business.channel_members b ON (b.tenant_id,b.channel_id)=(sc.tenant,sc.channel_id) AND b.principal_id=s.owner_principal AND b.membership_id=s.owner_member AND b.active
     WHERE (s.tenant,s.node_id,s.owner_principal,s.owner_member)=(c.tenant,c.node_id,c.principal,c.membership_id))) ORDER BY c.node_id"#,vec![o.tenant.clone().into(),o.org.clone().into(),self.actor.principal.clone().into(),self.actor.membership.clone().into(),admin.into()])).await.map_err(|_|Error::Unavailable)?;
   let mut out=Vec::new();for r in rows {let last:Option<i64>=r.try_get("","last_seen").map_err(|_|Error::Unavailable)?;let now:i64=r.try_get("","now").map_err(|_|Error::Unavailable)?;out.push(NodeView{id:r.try_get("","node_id").map_err(|_|Error::Unavailable)?,display_name:r.try_get("","display_name").map_err(|_|Error::Unavailable)?,owner:r.try_get("","principal").map_err(|_|Error::Unavailable)?,presence:freshness(last,now),last_seen:last});}Ok(out)})
 }
}
#[cfg(test)] mod validation_tests {
 use super::*;
 #[test] fn ttl_and_opaque_identifiers_match_directory_wire_contract(){
  assert_eq!(freshness(None,200),"unknown");assert_eq!(freshness(Some(80),200),"recent");assert_eq!(freshness(Some(79),200),"stale");assert_eq!(freshness(Some(201),200),"stale");
  assert!(opaque("session_A.1"));assert!(!opaque("session:private"));assert!(!opaque("../path"));
 }
}
/// Discovery is not authority: every subsequent operation locks/rechecks this
/// exact membership together with the opaque session and current tenant mapping.
pub(crate) async fn discover_member(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession)->Result<String>{
 if !proof.matches(identity){return Err(Error::Denied)}
 let owner=CheckedTenant::open(identity,tenant,proof.principal()).await?;
 let rows=owner.db.query_all_raw(stmt("SELECT id FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2",vec![owner.org.clone().into(),proof.principal().into()])).await.map_err(|_|Error::Unavailable)?;
 if rows.len()!=1{return Err(Error::Denied)}rows[0].try_get("","id").map_err(|_|Error::Unavailable)
}
