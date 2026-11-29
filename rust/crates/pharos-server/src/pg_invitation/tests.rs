//! Synthetic isolated PostgreSQL integration tests; ignored without private config.
use super::store::PgInvitationStore;
use crate::identity::{PgIdentityStore, invitations::InvitationError};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use sha2::{Digest, Sha256};
use std::{cell::Cell, os::unix::fs::PermissionsExt, path::PathBuf};
use tracing::instrument::WithSubscriber;

#[tokio::test]
#[ignore = "requires fresh disposable PostgreSQL 18 and private synthetic credentials"]
async fn invitation_ledger_real_postgres() {
    let stage = Cell::new("config");
    let max_blocked = Cell::new(0i64);
    let query_error = Cell::new(false);
    let actor_a = Cell::new("not_observed");
    let actor_b = Cell::new("not_observed");
    let result = async {
        let path=PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
        let m=std::fs::symlink_metadata(&path).map_err(|_|())?;
        if !path.is_absolute() || !m.file_type().is_file() || m.permissions().mode()&0o077!=0 {return Err(())}
        let v:serde_json::Value=serde_json::from_slice(&std::fs::read(path).map_err(|_|())?).map_err(|_|())?;
        if v.as_object().ok_or(())?.len()!=2 {return Err(())}
        let migration=v.get("migration_url").and_then(|x|x.as_str()).ok_or(())?;
        let app=v.get("app_url").and_then(|x|x.as_str()).ok_or(())?;
        let mut needles=Vec::new();
        for raw in [migration,app] {
            needles.push(raw.to_owned());
            let parsed=url::Url::parse(raw).map_err(|_|())?;
            let password=parsed.password().filter(|p|!p.is_empty()).ok_or(())?;
            needles.push(password.to_owned());
            let q=format!("p={}",password.replace('+',"%2B"));
            needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());
        }
        let guard=crate::identity::PgSecretGuard::new(needles.clone());
        let tested=async {
        stage.set("initialize");
        let identity=PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
        let store=PgInvitationStore::initialize(&identity,migration).await.map_err(|_|())?;
        stage.set("acl");
        let application=crate::identity::control_connect(app,true).await.map_err(|_|())?;
        if application.execute_raw(Statement::from_string(DbBackend::Postgres,"UPDATE pharos_invitations.tenant_quota_guard SET tenant='forbidden'".to_owned())).await.is_ok() {return Err(())}
        if application.execute_raw(Statement::from_string(DbBackend::Postgres,"UPDATE pharos_invitations.invitations SET email='forbidden'".to_owned())).await.is_ok() {return Err(())}
        let owner=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
        stage.set("drift");
        let role=application.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT current_user::text AS role".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get::<String>("","role").map_err(|_|())?;
        let quoted=format!("\"{}\"",role.replace('\"',"\"\""));
        owner.execute_unprepared(&format!("GRANT UPDATE(email) ON pharos_invitations.invitations TO {quoted}")).await.map_err(|_|())?;
        let drift_rejected=PgInvitationStore::open(&identity).await.is_err();
        owner.execute_unprepared(&format!("REVOKE UPDATE(email) ON pharos_invitations.invitations FROM {quoted}")).await.map_err(|_|())?;
        if !drift_rejected || PgInvitationStore::open(&identity).await.is_err() {return Err(())}

        stage.set("normal");
        // Wrapper uses the same checked identity as the independently opened store.
        let facade=crate::identity::InvitationLedger::open_postgres(&identity).await.map_err(|_|())?;
        let (inv,token)=facade.create("tenant-one","org-one","a@example.test","member","framework-a").await.map_err(|_|())?;
        let mut token_needles=needles.clone(); token_needles.push(token.clone()); token_needles.push(token[5..].to_owned());
        let token_guard=crate::identity::PgSecretGuard::new(token_needles);
        let check=facade.lookup(&token).with_subscriber(token_guard.subscriber()).await.map_err(|_|())?;
        if !token_guard.safe_and_observed() || check.id!=inv.id {return Err(())}
        if !facade.list("tenant-other").await.map_err(|_|())?.is_empty() {return Err(())}
        if facade.claim(&token).with_subscriber(token_guard.subscriber()).await.map_err(|_|())?.status!="processing" || !token_guard.safe_and_observed() {return Err(())}
        if !matches!(facade.claim(&token).with_subscriber(token_guard.subscriber()).await,Err(InvitationError::Conflict)) {return Err(())}
        facade.finish(&inv.id).await.map_err(|_|())?;
        if !matches!(facade.finish(&inv.id).await,Err(InvitationError::Conflict)) {return Err(())}
        if !matches!(facade.revoke("tenant-other",&inv.id).await,Err(InvitationError::Denied)) {return Err(())}
        stage.set("claim_race");
        let (raced,race_token)=store.create("tenant-one","org-one","b@example.test","member","framework-b").await.map_err(|_|())?;
        let other=PgIdentityStore::open(app).await.map_err(|_|())?;
        let second=PgInvitationStore::open(&other).await.map_err(|_|())?;
        let (claim,revoke)=tokio::join!(store.claim(&race_token),second.revoke("tenant-one",&raced.id));
        let final_item=store.lookup(&race_token).await.map_err(|_|())?;
        if !matches!((&claim,&revoke,final_item.status.as_str()),
          (Ok(_),Err(InvitationError::Denied),"processing") | (Err(InvitationError::Conflict),Ok(()),"revoked")) {return Err(())}
        stage.set("quota_seed");
        // One ordinary API create establishes the tenant guard; owner-only bulk
        // fixture rows avoid spending 99 network round trips on test setup.
        store.create("tenant-quota","org-one","seed@example.test","member","fseed").await.map_err(|_|())?;
        owner.execute_unprepared("INSERT INTO pharos_invitations.invitations(id,token_digest,tenant,organization,email,role,framework_id,expires,status) SELECT 'fixture-'||n,pg_catalog.sha256(pg_catalog.convert_to('synthetic-quota-'||n,'UTF8')),'tenant-quota','org-one',n||'@example.test','member','fixture-'||n,floor(extract(epoch FROM clock_timestamp()))::bigint+86400,'pending' FROM generate_series(1,98) AS n").await.map_err(|_|())?;
        if store.list("tenant-quota").await.map_err(|_|())?.len()!=99 {return Err(())}
        // Both checked pools have one connection. Capture their actual backend
        // identities before spawning and verify again after both jobs finish.
        let first_db=identity.database(); let second_db=other.database();
        let identity_sql="SELECT pid,backend_start::text AS started FROM pg_catalog.pg_stat_activity WHERE pid=pg_backend_pid()";
        let first_identity_row=first_db.query_one_raw(Statement::from_string(DbBackend::Postgres,identity_sql.to_owned())).await.map_err(|_|())?.ok_or(())?;
        let second_identity_row=second_db.query_one_raw(Statement::from_string(DbBackend::Postgres,identity_sql.to_owned())).await.map_err(|_|())?.ok_or(())?;
        let first_pid:i32=first_identity_row.try_get("","pid").map_err(|_|())?; let first_started:String=first_identity_row.try_get("","started").map_err(|_|())?;
        let second_pid:i32=second_identity_row.try_get("","pid").map_err(|_|())?; let second_started:String=second_identity_row.try_get("","started").map_err(|_|())?;
        if first_pid==second_pid {return Err(())}
        stage.set("quota_lock");
        let held=application.begin().await.map_err(|_|())?;
        let setup:Result<i32,()>=async {
            let r=held.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?;
            let blocker:i32=r.try_get("","pid").map_err(|_|())?;
            if blocker==first_pid || blocker==second_pid {return Err(())}
            held.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT tenant FROM pharos_invitations.tenant_quota_guard WHERE tenant='tenant-quota' FOR UPDATE".to_owned())).await.map_err(|_|())?.ok_or(())?;
            Ok(blocker)
        }.await;
        let blocker=match setup {Ok(value)=>value,Err(())=>{let _=held.rollback().await;return Err(())}};
        let first_store=store.clone(); let second_store=second.clone();
        let task_a=tokio::spawn(async move { first_store.create("tenant-quota","org-one","x@example.test","member","fx").await }.with_current_subscriber());
        let task_b=tokio::spawn(async move { second_store.create("tenant-quota","org-one","y@example.test","member","fy").await }.with_current_subscriber());
        stage.set("quota_observe");
        let observed=tokio::time::timeout(std::time::Duration::from_secs(3),async {
          loop {
            // Traverse both exact actor wait graphs, including soft blockers;
            // visited set and depth bound prevent cycles/unbounded recursion.
            let sql="WITH RECURSIVE waits(actor,pid,visited,depth) AS (SELECT x,x,ARRAY[x],0 FROM unnest(ARRAY[$1::int,$2::int]) x UNION ALL SELECT w.actor,b.pid,w.visited||b.pid,w.depth+1 FROM waits w CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(w.pid)) b(pid) WHERE w.depth<16 AND NOT b.pid=ANY(w.visited)) SELECT count(DISTINCT actor)::bigint AS value FROM waits WHERE pid=$3 AND depth>0";
            let r=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,sql,[first_pid.into(),second_pid.into(),blocker.into()])).await.map_err(|_| {query_error.set(true); ()})?.ok_or_else(|| {query_error.set(true); ()})?;
            let count:i64=r.try_get("","value").map_err(|_| {query_error.set(true); ()})?; max_blocked.set(max_blocked.get().max(count)); if count==2 {break Ok::<(),()>(())} tokio::time::sleep(std::time::Duration::from_millis(20)).await;
          }
        }).await;
        let released=held.rollback().await;
        if !matches!(observed,Ok(Ok(()))) || released.is_err() {
            task_a.abort(); task_b.abort(); let (a,b)=tokio::join!(task_a,task_b);
            actor_a.set(actor_result(&a)); actor_b.set(actor_result(&b)); return Err(());
        }
        stage.set("quota_results");
        let (a,b)=tokio::join!(task_a,task_b); actor_a.set(actor_result(&a)); actor_b.set(actor_result(&b)); let a=a.map_err(|_|())?; let b=b.map_err(|_|())?;
        if !matches!((&a,&b),(Ok(_),Err(InvitationError::Conflict)) | (Err(InvitationError::Conflict),Ok(_))) {return Err(())}
        let after_a=first_db.query_one_raw(Statement::from_string(DbBackend::Postgres,identity_sql.to_owned())).await.map_err(|_|())?.ok_or(())?;
        let after_b=second_db.query_one_raw(Statement::from_string(DbBackend::Postgres,identity_sql.to_owned())).await.map_err(|_|())?.ok_or(())?;
        if after_a.try_get::<i32>("","pid").map_err(|_|())?!=first_pid || after_b.try_get::<i32>("","pid").map_err(|_|())?!=second_pid || after_a.try_get::<String>("","started").map_err(|_|())?!=first_started || after_b.try_get::<String>("","started").map_err(|_|())?!=second_started {return Err(())}

        if store.list("tenant-quota").await.map_err(|_|())?.len()!=100 {return Err(())}
        stage.set("expiry");
        // A synthetic owner-only adjustment creates an expired pending item; no real data is touched.
        let (exp,expired_token)=store.create("tenant-expiry","org-one","z@example.test","member","fz").await.map_err(|_|())?;
        owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_invitations.invitations SET expires=0 WHERE id=$1",[exp.id.into()])).await.map_err(|_|())?;
        if !matches!(store.claim(&expired_token).await,Err(InvitationError::Conflict)) {return Err(())}
        stage.set("digest");
        // Fetch only synthetic rows and compare in memory. Never bind the token to SQL or print values.
        let rows=owner.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT row_to_json(i)::text AS value FROM pharos_invitations.invitations i".to_owned())).await.map_err(|_|())?;
        let leaked=rows.iter().any(|r| r.try_get::<String>("","value").map(|value| value.contains(&token) || value.contains(&token[5..])).unwrap_or(true));
        let r=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT token_digest FROM pharos_invitations.invitations WHERE id=$1",[inv.id.into()])).await.map_err(|_|())?.ok_or(())?;
        let stored:Vec<u8>=r.try_get("","token_digest").map_err(|_|())?;
        if stored != Sha256::digest(token.as_bytes()).to_vec() || stored == token.as_bytes() {return Err(())}
        if leaked {return Err(())} Ok(())
        }.with_subscriber(guard.subscriber()).await;
        if !guard.safe_and_observed() {return Err(())}
        tested
    }.await;
    assert!(
        result.is_ok(),
        "synthetic invitation fixture failed stage={} max_blocked={} query_error={} actor_a={} actor_b={}",
        stage.get(),
        max_blocked.get(),
        query_error.get(),
        actor_a.get(),
        actor_b.get()
    );
}

fn actor_result(
    value: &Result<
        Result<(crate::identity::invitations::Invitation, String), InvitationError>,
        tokio::task::JoinError,
    >,
) -> &'static str {
    match value {
        Ok(Ok(_)) => "ok",
        Ok(Err(InvitationError::Invalid)) => "invalid",
        Ok(Err(InvitationError::Denied)) => "denied",
        Ok(Err(InvitationError::Conflict)) => "conflict",
        Ok(Err(InvitationError::Unavailable)) => "unavailable",
        Err(error) if error.is_cancelled() => "cancelled",
        Err(_) => "join_error",
    }
}
