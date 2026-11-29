//! Disposable PG18 only; framework identities and channel members are never seeded by SQL.
use super::*;
use better_auth::{AuthConfig,prelude::HttpMethod,server_api::EndpointInput};
use better_auth::seaorm::sea_orm::{ConnectionTrait,TransactionTrait,DbBackend,Statement};
use std::{io::{Read,Seek,SeekFrom},os::unix::fs::{MetadataExt,OpenOptionsExt},path::PathBuf,time::Duration};
use sha2::{Digest,Sha256};
use tracing::instrument::WithSubscriber;
use crate::business::{BusinessError,BusinessLedger};
struct ConfigGuard { path:PathBuf,file:std::fs::File,dev:u64,ino:u64,digest:[u8;32] }
impl ConfigGuard {
 fn open(path:PathBuf)->std::result::Result<(Self,serde_json::Value),()> {
  if !path.is_absolute(){return Err(())}let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
  let fd=file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(&path).map_err(|_|())?;
  if !fd.is_file()||!entry.is_file()||fd.uid()!=unsafe{libc::geteuid()}||fd.mode()&0o7777!=0o600||entry.mode()&0o7777!=0o600||fd.nlink()!=1||entry.nlink()!=1||(fd.dev(),fd.ino())!=(entry.dev(),entry.ino())||fd.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}let data=serde_json::from_slice(&bytes).map_err(|_|())?;let guard=Self{path,file,dev:fd.dev(),ino:fd.ino(),digest:Sha256::digest(&bytes).into()};guard.check()?;Ok((guard,data))
 }
 fn check(&self)->std::result::Result<(),()>{let fd=self.file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(&self.path).map_err(|_|())?;if !fd.is_file()||!entry.is_file()||fd.uid()!=unsafe{libc::geteuid()}||fd.mode()&0o7777!=0o600||entry.mode()&0o7777!=0o600||fd.nlink()!=1||entry.nlink()!=1||(fd.dev(),fd.ino())!=(self.dev,self.ino)||(entry.dev(),entry.ino())!=(self.dev,self.ino)||fd.len()>65536{return Err(())}let mut file=self.file.try_clone().map_err(|_|())?;file.seek(SeekFrom::Start(0)).map_err(|_|())?;let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;let after=self.file.metadata().map_err(|_|())?;let path_after=std::fs::symlink_metadata(&self.path).map_err(|_|())?;if bytes.len()>65536||<[u8;32]>::from(Sha256::digest(&bytes))!=self.digest||(after.dev(),after.ino(),after.len(),after.mtime(),after.mtime_nsec())!=(fd.dev(),fd.ino(),fd.len(),fd.mtime(),fd.mtime_nsec())||(path_after.dev(),path_after.ino())!=(self.dev,self.ino){return Err(())}Ok(())}
}
#[test]
#[ignore="requires a fresh owned PostgreSQL 18 v8 fixture"]
fn pg_membership_real_identity_owner_replay_and_blocking() {let out=super::super::receipt_supervisor::run(run()).expect("owned supervisor");assert!(out.is_ok(),"membership fixture failed; details suppressed")}
async fn run()->std::result::Result<(),()> {
 super::super::receipt_trace::install()?;
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_MEMBERSHIP_CONFIG").ok_or(())?);let (config_guard,cfg)=ConfigGuard::open(path)?;
 let get=|k:&str|cfg.get(k).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());let app=get("app_url")?;let migration=get("migration_url")?;
 let target_guard=super::super::receipt_target_guard::Target::open(&app,&migration)?;target_guard.check()?;
 let mut needles=vec![app.clone(),migration.clone()];for v in [&app,&migration] {let u=url::Url::parse(v).map_err(|_|())?;let p=u.password().filter(|s|!s.is_empty()).ok_or(())?;needles.push(p.into());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
 let guard=super::super::receipt_trace::Guard::new(needles.clone());
 let result:std::result::Result<(),()>=async {
  let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
  if crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?.3!=target_guard.nonce(){return Err(())}target_guard.check()?;config_guard.check()?;
  crate::control::initializer::initialize(crate::control::initializer::ComponentKind::Business,&identity,crate::control::initializer::MigrationCredential(&migration)).await.map_err(|_|())?;
  let config=||AuthConfig::new("synthetic-fixture-secret-0123456789abcdef").base_url("http://localhost:12345").base_path("/auth");
  let ids=super::membership_identity_fixture::create(&identity,config(),needles.clone()).await?;
  let ha=ids.first.headers()?;let hb=ids.second.headers()?;
  let mut secrets=needles.clone();for h in [&ha,&hb] {let text=h.get(axum::http::header::COOKIE).and_then(|v|v.to_str().ok()).ok_or(())?;secrets.push(text.into());if let Some((_,v))=text.split_once('='){secrets.push(v.into())}}
  secrets.push(ids.first.session_id.clone());secrets.push(ids.second.session_id.clone());let cookie_guard=super::super::receipt_trace::Guard::new(secrets);
  let outcome:std::result::Result<(),()>=async {
   let ledger=BusinessLedger::open_postgres(&identity).await.map_err(|_|())?;
   let tenant_a=ledger.provision_postgres(&ids.first.proof,&ids.first.org,"fixture-provision-a").await.map_err(|_|())?;
   let tenant_b=ledger.provision_postgres(&ids.second.proof,&ids.second.org,"fixture-provision-b").await.map_err(|_|())?;
   let owner=ledger.bind_postgres(&tenant_a,ids.first.proof.clone()).await.map_err(|_|())?;
   let channel=owner.create_channel("fixture-channel","Fixture").await.map_err(|_|())?.id;
   let target=&ids.second_member_in_first_org;
   if !matches!(owner.pg_change_human_member(&channel,&ids.second.member,"member",true,"foreign" ).await,Err(BusinessError::Denied)){return Err(())}
   if !matches!(owner.pg_change_human_member(&channel,"missing-target","member",true,"missing").await,Err(BusinessError::Denied)){return Err(())}
   if !matches!(owner.pg_change_human_member(&channel,&ids.first.member,"member",false,"owner-remove").await,Err(BusinessError::Conflict)){return Err(())}
   let second=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
   let auth2=crate::identity::PgSessionAuthority::new(config(),&second).await.map_err(|_|())?;let proof2=auth2.authenticate(&ha).await.map_err(|_|())?.ok_or(())?;
   let ledger2=BusinessLedger::open_postgres(&second).await.map_err(|_|())?;let owner2=ledger2.bind_postgres(&tenant_a,proof2).await.map_err(|_|())?;
   // One pinned checked pool holds the target row; the other must visibly wait.
   let holder=second.database().begin().await.map_err(|_|())?;
   holder.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT id FROM pharos_identity.member WHERE id=$1 FOR UPDATE",vec![target.to_owned().into()])).await.map_err(|_|())?.ok_or(())?;
   let blocker:i32=holder.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
   let actor_db=identity.database();let pid:i32=actor_db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;if pid==blocker{return Err(())}
   let observer=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;let db=observer.database();
   let c=channel.clone();let t=target.to_owned();let mut task=tokio::spawn(async move {owner.pg_change_human_member(&c,&t,"member",true,"add-one").await}.with_current_subscriber());
   let observed=tokio::time::timeout(Duration::from_secs(3),async {loop {let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $2::int = ANY(pg_blocking_pids($1::int)) AS blocked",vec![pid.into(),blocker.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<bool>("","blocked").map_err(|_|())?{return Ok::<(),()>(())}tokio::task::yield_now().await}}).await;
   let rolled=holder.rollback().await.is_ok();let joined=tokio::time::timeout(Duration::from_secs(10),&mut task).await;
   let joined_ok=match joined {Ok(Ok(Ok(())))=>true,Ok(_)=>false,Err(_)=>{task.abort();let _=task.await;false}};
   if !rolled||!matches!(observed,Ok(Ok(())))||!joined_ok{return Err(())}
   let count=||async {let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (SELECT count(*)::bigint FROM pharos_business.receipts WHERE tenant_id=$1 AND operation='human-member') AS receipts,(SELECT count(*)::bigint FROM pharos_business.outbox WHERE tenant_id=$1 AND kind='channel_member_changed') AS events",vec![tenant_a.as_str().into()])).await.map_err(|_|())?.ok_or(())?;Ok::<(i64,i64),()>((row.try_get("","receipts").map_err(|_|())?,row.try_get("","events").map_err(|_|())?))};
   let before=count().await?;if before!=(1,1){return Err(())}
   owner2.pg_change_human_member(&channel,target,"member",true,"add-one").await.map_err(|_|())?;
   if count().await?!=before{return Err(())}
   if !matches!(owner2.pg_change_human_member(&channel,target,"reviewer",true,"add-one").await,Err(BusinessError::Conflict)){return Err(())}
   let bscope=ledger.bind_postgres(&tenant_a,ids.second.proof.clone()).await.map_err(|_|())?;
   if bscope.threads(&channel).await.is_err(){return Err(())}
   let actor=Actor{principal:ids.second.principal.clone(),membership:target.to_owned()};let mut checked=CheckedTenant::open(&identity,&tenant_a,&actor.principal).await.map_err(|_|())?;checked.require_session(&ids.second.session_id);
   if !matches!(checked.worker_review(&actor,&channel,"missing-thread",1,"synthetic",true).await,Err(Error::Denied)){return Err(())}
   if !matches!(bscope.pg_change_human_member(&channel,&ids.first.member,"member",false,"nonowner").await,Err(BusinessError::Denied)){return Err(())}
   owner2.pg_change_human_member(&channel,target,"reviewer",true,"reviewer").await.map_err(|_|())?;
   let actual=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT role,active FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND membership_id=$3",vec![tenant_a.as_str().into(),channel.clone().into(),target.to_owned().into()])).await.map_err(|_|())?.ok_or(())?;
   if actual.try_get::<String>("","role").map_err(|_|())?!="reviewer"||!actual.try_get::<bool>("","active").map_err(|_|())?{return Err(())}
   // Reviewer reaches the task revision check; ordinary member was denied earlier.
   if !matches!(checked.worker_review(&actor,&channel,"missing-thread",1,"synthetic",true).await,Err(Error::Conflict)){return Err(())}
   owner2.pg_change_human_member(&channel,target,"member",false,"remove").await.map_err(|_|())?;
   if bscope.threads(&channel).await.is_ok(){return Err(())}
   owner2.pg_change_human_member(&channel,target,"member",true,"add-one").await.map_err(|_|())?;
   if bscope.threads(&channel).await.is_ok(){return Err(())} // replay never re-adds
   if ledger.bind_postgres(&tenant_b,ids.first.proof.clone()).await.is_ok(){return Err(())}
   // Real framework member removal + re-invitation, not synthetic membership SQL.
   let trusted=crate::identity::build_auth_with_policy(config(),&crate::identity::CheckedIdentity::from(identity.clone()),crate::identity::SignupPolicy::BootstrapOnly).await.map_err(|_|())?;
   let headers=|h:&axum::http::HeaderMap|->std::result::Result<std::collections::HashMap<String,String>,()>{Ok(std::collections::HashMap::from([("cookie".into(),h.get(axum::http::header::COOKIE).and_then(|v|v.to_str().ok()).ok_or(())?.to_owned())]))};
   trusted.call_endpoint(HttpMethod::Post,"/organization/remove-member",EndpointInput{headers:Some(headers(&ha)?),body:Some(serde_json::json!({"organizationId":ids.first.org,"memberIdOrEmail":target})),..Default::default()}).await.map_err(|_|())?;
   let invitation=trusted.call_endpoint(HttpMethod::Post,"/organization/invite-member",EndpointInput{headers:Some(headers(&ha)?),body:Some(serde_json::json!({"organizationId":ids.first.org,"email":"second@fixture.invalid","role":"member"})),..Default::default()}).await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?;
   let invitation_id=invitation["id"].as_str().ok_or(())?;
   let accepted=trusted.call_endpoint(HttpMethod::Post,"/organization/accept-invitation",EndpointInput{headers:Some(headers(&hb)?),body:Some(serde_json::json!({"invitationId":invitation_id})),..Default::default()}).await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?;
   let new_id=accepted["member"]["id"].as_str().ok_or(())?;if new_id==target.as_str(){return Err(())}
   if !matches!(owner2.pg_change_human_member(&channel,target,"member",true,"stale-target").await,Err(BusinessError::Denied)){return Err(())}
   let renewed=ledger.bind_postgres(&tenant_a,ids.second.proof.clone()).await.map_err(|_|())?;if renewed.threads(&channel).await.is_ok(){return Err(())}
   owner2.pg_change_human_member(&channel,new_id,"member",true,"fresh-target").await.map_err(|_|())?;if renewed.threads(&channel).await.is_err(){return Err(())}
   Ok(())
  }.with_subscriber(cookie_guard.subscriber()).await;
  if !cookie_guard.safe_and_observed(){return Err(())}outcome
 }.with_subscriber(guard.subscriber()).await;
 if !guard.safe_and_observed(){return Err(())}target_guard.check()?;config_guard.check()?;result
}
#[cfg(test)]
mod controls {
 use super::*;
 use std::os::unix::fs::PermissionsExt;
 #[test]
 fn config_guard_rejects_content_change_and_path_replacement() {
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("config.json");
  std::fs::write(&path,b"{\"synthetic\":1}").unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
  let (guard,_)=ConfigGuard::open(path.clone()).unwrap();assert!(guard.check().is_ok());
  std::fs::write(&path,b"{\"synthetic\":2}").unwrap();assert!(guard.check().is_err());drop(guard);
  let (guard,_)=ConfigGuard::open(path.clone()).unwrap();let moved=dir.path().join("old.json");std::fs::rename(&path,&moved).unwrap();std::fs::write(&path,b"{\"synthetic\":2}").unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();assert!(guard.check().is_err());
 }
}
