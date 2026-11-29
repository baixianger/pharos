//! Isolated PG fixture. No network service or real provider is contacted.
use super::{ControlError, PgControlStore, valid_input};
use crate::identity::{CheckedIdentity, PgIdentityStore, SignupPolicy, build_auth_with_policy};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use better_auth::{AuthConfig, prelude::HttpMethod, server_api::EndpointInput};
use serde_json::{Value, json};
use std::{cell::Cell, collections::HashMap, os::unix::fs::PermissionsExt, path::PathBuf};
use tracing::instrument::WithSubscriber;

#[test]
fn input_bounds_are_utf8_bytes_without_control_characters() {
    assert!(valid_input("a", 1));
    assert!(!valid_input("", 1));
    assert!(!valid_input("é", 1));
    assert!(valid_input("é", 2));
    assert!(!valid_input("a\nb", 8));
}

#[tokio::test]
#[ignore = "requires a fresh disposable PG 18 and pregranted fixture-only migration role membership"]
async fn pg_control_rejects_explicit_migration_membership() {
    let stage = Cell::new("config");
    let phase = std::sync::Arc::new(std::sync::Mutex::new("not_started"));
    let outcome: Result<(), ()> = async {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| ())?;
        if !path.is_absolute() || !metadata.file_type().is_file() || metadata.permissions().mode() & 0o077 != 0 { return Err(()); }
        let value: Value = serde_json::from_slice(&std::fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
        if value.as_object().ok_or(())?.len() != 2 { return Err(()); }
        let migration = value.get("migration_url").and_then(Value::as_str).ok_or(())?;
        let app = value.get("app_url").and_then(Value::as_str).ok_or(())?;
        let mut needles = Vec::new();
        for raw in [migration, app] {
            needles.push(raw.to_owned());
            let parsed = url::Url::parse(raw).map_err(|_| ())?;
            let encoded = parsed.password().filter(|x| !x.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let query = format!("p={}", encoded.replace('+', "%2B"));
            needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(())?.1.into_owned());
        }
        let guard = crate::identity::PgSecretGuard::new(needles);
        let result = super::postgres::INITIALIZE_PHASE.scope(phase.clone(), async {
            stage.set("extra_role_preflight");
            let migration_db = crate::identity::control_connect(migration, false).await.map_err(|_| ())?;
            let row = migration_db.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT current_user=session_user AND current_user='pharos_identity_migrator' AND d.datdba=r.oid AND NOT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls) AND NOT (x.rolcanlogin OR x.rolsuper OR x.rolcreaterole OR x.rolcreatedb OR x.rolreplication OR x.rolbypassrls) AND (SELECT count(*) FROM pg_catalog.pg_auth_members m WHERE m.member=r.oid)=1 AND EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m WHERE m.member=r.oid AND m.roleid=x.oid) AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER') AS value FROM pg_catalog.pg_roles r JOIN pg_catalog.pg_roles x ON x.rolname='pharos_control_test_role' JOIN pg_catalog.pg_database d ON d.datname=current_database() WHERE r.rolname=current_user")).await.map_err(|_| ())?.ok_or(())?;
            fail_unless(row.try_get::<bool>("", "value").map_err(|_| ())?)?;
            stage.set("extra_role_identity_initialize");
            let identity = PgIdentityStore::initialize(migration, app).await.map_err(|_| ())?;
            stage.set("extra_role_control_initialize");
            fail_unless(matches!(PgControlStore::initialize(migration, &identity).await, Err(ControlError::Unavailable)))?;
            fail_unless(*phase.lock().map_err(|_| ())? == "role")?;
            stage.set("extra_role_no_control_schema");
            let row = migration_db.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_control') AS value")).await.map_err(|_| ())?.ok_or(())?;
            fail_unless(row.try_get::<bool>("", "value").map_err(|_| ())?)
        }.with_subscriber(guard.subscriber())).await;
        if !guard.safe_and_observed() { return Err(()); }
        result
    }.await;
    if outcome.is_err() {
        let current = phase
            .lock()
            .map(|value| *value)
            .unwrap_or("observer_unavailable");
        panic!(
            "PG control extra-role fixture failed at {}; init_phase={}; details suppressed",
            stage.get(),
            current
        );
    }
}

#[tokio::test]
#[ignore = "requires fresh disposable PG 18, private PHAROS_PG_IDENTITY_CONFIG and two distinct roles"]
async fn pg_control_real_membership_and_idempotency() {
    let stage = Cell::new("config");
    let init_phase = std::sync::Arc::new(std::sync::Mutex::new("not_started"));
    let init_error = Cell::new("none");
    let outcome = async {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| ())?;
        if !path.is_absolute()
            || !metadata.file_type().is_file()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(());
        }
        let value: Value =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
        if value.as_object().ok_or(())?.len() != 2 {
            return Err(());
        }
        let migration = value
            .get("migration_url")
            .and_then(Value::as_str)
            .ok_or(())?;
        let app = value.get("app_url").and_then(Value::as_str).ok_or(())?;
        let mut needles = Vec::new();
        for raw in [migration, app] {
            needles.push(raw.to_owned());
            let parsed = url::Url::parse(raw).map_err(|_| ())?;
            let encoded = parsed.password().filter(|x| !x.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let query = format!("p={}", encoded.replace('+', "%2B"));
            needles.push(
                url::form_urlencoded::parse(query.as_bytes())
                    .next()
                    .ok_or(())?
                    .1
                    .into_owned(),
            );
        }
        let guard = crate::identity::PgSecretGuard::new(needles);
        let result = super::postgres::INITIALIZE_PHASE
            .scope(
                init_phase.clone(),
                Box::pin(run(&stage, &init_error, migration, app))
                    .with_subscriber(guard.subscriber()),
            )
            .await;
        if !guard.safe_and_observed() {
            return Err(());
        }
        result
    }
    .await;
    if outcome.is_err() {
        let phase = init_phase
            .lock()
            .map(|value| *value)
            .unwrap_or("observer_unavailable");
        panic!(
            "PG control fixture failed at {}; init_phase={}; init_error={}",
            stage.get(),
            phase,
            init_error.get()
        );
    }
}

