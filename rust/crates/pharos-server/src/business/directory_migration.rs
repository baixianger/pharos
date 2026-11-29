//! Explicit operator-only offline migration candidate. Never called at Host startup.
use super::*;
use std::{io::{Read,Write},os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::Path};
use crate::{identity::PgIdentityStore,maintenance::ExclusiveMaintenanceLease};
/// Caller must independently stop legacy writers, which cannot honor Host locks.
/// No secrets or backup content are printed; backup is never removed on failure.
pub(in crate::business) async fn migrate_v1_to_v2(checked:&PgIdentityStore,migration_url:&str,root:&Path,lease:&ExclusiveMaintenanceLease,backup:&Path)->Result<()> {
 if !lease.valid_for_root(root)||!backup.is_absolute(){return Err(Error::Denied)}
 let parent=backup.parent().ok_or(Error::Invalid)?;let pm=std::fs::symlink_metadata(parent).map_err(|_|Error::Unavailable)?;
 if !pm.is_dir()||pm.file_type().is_symlink()||pm.uid()!=unsafe{libc::geteuid()}||pm.permissions().mode()&0o777!=0o700{return Err(Error::Denied)}
 let id=crate::control::initializer::checked_identity(checked).await.map_err(|_|Error::Unavailable)?;
 let migration=crate::identity::control_connect(migration_url,false).await.map_err(|_|Error::Unavailable)?;
 let tx=tokio::time::timeout(std::time::Duration::from_secs(10),migration.begin()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
 let work:Result<()>=tokio::time::timeout(std::time::Duration::from_secs(45),async {
  let identity=tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i",vec![id.0.clone().into(),id.1.clone().into(),id.3.clone().into(),id.2.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
  if !identity.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Denied)}
  let unsafe_role=tx.query_one_raw(stmt("SELECT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls OR EXISTS(SELECT 1 FROM pg_catalog.pg_roles x WHERE x.rolname<>current_user AND x.rolname<>'pg_database_owner' AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER'))) AS bad FROM pg_catalog.pg_roles r WHERE r.rolname=current_user",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
  if unsafe_role.try_get::<bool>("","bad").map_err(|_|Error::Unavailable)?{return Err(Error::Denied)}
  let locked=tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,6) AS ok",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
  if !locked.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}
  tx.execute_unprepared("SET LOCAL lock_timeout='2s'; LOCK TABLE pharos_directory.manifest,pharos_directory.presence,pharos_directory.sessions,pharos_directory.session_channels IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|_|Error::Unavailable)?;
  super::directory_catalog::validate_v1_owner(&tx,&id.0,&id.3,&id.1,&id.2).await?;
  let row=tx.query_one_raw(stmt("SELECT json_build_object('version',1,'identity_nonce',$1::text,'manifest',(SELECT json_agg(x ORDER BY x.singleton) FROM pharos_directory.manifest x),'presence',(SELECT COALESCE(json_agg(x ORDER BY x.tenant,x.node_id),'[]'::json) FROM pharos_directory.presence x),'sessions',(SELECT COALESCE(json_agg(x ORDER BY x.tenant,x.node_id,x.session_ref),'[]'::json) FROM pharos_directory.sessions x),'session_channels',(SELECT COALESCE(json_agg(x ORDER BY x.tenant,x.node_id,x.session_ref,x.channel_id),'[]'::json) FROM pharos_directory.session_channels x))::text AS snapshot",vec![id.3.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
  let data:String=row.try_get("","snapshot").map_err(|_|Error::Unavailable)?;if data.len()>16*1024*1024{return Err(Error::Unavailable)}
  let mut file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(backup).map_err(|_|Error::Unavailable)?;
  file.write_all(data.as_bytes()).and_then(|_|file.sync_all()).map_err(|_|Error::Unavailable)?;drop(file);
  let mut saved=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(backup).map_err(|_|Error::Unavailable)?;
  let meta=saved.metadata().map_err(|_|Error::Unavailable)?;if !meta.is_file()||meta.uid()!=unsafe{libc::geteuid()}||meta.permissions().mode()&0o777!=0o600{return Err(Error::Unavailable)}
  let mut restored=Vec::new();Read::by_ref(&mut saved).take(16*1024*1024+1).read_to_end(&mut restored).map_err(|_|Error::Unavailable)?;
  let restored_json:serde_json::Value=serde_json::from_slice(&restored).map_err(|_|Error::Unavailable)?;let source_json:serde_json::Value=serde_json::from_str(&data).map_err(|_|Error::Unavailable)?;
  if restored_json!=source_json||Sha256::digest(&restored)!=Sha256::digest(data.as_bytes()){return Err(Error::Unavailable)}
  std::fs::File::open(parent).and_then(|f|f.sync_all()).map_err(|_|Error::Unavailable)?;
  tx.execute_unprepared("ALTER TABLE pharos_directory.presence ADD COLUMN lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker); ALTER TABLE pharos_directory.sessions ADD COLUMN lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker); ALTER TABLE pharos_directory.session_channels ADD COLUMN lock_marker boolean NOT NULL DEFAULT true CHECK(lock_marker); ALTER TABLE pharos_directory.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_directory.manifest SET format_version=2; ALTER TABLE pharos_directory.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=2)").await.map_err(|_|Error::Unavailable)?;
  let role=format!("\"{}\"",id.2.replace('"',"\"\""));
  for table in ["presence","sessions","session_channels"] {tx.execute_unprepared(&format!("GRANT UPDATE(lock_marker) ON pharos_directory.{table} TO {role}")).await.map_err(|_|Error::Unavailable)?;}
  super::directory_catalog::validate_v2_owner(&tx,&id.0,&id.3,&id.1,&id.2).await?;Ok(())
 }).await.unwrap_or(Err(Error::Unavailable));
 match work {Ok(())=>tokio::time::timeout(std::time::Duration::from_secs(15),tx.commit()).await.map_err(|_|Error::UnknownCommit)?.map_err(|_|Error::UnknownCommit),Err(e)=>{tokio::time::timeout(std::time::Duration::from_secs(5),tx.rollback()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;Err(e)}}
}
