//! Offline superagent upgrades (legacy v3 -> current v6, v4 -> v5, v5 -> v6); every writer must already be stopped.
use super::store::{Error, Result, stmt};
use crate::identity::PgIdentityStore;
use better_auth::seaorm::sea_orm::{ConnectionTrait, TransactionTrait};

const V4_TABLES: &[&str] = &["channel","delivery","inbox","local_message_provenance","manifest","memory","message","model_tools","model_turns","node_effect_intent","run","run_plan","run_source","run_thread","source_consent","source_intent","subscription","subscription_head","user_setting"];

const V3_TABLES: &[&str] = &["channel","delivery","inbox","local_message_provenance","manifest","message","model_tools","model_turns","node_effect_intent","run","run_source","run_thread","source_consent","source_intent","subscription","subscription_head"];

fn trace(step: &str) {
    if std::env::var_os("PHAROS_SA_TRACE").is_some() {
        eprintln!("superagent-migration step: {step}");
    }
}


const V7_TABLES: &str = "CREATE TABLE pharos_superagent.run_origins (tenant text NOT NULL, run text NOT NULL, client_kind text NOT NULL CHECK(client_kind IN ('web','desktop','ios','android','node','unknown')), client_instance text, node_id text, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(tenant,run), FOREIGN KEY(tenant,run) REFERENCES pharos_superagent.run(tenant,id)); CREATE TABLE pharos_superagent.message_origins (tenant text NOT NULL, channel text NOT NULL, message_id text NOT NULL, client_kind text NOT NULL CHECK(client_kind IN ('web','desktop','ios','android','node','unknown')), client_instance text, node_id text, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(tenant,channel,message_id))";

async fn apply_v7(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, role: &str) -> Result<()> {
    tx.execute_unprepared(V7_TABLES).await.map_err(|e|{trace(&format!("v7 tables failed: {e}")); Error::Unavailable})?;
    tx.execute_unprepared(&format!("GRANT SELECT, INSERT ON pharos_superagent.run_origins, pharos_superagent.message_origins TO {role}")).await.map_err(|e|{trace(&format!("v7 grants failed: {e}")); Error::Unavailable})?;
    tx.execute_unprepared("ALTER TABLE pharos_superagent.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_superagent.manifest SET format_version=7; ALTER TABLE pharos_superagent.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=7)").await.map_err(|e|{trace(&format!("v7 version bump failed: {e}")); Error::Unavailable})?;
    Ok(())
}

