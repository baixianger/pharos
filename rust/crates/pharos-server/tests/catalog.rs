use pharos_server::{Error, TenantCatalog, TenantId};
use rusqlite::Connection;
use std::{fs, path::PathBuf};
use uuid::Uuid;

fn path() -> PathBuf {
    std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("pharos-tenant-test-{}", Uuid::new_v4()))
}
fn id(s: &str) -> TenantId {
    TenantId::parse(s).unwrap()
}

#[test]
fn explicit_bootstrap_isolation_and_restart() {
    let root = std::env::var_os("PHAROS_TENANT_EVIDENCE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(path);
    let catalog = TenantCatalog::initialize(&root).unwrap();
    assert!(matches!(catalog.resolve(&id("pai")), Err(Error::NotFound)));
    let a = catalog.bootstrap(&id("a")).unwrap();
    let b = catalog.bootstrap(&id("b")).unwrap();
    let c = catalog.bootstrap(&id("c")).unwrap();
    assert!(matches!(catalog.bootstrap(&id("a")), Err(Error::Conflict)));
    for (runtime, value) in [(&a, "alpha"), (&b, "beta"), (&c, "gamma")] {
        let db = runtime.open_database().unwrap();
        db.execute_batch("CREATE TABLE resources (id TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        db.execute("INSERT INTO resources VALUES ('same-id', ?1)", [value])
            .unwrap();
    }
    drop(catalog);
    let catalog = TenantCatalog::open(&root).unwrap();
    for (tenant, expected) in [("a", "alpha"), ("b", "beta"), ("c", "gamma")] {
        let runtime = catalog.resolve(&id(tenant)).unwrap();
        let value: String = runtime
            .open_database()
            .unwrap()
            .query_row(
                "SELECT value FROM resources WHERE id = 'same-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, expected);
    }
    assert!(matches!(
        catalog.resolve(&id("unknown")),
        Err(Error::NotFound)
    ));
    assert!(!root.join("tenants/unknown").exists());
}

#[test]
fn reject_untrusted_identifiers_and_unknown_roots() {
    for invalid in [
        "",
        ".",
        "..",
        "../a",
        "a/b",
        "a\\b",
        "A",
        "a-",
        "-a",
        "a.b",
        "é",
        "a\0b",
        &"a".repeat(64),
    ] {
        assert!(
            matches!(TenantId::parse(invalid), Err(Error::InvalidTenantId)),
            "{invalid:?}"
        );
    }
    let root = path();
    assert!(matches!(TenantCatalog::open(&root), Err(Error::NotFound)));
    assert!(!root.exists());
}

#[test]
fn unregistered_directories_are_never_adopted() {
    let root = path();
    let catalog = TenantCatalog::initialize(&root).unwrap();
    fs::create_dir(root.join("tenants/a")).unwrap();
    assert!(matches!(
        catalog.bootstrap(&id("a")),
        Err(Error::OrphanedTenant)
    ));
    assert!(matches!(catalog.resolve(&id("a")), Err(Error::NotFound)));
    fs::create_dir(root.join("tenants/.creating-b-interrupted")).unwrap();
    catalog.bootstrap(&id("b")).unwrap();
    assert!(root.join("tenants/.creating-b-interrupted").exists());
}

#[test]
fn unknown_schema_and_missing_database_fail_closed() {
    let root = path();
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let a = catalog.bootstrap(&id("a")).unwrap();
    a.open_database()
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        catalog.resolve(&id("a")),
        Err(Error::UnsupportedDatabase)
    ));
    fs::remove_file(root.join("tenants/a/tenant.sqlite3")).unwrap();
    assert!(matches!(a.open_database(), Err(Error::NotFound)));
    assert!(!root.join("tenants/a/tenant.sqlite3").exists());
    Connection::open(root.join("catalog.sqlite3"))
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        TenantCatalog::open(&root),
        Err(Error::UnsupportedDatabase)
    ));
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed_for_root_tenant_or_database() {
    use std::os::unix::fs::symlink;
    let root = path();
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let outside = path();
    fs::create_dir(&outside).unwrap();
    let root_link = path();
    symlink(&root, &root_link).unwrap();
    assert!(matches!(
        TenantCatalog::open(&root_link),
        Err(Error::InvalidPath)
    ));
    let runtime = catalog.bootstrap(&id("a")).unwrap();
    fs::rename(root.join("tenants/a"), root.join("tenants/held")).unwrap();
    symlink(&outside, root.join("tenants/a")).unwrap();
    assert!(matches!(runtime.open_database(), Err(Error::InvalidPath)));
    fs::remove_file(root.join("tenants/a")).unwrap();
    fs::rename(root.join("tenants/held"), root.join("tenants/a")).unwrap();
    fs::rename(
        root.join("tenants/a/tenant.sqlite3"),
        root.join("tenants/a/held.sqlite3"),
    )
    .unwrap();
    symlink(
        root.join("tenants/a/held.sqlite3"),
        root.join("tenants/a/tenant.sqlite3"),
    )
    .unwrap();
    assert!(matches!(runtime.open_database(), Err(Error::InvalidPath)));
}