async fn endpoint(
    auth: &crate::identity::IdentityAuth,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> Result<(Value, Option<String>), ()> {
    let response = auth
        .call_endpoint(
            HttpMethod::Post,
            path,
            EndpointInput {
                headers: cookie.map(|c| HashMap::from([("cookie".into(), c.to_owned())])),
                body: Some(body),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    let cookie = response
        .headers
        .get_all("set-cookie")
        .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
        .map(str::to_owned);
    Ok((response.body.json().map_err(|_| ())?.ok_or(())?, cookie))
}

async fn signup(auth: &crate::identity::IdentityAuth, email: &str) -> Result<(String, String), ()> {
    let (body, cookie) = endpoint(
        auth,
        "/sign-up/email",
        None,
        json!({"email":email,"name":"Synthetic","password":"synthetic-fixture-password-123"}),
    )
    .await?;
    Ok((
        body["user"]["id"].as_str().ok_or(())?.to_owned(),
        cookie.ok_or(())?,
    ))
}
struct InviteTiming {
    phase: &'static str,
    start: std::time::Instant,
    total: std::time::Instant,
    label: &'static str,
}
impl InviteTiming {
    fn next(&mut self, phase: &'static str) {
        eprintln!(
            "CONTROL_TIMING label={} phase={} elapsed_ms={}",
            self.label,
            self.phase,
            self.start.elapsed().as_millis().min(60000)
        );
        self.phase = phase;
        self.start = std::time::Instant::now();
    }
}
impl Drop for InviteTiming {
    fn drop(&mut self) {
        eprintln!(
            "CONTROL_TIMING label={} phase={} elapsed_ms={} total_ms={}",
            self.label,
            self.phase,
            self.start.elapsed().as_millis().min(60000),
            self.total.elapsed().as_millis().min(60000)
        );
    }
}
async fn invite(
    auth: &crate::identity::IdentityAuth,
    owner_cookie: &str,
    member_cookie: &str,
    org: &str,
    email: &str,
    role: &str,
    label: &'static str,
) -> Result<String, ()> {
    let now = std::time::Instant::now();
    let mut timing = InviteTiming {
        phase: "create",
        start: now,
        total: now,
        label,
    };
    let (inv, _) = endpoint(
        auth,
        "/organization/invite-member",
        Some(owner_cookie),
        json!({"organizationId":org,"email":email,"role":role}),
    )
    .await?;
    timing.next("accept");
    let (accepted, _) = endpoint(
        auth,
        "/organization/accept-invitation",
        Some(member_cookie),
        json!({"invitationId":inv["id"].as_str().ok_or(())?}),
    )
    .await?;
    timing.next("extract");
    Ok(accepted["member"]["id"].as_str().ok_or(())?.to_owned())
}
fn fail_unless(v: bool) -> Result<(), ()> {
    if v { Ok(()) } else { Err(()) }
}

async fn run(
    stage: &Cell<&'static str>,
    init_error: &Cell<&'static str>,
    migration: &str,
    app: &str,
) -> Result<(), ()> {
    stage.set("identity_initialize");
    let identity = PgIdentityStore::initialize(migration, app)
        .await
        .map_err(|_| ())?;
    stage.set("control_initialize");
    let control = PgControlStore::initialize(migration, &identity)
        .await
        .map_err(|error| {
            init_error.set(match error {
                ControlError::Denied => "denied",
                ControlError::Conflict => "conflict",
                ControlError::Invalid => "invalid",
                ControlError::Unavailable => "unavailable",
                ControlError::UnsupportedSchema => "unsupported_schema",
                ControlError::AlreadyInitialized => "already_initialized",
            });
        })?;
    stage.set("existing_schema_and_nonowner_ddl");
    fail_unless(matches!(
        PgControlStore::initialize(migration, &identity).await,
        Err(ControlError::AlreadyInitialized)
    ))?;
    let db = identity.database();
    fail_unless(
        db.execute_unprepared("CREATE TABLE pharos_control.forbidden_fixture(id integer)")
            .await
            .is_err(),
    )?;
    stage.set("real_better_auth_setup");
    let checked = CheckedIdentity::from(identity.clone());
    let auth = build_auth_with_policy(
        AuthConfig::new("0123456789abcdef0123456789abcdef")
            .base_url("http://localhost:12345".to_owned())
            .base_path("/auth"),
        &checked,
        SignupPolicy::BootstrapOnly,
    )
    .await
    .map_err(|_| ())?;
    let (owner, owner_cookie) = signup(&auth, "control-owner@example.invalid").await?;
    let (member, member_cookie) = signup(&auth, "control-member@example.invalid").await?;
    let (outsider, _) = signup(&auth, "control-outsider@example.invalid").await?;
    let (org, _) = endpoint(
        &auth,
        "/organization/create",
        Some(&owner_cookie),
        json!({"name":"Control One","slug":"control-one"}),
    )
    .await?;
    let org = org["id"].as_str().ok_or(())?.to_owned();
    let (other, _) = endpoint(
        &auth,
        "/organization/create",
        Some(&owner_cookie),
        json!({"name":"Control Two","slug":"control-two"}),
    )
    .await?;
    let other = other["id"].as_str().ok_or(())?.to_owned();
    let mut old_member = invite(
        &auth,
        &owner_cookie,
        &member_cookie,
        &org,
        "control-member@example.invalid",
        "member",
        "initial",
    )
    .await?;
    stage.set("owner_member_and_outsider");
    let first = control
        .reserve_org(&owner, &org, "initial")
        .await
        .map_err(|_| ())?;
    fail_unless(control.lookup_org(&member, &org).await.map_err(|_| ())? == Some(first.clone()))?;
    fail_unless(matches!(
        control.reserve_org(&member, &org, "member-denied").await,
        Err(ControlError::Denied)
    ))?;
    fail_unless(matches!(
        control.lookup_org(&outsider, &org).await,
        Err(ControlError::Denied)
    ))?;
    fail_unless(matches!(
        control.lookup_org(&member, &other).await,
        Err(ControlError::Denied)
    ))?;
    stage.set("replay_and_changed_intent");
    fail_unless(
        control
            .reserve_org(&owner, &org, "initial")
            .await
            .map_err(|_| ())?
            == first,
    )?;
    fail_unless(matches!(
        control.reserve_org(&owner, &other, "initial").await,
        Err(ControlError::Conflict)
    ))?;
    stage.set("independent_pool_convergence");
    let other_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let other_control = PgControlStore::open(&other_identity)
        .await
        .map_err(|_| ())?;
    let (a, b) = tokio::join!(
        control.reserve_org(&owner, &other, "race-a"),
        other_control.reserve_org(&owner, &other, "race-b")
    );
    let a = a.map_err(|_| ())?;
    let b = b.map_err(|_| ())?;
    fail_unless(a == b && a.organization_id == other)?;
    stage.set("reservation_directory");
    fail_unless(
        control
            .lookup_reserved_tenant(&owner, &first.tenant_id)
            .await
            .map_err(|_| ())?
            == first,
    )?;
    fail_unless(matches!(
        control
            .lookup_reserved_tenant(&outsider, &first.tenant_id)
            .await,
        Err(ControlError::Denied)
    ))?;
    let p1 = control
        .list_reservations(&owner, None, 1)
        .await
        .map_err(|_| ())?;
    fail_unless(p1.mappings.len() == 1 && p1.next_cursor.is_some())?;
    let p2 = control
        .list_reservations(&owner, p1.next_cursor.as_deref(), 1)
        .await
        .map_err(|_| ())?;
    fail_unless(
        p2.mappings.len() == 1 && p2.next_cursor.is_none() && p1.mappings[0] != p2.mappings[0],
    )?;
    let member_page = control
        .list_reservations(&member, None, 64)
        .await
        .map_err(|_| ())?;
    fail_unless(member_page.mappings == vec![first.clone()] && member_page.next_cursor.is_none())?;
    fail_unless(
        control
            .list_reservations(&outsider, None, 64)
            .await
            .map_err(|_| ())?
            .mappings
            .is_empty(),
    )?;
    fail_unless(matches!(
        control.list_reservations(&owner, None, 0).await,
        Err(ControlError::Invalid)
    ))?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE pharos_identity.member SET role='unsupported-fixture' WHERE id=$1",
        vec![old_member.clone().into()],
    ))
    .await
    .map_err(|_| ())?;
    let invalid_role = control.list_reservations(&member, None, 64).await;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE pharos_identity.member SET role='member' WHERE id=$1",
        vec![old_member.clone().into()],
    ))
    .await
    .map_err(|_| ())?;
    fail_unless(matches!(invalid_role, Err(ControlError::Unavailable)))?;
    // Pause after the candidate snapshot, then replace the live membership.
    // The resumed request must fail rather than adopting the new instance.
    stage.set("directory_membership_replacement");
    old_member = Box::pin(directory_membership_replacement(
        stage,
        app.to_owned(),
        control.clone(),
        member.clone(),
        org.clone(),
        owner_cookie.clone(),
        member_cookie.clone(),
        old_member.clone(),
    ))
    .await?;
    stage.set("reservation_directory_overflow");
    let owner_db = crate::identity::control_connect(migration, false)
        .await
        .map_err(|_| ())?;
    // Synthetic owned rows exceed the fixed 256-mapping cap; they are removed
    // before normal fixture state is inspected. No external effect is involved.
    let seed = owner_db.begin().await.map_err(|_| ())?;
    seed.execute_unprepared("INSERT INTO pharos_identity.organization(id,name,slug,\"createdAt\") SELECT 'fixture-cap-'||n,'Fixture','fixture-cap-'||n,now() FROM generate_series(1,255) n").await.map_err(|_|())?;
    seed.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") SELECT 'fixture-cap-member-'||n,'fixture-cap-'||n,$1,'member',now() FROM generate_series(1,255) n",vec![owner.clone().into()])).await.map_err(|_|())?;
    seed.execute_unprepared("INSERT INTO pharos_control.tenant_mappings(organization_id,tenant_id) SELECT 'fixture-cap-'||n,'tenant-cap-'||n FROM generate_series(1,255) n").await.map_err(|_|())?;
    seed.commit().await.map_err(|_| ())?;
    let overflow = control.list_reservations(&owner, None, 64).await;
    let cleanup = owner_db.begin().await.map_err(|_| ())?;
    cleanup
        .execute_unprepared(
            "DELETE FROM pharos_control.tenant_mappings WHERE organization_id LIKE 'fixture-cap-%'",
        )
        .await
        .map_err(|_| ())?;
    cleanup
        .execute_unprepared(
            "DELETE FROM pharos_identity.member WHERE id LIKE 'fixture-cap-member-%'",
        )
        .await
        .map_err(|_| ())?;
    cleanup
        .execute_unprepared(
            "DELETE FROM pharos_identity.organization WHERE id LIKE 'fixture-cap-%'",
        )
        .await
        .map_err(|_| ())?;
    cleanup.commit().await.map_err(|_| ())?;
    fail_unless(matches!(overflow, Err(ControlError::Unavailable)))?;
    stage.set("same_key_different_org_concurrency");
    let (a, b) = tokio::join!(
        control.reserve_org(&owner, &org, "race-conflict"),
        other_control.reserve_org(&owner, &other, "race-conflict")
    );
    fail_unless(matches!(
        (&a, &b),
        (Ok(_), Err(ControlError::Conflict)) | (Err(ControlError::Conflict), Ok(_))
    ))?;
    stage.set("admin_remove_rejoin");
    endpoint(
        &auth,
        "/organization/update-member-role",
        Some(&owner_cookie),
        json!({"organizationId":org,"memberId":old_member,"role":"admin"}),
    )
    .await?;
    fail_unless(
        control
            .reserve_org(&member, &org, "old-member-key")
            .await
            .map_err(|_| ())?
            == first,
    )?;
    endpoint(
        &auth,
        "/organization/remove-member",
        Some(&owner_cookie),
        json!({"organizationId":org,"memberIdOrEmail":"control-member@example.invalid"}),
    )
    .await?;
    fail_unless(matches!(
        control.lookup_org(&member, &org).await,
        Err(ControlError::Denied)
    ))?;
    fail_unless(matches!(
        control
            .lookup_reserved_tenant(&member, &first.tenant_id)
            .await,
        Err(ControlError::Denied)
    ))?;
    fail_unless(
        control
            .list_reservations(&member, None, 64)
            .await
            .map_err(|_| ())?
            .mappings
            .is_empty(),
    )?;
    let new_member = invite(
        &auth,
        &owner_cookie,
        &member_cookie,
        &org,
        "control-member@example.invalid",
        "admin",
        "later",
    )
    .await?;
    fail_unless(!old_member.is_empty() && !new_member.is_empty() && old_member != new_member)?;
    fail_unless(
        control
            .lookup_reserved_tenant(&member, &first.tenant_id)
            .await
            .map_err(|_| ())?
            == first,
    )?;
    fail_unless(
        control
            .list_reservations(&member, None, 64)
            .await
            .map_err(|_| ())?
            .mappings
            == vec![first.clone()],
    )?;
    fail_unless(matches!(
        control.reserve_org(&member, &org, "old-member-key").await,
        Err(ControlError::Conflict)
    ))?;
    fail_unless(
        control
            .reserve_org(&member, &org, "new-member-key")
            .await
            .map_err(|_| ())?
            == first,
    )?;
    stage.set("membership_update_and_delete_blocked_by_reservation");
    contention(&identity, app, &member, &org, &new_member, false).await?;
    contention(&identity, app, &member, &org, &new_member, true).await?;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT role FROM pharos_identity.member WHERE id=$1",
            vec![new_member.clone().into()],
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    fail_unless(row.try_get::<String>("", "role").map_err(|_| ())? == "admin")?;
    stage.set("writer_first_role_revocation");
    writer_first(&identity, app, &member, &org, &new_member).await?;
    endpoint(
        &auth,
        "/organization/update-member-role",
        Some(&owner_cookie),
        json!({"organizationId":org,"memberId":new_member,"role":"admin"}),
    )
    .await?;
    stage.set("observed_duplicate_membership");
    let duplicate = format!("synthetic-duplicate-{}", uuid::Uuid::new_v4());
    // PG Identity v2 enforces member_organization_user_unique on ("organizationId", "userId"),
    // so inserting a duplicate row for the same (org, user) must be rejected by PostgreSQL
    // while lookup_org continues to resolve cleanly to the existing reservation.
    let duplicate_insert = db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, "INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") SELECT $1,\"organizationId\",\"userId\",role,\"createdAt\" FROM pharos_identity.member WHERE id=$2", vec![duplicate.clone().into(), new_member.into()])).await;
    fail_unless(duplicate_insert.is_err())?;
    fail_unless(control.lookup_org(&member, &org).await.map_err(|_| ())? == Some(first.clone()))?;
    fail_unless(control.lookup_reserved_tenant(&member, &first.tenant_id).await.map_err(|_| ())? == first)?;
    stage.set("reopen_after_lost_return");
    let discarded = control
        .reserve_org(&owner, &org, "lost-return")
        .await
        .map_err(|_| ())?;
    drop(discarded);
    drop(control);
    let reopened_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let reopened = PgControlStore::open(&reopened_identity)
        .await
        .map_err(|_| ())?;
    fail_unless(
        reopened
            .reserve_org(&owner, &org, "lost-return")
            .await
            .map_err(|_| ())?
            == first,
    )?;
    stage.set("committed_catalog_drift");
    committed_catalog_drift(stage, migration, &reopened_identity).await?;
    Ok(())
}

