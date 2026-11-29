//! Staged private migration source transaction; not wired to a public API.
use super::postgres_store::{IdentityCatalogVersion, validate_app_version, validate_catalog};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldError {
    Unavailable,
    Invalid,
    DuplicateMembers,
    Cancelled,
    UnknownCommit,
}

/// Owns the transaction across snapshot export and the backup operation.
/// External cancellation and process death rely on the database connection
/// dropping; no immediate cleanup guarantee is asserted.
pub(super) struct HeldSource {
    tx: DatabaseTransaction,
    app: DatabaseConnection,
    pub(super) snapshot: String,
    pub(super) nonce: String,
}
async fn execute(tx: &DatabaseTransaction, sql: &str) -> Result<(), HoldError> {
    tx.execute_unprepared(sql)
        .await
        .map(|_| ())
        .map_err(|_| HoldError::Unavailable)
}
async fn lock(tx: &DatabaseTransaction, key: i64) -> Result<bool, HoldError> {
    tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_catalog.pg_try_advisory_xact_lock($1::bigint) AS value",
        vec![key.into()],
    ))
    .await
    .map_err(|_| HoldError::Unavailable)?
    .ok_or(HoldError::Unavailable)?
    .try_get("", "value")
    .map_err(|_| HoldError::Unavailable)
}
async fn rollback(tx: DatabaseTransaction) -> Result<(), HoldError> {
    tokio::time::timeout(Duration::from_secs(5), tx.rollback())
        .await
        .map_err(|_| HoldError::Unavailable)?
        .map_err(|_| HoldError::Unavailable)
}

