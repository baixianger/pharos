//! Staged exact identity-data comparison. This is not a backup capability.
use super::postgres_store::{IdentityCatalogVersion, validate_app_version_on};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompareError {
    Unavailable,
    Mismatch,
    Limit,
}
const TABLES: &[&str] = &[
    "account",
    "deviceCode",
    "invitation",
    "member",
    "organization",
    "organizationRole",
    "pharos_identity_manifest",
    "session",
    "team",
    "teamMember",
    "user",
    "verification",
];
const MAX_ROWS: i64 = 100_000;
const MAX_ROW_BYTES: i64 = 8_192;
const PAGE: i64 = 100;

/// Compare fixed owned identity tables, without emitting row data. Caller must
/// retain source locks, independently prove the restore is an isolated target,
/// and ensure no uncooperative schema/sequence writers exist.
pub(super) async fn compare_restored(
    source: &DatabaseTransaction,
    target: &DatabaseTransaction,
    expected_nonce: &str,
) -> Result<(), CompareError> {
    let nonce = tokio::time::timeout(
        Duration::from_secs(30),
        validate_app_version_on(target, IdentityCatalogVersion::V1),
    )
    .await
    .map_err(|_| CompareError::Unavailable)?
    .map_err(|_| CompareError::Mismatch)?;
    if nonce != expected_nonce {
        return Err(CompareError::Mismatch);
    }
    let result=tokio::time::timeout(Duration::from_secs(120),async {
        target.execute_unprepared("SET LOCAL lock_timeout = '5s'").await.map_err(|_|CompareError::Unavailable)?;
        target.execute_unprepared("SET LOCAL TIME ZONE 'UTC'").await.map_err(|_|CompareError::Unavailable)?;
        // Target app is allowed UPDATE on these tables except manifest; a SHARE
        // lock needs SELECT, so exact-v1 app ACL must remain in force.
        target.execute_unprepared("LOCK TABLE pharos_identity.account, pharos_identity.\"deviceCode\", pharos_identity.invitation, pharos_identity.member, pharos_identity.organization, pharos_identity.\"organizationRole\", pharos_identity.pharos_identity_manifest, pharos_identity.session, pharos_identity.team, pharos_identity.\"teamMember\", pharos_identity.\"user\", pharos_identity.verification IN ACCESS SHARE MODE").await.map_err(|_|CompareError::Unavailable)?;
        for table in TABLES {
            // TABLES is an exhaustive compile-time allowlist, never caller SQL.
            let quoted=format!("pharos_identity.\"{}\"",table);
            let count_sql=format!("SELECT count(*)::bigint AS value FROM {quoted}");
            let a=source.query_one_raw(Statement::from_string(DbBackend::Postgres,count_sql.clone())).await.map_err(|_|CompareError::Unavailable)?.ok_or(CompareError::Unavailable)?.try_get::<i64>("","value").map_err(|_|CompareError::Unavailable)?;
            let b=target.query_one_raw(Statement::from_string(DbBackend::Postgres,count_sql)).await.map_err(|_|CompareError::Unavailable)?.ok_or(CompareError::Unavailable)?.try_get::<i64>("","value").map_err(|_|CompareError::Unavailable)?;
            if a!=b {return Err(CompareError::Mismatch)}
            if a>MAX_ROWS {return Err(CompareError::Limit)}
            let mut offset=0;
            while offset<a {
                // CASE refuses large rows before returning them to the process.
                let sql=format!("SELECT CASE WHEN octet_length(row_to_json(t)::text)<={MAX_ROW_BYTES} THEN row_to_json(t)::text ELSE NULL END AS value FROM {quoted} t ORDER BY row_to_json(t)::text COLLATE \"C\" LIMIT {PAGE} OFFSET {offset}");
                let left=source.query_all_raw(Statement::from_string(DbBackend::Postgres,sql.clone())).await.map_err(|_|CompareError::Unavailable)?;
                let right=target.query_all_raw(Statement::from_string(DbBackend::Postgres,sql)).await.map_err(|_|CompareError::Unavailable)?;
                if left.len()!=right.len() || left.is_empty() {return Err(CompareError::Mismatch)}
                for (l,r) in left.iter().zip(right.iter()) {
                    let x=l.try_get::<Option<String>>("","value").map_err(|_|CompareError::Unavailable)?.ok_or(CompareError::Limit)?;
                    let y=r.try_get::<Option<String>>("","value").map_err(|_|CompareError::Unavailable)?.ok_or(CompareError::Limit)?;
                    if x!=y{return Err(CompareError::Mismatch)}
                }
                offset+=left.len() as i64;
            }
        }
        Ok(())
    }).await.unwrap_or(Err(CompareError::Unavailable));
    result
}