#[cfg(unix)]
#[test]
fn sidecar_and_replaced_root_symlinks_are_rejected() {
    use std::os::unix::fs::symlink;
    let root = path();
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let runtime = catalog.bootstrap(&id("a")).unwrap();
    let outside = path();
    fs::create_dir(&outside).unwrap();
    let victim = outside.join("victim");
    fs::write(&victim, b"unchanged").unwrap();
    let sidecar = root.join("tenants/a/tenant.sqlite3-wal");
    symlink(&victim, &sidecar).unwrap();
    assert!(matches!(runtime.open_database(), Err(Error::InvalidPath)));
    assert_eq!(fs::read(&victim).unwrap(), b"unchanged");
    fs::remove_file(sidecar).unwrap();
    let held = path();
    fs::rename(&root, &held).unwrap();
    symlink(&outside, &root).unwrap();
    assert!(matches!(runtime.open_database(), Err(Error::InvalidPath)));
    assert!(matches!(catalog.resolve(&id("a")), Err(Error::InvalidPath)));
}

#[cfg(unix)]
#[test]
fn private_permissions_even_with_permissive_umask_and_reject_insecure_existing_paths() {
    use std::{
        os::unix::fs::{MetadataExt, PermissionsExt},
        process::Command,
    };
    if std::env::var_os("PHAROS_PERMISSIONS_CHILD").is_none() {
        let output = Command::new("sh")
            .arg("-c").arg("umask 000; exec \"$1\" --exact private_permissions_even_with_permissive_umask_and_reject_insecure_existing_paths --nocapture")
            .arg("sh").arg(std::env::current_exe().unwrap())
            .env("PHAROS_PERMISSIONS_CHILD", "1").output().unwrap();
        assert!(
            output.status.success(),
            "child failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = path();
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let runtime = catalog.bootstrap(&id("a")).unwrap();
    for (relative, expected) in [
        ("", 0o700),
        ("tenants", 0o700),
        ("tenants/a", 0o700),
        ("catalog.sqlite3", 0o600),
        ("tenants/a/tenant.sqlite3", 0o600),
    ] {
        let p = root.join(relative);
        assert_eq!(
            fs::metadata(&p).unwrap().mode() & 0o777,
            expected,
            "{}",
            p.display()
        );
    }
    fs::set_permissions(
        root.join("tenants/a/tenant.sqlite3"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(matches!(
        runtime.open_database(),
        Err(Error::InsecurePermissions)
    ));
    fs::set_permissions(
        root.join("tenants/a/tenant.sqlite3"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let sidecar = root.join("tenants/a/tenant.sqlite3-wal");
    fs::write(&sidecar, b"").unwrap();
    assert!(matches!(
        runtime.open_database(),
        Err(Error::InsecurePermissions)
    ));
    fs::remove_file(sidecar).unwrap();
    fs::set_permissions(root.join("tenants/a"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        runtime.open_database(),
        Err(Error::InsecurePermissions)
    ));
    fs::set_permissions(root.join("tenants/a"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(root.join("tenants"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        catalog.resolve(&id("a")),
        Err(Error::InsecurePermissions)
    ));
    fs::set_permissions(root.join("tenants"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(
        root.join("catalog.sqlite3"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(matches!(
        TenantCatalog::open(&root),
        Err(Error::InsecurePermissions)
    ));
    fs::set_permissions(
        root.join("catalog.sqlite3"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        TenantCatalog::open(&root),
        Err(Error::InsecurePermissions)
    ));
}
