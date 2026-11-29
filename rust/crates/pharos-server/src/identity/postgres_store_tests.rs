//! Explicitly authorized disposable PostgreSQL fixture only.
//! Framework endpoint calls use the real auth implementation and database;
//! they do not exercise a mounted HTTP listener or TLS.
//! A passing baseline exercises index-state queries but does not prove rejection
//! of an invalid index; a safe negative fixture remains to be run separately.
use super::{
    CheckedIdentity, IdentityMembership, PgIdentityError, PgIdentityStore, SignupPolicy,
    build_auth_with_policy,
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, RuntimeErr, Statement, TransactionTrait,
};
use better_auth::{AuthConfig, prelude::HttpMethod, server_api::EndpointInput};
use std::{cell::Cell, collections::HashMap, os::unix::fs::PermissionsExt, path::PathBuf};
use tracing::instrument::WithSubscriber;

#[tokio::test]
#[ignore = "requires explicitly authorized fresh disposable PG 18.7 with two separated roles"]
async fn pg_identity_real_fixture() {
    let stage = Cell::new("config");
    let config = match read_config() {
        Ok(config) => config,
        Err(()) => panic!("PostgreSQL identity fixture failed at config; details suppressed"),
    };
    let mut needles = Vec::new();
    for raw in [&config.migration_url, &config.app_url] {
        needles.push(raw.clone());
        let parsed = url::Url::parse(raw).unwrap_or_else(|_| panic!("invalid fixture config"));
        let encoded = parsed
            .password()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| panic!("invalid fixture config"));
        needles.push(encoded.to_owned());
        // Form decoding treats + as space; encode literal + first so percent
        // decoding matches URL userinfo semantics without extra dependencies.
        let query = format!("p={}", encoded.replace('+', "%2B"));
        let decoded = url::form_urlencoded::parse(query.as_bytes())
            .next()
            .map(|(_, value)| value.into_owned())
            .unwrap_or_else(|| panic!("invalid fixture config"));
        needles.push(decoded);
    }
    let guard = super::postgres_trace_tests::SecretGuard::new(needles);
    let outcome = run(&stage, &config)
        .with_subscriber(guard.subscriber())
        .await;
    assert!(
        guard.safe_and_observed(),
        "fixture TRACE guard failed or observed a secret"
    );
    if outcome.is_err() {
        panic!(
            "PostgreSQL identity fixture failed at {}; details suppressed",
            stage.get()
        );
    }
}

struct FixtureConfig {
    migration_url: String,
    app_url: String,
}
fn read_config() -> Result<FixtureConfig, ()> {
    let path = PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| ())?;
    if !meta.file_type().is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(());
    }
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
    if config.as_object().ok_or(())?.len() != 2 {
        return Err(());
    }
    Ok(FixtureConfig {
        migration_url: config
            .get("migration_url")
            .and_then(|v| v.as_str())
            .ok_or(())?
            .to_owned(),
        app_url: config
            .get("app_url")
            .and_then(|v| v.as_str())
            .ok_or(())?
            .to_owned(),
    })
}

