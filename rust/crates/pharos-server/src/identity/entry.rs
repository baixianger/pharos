//! Staged single private-config entry. Not wired to the production CLI.
use super::coordinator::{CoordinatorError, MigrationCoordinator};
use super::held_source::hold_source;
use super::held_target::HeldRestoreTarget;
use super::postgres_store::connect;
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement};
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

// Connection fields are never logged, formatted, or passed through argv.
fn endpoint_matches(
    url: &str,
    value: &serde_json::Value,
    check_user: bool,
) -> Result<(), CoordinatorError> {
    let u = url::Url::parse(url).map_err(|_| CoordinatorError::Invalid)?;
    let object = value.as_object().ok_or(CoordinatorError::Invalid)?;
    if object.len() != 6
        || !["host", "port", "database", "user", "pgpassfile", "sslmode"]
            .iter()
            .all(|k| object.contains_key(*k))
    {
        return Err(CoordinatorError::Invalid);
    }
    let port = object["port"].as_u64().ok_or(CoordinatorError::Invalid)?;
    let db = u
        .path()
        .strip_prefix('/')
        .ok_or(CoordinatorError::Invalid)?;
    // The process currently forwards only sslmode. Reject all other URL
    // query settings instead of silently dropping certificate configuration.
    let pairs: Vec<_> = u.query_pairs().collect();
    if pairs.len() != 1 || pairs[0].0 != "sslmode" {
        return Err(CoordinatorError::Invalid);
    }
    let ssl = pairs[0].1.to_string();
    if object["host"].as_str() != u.host_str()
        || port != u.port_or_known_default().unwrap_or(5432) as u64
        || object["database"].as_str() != Some(db)
        || object["sslmode"].as_str() != Some(ssl.as_str())
        || (check_user && object["user"].as_str() != Some(u.username()))
    {
        return Err(CoordinatorError::Invalid);
    }
    Ok(())
}

// Canonical tools must remain in the supplied directory. Version is checked
// by the child before database contact; no shell or ambient PATH is used.
fn checked_postgres_bin(path: &Path) -> Result<std::path::PathBuf, CoordinatorError> {
    use std::os::unix::fs::PermissionsExt;
    if !path.is_absolute() {
        return Err(CoordinatorError::Invalid);
    }
    let bin = path.canonicalize().map_err(|_| CoordinatorError::Invalid)?;
    if !bin.is_dir() {
        return Err(CoordinatorError::Invalid);
    }
    for name in ["psql", "pg_dump", "pg_restore"] {
        let tool = bin
            .join(name)
            .canonicalize()
            .map_err(|_| CoordinatorError::Invalid)?;
        let meta = std::fs::metadata(&tool).map_err(|_| CoordinatorError::Invalid)?;
        if tool.parent() != Some(bin.as_path())
            || !meta.is_file()
            || meta.permissions().mode() & 0o111 == 0
        {
            return Err(CoordinatorError::Invalid);
        }
    }
    Ok(bin)
}