async fn directory_membership_replacement(
    stage: &Cell<&'static str>,
    app: String,
    control: PgControlStore,
    member: String,
    org: String,
    owner_cookie: String,
    member_cookie: String,
    old_member: String,
) -> Result<String, ()> {
    stage.set("directory_actor_open");
    let actor_identity = PgIdentityStore::open(&app).await.map_err(|_| ())?;
    let actor_db = actor_identity.database();
    stage.set("directory_actor_pid_before");
    let actor_pid: i32 = actor_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid".to_owned(),
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?
        .try_get("", "pid")
        .map_err(|_| ())?;
    let actor_checked = CheckedIdentity::from(actor_identity.clone());
    stage.set("directory_actor_auth");
    let actor_auth = build_auth_with_policy(
        AuthConfig::new("0123456789abcdef0123456789abcdef")
            .base_url("http://localhost:12345".to_owned())
            .base_path("/auth"),
        &actor_checked,
        SignupPolicy::BootstrapOnly,
    )
    .await
    .map_err(|_| ())?;
    stage.set("directory_observer_open");
    let observer_identity = PgIdentityStore::open(&app).await.map_err(|_| ())?;
    let observer_db = observer_identity.database();
    let observer_pid: i32 = observer_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid".to_owned(),
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?
        .try_get("", "pid")
        .map_err(|_| ())?;
    let mut paused_control = control.clone();
    let hook = std::sync::Arc::new(super::postgres::DirectoryCandidatesHook {
        principal: member.clone(),
        backend_pid: std::sync::atomic::AtomicI32::new(0),
        release_observed: std::sync::atomic::AtomicBool::new(false),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    paused_control.directory_hook = Some(hook.clone());
    let principal = member.clone();
    let mut task = tokio::spawn(
        async move { paused_control.list_reservations(&principal, None, 64).await }
            .with_current_subscriber(),
    );
    stage.set("directory_hook_enter_wait");
    if tokio::time::timeout(std::time::Duration::from_secs(5), hook.entered.notified())
        .await
        .is_err()
    {
        hook.release.notify_one();
        task.abort();
        let _ = task.await;
        stage.set("directory_hook_enter_timeout");
        return Err(());
    }
    let before_live = !task.is_finished();
    let distinct_backend = hook.backend_pid.load(std::sync::atomic::Ordering::SeqCst) != actor_pid
        && hook.backend_pid.load(std::sync::atomic::Ordering::SeqCst) > 0;
    let paused_pid = hook.backend_pid.load(std::sync::atomic::Ordering::SeqCst);
    let observer_distinct =
        observer_pid != actor_pid && observer_pid != paused_pid && observer_pid > 0;
    let observer_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observer_signal = observer_stop.clone();
    let mut observer = tokio::spawn(async move {
        let mut samples = 0u32;
        let mut locks = 0u32;
        let mut reaches = 0u32;
        let mut absent = 0u32;
        let mut errors = 0u32;
        while !observer_signal.load(std::sync::atomic::Ordering::SeqCst) && samples < 25 {
            let sql = "WITH RECURSIVE chain(pid, seen, depth) AS (SELECT $1::int, ARRAY[$1::int], 0 UNION ALL SELECT b.pid, c.seen || b.pid, c.depth+1 FROM chain c CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(c.pid)) AS b(pid) WHERE c.depth<16 AND NOT b.pid=ANY(c.seen)) SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid=$1) AS actor_present, EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS actor_lock, EXISTS(SELECT 1 FROM chain WHERE depth>0 AND pid=$2) AS reaches_paused";
            let query = observer_db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![actor_pid.into(), paused_pid.into()]));
            match tokio::time::timeout(std::time::Duration::from_millis(300), query).await {
                Ok(Ok(Some(row))) => match (row.try_get::<bool>("", "actor_present"), row.try_get::<bool>("", "actor_lock"), row.try_get::<bool>("", "reaches_paused")) {
                    (Ok(present), Ok(locked), Ok(reached)) => { samples += 1; absent += u32::from(!present); locks += u32::from(locked); reaches += u32::from(reached); },
                    _ => errors += 1,
                },
                _ => errors += 1,
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        eprintln!("CONTROL_LOCK samples={} locked={} reaches={} absent={} errors={} distinct={}", samples, locks, reaches, absent, errors.min(25), u8::from(observer_distinct));
    }.with_current_subscriber());
    stage.set("directory_mutation_start");
    let replacement = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        stage.set("directory_mutation_remove");
        endpoint(
            &actor_auth,
            "/organization/remove-member",
            Some(&owner_cookie),
            json!({"organizationId":org,"memberIdOrEmail":"control-member@example.invalid"}),
        )
        .await?;
        stage.set("directory_mutation_invite");
        invite(
            &actor_auth,
            &owner_cookie,
            &member_cookie,
            &org,
            "control-member@example.invalid",
            "member",
            "replacement",
        )
        .await
    })
    .await;
    let mutation_phase = stage.get();
    let after_live = !task.is_finished();
    hook.release.notify_one();
    observer_stop.store(true, std::sync::atomic::Ordering::SeqCst);
    match tokio::time::timeout(std::time::Duration::from_secs(1), &mut observer).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => eprintln!("CONTROL_LOCK observer_failed=1"),
        Err(_) => {
            observer.abort();
            let _ = observer.await;
            eprintln!("CONTROL_LOCK observer_timeout=1");
        }
    }
    let observed = match tokio::time::timeout(std::time::Duration::from_secs(10), &mut task).await {
        Ok(Ok(result)) => result,
        _ => {
            task.abort();
            let _ = task.await;
            stage.set("directory_task_join_failed_or_timeout");
            return Err(());
        }
    };
    let new_instance = match replacement {
        Err(_) => {
            stage.set(if mutation_phase == "directory_mutation_remove" {
                "directory_remove_timeout"
            } else {
                "directory_invite_timeout"
            });
            return Err(());
        }
        Ok(Err(())) => {
            stage.set(if mutation_phase == "directory_mutation_remove" {
                "directory_remove_failed"
            } else {
                "directory_invite_failed"
            });
            return Err(());
        }
        Ok(Ok(value)) => value,
    };
    stage.set("directory_actor_pid_after");
    let actor_pid_after: i32 = actor_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid".to_owned(),
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?
        .try_get("", "pid")
        .map_err(|_| ())?;
    stage.set(if !before_live {
        "directory_not_live_before"
    } else if !after_live {
        "directory_not_live_after"
    } else if !distinct_backend {
        "directory_backend_not_distinct"
    } else if actor_pid != actor_pid_after {
        "directory_actor_pid_changed"
    } else if !hook
        .release_observed
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        "directory_hook_release_not_observed"
    } else if new_instance == old_member {
        "directory_same_member_instance"
    } else if !matches!(observed, Err(ControlError::Unavailable)) {
        "directory_unexpected_result"
    } else {
        "directory_assertions_passed"
    });
    fail_unless(
        before_live
            && after_live
            && distinct_backend
            && actor_pid == actor_pid_after
            && hook
                .release_observed
                .load(std::sync::atomic::Ordering::SeqCst)
            && new_instance != old_member
            && matches!(observed, Err(ControlError::Unavailable)),
    )?;
    Ok(new_instance)
}

