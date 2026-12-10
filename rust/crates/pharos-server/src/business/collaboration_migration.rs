//! Offline SQLite collaboration -> PostgreSQL business copy. No merge, no sessions.
use super::store::{Error, Result, stmt};
use crate::{TenantId, identity::PgIdentityStore};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollaborationMigrationReport {
    pub channels: u64,
    pub members: u64,
    pub threads: u64,
    pub messages: u64,
    pub tasks: u64,
}

/// Copy one tenant's SQLite collaboration store into an empty PostgreSQL tenant.
/// The target tenant must already be ready and must have no channels.
pub async fn migrate_collaboration(
    checked: &PgIdentityStore,
    tenant: &TenantId,
    sqlite_root: &Path,
) -> Result<CollaborationMigrationReport> {
    if !sqlite_root.is_absolute() {
        return Err(Error::Invalid);
    }
    let dir = sqlite_root.join("catalog").join("tenants");
    let mut chosen: Option<std::path::PathBuf> = None;
    let entries = std::fs::read_dir(&dir).map_err(|_| Error::Invalid)?;
    for entry in entries {
        let path = entry.map_err(|_| Error::Invalid)?.path();
        if path.join("collaboration.sqlite3").is_file() {
            if chosen.is_some() {
                return Err(Error::Invalid);
            }
            chosen = Some(path);
        }
    }
    let tenant_dir = chosen.ok_or(Error::Invalid)?;
    if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("migrating from {}", tenant_dir.display()); }
    let src = Connection::open_with_flags(
        tenant_dir.join("collaboration.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| Error::Unavailable)?;
    let db = checked.database();
    let identity = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    super::catalog::validate(&db, &identity.1, &identity.2).await?;
    if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("identity+catalog ok"); }
    let tx = db.begin().await.map_err(|_| Error::Unavailable)?;
    let outcome = copy_all(&tx, tenant, &src).await;
    match outcome {
        Ok(report) => {
            tx.commit().await.map_err(|_| Error::UnknownCommit)?;
            Ok(report)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}

fn text(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    use rusqlite::types::ValueRef;
    match row.get_ref(index)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) => Ok(Some(String::from_utf8_lossy(bytes).into_owned())),
        ValueRef::Integer(v) => Ok(Some(v.to_string())),
        ValueRef::Real(v) => Ok(Some(v.to_string())),
        _ => Err(rusqlite::Error::InvalidColumnType(index, "value".into(), rusqlite::types::Type::Null)),
    }
}
fn f64_of(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<f64>> {
    use rusqlite::types::ValueRef;
    match row.get_ref(index)? {
        ValueRef::Null => Ok(None),
        ValueRef::Real(v) => Ok(Some(v)),
        ValueRef::Integer(v) => Ok(Some(v as f64)),
        _ => Err(rusqlite::Error::InvalidColumnType(index, "value".into(), rusqlite::types::Type::Null)),
    }
}

async fn copy_all(
    tx: &better_auth::seaorm::sea_orm::DatabaseTransaction,
    tenant: &TenantId,
    src: &Connection,
) -> Result<CollaborationMigrationReport> {
    let exists = tx
        .query_one_raw(stmt(
            "SELECT count(*)::bigint AS value FROM pharos_business.channels WHERE tenant_id=$1",
            vec![tenant.as_str().into()],
        ))
        .await
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Unavailable)?
        .try_get::<i64>("", "value")
        .map_err(|_| Error::Unavailable)?;
    if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("existing channels = {exists}"); }
    if exists != 0 {
        return Err(Error::Conflict);
    }
    let channels = copy_channels(tx, tenant, src).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("channels failed: {e:?}"); } e })?;
    let members = copy_members(tx, tenant, src).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("members failed: {e:?}"); } e })?;
    let threads = copy_threads(tx, tenant, src).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("threads failed: {e:?}"); } e })?;
    let messages = copy_messages(tx, tenant, src).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("messages failed: {e:?}"); } e })?;
    let tasks = copy_tasks(tx, tenant, src).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("tasks failed: {e:?}"); } e })?;
    if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("copied channels={channels} members={members} threads={threads} messages={messages} tasks={tasks}"); }
    Ok(CollaborationMigrationReport { channels, members, threads, messages, tasks })
}

