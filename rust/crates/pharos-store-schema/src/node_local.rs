//! Versioned, narrowly scoped Session and Goal databases for future Node wiring.
//! Legacy mixed databases are never imported or altered by these entry points.
use rusqlite::{Connection, TransactionBehavior};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const NATIVE_QUEUE_V5_DDL: &str = "CREATE TABLE native_session_bindings (session_id TEXT PRIMARY KEY NOT NULL, provider TEXT NOT NULL, native_id TEXT NOT NULL, home TEXT NOT NULL, source_path TEXT NOT NULL, cwd TEXT NOT NULL);\nCREATE TABLE native_queue_receipts (session_id TEXT NOT NULL, request_id TEXT NOT NULL, fingerprint TEXT NOT NULL, binding_hash TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('admitted','queued','unknown')), submission_id TEXT, PRIMARY KEY(session_id,request_id));";

/// A cooperative lifetime lease for Node Lifecycle owners and offline migration.
/// The parent directory must be trusted and private. Old binaries do not hold
/// this lease, so an operator must independently stop them before migration.
pub fn lifecycle_lease(path: &Path, exclusive: bool) -> Result<std::fs::File, String> {
    use std::fs::OpenOptions;
    if !path.is_absolute() { return Err("lease path must be absolute".into()); }
    let parent = path.parent().ok_or("lease has no parent")?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)] builder.mode(0o700);
    builder.create(parent).map_err(|e| e.to_string())?;
    let mut name = path.as_os_str().to_os_string();
    name.push(".lease");
    let lease_path = std::path::PathBuf::from(name);
    if let Ok(meta) = std::fs::symlink_metadata(&lease_path) {
        if !meta.file_type().is_file() { return Err("lease must be a regular file".into()); }
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)] options.mode(0o600);
    let file = options.open(&lease_path).map_err(|e| format!("open lease: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() { return Err("lease must be a regular file".into()); }
    #[cfg(unix)] if meta.permissions().mode() & 0o077 != 0 { return Err("lease must be private".into()); }
    if exclusive { file.try_lock().map_err(|e| format!("lifecycle is in use: {e}"))?; }
    else { file.try_lock_shared().map_err(|e| format!("lifecycle migration in progress: {e}"))?; }
    Ok(file)
}

// Explicitly unlock at the end of migration: a concurrently forked process can
// temporarily hold a duplicate descriptor even after this process closes ours.
struct MigrationLease(std::fs::File);
impl Drop for MigrationLease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Explicit, offline v1-to-v4 migration. The caller must first stop all old
/// Node binaries, which do not participate in the cooperative lifetime lease.
/// Backup is never overwritten or deleted, including on failure.
pub fn migrate_lifecycle_v1(path: &Path, backup: &Path) -> Result<(), String> { migrate_lifecycle(path, backup, 1) }

/// Explicit offline v2-to-v4 migration with retained backup.
pub fn migrate_lifecycle_v2(path: &Path, backup: &Path) -> Result<(), String> { migrate_lifecycle(path, backup, 2) }

/// Explicit offline v3-to-v4 migration with retained backup.
pub fn migrate_lifecycle_v3(path: &Path, backup: &Path) -> Result<(), String> { migrate_lifecycle(path, backup, 3) }

/// Explicit offline v4-to-v5 migration with retained backup.
pub fn migrate_lifecycle_v4(path: &Path, backup: &Path) -> Result<(), String> { migrate_lifecycle(path, backup, 4) }

/// Called only after the old Node has stopped. Unknown or invalid stores fail closed.
pub fn prepare_lifecycle_upgrade(path: &Path, backup: &Path) -> Result<&'static str, String> {
    if !path.is_absolute() || !backup.is_absolute() || path == backup { return Err("distinct absolute paths required".into()); }
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => return Ok("absent"),
        Ok(m) if m.file_type().is_file() => {},
        _ => return Err("database unavailable".into()),
    }
    let db=Connection::open_with_flags(path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"database unavailable")?;
    let version:i64=db.pragma_query_value(None,"user_version",|r|r.get(0)).map_err(|_|"database invalid")?;
    drop(db);
    match version {
        4 => { migrate_lifecycle_v4(path,backup)?; Ok("migrated") },
        5 => { let _lease=MigrationLease(lifecycle_lease(path,true)?); drop(open(path,NodeLocalKind::Lifecycle)?); Ok("current") },
        _ => Err("unsupported lifecycle version".into()),
    }
}