struct DriftCase {
    stage: &'static str,
    apply: &'static str,
    observed: &'static str,
    restore: &'static str,
}

// Every mutation is committed before opening through the separate app pool.
// A compensating transaction is always awaited, including on wrong/error
// outcomes; a timeout/failed compensation stops the suite without claiming
// that the prior committed mutation was rolled back.
async fn committed_catalog_drift(
    stage: &Cell<&'static str>,
    migration: &str,
    identity: &PgIdentityStore,
) -> Result<(), ()> {
    use better_auth::seaorm::sea_orm::DatabaseConnection;
    use tokio::time::{Duration, timeout};

    async fn transaction(db: &DatabaseConnection, sql: &'static str) -> Result<(), ()> {
        timeout(Duration::from_secs(20), async {
            let tx = db.begin().await.map_err(|_| ())?;
            if tx
                .execute_unprepared("SET LOCAL statement_timeout = '10s'")
                .await
                .is_err()
                || tx.execute_unprepared(sql).await.is_err()
            {
                tx.rollback().await.map_err(|_| ())?;
                return Err(());
            }
            tx.commit().await.map_err(|_| ())
        })
        .await
        .map_err(|_| ())?
    }

    async fn observed(db: &DatabaseConnection, sql: &'static str) -> Result<bool, ()> {
        let row = timeout(
            Duration::from_secs(15),
            db.query_one_raw(Statement::from_string(DbBackend::Postgres, sql)),
        )
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?
        .ok_or(())?;
        row.try_get("", "value").map_err(|_| ())
    }

    async fn clean(identity: &PgIdentityStore) -> Result<(), ()> {
        timeout(Duration::from_secs(40), PgControlStore::open(identity))
            .await
            .map_err(|_| ())?
            .map(|_| ())
            .map_err(|_| ())
    }

    let db = crate::identity::control_connect(migration, false)
        .await
        .map_err(|_| ())?;
    let cases = [
        DriftCase {
            stage: "drift_extra_table",
            apply: "CREATE TABLE pharos_control.control_extra (); GRANT SELECT, INSERT ON pharos_control.control_extra TO pharos_identity_app",
            observed: "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_control' AND c.relname='control_extra' AND c.relkind='r' AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped)) AND has_table_privilege('pharos_identity_app','pharos_control.control_extra','SELECT') AND has_table_privilege('pharos_identity_app','pharos_control.control_extra','INSERT') AS value",
            restore: "DROP TABLE IF EXISTS pharos_control.control_extra",
        },
        DriftCase {
            stage: "drift_check_name",
            apply: "ALTER TABLE pharos_control.control_manifest RENAME CONSTRAINT control_manifest_check TO fixture_changed_check",
            observed: "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='fixture_changed_check' AND contype='c') AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='control_manifest_check') AS value",
            restore: "DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='fixture_changed_check') THEN ALTER TABLE pharos_control.control_manifest RENAME CONSTRAINT fixture_changed_check TO control_manifest_check; END IF; END $$",
        },
        DriftCase {
            stage: "drift_check_expression",
            apply: "ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version >= 1)",
            observed: "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='control_manifest_format_version_check' AND pg_catalog.pg_get_constraintdef(oid,true)='CHECK (format_version >= 1)') AND EXISTS(SELECT 1 FROM pharos_control.control_manifest WHERE format_version=1) AS value",
            restore: "ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT IF EXISTS control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version = 1)",
        },
        DriftCase {
            stage: "drift_excess_update",
            apply: "GRANT UPDATE ON pharos_control.tenant_mappings TO pharos_identity_app",
            observed: "SELECT pg_catalog.has_table_privilege('pharos_identity_app','pharos_control.tenant_mappings','UPDATE') AS value",
            restore: "REVOKE UPDATE ON pharos_control.tenant_mappings FROM pharos_identity_app",
        },
        DriftCase {
            stage: "drift_check_no_inherit",
            apply: "ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version = 1) NO INHERIT",
            observed: "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='control_manifest_format_version_check' AND contype='c' AND connoinherit AND pg_catalog.pg_get_expr(conbin,conrelid)='(format_version = 1)') AS value",
            restore: "ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT IF EXISTS control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version = 1)",
        },
        DriftCase {
            stage: "drift_manifest_version",
            apply: "ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version >= 1); UPDATE pharos_control.control_manifest SET format_version=2",
            observed: "SELECT (SELECT count(*)=1 FROM pharos_control.control_manifest WHERE format_version=2) AND EXISTS(SELECT 1 FROM pg_catalog.pg_constraint WHERE conrelid='pharos_control.control_manifest'::regclass AND conname='control_manifest_format_version_check' AND pg_catalog.pg_get_constraintdef(oid,true)='CHECK (format_version >= 1)') AS value",
            restore: "UPDATE pharos_control.control_manifest SET format_version=1; ALTER TABLE pharos_control.control_manifest DROP CONSTRAINT IF EXISTS control_manifest_format_version_check; ALTER TABLE pharos_control.control_manifest ADD CONSTRAINT control_manifest_format_version_check CHECK (format_version = 1)",
        },
    ];
    for case in cases {
        stage.set(case.stage);
        clean(identity).await?;
        if case.stage == "drift_excess_update" && observed(&db, case.observed).await? {
            return Err(());
        }
        let applied = transaction(&db, case.apply).await;
        let negative = if applied.is_ok() {
            match observed(&db, case.observed).await {
                Ok(true) => matches!(
                    timeout(Duration::from_secs(40), PgControlStore::open(identity)).await,
                    Ok(Err(ControlError::UnsupportedSchema))
                ),
                _ => false,
            }
        } else {
            false
        };
        let restored = transaction(&db, case.restore).await;
        if restored.is_err() {
            return Err(());
        }
        let reopened = clean(identity).await;
        if applied.is_err() || !negative || reopened.is_err() {
            return Err(());
        }
    }
    Ok(())
}

