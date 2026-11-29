//! Private pinned target session for a separately owned, empty restore target.
use super::held_source::HeldSource;
use super::postgres_store::{IdentityCatalogVersion, validate_app_version_on};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetError {
    Unavailable,
    Invalid,
}

/// Caller must own and verify the empty isolated target resource and be the sole
/// writer; this type proves only a pinned session and distinct lock namespace.
pub(super) struct HeldRestoreTarget {
    tx: DatabaseTransaction,
    expected_role: String,
    validated: bool,
}

async fn try_lock(tx: &DatabaseTransaction, key: i64) -> Result<bool, TargetError> {
    tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_catalog.pg_try_advisory_xact_lock($1::bigint) AS value",
        [key.into()],
    ))
    .await
    .map_err(|_| TargetError::Unavailable)?
    .ok_or(TargetError::Unavailable)?
    .try_get("", "value")
    .map_err(|_| TargetError::Unavailable)
}

/// These are xact-scoped locks on pinned sessions, not a proof of separate
/// clusters or trusted restoration. Random collisions fail closed.
async fn prove_distinct(
    source: &DatabaseTransaction,
    target: &DatabaseTransaction,
) -> Result<(), TargetError> {
    let a = i64::from_ne_bytes(
        uuid::Uuid::new_v4().as_bytes()[..8]
            .try_into()
            .map_err(|_| TargetError::Unavailable)?,
    );
    let b = i64::from_ne_bytes(
        uuid::Uuid::new_v4().as_bytes()[..8]
            .try_into()
            .map_err(|_| TargetError::Unavailable)?,
    );
    if a == b
        || !try_lock(source, a).await?
        || !try_lock(target, a).await?
        || !try_lock(target, b).await?
        || !try_lock(source, b).await?
    {
        return Err(TargetError::Invalid);
    }
    Ok(())
}