// The error enum has fixed variants only; never print driver errors or values.
fn checked<T>(result: Result<T, PgIdentityError>) -> Result<T, ()> {
    result.map_err(|error| {
        eprintln!("pg_identity_store_error={error:?}");
    })
}
async fn run(stage: &Cell<&'static str>, config: &FixtureConfig) -> Result<(), ()> {
    let migration_url = config.migration_url.as_str();
    let app_url = config.app_url.as_str();
    stage.set("same_role_rejection");
    match PgIdentityStore::initialize(app_url, app_url).await {
        Err(PgIdentityError::InvalidRole) => {}
        Err(error) => {
            eprintln!("pg_identity_store_error={error:?}");
            return Err(());
        }
        Ok(_) => return Err(()),
    }
    stage.set("initialize");
    let _store = checked(PgIdentityStore::initialize(migration_url, app_url).await)?;
    stage.set("existing_schema_rejection");
    match PgIdentityStore::initialize(migration_url, app_url).await {
        Err(PgIdentityError::AlreadyInitialized) => {}
        Err(error) => {
            eprintln!("pg_identity_store_error={error:?}");
            return Err(());
        }
        Ok(_) => return Err(()),
    }
    stage.set("migration_role_rejection");
    if PgIdentityStore::open(migration_url).await.is_ok() {
        return Err(());
    }
    stage.set("open_application_role");
    let store = checked(PgIdentityStore::open(app_url).await)?;
    let db = store.database();
    let identity = CheckedIdentity::from(store.clone());
    stage.set("search_path");
    let path = db
        .query_one_raw(better_auth::seaorm::sea_orm::Statement::from_string(
            better_auth::seaorm::sea_orm::DbBackend::Postgres,
            "SELECT current_setting('search_path') AS path".to_owned(),
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let path: String = path.try_get("", "path").map_err(|_| ())?;
    if path.replace(' ', "").replace('"', "") != "pg_catalog,pharos_identity,pg_temp" {
        return Err(());
    }
    stage.set("application_create_denied");
    if db
        .execute_unprepared("CREATE TABLE pharos_identity.must_be_denied(id integer)")
        .await
        .is_ok()
    {
        return Err(());
    }
    stage.set("build_auth");
    let auth = build_auth_with_policy(
        AuthConfig::new("0123456789abcdef0123456789abcdef")
            .base_url("http://localhost:12345".to_owned())
            .base_path("/auth"),
        &identity,
        SignupPolicy::BootstrapOnly,
    )
    .await;
    let auth = auth.map_err(|_| ())?;
    stage.set("signup");
    let signup = auth.call_endpoint(HttpMethod::Post, "/sign-up/email", EndpointInput {
        body: Some(serde_json::json!({"email":"pg-fixture@example.invalid","name":"PG Fixture","password":"fixture-only-password-123"})), ..Default::default()
    }).await.map_err(|_| ())?;
    stage.set("signup_response");
    let body = signup.body.json().map_err(|_| ())?.ok_or(())?;
    let user = body
        .get("user")
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .ok_or(())?
        .to_owned();
    let cookie = signup
        .headers
        .get_all("set-cookie")
        .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
        .ok_or(())?
        .to_owned();
    stage.set("organization_create");
    let org = auth
        .call_endpoint(
            HttpMethod::Post,
            "/organization/create",
            EndpointInput {
                headers: Some(HashMap::from([("cookie".into(), cookie.clone())])),
                body: Some(serde_json::json!({"name":"PG Fixture","slug":"pg-fixture"})),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    stage.set("organization_response");
    let body = org.body.json().map_err(|_| ())?.ok_or(())?;
    let org = body.get("id").and_then(|v| v.as_str()).ok_or(())?;
    stage.set("invitation_create");
    let invitation = auth.call_endpoint(HttpMethod::Post, "/organization/invite-member", EndpointInput {
        headers: Some(HashMap::from([("cookie".into(), cookie)])),
        body: Some(serde_json::json!({"email":"invitee@example.invalid","role":"member","organizationId":org})),
        ..Default::default()
    }).await.map_err(|_| ())?;
    let invitation_body = invitation.body.json().map_err(|_| ())?.ok_or(())?;
    let invitation_id = invitation_body
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or(())?;
    if identity
        .invitation_status(invitation_id)
        .await
        .map_err(|_| ())?
        .as_deref()
        != Some("pending")
    {
        return Err(());
    }
    stage.set("checked_identity_lookups");
    if !identity.organization_exists(org).await.map_err(|_| ())?
        || identity
            .organization_exists("missing-org")
            .await
            .map_err(|_| ())?
        || identity.user_email(&user).await.map_err(|_| ())?.as_deref()
            != Some("pg-fixture@example.invalid")
        || identity
            .user_email("missing-user")
            .await
            .map_err(|_| ())?
            .is_some()
        || identity
            .user_id_for_email("pg-fixture@example.invalid")
            .await
            .map_err(|_| ())?
            .as_deref()
            != Some(user.as_str())
        || identity
            .user_id_for_email("missing@example.invalid")
            .await
            .map_err(|_| ())?
            .is_some()
        || identity
            .invitation_status("missing-invitation")
            .await
            .map_err(|_| ())?
            .is_some()
    {
        return Err(());
    }
    stage.set("membership_lookup");
    if IdentityMembership::new(&identity)
        .role(&user, org)
        .await
        .map_err(|_| ())?
        .is_none()
    {
        return Err(());
    }
    // Drift is introduced and removed only in the owned disposable database.
    stage.set("migration_connection");
    let migration = checked(super::postgres_store::connect_for_test(migration_url).await)?;
    stage.set("create_view_drift");
    migration
        .execute_unprepared("CREATE VIEW pharos_identity.unexpected_view AS SELECT 1")
        .await
        .map_err(|_| ())?;
    stage.set("reject_view_drift");
    let rejected = matches!(
        PgIdentityStore::open(app_url).await,
        Err(PgIdentityError::UnsupportedSchema)
    );
    stage.set("remove_view_drift");
    migration
        .execute_unprepared("DROP VIEW pharos_identity.unexpected_view")
        .await
        .map_err(|_| ())?;
    stage.set("verify_drift_rejection");
    if !rejected {
        return Err(());
    }
    stage.set("reopen_after_drift");
    checked(PgIdentityStore::open(app_url).await)?;
    stage.set("create_check_drift");
    migration
        .execute_unprepared("ALTER TABLE pharos_identity.\"user\" ADD CONSTRAINT fixture_unexpected_check CHECK (id <> '')")
        .await
        .map_err(|_| ())?;
    stage.set("reject_check_drift");
    let rejected = matches!(
        PgIdentityStore::open(app_url).await,
        Err(PgIdentityError::UnsupportedSchema)
    );
    stage.set("remove_check_drift");
    migration
        .execute_unprepared(
            "ALTER TABLE pharos_identity.\"user\" DROP CONSTRAINT fixture_unexpected_check",
        )
        .await
        .map_err(|_| ())?;
    stage.set("verify_check_drift_rejection");
    if !rejected {
        return Err(());
    }
    stage.set("reopen_after_check_drift");
    checked(PgIdentityStore::open(app_url).await)?;
    stage.set("initial_timeouts");
    verify_settings(&db, true).await?;
    verify_settings(&migration, false).await?;
    stage.set("app_backend_before_restart");
    let original_pid = backend_pid(&db).await?;
    stage.set("terminate_own_backend");
    // This session terminates itself; the expected transport error is not a
    // timeout result. The subsequent query must obtain a different backend.
    if db
        .execute_unprepared("SELECT pg_catalog.pg_terminate_backend(pg_catalog.pg_backend_pid())")
        .await
        .is_ok()
    {
        return Err(());
    }
    stage.set("app_backend_after_restart");
    let replacement_pid = backend_pid(&db).await?;
    if original_pid == replacement_pid {
        return Err(());
    }
    stage.set("reconnected_settings");
    verify_settings(&db, true).await?;
    stage.set("statement_timeout");
    let started = std::time::Instant::now();
    let result = db
        .execute_unprepared("SELECT pg_catalog.pg_sleep(16)")
        .await;
    let elapsed = started.elapsed();
    if !sqlstate_is(result, "57014")
        || elapsed < std::time::Duration::from_secs(14)
        || elapsed > std::time::Duration::from_secs(25)
    {
        return Err(());
    }
    stage.set("lock_timeout_setup");
    let tx = migration.begin().await.map_err(|_| ())?;
    tx.execute_unprepared("LOCK TABLE pharos_identity.\"user\" IN ACCESS EXCLUSIVE MODE")
        .await
        .map_err(|_| ())?;
    stage.set("lock_timeout");
    let started = std::time::Instant::now();
    let result = db
        .execute_unprepared("SELECT 1 FROM pharos_identity.\"user\" LIMIT 1")
        .await;
    let elapsed = started.elapsed();
    // Always release the held lock before evaluating any negative assertion.
    tx.rollback().await.map_err(|_| ())?;
    if !sqlstate_is(result, "55P03")
        || elapsed < std::time::Duration::from_secs(4)
        || elapsed > std::time::Duration::from_secs(12)
    {
        return Err(());
    }
    Ok(())
}

fn sqlstate_is<T>(result: Result<T, DbErr>, expected: &str) -> bool {
    match result {
        Err(DbErr::Exec(RuntimeErr::SqlxError(error)))
        | Err(DbErr::Query(RuntimeErr::SqlxError(error))) => match error.as_ref() {
            better_auth::seaorm::sea_orm::sqlx::Error::Database(database) => {
                database.code().as_deref() == Some(expected)
            }
            _ => false,
        },
        _ => false,
    }
}
async fn backend_pid(db: &DatabaseConnection) -> Result<i32, ()> {
    db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT pg_catalog.pg_backend_pid() AS value".to_owned(),
    ))
    .await
    .map_err(|_| ())?
    .ok_or(())?
    .try_get("", "value")
    .map_err(|_| ())
}
async fn verify_settings(db: &DatabaseConnection, app: bool) -> Result<(), ()> {
    let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT current_setting('statement_timeout') AS statement_timeout, current_setting('lock_timeout') AS lock_timeout, current_setting('search_path') AS search_path".to_owned()))
        .await.map_err(|_| ())?.ok_or(())?;
    let statement: String = row.try_get("", "statement_timeout").map_err(|_| ())?;
    let lock: String = row.try_get("", "lock_timeout").map_err(|_| ())?;
    let path: String = row.try_get("", "search_path").map_err(|_| ())?;
    if statement != "15s"
        || lock != "5s"
        || (app && path.replace(' ', "").replace('"', "") != "pg_catalog,pharos_identity,pg_temp")
    {
        return Err(());
    }
    Ok(())
}
