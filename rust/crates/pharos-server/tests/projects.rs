use std::os::unix::fs::PermissionsExt;
use pharos_server::{
    TenantCatalog, TenantId, TenantRuntime,
    projects::{ProjectError, ProjectLocation},
};
use std::{
    sync::{Arc, Barrier},
};

fn fixture() -> (tempfile::TempDir, TenantCatalog, TenantRuntime) {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let catalog = TenantCatalog::initialize(directory.path().join("catalog")).unwrap();
    let tenant = catalog
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    (directory, catalog, tenant)
}
fn loc(host: &str, path: &str) -> ProjectLocation {
    ProjectLocation {
        host_id: host.into(),
        path: path.into(),
    }
}
#[test]
fn registration_retries_conflicts_multi_location_and_tenant_isolation() {
    let (_directory, catalog, tenant) = fixture();
    let store = tenant.projects().unwrap();
    let initial = store
        .create("alice", "key-1", "Shared name", loc("host-a", "/repo/a"))
        .unwrap();
    assert!(initial.created);
    let id = initial.project.project_id.clone();
    assert_eq!(
        store
            .create("alice", "key-1", "Shared name", loc("host-a", "/repo/a"))
            .unwrap()
            .project,
        initial.project
    );
    assert_eq!(
        store.create("alice", "key-1", "changed", loc("host-a", "/repo/a")),
        Err(ProjectError::IdempotencyConflict)
    );
    assert_eq!(
        store.create("alice", "key-2", "Shared name", loc("host-a", "/repo/a")),
        Err(ProjectError::LocationConflict)
    );
    assert_eq!(
        store.attach(&id, loc("host-a", "/repo/a")).unwrap(),
        initial.project
    );
    store.attach(&id, loc("host-a", "/repo/b")).unwrap();
    store.attach(&id, loc("host-b", "/repo/a")).unwrap();
    assert_eq!(store.list().unwrap()[0].locations.len(), 3);
    let retry = store
        .create("alice", "key-1", "Shared name", loc("host-a", "/repo/a"))
        .unwrap();
    assert!(!retry.created);
    assert_eq!(retry.project, initial.project);
    let other = store
        .create("bob", "key-1", "Shared name", loc("host-c", "/repo/c"))
        .unwrap();
    assert_ne!(id, other.project.project_id);
    assert_eq!(
        store.attach(&other.project.project_id, loc("host-a", "/repo/a")),
        Err(ProjectError::LocationConflict)
    );
    let tenant_b = catalog
        .bootstrap(&TenantId::parse("tenant-b").unwrap())
        .unwrap();
    assert_eq!(
        tenant_b
            .projects()
            .unwrap()
            .attach(&id, loc("host-a", "/repo/a")),
        Err(ProjectError::NotFound)
    );
    assert!(tenant_b.projects().unwrap().list().unwrap().is_empty());
    drop(store);
    drop(tenant);
    assert_eq!(
        catalog
            .resolve(&TenantId::parse("tenant-a").unwrap())
            .unwrap()
            .projects()
            .unwrap()
            .list()
            .unwrap()
            .len(),
        2
    );
}
#[test]
fn rejects_bad_inputs_and_enforces_limits() {
    let (_directory, _, tenant) = fixture();
    let store = tenant.projects().unwrap();
    for path in [
        "relative", "", "/a/../b", "/a/./b", "/a//b", "/a/", "/a\n", "/a\0b",
    ] {
        assert_eq!(
            store.create("a", "k", "n", loc("h", path)),
            Err(ProjectError::Invalid),
            "{path:?}"
        );
    }
    for host in ["", " ", "h\n"] {
        assert_eq!(
            store.create("a", "k", "n", loc(host, "/")),
            Err(ProjectError::Invalid)
        );
    }
    assert_eq!(
        store.create("a", "k", "n", loc(&"h".repeat(257), "/")),
        Err(ProjectError::Invalid)
    );
    assert_eq!(
        store.create("a", "k", "n", loc("h", &format!("/{}", "x".repeat(4096)))),
        Err(ProjectError::Invalid)
    );
    assert_eq!(
        store.create("a", &"k".repeat(129), "n", loc("h", "/")),
        Err(ProjectError::Invalid)
    );
    assert_eq!(
        store.create(&"a".repeat(513), "k", "n", loc("h", "/")),
        Err(ProjectError::Invalid)
    );
    assert_eq!(
        store.create("a", "k", &"n".repeat(257), loc("h", "/")),
        Err(ProjectError::Invalid)
    );
    assert!(store.list().unwrap().is_empty());
    let limit_path = format!("/{}", "p".repeat(4095));
    assert!(
        store
            .create(
                &"a".repeat(512),
                &"k".repeat(128),
                &"n".repeat(256),
                loc(&"h".repeat(256), &limit_path)
            )
            .is_ok()
    );
    assert!(store.create("a", "root", "n", loc("h", "/")).is_ok());
}
#[test]
fn v1_upgrade_preserves_data_and_conflict_rolls_back() {
    let (_directory, _, tenant) = fixture();
    let db = tenant.open_database().unwrap();
    db.execute_batch("DROP TABLE project_create_receipts; DROP TABLE project_locations; DROP TABLE projects; PRAGMA user_version=1; CREATE TABLE pharos_provision_marker(token TEXT NOT NULL); INSERT INTO pharos_provision_marker VALUES ('kept'); CREATE TABLE existing_data(value TEXT); INSERT INTO existing_data VALUES ('kept');").unwrap();
    drop(db);
    assert!(tenant.open_database().is_ok());
    assert!(matches!(tenant.projects(), Err(ProjectError::Unavailable)));
    tenant.upgrade_projects_v1_to_v2().unwrap();
    assert!(tenant.projects().unwrap().list().unwrap().is_empty());
    let db = tenant.open_database().unwrap();
    assert_eq!(
        db.query_row("SELECT token FROM pharos_provision_marker", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "kept"
    );
    assert_eq!(
        db.query_row("SELECT value FROM existing_data", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "kept"
    );
    drop(db);
    let (_other_directory, _, other) = fixture();
    let db = other.open_database().unwrap();
    db.execute_batch("DROP TABLE project_create_receipts; DROP TABLE project_locations; DROP TABLE projects; PRAGMA user_version=1; CREATE TABLE project_locations(x TEXT); CREATE TABLE pharos_provision_marker(token TEXT NOT NULL); INSERT INTO pharos_provision_marker VALUES ('kept'); CREATE TABLE existing_data(value TEXT); INSERT INTO existing_data VALUES ('kept');").unwrap();
    drop(db);
    assert!(other.upgrade_projects_v1_to_v2().is_err());
    let db = other.open_database().unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='projects'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT token FROM pharos_provision_marker", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "kept"
    );
    assert_eq!(
        db.query_row("SELECT value FROM existing_data", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "kept"
    );
}

#[test]
fn physical_unique_and_foreign_keys_enforced() {
    let (_directory, _, tenant) = fixture();
    let project = tenant
        .projects()
        .unwrap()
        .create("a", "k", "n", loc("host", "/one"))
        .unwrap()
        .project;
    let db = tenant.open_database().unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let duplicate = db
        .execute(
            "INSERT INTO project_locations VALUES (?1,?2,?3)",
            rusqlite::params!["host", "/one", project.project_id],
        )
        .unwrap_err();
    assert_eq!(
        duplicate.sqlite_error().unwrap().extended_code,
        rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
    );
    let missing = db
        .execute(
            "INSERT INTO project_locations VALUES (?1,?2,?3)",
            rusqlite::params!["host", "/missing", "nonexistent"],
        )
        .unwrap_err();
    assert_eq!(
        missing.sqlite_error().unwrap().extended_code,
        rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    );
}
#[test]
fn concurrent_same_key_and_competing_locations_are_atomic() {
    let (_directory, _, tenant) = fixture();
    let store = Arc::new(tenant.projects().unwrap());
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                store.create("a", "same", "name", loc("h", "/one"))
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|h| h.join().unwrap().unwrap())
        .collect();
    assert_eq!(results[0].project, results[1].project);
    assert_eq!(results.iter().filter(|r| r.created).count(), 1);
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|i| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                store.create("a", &format!("other-{i}"), "name", loc("h", "/two"))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(ProjectError::LocationConflict)))
            .count(),
        1
    );
    assert_eq!(store.list().unwrap().len(), 2);
}
#[test]
fn rejects_forged_v2_or_future_version() {
    let (_directory, _, tenant) = fixture();
    let db = tenant.open_database().unwrap();
    db.execute_batch("DROP INDEX project_locations_project_id_idx")
        .unwrap();
    drop(db);
    assert!(matches!(tenant.projects(), Err(ProjectError::Unavailable)));
    let (_other_directory, _, other) = fixture();
    let db = other.open_database().unwrap();
    db.pragma_update(None, "user_version", 3).unwrap();
    drop(db);
    assert!(other.open_database().is_err());
}
