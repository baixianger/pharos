//! Requires a fresh isolated v4 fixture with two ready tenants and no Node schema.
use super::store::{Actor,CheckedTenant,Error,WorkerScope};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use ed25519_dalek::{Signer,SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use tracing::instrument::WithSubscriber;
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf};

// Canonical comparison stays inside the process; no identities, keys or rows
// are emitted in an assertion or test log.
async fn canonical(db:&better_auth::seaorm::sea_orm::DatabaseConnection,tenant:&str)->Result<String,()> {
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
  "SELECT jsonb_build_object('tasks',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM pharos_business.tasks t WHERE tenant_id=$1),'attempts',(SELECT COALESCE(jsonb_agg(to_jsonb(a) ORDER BY to_jsonb(a)::text),'[]'::jsonb) FROM pharos_business.worker_attempts a WHERE tenant_id=$1),'receipts',(SELECT COALESCE(jsonb_agg(to_jsonb(r) ORDER BY to_jsonb(r)::text),'[]'::jsonb) FROM pharos_business.receipts r WHERE tenant_id=$1),'outbox',(SELECT COALESCE(jsonb_agg(to_jsonb(o) ORDER BY to_jsonb(o)::text),'[]'::jsonb) FROM pharos_business.outbox o WHERE tenant_id=$1))::text AS snapshot",vec![tenant.into()])).await.map_err(|_|())?.ok_or(())?;
 row.try_get("","snapshot").map_err(|_|())
}

// Exercises a real dispatch transaction paused after its durable writes, while
// a second checked connection attempts the fixed read-only receipt lookup.
async fn pending_dispatch_lookup(
 identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,session:&crate::identity::PgAuthenticatedSession,
 app_url:&str, db:&better_auth::seaorm::sea_orm::DatabaseConnection,thread:&str,node:&str,key:&str,commit:bool,
)->Result<Option<String>,()> {
 use super::store::{receipt_test_gate,ReceiptTestGate};
 use super::store::human_worker::{receipt_observer,ReceiptObserve,PgHumanWorker};
 let writer=PgHumanWorker::open(identity,tenant,session).await.map_err(|_|())?;
 // A fresh checked pool and freshly authenticated session are required: the
 // identity pool is single-connection, so a clone cannot observe DB blocking.
 let identity_reader=crate::identity::PgIdentityStore::open(app_url).await.map_err(|_|())?;
 let reader_auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&identity_reader).await.map_err(|_|())?;
 let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,"Bearer worker-test-session-token".parse().map_err(|_|())?);
 let reader_session=reader_auth.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
 if reader_session.principal()!=session.principal(){return Err(())}
 let reader=PgHumanWorker::open(&identity_reader,tenant,&reader_session).await.map_err(|_|())?;
 let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=tokio::sync::oneshot::channel();
 {let mut slot=receipt_test_gate().lock().map_err(|_|())?;if slot.is_some(){return Err(())}*slot=Some(ReceiptTestGate{tenant:tenant.as_str().into(),thread:thread.into(),key:key.into(),entered:entered_tx,release:release_rx});}
 let (observed_tx,observed_rx)=tokio::sync::oneshot::channel();
 {let mut slot=receipt_observer().lock().map_err(|_|())?;if slot.is_some(){receipt_test_gate().lock().map_err(|_|())?.take();return Err(())}*slot=Some(ReceiptObserve{tenant:tenant.as_str().into(),thread:thread.into(),key:key.into(),entered:observed_tx});}
 let (tw,nw,kw)=(thread.to_owned(),node.to_owned(),key.to_owned());
 let mut writer_task=tokio::spawn(async move {writer.dispatch(&kw,&tw,&nw,"grant-one",1).await});
 let holder=tokio::time::timeout(std::time::Duration::from_secs(10),entered_rx).await.ok().and_then(Result::ok);
 if holder.is_none(){drop(release_tx);if tokio::time::timeout(std::time::Duration::from_secs(45),&mut writer_task).await.is_err(){writer_task.abort();let _=writer_task.await;}receipt_observer().lock().map_err(|_|())?.take();receipt_test_gate().lock().map_err(|_|())?.take();return Err(())}
 let (tr,nr,kr)=(thread.to_owned(),node.to_owned(),key.to_owned());
 let mut reader_task=tokio::spawn(async move {reader.dispatch_receipt(&kr,&tr,&nr,"grant-one",1).await});
 let waiter=tokio::time::timeout(std::time::Duration::from_secs(10),observed_rx).await.ok().and_then(Result::ok);
 let blocked=if let Some(waiter)=waiter {let holder=holder.unwrap();if waiter==holder {false} else {tokio::time::timeout(std::time::Duration::from_secs(10),async {
   let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT backend_start::text AS started FROM pg_stat_activity WHERE pid=$1",vec![waiter.into()])).await.map_err(|_|())?.ok_or(())?;
   let start:String=row.try_get("","started").map_err(|_|())?;
   loop {let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND backend_start=$2::timestamptz AND $3=ANY(pg_blocking_pids(pid))) AS blocked",vec![waiter.into(),start.clone().into(),holder.into()])).await.map_err(|_|())?.ok_or(())?;let blocked:bool=row.try_get("","blocked").map_err(|_|())?;if blocked{return Ok::<(),()>(())}tokio::time::sleep(std::time::Duration::from_millis(20)).await;}
 }).await.ok().and_then(Result::ok).is_some()}}else{false};
 let _=release_tx.send(commit && blocked);
 let writer_join=tokio::time::timeout(std::time::Duration::from_secs(45),&mut writer_task).await;
 if writer_join.is_err(){writer_task.abort();let _=writer_task.await;}
 let reader_join=tokio::time::timeout(std::time::Duration::from_secs(45),&mut reader_task).await;
 if reader_join.is_err(){reader_task.abort();let _=reader_task.await;}
 let writer_result=writer_join.map_err(|_|())?.map_err(|_|())?;let reader_result=reader_join.map_err(|_|())?.map_err(|_|())?.map_err(|_|())?;
 if !blocked{return Err(())}
 if commit {let id=writer_result.map_err(|_|())?;if reader_result.as_ref()!=Some(&id){return Err(())}Ok(Some(id))}
 else {if writer_result.is_ok()||reader_result.is_some(){return Err(())}Ok(None)}
}

