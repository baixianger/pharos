//! Private schema initialization. Only sealed components may be selected.
use super::{ControlError as E, catalog, schema};
use crate::identity::{PgIdentityError, PgIdentityStore, control_connect, control_validate_app};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use std::io::Read;
type Result<T> = std::result::Result<T, E>;
macro_rules! mark_phase {
    ($value:literal) => {
        #[cfg(test)]
        {
            super::postgres::phase($value);
            set_init_phase($value);
        }
    };
}
#[cfg(test)]
static LAST_INIT_PHASE: std::sync::Mutex<&'static str> = std::sync::Mutex::new("none");
fn set_init_phase(value: &'static str) {
    #[cfg(test)]
    if let Ok(mut g) = LAST_INIT_PHASE.lock() {
        *g = value;
    }
    #[cfg(not(test))]
    let _ = value;
}
#[cfg(test)]
pub(crate) fn last_init_phase() -> &'static str {
    LAST_INIT_PHASE.lock().map(|g| *g).unwrap_or("unknown")
}
fn identity_error(e: PgIdentityError) -> E {
    match e {
        PgIdentityError::UnsupportedSchema => E::UnsupportedSchema,
        _ => E::Unavailable,
    }
}
async fn bounded<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(30), future)
        .await
        .map_err(|_| E::Unavailable)?
}
async fn rollback(tx: DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
async fn commit(tx: DatabaseTransaction) -> Result<()> {
    // Timeout or transport error means the commit outcome is unknown.
    tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
fn stmt(sql: &str, args: Vec<better_auth::seaorm::sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, args)
}
async fn exec<C: ConnectionTrait>(c: &C, sql: &str) -> Result<()> {
    c.execute_unprepared(sql)
        .await
        .map(|_| ())
        .map_err(|_| E::Unavailable)
}
async fn identity<C: ConnectionTrait>(c: &C) -> Result<(String, String, String, String)> {
    let rows = c.query_all_raw(stmt("SELECT format_version, current_database()::text AS db, current_user::text AS role, owner_role, app_role, instance_nonce FROM pharos_identity.pharos_identity_manifest", vec![])).await.map_err(|_| E::Unavailable)?;
    if rows.len() != 1 {
        return Err(E::UnsupportedSchema);
    }
    let row = &rows[0];
    if row
        .try_get::<i32>("", "format_version")
        .map_err(|_| E::UnsupportedSchema)?
        != 2
    {
        return Err(E::UnsupportedSchema);
    }
    let db: String = row.try_get("", "db").map_err(|_| E::UnsupportedSchema)?;
    let role: String = row.try_get("", "role").map_err(|_| E::UnsupportedSchema)?;
    let owner: String = row
        .try_get("", "owner_role")
        .map_err(|_| E::UnsupportedSchema)?;
    let app: String = row
        .try_get("", "app_role")
        .map_err(|_| E::UnsupportedSchema)?;
    let nonce: String = row
        .try_get("", "instance_nonce")
        .map_err(|_| E::UnsupportedSchema)?;
    if owner == app || uuid::Uuid::parse_str(&nonce).is_err() || (role != owner && role != app) {
        return Err(E::UnsupportedSchema);
    }
    Ok((db, owner, app, nonce))
}
async fn lock<C: ConnectionTrait>(c: &C, key: i64) -> Result<bool> {
    let row = c
        .query_one_raw(stmt(
            "SELECT pg_catalog.pg_try_advisory_xact_lock($1::bigint) AS value",
            vec![key.into()],
        ))
        .await
        .map_err(|_| E::Unavailable)?
        .ok_or(E::Unavailable)?;
    row.try_get("", "value").map_err(|_| E::Unavailable)
}
fn random_key() -> Result<i64> {
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| E::Unavailable)?;
    Ok(i64::from_ne_bytes(bytes))
}
async fn current_role<C: ConnectionTrait>(c: &C) -> Result<String> {
    c.query_one_raw(stmt("SELECT current_user::text AS role", vec![]))
        .await
        .map_err(|_| E::Unavailable)?
        .ok_or(E::Unavailable)?
        .try_get("", "role")
        .map_err(|_| E::Unavailable)
}
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Revalidates a checked pool; returns only non-secret identity metadata.
pub(crate) async fn checked_identity(
    checked: &PgIdentityStore,
) -> Result<(String, String, String, String)> {
    bounded(async {
        let db = checked.database();
        let nonce = control_validate_app(&db).await.map_err(identity_error)?;
        let id = identity(&db).await?;
        if nonce != id.3 || current_role(&db).await? != id.2 {
            return Err(E::UnsupportedSchema);
        }
        Ok(id)
    })
    .await
}

