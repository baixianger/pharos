//! Test-only helper: caller must own a disposable real-login PG fixture.
//! Include as a child of postgres.rs; `owner`, `observer` and `store.db` must
//! be independent max-one pools, with this exact synthetic session in scope.
use super::*;

pub(in crate::nodes::pg_node) async fn revoked_session_wins_before_challenge(
    store:PgNodeStore, session:crate::identity::PgAuthenticatedSession,
    tenant:crate::TenantId, owner:&DatabaseConnection, observer:&DatabaseConnection,
)->std::result::Result<(),()> {
    let pid:i32=store.db.query_one_raw(stmt("SELECT pg_backend_pid() AS p",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","p").map_err(|_|())?;
    let held=owner.begin().await.map_err(|_|())?;
    let holder:i32=held.query_one_raw(stmt("SELECT pg_backend_pid() AS p",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","p").map_err(|_|())?;
    if holder==pid {let _=held.rollback().await;return Err(())}
    let changed=held.execute_raw(stmt("DELETE FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2",vec![session.session_id().into(),session.principal().into()])).await.map_err(|_|())?.rows_affected();
    if changed!=1 {let _=held.rollback().await;return Err(())}
    let before: i64=held.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),session.principal().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
    let store2=store.clone();let session2=session.clone();let tenant2=tenant.clone();
    let mut worker=tokio::spawn(async move {store2.challenge(&session2,&tenant2,"https://fixture.invalid").await});
    let blocked=tokio::time::timeout(Duration::from_secs(15),async {
        loop {let row=observer.query_one_raw(stmt("SELECT $1=ANY(pg_blocking_pids($2)) AS blocked",vec![holder.into(),pid.into()])).await.map_err(|_|())?.ok_or(())?;
            if row.try_get::<bool>("","blocked").map_err(|_|())? {return Ok(())}
            if worker.is_finished(){return Err(())}tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await;
    if !matches!(blocked,Ok(Ok(()))){let _=held.rollback().await;worker.abort();let _=worker.await;return Err(())}
    let committed=held.commit().await.is_ok();
    let result=tokio::time::timeout(Duration::from_secs(20),&mut worker).await;
    if result.is_err(){worker.abort();let _=worker.await;return Err(())}
    if !committed||!matches!(result,Ok(Ok(Err(NodeError::Denied)))){return Err(())}
    let after:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),session.principal().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
    if after!=before{return Err(())}Ok(())
}

/// Hold a membership replacement while a real challenge waits; after commit,
/// the request must reject the different instance and create no challenge.
pub(in crate::nodes::pg_node) async fn replaced_member_wins_before_challenge(
    store:PgNodeStore, session:crate::identity::PgAuthenticatedSession,
    tenant:crate::TenantId, old_member:&str, owner:&DatabaseConnection, observer:&DatabaseConnection,
)->std::result::Result<(),()> {
    let pid:i32=store.db.query_one_raw(stmt("SELECT pg_backend_pid() AS p",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","p").map_err(|_|())?;
    let held=owner.begin().await.map_err(|_|())?;
    let holder:i32=held.query_one_raw(stmt("SELECT pg_backend_pid() AS p",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","p").map_err(|_|())?;
    if holder==pid {let _=held.rollback().await;return Err(())}
    let replacement=format!("fixture-member-{}",uuid::Uuid::new_v4());
    let changed=held.execute_raw(stmt("UPDATE pharos_identity.member SET id=$1 WHERE id=$2 AND \"userId\"=$3",vec![replacement.clone().into(),old_member.into(),session.principal().into()])).await.map_err(|_|())?.rows_affected();
    if changed!=1 {let _=held.rollback().await;return Err(())}
    let before:i64=held.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),session.principal().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
    let (s,p,t)=(store.clone(),session.clone(),tenant.clone());
    let mut worker=tokio::spawn(async move {s.challenge(&p,&t,"https://fixture.invalid").await});
    let blocked=tokio::time::timeout(Duration::from_secs(15),async {
        loop {let row=observer.query_one_raw(stmt("SELECT $1 = ANY(pg_blocking_pids($2)) AS blocked",vec![holder.into(),pid.into()])).await.map_err(|_|())?.ok_or(())?;
            if row.try_get::<bool>("","blocked").map_err(|_|())? {return Ok(())}
            if worker.is_finished(){return Err(())}tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await;
    if !matches!(blocked,Ok(Ok(()))){let _=held.rollback().await;worker.abort();let _=worker.await;return Err(())}
    let committed=held.commit().await.is_ok();
    let outcome=tokio::time::timeout(Duration::from_secs(20),&mut worker).await;
    if outcome.is_err(){worker.abort();let _=worker.await;}
    let restored=owner.execute_raw(stmt("UPDATE pharos_identity.member SET id=$1 WHERE id=$2 AND \"userId\"=$3",vec![old_member.into(),replacement.into(),session.principal().into()])).await.map(|x|x.rows_affected()==1).unwrap_or(false);
    let after:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2",vec![tenant.as_str().into(),session.principal().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
    if !committed||!restored||!matches!(outcome,Ok(Ok(Err(NodeError::Denied))))||after!=before{return Err(())}Ok(())
}
