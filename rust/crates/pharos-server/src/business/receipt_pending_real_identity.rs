//! Requires a fresh isolated v4 fixture with two ready tenants and no Node schema.
use super::store::{Actor, CheckedTenant, Error, WorkerScope};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement};
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
use tracing::instrument::WithSubscriber;

// Canonical comparison stays inside the process; no identities, keys or rows
// are emitted in an assertion or test log.
async fn canonical(
    db: &better_auth::seaorm::sea_orm::DatabaseConnection,
    tenant: &str,
) -> Result<String, ()> {
    let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
  "SELECT jsonb_build_object('tasks',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM pharos_business.tasks t WHERE tenant_id=$1),'attempts',(SELECT COALESCE(jsonb_agg(to_jsonb(a) ORDER BY to_jsonb(a)::text),'[]'::jsonb) FROM pharos_business.worker_attempts a WHERE tenant_id=$1),'receipts',(SELECT COALESCE(jsonb_agg(to_jsonb(r) ORDER BY to_jsonb(r)::text),'[]'::jsonb) FROM pharos_business.receipts r WHERE tenant_id=$1),'outbox',(SELECT COALESCE(jsonb_agg(to_jsonb(o) ORDER BY to_jsonb(o)::text),'[]'::jsonb) FROM pharos_business.outbox o WHERE tenant_id=$1))::text AS snapshot",vec![tenant.into()])).await.map_err(|_|())?.ok_or(())?;
    row.try_get("", "snapshot").map_err(|_| ())
}