// The only gate is instance/tuple-scoped and sits after the real FOR SHARE.
// Each writer uses an independent checked app pool and rolls back its change.
async fn contention(
    identity: &PgIdentityStore,
    app: &str,
    principal: &str,
    org: &str,
    member_id: &str,
    delete: bool,
) -> Result<(), ()> {
    use std::sync::Arc;
    use tokio::time::{Duration, Instant, timeout};
    let mut store = PgControlStore::open(identity).await.map_err(|_| ())?;
    let hook = Arc::new(super::postgres::MembershipHook {
        principal: principal.to_owned(),
        organization: org.to_owned(),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    store.test_hook = Some(hook.clone());
    let principal = principal.to_owned();
    let org = org.to_owned();
    let key = format!("contention-{}", uuid::Uuid::new_v4());
    let mut reservation =
        tokio::spawn(async move { store.reserve_org(&principal, &org, &key).await });
    let mut writer = None;
    let result: Result<(), ()> = async {
        timeout(Duration::from_secs(5), hook.entered.notified()).await.map_err(|_| ())?;
        let writer_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
        let writer_db = writer_identity.database();
        let observer_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
        let observer = observer_identity.database();
        let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
        let id = member_id.to_owned();
        writer = Some(tokio::spawn(async move {
            let tx = writer_db.begin().await.map_err(|_| ())?;
            let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres, "SELECT pg_backend_pid() AS pid")).await.map_err(|_| ())?.ok_or(())?;
            let pid: i32 = row.try_get("", "pid").map_err(|_| ())?;
            pid_tx.send(pid).map_err(|_| ())?;
            let sql = if delete { "DELETE FROM pharos_identity.member WHERE id=$1" } else { "UPDATE pharos_identity.member SET role='member' WHERE id=$1" };
            let changed = tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vec![id.into()])).await.map_err(|_| ())?.rows_affected();
            tx.rollback().await.map_err(|_| ())?;
            if changed != 1 { return Err(()); }
            Ok(())
        }));
        let pid = timeout(Duration::from_secs(5), pid_rx).await.map_err(|_| ())?.map_err(|_| ())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let row = observer.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity a WHERE a.pid=ANY(pg_catalog.pg_blocking_pids($1)) AND a.query LIKE 'SELECT id, role FROM pharos_identity.member%FOR SHARE') AS blocked", vec![pid.into()])).await.map_err(|_| ())?.ok_or(())?;
            if row.try_get::<bool>("", "blocked").map_err(|_| ())? { break; }
            if Instant::now() >= deadline { return Err(()); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }.await;
    hook.release.notify_one();
    let reserve_result = match timeout(Duration::from_secs(6), &mut reservation).await {
        Ok(Ok(Ok(_))) => Ok(()),
        Ok(_) => Err(()),
        Err(_) => {
            reservation.abort();
            let _ = reservation.await;
            Err(())
        }
    };
    let writer_result = match writer {
        Some(mut task) => match timeout(Duration::from_secs(6), &mut task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(_) => Err(()),
            Err(_) => {
                task.abort();
                let _ = task.await;
                Err(())
            }
        },
        None => Err(()),
    };
    result?;
    reserve_result?;
    writer_result?;
    Ok(())
}