fn migrate_lifecycle(path: &Path, backup: &Path, old_version: i64) -> Result<(), String> {
    if !path.is_absolute() || !backup.is_absolute() || path == backup { return Err("distinct absolute paths required".into()); }
    let _lease = MigrationLease(lifecycle_lease(path, true)?);
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() { return Err("database must be a regular file".into()); }
    #[cfg(unix)] if meta.permissions().mode() & 0o077 != 0 { return Err("database must be private".into()); }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut p = path.as_os_str().to_os_string(); p.push(suffix);
        match std::fs::symlink_metadata(p) {
            Ok(m) => {
                if !m.file_type().is_file() { return Err("database sidecar must be a regular file".into()); }
                #[cfg(unix)] if m.permissions().mode() & 0o077 != 0 { return Err("database sidecar must be private".into()); }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_secs(2)).map_err(|e| e.to_string())?;
    let expected_v1 = Connection::open_in_memory().map_err(|e| e.to_string())?;
    expected_v1.execute_batch(match old_version { 1 => include_str!("node_lifecycle_v1.sql"), 2 => include_str!("node_lifecycle_v2.sql"), 3 => include_str!("node_lifecycle_v3.sql"), 4 => include_str!("node_lifecycle_v4.sql"), _ => return Err("unsupported source version".into()) }).map_err(|e| e.to_string())?;
    let valid = |db: &Connection| -> Result<bool, String> {
        let app: i64=db.pragma_query_value(None,"application_id",|r|r.get(0)).map_err(|e|e.to_string())?;
        let version: i64=db.pragma_query_value(None,"user_version",|r|r.get(0)).map_err(|e|e.to_string())?;
        Ok(app==NodeLocalKind::Lifecycle.application_id() && version==old_version && objects(db)?==objects(&expected_v1)?)
    };
    if !valid(&db)? { return Err("not an exact source Lifecycle store".into()); }
    let integrity: String=db.pragma_query_value(None,"integrity_check",|r|r.get(0)).map_err(|e|e.to_string())?;
    if integrity!="ok" { return Err("database integrity check failed".into()); }
    let mut options=std::fs::OpenOptions::new(); options.write(true).create_new(true);
    #[cfg(unix)] options.mode(0o600);
    drop(options.open(backup).map_err(|e|format!("create backup: {e}"))?);
    db.execute("VACUUM INTO ?1",[backup.to_str().ok_or("backup path is not UTF-8")?]).map_err(|e|format!("backup: {e}"))?;
    std::fs::File::open(backup).and_then(|f| f.sync_all()).map_err(|e|format!("sync backup: {e}"))?;
    std::fs::File::open(backup.parent().ok_or("backup has no parent")?).and_then(|f| f.sync_all()).map_err(|e|format!("sync backup directory: {e}"))?;
    let saved=Connection::open_with_flags(backup,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e|e.to_string())?;
    let backup_check:String=saved.pragma_query_value(None,"integrity_check",|r|r.get(0)).map_err(|e|e.to_string())?;
    if backup_check!="ok" || !valid(&saved)? { return Err("backup validation failed".into()); }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved",[backup.to_str().ok_or("backup path is not UTF-8")?]).map_err(|e|e.to_string())?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Exclusive).map_err(|e|e.to_string())?;
    if !valid(&tx)? { return Err("database changed after backup".into()); }
    let mut tables = vec!["session_lifecycle","discovered_sessions","session_metadata","session_queue","session_turn_history","sqlite_sequence"];
    if old_version >= 2 { tables.push("session_request_receipts"); }
    if old_version >= 3 { tables.push("session_interrupt_operations"); }
    if old_version >= 4 { tables.push("claude_unsubmitted_sessions"); }
    for table in tables {
        let query=format!("SELECT EXISTS(SELECT * FROM main.{table} EXCEPT SELECT * FROM saved.{table}) OR EXISTS(SELECT * FROM saved.{table} EXCEPT SELECT * FROM main.{table})");
        let different:bool=tx.query_row(&query,[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if different { return Err("database changed after backup".into()); }
    }
    if old_version == 1 { tx.execute_batch("CREATE TABLE session_request_receipts (session_id TEXT NOT NULL, request_id TEXT NOT NULL, fingerprint TEXT NOT NULL, state TEXT NOT NULL, turn_json TEXT, PRIMARY KEY(session_id, request_id));").map_err(|e|e.to_string())?; }
    if old_version < 3 { tx.execute_batch(INTERRUPT_V3_DDL).map_err(|e|e.to_string())?; }
    if old_version < 4 { tx.execute_batch("CREATE TABLE claude_unsubmitted_sessions (session_id TEXT PRIMARY KEY);").map_err(|e|e.to_string())?; }
    tx.execute_batch(NATIVE_QUEUE_V5_DDL).map_err(|e|e.to_string())?;
    tx.pragma_update(None,"user_version",NodeLocalKind::Lifecycle.version()).map_err(|e|e.to_string())?;
    let expected_v2=Connection::open_in_memory().map_err(|e|e.to_string())?;
    expected_v2.execute_batch(NodeLocalKind::Lifecycle.ddl()).map_err(|e|e.to_string())?;
    if objects(&tx)? != objects(&expected_v2)? { return Err("migration produced unexpected schema".into()); }
    tx.commit().map_err(|e|e.to_string())?;
    db.execute_batch("DETACH DATABASE saved").map_err(|e|format!("migration committed; detach failed, backup preserved: {e}"))?;
    drop(db);
    let reopened=open(path,NodeLocalKind::Lifecycle).map_err(|e|format!("migration committed; strict reopen failed, backup preserved: {e}"))?;
    let check:String=reopened.pragma_query_value(None,"integrity_check",|r|r.get(0)).map_err(|e|e.to_string())?;
    if check!="ok" { return Err("migrated database integrity check failed; backup preserved".into()); }
    Ok(())
}

pub const INTERRUPT_V3_DDL: &str = include_str!("node_interrupt_v3.sql");
pub const INTERRUPT_GENERAL_DDL: &str = r#"CREATE TABLE IF NOT EXISTS session_interrupt_operations (
 operation_id TEXT PRIMARY KEY NOT NULL,
 session_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 request_fingerprint TEXT NOT NULL,
 body_fingerprint TEXT NOT NULL,
 turn_id TEXT,
 state TEXT NOT NULL CHECK(state IN ('pending','dispatching','dispatched','unknown','terminal')),
 terminal_status TEXT CHECK(terminal_status IN ('cancelled','completed','failed')),
 CHECK((state='pending' AND turn_id IS NULL AND terminal_status IS NULL) OR (state IN ('dispatching','dispatched','unknown') AND turn_id IS NOT NULL AND terminal_status IS NULL) OR (state='terminal' AND turn_id IS NOT NULL AND terminal_status IS NOT NULL)),
 FOREIGN KEY(session_id,request_id) REFERENCES session_request_receipts(session_id,request_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS session_interrupt_claim ON session_interrupt_operations(session_id,request_id,turn_id) WHERE turn_id IS NOT NULL;
"#;

#[derive(Clone, Copy)]
pub enum NodeLocalKind {
    Lifecycle,
    Goals,
}

impl NodeLocalKind {
    fn application_id(self) -> i64 {
        match self {
            Self::Lifecycle => 0x50484c31,
            Self::Goals => 0x50484731,
        }
    }
    fn ddl(self) -> &'static str {
        match self {
            Self::Lifecycle => include_str!("node_lifecycle_v5.sql"),
            Self::Goals => include_str!("node_goals_v1.sql"),
        }
    }
    fn version(self) -> i64 {
        match self { Self::Lifecycle => 5, Self::Goals => 1 }
    }
}

fn objects(conn: &Connection) -> Result<Vec<(String, String, String, Option<String>)>, String> {
    let mut stmt = conn.prepare("SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

fn create_schema(
    tx: &rusqlite::Transaction<'_>,
    kind: NodeLocalKind,
    ddl: &str,
) -> Result<(), String> {
    tx.execute_batch(ddl)
        .map_err(|e| format!("create node schema: {e}"))?;
    tx.pragma_update(None, "application_id", kind.application_id())
        .map_err(|e| e.to_string())?;
    tx.pragma_update(None, "user_version", kind.version())
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Open a new or previously initialized Node-local database, validating its
/// identity, version, and schema before returning it. Existing unmarked files
/// are rejected, even if empty. No migration from legacy databases is implied.
/// The caller must provide a trusted private parent; path checks do not defend
/// against a malicious local process racing path replacement. A failed first
/// creation may leave an unmarked file; preserve and inspect it rather than
/// treating it as an automatically retryable or migrated database.
pub fn open(path: &Path, kind: NodeLocalKind) -> Result<Connection, String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder
            .create(parent)
            .map_err(|e| format!("create node store directory: {e}"))?;
    }
    // SQLite may read or replace sidecars during open, before schema validation.
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match std::fs::symlink_metadata(&sidecar) {
            Ok(metadata) => {
                if !metadata.file_type().is_file() {
                    return Err(format!(
                        "node store sidecar {suffix} must be a regular file"
                    ));
                }
                #[cfg(unix)]
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(format!("node store sidecar {suffix} must be private"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("inspect node store sidecar {suffix}: {e}")),
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let new_file = match options.open(path) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(format!("create node store: {e}")),
    };
    let metadata =
        std::fs::symlink_metadata(path).map_err(|e| format!("inspect node store: {e}"))?;
    if !metadata.file_type().is_file() {
        return Err("node store must be a regular file, not a symlink".into());
    }
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err("node store permissions must not grant group or other access".into());
    }
    let mut conn = Connection::open(path).map_err(|e| format!("open node store: {e}"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| e.to_string())?;
    let expected = Connection::open_in_memory().map_err(|e| e.to_string())?;
    expected
        .execute_batch(kind.ddl())
        .map_err(|e| format!("node schema definition: {e}"))?;
    let expected_objects = objects(&expected)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("node schema transaction: {e}"))?;
    let app: i64 = tx
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if new_file && app == 0 && version == 0 && objects(&tx)?.is_empty() {
        create_schema(&tx, kind, kind.ddl())?;
    } else if app != kind.application_id() || version != kind.version() {
        return Err(format!(
            "node store identity/version mismatch (application_id={app}, version={version}); legacy or unknown database requires explicit migration"
        ));
    }
    if objects(&tx)? != expected_objects {
        return Err("node store schema mismatch; refusing unknown or modified database".into());
    }
    tx.commit()
        .map_err(|e| format!("commit node schema: {e}"))?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_migration_preserves_v1_data_backup_and_honors_owner_lease() {
        let dir=tempfile::tempdir().unwrap(); let path=dir.path().join("lifecycle.sqlite"); let backup=dir.path().join("backup.sqlite");
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("node_lifecycle_v1.sql")).unwrap();
        conn.pragma_update(None,"application_id",NodeLocalKind::Lifecycle.application_id()).unwrap();
        conn.pragma_update(None,"user_version",1).unwrap();
        conn.execute("INSERT INTO session_lifecycle(session_id,updated_at) VALUES('s','today')",[]).unwrap();
        conn.execute("INSERT INTO session_turn_history(session_id,turn_json) VALUES('s','{}')",[]).unwrap();
        drop(conn);
        #[cfg(unix)] std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        let owner=lifecycle_lease(&path,false).unwrap();
        assert!(migrate_lifecycle_v1(&path,&backup).is_err());
        assert!(!backup.exists());
        drop(owner);
        let occupied=dir.path().join("occupied.sqlite");
        std::fs::write(&occupied,b"preserve this backup").unwrap();
        assert!(migrate_lifecycle_v1(&path,&occupied).is_err());
        assert_eq!(std::fs::read(&occupied).unwrap(),b"preserve this backup");
        assert_eq!(Connection::open(&path).unwrap().pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
        migrate_lifecycle_v1(&path,&backup).unwrap();
        let current=open(&path,NodeLocalKind::Lifecycle).unwrap();
        assert_eq!(current.query_row("SELECT count(*) FROM session_lifecycle",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(current.query_row("SELECT count(*) FROM session_turn_history",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(current.query_row("SELECT count(*) FROM session_request_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        let saved=Connection::open(&backup).unwrap();
        assert_eq!(saved.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(saved.query_row("SELECT count(*) FROM session_turn_history",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert!(migrate_lifecycle_v1(&path,&dir.path().join("another.sqlite")).is_err());
    }
    #[test]
    fn lifecycle_v1_is_rejected_without_implicit_migration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("node_lifecycle_v1.sql")).unwrap();
        conn.pragma_update(None, "application_id", NodeLocalKind::Lifecycle.application_id()).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        drop(conn);
        #[cfg(unix)] std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(open(&path, NodeLocalKind::Lifecycle).unwrap_err().contains("explicit migration"));
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 1);
    }
    #[cfg(unix)]
    #[test]
    fn node_files_are_private_and_symlinks_are_rejected() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        const CHILD: &str = "PHAROS_NODE_MODE_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new("sh")
                .arg("-c").arg("umask 000; exec \"$1\" --exact node_local::tests::node_files_are_private_and_symlinks_are_rejected --nocapture")
                .arg("node-mode-test").arg(std::env::current_exe().unwrap())
                .env(CHILD, "1").status().unwrap();
            assert!(status.success());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new-private/store.sqlite3");
        drop(open(&path, NodeLocalKind::Goals).unwrap());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let link = dir.path().join("link.sqlite3");
        symlink(&path, &link).unwrap();
        assert!(
            open(&link, NodeLocalKind::Goals)
                .unwrap_err()
                .contains("regular file")
        );
        assert!(
            open(path.parent().unwrap(), NodeLocalKind::Goals)
                .unwrap_err()
                .contains("regular file")
        );
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            symlink(&path, &name).unwrap();
            assert!(
                open(&path, NodeLocalKind::Goals)
                    .unwrap_err()
                    .contains("sidecar")
            );
            std::fs::remove_file(&name).unwrap();
            std::fs::write(&name, b"foreign").unwrap();
            std::fs::set_permissions(&name, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(
                open(&path, NodeLocalKind::Goals)
                    .unwrap_err()
                    .contains("sidecar")
            );
            std::fs::remove_file(&name).unwrap();
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            open(&path, NodeLocalKind::Goals)
                .unwrap_err()
                .contains("permissions")
        );
    }

    #[test]
    fn empty_foreign_and_partial_databases_are_rejected_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.db");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(open(&path, NodeLocalKind::Goals).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let path = dir.path().join("partial.db");
        drop(open(&path, NodeLocalKind::Goals).unwrap());
        let before = std::fs::read(&path).unwrap();
        assert!(open(&path, NodeLocalKind::Lifecycle).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("DROP TABLE session_todos").unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        assert!(
            open(&path, NodeLocalKind::Goals)
                .unwrap_err()
                .contains("schema mismatch")
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn failed_schema_creation_rolls_back_ddl_and_markers() {
        let mut conn = Connection::open_in_memory().unwrap();
        {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let broken = format!(
                "{}\nCREATE TABLE definitely_broken (",
                NodeLocalKind::Goals.ddl()
            );
            assert!(create_schema(&tx, NodeLocalKind::Goals, &broken).is_err());
        }
        assert!(objects(&conn).unwrap().is_empty());
        let app: i64 = conn
            .pragma_query_value(None, "application_id", |r| r.get(0))
            .unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!((app, version), (0, 0));
    }
}

#[cfg(test)]
mod interrupt_v3_migration_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn migration_lease_is_released_even_when_descriptor_is_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite");
        let exclusive = MigrationLease(lifecycle_lease(&path, true).unwrap());
        let inherited = exclusive.0.try_clone().unwrap();
        assert!(lifecycle_lease(&path, false).is_err());
        drop(exclusive);
        let shared = lifecycle_lease(&path, false).expect("closed migration must release its lock even if a descriptor was inherited");
        drop(shared);
        drop(inherited);
    }

    #[test]
    fn v4_migration_preserves_backup_and_creates_queue_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite");
        let backup = dir.path().join("backup.sqlite");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)] options.mode(0o600);
        drop(options.open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        db.execute_batch(include_str!("node_lifecycle_v4.sql")).unwrap();
        db.pragma_update(None,"application_id",NodeLocalKind::Lifecycle.application_id()).unwrap();
        db.pragma_update(None,"user_version",4).unwrap();
        db.execute("INSERT INTO claude_unsubmitted_sessions VALUES ('fixture')",[]).unwrap();
        drop(db);
        assert_eq!(prepare_lifecycle_upgrade(&dir.path().join("absent.sqlite"),&dir.path().join("absent-backup.sqlite")).unwrap(),"absent");
        assert_eq!(prepare_lifecycle_upgrade(&path,&backup).unwrap(),"migrated");
        let migrated = open(&path,NodeLocalKind::Lifecycle).unwrap();
        assert_eq!(migrated.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),5);
        assert_eq!(migrated.query_row("SELECT count(*) FROM claude_unsubmitted_sessions",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(migrated.query_row("SELECT count(*) FROM native_queue_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        let old_catalog = Connection::open_in_memory().unwrap();
        old_catalog.execute_batch(include_str!("node_lifecycle_v4.sql")).unwrap();
        assert_ne!(objects(&migrated).unwrap(),objects(&old_catalog).unwrap(), "v4 exact-catalog readers must reject v5");
        let saved=Connection::open_with_flags(&backup,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(saved.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),4);
        assert_eq!(saved.query_row("SELECT count(*) FROM claude_unsubmitted_sessions",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        drop(saved); drop(migrated);
        assert_eq!(prepare_lifecycle_upgrade(&path,&dir.path().join("unused.sqlite")).unwrap(),"current");
    }

    #[test]
    fn v3_migration_rejects_conflict_lease_and_drift_then_preserves_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite");
        let backup = dir.path().join("backup.sqlite");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        drop(options.open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        db.execute_batch(include_str!("node_lifecycle_v3.sql")).unwrap();
        db.pragma_update(None, "application_id", NodeLocalKind::Lifecycle.application_id()).unwrap();
        db.pragma_update(None, "user_version", 3).unwrap();
        db.execute("INSERT INTO session_request_receipts VALUES ('s','r','fingerprint','accepted',NULL)", []).unwrap();
        db.execute("INSERT INTO session_interrupt_operations(operation_id,session_id,request_id,request_fingerprint,body_fingerprint,state) VALUES ('op','s','r','fingerprint','body','pending')", []).unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();

        std::fs::write(&backup, b"existing backup").unwrap();
        assert!(migrate_lifecycle_v3(&path, &backup).is_err());
        assert_eq!(std::fs::read(&backup).unwrap(), b"existing backup");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let lease = lifecycle_lease(&path, false).unwrap();
        let lease_backup = dir.path().join("lease-backup.sqlite");
        assert!(migrate_lifecycle_v3(&path, &lease_backup).is_err());
        assert!(!lease_backup.exists());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(lease);

        let drift = dir.path().join("drift.sqlite");
        std::fs::copy(&path, &drift).unwrap();
        let db = Connection::open(&drift).unwrap();
        db.execute_batch("CREATE TABLE unexpected(x)").unwrap();
        drop(db);
        let drift_before = std::fs::read(&drift).unwrap();
        let drift_backup = dir.path().join("drift-backup.sqlite");
        assert!(migrate_lifecycle_v3(&drift, &drift_backup).is_err());
        assert_eq!(std::fs::read(&drift).unwrap(), drift_before);
        assert!(!drift_backup.exists());

        let good_backup = dir.path().join("good-backup.sqlite");
        migrate_lifecycle_v3(&path, &good_backup).unwrap();
        let current = open(&path, NodeLocalKind::Lifecycle).unwrap();
        let receipt: (String, String) = current.query_row("SELECT fingerprint,state FROM session_request_receipts WHERE session_id='s' AND request_id='r'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let interrupt: (String, String) = current.query_row("SELECT request_fingerprint,state FROM session_interrupt_operations WHERE operation_id='op'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let proofs: i64 = current.query_row("SELECT count(*) FROM claude_unsubmitted_sessions", [], |r| r.get(0)).unwrap();
        assert_eq!(receipt, ("fingerprint".into(), "accepted".into()));
        assert_eq!(interrupt, ("fingerprint".into(), "pending".into()));
        assert_eq!(proofs, 0);
        let saved = Connection::open_with_flags(&good_backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let version: i64 = saved.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        let saved_interrupt: String = saved.query_row("SELECT body_fingerprint FROM session_interrupt_operations WHERE operation_id='op'", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 3);
        assert_eq!(saved_interrupt, "body");
    }

    #[test]
    fn v2_backup_lease_and_drift_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.sqlite");
        let backup = dir.path().join("backup.sqlite");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        drop(options.open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        db.execute_batch(include_str!("node_lifecycle_v2.sql"))
            .unwrap();
        db.pragma_update(
            None,
            "application_id",
            NodeLocalKind::Lifecycle.application_id(),
        )
        .unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
        db.execute(
            "INSERT INTO session_request_receipts VALUES('s','r','f','accepted',NULL)",
            [],
        )
        .unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        assert!(open(&path, NodeLocalKind::Lifecycle).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let lease = lifecycle_lease(&path, false).unwrap();
        assert!(migrate_lifecycle_v2(&path, &backup).is_err());
        assert!(!backup.exists());
        drop(lease);
        migrate_lifecycle_v2(&path, &backup).unwrap();
        let current = open(&path, NodeLocalKind::Lifecycle).unwrap();
        let n:i64=current.query_row("SELECT count(*) FROM session_request_receipts WHERE session_id='s' AND request_id='r'",[],|r|r.get(0)).unwrap();
        assert_eq!(n, 1);
        assert!(backup.exists());
        let saved=Connection::open_with_flags(&backup,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let version:i64=saved.pragma_query_value(None,"user_version",|r|r.get(0)).unwrap();
        let saved_receipt:String=saved.query_row("SELECT fingerprint FROM session_request_receipts WHERE session_id='s' AND request_id='r'",[],|r|r.get(0)).unwrap();
        assert_eq!(version,2);assert_eq!(saved_receipt,"f");drop(saved);

        drop(current);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE unexpected(x)").unwrap();
        drop(db);
        assert!(open(&path, NodeLocalKind::Lifecycle).is_err());
        assert!(migrate_lifecycle_v2(&path, &dir.path().join("second.sqlite")).is_err());
    }
}