struct CatchFixture<F: std::future::Future>(Option<std::pin::Pin<Box<F>>>);
impl<F: std::future::Future> CatchFixture<F> {
    fn new(f: F) -> Self {
        Self(Some(Box::pin(f)))
    }
}
impl<F: std::future::Future> std::future::Future for CatchFixture<F> {
    type Output = Result<F::Output, ()>;
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0
                .as_mut()
                .expect("poll after completion")
                .as_mut()
                .poll(cx)
        }));
        match polled {
            Ok(std::task::Poll::Ready(v)) => {
                self.0.take();
                std::task::Poll::Ready(Ok(v))
            }
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Err(_) => {
                self.0.take();
                std::task::Poll::Ready(Err(()))
            }
        }
    }
}
// Exercises a real dispatch transaction paused after its durable writes, while
// a second checked connection attempts the fixed read-only receipt lookup.
async fn pending_dispatch_lookup(
    identity: &crate::identity::PgIdentityStore,
    tenant: &crate::TenantId,
    session: &crate::identity::PgAuthenticatedSession,
    app_url: &str,
    session_cookie: &str,
    thread: &str,
    node: &str,
    key: &str,
    commit: bool,
) -> Result<Option<String>, &'static str> {
    use super::store::human_worker::{receipt_observer, PgHumanWorker, ReceiptObserve};
    use super::store::{receipt_test_gate, ReceiptTestGate};
    let obs = crate::identity::control_connect(app_url, true)
        .await
        .map_err(|_| "obs_connect")?;
    // A fresh checked pool and freshly authenticated session are required: the
    // identity pool is single-connection, so a clone cannot observe DB blocking.
    let identity_reader = match crate::identity::PgIdentityStore::open(app_url).await {
        Ok(store) => store,
        Err(_) => {
            let _ = obs.close().await;
            return Err("reader_store_open");
        }
    };
    let reader_db = identity_reader.database();
    let result: Result<Option<String>, &'static str> = async {
        let writer = PgHumanWorker::open(identity, tenant, session)
            .await
            .map_err(|_| "writer_open")?;
        let reader_auth = crate::identity::PgSessionAuthority::new(
            better_auth::AuthConfig::new("synthetic-node-session-secret-012345")
                .base_url("http://localhost:12345")
                .base_path("/auth"),
            &identity_reader,
        )
        .await
        .map_err(|_| "reader_auth_new")?;
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            session_cookie.parse().map_err(|_| "reader_cookie_parse")?,
        );
        let reader_session = reader_auth
            .authenticate(&headers)
            .await
            .map_err(|_| "reader_authenticate")?
            .ok_or("reader_session_missing")?;
        if reader_session.principal() != session.principal() {
            return Err("reader_principal_mismatch");
        }
        let reader = PgHumanWorker::open(&identity_reader, tenant, &reader_session)
            .await
            .map_err(|_| "reader_open")?;
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        {
            let mut slot = receipt_test_gate().lock().map_err(|_| "gate_lock")?;
            if slot.is_some() {
                return Err("gate_busy");
            }
            *slot = Some(ReceiptTestGate {
                tenant: tenant.as_str().into(),
                thread: thread.into(),
                key: key.into(),
                entered: entered_tx,
                release: release_rx,
            });
        }
        let (observed_tx, observed_rx) = tokio::sync::oneshot::channel();
        {
            let mut slot = match receipt_observer().lock() {
                Ok(guard) => guard,
                Err(_) => {
                    receipt_test_gate()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    return Err("observer_lock");
                }
            };
            if slot.is_some() {
                receipt_test_gate()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                return Err("observer_busy");
            }
            *slot = Some(ReceiptObserve {
                tenant: tenant.as_str().into(),
                thread: thread.into(),
                key: key.into(),
                entered: observed_tx,
            });
        }
        // The three fixed futures live in this one owner future: no JoinHandle can
        // detach on cancellation. The outer synchronous test owns the runtime.
        let (start_tx, start_rx) = tokio::sync::oneshot::channel::<()>();
        let write = async { writer.dispatch(key, thread, node, "grant-one", 1).await };
        let read = async {
            start_rx.await.map_err(|_| "read_start_rx")?;
            reader
                .dispatch_receipt(key, thread, node, "grant-one", 1)
                .await
                .map_err(|_| "read_dispatch_receipt")
        };
        let coordinator = async {
            let holder = tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
                .await
                .map_err(|_| "coord_entered_timeout")?
                .map_err(|_| "coord_entered_recv")?;
            start_tx.send(()).map_err(|_| "coord_start_send")?;
            let waiter = tokio::time::timeout(std::time::Duration::from_secs(10), observed_rx)
                .await
                .map_err(|_| "coord_observed_timeout")?
                .map_err(|_| "coord_observed_recv")?;
            if holder == waiter {
                return Err("coord_same_pid");
            }
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                let row = obs
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT backend_start::text AS started FROM pg_catalog.pg_stat_activity WHERE pid=$1",
                        vec![waiter.into()],
                    ))
                    .await
                    .map_err(|_| "obs_activity_query")?
                    .ok_or("obs_activity_missing")?;
                let started: String = row
                    .try_get("", "started")
                    .map_err(|_| "obs_activity_started")?;
                loop {
                    let row = obs
                        .query_one_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid=$1 AND backend_start=$2::timestamptz AND $3=ANY(pg_catalog.pg_blocking_pids(pid))) AS blocked",
                            vec![waiter.into(), started.clone().into(), holder.into()],
                        ))
                        .await
                        .map_err(|_| "obs_blocking_query")?
                        .ok_or("obs_blocking_missing")?;
                    if row
                        .try_get::<bool>("", "blocked")
                        .map_err(|_| "obs_blocking_decode")?
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Ok::<(), &'static str>(())
            })
            .await
            .map_err(|_| "obs_wait_blocked_timeout")??;
            release_tx.send(commit).map_err(|_| "coord_release_send")?;
            Ok::<(), &'static str>(())
        };
        let (writer_result, reader_result, observed) = tokio::join!(
            CatchFixture::new(write),
            CatchFixture::new(read),
            CatchFixture::new(coordinator)
        );
        receipt_observer()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        receipt_test_gate()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        observed.map_err(|_| "coord_panic")??;
        let value = reader_result.map_err(|_| "read_panic")??;
        let writer_result = writer_result.map_err(|_| "write_panic")?;
        if commit {
            let id = writer_result.map_err(|_| "commit_writer_err")?;
            if value.as_ref() != Some(&id) {
                return Err("commit_receipt_mismatch");
            }
            Ok(Some(id))
        } else {
            if writer_result.is_ok() {
                return Err("rollback_writer_unexpected_ok");
            }
            if value.is_some() {
                return Err("rollback_receipt_unexpected_some");
            }
            Ok(None)
        }
    }
    .await;
    drop(identity_reader);
    let _ = obs.close().await;
    let _ = reader_db.close().await;
    result
}

