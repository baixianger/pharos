//! Opaque same-pool capabilities; no SQL pool, arbitrary actor or NodeBinding.
use super::store::{self, directory_pg, projects_pg};
use crate::identity::{PgAuthenticatedSession,PgIdentityStore};
#[derive(Clone)] pub struct PgTenantRegistry {identity:PgIdentityStore}
pub struct PgDirectoryScope(directory_pg::PgDirectory);
pub struct PgProjectsScope(projects_pg::PgProjects);
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub enum DirectoryError {Invalid,Denied,Unavailable,UnknownCommit}
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub enum ProjectRegistryError {Invalid,Denied,NotFound,LocationConflict,IdempotencyConflict,Unavailable,UnknownCommit}
#[derive(Clone,Debug)] pub struct DirectoryNodeView {pub id:String,pub display_name:String,pub owner:String,pub presence:&'static str,pub last_seen:Option<i64>}
#[derive(Clone,Debug)] pub struct DirectorySessionView {pub node:String,pub session:String,pub owner:String,pub name:String,pub provider:Option<String>,pub project:Option<String>,pub channels:Vec<String>,pub presence:&'static str,pub last_seen:Option<i64>}
pub struct DirectoryPublish<'a> {pub session:&'a str,pub name:&'a str,pub provider:Option<&'a str>,pub project:Option<&'a str>,pub channels:&'a [String]}
#[derive(Clone,Debug)] pub struct ProjectCheckout {pub host_id:String,pub path:String}
#[derive(Clone,Debug)] pub struct ProjectView {pub project_id:String,pub name:String,pub locations:Vec<ProjectCheckout>}
fn derr(e:store::Error)->DirectoryError {match e {store::Error::Invalid=>DirectoryError::Invalid,store::Error::Denied=>DirectoryError::Denied,store::Error::UnknownCommit=>DirectoryError::UnknownCommit,_=>DirectoryError::Unavailable}}
fn perr(e:projects_pg::ProjectError)->ProjectRegistryError {use projects_pg::ProjectError as E;match e {E::Invalid=>ProjectRegistryError::Invalid,E::Denied=>ProjectRegistryError::Denied,E::NotFound=>ProjectRegistryError::NotFound,E::LocationConflict=>ProjectRegistryError::LocationConflict,E::IdempotencyConflict=>ProjectRegistryError::IdempotencyConflict,E::Unavailable=>ProjectRegistryError::Unavailable,E::UnknownCommit=>ProjectRegistryError::UnknownCommit}}
fn wire(p:projects_pg::Project)->ProjectView {ProjectView{project_id:p.project_id,name:p.name,locations:p.locations.into_iter().map(|l|ProjectCheckout{host_id:l.host_id,path:l.path}).collect()}}
fn view(s:directory_pg::SessionView)->DirectorySessionView {DirectorySessionView{node:s.node,session:s.session,owner:s.owner,name:s.name,provider:s.provider,project:s.project,channels:s.channels,presence:s.presence,last_seen:s.last_seen}}
impl PgTenantRegistry {
 pub fn new(identity:&PgIdentityStore)->Self {Self{identity:identity.clone()}}
 async fn member(&self,tenant:&crate::TenantId,proof:&PgAuthenticatedSession)->Result<String,DirectoryError> {
  directory_pg::discover_member(&self.identity,tenant,proof).await.map_err(derr)
 }
 pub async fn projects(&self,tenant:&crate::TenantId,proof:&PgAuthenticatedSession)->Result<PgProjectsScope,ProjectRegistryError> {
  let member=self.member(tenant,proof).await.map_err(|e|match e {DirectoryError::Invalid=>ProjectRegistryError::Invalid,DirectoryError::Denied=>ProjectRegistryError::Denied,DirectoryError::Unavailable=>ProjectRegistryError::Unavailable,DirectoryError::UnknownCommit=>ProjectRegistryError::UnknownCommit})?;
  Ok(PgProjectsScope(projects_pg::PgProjects::open(&self.identity,tenant,proof,&member).await.map_err(perr)?))
 }
 pub async fn directory_human(&self,tenant:&crate::TenantId,proof:&PgAuthenticatedSession)->Result<PgDirectoryScope,DirectoryError> {
  let member=self.member(tenant,proof).await?;Ok(PgDirectoryScope(directory_pg::PgDirectory::human(&self.identity,tenant,proof,&member).await.map_err(derr)?))
 }
 pub async fn directory_node(&self,tenant:&crate::TenantId,token:&str)->Result<PgDirectoryScope,DirectoryError> {
  Ok(PgDirectoryScope(directory_pg::PgDirectory::node(&self.identity,tenant,token).await.map_err(derr)?))
 }
}
impl PgProjectsScope {
 pub async fn list(&self)->Result<Vec<ProjectView>,ProjectRegistryError>{Ok(self.0.list().await.map_err(perr)?.into_iter().map(wire).collect())}
 pub async fn create(&self,key:&str,name:&str,location:ProjectCheckout)->Result<(ProjectView,bool),ProjectRegistryError>{let (p,c)=self.0.create(key,name,projects_pg::Location{host_id:location.host_id,path:location.path}).await.map_err(perr)?;Ok((wire(p),c))}
 pub async fn attach(&self,id:&str,location:ProjectCheckout)->Result<ProjectView,ProjectRegistryError>{Ok(wire(self.0.attach(id,projects_pg::Location{host_id:location.host_id,path:location.path}).await.map_err(perr)?))}
}
impl PgDirectoryScope {
 pub async fn heartbeat(&self,name:&str)->Result<i64,DirectoryError>{self.0.heartbeat(name).await.map_err(derr)}
 pub async fn publish(&self,v:DirectoryPublish<'_>)->Result<DirectorySessionView,DirectoryError>{Ok(view(self.0.publish(directory_pg::Publish{session:v.session,name:v.name,provider:v.provider,project:v.project,channels:v.channels}).await.map_err(derr)?))}
 pub async fn remove(&self,session:&str)->Result<(),DirectoryError>{self.0.remove(session).await.map_err(derr)}
 pub async fn list_sessions(&self)->Result<Vec<DirectorySessionView>,DirectoryError>{Ok(self.0.list_sessions().await.map_err(derr)?.into_iter().map(view).collect())}
 pub async fn node_sessions(&self)->Result<Vec<DirectorySessionView>,DirectoryError>{Ok(self.0.node_sessions().await.map_err(derr)?.into_iter().map(view).collect())}
 pub async fn list_nodes(&self)->Result<Vec<DirectoryNodeView>,DirectoryError>{Ok(self.0.list_nodes().await.map_err(derr)?.into_iter().map(|n|DirectoryNodeView{id:n.id,display_name:n.display_name,owner:n.owner,presence:n.presence,last_seen:n.last_seen}).collect())}
}
/// Offline operator entry; caller must stop legacy writers separately.
pub async fn migrate_directory_v1_offline(checked:&PgIdentityStore,migration_url:&str,root:&std::path::Path,lease:&crate::maintenance::ExclusiveMaintenanceLease,backup:&std::path::Path)->Result<(),DirectoryError>{
 super::store::directory_migration::migrate_v1_to_v2(checked,migration_url,root,lease,backup).await.map_err(derr)
}