async fn copy_channels(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &TenantId, src: &Connection) -> Result<u64> {
    let mut s = src.prepare("SELECT id,title,created_at,deleted FROM channels ORDER BY id").map_err(|_| Error::Unavailable)?;
    let rows: Vec<_> = s
        .query_map([], |r| Ok((text(r, 0)?, text(r, 1)?, f64_of(r, 2)?, r.get::<_, i64>(3)?)))
        .map_err(|_| Error::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error::Unavailable)?;
    let mut count = 0;
    for (id, title, created, deleted) in rows {
        let sql = "INSERT INTO pharos_business.channels(tenant_id,channel_id,title,deleted,created_at) VALUES($1,$2,$3,$4,to_timestamp($5))";
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![
            tenant.as_str().into(),
            id.ok_or(Error::Invalid)?.into(),
            title.ok_or(Error::Invalid)?.into(),
            (deleted != 0).into(),
            (created.ok_or(Error::Invalid)? as i64).into(),
        ])).await.map_err(|_| Error::Unavailable)?;
        count += 1;
    }
    Ok(count)
}

async fn copy_members(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &TenantId, src: &Connection) -> Result<u64> {
    let mut s = src.prepare(
        "SELECT r.channel_id,a.owner_principal_id,a.membership_instance,r.role,m.deleted \
         FROM hosted_roles r JOIN hosted_actors a ON a.member_key=r.member_key \
         LEFT JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key \
         ORDER BY r.channel_id,r.member_key",
    ).map_err(|_| Error::Unavailable)?;
    let rows: Vec<_> = s
        .query_map([], |r| Ok((text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?, r.get::<_, Option<i64>>(4)?)))
        .map_err(|_| Error::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error::Unavailable)?;
    let mut count = 0;
    for (channel, principal, membership, role, deleted) in rows {
        let active = deleted.unwrap_or(0) == 0;
        let role = match role.as_deref() { Some("owner") => "owner", Some("reviewer") => "reviewer", _ => "member" };
        let sql = "INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role,active) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING";
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![
            tenant.as_str().into(),
            channel.ok_or(Error::Invalid)?.into(),
            principal.ok_or(Error::Invalid)?.into(),
            membership.ok_or(Error::Invalid)?.into(),
            role.into(),
            active.into(),
        ])).await.map_err(|_| Error::Unavailable)?;
        count += 1;
    }
    Ok(count)
}

async fn copy_threads(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &TenantId, src: &Connection) -> Result<u64> {
    let mut s = src.prepare("SELECT id,channel_id,title,status,created_at FROM chat_threads ORDER BY channel_id,id").map_err(|_| Error::Unavailable)?;
    let rows: Vec<_> = s
        .query_map([], |r| Ok((text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?, f64_of(r, 4)?)))
        .map_err(|_| Error::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error::Unavailable)?;
    let mut count = 0;
    for (id, channel, title, status, created) in rows {
        let status = match status.as_deref() { Some("archived") => "archived", _ => "open" };
        let sql = "INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title,status,created_at) VALUES($1,$2,$3,$4,$5,to_timestamp($6)) ON CONFLICT DO NOTHING";
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![
            tenant.as_str().into(),
            channel.ok_or(Error::Invalid)?.into(),
            id.ok_or(Error::Invalid)?.into(),
            title.ok_or(Error::Invalid)?.into(),
            status.into(),
            (created.ok_or(Error::Invalid)? as i64).into(),
        ])).await.map_err(|_| Error::Unavailable)?;
        count += 1;
    }
    Ok(count)
}