#[test]
#[ignore = "requires a disposable PG18 v4 business fixture and no Node schema"]
fn real_identity_pending_receipt_and_uncertain_recovery() {
    super::receipt_supervisor::run(real_identity_pending_inner())
        .expect("owned supervisor terminal");
}
async fn real_identity_pending_inner() {
    super::receipt_trace::install().expect("global trace collector");
    let path =
        PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
    let mut config_file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| ())
        .unwrap();
    let meta = config_file.metadata().map_err(|_| ()).unwrap();
    assert!(
        path.is_absolute()
            && meta.is_file()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.permissions().mode() & 0o777 == 0o600
            && meta.len() <= 65536
    );
    let mut bytes = Vec::new();
    Read::by_ref(&mut config_file)
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| ())
        .unwrap();
    assert!(bytes.len() <= 65536);
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| ()).unwrap();
    let get = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .expect("fixture field")
            .to_owned()
    };
    let migration = get("migration_url");
    let app = get("app_url");
    let target = super::receipt_target_guard::Target::open(&app, &migration)
        .map_err(|_| ())
        .unwrap();
    let tenant = get("tenant_a");
    let session_cookie = get("session_a");
    let mut needles = vec![
        session_cookie.clone(),
        "synthetic-node-session-secret-012345".to_owned(),
    ];
    if let Some((_, value)) = session_cookie.split_once('=') {
        needles.push(value.to_owned())
    }
    for raw in [&migration, &app] {
        needles.push(raw.clone());
        let parsed = url::Url::parse(raw).map_err(|_| ()).unwrap();
        let encoded = parsed
            .password()
            .filter(|p| !p.is_empty())
            .ok_or(())
            .unwrap();
        needles.push(encoded.to_owned());
        let query = format!("p={}", encoded.replace('+', "%2B"));
        needles.push(
            url::form_urlencoded::parse(query.as_bytes())
                .next()
                .ok_or(())
                .unwrap()
                .1
                .into_owned(),
        );
    }
    let synthetic_node_token = format!("phn1_{}", "a".repeat(64));
    needles.push(synthetic_node_token.clone());
    let guard = super::receipt_trace::Guard::new(needles);
    let outcome:Result<(),()>=async {
 let actor=Actor{principal:get("principal_a"),membership:get("membership_a")};
 let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|()).unwrap();
 if crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?.3!=target.nonce(){return Err(())}target.check()?;
 let tenant_id=crate::TenantId::parse(&tenant).map_err(|_|()).unwrap();

 let nodes=crate::nodes::PgNodeStore::open(&identity).await.map_err(|_|()).unwrap();
 let db=crate::identity::control_connect(&migration,false).await.map_err(|_|()).unwrap();
 let auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&identity).await.map_err(|_|()).unwrap();
 let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::COOKIE,session_cookie.parse().map_err(|_|()).unwrap());
 let session=auth.authenticate(&headers).await.map_err(|_|()).unwrap().ok_or(()).unwrap();
 let origin="https://fixture.invalid";let challenge=nodes.challenge(&session,&tenant_id,origin).await.map_err(|_|()).unwrap();
 let key=SigningKey::from_bytes(&[17;32]);let enrollment=EnrollmentProof{version:1,server_origin:origin.into(),tenant:tenant.clone(),principal:actor.principal.clone(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"worker-fixture".into(),public_key:hex::encode(key.verifying_key().as_bytes())};
 let signature=hex::encode(key.sign(&enrollment.canonical_bytes().map_err(|_|()).unwrap()).to_bytes());
 let (binding,token)=nodes.enroll_fixture(&session,&tenant_id,origin,&enrollment,&signature).await.map_err(|_|()).unwrap();assert!(token==synthetic_node_token);
 let proof=nodes.credential_proof(&token).await.map_err(|_|()).unwrap();
 let worker=WorkerScope::open(&identity,&tenant_id,proof).await.map_err(|_|()).unwrap();
 let mut human=CheckedTenant::open(&identity,&tenant_id,&actor.principal).await.map_err(|_|()).unwrap();human.require_session(session.session_id());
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
 assert!(pending_dispatch_lookup(&identity,&tenant_id,&session,&app,&session_cookie,&t1,&binding.node_id,"dispatch-rollback",false).await.unwrap().is_none());
 assert!(before_rollback==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 let op1=pending_dispatch_lookup(&identity,&tenant_id,&session,&app,&session_cookie,&t1,&binding.node_id,"dispatch-one",true).await.unwrap().ok_or(()).unwrap();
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
 // A real channel-member grant negative requires the missing PG membership API.
 let before=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 assert!(matches!(worker2.receipt(good_op,claim.lease_epoch,"completed",Some("late result")).await,Err(Error::Denied)));
 assert!(matches!(human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch+1,running.revision).await,Err(Error::Conflict)));
 assert!(matches!(human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision+1).await,Err(Error::Conflict)));
 assert!(before==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision).await.map_err(|_|()).unwrap();
 let recovered=human.task(&actor,&claim.thread_id).await.map_err(|_|()).unwrap();assert!(recovered.state=="uncertain" && recovered.revision==running.revision+1);
 human.recover_expired_worker(&actor,&claim.channel_id,good_op,claim.lease_epoch,running.revision).await.map_err(|_|()).unwrap();
 assert!(human.worker_dispatch(&actor,replay_key,replay_channel,replay_thread,&binding.node_id,bad_grant,1).await.map_err(|_|()).unwrap()==*bad_op);
 let before_session_revocation=canonical(&db,&tenant).await.map_err(|_|()).unwrap();
 let checked=crate::identity::CheckedIdentity::from(identity.clone());
 let auth_server=crate::identity::build_auth_with_policy(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&checked,crate::identity::SignupPolicy::Disabled).await.map_err(|_|()).unwrap();
 let _signout=auth_server.call_endpoint(better_auth::prelude::HttpMethod::Post,"/sign-out",better_auth::server_api::EndpointInput{headers:Some(std::collections::HashMap::from([("cookie".to_owned(),session_cookie.clone())])),..Default::default()}).await.map_err(|_|()).unwrap();

 assert!(checked_human.dispatch_receipt("dispatch-one",&t1,&binding.node_id,"grant-one",1).await.is_err());
 assert!(before_session_revocation==canonical(&db,&tenant).await.map_err(|_|()).unwrap());
 // Fixture database is owned and disposed by supervisor; no live service or provider.
    Ok(())
    }.with_subscriber(guard.subscriber()).await;
    assert!(
        guard.safe_and_observed() && outcome.is_ok() && target.check().is_ok(),
        "worker fixture failed; details suppressed"
    );
    drop(config_file);
}

#[tokio::test]
async fn concurrent_fixture_futures_finish_after_peer_panic() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let terminal = Arc::new(AtomicBool::new(false));
    let t = terminal.clone();
    let (a, b) = tokio::join!(
        CatchFixture::new(async { panic!("synthetic fixture panic") }),
        CatchFixture::new(async move {
            tokio::task::yield_now().await;
            t.store(true, Ordering::SeqCst);
        })
    );
    assert!(a.is_err() && b.is_ok() && terminal.load(Ordering::SeqCst));
}
