//! Test-only helper. The caller must construct an authenticated checked waiting
//! transaction and hold the exact request row in a second owned PG session.
//! This helper is not a standalone test or a substitute for that fixture.
use super::*;
use std::time::Duration;
#[derive(Clone,Copy)]
pub(super) enum Deadline { Budget, Request }
/// Both pids and backend-start values must be captured from the actual owned
/// sessions before launching the checked waiter. Returns only after PostgreSQL
/// proves that exact waiter is blocked by the exact holder and the selected
/// database deadline has passed. It never prints connection data or SQL errors.
pub(super) async fn observe_blocked_past_deadline(
    observer:&better_auth::seaorm::sea_orm::DatabaseConnection,
    holder_pid:i32,holder_start:i64,waiter_pid:i32,waiter_start:i64,
    tenant:&str,run:&str,request:&str,deadline:Deadline,
)->Result<()> {
    let until=tokio::time::Instant::now()+Duration::from_secs(80);
    let mut blocked=false;
    loop {
        let sql=match deadline {
            Deadline::Budget=>"SELECT EXISTS(SELECT 1 FROM pg_stat_activity h JOIN pg_stat_activity w ON true JOIN pharos_superagent.run r ON r.tenant=$5 AND r.id=$6 WHERE h.pid=$1 AND floor(extract(epoch FROM h.backend_start)*1000000)::bigint=$2 AND w.pid=$3 AND floor(extract(epoch FROM w.backend_start)*1000000)::bigint=$4 AND $1::int=ANY(pg_blocking_pids($3::int)) AND r.deadline_at<=clock_timestamp()) AS crossed, EXISTS(SELECT 1 FROM pg_stat_activity h JOIN pg_stat_activity w ON true WHERE h.pid=$1 AND floor(extract(epoch FROM h.backend_start)*1000000)::bigint=$2 AND w.pid=$3 AND floor(extract(epoch FROM w.backend_start)*1000000)::bigint=$4 AND $1::int=ANY(pg_blocking_pids($3::int))) AS blocked",
            Deadline::Request=>"SELECT EXISTS(SELECT 1 FROM pg_stat_activity h JOIN pg_stat_activity w ON true JOIN pharos_human.requests q ON q.tenant=$5 AND q.run_id=$6 AND q.id=$7 WHERE h.pid=$1 AND floor(extract(epoch FROM h.backend_start)*1000000)::bigint=$2 AND w.pid=$3 AND floor(extract(epoch FROM w.backend_start)*1000000)::bigint=$4 AND $1::int=ANY(pg_blocking_pids($3::int)) AND q.expires_at<=extract(epoch FROM clock_timestamp())) AS crossed, EXISTS(SELECT 1 FROM pg_stat_activity h JOIN pg_stat_activity w ON true WHERE h.pid=$1 AND floor(extract(epoch FROM h.backend_start)*1000000)::bigint=$2 AND w.pid=$3 AND floor(extract(epoch FROM w.backend_start)*1000000)::bigint=$4 AND $1::int=ANY(pg_blocking_pids($3::int))) AS blocked",
        };
        let mut values=vec![holder_pid.into(),holder_start.into(),waiter_pid.into(),waiter_start.into(),tenant.into(),run.into()];
        if matches!(deadline,Deadline::Request){values.push(request.into())}
        let row=observer.query_one_raw(stmt(sql,values)).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        blocked|=row.try_get::<bool>("","blocked").map_err(|_|Error::Unavailable)?;
        let crossed:bool=row.try_get("","crossed").map_err(|_|Error::Unavailable)?;
        if blocked && crossed{return Ok(())}
        if tokio::time::Instant::now()>=until{return Err(Error::Unavailable)}
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