pub async fn migrate_v3_to_v4(checked: &PgIdentityStore, migration_url: &str) -> Result<()> {
    trace("identity");
    let id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    trace("connect");
    let migration = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), migration.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    trace("begin");
    let work: Result<()> = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,7) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        trace("advisory lock");
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'").await.map_err(|_| Error::Unavailable)?;
        tx.execute_unprepared("LOCK TABLE pharos_superagent.manifest,pharos_superagent.channel,pharos_superagent.subscription_head,pharos_superagent.subscription,pharos_superagent.run,pharos_superagent.inbox,pharos_superagent.message,pharos_superagent.delivery,pharos_superagent.node_effect_intent,pharos_superagent.model_turns,pharos_superagent.model_tools,pharos_superagent.source_consent,pharos_superagent.source_intent,pharos_superagent.run_source,pharos_superagent.run_thread,pharos_superagent.local_message_provenance IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|e|{trace(&format!("lock failed: {e}")); Error::Unavailable})?;
        trace("tables locked");
        let identity = tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i", vec![id.0.clone().into(), id.1.clone().into(), id.3.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { trace("identity mismatch"); return Err(Error::Denied); }
        trace("identity bound");
        let manifest = tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=3 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_superagent.manifest", vec![id.3.clone().into(), id.0.clone().into(), id.1.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { trace("manifest mismatch"); return Err(Error::Denied); }
        trace("manifest v3");
        let tables = tx.query_all_raw(stmt("SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_superagent' AND c.relkind='r' ORDER BY c.relname COLLATE \"C\"", vec![])).await.map_err(|_| Error::Unavailable)?;
        let actual: Vec<String> = tables.iter().map(|r| r.try_get::<String>("", "relname")).collect::<std::result::Result<_, _>>().map_err(|_| Error::Unavailable)?;
        if actual != V3_TABLES { trace(&format!("table set mismatch {actual:?}")); return Err(Error::Denied); }
        trace("table set v3");
        tx.execute_unprepared(include_str!("superagent_v4_delta.sql")).await.map_err(|e|{trace(&format!("delta failed: {e}")); Error::Unavailable})?;
        trace("delta applied");
        tx.execute_unprepared("ALTER TABLE pharos_superagent.source_consent DROP CONSTRAINT source_consent_actions_check; ALTER TABLE pharos_superagent.source_consent DROP CONSTRAINT source_consent_check; ALTER TABLE pharos_superagent.source_consent ADD CONSTRAINT source_consent_actions_check CHECK(actions <@ ARRAY['publish_message','create_task','create_thread','dispatch_task']::text[]); ALTER TABLE pharos_superagent.source_consent ADD CONSTRAINT source_consent_check CHECK(cardinality(actions)<=4 AND cardinality(thread_ids)<=32)").await.map_err(|e|{trace(&format!("v5 constraint change failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_source_kind_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_status_check; ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_source_kind_check CHECK(source_kind IN ('webhook','channel_main','direct','cron')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_status_check CHECK(status IN ('ready','running','modeling','waiting_human','expired','completed','unknown','failed')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_check CHECK ((source_kind='webhook' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='channel_main' AND source_message_id IS NOT NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='direct' AND source_message_id IS NULL AND direct_owner IS NOT NULL AND direct_member IS NOT NULL AND direct_consent IS NOT NULL AND jsonb_typeof(direct_consent)='object') OR (source_kind='cron' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL))").await.map_err(|e|{trace(&format!("v6 constraint change failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_superagent.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_superagent.manifest SET format_version=6; ALTER TABLE pharos_superagent.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=6)").await.map_err(|e|{trace(&format!("version bump failed: {e}")); Error::Unavailable})?;
        trace("version 6");
        let role = super::quoted_role(&id.2)?;
        apply_v7(&tx, &role).await?;
        trace("version 7");
        tx.execute_unprepared(&format!("GRANT SELECT, INSERT ON pharos_superagent.memory, pharos_superagent.run_plan, pharos_superagent.user_setting TO {role}; GRANT UPDATE(value,updated_at,updated_by) ON pharos_superagent.memory TO {role}; GRANT UPDATE(text,state) ON pharos_superagent.run_plan TO {role}; GRANT UPDATE(value,updated_at) ON pharos_superagent.user_setting TO {role}")).await.map_err(|e|{trace(&format!("grants failed: {e}")); Error::Unavailable})?;
        trace("grants");
        crate::business::superagent_catalog::validate(&tx, &id.1, &id.2).await.map_err(|e|{trace(&format!("catalog failed: {e:?}")); e})?;
        trace("catalog");
        crate::business::superagent_catalog::validate_manifest(&tx, &id.1, &id.2, &id.0, &id.3).await.map_err(|e|{trace(&format!("manifest validate failed: {e:?}")); e})?;
        trace("manifest validated");
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(()) => { trace("commit"); tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await.map_err(|_| Error::UnknownCommit)?.map_err(|_| Error::UnknownCommit) }
        Err(e) => {
            trace("rollback");
            tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
            Err(e)
        }
    }
}


/// v4 -> v5: widen direct consent to the four published actions, including
/// `dispatch_task`. Only the two source_consent CHECK constraints and the
/// manifest version change; all table data and grants are preserved.
pub async fn migrate_v4_to_v5(checked: &PgIdentityStore, migration_url: &str) -> Result<()> {
    trace("identity");
    let id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    let migration = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), migration.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    let work: Result<()> = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,8) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'").await.map_err(|_| Error::Unavailable)?;
        tx.execute_unprepared("LOCK TABLE pharos_superagent.manifest,pharos_superagent.source_consent,pharos_superagent.source_intent,pharos_superagent.run,pharos_superagent.run_source IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|e|{trace(&format!("lock failed: {e}")); Error::Unavailable})?;
        let identity = tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i", vec![id.0.clone().into(), id.1.clone().into(), id.3.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let manifest = tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=4 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_superagent.manifest", vec![id.3.clone().into(), id.0.clone().into(), id.1.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let tables = tx.query_all_raw(stmt("SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_superagent' AND c.relkind='r' ORDER BY c.relname COLLATE \"C\"", vec![])).await.map_err(|_| Error::Unavailable)?;
        let actual: Vec<String> = tables.iter().map(|r| r.try_get::<String>("", "relname")).collect::<std::result::Result<_, _>>().map_err(|_| Error::Unavailable)?;
        if actual != V4_TABLES { trace(&format!("table set mismatch {actual:?}")); return Err(Error::Denied); }
        tx.execute_unprepared("ALTER TABLE pharos_superagent.source_consent DROP CONSTRAINT source_consent_actions_check; ALTER TABLE pharos_superagent.source_consent DROP CONSTRAINT source_consent_check; ALTER TABLE pharos_superagent.source_consent ADD CONSTRAINT source_consent_actions_check CHECK(actions <@ ARRAY['publish_message','create_task','create_thread','dispatch_task']::text[]); ALTER TABLE pharos_superagent.source_consent ADD CONSTRAINT source_consent_check CHECK(cardinality(actions)<=4 AND cardinality(thread_ids)<=32)").await.map_err(|e|{trace(&format!("constraint change failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_source_kind_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_status_check; ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_source_kind_check CHECK(source_kind IN ('webhook','channel_main','direct','cron')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_status_check CHECK(status IN ('ready','running','modeling','waiting_human','expired','completed','unknown','failed')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_check CHECK ((source_kind='webhook' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='channel_main' AND source_message_id IS NOT NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='direct' AND source_message_id IS NULL AND direct_owner IS NOT NULL AND direct_member IS NOT NULL AND direct_consent IS NOT NULL AND jsonb_typeof(direct_consent)='object') OR (source_kind='cron' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL))").await.map_err(|e|{trace(&format!("v6 constraint change failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_superagent.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_superagent.manifest SET format_version=6; ALTER TABLE pharos_superagent.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=6)").await.map_err(|e|{trace(&format!("version bump failed: {e}")); Error::Unavailable})?;
        trace("version 6");
        let role = super::quoted_role(&id.2)?;
        apply_v7(&tx, &role).await?;
        trace("version 7");
        crate::business::superagent_catalog::validate(&tx, &id.1, &id.2).await.map_err(|e|{trace(&format!("catalog failed: {e:?}")); e})?;
        crate::business::superagent_catalog::validate_manifest(&tx, &id.1, &id.2, &id.0, &id.3).await.map_err(|e|{trace(&format!("manifest validate failed: {e:?}")); e})?;
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(()) => tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await.map_err(|_| Error::UnknownCommit)?.map_err(|_| Error::UnknownCommit),
        Err(e) => {
            tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
            Err(e)
        }
    }
}


/// v5 -> v6: allow cron-sourced runs and a terminal `failed` status. Only the
/// three run CHECK constraints and the manifest version change; all data and
/// grants are preserved.
pub async fn migrate_v5_to_v6(checked: &PgIdentityStore, migration_url: &str) -> Result<()> {
    trace("identity");
    let id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    let migration = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), migration.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    let work: Result<()> = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,9) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'").await.map_err(|_| Error::Unavailable)?;
        tx.execute_unprepared("LOCK TABLE pharos_superagent.manifest,pharos_superagent.channel,pharos_superagent.run,pharos_superagent.run_source,pharos_superagent.node_effect_intent,pharos_superagent.model_turns,pharos_superagent.model_tools IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|e|{trace(&format!("lock failed: {e}")); Error::Unavailable})?;
        let identity = tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i", vec![id.0.clone().into(), id.1.clone().into(), id.3.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let manifest = tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=5 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_superagent.manifest", vec![id.3.clone().into(), id.0.clone().into(), id.1.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let tables = tx.query_all_raw(stmt("SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_superagent' AND c.relkind='r' ORDER BY c.relname COLLATE \"C\"", vec![])).await.map_err(|_| Error::Unavailable)?;
        let actual: Vec<String> = tables.iter().map(|r| r.try_get::<String>("", "relname")).collect::<std::result::Result<_, _>>().map_err(|_| Error::Unavailable)?;
        if actual != V4_TABLES { trace(&format!("table set mismatch {actual:?}")); return Err(Error::Denied); }
        tx.execute_unprepared("ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_source_kind_check; ALTER TABLE pharos_superagent.run DROP CONSTRAINT run_status_check; ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_source_kind_check CHECK(source_kind IN ('webhook','channel_main','direct','cron')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_status_check CHECK(status IN ('ready','running','modeling','waiting_human','expired','completed','unknown','failed')); ALTER TABLE pharos_superagent.run ADD CONSTRAINT run_check CHECK ((source_kind='webhook' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='channel_main' AND source_message_id IS NOT NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL) OR (source_kind='direct' AND source_message_id IS NULL AND direct_owner IS NOT NULL AND direct_member IS NOT NULL AND direct_consent IS NOT NULL AND jsonb_typeof(direct_consent)='object') OR (source_kind='cron' AND source_message_id IS NULL AND direct_owner IS NULL AND direct_member IS NULL AND direct_consent IS NULL))").await.map_err(|e|{trace(&format!("run constraint change failed: {e}")); Error::Unavailable})?;
        tx.execute_unprepared("ALTER TABLE pharos_superagent.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_superagent.manifest SET format_version=6; ALTER TABLE pharos_superagent.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=6)").await.map_err(|e|{trace(&format!("version bump failed: {e}")); Error::Unavailable})?;
        let role = super::quoted_role(&id.2)?;
        apply_v7(&tx, &role).await?;
        crate::business::superagent_catalog::validate(&tx, &id.1, &id.2).await.map_err(|e|{trace(&format!("catalog failed: {e:?}")); e})?;
        crate::business::superagent_catalog::validate_manifest(&tx, &id.1, &id.2, &id.0, &id.3).await.map_err(|e|{trace(&format!("manifest validate failed: {e:?}")); e})?;
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(()) => tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await.map_err(|_| Error::UnknownCommit)?.map_err(|_| Error::UnknownCommit),
        Err(e) => {
            tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
            Err(e)
        }
    }
}


/// v6 -> v7: client-origin side tables (run_origins, message_origins).
pub async fn migrate_v6_to_v7(checked: &PgIdentityStore, migration_url: &str) -> Result<()> {
    trace("identity");
    let id = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
    let migration = crate::identity::control_connect(migration_url, false).await.map_err(|_| Error::Unavailable)?;
    let tx = tokio::time::timeout(std::time::Duration::from_secs(10), migration.begin()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
    let work: Result<()> = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let locked = tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,10) AS ok", vec![])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Unavailable); }
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'").await.map_err(|_| Error::Unavailable)?;
        tx.execute_unprepared("LOCK TABLE pharos_superagent.manifest,pharos_superagent.run IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|e|{trace(&format!("lock failed: {e}")); Error::Unavailable})?;
        let identity = tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i", vec![id.0.clone().into(), id.1.clone().into(), id.3.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let manifest = tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=6 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_superagent.manifest", vec![id.3.clone().into(), id.0.clone().into(), id.1.clone().into(), id.2.clone().into()])).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("", "ok").map_err(|_| Error::Unavailable)? { return Err(Error::Denied); }
        let role = super::quoted_role(&id.2)?;
        apply_v7(&tx, &role).await?;
        crate::business::superagent_catalog::validate(&tx, &id.1, &id.2).await.map_err(|e|{trace(&format!("catalog failed: {e:?}")); e})?;
        crate::business::superagent_catalog::validate_manifest(&tx, &id.1, &id.2, &id.0, &id.3).await.map_err(|e|{trace(&format!("manifest validate failed: {e:?}")); e})?;
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(()) => tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await.map_err(|_| Error::UnknownCommit)?.map_err(|_| Error::UnknownCommit),
        Err(e) => {
            tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback()).await.map_err(|_| Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
            Err(e)
        }
    }
}
