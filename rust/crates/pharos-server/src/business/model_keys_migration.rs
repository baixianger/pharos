//! Offline pharos_model_keys v1 -> v2 upgrade: immutable usage events.
use super::store::{Error, Result, stmt};
use crate::identity::PgIdentityStore;
use better_auth::seaorm::sea_orm::{ConnectionTrait, TransactionTrait};

fn trace(step: &str) {
    if std::env::var_os("PHAROS_MODEL_KEYS_TRACE").is_some() {
        eprintln!("model-keys-migration step: {step}");
    }
}

pub async fn migrate_v1_to_v2(checked: &PgIdentityStore, migration_url: &str) -> Result<()> {
    trace("identity");
    let id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    let migration = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), migration.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    let work: Result<()> = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,19) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'").await.map_err(|_| Error::Unavailable)?;
        tx.execute_unprepared("LOCK TABLE pharos_model_keys.manifest IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|e|{trace(&format!("lock failed: {e}")); Error::Unavailable})?;
        let identity = tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i", vec![id.0.clone().into(), id.1.clone().into(), id.3.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let manifest = tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=1 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_model_keys.manifest", vec![id.3.clone().into(), id.0.clone().into(), id.1.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let exists = tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_model_keys' AND c.relname='usage_events') AS value", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get::<bool>("", "value").map_err(|_| Error::Unavailable)?;
        if exists { return Err(Error::Conflict); }
        tx.execute_unprepared("CREATE TABLE pharos_model_keys.usage_events (tenant_id text NOT NULL, run text NOT NULL, turn text NOT NULL, input_tokens bigint, output_tokens bigint, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(tenant_id,run,turn))").await.map_err(|e|{trace(&format!("ledger ddl failed: {e}")); Error::Unavailable})?;
        let role = super::quoted_role(&id.2)?;
        tx.execute_unprepared(&format!("GRANT SELECT, INSERT ON pharos_model_keys.usage_events TO {role}")).await.map_err(|e|{trace(&format!("ledger grant failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_model_keys.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_model_keys.manifest SET format_version=2; ALTER TABLE pharos_model_keys.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=2)").await.map_err(|e|{trace(&format!("version bump failed: {e}")); Error::Unavailable})?;
        trace("version 2");
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(()) => tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await.map_err(|_| Error::UnknownCommit)?.map_err(|_| Error::UnknownCommit),
        Err(e) => { tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?; Err(e) }
    }
}