/// The caller must enforce and verify the offline writer stop and object scope.
/// Source/app are private checked connections; target restoration is separate.
pub(super) async fn hold_source(
    owner: &DatabaseConnection,
    app: &DatabaseConnection,
) -> Result<HeldSource, HoldError> {
    let nonce = tokio::time::timeout(
        Duration::from_secs(30),
        validate_app_version(app, IdentityCatalogVersion::V1),
    )
    .await
    .map_err(|_| HoldError::Unavailable)?
    .map_err(|_| HoldError::Invalid)?;
    let app_tx = tokio::time::timeout(Duration::from_secs(10), app.begin())
        .await
        .map_err(|_| HoldError::Unavailable)?
        .map_err(|_| HoldError::Unavailable)?;
    let tx = match tokio::time::timeout(Duration::from_secs(10), owner.begin()).await {
        Ok(Ok(tx)) => tx,
        _ => {
            rollback(app_tx).await?;
            return Err(HoldError::Unavailable);
        }
    };
    let result=tokio::time::timeout(Duration::from_secs(30),async {
        execute(&tx,"SET LOCAL lock_timeout = '5s'").await?;
        execute(&tx,"SET LOCAL TIME ZONE 'UTC'").await?;
        execute(&tx,"SET LOCAL idle_in_transaction_session_timeout = '15min'").await?;
        execute(&app_tx,"SET LOCAL idle_in_transaction_session_timeout = '30s'").await?;
        let key_a=i64::from_ne_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().map_err(|_|HoldError::Unavailable)?);
        let key_b=i64::from_ne_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().map_err(|_|HoldError::Unavailable)?);
        if key_a==key_b || !lock(&app_tx,key_a).await? || lock(&tx,key_a).await? || !lock(&tx,key_b).await? || lock(&app_tx,key_b).await? {return Err(HoldError::Invalid)}
        execute(&tx,"SELECT pg_catalog.pg_advisory_xact_lock(1346914633, 1)").await?;
        let rows=tx.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT current_user::text AS role,session_user::text AS session_user,owner_role,app_role,instance_nonce,format_version,framework_revision,plugins FROM pharos_identity.pharos_identity_manifest".to_owned())).await.map_err(|_|HoldError::Unavailable)?;
        if rows.len()!=1 {return Err(HoldError::Invalid)}
        let row=&rows[0];
        let val=|k|row.try_get::<String>("",k).map_err(|_|HoldError::Invalid);
        let unsafe_role=tx.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname=current_user AND (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls OR EXISTS(SELECT 1 FROM pg_catalog.pg_roles x WHERE x.rolname<>current_user AND x.rolname<>'pg_database_owner' AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER')))) AS value".to_owned())).await.map_err(|_|HoldError::Unavailable)?.ok_or(HoldError::Unavailable)?.try_get::<bool>("","value").map_err(|_|HoldError::Unavailable)?;
        if unsafe_role {return Err(HoldError::Invalid)}
        if val("role")? != val("owner_role")? || val("session_user")? != val("owner_role")? || val("owner_role")? == val("app_role")? || val("instance_nonce")? != nonce || row.try_get::<i32>("","format_version").map_err(|_|HoldError::Invalid)? != 1 || val("framework_revision")? != "23c89f4e51999fe5767804879c82c60249cf9f84" || val("plugins")? != "email-password,session-management,organization,teams,device-authorization" {return Err(HoldError::Invalid)}
        validate_catalog(&tx,IdentityCatalogVersion::V1).await.map_err(|_|HoldError::Invalid)?;
        execute(&tx,"LOCK TABLE pharos_identity.account, pharos_identity.\"deviceCode\", pharos_identity.invitation, pharos_identity.member, pharos_identity.organization, pharos_identity.\"organizationRole\", pharos_identity.pharos_identity_manifest, pharos_identity.session, pharos_identity.team, pharos_identity.\"teamMember\", pharos_identity.\"user\", pharos_identity.verification IN SHARE ROW EXCLUSIVE MODE").await?;
        validate_catalog(&tx,IdentityCatalogVersion::V1).await.map_err(|_|HoldError::Invalid)?;
        let snapshot=tx.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_catalog.pg_export_snapshot() AS value".to_owned())).await.map_err(|_|HoldError::Unavailable)?.ok_or(HoldError::Unavailable)?.try_get::<String>("","value").map_err(|_|HoldError::Unavailable)?;
        Ok(snapshot)
    }).await.unwrap_or(Err(HoldError::Unavailable));
    if rollback(app_tx).await.is_err() {
        let _ = rollback(tx).await;
        return Err(HoldError::Unavailable);
    }
    match result {
        Ok(snapshot) => Ok(HeldSource {
            tx,
            app: app.clone(),
            snapshot,
            nonce,
        }),
        Err(e) => {
            rollback(tx).await?;
            Err(e)
        }
    }
}
impl HeldSource {
    pub(super) fn transaction(&self) -> &DatabaseTransaction {
        &self.tx
    }
    /// Only the private coordinator calls this after independently verified restore.
    /// No caller-controlled SQL or external boolean is accepted.
    pub(super) async fn commit_verified(
        self,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(), HoldError> {
        let tx = self.tx;
        if cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            rollback(tx).await?;
            return Err(HoldError::Cancelled);
        }
        let checked = tokio::time::timeout(
            Duration::from_secs(30),
            validate_app_version(&self.app, IdentityCatalogVersion::V1),
        )
        .await;
        if !matches!(checked,Ok(Ok(ref value)) if value==&self.nonce) {
            rollback(tx).await?;
            return Err(HoldError::Invalid);
        }
        let work=tokio::time::timeout(Duration::from_secs(30),async {
            let rows=tx.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT format_version,instance_nonce FROM pharos_identity.pharos_identity_manifest FOR UPDATE".to_owned())).await.map_err(|_|HoldError::Unavailable)?;
            if rows.len()!=1 || rows[0].try_get::<i32>("","format_version").map_err(|_|HoldError::Invalid)?!=1 || rows[0].try_get::<String>("","instance_nonce").map_err(|_|HoldError::Invalid)?!=self.nonce {return Err(HoldError::Invalid)}
            validate_catalog(&tx,IdentityCatalogVersion::V1).await.map_err(|_|HoldError::Invalid)?;
            let row=tx.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT EXISTS (SELECT 1 FROM pharos_identity.member GROUP BY \"organizationId\",\"userId\" HAVING count(*)>1) AS value".to_owned())).await.map_err(|_|HoldError::Unavailable)?.ok_or(HoldError::Unavailable)?;
            if row.try_get::<bool>("","value").map_err(|_|HoldError::Unavailable)? {return Err(HoldError::DuplicateMembers)}
            if cancelled.load(std::sync::atomic::Ordering::SeqCst) {return Err(HoldError::Cancelled)}
            execute(&tx,"ALTER TABLE pharos_identity.member ADD CONSTRAINT member_organization_user_unique UNIQUE (\"organizationId\",\"userId\")").await?;
            let changed=tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_identity.pharos_identity_manifest SET format_version=2 WHERE format_version=1 AND instance_nonce=$1",vec![self.nonce.clone().into()])).await.map_err(|_|HoldError::Unavailable)?;
            if changed.rows_affected()!=1 {return Err(HoldError::Invalid)}
            validate_catalog(&tx,IdentityCatalogVersion::V2).await.map_err(|_|HoldError::Invalid)?;
            if cancelled.load(std::sync::atomic::Ordering::SeqCst) {return Err(HoldError::Cancelled)}
            Ok(())
        }).await.unwrap_or(Err(HoldError::Unavailable));
        match work {
            Ok(()) => tokio::time::timeout(Duration::from_secs(15), tx.commit())
                .await
                .map_err(|_| HoldError::UnknownCommit)?
                .map_err(|_| HoldError::UnknownCommit),
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    /// Abort on any failed backup, restore or independent verification.
    pub(super) async fn abort(self) -> Result<(), HoldError> {
        rollback(self.tx).await
    }
}
