//! Requires a dedicated pre-initialized v4 fixture and private synthetic configuration.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,DbErr,RuntimeErr,Statement,TransactionTrait};
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf};
fn denied<T>(r:Result<T,DbErr>)->bool {match r {Err(DbErr::Exec(RuntimeErr::SqlxError(e)))|Err(DbErr::Query(RuntimeErr::SqlxError(e)))=>matches!(e.as_ref(),better_auth::seaorm::sea_orm::sqlx::Error::Database(d) if d.code().as_deref()==Some("42501")),_=>false}}
#[tokio::test]
#[ignore = "requires dedicated initialized PG18 v4 and private fixture config"]
async fn v4_app_column_acl_allows_only_declared_updates() {
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_V4_CONFIG").expect("fixture config"));
 let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).unwrap();let m=file.metadata().unwrap();
 assert!(path.is_absolute()&&m.is_file()&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o600&&m.len()<=65536);
 let mut bytes=Vec::new();file.take(65537).read_to_end(&mut bytes).unwrap();assert!(bytes.len()<=65536);
 let config:serde_json::Value=serde_json::from_slice(&bytes).unwrap();let app=config["app_url"].as_str().unwrap();let migration=config["migration_url"].as_str().unwrap();
 let mut needles=Vec::new();for raw in [app,migration] {needles.push(raw.to_owned());let u=url::Url::parse(raw).map_err(|_|()).unwrap();needles.push(u.password().filter(|p|!p.is_empty()).unwrap().to_owned());}
 let guard=crate::identity::PgSecretGuard::new(needles);
 use tracing::instrument::WithSubscriber;
 async {
  let identity=crate::identity::PgIdentityStore::open(app).await.map_err(|_|()).expect("checked identity");
  let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|()).expect("identity binding");
  let db=identity.database();super::catalog::validate(&db,&id.1,&id.2).await.expect("v4 catalog");
  for sql in ["SELECT 1 FROM pharos_business.worker_grants FOR UPDATE", "UPDATE pharos_business.worker_grants SET lock_marker=lock_marker,session_ref=session_ref,project_ref=project_ref,expires_at=expires_at,revision=revision,enabled=enabled WHERE false", "UPDATE pharos_business.worker_attempts SET state=state,lease_epoch=lease_epoch,lease_expires=lease_expires,result=result WHERE false", "UPDATE pharos_business.tasks SET state=state,revision=revision,result=result WHERE false"] {
   let tx=db.begin().await.map_err(|_|()).expect("transaction");tx.execute_raw(Statement::from_string(DbBackend::Postgres,sql.to_owned())).await.map_err(|_|()).expect("allowed privilege");tx.rollback().await.map_err(|_|()).expect("rollback");
  }
  for sql in ["UPDATE pharos_business.worker_grants SET tenant_id=tenant_id WHERE false", "UPDATE pharos_business.worker_grants SET grant_id=grant_id WHERE false", "UPDATE pharos_business.worker_attempts SET operation_id=operation_id WHERE false", "UPDATE pharos_business.tasks SET objective=objective WHERE false", "DELETE FROM pharos_business.worker_grants WHERE false", "DELETE FROM pharos_business.worker_attempts WHERE false", "DELETE FROM pharos_business.worker_reviews WHERE false"] {
   let tx=db.begin().await.map_err(|_|()).expect("transaction");assert!(denied(tx.execute_raw(Statement::from_string(DbBackend::Postgres,sql.to_owned())).await));tx.rollback().await.map_err(|_|()).expect("rollback");
  }
 }.with_subscriber(guard.subscriber()).await;
 assert!(guard.safe_and_observed());
}
