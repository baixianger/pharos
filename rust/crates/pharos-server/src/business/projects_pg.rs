//! Candidate private child of business::store; the catalog gate is closed.
use super::*;
use crate::identity::{PgAuthenticatedSession,PgIdentityStore};
#[derive(Debug,Clone,PartialEq,Eq)] pub(crate) struct Location {pub host_id:String,pub path:String}
#[derive(Debug,Clone,PartialEq,Eq)] pub(crate) struct Project {pub project_id:String,pub name:String,pub locations:Vec<Location>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub(crate) enum ProjectError {Invalid,Denied,NotFound,LocationConflict,IdempotencyConflict,Unavailable,UnknownCommit}
type PResult<T>=std::result::Result<T,ProjectError>;
pub(crate) struct PgProjects {owner:CheckedTenant,actor:Actor}
fn text_ok(s:&str,max:usize)->bool {!s.is_empty()&&s.len()<=max&&!s.trim().is_empty()&&!s.chars().any(char::is_control)}
fn location_ok(x:&Location)->bool {text_ok(&x.host_id,256)&&text_ok(&x.path,4096)&&x.path.starts_with('/')&&(x.path=="/"||!x.path.ends_with('/'))&&!x.path.contains("//")&&!x.path.split('/').any(|p|p=="."||p=="..")} 
fn auth_error(e:Error)->ProjectError {match e {Error::Invalid=>ProjectError::Invalid,Error::Denied=>ProjectError::Denied,Error::UnknownCommit=>ProjectError::UnknownCommit,_=>ProjectError::Unavailable}}
fn catalog_measured_gate()->PResult<()> {if crate::business::measured_pg::projects() {Ok(())} else {Err(ProjectError::Unavailable)}}
macro_rules! project_tx {($self:expr,$tx:ident,$body:block)=>{{
 let owned=tokio::time::timeout(std::time::Duration::from_secs(10),$self.owner.db.begin()).await.map_err(|_|ProjectError::Unavailable)?.map_err(|_|ProjectError::Unavailable)?;
 let $tx=&owned;
 let result=tokio::time::timeout(std::time::Duration::from_secs(30),async { $self.owner.authorize($tx,&$self.actor).await.map_err(auth_error)?;$body }).await.unwrap_or(Err(ProjectError::Unavailable));
 match result {Ok(value)=>{tokio::time::timeout(std::time::Duration::from_secs(15),owned.commit()).await.map_err(|_|ProjectError::UnknownCommit)?.map_err(|_|ProjectError::UnknownCommit)?;Ok(value)},Err(error)=>{tokio::time::timeout(std::time::Duration::from_secs(5),owned.rollback()).await.map_err(|_|ProjectError::Unavailable)?.map_err(|_|ProjectError::Unavailable)?;Err(error)}}
}}}
impl PgProjects {
 pub(crate) async fn open(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->PResult<Self> {
  if !proof.matches(identity)||!valid(member){return Err(ProjectError::Denied)}catalog_measured_gate()?;Self::fixture_inner(identity,tenant,proof,member).await
 }
 async fn fixture_inner(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->PResult<Self>{
  let mut owner=CheckedTenant::open(identity,tenant,proof.principal()).await.map_err(auth_error)?;owner.require_session(proof.session_id());
  Ok(Self{owner,actor:Actor{principal:proof.principal().into(),membership:member.into()}})
 }
 #[cfg(test)] pub(super) async fn fixture_open(identity:&PgIdentityStore,tenant:&crate::TenantId,proof:&PgAuthenticatedSession,member:&str)->PResult<Self>{if !proof.matches(identity)||!valid(member){return Err(ProjectError::Denied)}Self::fixture_inner(identity,tenant,proof,member).await}
 async fn load(&self,tx:&DatabaseTransaction,id:&str)->PResult<Project>{
  let row=tx.query_one_raw(stmt("SELECT name FROM pharos_projects.projects WHERE tenant=$1 AND project_id=$2",vec![self.owner.tenant.clone().into(),id.into()])).await.map_err(|_|ProjectError::Unavailable)?.ok_or(ProjectError::NotFound)?;
  let rows=tx.query_all_raw(stmt("SELECT host_id,path FROM pharos_projects.checkouts WHERE tenant=$1 AND project_id=$2 ORDER BY host_id,path",vec![self.owner.tenant.clone().into(),id.into()])).await.map_err(|_|ProjectError::Unavailable)?;
  let mut locations=Vec::new();for r in rows {locations.push(Location{host_id:r.try_get("","host_id").map_err(|_|ProjectError::Unavailable)?,path:r.try_get("","path").map_err(|_|ProjectError::Unavailable)?});}
  Ok(Project{project_id:id.into(),name:row.try_get("","name").map_err(|_|ProjectError::Unavailable)?,locations})
 }
 pub(crate) async fn list(&self)->PResult<Vec<Project>> {project_tx!(self,tx,{
  let rows=tx.query_all_raw(stmt("SELECT project_id FROM pharos_projects.projects WHERE tenant=$1 ORDER BY project_id",vec![self.owner.tenant.clone().into()])).await.map_err(|_|ProjectError::Unavailable)?;
  let mut out=Vec::new();for r in rows{let id:String=r.try_get("","project_id").map_err(|_|ProjectError::Unavailable)?;out.push(self.load(tx,&id).await?)}Ok(out)
 })}
 pub(crate) async fn create(&self,key:&str,name:&str,location:Location)->PResult<(Project,bool)> {
  if !text_ok(key,128)||!text_ok(name,256)||!location_ok(&location){return Err(ProjectError::Invalid)}
  project_tx!(self,tx,{
   let row=tx.query_one_raw(stmt("SELECT request_name,host_id,path,project_id FROM pharos_projects.create_receipts WHERE tenant=$1 AND principal=$2 AND request_key=$3",vec![self.owner.tenant.clone().into(),self.actor.principal.clone().into(),key.into()])).await.map_err(|_|ProjectError::Unavailable)?;
   if let Some(row)=row {let old_name:String=row.try_get("","request_name").map_err(|_|ProjectError::Unavailable)?;let host:String=row.try_get("","host_id").map_err(|_|ProjectError::Unavailable)?;let path:String=row.try_get("","path").map_err(|_|ProjectError::Unavailable)?;let id:String=row.try_get("","project_id").map_err(|_|ProjectError::Unavailable)?;if old_name!=name||host!=location.host_id||path!=location.path{return Err(ProjectError::IdempotencyConflict)}return Ok((Project{project_id:id,name:old_name,locations:vec![location]},false))}
   let prior=tx.query_one_raw(stmt("SELECT project_id FROM pharos_projects.checkouts WHERE tenant=$1 AND host_id=$2 AND path=$3",vec![self.owner.tenant.clone().into(),location.host_id.clone().into(),location.path.clone().into()])).await.map_err(|_|ProjectError::Unavailable)?;if prior.is_some(){return Err(ProjectError::LocationConflict)}
   let id=uuid::Uuid::new_v4().to_string();tx.execute_raw(stmt("INSERT INTO pharos_projects.projects(tenant,project_id,name) VALUES($1,$2,$3)",vec![self.owner.tenant.clone().into(),id.clone().into(),name.into()])).await.map_err(|_|ProjectError::Unavailable)?;
   tx.execute_raw(stmt("INSERT INTO pharos_projects.checkouts(tenant,host_id,path,project_id) VALUES($1,$2,$3,$4)",vec![self.owner.tenant.clone().into(),location.host_id.clone().into(),location.path.clone().into(),id.clone().into()])).await.map_err(|_|ProjectError::Unavailable)?;
   tx.execute_raw(stmt("INSERT INTO pharos_projects.create_receipts(tenant,principal,request_key,request_name,host_id,path,project_id) VALUES($1,$2,$3,$4,$5,$6,$7)",vec![self.owner.tenant.clone().into(),self.actor.principal.clone().into(),key.into(),name.into(),location.host_id.clone().into(),location.path.clone().into(),id.clone().into()])).await.map_err(|_|ProjectError::Unavailable)?;
   Ok((Project{project_id:id,name:name.into(),locations:vec![location]},true))
  })
 }
 pub(crate) async fn attach(&self,id:&str,location:Location)->PResult<Project>{
  if uuid::Uuid::parse_str(id).is_err()||!location_ok(&location){return Err(ProjectError::Invalid)}
  project_tx!(self,tx,{
   let row=tx.query_one_raw(stmt("SELECT project_id FROM pharos_projects.projects WHERE tenant=$1 AND project_id=$2 FOR SHARE",vec![self.owner.tenant.clone().into(),id.into()])).await.map_err(|_|ProjectError::Unavailable)?;if row.is_none(){return Err(ProjectError::NotFound)}
   let prior=tx.query_one_raw(stmt("SELECT project_id FROM pharos_projects.checkouts WHERE tenant=$1 AND host_id=$2 AND path=$3",vec![self.owner.tenant.clone().into(),location.host_id.clone().into(),location.path.clone().into()])).await.map_err(|_|ProjectError::Unavailable)?;
   if let Some(row)=prior {let existing:String=row.try_get("","project_id").map_err(|_|ProjectError::Unavailable)?;if existing!=id{return Err(ProjectError::LocationConflict)}}else{tx.execute_raw(stmt("INSERT INTO pharos_projects.checkouts(tenant,host_id,path,project_id) VALUES($1,$2,$3,$4)",vec![self.owner.tenant.clone().into(),location.host_id.clone().into(),location.path.clone().into(),id.into()])).await.map_err(|_|ProjectError::Unavailable)?;}
   self.load(tx,id).await
  })
 }
}
#[cfg(test)] mod validation_tests {
 use super::*;
 #[test] fn checkout_path_validation_preserves_host_scope() {
  assert!(location_ok(&Location{host_id:"host-a".into(),path:"/work/repo".into()}));
  assert!(location_ok(&Location{host_id:"host-b".into(),path:"/".into()}));
  for path in ["relative","/work/../secret","/work//repo","/work/"] {assert!(!location_ok(&Location{host_id:"host-a".into(),path:path.into()}));}
 }
}