/// Returns an owned coordinator: its caller must retain it while poll reports
/// Running or CleanupUnknown, then call finalize. A stopped-writer operator
/// procedure and controlled isolated target remain explicit preconditions.
pub(super) async fn start_from_private_config(
    config_path: &Path,
) -> Result<MigrationCoordinator, CoordinatorError> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(config_path)
        .map_err(|_| CoordinatorError::Invalid)?;
    let meta = file.metadata().map_err(|_| CoordinatorError::Invalid)?;
    if !config_path.is_absolute()
        || !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o600
        || meta.len() > 65536
    {
        return Err(CoordinatorError::Invalid);
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| CoordinatorError::Unavailable)?;
    if bytes.len() > 65536 {
        return Err(CoordinatorError::Invalid);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| CoordinatorError::Invalid)?;
    let object = value.as_object().ok_or(CoordinatorError::Invalid)?;
    if object.len() != 6
        || ![
            "sourceMigrationUrl",
            "sourceAppUrl",
            "targetAppUrl",
            "privateDir",
            "postgresBinDir",
            "process",
        ]
        .iter()
        .all(|k| object.contains_key(*k))
    {
        return Err(CoordinatorError::Invalid);
    }
    let source_url = object["sourceMigrationUrl"]
        .as_str()
        .ok_or(CoordinatorError::Invalid)?;
    let source_app = object["sourceAppUrl"]
        .as_str()
        .ok_or(CoordinatorError::Invalid)?;
    let target_app = object["targetAppUrl"]
        .as_str()
        .ok_or(CoordinatorError::Invalid)?;
    let private_dir = Path::new(
        object["privateDir"]
            .as_str()
            .ok_or(CoordinatorError::Invalid)?,
    );
    let bin = std::path::PathBuf::from(
        object["postgresBinDir"]
            .as_str()
            .ok_or(CoordinatorError::Invalid)?,
    );
    let bin = checked_postgres_bin(&bin)?;
    let mut request = object["process"].clone();
    let process = request.as_object_mut().ok_or(CoordinatorError::Invalid)?;
    if process.len() != 3
        || !["source", "restore", "archive"]
            .iter()
            .all(|k| process.contains_key(*k))
    {
        return Err(CoordinatorError::Invalid);
    }
    endpoint_matches(source_url, &process["source"], true)?;
    endpoint_matches(target_app, &process["restore"], false)?;
    if Path::new(
        process["archive"]
            .as_str()
            .ok_or(CoordinatorError::Invalid)?,
    ) != private_dir.join("identity-v1.dump")
    {
        return Err(CoordinatorError::Invalid);
    }
    process.insert("snapshot".into(), serde_json::Value::Null);
    process.insert(
        "postgresBinDir".into(),
        serde_json::Value::String(bin.to_str().ok_or(CoordinatorError::Invalid)?.to_owned()),
    );
    let owner = connect(source_url, false)
        .await
        .map_err(|_| CoordinatorError::Unavailable)?;
    let app = connect(source_app, true)
        .await
        .map_err(|_| CoordinatorError::Unavailable)?;
    let target_db = connect(target_app, true)
        .await
        .map_err(|_| CoordinatorError::Unavailable)?;
    let held = hold_source(&owner, &app)
        .await
        .map_err(|_| CoordinatorError::Unavailable)?;
    let roles: Result<(String, String), CoordinatorError> = async {
        let row = held
            .transaction()
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT owner_role,app_role FROM pharos_identity.pharos_identity_manifest"
                    .to_owned(),
            ))
            .await
            .map_err(|_| CoordinatorError::Unavailable)?
            .ok_or(CoordinatorError::Unavailable)?;
        let owner_role: String = row
            .try_get("", "owner_role")
            .map_err(|_| CoordinatorError::Unavailable)?;
        let app_role: String = row
            .try_get("", "app_role")
            .map_err(|_| CoordinatorError::Unavailable)?;
        let process = request.as_object().ok_or(CoordinatorError::Invalid)?;
        if process["restore"]["user"].as_str() != Some(owner_role.as_str())
            || url::Url::parse(target_app)
                .map_err(|_| CoordinatorError::Invalid)?
                .username()
                != app_role
        {
            return Err(CoordinatorError::Invalid);
        }
        Ok((owner_role, app_role))
    }
    .await;
    let (_, app_role) = match roles {
        Ok(roles) => roles,
        Err(e) => {
            held.abort()
                .await
                .map_err(|_| CoordinatorError::Unavailable)?;
            return Err(e);
        }
    };
    let target = match HeldRestoreTarget::begin(&held, &target_db, &app_role).await {
        Ok(v) => v,
        Err(_) => {
            let _ = held.abort().await;
            return Err(CoordinatorError::Unavailable);
        }
    };
    match MigrationCoordinator::start(held, target, private_dir, request) {
        Ok(coordinator) => Ok(coordinator),
        Err((error, source, target)) => {
            let _ = target.close().await;
            let _ = source.abort().await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn postgres_bin_directory_requires_all_local_executables() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().expect("fixture");
        assert!(checked_postgres_bin(Path::new("relative")).is_err());
        for name in ["psql", "pg_dump", "pg_restore"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"fixture").expect("write");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("mode");
        }
        assert!(checked_postgres_bin(dir.path()).is_ok());
        std::fs::remove_file(dir.path().join("pg_dump")).expect("remove");
        assert!(checked_postgres_bin(dir.path()).is_err());
        symlink("/bin/sh", dir.path().join("pg_dump")).expect("symlink");
        assert!(checked_postgres_bin(dir.path()).is_err());
    }
    #[test]
    fn process_endpoints_must_match_checked_connections() {
        let process = serde_json::json!({"host":"db.example.invalid","port":5432,"database":"target","user":"migrator","pgpassfile":"/synthetic/pgpass","sslmode":"require"});
        let url = "postgres://app:synthetic@db.example.invalid:5432/target?sslmode=require";
        assert!(endpoint_matches(url, &process, false).is_ok());
        assert!(endpoint_matches(url, &process, true).is_err());
        assert!(endpoint_matches("postgres://app:synthetic@db.example.invalid:5432/target?sslmode=require&sslrootcert=%2Fsynthetic", &process, false).is_err());
        let mut changed = process.clone();
        changed["database"] = "other".into();
        assert!(endpoint_matches(url, &changed, false).is_err());
        let mut extra = process;
        extra["other"] = true.into();
        assert!(endpoint_matches(url, &extra, false).is_err());
    }
}

