//! Fresh, disposable v1 fixture; refusal does not perform or prove migration.
use super::{catalog_v1,store::CheckedTenant};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use std::{cell::Cell,io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::{Path,PathBuf}};
use tracing::instrument::WithSubscriber;
fn private_read(path:&Path)->Result<Vec<u8>,()> {
 let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_|())?;
 let m=file.metadata().map_err(|_|())?;if !path.is_absolute()||!m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.permissions().mode()&0o777!=0o600||m.len()>65536{return Err(())}
 let mut bytes=Vec::new();file.take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}Ok(bytes)
}
#[tokio::test]
#[ignore = "requires fresh isolated PG18 and owned existing synthetic backup sentinel"]
async fn real_v1_nonempty_is_rejected_and_backup_unchanged() {
 let stage=Cell::new("config");
 let result:Result<(),()>=async {
  let config=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_V1_CONFIG").ok_or(())?);
  let v:serde_json::Value=serde_json::from_slice(&private_read(&config)?).map_err(|_|())?;
  let get=|k:&str|v.get(k).and_then(|x|x.as_str()).ok_or(());
  if v.as_object().ok_or(())?.len()!=3{return Err(())}
  let migration=get("migration_url")?;let app=get("app_url")?;let backup=PathBuf::from(get("backup_file")?);
  let backup_before=private_read(&backup)?;if backup_before.is_empty(){return Err(())}
  let mut needles=Vec::new();for raw in [migration,app] {needles.push(raw.to_owned());let u=url::Url::parse(raw).map_err(|_|())?;let p=u.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
  let guard=crate::identity::PgSecretGuard::new(needles);
  let work:Result<(),()>=async {
   stage.set("identity_control");let identity=crate::identity::PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
   let control=crate::control::PgControlStore::initialize(migration,&identity).await.map_err(|_|())?;
   let appdb=identity.database();
   appdb.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES('v1-fixture-user','Fixture','v1-fixture@fixture.invalid',false,now(),now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.organization(id,name,slug,\"createdAt\") VALUES('v1-fixture-org','Fixture','v1-fixture-org',now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES('v1-fixture-member','v1-fixture-org','v1-fixture-user','owner',now())").await.map_err(|_|())?;
   let mapping=control.reserve_org("v1-fixture-user","v1-fixture-org","v1-fixture-request").await.map_err(|_|())?;
   let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
   let owner=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
   stage.set("fixed_v1_seed");owner.execute_unprepared(include_str!("schema_v1.sql")).await.map_err(|_|())?;
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(1,$1::text::uuid,$2,$3,$4)",[id.3.clone().into(),id.0.clone().into(),id.1.clone().into(),id.2.clone().into()])).await.map_err(|_|())?;
   let role=format!("\"{}\"",id.2.replace('"',"\"\""));
   for statement in [format!("GRANT USAGE ON SCHEMA pharos_business TO {role}"),format!("GRANT SELECT ON pharos_business.manifest,pharos_business.tenant_lifecycle TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.tenant_lifecycle TO {role}"),format!("GRANT SELECT,INSERT ON pharos_business.channels,pharos_business.channel_members,pharos_business.threads,pharos_business.messages,pharos_business.receipts,pharos_business.outbox TO {role}"),format!("GRANT UPDATE (next_event) ON pharos_business.channels TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.channel_members TO {role}")] {owner.execute_unprepared(&statement).await.map_err(|_|())?;}
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,'v1-fixture-org',$2,'ready')",[mapping.tenant_id.as_str().into(),id.3.clone().into()])).await.map_err(|_|())?;
   catalog_v1::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   stage.set("v2_open_rejects_v1");
   if CheckedTenant::open(&identity,&mapping.tenant_id,"v1-fixture-user").await.is_ok(){return Err(())}
   catalog_v1::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   let row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.tenant_lifecycle)=1 AND (SELECT format_version FROM pharos_business.manifest)=1 AS unchanged".to_owned())).await.map_err(|_|())?.ok_or(())?;
   if !row.try_get::<bool>("","unchanged").map_err(|_|())?||private_read(&backup)?!=backup_before{return Err(())}Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){stage.set("trace_guard");return Err(())}work
 }.await;
 assert!(result.is_ok(),"v1 rejection fixture failed at {}; details suppressed",stage.get());
}
