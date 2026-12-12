//! Retention and orphan reconciliation for client-origin side tables.
use super::store::{Error, Result, stmt};
use crate::identity::PgIdentityStore;
use better_auth::seaorm::sea_orm::{ConnectionTrait, TransactionTrait};

/// Delete origin rows older than `days`, plus message-origin orphans whose
/// parent message no longer exists. Runs as the migration (owner) role because
/// the application role is deliberately not granted DELETE on these tables.
pub async fn maintain(checked: &PgIdentityStore, migration_url: &str, days: i64, dry_run: bool) -> Result<(u64, u64, u64)> {
    if !(1..=3650).contains(&days) { return Err(Error::Invalid); }
    let _id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    let db = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), db.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    let work: Result<(u64, u64, u64)> = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,18) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        tx.execute_unprepared("SET LOCAL lock_timeout='5s'").await.map_err(|_| Error::Unavailable)?;
        let aged_message = tx.execute_raw(stmt("DELETE FROM pharos_superagent.message_origins WHERE created_at < clock_timestamp() - ($1::bigint * interval '1 day')", vec![days.into()])).await.map_err(|_| Error::Unavailable)?.rows_affected();
        let aged_run = tx.execute_raw(stmt("DELETE FROM pharos_superagent.run_origins WHERE created_at < clock_timestamp() - ($1::bigint * interval '1 day')", vec![days.into()])).await.map_err(|_| Error::Unavailable)?.rows_affected();
        let orphans = tx.execute_raw(stmt("DELETE FROM pharos_superagent.message_origins mo WHERE NOT EXISTS (SELECT 1 FROM pharos_business.messages m WHERE m.tenant_id=mo.tenant AND m.channel_id=mo.channel AND m.message_id=mo.message_id)", vec![])).await.map_err(|_| Error::Unavailable)?.rows_affected();
        Ok((aged_message, aged_run, orphans))
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(counts) if dry_run => {
            tx.rollback().await.map_err(|_| Error::Unavailable)?;
            Ok(counts)
        }
        Ok(counts) => {
            tx.commit().await.map_err(|_| Error::UnknownCommit)?;
            Ok(counts)
        }
        Err(e) => { let _ = tx.rollback().await; Err(e) }
    }
}