/// Sealed dispatch: no caller-controlled DDL, namespace, callbacks or SQL.
#[derive(Clone, Copy)]
pub(crate) enum ComponentKind {
    Control,
    Invitation,
    Node,
    Business,
    Agents,
    SuperAgent,
    Human,
    GenericHuman,
    GenericAgentRegistry,
    Projects,
    Directory,
    ModelKeys,
    Connections,
    Webhooks,
}
/// Borrowed only while the explicit initialization future is active.
pub(crate) struct MigrationCredential<'a>(pub(crate) &'a str);
pub(crate) async fn initialize(
    component: ComponentKind,
    checked: &PgIdentityStore,
    credential: MigrationCredential<'_>,
) -> Result<()> {
    initialize_component(component, credential.0, checked, false).await
}
/// A non-cloneable, unit-test-only lease over the already verified target and
/// the exact checked identity pool. It cannot be constructed by production.
#[cfg(test)]
pub(crate) struct GenericAgentFixturePermit {
    target: std::sync::Arc<crate::business::receipt_target_guard::Target>,
    checked: PgIdentityStore,
}
#[cfg(test)]
impl GenericAgentFixturePermit {
    pub(crate) async fn acquire(target:std::sync::Arc<crate::business::receipt_target_guard::Target>,app:&str)->Result<Self> {
        target.check().map_err(|_|E::Unavailable)?;
        if !target.matches_app(app){return Err(E::Unavailable)}
        let checked=PgIdentityStore::open(app).await.map_err(identity_error)?;
        let identity=checked_identity(&checked).await?;
        if identity.3!=target.nonce(){return Err(E::Unavailable)}
        target.check().map_err(|_|E::Unavailable)?;
        Ok(Self{target,checked})
    }
    pub(crate) fn checked(&self)->&PgIdentityStore {&self.checked}
    pub(crate) async fn check(&self,checked:&PgIdentityStore)->Result<()> {
        self.target.check().map_err(|_|E::Unavailable)?;
        if !std::sync::Arc::ptr_eq(&self.checked.identity_binding(),&checked.identity_binding()) {return Err(E::Unavailable)}
        if checked_identity(checked).await?.3!=self.target.nonce(){return Err(E::Unavailable)}
        Ok(())
    }
}
/// Test-only: provision the registry exactly as the fixture path does so its
/// physical catalog can be measured on a disposable store.
#[cfg(test)]
pub(crate) async fn initialize_generic_agent_for_measurement(
    checked: &PgIdentityStore,
    credential: MigrationCredential<'_>,
) -> Result<()> {
    initialize_component(ComponentKind::GenericAgentRegistry, credential.0, checked, true).await
}
#[cfg(test)]
pub(crate) async fn initialize_generic_agent_fixture(permit:&GenericAgentFixturePermit,checked:&PgIdentityStore,credential:MigrationCredential<'_>)->Result<()> {
    permit.check(checked).await?;
    if !permit.target.matches_migration(credential.0){return Err(E::Unavailable)}
    let result=initialize_component(ComponentKind::GenericAgentRegistry,credential.0,checked,true).await;
    permit.check(checked).await.map_err(|_|{eprintln!("GENERIC_AGENT_FIXTURE_OUTCOME_UNKNOWN");E::Unavailable})?;
    result
}
async fn initialize_component(
    component: ComponentKind,
    migration_url: &str,
    checked: &PgIdentityStore,
    fixture_component: bool,
) -> Result<()> {
    let (app_db, app_id, migration) = bounded(async {
        let app_db = checked.database();
        mark_phase!("preflight_validate_app");
        let nonce = control_validate_app(&app_db)
            .await
            .map_err(identity_error)?;
        mark_phase!("identity_app");
        let app_id = identity(&app_db).await?;
        if nonce != app_id.3 || current_role(&app_db).await? != app_id.2 {
            return Err(E::UnsupportedSchema);
        }
        mark_phase!("connect_migration");
        let migration = control_connect(migration_url, false)
            .await
            .map_err(|_| E::Unavailable)?;
        mark_phase!("identity_migration");
        let migrator_id = identity(&migration).await?;
        if app_id != migrator_id || current_role(&migration).await? != app_id.1 {
            return Err(E::UnsupportedSchema);
        }
        mark_phase!("role");
        // The current database owner is an implicit member of this built-in role.
        // https://www.postgresql.org/docs/18/predefined-roles.html
        let unsafe_role = migration.query_one_raw(stmt("SELECT (current_user <> session_user OR r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles x WHERE x.rolname <> current_user AND x.rolname <> 'pg_database_owner' AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER'))) AS value FROM pg_catalog.pg_roles r WHERE r.rolname=current_user",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if unsafe_role {
            return Err(E::Unavailable);
        }
            Ok((app_db, app_id, migration))
        }).await?;
    mark_phase!("begin_app");
    let app = bounded(async { app_db.begin().await.map_err(|_| E::Unavailable) }).await?;
    if let Err(error) = bounded(exec(
        &app,
        "SET LOCAL idle_in_transaction_session_timeout = '15s'",
    ))
    .await
    {
        let _ = rollback(app).await;
        return Err(error);
    }
    mark_phase!("begin_migration");
    let tx = match bounded(async { migration.begin().await.map_err(|_| E::Unavailable) }).await {
        Ok(tx) => tx,
        Err(_) => {
            let _ = rollback(app).await;
            return Err(E::Unavailable);
        }
    };
    mark_phase!("rendezvous_locks");
    let rendezvous: Result<()> = bounded(async {
        exec(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
        let a = random_key()?;
        let b = random_key()?;
        if a == b
            || !lock(&app, a).await?
            || !lock(&tx, b).await?
            || lock(&tx, a).await?
            || lock(&app, b).await?
        {
            return Err(E::Unavailable);
        }
        Ok(())
    })
    .await;
    if let Err(error) = rendezvous {
        let _ = rollback(app).await;
        if rollback(tx).await.is_err() {
            return Err(E::Unavailable);
        }
        return Err(error);
    }
    mark_phase!("rollback_app");
    if rollback(app).await.is_err() {
        let _ = rollback(tx).await;
        return Err(E::Unavailable);
    }
    let outcome: Result<()> = bounded(async {
        mark_phase!("ddl_guard");
        let lock_sql = match component {
            ComponentKind::Control => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 2) AS value",
            ComponentKind::Invitation => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 3) AS value",
            ComponentKind::Node => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 4) AS value",
            ComponentKind::Business => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 5) AS value",
            ComponentKind::Agents => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 6) AS value",
            ComponentKind::SuperAgent => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 7) AS value",
            ComponentKind::Human => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 8) AS value",
            ComponentKind::GenericHuman => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 9) AS value",
            ComponentKind::GenericAgentRegistry => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 10) AS value",
            ComponentKind::Projects => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 11) AS value",
            ComponentKind::Directory => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 12) AS value",
            ComponentKind::ModelKeys => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 13) AS value",
            ComponentKind::Connections => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 14) AS value",
            ComponentKind::Webhooks => "SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633, 15) AS value",
        };
        if !tx.query_one_raw(stmt(lock_sql,vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)? { return Err(E::Unavailable); }
        if identity(&tx).await? != app_id || current_role(&tx).await? != app_id.1 { return Err(E::UnsupportedSchema); }
        let unsafe_role = tx.query_one_raw(stmt("SELECT (current_user <> session_user OR r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles x WHERE x.rolname <> current_user AND x.rolname <> 'pg_database_owner' AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER'))) AS value FROM pg_catalog.pg_roles r WHERE r.rolname=current_user",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if unsafe_role { return Err(E::Unavailable); }
        match component {
          ComponentKind::Control => {
        let exists = tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_control') AS value",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if exists { return Err(E::AlreadyInitialized); }
        mark_phase!("ddl");
        exec(&tx,schema::DDL).await?;
        mark_phase!("manifest");
        tx.execute_raw(stmt("INSERT INTO pharos_control.control_manifest (format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (1,$1::text::uuid,$2,$3,$4)", vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_| E::Unavailable)?;
        mark_phase!("grants");
        let role = quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_control TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_control.control_manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_control.tenant_mappings, pharos_control.mapping_receipts TO {role}")).await?;
        mark_phase!("catalog");
        catalog::validate(&tx,&app_id.1,&app_id.2).await?;
          }
          ComponentKind::Invitation => {
        let exists = tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_invitations') AS value",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if exists { return Err(E::AlreadyInitialized); }
        mark_phase!("ddl");
        exec(&tx,crate::pg_invitation::schema::DDL).await?;
        mark_phase!("manifest");
        tx.execute_raw(stmt("INSERT INTO pharos_invitations.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_| E::Unavailable)?;
        mark_phase!("grants");
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_invitations TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_invitations.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_invitations.invitations TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (status) ON pharos_invitations.invitations TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_invitations.tenant_quota_guard TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_invitations.tenant_quota_guard TO {role}")).await?;
        mark_phase!("catalog");
        exec(&tx,&format!("GRANT SELECT,INSERT ON pharos_invitations.create_intents TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (state,invitation_id) ON pharos_invitations.create_intents TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT,INSERT,DELETE ON pharos_invitations.token_deliveries TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_invitations.token_deliveries TO {role}")).await?;
        crate::pg_invitation::journal_catalog::validate_catalog(&tx,&app_id.1,&app_id.2).await?;
          }
          ComponentKind::Business => {
        // v8 catalog and ACL are unmeasured: keep production initialization closed.
        if !business_v8_measured() { return Err(E::UnsupportedSchema); }
        let v2=tx.query_one_raw(stmt("SELECT format_version=2 AS value FROM pharos_identity.pharos_identity_manifest",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::UnsupportedSchema)?.try_get::<bool>("","value").map_err(|_|E::UnsupportedSchema)?;
        if !v2 { return Err(E::UnsupportedSchema); }
        let exists = tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_business') AS value",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if exists { return Err(E::AlreadyInitialized); }
        exec(&tx,crate::business::schema::DDL).await?;
        // Fixture-only stop occurs in this actual transaction, after DDL.
        #[cfg(feature = "measured-init-fixture")]
        if std::env::var_os("PHAROS_TEST_MEASURED_INIT_BARRIER").as_deref() == Some(std::ffi::OsStr::new("1")) {
            let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regnamespace('pharos_business') IS NOT NULL AS value", vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?;
            if !row.try_get::<bool>("", "value").map_err(|_| E::Unavailable)? { return Err(E::Unavailable); }
            use std::io::Write;
            println!("MEASURED_INIT_TRANSACTION_READY");
            std::io::stdout().flush().map_err(|_| E::Unavailable)?;
            if unsafe { libc::raise(libc::SIGSTOP) } != 0 { return Err(E::Unavailable); }
        }
        tx.execute_raw(stmt("INSERT INTO pharos_business.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (9,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_| E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_business TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_business.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_business.tenant_lifecycle TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_business.tenant_lifecycle TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_business.channels, pharos_business.channel_members, pharos_business.threads, pharos_business.tasks, pharos_business.messages, pharos_business.receipts, pharos_business.outbox TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (next_event) ON pharos_business.channels TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker,active,role) ON pharos_business.channel_members TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_business.threads TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_business.messages TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_business.worker_grants, pharos_business.worker_attempts, pharos_business.worker_reviews TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker,session_ref,project_ref,expires_at,revision,enabled) ON pharos_business.worker_grants TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (state,lease_epoch,lease_expires,result) ON pharos_business.worker_attempts TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (state,revision,result) ON pharos_business.tasks TO {role}")).await?;
        // Validate the exact measured v7 catalog within the same transaction.
        crate::business::catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::GenericAgentRegistry => {
        // Physical v1 catalog is independently specified but has not been measured.
        if !fixture_component && !crate::business::generic_agent_catalog::measured() { return Err(E::Unavailable) }
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_agent_registry') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists {return Err(E::AlreadyInitialized)}
        mark_phase!("ddl");
        exec(&tx,include_str!("../business/generic_agent_schema.sql")).await?;
        mark_phase!("manifest");
        tx.execute_raw(stmt("INSERT INTO pharos_agent_registry.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (1,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        mark_phase!("grants");
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_agent_registry TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_agent_registry.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_agent_registry.agents, pharos_agent_registry.capabilities, pharos_agent_registry.channel_memberships TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (revoked) ON pharos_agent_registry.agents TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (role,active) ON pharos_agent_registry.channel_memberships TO {role}")).await?;
        mark_phase!("catalog");
        crate::business::generic_agent_catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::Agents => {
        // Independent exact namespace; never adopt an existing schema.
        if !agent_component_measured() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_agents') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/agent_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_agents.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_agents TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_agents.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_agents.credentials, pharos_agents.bindings TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (revoked,lock_marker) ON pharos_agents.credentials TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (active,lock_marker,channel_post) ON pharos_agents.bindings TO {role}")).await?;
        crate::business::agent_catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::SuperAgent => {
        // Exact measured source remains subject to live PG18 catalog validation.
        if !superagent_component_measured() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_superagent') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/superagent_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_superagent.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(7,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_superagent TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_superagent.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_superagent.channel, pharos_superagent.subscription_head, pharos_superagent.subscription, pharos_superagent.run, pharos_superagent.inbox, pharos_superagent.message, pharos_superagent.delivery TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(epoch,active_run) ON pharos_superagent.channel TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state) ON pharos_superagent.subscription TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker) ON pharos_superagent.subscription_head TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_superagent.node_effect_intent TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state,worker_epoch,result_digest,review_required) ON pharos_superagent.node_effect_intent TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_superagent.model_turns, pharos_superagent.model_tools TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state,assistant) ON pharos_superagent.model_turns TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state,result_message) ON pharos_superagent.model_tools TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(status,steps,tools) ON pharos_superagent.run TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_superagent.source_consent, pharos_superagent.source_intent, pharos_superagent.run_source, pharos_superagent.run_thread, pharos_superagent.local_message_provenance TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(revoked) ON pharos_superagent.source_consent TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker) ON pharos_superagent.source_intent, pharos_superagent.run_source, pharos_superagent.local_message_provenance TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_superagent.memory, pharos_superagent.run_plan, pharos_superagent.user_setting TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(value,updated_at,updated_by) ON pharos_superagent.memory TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(text,state) ON pharos_superagent.run_plan TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(value,updated_at) ON pharos_superagent.user_setting TO {role}")).await?;
        crate::business::superagent_catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
        crate::business::superagent_catalog::validate_manifest(&tx,&app_id.1,&app_id.2,&app_id.0,&app_id.3).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::Human => {
        if !human_component_measured() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_human') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/human_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_human.manifest(format_version,identity_nonce,identity_database,app_role) VALUES(1,$1::text::uuid,$2,$3)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_human TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_human.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_human.requests, pharos_human.views, pharos_human.decisions, pharos_human.outbox TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(revision,state) ON pharos_human.requests TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker) ON pharos_human.views, pharos_human.decisions TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(delivery) ON pharos_human.outbox TO {role}")).await?;
        exec(&tx,&format!("GRANT USAGE ON SEQUENCE pharos_human.outbox_seq_seq TO {role}")).await?;
        crate::business::human_catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
        crate::business::human_catalog::validate_manifest(&tx,&app_id.1,&app_id.2,&app_id.0,&app_id.3).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::GenericHuman => {
        // This is a release fence until independent PG18 catalog measurement.
        if !generic_human_component_measured() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_human_thread') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/generic_human_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_human_thread.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(1,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_human_thread TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_human_thread.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_human_thread.requests, pharos_human_thread.decisions TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state,revision) ON pharos_human_thread.requests TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(delivery) ON pharos_human_thread.decisions TO {role}")).await?;
        crate::business::generic_human_catalog::validate(&tx,&app_id.1,&app_id.2).await.map_err(|_|E::UnsupportedSchema)?;
        crate::business::generic_human_catalog::validate_manifest(&tx,&app_id.1,&app_id.2,&app_id.0,&app_id.3).await.map_err(|_|E::UnsupportedSchema)?;
          }
          ComponentKind::Node => {
        if !node_v2_component_measured(){return Err(E::Unavailable)}
        let exists = tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_nodes') AS value",vec![])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("", "value").map_err(|_| E::Unavailable)?;
        if exists { return Err(E::AlreadyInitialized); }
        mark_phase!("ddl");
        exec(&tx,crate::nodes::pg_node::schema::DDL).await?;
        mark_phase!("manifest");
        tx.execute_raw(stmt("INSERT INTO pharos_nodes.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES (2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_| E::Unavailable)?;
        mark_phase!("grants");
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_nodes TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_nodes.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_nodes.guards TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (lock_marker) ON pharos_nodes.guards TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT, DELETE ON pharos_nodes.challenges, pharos_nodes.credentials TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (consumed) ON pharos_nodes.challenges TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE (revoked) ON pharos_nodes.credentials TO {role}")).await?;
        mark_phase!("catalog");
        crate::nodes::pg_node::catalog::validate(&tx,&app_id.1,&app_id.2,&app_id.0,&app_id.3).await.map_err(|_| E::UnsupportedSchema)?;
          }
          ComponentKind::ModelKeys => {
        if !model_keys_component_measured() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_model_keys') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/model_keys_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_model_keys.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_model_keys TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_model_keys.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_model_keys.keys, pharos_model_keys.usage, pharos_model_keys.plans, pharos_model_keys.usage_events TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(revoked_at,ciphertext) ON pharos_model_keys.keys TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(runs,turns,input_tokens,output_tokens) ON pharos_model_keys.usage TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(plan,updated_at) ON pharos_model_keys.plans TO {role}")).await?;
          }
          ComponentKind::Connections => {
        if !crate::business::measured_pg::connections() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_connections') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/connections_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_connections.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(1,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_connections TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_connections.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_connections.connections TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(revoked_at,nonce,ciphertext) ON pharos_connections.connections TO {role}")).await?;
          }
          ComponentKind::Webhooks => {
        if !crate::business::measured_pg::webhooks() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_webhooks') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/webhooks_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_webhooks.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_webhooks TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_webhooks.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_webhooks.channel_webhooks, pharos_webhooks.webhook_usage_windows, pharos_webhooks.webhook_audit, pharos_webhooks.webhook_events, pharos_webhooks.channel_routines, pharos_webhooks.routine_claims TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(secret_nonce,secret_ciphertext,enabled,revoked_at) ON pharos_webhooks.channel_webhooks TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(window_minute,minute_count,day_utc,day_count) ON pharos_webhooks.webhook_usage_windows TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(status) ON pharos_webhooks.webhook_events TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(name,trigger_kind,trigger_ref,cron_expr,timezone,instruction,enabled,next_run_at_ms,last_run_at_ms) ON pharos_webhooks.channel_routines TO {role}")).await?;
        exec(&tx,&format!("GRANT DELETE ON pharos_webhooks.channel_routines TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(state,admitted_at) ON pharos_webhooks.routine_claims TO {role}")).await?;
        exec(&tx,&format!("GRANT USAGE, SELECT ON SEQUENCE pharos_webhooks.webhook_audit_seq_seq TO {role}")).await?;
          }
          ComponentKind::Projects => {
        if !crate::business::measured_pg::projects() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_projects') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/projects_schema.sql")).await?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_projects TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_projects.projects, pharos_projects.checkouts, pharos_projects.create_receipts TO {role}")).await?;
          }
          ComponentKind::Directory => {
        if !crate::business::measured_pg::directory() {return Err(E::Unavailable)}
        let exists=tx.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_directory') AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get::<bool>("","value").map_err(|_|E::Unavailable)?;
        if exists{return Err(E::AlreadyInitialized)}
        exec(&tx,include_str!("../business/directory_schema.sql")).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_directory.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(2,$1::text::uuid,$2,$3,$4)",vec![app_id.3.clone().into(),app_id.0.clone().into(),app_id.1.clone().into(),app_id.2.clone().into()])).await.map_err(|_|E::Unavailable)?;
        let role=quoted(&app_id.2);
        exec(&tx,&format!("GRANT USAGE ON SCHEMA pharos_directory TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT ON pharos_directory.manifest TO {role}")).await?;
        exec(&tx,&format!("GRANT SELECT, INSERT ON pharos_directory.presence, pharos_directory.sessions, pharos_directory.session_channels TO {role}")).await?;
        exec(&tx,&format!("GRANT DELETE ON pharos_directory.sessions, pharos_directory.session_channels TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker,owner_principal,owner_member,display_name,last_seen) ON pharos_directory.presence TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker,owner_principal,owner_member,name,provider,project_ref) ON pharos_directory.sessions TO {role}")).await?;
        exec(&tx,&format!("GRANT UPDATE(lock_marker) ON pharos_directory.session_channels TO {role}")).await?;
          }
        }
            Ok(())
        }).await;
    // Both sessions stay alive until the attempt concludes. A normal error
    // explicitly awaits rollback; cancellation uses backend idle timeout as
    // a backstop and does not prove immediate lock release.
    if let Err(error) = outcome {
        if rollback(tx).await.is_err() {
            return Err(E::Unavailable);
        }
        return Err(error);
    }
    // A commit error is an unknown outcome; never claim rollback undid it.
    mark_phase!("commit");
    commit(tx).await?;
    Ok(())
}

fn agent_component_measured()->bool { crate::business::measured_pg::agent() }

fn superagent_component_measured()->bool { crate::business::measured_pg::superagent() }

fn human_component_measured()->bool { crate::business::measured_pg::human() }

fn node_v2_component_measured()->bool { crate::business::measured_pg::node() }

fn generic_human_component_measured()->bool { crate::business::measured_pg::generic_human() }

fn model_keys_component_measured()->bool { crate::business::measured_pg::model_keys() }

fn business_v8_measured()->bool { crate::business::measured_pg::business() }


#[cfg(test)]
#[test]
fn generic_agent_initializer_remains_closed_before_measurement() {
    assert!(!crate::business::generic_agent_catalog::measured());
}
