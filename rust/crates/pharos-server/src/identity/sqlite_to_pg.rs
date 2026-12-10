//! Offline SQLite -> PostgreSQL identity row copy for one already initialized store.
//! Sessions and pending device codes are deliberately not copied.
use super::{PgIdentityError, PgIdentityStore};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement, TransactionTrait};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdentityMigrationReport {
    pub users: u64,
    pub accounts: u64,
    pub organizations: u64,
    pub members: u64,
    pub teams: u64,
    pub team_members: u64,
}

fn sqlite(path: &Path) -> Result<Connection, PgIdentityError> {
    if !path.is_absolute() {
        return Err(PgIdentityError::Unavailable);
    }
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|_| PgIdentityError::Unavailable)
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

/// Copy framework rows into an empty checked PostgreSQL identity store.
/// An existing user row means the target was already adopted; nothing is merged.
pub async fn migrate_sqlite_identity(
    checked: &PgIdentityStore,
    sqlite_path: &Path,
) -> Result<IdentityMigrationReport, PgIdentityError> {
    let src = sqlite(sqlite_path)?;
    let version: i64 = src
        .query_row(
            "SELECT format_version FROM pharos_identity_manifest",
            [],
            |row| row.get(0),
        )
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    if version != 2 {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    let db = checked.database();
    let existing: i64 = {
        let row = db
            .query_one_raw(Statement::from_string(DbBackend::Postgres, "SELECT count(*)::bigint AS value FROM pharos_identity.\"user\"".to_owned()))
            .await
            .map_err(|_| PgIdentityError::Unavailable)?
            .ok_or(PgIdentityError::Unavailable)?;
        row.try_get("", "value").map_err(|_| PgIdentityError::Unavailable)?
    };
    if existing != 0 {
        return Err(PgIdentityError::AlreadyInitialized);
    }
    let tx = db.begin().await.map_err(|_| PgIdentityError::Unavailable)?;
    let outcome = copy_all(&tx, &src).await;
    match outcome {
        Ok(report) => {
            tx.commit().await.map_err(|_| PgIdentityError::Unavailable)?;
            Ok(report)
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}

async fn copy_all(tx: &DatabaseTransaction, src: &Connection) -> Result<IdentityMigrationReport, PgIdentityError> {
    let users = copy_users(tx, src).await?;
    let accounts = copy_accounts(tx, src).await?;
    let organizations = copy_organizations(tx, src).await?;
    let teams = copy_teams(tx, src).await?;
    let members = copy_members(tx, src).await?;
    let team_members = copy_team_members(tx, src).await?;
    Ok(IdentityMigrationReport { users, accounts, organizations, members, teams, team_members })
}

async fn insert(tx: &DatabaseTransaction, table: &str, columns: &str, placeholders: &str, values: Vec<better_auth::seaorm::sea_orm::Value>) -> Result<(), PgIdentityError> {
    let sql = format!("INSERT INTO pharos_identity.{table}({columns}) VALUES({placeholders})");
    tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, values))
        .await
        .map(|_| ())
        .map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("insert into {table} failed: {e:?}"); } PgIdentityError::Unavailable })
}

async fn copy_users(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,name,email,emailVerified,image,createdAt,updatedAt FROM user ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| {
            Ok((
                text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?,
                text(row, 4)?, text(row, 5)?, text(row, 6)?,
            ))
        })
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for (id, name, email, verified, image, created, updated) in rows {
        let (id, name, email, verified, created, updated) = (
            id.ok_or(PgIdentityError::UnsupportedSchema)?,
            name.ok_or(PgIdentityError::UnsupportedSchema)?,
            email.ok_or(PgIdentityError::UnsupportedSchema)?,
            verified.ok_or(PgIdentityError::UnsupportedSchema)?,
            created.ok_or(PgIdentityError::UnsupportedSchema)?,
            updated.ok_or(PgIdentityError::UnsupportedSchema)?,
        );
        insert(
            tx,
            "\"user\"",
            "id,name,email,\"emailVerified\",image,\"createdAt\",\"updatedAt\"",
            "$1::text,$2::text,$3::text,$4::boolean,$5::text,$6::timestamptz,$7::timestamptz",
            vec![id.into(), name.into(), email.into(), verified.into(), image.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)), created.into(), updated.into()],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}

