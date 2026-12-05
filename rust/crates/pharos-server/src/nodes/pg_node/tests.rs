//! Staging-only replacement fixture. Requires independently provisioned synthetic
//! identity v2, control mapping and Node v2 schemas plus pinned target manifest.
#[path = "peer_ci.rs"]
mod peer_ci;
use super::postgres::{PgNodeStore,NodeCredentialError};
use crate::{identity::{PgIdentityStore,PgSessionAuthority,PgSecretGuard},TenantId};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use ed25519_dalek::{Signer,SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf,sync::Arc};
use tracing::instrument::WithSubscriber;

fn private_read(p:&PathBuf)->Result<Vec<u8>,()> {
 let mut f=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p).map_err(|_|())?;
 let a=f.metadata().map_err(|_|())?;let b=std::fs::symlink_metadata(p).map_err(|_|())?;
 if !p.is_absolute()||!a.is_file()||!b.is_file()||a.uid()!=unsafe{libc::geteuid()}||a.mode()&0o777!=0o600||a.dev()!=b.dev()||a.ino()!=b.ino()||a.len()>65536{return Err(())}
 let mut out=Vec::new();Read::by_ref(&mut f).take(65537).read_to_end(&mut out).map_err(|_|())?;if out.len()>65536{return Err(())}Ok(out)
}
fn verified_url(raw:&str,m:&serde_json::Value,role:&str)->Result<Vec<String>,()> {
 let u=url::Url::parse(raw).map_err(|_|())?;let e=u.password().filter(|s|!s.is_empty()).ok_or(())?;
 let q=format!("p={}",e.replace('+',"%2B"));let decoded=url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned();
 let v=|k:&str|m.get(k).and_then(serde_json::Value::as_str).ok_or(());
 if u.scheme()!="postgresql"||u.host_str()!=Some("127.0.0.1")||v("fixture_kind")?!="owned-synthetic-postgres"||v("host")?!="127.0.0.1"||u.username()!=v(role)?||u.path().strip_prefix('/')!=Some(v("database")?)||u.port().map(u64::from)!=m.get("port").and_then(serde_json::Value::as_u64)||u.query().is_some()||u.fragment().is_some(){return Err(())}
 Ok(vec![raw.into(),e.into(),decoded])
}
#[tokio::test]
#[ignore="requires pinned disposable PG18 identity v2, checked tenant and Node v2"]
async fn pg_node_real_enrollment_quota_and_races(){run(false).await}
#[tokio::test]
#[ignore="requires pinned disposable PG18 identity v2, checked tenant and Node v2"]
async fn pg_node_real_admitted_enrollment_quota_and_races(){run(true).await}
async fn run(admitted:bool){
 let stage=std::cell::Cell::new("config");
 let result:Result<(),()>=async {
  let cfg:serde_json::Value=serde_json::from_slice(&private_read(&PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?))?).map_err(|_|())?;
  let bytes=private_read(&PathBuf::from(std::env::var_os("PHAROS_PG_FIXTURE_MANIFEST").ok_or(())?))?;
  let pin=std::env::var("PHAROS_PG_FIXTURE_MANIFEST_SHA256").map_err(|_|())?;
  use sha2::Digest;if format!("{:x}",sha2::Sha256::digest(&bytes))!=pin{return Err(())}
  let manifest:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
  let get=|k:&str|cfg.get(k).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());
  let app=get("app_url")?;let migration=get("migration_url")?;let tenant=TenantId::parse(&get("tenant_a")?).map_err(|_|())?;let principal=get("principal_a")?;let member=get("membership_a")?;
  let session_token=format!("node-session-{}",uuid::Uuid::new_v4());let session_id=format!("node-session-id-{}",uuid::Uuid::new_v4());
  let node_token=format!("phn1_{}","a".repeat(64));let token2=format!("phn1_{}","b".repeat(64));let token3=format!("phn1_{}","c".repeat(64));let token4=format!("phn1_{}","d".repeat(64));
  let mut needles=verified_url(&app,&manifest,"app_role")?;needles.extend(verified_url(&migration,&manifest,"migration_role")?);needles.extend([session_token.clone(),node_token.clone(),node_token[5..].to_owned(),token2.clone(),token2[5..].to_owned(),token3.clone(),token3[5..].to_owned(),token4.clone(),token4[5..].to_owned()]);
  let guard=PgSecretGuard::new(needles);
  let work:Result<(),()>=async {
   stage.set("identity");let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec![session_id.clone().into(),session_token.clone().into(),principal.clone().into()])).await.map_err(|_|())?;
   let mut workers=Vec::new();let mut seen=std::collections::HashSet::new();let mut pids=Vec::new();let mut starts=Vec::new();let mut worker_dbs=Vec::new();let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {session_token}").parse().map_err(|_|())?);
   for _ in 0..4 {let id=PgIdentityStore::open(&app).await.map_err(|_|())?;let identity_row=id.database().query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pid,backend_start::text AS started FROM pg_catalog.pg_stat_activity WHERE pid=pg_backend_pid()")).await.map_err(|_|())?.ok_or(())?;let pid:i32=identity_row.try_get("","pid").map_err(|_|())?;if !seen.insert(pid){return Err(())}pids.push(pid);starts.push(identity_row.try_get::<String>("","started").map_err(|_|())?);worker_dbs.push(id.database());
    let auth=PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-fixture-secret-0123456789").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&id).await.map_err(|_|())?;
    let session=auth.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;if !session.matches(&id){return Err(())}let node=PgNodeStore::fixture_open(&id).await.map_err(|_|())?;workers.push((node,session)); }
   stage.set("catalog_and_acl");
   let validation_identity=PgIdentityStore::open(&app).await.map_err(|_|())?;let checked_id=crate::control::initializer::checked_identity(&validation_identity).await.map_err(|_|())?;
   if validation_identity.database().execute_unprepared("UPDATE pharos_nodes.manifest SET identity_database='forbidden'").await.is_ok(){return Err(())}
   use better_auth::seaorm::sea_orm::TransactionTrait;
   let drift=owner.begin().await.map_err(|_|())?;
   let changed=drift.execute_unprepared("ALTER TABLE pharos_nodes.manifest DROP CONSTRAINT manifest_format_version_check").await.is_ok()&&drift.execute_unprepared("UPDATE pharos_nodes.manifest SET format_version=1").await.is_ok();
   let rejected=if changed {super::catalog::validate(&drift,&checked_id.1,&checked_id.2,&checked_id.0,&checked_id.3).await.is_err()}else{false};let rolled=drift.rollback().await.is_ok();if !changed||!rejected||!rolled{return Err(())}
   super::catalog::validate(&validation_identity.database(),&checked_id.1,&checked_id.2,&checked_id.0,&checked_id.3).await.map_err(|_|())?;
   if !matches!(workers[1].0.challenge(&workers[0].1,&tenant,"https://fixture.invalid").await,Err(crate::nodes::NodeError::Denied)){return Err(())}
   stage.set("quota");let (count,repeats)=if admitted{(4,5)}else{(20,1)};let barrier=Arc::new(tokio::sync::Barrier::new(count+1));let mut jobs=tokio::task::JoinSet::new();
   for i in 0..count {let (store,session)=workers[i%4].clone();let t=tenant.clone();let b=barrier.clone();jobs.spawn(async move {b.wait().await;let mut out=Vec::new();for _ in 0..repeats{out.push(store.challenge(&session,&t,"https://fixture.invalid").await)}out}.with_current_subscriber());}
   if tokio::time::timeout(std::time::Duration::from_secs(15),barrier.wait()).await.is_err(){jobs.abort_all();while jobs.join_next().await.is_some(){}return Err(())}let quota=tokio::time::timeout(std::time::Duration::from_secs(45),async {let mut success=0;let mut conflict=0;while let Some(job)=jobs.join_next().await {for out in job.map_err(|_|())? {match out {Ok(_)=>success+=1,Err(crate::nodes::NodeError::Conflict)=>conflict+=1,_=>return Err(())}}}if (success,conflict)!=(10,10){return Err(())}Ok::<(),()>(())}).await;
   if !matches!(quota,Ok(Ok(()))){jobs.abort_all();while jobs.join_next().await.is_some(){}return Err(())}
   let n:i64=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2 AND NOT consumed",vec![tenant.as_str().into(),principal.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if n!=10{return Err(())}
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),principal.clone().into()])).await.map_err(|_|())?;
   stage.set("guard_contention");
   for _ in 0..9 {workers[0].0.challenge(&workers[0].1,&tenant,"https://fixture.invalid").await.map_err(|_|())?;}
   let locker=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
   let held=locker.begin().await.map_err(|_|())?;let holder:i32=held.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid")).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
   held.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT principal FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",vec![tenant.as_str().into(),principal.clone().into()])).await.map_err(|_|())?.ok_or(())?;
   let (a,sa)=workers[0].clone();let (b,sb)=workers[1].clone();let (ta,tb)=(tenant.clone(),tenant.clone());
   let mut ja=tokio::spawn(async move {a.challenge(&sa,&ta,"https://fixture.invalid").await}.with_current_subscriber());
   let mut jb=tokio::spawn(async move {b.challenge(&sb,&tb,"https://fixture.invalid").await}.with_current_subscriber());
   let observed=tokio::time::timeout(std::time::Duration::from_secs(15),async {loop {
    let sql="WITH RECURSIVE w(actor,pid,visited,depth) AS (SELECT x,x,ARRAY[x],0 FROM unnest(ARRAY[$1::int,$2::int]) x UNION ALL SELECT w.actor,b.pid,w.visited||b.pid,w.depth+1 FROM w CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(w.pid)) b(pid) WHERE w.depth<16 AND NOT b.pid=ANY(w.visited)) SELECT count(DISTINCT actor)::bigint AS n FROM w WHERE pid=$3 AND depth>0";
    let row=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,sql,vec![pids[0].into(),pids[1].into(),holder.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<i64>("","n").map_err(|_|())?==2{return Ok::<(),()>(())}if ja.is_finished()||jb.is_finished(){return Err(())}tokio::time::sleep(std::time::Duration::from_millis(20)).await;
   }}).await;
   let released=held.rollback().await.is_ok();if !released||!matches!(observed,Ok(Ok(()))){ja.abort();jb.abort();let _=tokio::join!(ja,jb);return Err(())}
   let result=tokio::time::timeout(std::time::Duration::from_secs(20),async {tokio::join!(&mut ja,&mut jb)}).await;
   if result.is_err(){ja.abort();jb.abort();let _=tokio::join!(ja,jb);return Err(())}let (ra,rb)=result.map_err(|_|())?;let (ra,rb)=(ra.map_err(|_|())?,rb.map_err(|_|())?);
   if !matches!((&ra,&rb),(Ok(_),Err(crate::nodes::NodeError::Conflict))|(Err(crate::nodes::NodeError::Conflict),Ok(_))){return Err(())}
   for i in 0..2 {let row=worker_dbs[i].query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pid,backend_start::text AS started FROM pg_catalog.pg_stat_activity WHERE pid=pg_backend_pid()")).await.map_err(|_|())?.ok_or(())?;if row.try_get::<i32>("","pid").map_err(|_|())?!=pids[i]||row.try_get::<String>("","started").map_err(|_|())?!=starts[i]{return Err(())}}
   let n:i64=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2 AND NOT consumed",vec![tenant.as_str().into(),principal.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if n!=10{return Err(())}
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),principal.clone().into()])).await.map_err(|_|())?;
   stage.set("enroll");let (store,session)=&workers[0];let challenge=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;let key=SigningKey::from_bytes(&[7;32]);
   let proof=EnrollmentProof{version:1,server_origin:"https://fixture.invalid".into(),tenant:tenant.as_str().into(),principal:principal.clone(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"fixture-local".into(),public_key:hex::encode(key.verifying_key().as_bytes())};let signature=hex::encode(key.sign(&proof.canonical_bytes().map_err(|_|())?).to_bytes());
   if !matches!(store.enroll_synthetic(session,&tenant,"https://wrong.invalid",&proof,&signature,node_token.clone()).await,Err(crate::nodes::NodeError::Invalid)){return Err(())}
   if !matches!(store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&proof,&"00".repeat(64),node_token.clone()).await,Err(crate::nodes::NodeError::Denied)){return Err(())}
   let (binding,token)=store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&proof,&signature,node_token.clone()).await.map_err(|_|())?;if binding.membership_id!=member||token!=node_token{return Err(())}
   let checked=store.credential_in_tenant(&token,&tenant).await.map_err(|_|())?;if checked.binding().node_id!=binding.node_id{return Err(())}
   let rows=owner.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT row_to_json(c)::text AS value FROM pharos_nodes.credentials c")).await.map_err(|_|())?;
   for row in rows {let value:String=row.try_get("","value").map_err(|_|())?;if value.contains(&token)||value.contains(&token[5..]){return Err(())}}
   let token_columns:i64=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT count(*)::bigint AS n FROM information_schema.columns WHERE table_schema='pharos_nodes' AND table_name='credentials' AND column_name IN ('token','raw_token','bearer')")).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if token_columns!=0{return Err(())}
   let digest_count:i64=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT count(*)::bigint AS n FROM pharos_nodes.credentials WHERE digest=$1",vec![sha2::Sha256::digest(token.as_bytes()).to_vec().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if digest_count!=1{return Err(())}
   if store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&proof,&signature,node_token.clone()).await.is_ok(){return Err(())}
   let challenge2=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;
   let proof2=EnrollmentProof{challenge_id:challenge2.id,nonce:challenge2.nonce,expires_at:challenge2.expires_at,..proof.clone()};let sig2=hex::encode(key.sign(&proof2.canonical_bytes().map_err(|_|())?).to_bytes());
   if !matches!(store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&proof2,&sig2,token2.clone()).await,Err(crate::nodes::NodeError::Conflict)){return Err(())}
   store.revoke(session,&tenant,&binding.node_id).await.map_err(|_|())?;if !matches!(store.credential_in_tenant(&token,&tenant).await,Err(NodeCredentialError::InvalidCredential)){return Err(())}
   let (replacement,new_token)=store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&proof2,&sig2,token2.clone()).await.map_err(|_|())?;
   if replacement.membership_id!=member||new_token!=token2||store.credential_in_tenant(&new_token,&tenant).await.is_err(){return Err(())}
   let foreign=TenantId::parse("foreign-tenant").map_err(|_|())?;if !matches!(store.credential_in_tenant(&new_token,&foreign).await,Err(NodeCredentialError::Denied)){return Err(())}
   let expired=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;
   let old=EnrollmentProof{challenge_id:expired.id.clone(),nonce:expired.nonce,expires_at:1,..proof.clone()};
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_nodes.challenges SET expires=1 WHERE id=$1",vec![expired.id.into()])).await.map_err(|_|())?;
   let oldsig=hex::encode(key.sign(&old.canonical_bytes().map_err(|_|())?).to_bytes());if !matches!(store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&old,&oldsig,node_token.clone()).await,Err(crate::nodes::NodeError::Denied)){return Err(())}
   stage.set("revoke_enroll_race");
   let concurrent=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;
   let race_proof=EnrollmentProof{challenge_id:concurrent.id,nonce:concurrent.nonce,expires_at:concurrent.expires_at,..proof.clone()};
   let race_sig=hex::encode(key.sign(&race_proof.canonical_bytes().map_err(|_|())?).to_bytes());
   let barrier=Arc::new(tokio::sync::Barrier::new(3));let (a,sa)=workers[1].clone();let (b,sb)=workers[2].clone();let (ba,bb)=(barrier.clone(),barrier.clone());let (ta,tb)=(tenant.clone(),tenant.clone());let n=replacement.node_id.clone();let token3a=token3.clone();
   let mut revoke=tokio::spawn(async move {ba.wait().await;a.revoke(&sa,&ta,&n).await}.with_current_subscriber());
   let mut enroll=tokio::spawn(async move {bb.wait().await;b.enroll_synthetic(&sb,&tb,"https://fixture.invalid",&race_proof,&race_sig,token3a).await}.with_current_subscriber());
   if tokio::time::timeout(std::time::Duration::from_secs(15),barrier.wait()).await.is_err(){revoke.abort();enroll.abort();let _=tokio::join!(revoke,enroll);return Err(())}
   let joined=tokio::time::timeout(std::time::Duration::from_secs(10),async {tokio::join!(&mut revoke,&mut enroll)}).await;
   if joined.is_err(){revoke.abort();enroll.abort();let _=tokio::join!(revoke,enroll);return Err(())}
   let (rv,ev)=joined.map_err(|_|())?;if rv.map_err(|_|())?.is_err(){return Err(())}
   match ev.map_err(|_|())? {Ok((_,token))=>{if token!=token3||store.credential_in_tenant(&token3,&tenant).await.is_err(){return Err(())}},Err(crate::nodes::NodeError::Conflict)=>{},_=>return Err(())}
   if !matches!(store.credential_in_tenant(&new_token,&tenant).await,Err(NodeCredentialError::InvalidCredential)){return Err(())}
   stage.set("membership_replacement");
   let new_key=SigningKey::from_bytes(&[8;32]);let fresh=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;
   let fresh_proof=EnrollmentProof{challenge_id:fresh.id,nonce:fresh.nonce,expires_at:fresh.expires_at,public_key:hex::encode(new_key.verifying_key().as_bytes()),..proof.clone()};
   let fresh_sig=hex::encode(new_key.sign(&fresh_proof.canonical_bytes().map_err(|_|())?).to_bytes());store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&fresh_proof,&fresh_sig,token4.clone()).await.map_err(|_|())?;
   if store.credential_in_tenant(&token4,&tenant).await.is_err(){return Err(())}
   let stale=store.challenge(session,&tenant,"https://fixture.invalid").await.map_err(|_|())?;
   let stale_proof=EnrollmentProof{challenge_id:stale.id,nonce:stale.nonce,expires_at:stale.expires_at,..proof.clone()};
   let stale_sig=hex::encode(key.sign(&stale_proof.canonical_bytes().map_err(|_|())?).to_bytes());
   let replacement_member=format!("node-member-{}",uuid::Uuid::new_v4());
   let changed=owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_identity.member SET id=$1 WHERE id=$2 AND \"userId\"=$3",vec![replacement_member.clone().into(),member.clone().into(),principal.clone().into()])).await.map_err(|_|())?.rows_affected();if changed!=1{return Err(())}
   let denied_enroll=matches!(store.enroll_synthetic(session,&tenant,"https://fixture.invalid",&stale_proof,&stale_sig,node_token.clone()).await,Err(crate::nodes::NodeError::Denied));
   let denied_old=matches!(store.credential_in_tenant(&token4,&tenant).await,Err(NodeCredentialError::Denied));
   let restored=owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_identity.member SET id=$1 WHERE id=$2 AND \"userId\"=$3",vec![member.clone().into(),replacement_member.into(),principal.clone().into()])).await.map(|r|r.rows_affected()==1).unwrap_or(false);
   if !restored||!denied_enroll||!denied_old{return Err(())}
   stage.set("membership_barrier");let observer=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;super::postgres::fixture_barrier::replaced_member_wins_before_challenge(store.clone(),session.clone(),tenant.clone(),&member,&owner,&observer).await?;
   stage.set("session_revoke_barrier");super::postgres::fixture_barrier::revoked_session_wins_before_challenge(store.clone(),session.clone(),tenant.clone(),&owner,&observer).await?;
   Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){return Err(())}work
 }.await;
 if result.is_err(){panic!("PG Node checked fixture failed at {}; details suppressed",stage.get())}
}

