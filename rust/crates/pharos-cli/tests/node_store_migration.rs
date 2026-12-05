#![cfg(feature = "daemon")]

use std::{os::unix::fs::PermissionsExt, process::Command};

#[test]
fn lifecycle_migration_requires_stopped_confirmation_and_preserves_v1_backup() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("lifecycle.sqlite");
    let backup = dir.path().join("backup.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(include_str!(
        "../../pharos-store-schema/src/node_lifecycle_v1.sql"
    ))
    .unwrap();
    conn.pragma_update(None, "application_id", 0x50484c31i64)
        .unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    conn.execute(
        "INSERT INTO session_lifecycle(session_id,updated_at) VALUES('s','today')",
        [],
    )
    .unwrap();
    drop(conn);
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
    let call = |confirm: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pharos"));
        cmd.args(["node-store", "migrate-lifecycle", "--db"])
            .arg(&db)
            .arg("--backup")
            .arg(&backup);
        if confirm {
            cmd.arg("--confirm-stopped");
        }
        cmd.output().unwrap()
    };
    assert!(!call(false).status.success());
    assert!(!backup.exists());
    let result = call(true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let current = rusqlite::Connection::open(&db).unwrap();
    // migrate-lifecycle advances the retained v1 store all the way to current Lifecycle v4.
    assert_eq!(
        current
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    assert_eq!(
        current
            .query_row("SELECT count(*) FROM session_lifecycle", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let proofs: i64 = current.query_row("SELECT count(*) FROM claude_unsubmitted_sessions", [], |r| r.get(0)).unwrap();
    assert_eq!(proofs, 0);
    let saved = rusqlite::Connection::open(&backup).unwrap();
    assert_eq!(
        saved
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