async fn copy_messages(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &TenantId, src: &Connection) -> Result<u64> {
    let mut s = src.prepare(
        "SELECT m.id,m.channel_id,m.thread_id,m.text,m.reply_to_message_id,m.ts,m.target_member_ids_json,a.owner_principal_id,a.membership_instance,a.kind,a.actor_id,h.session_ref \
         FROM chat_messages m LEFT JOIN hosted_actors a ON a.member_key=m.author_member_id LEFT JOIN hosted_message_authors h ON h.message_id=m.id \
         ORDER BY m.channel_id,m.ts,m.id",
    ).map_err(|_| Error::Unavailable)?;
    let rows: Vec<_> = s
        .query_map([], |r| {
            Ok((
                text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?, text(r, 4)?, f64_of(r, 5)?,
                text(r, 6)?, text(r, 7)?, text(r, 8)?, text(r, 9)?, text(r, 10)?, text(r, 11)?,
            ))
        })
        .map_err(|_| Error::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error::Unavailable)?;
    let mut count = 0u64;
    let mut last_channel: Option<String> = None;
    let mut cursor = 0i64;
    for (id, channel, thread, body, reply, ts, targets, principal, membership, kind, actor, session) in rows {
        let channel = channel.ok_or(Error::Invalid)?;
        if last_channel.as_deref() != Some(channel.as_str()) {
            last_channel = Some(channel.clone());
            cursor = 0;
        }
        cursor += 1;
        let principal = principal.ok_or(Error::Invalid)?;
        let membership = membership.ok_or(Error::Invalid)?;
        let kind = match kind.as_deref() { Some("agent") => "agent", _ => "human" };
        let actor_id = actor.unwrap_or_else(|| principal.clone());
        let _ = targets;
        let sql = "INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,reply_id,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,created_at,commit_cursor) \
                   VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,to_timestamp($12),$13)";
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![
            tenant.as_str().into(),
            channel.into(),
            id.ok_or(Error::Invalid)?.into(),
            thread.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)),
            body.unwrap_or_default().into(),
            reply.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)),
            principal.into(),
            membership.into(),
            kind.into(),
            actor_id.into(),
            session.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)),
            (ts.ok_or(Error::Invalid)? as i64).into(),
            cursor.into(),
        ])).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("message insert failed: {e:?}"); } Error::Unavailable })?;
        count += 1;
    }
    Ok(count)
}

async fn copy_tasks(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &TenantId, src: &Connection) -> Result<u64> {
    let mut s = src.prepare("SELECT thread_id,channel_id,objective,state,revision,result,review_policy FROM hosted_tasks ORDER BY channel_id,thread_id").map_err(|_| Error::Unavailable)?;
    let rows: Vec<_> = s
        .query_map([], |r| Ok((text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?, r.get::<_, i64>(4)?, text(r, 5)?, text(r, 6)?)))
        .map_err(|_| Error::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error::Unavailable)?;
    let allowed = ["ready","queued","running","awaiting_review","completed","failed","cancel_requested","cancelled","uncertain"];
    let mut count = 0u64;
    let mut last_channel: Option<String> = None;
    let mut cursor = 0i64;
    for (thread, channel, objective, state, revision, result, policy) in rows {
        let channel = channel.ok_or(Error::Invalid)?;
        if last_channel.as_deref() != Some(channel.as_str()) {
            last_channel = Some(channel.clone());
            cursor = 0;
        }
        cursor += 1;
        let state = state.ok_or(Error::Invalid)?;
        if !allowed.contains(&state.as_str()) { return Err(Error::Invalid); }
        let policy = match policy.as_deref() { Some("required") => "required", Some("none") => "none", _ => return Err(Error::Invalid) };
        let sql = "INSERT INTO pharos_business.tasks(tenant_id,channel_id,thread_id,objective,state,revision,result,review_policy,created_cursor) \
                   VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)";
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![
            tenant.as_str().into(),
            channel.into(),
            thread.ok_or(Error::Invalid)?.into(),
            objective.ok_or(Error::Invalid)?.into(),
            state.into(),
            revision.into(),
            result.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)),
            policy.into(),
            cursor.into(),
        ])).await.map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("task insert failed: {e:?}"); } Error::Unavailable })?;
        count += 1;
    }
    Ok(count)
}