#[tokio::test]
#[ignore = "requires a disposable PG18 v4 business fixture and no Node schema"]
async fn task_operation_namespace_replay_and_invalid_first_claim() {
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
 let mut config_file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|()).unwrap();
 let meta=config_file.metadata().map_err(|_|()).unwrap();
 assert!(path.is_absolute()&&meta.is_file()&&meta.uid()==unsafe{libc::geteuid()}&&meta.permissions().mode()&0o777==0o600&&meta.len()<=65536);
 let mut bytes=Vec::new();Read::by_ref(&mut config_file).take(65537).read_to_end(&mut bytes).map_err(|_|()).unwrap();assert!(bytes.len()<=65536);
 let v:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|()).unwrap();
 let get=|k:&str|v.get(k).and_then(|x|x.as_str()).expect("fixture field").to_owned();
 let migration=get("migration_url");let app=get("app_url");let tenant=get("tenant_a");
 let mut needles=vec!["worker-test-session-token".to_owned(),"synthetic-node-session-secret-012345".to_owned()];for raw in [&migration,&app] {needles.push(raw.clone());let parsed=url::Url::parse(raw).map_err(|_|()).unwrap();let encoded=parsed.password().filter(|p|!p.is_empty()).ok_or(()).unwrap();needles.push(encoded.to_owned());let query=format!("p={}",encoded.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(()).unwrap().1.into_owned());}
 let guard=crate::identity::PgSecretGuard::new(needles);
 let outcome:Result<(),()>=async {
 let actor=Actor{principal:get("principal_a"),membership:get("membership_a")};
 let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|()).unwrap();
 let tenant_id=crate::TenantId::parse(&tenant).map_err(|_|()).unwrap();
 crate::nodes::PgNodeStore::initialize(&migration,&identity).await.map_err(|_|()).unwrap();
 let nodes=crate::nodes::PgNodeStore::open(&identity).await.map_err(|_|()).unwrap();
 let db=crate::identity::control_connect(&migration,false).await.map_err(|_|()).unwrap();
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec!["worker-test-session".into(),"worker-test-session-token".into(),actor.principal.clone().into()])).await.map_err(|_|()).unwrap();
 let auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&identity).await.map_err(|_|()).unwrap();
 let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,"Bearer worker-test-session-token".parse().map_err(|_|()).unwrap());
 let session=auth.authenticate(&headers).await.map_err(|_|()).unwrap().ok_or(()).unwrap();
 let origin="https://fixture.invalid";let challenge=nodes.challenge(&session,&tenant_id,origin).await.map_err(|_|()).unwrap();
 let key=SigningKey::from_bytes(&[17;32]);let enrollment=EnrollmentProof{version:1,server_origin:origin.into(),tenant:tenant.clone(),principal:actor.principal.clone(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"worker-fixture".into(),public_key:hex::encode(key.verifying_key().as_bytes())};
 let signature=hex::encode(key.sign(&enrollment.canonical_bytes().map_err(|_|()).unwrap()).to_bytes());
 let (binding,token)=nodes.enroll(&session,&tenant_id,origin,&enrollment,&signature).await.map_err(|_|()).unwrap();
 let proof=nodes.credential_proof(&token).await.map_err(|_|()).unwrap();
 let worker=WorkerScope::open(&identity,&tenant_id,proof).await.map_err(|_|()).unwrap();
 let mut human=CheckedTenant::open(&identity,&tenant_id,&actor.principal).await.map_err(|_|()).unwrap();human.require_session("worker-test-session");
 let c1=human.create_channel(&actor,"one","worker-channel-one").await.map_err(|_|()).unwrap();
 let c2=human.create_channel(&actor,"two","worker-channel-two").await.map_err(|_|()).unwrap();
 let t1=human.create_thread(&actor,&c1,"one","worker-thread-one").await.map_err(|_|()).unwrap();
 let t2=human.create_thread(&actor,&c2,"two","worker-thread-two").await.map_err(|_|()).unwrap();
 human.create_task(&actor,&t1,"task-shared-key","objective","required").await.map_err(|_|()).unwrap();
 human.create_task(&actor,&t2,"task-two-key","objective two","required").await.map_err(|_|()).unwrap();
 let expiry=challenge.expires_at+3600;
 worker.publish_grant(&c1,"grant-one","session-one",None,expiry,1,true).await.map_err(|_|()).unwrap();
 worker.publish_grant(&c2,"grant-two","session-two",None,expiry,1,true).await.map_err(|_|()).unwrap();
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(human.worker_dispatch(&actor,"task-shared-key",&c1,&t1,&binding.node_id,"grant-one",1).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let checked_human=super::store::human_worker::PgHumanWorker::open(&identity,&tenant_id,&session).await.map_err(|_|()).unwrap();
 // The dedicated fixture must provide a second tenant with no membership for
 // this principal; verify that premise rather than inferring it from IDs.
 let tenant_b=get("tenant_b");let org_b=get("organization_b");
 let foreign_member:bool=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2) AS present",vec![org_b.into(),actor.principal.clone().into()])).await.map_err(|_|()).unwrap().ok_or(()).unwrap().try_get("","present").map_err(|_|()).unwrap();
 assert!(!foreign_member);let foreign_before=canonical(&db,&tenant_b).await.map_err(|_|()).unwrap();
 let foreign=crate::TenantId::parse(&tenant_b).map_err(|_|()).unwrap();
 assert!(super::store::human_worker::PgHumanWorker::open(&identity,&foreign,&session).await.is_err());
 assert!(foreign_before==canonical(&db,&tenant_b).await.map_err(|_|()).unwrap());
 let before_lookup=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(checked_human.dispatch_receipt("dispatch-one",&t1,&binding.node_id,"grant-one",1).await.map_err(|_|()).unwrap().is_none());
 assert!(before_lookup==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let before_rollback=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(pending_dispatch_lookup(&identity,&tenant_id,&session,&app,&db,&t1,&binding.node_id,"dispatch-rollback",false).await.map_err(|_|()).unwrap().is_none());
 assert!(before_rollback==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let op1=pending_dispatch_lookup(&identity,&tenant_id,&session,&app,&db,&t1,&binding.node_id,"dispatch-one",true).await.map_err(|_|()).unwrap().ok_or(()).unwrap();
 let after_dispatch=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(checked_human.dispatch_receipt("dispatch-one",&t1,&binding.node_id,"grant-one",1).await.map_err(|_|()).unwrap()==Some(op1.clone()));
 assert!(matches!(checked_human.dispatch_receipt("dispatch-one",&t1,&binding.node_id,"grant-one",2).await,Err(crate::business::HumanBusinessError::Conflict)));
 assert!(after_dispatch==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(human.worker_dispatch(&actor,"dispatch-one",&c2,&t2,&binding.node_id,"grant-two",1).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(human.worker_dispatch(&actor,"dispatch-one",&c1,&t1,&binding.node_id,"grant-one",2).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let op2=human.worker_dispatch(&actor,"dispatch-two",&c2,&t2,&binding.node_id,"grant-two",1).await.map_err(|_|()).unwrap();
 let (bad_channel,bad_grant,bad_session,bad_op,good_op)=if op1<op2 {(&c1,"grant-one","session-one",&op1,&op2)}else{(&c2,"grant-two","session-two",&op2,&op1)};
 worker.publish_grant(bad_channel,bad_grant,bad_session,None,expiry,2,false).await.map_err(|_|()).unwrap();
 let before_revoked_lookup=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 let (lookup_thread,lookup_key)=if bad_op==&op1 {(&t1,"dispatch-one")}else{(&t2,"dispatch-two")};
 assert!(checked_human.dispatch_receipt(lookup_key,lookup_thread,&binding.node_id,bad_grant,1).await.map_err(|_|()).unwrap()==Some(bad_op.clone()));
 assert!(before_revoked_lookup==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let (replay_channel,replay_thread,replay_key)=if bad_op==&op1 {(&c1,&t1,"dispatch-one")}else{(&c2,&t2,"dispatch-two")};
 assert!(human.worker_dispatch(&actor,replay_key,replay_channel,replay_thread,&binding.node_id,bad_grant,1).await.map_err(|_|()).unwrap()==*bad_op);
 // Separate checked pool and freshly issued proof: no cross-pool proof reuse.
 let identity2=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|()).unwrap();
 let nodes2=crate::nodes::PgNodeStore::open(&identity2).await.map_err(|_|()).unwrap();
 let worker2=WorkerScope::open(&identity2,&tenant_id,nodes2.credential_proof(&token).await.map_err(|_|()).unwrap()).await.map_err(|_|()).unwrap();
 let first_claim=worker2.claim().await.map_err(|_|()).unwrap().expect("valid attempt after invalid first");assert!(&first_claim.operation_id==good_op);
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.worker_attempts SET lease_expires=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND operation_id=$2 AND state='leased'",vec![tenant.clone().into(),good_op.clone().into()])).await.map_err(|_|()).unwrap();
 let claim=worker2.claim().await.map_err(|_|()).unwrap().expect("expired unstarted attempt must re-lease");assert!(&claim.operation_id==good_op && claim.lease_epoch==first_claim.lease_epoch+1);
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(worker2.receipt(good_op,first_claim.lease_epoch,"started",None).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let started_expiry=worker2.receipt(good_op,claim.lease_epoch,"started",None).await.map_err(|_|()).unwrap();
 assert!(worker2.receipt(good_op,claim.lease_epoch,"started",None).await.map_err(|_|()).unwrap()==started_expiry);
 let running=human.task(&actor,&claim.thread_id).await.map_err(|_|()).unwrap();assert!(running.state=="running");
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.worker_attempts SET lease_expires=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND operation_id=$2 AND state='started'",vec![tenant.clone().into(),good_op.clone().into()])).await.map_err(|_|()).unwrap();
 nodes.revoke(&session,&tenant_id,&binding.node_id).await.map_err(|_|()).unwrap();
 // A live same-tenant channel member is not an owner reviewer/reconciler.
 db.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES('worker-member','Fixture','worker-member@fixture.invalid',false,now(),now())").await.map_err(|_|()).unwrap();
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES('worker-member-instance',$1,'worker-member','member',now())",vec![get("organization_a").into()])).await.map_err(|_|()).unwrap();
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES('worker-member-session','worker-member-token','worker-member',now()+interval '1 hour',now(),now())",vec![])).await.map_err(|_|()).unwrap();
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,$2,'worker-member','worker-member-instance','member')",vec![tenant.clone().into(),claim.channel_id.clone().into()])).await.map_err(|_|()).unwrap();
 let member=Actor{principal:"worker-member".into(),membership:"worker-member-instance".into()};let mut member_scope=CheckedTenant::open(&identity,&tenant_id,&member.principal).await.map_err(|_|()).unwrap();member_scope.require_session("worker-member-session");
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(member_scope.recover_expired_worker(&member,&claim.channel_id,good_op,claim.lease_epoch,running.revision).await,Err(Error::Denied)));
 assert!(matches!(worker2.receipt(good_op,claim.lease_epoch,"completed",Some("late result")).await,Err(Error::Denied)));
 assert!(matches!(human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch+1,running.revision).await,Err(Error::Conflict)));
 assert!(matches!(human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision+1).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision).await.map_err(|_|()).unwrap();
 let recovered=human.task(&actor,&claim.thread_id).await.map_err(|_|()).unwrap();assert!(recovered.state=="uncertain" && recovered.revision==running.revision+1);
 human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision).await.map_err(|_|()).unwrap();
 assert!(human.worker_dispatch(&actor,replay_key,replay_channel,replay_thread,&binding.node_id,bad_grant,1).await.map_err(|_|()).unwrap()==*bad_op);
 let before_session_revocation=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_identity.session WHERE id=$1",vec!["worker-test-session".into()])).await.map_err(|_|()).unwrap();
 assert!(checked_human.dispatch_receipt("dispatch-one",&t1,&binding.node_id,"grant-one",1).await.is_err());
 assert!(before_session_revocation==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 // Fixture database is owned and disposed by supervisor; no live service or provider.
    Ok(())
    }.with_subscriber(guard.subscriber()).await;
    assert!(guard.safe_and_observed() && outcome.is_ok(), "worker fixture failed; details suppressed");
    drop(config_file);
}