#[cfg(test)]
mod pg_fixture_tests {
    use super::super::coordinator::ProcessStatus;
    use super::super::postgres_store::{IdentityCatalogVersion, validate_app_version};
    use super::*;
    use tracing::instrument::WithSubscriber;

    /// Harness must create an isolated source containing exact V1 identity data
    /// and an empty separate target, both with stopped writers; it owns cleanup.
    /// The first case must have no duplicates. The second must be independently
    /// provisioned with duplicates and must still be exact V1 after failure.
    async fn fixture(config_env: &str, expect_success: bool) -> Result<(), ()> {
        use std::os::unix::fs::PermissionsExt;
        let path = std::path::PathBuf::from(std::env::var_os(config_env).ok_or(())?);
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| ())?;
        if !path.is_absolute()
            || !metadata.file_type().is_file()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(());
        }
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).map_err(|_| ())?).map_err(|_| ())?;
        let mut needles = Vec::new();
        for key in ["sourceMigrationUrl", "sourceAppUrl", "targetAppUrl"] {
            let raw = value.get(key).and_then(|v| v.as_str()).ok_or(())?;
            needles.push(raw.to_owned());
            let parsed = url::Url::parse(raw).map_err(|_| ())?;
            let encoded = parsed.password().filter(|s| !s.is_empty()).ok_or(())?;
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
        let result: Result<(), ()> = async {
            let app = value
                .get("sourceAppUrl")
                .and_then(|v| v.as_str())
                .ok_or(())?;
            let before_db = connect(app, true).await.map_err(|_| ())?;
            let nonce = validate_app_version(&before_db, IdentityCatalogVersion::V1)
                .await
                .map_err(|_| ())?;
            drop(before_db);
            let mut migration = start_from_private_config(&path).await.map_err(|_| ())?;
            loop {
                match migration.poll().await {
                    ProcessStatus::Running | ProcessStatus::CleanupUnknown => {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await
                    }
                    ProcessStatus::Completed | ProcessStatus::Failed => break,
                }
            }
            let result = migration.finalize().await;
            if expect_success {
                if result.is_err() {
                    return Err(());
                }
            } else if !matches!(
                result,
                Err(super::super::coordinator::CoordinatorError::DuplicateMembers)
            ) {
                return Err(());
            }
            let after_db = connect(app, true).await.map_err(|_| ())?;
            let version = if expect_success {
                IdentityCatalogVersion::V2
            } else {
                IdentityCatalogVersion::V1
            };
            let after = validate_app_version(&after_db, version)
                .await
                .map_err(|_| ())?;
            if nonce != after {
                return Err(());
            }
            Ok(())
        }
        .with_subscriber(guard.subscriber())
        .await;
        if !guard.safe_and_observed() {
            return Err(());
        }
        result
    }
    #[tokio::test]
    #[ignore = "requires disposable PG18 V1 source, owned empty target, real pg_dump and pg_restore"]
    async fn offline_v1_backup_restore_then_v2_reopens() {
        assert!(
            fixture("PHAROS_PG_OFFLINE_SUCCESS_CONFIG", true)
                .await
                .is_ok(),
            "offline migration fixture failed; details suppressed"
        );
    }
    #[tokio::test]
    #[ignore = "requires separate duplicate-seeded PG18 V1 source and owned empty target"]
    async fn duplicate_v1_members_leave_original_v1_unchanged() {
        assert!(
            fixture("PHAROS_PG_OFFLINE_DUPLICATE_CONFIG", false)
                .await
                .is_ok(),
            "offline duplicate fixture failed; details suppressed"
        );
    }
}