#[tokio::test]
#[ignore = "requires attested owned synthetic PG18 identity and seeded Node v2"]
async fn pg_node_catalog_live_and_drift() {
    let result: Result<(), ()> = async {
        let cfg: serde_json::Value = serde_json::from_slice(&private_read(&PathBuf::from(
            std::env::var_os("PHAROS_PG_NODE_CATALOG_CONFIG").ok_or(())?,
        ))?).map_err(|_| ())?;
        let manifest_bytes = private_read(&PathBuf::from(
            std::env::var_os("PHAROS_PG_FIXTURE_MANIFEST").ok_or(())?,
        ))?;
        use sha2::Digest;
        let pin = std::env::var("PHAROS_PG_FIXTURE_MANIFEST_SHA256").map_err(|_| ())?;
        if format!("{:x}", sha2::Sha256::digest(&manifest_bytes)) != pin { return Err(()); }
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).map_err(|_| ())?;
        let app = cfg.get("app_url").and_then(serde_json::Value::as_str).ok_or(())?;
        let migration = cfg.get("migration_url").and_then(serde_json::Value::as_str).ok_or(())?;
        let mut needles = verified_url(app, &manifest, "app_role")?;
        needles.extend(verified_url(migration, &manifest, "migration_role")?);
        let guard = PgSecretGuard::new(needles);
        let work: Result<(), ()> = async {
            use better_auth::seaorm::sea_orm::TransactionTrait;
            let identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
            let checked = crate::control::initializer::checked_identity(&identity).await.map_err(|_| ())?;
            let owner = crate::identity::control_connect(migration, false).await.map_err(|_| ())?;
            super::catalog::validate(&identity.database(), &checked.1, &checked.2, &checked.0, &checked.3).await.map_err(|_| ())?;
            super::catalog::validate(&owner, &checked.1, &checked.2, &checked.0, &checked.3).await.map_err(|_| ())?;
            for ddl in ["CREATE TABLE pharos_nodes.extra_probe ()", "ALTER TABLE pharos_nodes.guards DROP CONSTRAINT guards_lock_marker_check", "GRANT UPDATE ON pharos_nodes.guards TO pharos_identity_app"] {
                let tx = owner.begin().await.map_err(|_| ())?;
                let changed = tx.execute_unprepared(ddl).await.is_ok();
                let rejected = changed && super::catalog::validate(&tx, &checked.1, &checked.2, &checked.0, &checked.3).await.is_err();
                let rolled = tx.rollback().await.is_ok();
                if !changed || !rejected || !rolled { return Err(()); }
            }
            super::catalog::validate(&identity.database(), &checked.1, &checked.2, &checked.0, &checked.3).await.map_err(|_| ())?;
            Ok(())
        }.with_subscriber(guard.subscriber()).await;
        if work.is_err() || !guard.safe_and_observed() { return Err(()); }
        Ok(())
    }.await;
    assert!(result.is_ok(), "Node catalog measurement failed");
}