impl HeldRestoreTarget {
    /// The trusted owner must first establish that the target resource is new,
    /// empty and isolated. No table locks are held while pg_restore writes.
    pub(super) async fn begin(
        source: &HeldSource,
        target_app: &DatabaseConnection,
        expected_role: &str,
    ) -> Result<Self, TargetError> {
        if expected_role.is_empty() {
            return Err(TargetError::Invalid);
        }
        let tx = tokio::time::timeout(Duration::from_secs(10), target_app.begin())
            .await
            .map_err(|_| TargetError::Unavailable)?
            .map_err(|_| TargetError::Unavailable)?;
        let checked = tokio::time::timeout(Duration::from_secs(30), async {
            tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15min'").await.map_err(|_| TargetError::Unavailable)?;
            let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT current_user::text AS role, session_user::text AS session_role, current_setting('server_version_num')::int / 10000 AS major, (SELECT rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls FROM pg_catalog.pg_roles WHERE rolname=current_user) AS privileged, EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_identity') AS identity_exists, EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE c.relkind IN ('r','v','m','S') AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg_toast%') AS objects_exist"))
                .await.map_err(|_| TargetError::Unavailable)?.ok_or(TargetError::Unavailable)?;
            if row.try_get::<String>("", "role").map_err(|_| TargetError::Unavailable)? != expected_role
                || row.try_get::<String>("", "session_role").map_err(|_| TargetError::Unavailable)? != expected_role
                || row.try_get::<i32>("", "major").map_err(|_| TargetError::Unavailable)? != 18
                || row.try_get::<bool>("", "privileged").map_err(|_| TargetError::Unavailable)?
                || row.try_get::<bool>("", "identity_exists").map_err(|_| TargetError::Unavailable)?
                || row.try_get::<bool>("", "objects_exist").map_err(|_| TargetError::Unavailable)? { return Err(TargetError::Invalid); }
            prove_distinct(source.transaction(), &tx).await
        }).await.unwrap_or(Err(TargetError::Unavailable));
        if let Err(e) = checked {
            tokio::time::timeout(Duration::from_secs(5), tx.rollback())
                .await
                .map_err(|_| TargetError::Unavailable)?
                .map_err(|_| TargetError::Unavailable)?;
            return Err(e);
        }
        Ok(Self {
            tx,
            expected_role: expected_role.to_owned(),
            validated: false,
        })
    }

    /// Confirm the psql session created with the restore connection settings
    /// owns this random session lock in this exact pinned target namespace.
    pub(super) async fn confirm_process_lock(&self, key: i64) -> Result<(), TargetError> {
        match tokio::time::timeout(Duration::from_secs(10), try_lock(&self.tx, key)).await {
            Ok(Ok(false)) => Ok(()),
            Ok(Ok(true)) => Err(TargetError::Invalid),
            _ => Err(TargetError::Unavailable),
        }
    }

    /// Call only after the owned restore process has terminated successfully.
    /// This validates the very same target transaction/session, with no pool reacquire.
    pub(super) async fn validate_after_restore(
        &mut self,
        expected_nonce: &str,
    ) -> Result<(), TargetError> {
        self.validated = false;
        let nonce = tokio::time::timeout(
            Duration::from_secs(30),
            validate_app_version_on(&self.tx, IdentityCatalogVersion::V1),
        )
        .await
        .map_err(|_| TargetError::Unavailable)?
        .map_err(|_| TargetError::Invalid)?;
        let row = self
            .tx
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_user::text AS role, session_user::text AS session_role",
            ))
            .await
            .map_err(|_| TargetError::Unavailable)?
            .ok_or(TargetError::Unavailable)?;
        if nonce != expected_nonce
            || row
                .try_get::<String>("", "role")
                .map_err(|_| TargetError::Unavailable)?
                != self.expected_role
            || row
                .try_get::<String>("", "session_role")
                .map_err(|_| TargetError::Unavailable)?
                != self.expected_role
        {
            return Err(TargetError::Invalid);
        }
        self.validated = true;
        Ok(())
    }

    /// Revalidate after any potentially untrusted activity; callers must hold
    /// the controlled target writer/DDL exclusion while comparing data.
    pub(super) fn transaction(&self) -> Result<&DatabaseTransaction, TargetError> {
        if self.validated {
            Ok(&self.tx)
        } else {
            Err(TargetError::Invalid)
        }
    }
    pub(super) async fn close(self) -> Result<(), TargetError> {
        tokio::time::timeout(Duration::from_secs(5), self.tx.rollback())
            .await
            .map_err(|_| TargetError::Unavailable)?
            .map_err(|_| TargetError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};
    use tracing::instrument::WithSubscriber;

    #[tokio::test]
    #[ignore = "requires owned isolated PostgreSQL databases and private synthetic config"]
    async fn real_rendezvous_rejects_same_database_alias_and_accepts_distinct_database() {
        let result: Result<(), ()> = async {
            let path = PathBuf::from(std::env::var_os("PHAROS_PG_RENDEZVOUS_CONFIG").ok_or(())?);
            let meta = std::fs::symlink_metadata(&path).map_err(|_| ())?;
            if !path.is_absolute()
                || !meta.file_type().is_file()
                || meta.permissions().mode() & 0o077 != 0
            {
                return Err(());
            }
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
            if value.as_object().ok_or(())?.len() != 3 {
                return Err(());
            }
            let source = value
                .get("source_url")
                .and_then(serde_json::Value::as_str)
                .ok_or(())?;
            let alias = value
                .get("same_database_alias_url")
                .and_then(serde_json::Value::as_str)
                .ok_or(())?;
            let target = value
                .get("independent_target_url")
                .and_then(serde_json::Value::as_str)
                .ok_or(())?;
            let mut needles = Vec::new();
            for raw in [source, alias, target] {
                needles.push(raw.to_owned());
                let parsed = url::Url::parse(raw).map_err(|_| ())?;
                let encoded = parsed.password().filter(|s| !s.is_empty()).ok_or(())?;
                needles.push(encoded.to_owned());
                let q = format!("p={}", encoded.replace('+', "%2B"));
                needles.push(
                    url::form_urlencoded::parse(q.as_bytes())
                        .next()
                        .ok_or(())?
                        .1
                        .into_owned(),
                );
            }
            let guard = crate::identity::PgSecretGuard::new(needles);
            let checked: Result<(), ()> = async {
                let source_db = super::super::postgres_store::connect(source, false)
                    .await
                    .map_err(|_| ())?;
                let alias_db = super::super::postgres_store::connect(alias, false)
                    .await
                    .map_err(|_| ())?;
                let target_db = super::super::postgres_store::connect(target, false)
                    .await
                    .map_err(|_| ())?;
                let source_tx = source_db.begin().await.map_err(|_| ())?;
                let alias_tx = alias_db.begin().await.map_err(|_| ())?;
                let target_tx = target_db.begin().await.map_err(|_| ())?;
                let same_rejected = matches!(
                    prove_distinct(&source_tx, &alias_tx).await,
                    Err(TargetError::Invalid)
                );
                let different_accepted = prove_distinct(&source_tx, &target_tx).await.is_ok();
                let (a, b, c) = tokio::join!(
                    source_tx.rollback(),
                    alias_tx.rollback(),
                    target_tx.rollback()
                );
                if !same_rejected || !different_accepted || a.is_err() || b.is_err() || c.is_err() {
                    return Err(());
                }
                Ok(())
            }
            .with_subscriber(guard.subscriber())
            .await;
            if !guard.safe_and_observed() {
                return Err(());
            }
            checked
        }
        .await;
        assert!(
            result.is_ok(),
            "isolated rendezvous fixture failed; details suppressed"
        );
    }
}
