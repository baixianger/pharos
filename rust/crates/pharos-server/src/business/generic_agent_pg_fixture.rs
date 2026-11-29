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
#[derive(Clone)]
struct Stage(std::sync::Arc<std::sync::Mutex<&'static str>>);
impl Stage {
 fn new()->Self { Self(std::sync::Arc::new(std::sync::Mutex::new("init"))) }
 fn set(&self,value:&'static str) { if let Ok(mut g)=self.0.lock() { *g=value; } }
 fn get(&self)->&'static str { self.0.lock().map(|g|*g).unwrap_or("unknown") }
}
#[test]
#[ignore="requires a fresh owned PostgreSQL 18 v8 fixture"]
fn pg_generic_agent_owned_identity_lifecycle_and_fence() {
 let stage=Stage::new();
 let outcome=super::super::receipt_supervisor::run(run(stage.clone()));
 if !matches!(outcome,Ok(Ok(()))) {
  // Every unexpected failure is conservatively unknown: the outer runner
  // must retain owned resources and must not retry automatically.
  eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");
  eprintln!("GENERIC_AGENT_FIXTURE_PHASE={}",stage.get());
  eprintln!("GENERIC_AGENT_INIT_PHASE={}",crate::control::initializer::last_init_phase());
  eprintln!("GENERIC_AGENT_CATALOG_DIAG={}",super::super::generic_agent_catalog::last_diagnostic());
  panic!("generic Agent fixture failed at {}; details suppressed",stage.get());
 }
}
async fn run(stage:Stage)->std::result::Result<(),()> {
 stage.set("trace_install");
 super::super::receipt_trace::install()?;
 stage.set("config_open");
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_GENERIC_AGENT_CONFIG").ok_or(())?);let (config_guard,cfg)=ConfigGuard::open(path)?;
 let get=|k:&str|cfg.get(k).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());let app=get("app_url")?;let migration=get("migration_url")?;
 stage.set("target_open");
 let target_guard=std::sync::Arc::new(super::super::receipt_target_guard::Target::open(&app,&migration)?);target_guard.check()?;
 let mut needles=vec![app.clone(),migration.clone()];for v in [&app,&migration] {let u=url::Url::parse(v).map_err(|_|())?;let p=u.password().filter(|s|!s.is_empty()).ok_or(())?;needles.push(p.into());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
 let guard=super::super::receipt_trace::Guard::new(needles.clone());
 let result:std::result::Result<(),()>=async {
  stage.set("permit_acquire");
  let permit=std::sync::Arc::new(crate::control::initializer::GenericAgentFixturePermit::acquire(target_guard.clone(),&app).await.map_err(|_|())?);
  let identity=permit.checked();
  stage.set("checked_identity");
  if crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?.3!=target_guard.nonce(){return Err(())}target_guard.check()?;config_guard.check()?;
  stage.set("init_business");
  crate::control::initializer::initialize(crate::control::initializer::ComponentKind::Business,&identity,crate::control::initializer::MigrationCredential(&migration)).await.map_err(|_|())?;
  let config=||AuthConfig::new("synthetic-fixture-secret-0123456789abcdef").base_url("http://localhost:12345").base_path("/auth");
  stage.set("identity_fixture_create");
  let ids=super::membership_identity_fixture::create(&identity,config(),needles.clone()).await?;
  let ha=ids.first.headers()?;let hb=ids.second.headers()?;
  let mut secrets=needles.clone();for h in [&ha,&hb] {let text=h.get(axum::http::header::COOKIE).and_then(|v|v.to_str().ok()).ok_or(())?;secrets.push(text.into());if let Some((_,v))=text.split_once('='){secrets.push(v.into())}}
  secrets.push(ids.first.session_id.clone());secrets.push(ids.second.session_id.clone());let cookie_guard=super::super::receipt_trace::Guard::new(secrets);
  let outcome:std::result::Result<(),()>=async {
   use super::generic_agent_registry::{FixtureOwner,FixtureAgent};
   stage.set("init_generic_agent_registry");
   crate::control::initializer::initialize_generic_agent_fixture(&permit,&identity,crate::control::initializer::MigrationCredential(&migration)).await.map_err(|_|())?;
   stage.set("open_business_ledger");
   let ledger=BusinessLedger::open_postgres(&identity).await.map_err(|_|())?;
   stage.set("provision_tenants");
   let tenant=ledger.provision_postgres(&ids.first.proof,&ids.first.org,"generic-tenant").await.map_err(|_|())?;
   let tenant_b=ledger.provision_postgres(&ids.second.proof,&ids.second.org,"generic-tenant-b").await.map_err(|_|())?;
   stage.set("bind_human");
   let human=ledger.bind_postgres(&tenant,ids.first.proof.clone()).await.map_err(|_|())?;
   stage.set("create_channel_thread");
   let channel=human.create_channel("generic-channel","Fixture").await.map_err(|_|())?.id;
   let thread=human.create_thread("generic-thread",&channel,"Fixture thread").await.map_err(|_|())?.id;
   stage.set("open_fixture_owner");
   let owner=FixtureOwner::open(permit.clone(),&tenant,&ids.first.proof).await.map_err(|_|())?;
   let expires=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|())?.as_secs() as i64+3600;
   let caps=vec!["channel.read".to_owned(),"channel.post".to_owned(),"task.create".to_owned()];
   stage.set("register_agent");
   let (agent,token)=owner.register("Fixture agent",Some("fixture"),Some("fixture-session"),expires,&caps).await.map_err(|_|())?;
   let mut token_needles=needles.clone();token_needles.push(token.to_string());token_needles.push(token[5..].to_owned());
   let token_guard=super::super::receipt_trace::Guard::new(token_needles);
   let checks:std::result::Result<(),()>=async {
    stage.set("open_fixture_agent");
    let read=FixtureAgent::open(permit.clone(),&tenant,&token,"channel.read").await.map_err(|_|())?;
    if FixtureAgent::open(permit.clone(),&tenant_b,&token,"channel.read").await.is_ok(){return Err(())}
    if read.threads(&channel).await.is_ok(){return Err(())}
    stage.set("agent_channel_member");
    owner.member(&channel,&agent,"member",true,"join").await.map_err(|_|())?;
    owner.member(&channel,&agent,"member",true,"join").await.map_err(|_|())?;
    if !matches!(owner.member(&channel,&agent,"reviewer",true,"join").await,Err(Error::Conflict)){return Err(())}
    if !read.threads(&channel).await.map_err(|_|())?.iter().any(|row|row.0==thread){return Err(())}
    stage.set("agent_send_replay");
    let write=FixtureAgent::open(permit.clone(),&tenant,&token,"channel.post").await.map_err(|_|())?;
    let message=write.send(&channel,Some(&thread),"synthetic message","send-key").await.map_err(|_|())?;
    if write.send(&channel,Some(&thread),"synthetic message","send-key").await.map_err(|_|())?!=message{return Err(())}
    if !matches!(write.send(&channel,Some(&thread),"changed","send-key").await,Err(Error::Conflict)){return Err(())}
    if !read.messages(&channel,&thread).await.map_err(|_|())?.iter().any(|row|row.0==message){return Err(())}
    stage.set("agent_task_replay");
    let task_scope=FixtureAgent::open(permit.clone(),&tenant,&token,"task.create").await.map_err(|_|())?;
    let task=task_scope.task(&channel,&thread,"task-key","synthetic objective","required").await.map_err(|_|())?;
    let replay=task_scope.task(&channel,&thread,"task-key","synthetic objective","required").await.map_err(|_|())?;
    if task.thread_id!=thread||replay.thread_id!=thread{return Err(())}
    if !matches!(task_scope.task(&channel,&thread,"task-key","changed objective","required").await,Err(Error::Conflict)){return Err(())}
    // Two independently checked pools: an admitted Agent effect holds its
    // transaction while a real human revoke is observed waiting on it.
    stage.set("second_permit_auth");
    let permit2=std::sync::Arc::new(crate::control::initializer::GenericAgentFixturePermit::acquire(target_guard.clone(),&app).await.map_err(|_|())?);
    let second=permit2.checked();
    if permit.check(&second).await.is_ok(){return Err(())}
    let auth=crate::identity::PgSessionAuthority::new(config(),&second).await.map_err(|_|())?;
    let proof=auth.authenticate(&ha).await.map_err(|_|())?.ok_or(())?;
    let owner2=FixtureOwner::open(permit2.clone(),&tenant,&proof).await.map_err(|_|())?;
    let other_read=FixtureAgent::open(permit2.clone(),&tenant,&token,"channel.read").await.map_err(|_|())?;
    if !other_read.rejects_other_proof(&read,&channel).await.map_err(|_|())?{return Err(())}
    stage.set("hold_effect_revoke_block");
    let actor_db=second.database();
    let actor_pid:i32=actor_db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
    let observer=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;let observer_db=observer.database();
    let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=tokio::sync::oneshot::channel();
    let hold_channel=channel.clone();
    let mut held=tokio::spawn(async move{write.hold_effect(&hold_channel,entered_tx,release_rx).await}.with_current_subscriber());
    let held_pid=match tokio::time::timeout(Duration::from_secs(15),entered_rx).await{Ok(Ok(pid))=>pid,_=>{held.abort();let _=held.await;return Err(())}};
    let a=agent.clone();let mut revoke=tokio::spawn(async move{owner2.revoke(&a).await}.with_current_subscriber());
    let observed=tokio::time::timeout(Duration::from_secs(15),async{loop{let row=observer_db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $2::int = ANY(pg_blocking_pids($1::int)) AS blocked",vec![actor_pid.into(),held_pid.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<bool>("","blocked").map_err(|_|())?{return Ok::<(),()>(())}tokio::task::yield_now().await}}).await;
    let released=release_tx.send(()).is_ok();
    let hold_result=match tokio::time::timeout(Duration::from_secs(20),&mut held).await{Ok(Ok(Ok(())))=>true,Ok(_)=>false,Err(_)=>{held.abort();let _=held.await;false}};
    let revoke_result=match tokio::time::timeout(Duration::from_secs(20),&mut revoke).await{Ok(Ok(Ok(())))=>true,Ok(_)=>false,Err(_)=>{revoke.abort();let _=revoke.await;false}};
    if actor_pid==held_pid||!matches!(observed,Ok(Ok(())))||!released||!hold_result||!revoke_result{return Err(())}
    if !matches!(read.threads(&channel).await,Err(Error::Denied)){return Err(())}
    if FixtureAgent::open(permit.clone(),&tenant,&token,"channel.read").await.is_ok(){return Err(())}
    // Reverse order: a real revoke updates under lock first; the Agent send
    // must wait for that exact transaction and then be denied after commit.
    stage.set("register_agent2");
    let (agent2,token2)=owner.register("Second fixture agent",Some("fixture"),Some("fixture-session-2"),expires,&caps).await.map_err(|_|())?;
    let mut more=needles.clone();more.extend([token.to_string(),token2.to_string(),token[5..].to_owned(),token2[5..].to_owned()]);let guard2=super::super::receipt_trace::Guard::new(more);
    let reverse:std::result::Result<(),()>=async {
     // Scan every registry row in memory; never bind or print the plaintext
     // credential, serialized rows, digest or backend errors.
     stage.set("reverse_scan_registry");
     for table in ["manifest","agents","capabilities","channel_memberships"] {
      let sql=format!("SELECT row_to_json(t)::text AS row FROM pharos_agent_registry.{table} t");
      let rows=observer_db.query_all_raw(Statement::from_string(DbBackend::Postgres,sql)).await.map_err(|_|())?;
      for row in rows {let text:String=row.try_get("","row").map_err(|_|())?;if text.contains(token.as_str())||text.contains(token2.as_str())||text.contains(&token[5..])||text.contains(&token2[5..]){return Err(())}}
     }
     for (id,secret) in [(&agent,&token),(&agent2,&token2)] {
      let row=observer_db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT token_digest FROM pharos_agent_registry.agents WHERE tenant_id=$1 AND agent_id=$2",vec![tenant.as_str().into(),id.to_owned().into()])).await.map_err(|_|())?.ok_or(())?;
      let digest:Vec<u8>=row.try_get("","token_digest").map_err(|_|())?;
      if digest.as_slice()!=Sha256::digest(secret.as_bytes()).as_slice()||digest.as_slice()==secret.as_bytes(){return Err(())}
     }
     stage.set("hold_revoke_send_block");
     owner.member(&channel,&agent2,"member",true,"join-two").await.map_err(|_|())?;
     let write2=FixtureAgent::open(permit2.clone(),&tenant,&token2,"channel.post").await.map_err(|_|())?;
     let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=tokio::sync::oneshot::channel();
     let mut revoke_first=tokio::spawn(async move{owner.hold_revocation(&agent2,entered_tx,release_rx).await}.with_current_subscriber());
     let revoke_pid=match tokio::time::timeout(Duration::from_secs(15),entered_rx).await{Ok(Ok(pid))=>pid,_=>{revoke_first.abort();let _=revoke_first.await;return Err(())}};
     let channel2=channel.clone();let thread2=thread.clone();
     let mut send_after=tokio::spawn(async move{write2.send(&channel2,Some(&thread2),"must not commit","revoked-first").await}.with_current_subscriber());
     let seen=tokio::time::timeout(Duration::from_secs(15),async{loop{let row=observer_db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $2::int = ANY(pg_blocking_pids($1::int)) AS blocked",vec![actor_pid.into(),revoke_pid.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<bool>("","blocked").map_err(|_|())?{return Ok::<(),()>(())}tokio::task::yield_now().await}}).await;
     let released=release_tx.send(()).is_ok();
     let revoked=match tokio::time::timeout(Duration::from_secs(20),&mut revoke_first).await{Ok(Ok(Ok(())))=>true,Ok(_)=>false,Err(_)=>{revoke_first.abort();let _=revoke_first.await;false}};
     let denied=match tokio::time::timeout(Duration::from_secs(20),&mut send_after).await{Ok(Ok(Err(Error::Denied)))=>true,Ok(_)=>false,Err(_)=>{send_after.abort();let _=send_after.await;false}};
     if actor_pid==revoke_pid||!matches!(seen,Ok(Ok(())))||!released||!revoked||!denied{return Err(())}
     let count=observer_db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT count(*)::bigint AS n FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND body=$3",vec![tenant.as_str().into(),channel.clone().into(),"must not commit".into()])).await.map_err(|_|())?.ok_or(())?.try_get::<i64>("","n").map_err(|_|())?;
     if count!=0{return Err(())}Ok(())
    }.with_subscriber(guard2.subscriber()).await;
    if !guard2.safe_and_observed(){stage.set("guard2_trace");return Err(())}reverse?;
    Ok(())
   }.with_subscriber(token_guard.subscriber()).await;
   if !token_guard.safe_and_observed(){stage.set("token_guard_trace");return Err(())}checks
  }.with_subscriber(cookie_guard.subscriber()).await;
  if !cookie_guard.safe_and_observed(){stage.set("cookie_guard_trace");return Err(())}outcome
 }.with_subscriber(guard.subscriber()).await;
 if !guard.safe_and_observed(){stage.set("outer_guard_trace");return Err(())}
 stage.set("post_target_config_check");
 target_guard.check()?;config_guard.check()?;
 if result.is_ok() { stage.set("complete"); }
 result
}