// Reverse lock order: commit a real role revocation while the reservation's
// membership SELECT is visibly blocked on this exact writer backend PID.
async fn writer_first(
    identity: &PgIdentityStore,
    app: &str,
    principal: &str,
    org: &str,
    member_id: &str,
) -> Result<(), ()> {
    use tokio::time::{Duration, Instant, timeout};
    let writer_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let writer_db = writer_identity.database();
    let observer_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let observer = observer_identity.database();
    let reserve_identity = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let store = PgControlStore::open(&reserve_identity)
        .await
        .map_err(|_| ())?;
    let tx = writer_db.begin().await.map_err(|_| ())?;
    let row = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let writer_pid: i32 = row.try_get("", "pid").map_err(|_| ())?;
    let changed = tx
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE pharos_identity.member SET role='member' WHERE id=$1",
            vec![member_id.into()],
        ))
        .await
        .map_err(|_| ())?
        .rows_affected();
    if changed != 1 {
        tx.rollback().await.map_err(|_| ())?;
        return Err(());
    }
    let key = format!("writer-first-{}", uuid::Uuid::new_v4());
    let principal_owned = principal.to_owned();
    let org_owned = org.to_owned();
    let key_owned = key.clone();
    let mut task = tokio::spawn(async move {
        store
            .reserve_org(&principal_owned, &org_owned, &key_owned)
            .await
    });
    let observed: Result<(), ()> = async {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let row = observer.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity a WHERE a.wait_event_type='Lock' AND a.query LIKE 'SELECT id, role FROM pharos_identity.member%FOR SHARE' AND $1=ANY(pg_catalog.pg_blocking_pids(a.pid))) AS blocked", vec![writer_pid.into()])).await.map_err(|_| ())?.ok_or(())?;
            if row.try_get::<bool>("", "blocked").map_err(|_| ())? { return Ok(()); }
            if Instant::now() >= deadline { return Err(()); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }.await;
    if observed.is_err() {
        let _ = tx.rollback().await;
        task.abort();
        let _ = task.await;
        return Err(());
    }
    if tx.commit().await.is_err() {
        task.abort();
        let _ = task.await;
        return Err(());
    }
    let result = match timeout(Duration::from_secs(6), &mut task).await {
        Ok(Ok(result)) => result,
        _ => {
            task.abort();
            let _ = task.await;
            return Err(());
        }
    };
    fail_unless(matches!(result, Err(ControlError::Denied)))?;
    let receipt = observer.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
        "SELECT EXISTS(SELECT 1 FROM pharos_control.mapping_receipts WHERE principal_id=$1 AND request_key=$2) AS present",vec![principal.into(),key.into()])).await.map_err(|_| ())?.ok_or(())?;
    fail_unless(!receipt.try_get::<bool>("", "present").map_err(|_| ())?)
}

