#![cfg(feature="superagent-test")]
//! Test-only genuine Agent/Model fixture. Run each ignored case against a new
//! operator-created PG fixture after exact HumanRequest catalog initialization.
use super::*;
use super::superagent_adapter::{Epoch,SubscriptionVersion,Wake};
use super::superagent_model::ModelSupervisor;
use super::human_deadline_barrier::Deadline;
use super::human_deadline_case::run_deadline_case;
use crate::{identity::PgIdentityStore,TenantId};
use axum::http::{HeaderMap,header};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use serde_json::{json,Value};
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt},path::PathBuf};
use tracing::instrument::WithSubscriber;

struct HumanModel {thread:String}
impl crate::superagent::ModelPort for HumanModel {
 fn turn(&mut self,_:&crate::superagent::Scope,_:&[String])->std::result::Result<crate::superagent::Turn,String> {
  use rig_core::completion::message::{AssistantContent,AssistantMessage};
  crate::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::tool_call("human-call","request_human_input".try_into().map_err(|_|"tool".to_owned())?,json!({"threadId":self.thread,"kind":"choice","question":"Choose","options":[{"id":"yes","label":"Yes"}]}))]))
 }
}
#[tokio::test(flavor="multi_thread",worker_threads=4)]
#[ignore="requires a fresh owned PG fixture, checked HumanRequest schema and no provider"]
async fn waiting_request_lock_crosses_budget_without_consuming(){assert!(fixture(Some(Deadline::Budget)).await.is_ok(),"fixed budget case failed")}
#[tokio::test(flavor="multi_thread",worker_threads=4)]
#[ignore="requires a different fresh owned PG fixture, checked HumanRequest schema and no provider"]
async fn waiting_request_lock_crosses_request_expiry_without_consuming(){assert!(fixture(Some(Deadline::Request)).await.is_ok(),"fixed expiry case failed")}
#[tokio::test(flavor="multi_thread",worker_threads=4)]
#[ignore="requires a different fresh owned PG fixture and checked HumanRequest schema"]
async fn decided_human_wake_consumes_once_without_renewal(){assert!(fixture(None).await.is_ok(),"fixed wake case failed")}
async fn fixture(which:Option<Deadline>)->std::result::Result<(),()> {
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
 let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;let meta=file.metadata().map_err(|_|())?;
 if !path.is_absolute()||!meta.is_file()||meta.uid()!=unsafe{libc::geteuid()}||meta.mode()&0o7777!=0o600||meta.len()>65536{return Err(())}
 let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}
 let v:Value=serde_json::from_slice(&bytes).map_err(|_|())?;let field=|k:&str|v.get(k).and_then(Value::as_str).map(str::to_owned).ok_or(());
 let app=field("app_url")?;let migration=field("migration_url")?;let tenant=field("tenant_a")?;let actor=Actor{principal:field("principal_a")?,membership:field("membership_a")?};
 // The supervisor writes an independently pinned, owned 0600 metadata file.
 let meta_path=PathBuf::from(std::env::var_os("PHAROS_PG_FIXTURE_METADATA").ok_or(())?);
 let mut mf=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&meta_path).map_err(|_|())?;
 let mm=mf.metadata().map_err(|_|())?;if !meta_path.is_absolute()||!mm.is_file()||mm.uid()!=unsafe{libc::geteuid()}||mm.mode()&0o7777!=0o600||mm.len()>65536{return Err(())}
 let mut mb=Vec::new();Read::by_ref(&mut mf).take(65537).read_to_end(&mut mb).map_err(|_|())?;if mb.len()>65536{return Err(())}
 let metadata:Value=serde_json::from_slice(&mb).map_err(|_|())?;
 let meta_field=|k:&str|metadata.get(k).and_then(Value::as_str).ok_or(());
 if meta_field("fixture_kind")?!="owned-synthetic-postgres"||meta_field("host")?!="127.0.0.1"{return Err(())}
 for (raw,role) in [(&app,"app_role"),(&migration,"migration_role")] {
  let u=url::Url::parse(raw).map_err(|_|())?;
  if u.scheme()!="postgresql"||u.host_str()!=Some("127.0.0.1")||u.port().map(u64::from)!=metadata.get("port").and_then(Value::as_u64)||u.username()!=meta_field(role)?||u.path().strip_prefix('/')!=Some(meta_field("database")?)||u.query().is_some()||u.fragment().is_some(){return Err(())}
 }
 let synthetic_token=format!("pha1_{}","37".repeat(32));
 let mut needles=vec![app.clone(),migration.clone(),"human-fixture-session-token".to_owned(),synthetic_token.clone()];
 for raw in [&app,&migration] {let url=url::Url::parse(raw).map_err(|_|())?;let encoded=url.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(encoded.into());let query=format!("p={}",encoded.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(())?.1.into_owned());}
 let guard=crate::identity::PgSecretGuard::new(needles.clone());
 let result:std::result::Result<(),()>=async {
  let identity=PgIdentityStore::open(&app).await.map_err(|_|())?;let tid=TenantId::parse(&tenant).map_err(|_|())?;
  let admin=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
  let binding=admin.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT identity_nonce::text AS nonce,current_database() AS database FROM pharos_business.manifest WHERE singleton".to_owned())).await.map_err(|_|())?.ok_or(())?;
  if binding.try_get::<String>("","nonce").map_err(|_|())?!=meta_field("identity_nonce")?||binding.try_get::<String>("","database").map_err(|_|())?!=meta_field("database")? {return Err(())}
  let holder=crate::identity::control_connect(&app,true).await.map_err(|_|())?;
  let observer=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
  admin.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec!["human-fixture-session".into(),"human-fixture-session-token".into(),actor.principal.clone().into()])).await.map_err(|_|())?;
  let auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-human-fixture-secret-012345").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&identity).await.map_err(|_|())?;
  let mut headers=HeaderMap::new();headers.insert(header::AUTHORIZATION,"Bearer human-fixture-session-token".parse().map_err(|_|())?);let session=auth.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
  let authority=PgAgentAuthority::fixture_owner(&identity,&tid,&session).await.map_err(|_|())?;
  let human=&authority.tenant;let human_binding=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;let channel=human.create_channel(&actor,"Human deadline","human-channel").await.map_err(|_|())?;let thread=human.create_thread(&actor,&channel,"Human deadline","human-thread").await.map_err(|_|())?;
  let (agent_id,bearer)=authority.register_synthetic(&actor,&channel,"fixture-model",1,600,synthetic_token.clone()).await.map_err(|_|())?;
  let mut guarded=needles.clone();guarded.push(bearer.clone());let agent_guard=crate::identity::PgSecretGuard::new(guarded);
  let outcome:std::result::Result<(),()>=async {
   let proof=authority.authenticate(&bearer,&channel).await.map_err(|_|())?;
   let digest="a".repeat(64);authority.issue_subscription(&actor,SubscriptionVersion{id:"human-sub",version:1,channel:&channel,principal:&actor.principal,member:&actor.membership,agent:&agent_id,model:"fixture-model",revision:1,human_allow_members:false,human_max_wait_seconds:60,model_config_digest:&digest,steps:3,tools:1,budget_ms:120000}).await.map_err(|_|())?;
   let wake=Wake{subscription:"human-sub",version:1,config_revision:"1",delivery:"human-delivery",digest:&digest,event:"issues",message:"synthetic wake",max_steps:3,max_tools:1,budget_ms:120000};
   let run=authority.begin(&proof).await.map_err(|_|())?.wake(&proof,&channel,"fixture-model",1,wake).await.map_err(|_|())?;
   let lease:Epoch=authority.begin(&proof).await.map_err(|_|())?.acquire_run(&proof,&channel,"fixture-model",1,&run.run).await.map_err(|_|())?;
   let supervisor=ModelSupervisor::new();authority.run_model_turn(&proof,&channel,"fixture-model",1,&lease,&supervisor,&digest,HumanModel{thread:thread.clone()}).await.map_err(|_|())?;
   authority.begin(&proof).await.map_err(|_|())?.advance_persisted_tool(&proof,&lease).await.map_err(|_|())?;
   let row=admin.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT id,call_id,source_hash,revision FROM pharos_human.requests WHERE tenant=$1 AND run_id=$2 AND state='pending'",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;
   let request:String=row.try_get("","id").map_err(|_|())?;let call:String=row.try_get("","call_id").map_err(|_|())?;
   let source_hash:String=row.try_get("","source_hash").map_err(|_|())?;let revision:i64=row.try_get("","revision").map_err(|_|())?;
   human.human_view(&actor,&human_binding,&channel,&request,revision,&source_hash).await.map_err(|_|())?;
   let answer=pharos_chat::human_requests::Answer{option_id:Some("yes".into()),text:None};
   human.human_decide(&actor,&human_binding,&channel,&request,revision,&source_hash,"human-deadline-decision",&answer).await.map_err(|_|())?;
   if let Some(which)=which {
    run_deadline_case(&authority,&proof,&lease,&call,&tenant,&request,&holder,&observer,&admin,which).await.map_err(|_|())?;
   } else {
    use super::human_wake::HumanWake;
    let before=admin.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT h.intent::text AS intent,r.deadline_at::text AS deadline FROM pharos_human.requests h JOIN pharos_superagent.run r ON (r.tenant,r.id)=(h.tenant,h.run_id) WHERE h.tenant=$1 AND h.id=$2",vec![tenant.clone().into(),request.clone().into()])).await.map_err(|_|())?.ok_or(())?;
    let intent:String=before.try_get("","intent").map_err(|_|())?;let deadline:String=before.try_get("","deadline").map_err(|_|())?;
    if authority.human_wake_once(&proof,&lease).await.map_err(|_|())? != HumanWake::Progress{return Err(())}
    if authority.human_wake_once(&proof,&lease).await.map_err(|_|())? != HumanWake::Idle{return Err(())}
    let after=admin.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT h.intent::text AS intent,r.deadline_at::text AS deadline,r.status,t.state,t.result_message,(SELECT count(*) FROM pharos_human.requests WHERE tenant=h.tenant AND run_id=h.run_id) AS requests,(SELECT count(*) FROM pharos_human.decisions WHERE tenant=h.tenant AND request_id=h.id) AS decisions FROM pharos_human.requests h JOIN pharos_superagent.run r ON (r.tenant,r.id)=(h.tenant,h.run_id) JOIN pharos_superagent.model_tools t ON (t.tenant,t.run,t.call_id)=(h.tenant,h.run_id,h.call_id) WHERE h.tenant=$1 AND h.id=$2",vec![tenant.clone().into(),request.clone().into()])).await.map_err(|_|())?.ok_or(())?;
    if after.try_get::<String>("","intent").map_err(|_|())?!=intent || after.try_get::<String>("","deadline").map_err(|_|())?!=deadline || after.try_get::<String>("","status").map_err(|_|())?!="running" || after.try_get::<String>("","state").map_err(|_|())?!="terminal" || after.try_get::<Option<String>>("","result_message").map_err(|_|())?.is_none() || after.try_get::<i64>("","requests").map_err(|_|())?!=1 || after.try_get::<i64>("","decisions").map_err(|_|())?!=1 {return Err(())}
   }
   supervisor.drain_all().await.map_err(|_|())?;Ok(())
  }.with_subscriber(agent_guard.subscriber()).await;
  if !agent_guard.safe_and_observed(){return Err(())}outcome
 }.with_subscriber(guard.subscriber()).await;
 if !guard.safe_and_observed(){return Err(())}result
}
