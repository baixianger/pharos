//! Fresh, disposable v3 fixture; refusal does not perform or prove migration.
use super::{catalog_v3,store::CheckedTenant};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement,TransactionTrait};
use std::{cell::Cell,io::{Read,Seek,SeekFrom,Write},os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::{Path,PathBuf}};
use tracing::instrument::WithSubscriber;
fn private_read(path:&Path)->Result<Vec<u8>,()> {
 let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_|())?;
 let m=file.metadata().map_err(|_|())?;if !path.is_absolute()||!m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.permissions().mode()&0o777!=0o600||m.len()>65536{return Err(())}
 let mut bytes=Vec::new();file.take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}Ok(bytes)
}
struct PinnedBackup {path:PathBuf,file:std::fs::File,dev:u64,ino:u64,bytes:Vec<u8>}
impl PinnedBackup {
 fn open(path:PathBuf)->Result<Self,()> {
  let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
  let meta=file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(&path).map_err(|_|())?;
  if !path.is_absolute()||!meta.is_file()||!entry.is_file()||meta.dev()!=entry.dev()||meta.ino()!=entry.ino()||meta.uid()!=unsafe{libc::geteuid()}||meta.permissions().mode()&0o777!=0o600||meta.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.is_empty()||bytes.len()>65536{return Err(())}
  Ok(Self{path,file,dev:meta.dev(),ino:meta.ino(),bytes})
 }
 fn unchanged(&mut self)->bool {
  let Ok(fd)=self.file.metadata() else{return false};let Ok(entry)=std::fs::symlink_metadata(&self.path) else{return false};
  if !fd.is_file()||!entry.is_file()||fd.dev()!=self.dev||fd.ino()!=self.ino||entry.dev()!=self.dev||entry.ino()!=self.ino||fd.uid()!=unsafe{libc::geteuid()}||fd.permissions().mode()&0o777!=0o600||fd.len()>65536{return false}
  if self.file.seek(SeekFrom::Start(0)).is_err(){return false}let mut now=Vec::new();Read::by_ref(&mut self.file).take(65537).read_to_end(&mut now).is_ok()&&now==self.bytes
 }
}
#[test]
fn backup_same_content_replacement_is_rejected() {
 let dir=tempfile::tempdir().unwrap();let original=dir.path().join("backup");let replacement=dir.path().join("replacement");
 for path in [&original,&replacement] {let mut f=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap();f.write_all(b"synthetic-backup").unwrap();}
 let mut pinned=PinnedBackup::open(original.clone()).unwrap();assert!(pinned.unchanged());std::fs::rename(replacement,original).unwrap();assert!(!pinned.unchanged());
}
async fn snapshot_catalog<C:ConnectionTrait>(db:&C,owner:&str,app:&str)->Result<serde_json::Value,()> {
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,include_str!("v3_snapshot_catalog.sql"),[owner.into(),app.into()])).await.map_err(|_|())?.ok_or(())?;
 let raw:String=row.try_get("","value").map_err(|_|())?;let mut value:serde_json::Value=serde_json::from_str(&raw).map_err(|_|())?;value.sort_all_objects();Ok(value)
}
#[tokio::test]
#[ignore = "requires fresh isolated PG18 and owned existing synthetic backup sentinel"]
async fn real_v3_nonempty_is_rejected_and_backup_unchanged() {
 let stage=Cell::new("config");
 let result:Result<(),()>=async {
  let config=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_V3_CONFIG").ok_or(())?);
  let v:serde_json::Value=serde_json::from_slice(&private_read(&config)?).map_err(|_|())?;
  let get=|k:&str|v.get(k).and_then(|x|x.as_str()).ok_or(());
  if v.as_object().ok_or(())?.len()!=3{return Err(())}
  let migration=get("migration_url")?;let app=get("app_url")?;let backup=PathBuf::from(get("backup_file")?);
  let mut pinned_backup=PinnedBackup::open(backup)?;if !pinned_backup.unchanged(){return Err(())}
  let mut needles=Vec::new();for raw in [migration,app] {needles.push(raw.to_owned());let u=url::Url::parse(raw).map_err(|_|())?;let p=u.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
  let guard=crate::identity::PgSecretGuard::new(needles);
  let work:Result<(),()>=async {
   stage.set("identity_control");let identity=crate::identity::PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
   let control=crate::control::PgControlStore::initialize(migration,&identity).await.map_err(|_|())?;
   let appdb=identity.database();
   appdb.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES('v3-fixture-user','Fixture','v3-fixture@fixture.invalid',false,now(),now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.organization(id,name,slug,\"createdAt\") VALUES('v3-fixture-org','Fixture','v3-fixture-org',now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES('v3-fixture-member','v3-fixture-org','v3-fixture-user','owner',now())").await.map_err(|_|())?;
   let mapping=control.reserve_org("v3-fixture-user","v3-fixture-org","v3-fixture-request").await.map_err(|_|())?;
   let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
   let owner=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
   stage.set("fixed_v3_seed");owner.execute_unprepared(include_str!("schema_v3.sql")).await.map_err(|_|())?;
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(3,$1::text::uuid,$2,$3,$4)",[id.3.clone().into(),id.0.clone().into(),id.1.clone().into(),id.2.clone().into()])).await.map_err(|_|())?;
   let role=format!("\"{}\"",id.2.replace('"',"\"\""));
   for statement in [format!("GRANT USAGE ON SCHEMA pharos_business TO {role}"),format!("GRANT SELECT ON pharos_business.manifest,pharos_business.tenant_lifecycle TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.tenant_lifecycle TO {role}"),format!("GRANT SELECT,INSERT ON pharos_business.channels,pharos_business.channel_members,pharos_business.threads,pharos_business.messages,pharos_business.receipts,pharos_business.outbox TO {role}"),format!("GRANT UPDATE (next_event) ON pharos_business.channels TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.channel_members TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.threads TO {role}")] {owner.execute_unprepared(&statement).await.map_err(|_|())?;}
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,'v3-fixture-org',$2,'ready')",[mapping.tenant_id.as_str().into(),id.3.clone().into()])).await.map_err(|_|())?;
   for sql in [
    "INSERT INTO pharos_business.channels(tenant_id,channel_id,title,next_event) VALUES($1,'fixture-channel','Fixture',1)",
    "INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,'fixture-channel','v3-fixture-user','v3-fixture-member','owner')",
    "INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title) VALUES($1,'fixture-channel','fixture-thread','Fixture')",
    "INSERT INTO pharos_business.tasks(tenant_id,channel_id,thread_id,objective,state,revision,review_policy,created_cursor) VALUES($1,'fixture-channel','fixture-thread','Fixture','ready',1,'required',1)",
    "INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,commit_cursor) VALUES($1,'fixture-channel','fixture-message','fixture-thread','Fixture','v3-fixture-user','v3-fixture-member',1)",
    "INSERT INTO pharos_business.receipts(tenant_id,principal_id,membership_id,operation,scope,request_key,fingerprint,object_id) VALUES($1,'v3-fixture-user','v3-fixture-member','fixture','','fixture-key','fixture-fingerprint','fixture-message')",
    "INSERT INTO pharos_business.outbox(tenant_id,channel_id,cursor,kind,entity_id,origin_principal,origin_membership) VALUES($1,'fixture-channel',1,'fixture','fixture-message','v3-fixture-user','v3-fixture-member')"
   ] { owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,sql,[mapping.tenant_id.as_str().into()])).await.map_err(|_|())?; }
   catalog_v3::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   let mut rows_before=Vec::new();
   for table in ["manifest","tenant_lifecycle","channels","channel_members","threads","tasks","messages","receipts","outbox"] {
    let sql=format!("SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb)::text AS rows FROM pharos_business.{table} x");
    let row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,sql)).await.map_err(|_|())?.ok_or(())?;
    let encoded=row.try_get::<String>("","rows").map_err(|_|())?;let parsed:serde_json::Value=serde_json::from_str(&encoded).map_err(|_|())?;if parsed.as_array().is_none_or(Vec::is_empty){return Err(())}rows_before.push(encoded);
   }
   let catalog_before=snapshot_catalog(&owner,&id.1,&id.2).await?;
   // Prove the comparison and ACL validator detect actual rollback-only drift.
   let drift=owner.begin().await.map_err(|_|())?;
   drift.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channels SET title='changed' WHERE tenant_id=$1",[mapping.tenant_id.as_str().into()])).await.map_err(|_|())?;
   let changed=drift.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb)::text AS rows FROM pharos_business.channels x".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get::<String>("","rows").map_err(|_|())?;
   let detected=changed!=rows_before[2];let rolled=drift.rollback().await.is_ok();if !detected||!rolled{return Err(())}
   let drift=owner.begin().await.map_err(|_|())?;
   drift.execute_unprepared(&format!("REVOKE SELECT ON pharos_business.channels FROM {role}")).await.map_err(|_|())?;
   let changed=snapshot_catalog(&drift,&id.1,&id.2).await;let rolled=drift.rollback().await.is_ok();if !rolled||changed.map(|v|v==catalog_before).unwrap_or(true)||snapshot_catalog(&owner,&id.1,&id.2).await?!=catalog_before{return Err(())}
   stage.set("identity_mapping_positive");
   let checked=crate::identity::PgIdentityStore::open(app).await.map_err(|_|())?;
   let actual_id=crate::control::initializer::checked_identity(&checked).await.map_err(|_|())?;if actual_id!=id{return Err(())}
   let checked_control=crate::control::PgControlStore::open(&checked).await.map_err(|_|())?;
   let checked_mapping=checked_control.lookup_reserved_tenant("v3-fixture-user",&mapping.tenant_id).await.map_err(|_|())?;
   if checked_mapping.organization_id!="v3-fixture-org" {return Err(())}
   let version=checked.database().query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT format_version FROM pharos_business.manifest".to_owned())).await.map_err(|_|())?.ok_or(())?;
   if version.try_get::<i32>("","format_version").map_err(|_|())?!=3{return Err(())}
   stage.set("v4_catalog_rejects_v3");
   if !matches!(super::catalog::validate(&checked.database(),&id.1,&id.2).await,Err(super::store::Error::Unavailable)){return Err(())}
   stage.set("v4_open_rejects_v3");
   if !matches!(CheckedTenant::open(&checked,&mapping.tenant_id,"v3-fixture-user").await,Err(super::store::Error::Unavailable)){return Err(())}
   catalog_v3::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   if snapshot_catalog(&owner,&id.1,&id.2).await?!=catalog_before{return Err(())}
   for (index,table) in ["manifest","tenant_lifecycle","channels","channel_members","threads","tasks","messages","receipts","outbox"].into_iter().enumerate() {
    let sql=format!("SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb)::text AS rows FROM pharos_business.{table} x");
    let row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,sql)).await.map_err(|_|())?.ok_or(())?;
    if row.try_get::<String>("","rows").map_err(|_|())? != rows_before[index] {return Err(())}
   }
   let row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.tenant_lifecycle)=1 AND (SELECT format_version FROM pharos_business.manifest)=3 AS unchanged".to_owned())).await.map_err(|_|())?.ok_or(())?;
   if !row.try_get::<bool>("","unchanged").map_err(|_|())?||!pinned_backup.unchanged(){return Err(())}Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){stage.set("trace_guard");return Err(())}work
 }.await;
 assert!(result.is_ok(),"v3 rejection fixture failed at {}; details suppressed",stage.get());
}