#[test]
fn reservation_directory_rejects_unknown_or_empty_roles() {
    assert!(super::postgres::valid_member_roles("owner, admin"));
    assert!(super::postgres::valid_member_roles("member"));
    assert!(!super::postgres::valid_member_roles("member,unknown"));
    assert!(!super::postgres::valid_member_roles(""));
}

#[test]
fn reservation_directory_rejects_duplicate_candidates_before_locking() {
    let one = super::ControlMapping {
        organization_id: "org-a".into(),
        tenant_id: crate::TenantId::parse("tenant-a").unwrap(),
    };
    let other = super::ControlMapping {
        organization_id: "org-b".into(),
        tenant_id: crate::TenantId::parse("tenant-a").unwrap(),
    };
    assert!(
        super::postgres::validate_unique_candidates(&[
            (one.clone(), "member-a".into()),
            (one.clone(), "member-b".into())
        ])
        .is_err()
    );
    assert!(
        super::postgres::validate_unique_candidates(&[
            (one, "member-a".into()),
            (other, "member-b".into())
        ])
        .is_err()
    );
}

#[tokio::test]
#[ignore = "requires fresh disposable PG 18 and private PHAROS_PG_IDENTITY_CONFIG"]
async fn pg_control_membership_replacement_unpaused_baseline() {
    let stage = Cell::new("config");
    let outcome: Result<(), ()> = async {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| ())?;
        if !path.is_absolute()
            || !metadata.file_type().is_file()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(());
        }
        let value: Value =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
        if value.as_object().ok_or(())?.len() != 2 {
            return Err(());
        }
        let migration = value
            .get("migration_url")
            .and_then(Value::as_str)
            .ok_or(())?;
        let app = value.get("app_url").and_then(Value::as_str).ok_or(())?;
        let mut needles = Vec::new();
        for raw in [migration, app] {
            needles.push(raw.to_owned());
            let parsed = url::Url::parse(raw).map_err(|_| ())?;
            let encoded = parsed.password().filter(|x| !x.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let query = format!("p={}", encoded.replace('+', "%2B"));
            needles.push(
                url::form_urlencoded::parse(query.as_bytes())
                    .next()
                    .ok_or(())?
                    .1
                    .into_owned(),
            );
        }
        let guard = crate::identity::PgSecretGuard::new(needles);
        let result = Box::pin(replacement_baseline(&stage, migration, app))
            .with_subscriber(guard.subscriber())
            .await;
        if !guard.safe_and_observed() {
            return Err(());
        }
        result
    }
    .await;
    if outcome.is_err() {
        panic!(
            "PG control replacement baseline failed at {}; details suppressed",
            stage.get()
        );
    }
}

