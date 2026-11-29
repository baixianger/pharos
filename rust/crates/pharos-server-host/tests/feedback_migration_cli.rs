//! Offline CLI upgrade against disposable tenant stores only.
use pharos_server::{
    TenantCatalog, TenantId, TenantRuntime, feedback::Ledger, maintenance::HostLease,
};
use rusqlite::Connection;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn run(root: &Path, tenant: &str, backup: &Path, flag: bool) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pharos-server-host"));
    cmd.arg("migrate-feedback-v2")
        .arg(root)
        .arg(tenant)
        .arg(backup);
    if flag {
        cmd.arg("--old-binaries-stopped");
    }
    cmd.output().unwrap()
}
fn v2(catalog: &TenantCatalog, tenant: &str, state: &str, class: Option<&str>) -> TenantRuntime {
    let rt = catalog
        .bootstrap(&TenantId::parse(tenant).unwrap())
        .unwrap();
    Ledger::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    db.execute_batch("DROP INDEX fb_security_active; DROP TABLE fb_security_attempt; UPDATE fb_meta SET version=2;").unwrap();
    db.execute("INSERT INTO fb_submission(receipt,channel,actor_kind,actor_id,owner,membership,request_key,payload_hash,title,body,source_thread,review_thread,return_to_thread,repo_owner,repo_name,repo_id,config_revision,review_required,state) VALUES('r','c','user','u','u','m','k',zeroblob(32),'Synthetic title','Synthetic body',NULL,NULL,0,'owner','repo',1,'v1',0,?1)",[state]).unwrap();
    if let Some(value) = class {
        db.execute("INSERT INTO fb_classification VALUES('r',?1)", [value])
            .unwrap();
    }
    assert_eq!(
        db.query_row("SELECT version FROM fb_meta", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(db.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('fb_security_active','fb_security_attempt')", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    drop(db);
    rt
}
fn version(rt: &TenantRuntime) -> i64 {
    rt.open_database()
        .unwrap()
        .query_row("SELECT version FROM fb_meta", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn feedback_v2_cli_requires_offline_lock_and_preserves_verified_backup() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let rt = v2(&catalog, "tenant-good", "accepted", Some("public_feedback"));
    let backup = dir.path().join("backup.sqlite");
    assert!(
        !run(dir.path(), "tenant-good", &backup, false)
            .status
            .success()
    );
    assert!(!backup.exists());
    let host = HostLease::acquire(dir.path()).unwrap();
    assert!(
        !run(dir.path(), "tenant-good", &backup, true)
            .status
            .success()
    );
    assert_eq!(version(&rt), 2);
    assert!(!backup.exists());
    drop(host);
    let result = run(dir.path(), "tenant-good", &backup, true);
    assert!(
        result.status.success(),
        "synthetic command failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(version(&rt), 3);
    Ledger::open(&rt).unwrap();
    let b =
        Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        b.query_row("SELECT version FROM fb_meta", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        b.query_row(
            "SELECT body FROM fb_submission WHERE receipt='r'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "Synthetic body"
    );
    assert_eq!(
        b.pragma_query_value(None, "integrity_check", |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    let before = fs::read(&backup).unwrap();
    assert!(
        !run(dir.path(), "tenant-good", &backup, true)
            .status
            .success()
    );
    assert_eq!(fs::read(&backup).unwrap(), before);
    let restore = dir.path().join("restore.sqlite");
    b.execute("VACUUM INTO ?1", [restore.to_str().unwrap()])
        .unwrap();
    let restored = Connection::open(&restore).unwrap();
    assert_eq!(
        restored
            .query_row("SELECT version FROM fb_meta", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT body FROM fb_submission WHERE receipt='r'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "Synthetic body"
    );

    for (name, state, class) in [
        ("tenant-unknown", "accepted", None),
        ("tenant-uncertain", "uncertain", Some("public_feedback")),
    ] {
        let rt = v2(&catalog, name, state, class);
        let rejected_backup = dir.path().join(format!("{name}-backup.sqlite"));
        assert!(
            !run(dir.path(), name, &rejected_backup, true)
                .status
                .success()
        );
        assert_eq!(version(&rt), 2);
        let db = rt.open_database().unwrap();
        assert_eq!(
            db.query_row(
                "SELECT state FROM fb_submission WHERE receipt='r'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            state
        );
    }
    let unknown = v2(
        &catalog,
        "tenant-unknown-schema",
        "accepted",
        Some("public_feedback"),
    );
    unknown
        .open_database()
        .unwrap()
        .execute_batch("CREATE TABLE fb_unknown(value TEXT);")
        .unwrap();
    let unknown_backup = dir.path().join("unknown-schema-backup.sqlite");
    assert!(
        !run(dir.path(), "tenant-unknown-schema", &unknown_backup, true)
            .status
            .success()
    );
    assert!(!unknown_backup.exists());
    assert_eq!(version(&unknown), 2);
    let pending = v2(
        &catalog,
        "tenant-pending-ack",
        "accepted",
        Some("public_feedback"),
    );
    pending
        .open_database()
        .unwrap()
        .execute("UPDATE fb_submission SET approval_state='pending'", [])
        .unwrap();
    let pending_backup = dir.path().join("pending-backup.sqlite");
    assert!(
        !run(dir.path(), "tenant-pending-ack", &pending_backup, true)
            .status
            .success()
    );
    assert_eq!(version(&pending), 2);
    assert_eq!(
        pending
            .open_database()
            .unwrap()
            .query_row("SELECT approval_state FROM fb_submission", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "pending"
    );
}