async fn copy_accounts(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,accountId,providerId,userId,accessToken,refreshToken,idToken,accessTokenExpiresAt,refreshTokenExpiresAt,scope,password,createdAt,updatedAt FROM account ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| {
            let mut cells = Vec::with_capacity(13);
            for index in 0..13 {
                cells.push(text(row, index)?);
            }
            Ok(cells)
        })
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for cells in rows {
        let required = |i: usize| cells.get(i).cloned().flatten().ok_or(PgIdentityError::UnsupportedSchema);
        let value = |i: usize| match cells.get(i).cloned().flatten() {
            Some(v) => better_auth::seaorm::sea_orm::Value::String(Some(v)),
            None => better_auth::seaorm::sea_orm::Value::String(None),
        };
        insert(
            tx,
            "account",
            "id,\"accountId\",\"providerId\",\"userId\",\"accessToken\",\"refreshToken\",\"idToken\",\"accessTokenExpiresAt\",\"refreshTokenExpiresAt\",scope,password,\"createdAt\",\"updatedAt\"",
            "$1::text,$2::text,$3::text,$4::text,$5::text,$6::text,$7::text,$8::timestamptz,$9::timestamptz,$10::text,$11::text,$12::timestamptz,$13::timestamptz",
            vec![
                required(0)?.into(),
                required(1)?.into(),
                required(2)?.into(),
                required(3)?.into(),
                value(4),
                value(5),
                value(6),
                value(7),
                value(8),
                value(9),
                value(10),
                required(11)?.into(),
                required(12)?.into(),
            ],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}

async fn copy_organizations(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,name,slug,logo,createdAt,metadata FROM organization ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?, text(row, 4)?, text(row, 5)?)))
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for (id, name, slug, logo, created, metadata) in rows {
        let none = || better_auth::seaorm::sea_orm::Value::String(None);
        insert(
            tx,
            "organization",
            "id,name,slug,logo,\"createdAt\",metadata",
            "$1::text,$2::text,$3::text,$4::text,$5::timestamptz,$6::text",
            vec![
                id.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                name.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                slug.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                logo.map(Into::into).unwrap_or_else(none),
                created.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                metadata.map(Into::into).unwrap_or_else(none),
            ],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}

async fn copy_members(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,\"organizationId\",\"userId\",role,\"createdAt\" FROM member ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?, text(row, 4)?)))
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for (id, org, user, role, created) in rows {
        insert(
            tx,
            "member",
            "id,\"organizationId\",\"userId\",role,\"createdAt\"",
            "$1::text,$2::text,$3::text,$4::text,$5::timestamptz",
            vec![
                id.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                org.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                user.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                role.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                created.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
            ],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}

async fn copy_teams(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,name,\"memberCount\",\"organizationId\",\"createdAt\",\"updatedAt\" FROM team ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?, text(row, 4)?, text(row, 5)?)))
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for (id, name, members, org, created, updated) in rows {
        insert(
            tx,
            "team",
            "id,name,\"memberCount\",\"organizationId\",\"createdAt\",\"updatedAt\"",
            "$1::text,$2::text,$3::integer,$4::text,$5::timestamptz,$6::timestamptz",
            vec![
                id.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                name.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                members.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                org.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                created.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                updated.map(Into::into).unwrap_or_else(|| better_auth::seaorm::sea_orm::Value::String(None)),
            ],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}

async fn copy_team_members(tx: &DatabaseTransaction, src: &Connection) -> Result<u64, PgIdentityError> {
    let mut statement = src
        .prepare("SELECT id,\"teamId\",\"userId\",\"membershipKey\",\"createdAt\" FROM teamMember ORDER BY id")
        .map_err(|_| PgIdentityError::Unavailable)?;
    let rows: Vec<_> = statement
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?, text(row, 4)?)))
        .map_err(|_| PgIdentityError::Unavailable)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    let mut count = 0u64;
    for (id, team, user, key, created) in rows {
        insert(
            tx,
            "\"teamMember\"",
            "id,\"teamId\",\"userId\",\"membershipKey\",\"createdAt\"",
            "$1::text,$2::text,$3::text,$4::text,$5::timestamptz",
            vec![
                id.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                team.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                user.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                key.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
                created.ok_or(PgIdentityError::UnsupportedSchema)?.into(),
            ],
        )
        .await?;
        count += 1;
    }
    Ok(count)
}