async fn replacement_baseline(
    stage: &Cell<&'static str>,
    migration: &str,
    app: &str,
) -> Result<(), ()> {
    stage.set("baseline_identity_initialize");
    let identity = PgIdentityStore::initialize(migration, app)
        .await
        .map_err(|_| ())?;
    let checked = CheckedIdentity::from(identity);
    let config = || {
        AuthConfig::new("0123456789abcdef0123456789abcdef")
            .base_url("http://localhost:12345".to_owned())
            .base_path("/auth")
    };
    let auth = build_auth_with_policy(config(), &checked, SignupPolicy::BootstrapOnly)
        .await
        .map_err(|_| ())?;
    let (_, owner_cookie) = signup(&auth, "control-owner@example.invalid").await?;
    let (_, member_cookie) = signup(&auth, "control-member@example.invalid").await?;
    let (org, _) = endpoint(
        &auth,
        "/organization/create",
        Some(&owner_cookie),
        json!({"name":"Baseline","slug":"baseline"}),
    )
    .await?;
    let org = org["id"].as_str().ok_or(())?.to_owned();
    let mut previous = invite(
        &auth,
        &owner_cookie,
        &member_cookie,
        &org,
        "control-member@example.invalid",
        "member",
        "initial",
    )
    .await?;
    stage.set("baseline_actor_open");
    let actor = PgIdentityStore::open(app).await.map_err(|_| ())?;
    let actor_checked = CheckedIdentity::from(actor);
    let actor_auth = build_auth_with_policy(config(), &actor_checked, SignupPolicy::BootstrapOnly)
        .await
        .map_err(|_| ())?;
    for cycle in 1..=3u8 {
        stage.set("baseline_remove");
        let cycle_start = std::time::Instant::now();
        let result: Result<String, ()> = match tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let start = std::time::Instant::now();
            endpoint(&actor_auth, "/organization/remove-member", Some(&owner_cookie), json!({"organizationId":org,"memberIdOrEmail":"control-member@example.invalid"})).await?;
            eprintln!("CONTROL_BASELINE cycle={} phase=remove elapsed_ms={}", cycle, start.elapsed().as_millis().min(30000));
            stage.set("baseline_create");
            let start = std::time::Instant::now();
            let (inv, _) = endpoint(&actor_auth, "/organization/invite-member", Some(&owner_cookie), json!({"organizationId":org,"email":"control-member@example.invalid","role":"member"})).await?;
            eprintln!("CONTROL_BASELINE cycle={} phase=create elapsed_ms={}", cycle, start.elapsed().as_millis().min(30000));
            stage.set("baseline_accept");
            let start = std::time::Instant::now();
            let (accepted, _) = endpoint(&actor_auth, "/organization/accept-invitation", Some(&member_cookie), json!({"invitationId":inv["id"].as_str().ok_or(())?})).await?;
            eprintln!("CONTROL_BASELINE cycle={} phase=accept elapsed_ms={}", cycle, start.elapsed().as_millis().min(30000));
            stage.set("baseline_member_id");
            Ok(accepted["member"]["id"].as_str().ok_or(())?.to_owned())
        }).await {
            Ok(value) => value,
            Err(_) => { eprintln!("CONTROL_BASELINE cycle={} phase=timeout elapsed_ms={}", cycle, cycle_start.elapsed().as_millis().min(30000)); return Err(()); }
        };
        let next = result?;
        stage.set("baseline_member_distinct");
        fail_unless(!next.is_empty() && next != previous)?;
        eprintln!(
            "CONTROL_BASELINE cycle={} phase=total elapsed_ms={}",
            cycle,
            cycle_start.elapsed().as_millis().min(30000)
        );
        previous = next;
    }
    stage.set("baseline_complete");
    Ok(())
}
