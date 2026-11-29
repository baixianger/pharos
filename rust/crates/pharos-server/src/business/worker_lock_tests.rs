//! Real-PG lock-order instrument; not a substitute for authorization tests.
use super::store::{Actor,CheckedTenant};
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement,TransactionTrait};
use tracing::instrument::WithSubscriber;
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf,time::Duration};

#[tokio::test]
#[ignore = "requires an isolated synthetic PG business fixture"]
async fn reverse_discovery_locks_same_membership_first() {
    let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
    let mut config_file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|()).unwrap();
    let metadata=config_file.metadata().map_err(|_|()).unwrap();
    assert!(path.is_absolute()&&metadata.is_file()&&metadata.uid()==unsafe{libc::geteuid()}&&metadata.permissions().mode()&0o777==0o600&&metadata.len()<=65536);
    let mut bytes=Vec::new();Read::by_ref(&mut config_file).take(65537).read_to_end(&mut bytes).map_err(|_|()).unwrap();assert!(bytes.len()<=65536);
    let value:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|()).unwrap();
    let get=|k:&str|value.get(k).and_then(|v|v.as_str()).expect("fixture field").to_owned();
    let app_url=get("app_url");let migration_url=get("migration_url");
    let mut needles=Vec::new();for raw in [&migration_url,&app_url] {needles.push(raw.clone());let parsed=url::Url::parse(raw).map_err(|_|()).unwrap();let encoded=parsed.password().filter(|p|!p.is_empty()).ok_or(()).unwrap();needles.push(encoded.to_owned());let query=format!("p={}",encoded.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(()).unwrap().1.into_owned());}
    let guard=crate::identity::PgSecretGuard::new(needles);
    let outcome:Result<(),()>=async {
    let tenant=get("tenant_a");let org=get("organization_a");let nonce=get("identity_nonce");
    let first=Actor{principal:get("principal_a"),membership:get("membership_a")};
    let second=Actor{principal:"worker-lock-fixture-user".into(),membership:"worker-lock-fixture-member".into()};
    let admin=crate::identity::control_connect(&migration_url,false).await.map_err(|_|()).unwrap();
    let setup=admin.begin().await.map_err(|_|()).unwrap();
    setup.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES('worker-lock-fixture-user','Fixture','worker-lock@fixture.invalid',false,now(),now())").await.map_err(|_|()).unwrap();
    setup.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES($1,$2,$3,'member',now())",vec![second.membership.clone().into(),org.clone().into(),second.principal.clone().into()])).await.map_err(|_|()).unwrap();
    setup.commit().await.map_err(|_|()).unwrap();
    let a=crate::identity::control_connect(&app_url,true).await.map_err(|_|()).unwrap();
    let b=crate::identity::control_connect(&app_url,true).await.map_err(|_|()).unwrap();
    let observer=crate::identity::control_connect(&migration_url,false).await.map_err(|_|()).unwrap();
    let pid_a=a.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid")).await.map_err(|_|()).unwrap().unwrap().try_get::<i32>("","pid").unwrap();
    let pid_b=b.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid")).await.map_err(|_|()).unwrap().unwrap().try_get::<i32>("","pid").unwrap();assert_ne!(pid_a,pid_b);
    let holder=admin.begin().await.map_err(|_|()).unwrap();
    let hp=holder.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid")).await.map_err(|_|()).unwrap().unwrap().try_get::<i32>("","pid").unwrap();
    let earliest=if first.membership<second.membership{&first}else{&second};
    holder.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_identity.member SET role=role WHERE id=$1",vec![earliest.membership.clone().into()])).await.map_err(|_|()).unwrap();
    let one=CheckedTenant::test_only(a.clone(),&tenant,&org,&nonce);let two=CheckedTenant::test_only(b.clone(),&tenant,&org,&nonce);
    let actor_a=first.clone();let actor_b=second.clone();
    let left=async {let tx=a.begin().await.map_err(|_|())?;let r=one.lock_discovered_members(&tx,None,&[first,second]).await.map_err(|_|());let done=tx.rollback().await.map_err(|_|());r.and(done)};
    let right=async {let tx=b.begin().await.map_err(|_|())?;let r=two.lock_discovered_members(&tx,None,&[actor_b,actor_a]).await.map_err(|_|());let done=tx.rollback().await.map_err(|_|());r.and(done)};
    let observe=async {
        let deadline=tokio::time::Instant::now()+Duration::from_secs(5);let mut seen=false;
        while tokio::time::Instant::now()<deadline {
            let q=Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $1::int=ANY(pg_blocking_pids($2::int)) AND $1::int=ANY(pg_blocking_pids($3::int)) AS both",vec![hp.into(),pid_a.into(),pid_b.into()]);
            if let Ok(Ok(Some(r)))=tokio::time::timeout_at(deadline,observer.query_one_raw(q)).await {if r.try_get::<bool>("","both").ok()==Some(true){seen=true;break}}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let released=holder.rollback().await.is_ok();(seen,released)
    };
    let (l,r,(seen,released))=tokio::join!(left,right,observe);
    assert!(seen&&released&&l.is_ok()&&r.is_ok());
    // Synthetic fixture is a disposable owned database. A failed assertion
    // is retained for supervisor cleanup rather than an async Drop claim.
    Ok(())
    }.with_subscriber(guard.subscriber()).await;
    assert!(guard.safe_and_observed() && outcome.is_ok(), "worker fixture failed; details suppressed");
    drop(config_file);
}
