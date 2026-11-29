//! Explicit offline Coordinator v2 -> v3 migration. Never runs on open.
use super::{schema_objects, Coordinator, SCHEMA};
use crate::{maintenance::ExclusiveMaintenanceLease, Error, Result, TenantRuntime};
use rusqlite::{Connection, TransactionBehavior};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const LEGACY_SCHEMA: &str = "CREATE TABLE sa_meta(version INTEGER NOT NULL);\
 CREATE TABLE sa_channel(channel TEXT PRIMARY KEY, epoch INTEGER NOT NULL DEFAULT 0, active_run TEXT);\
 CREATE TABLE sa_run(id TEXT PRIMARY KEY, channel TEXT NOT NULL, principal TEXT NOT NULL, member_instance TEXT NOT NULL, model_ref TEXT NOT NULL, agent TEXT NOT NULL, status TEXT NOT NULL, steps INTEGER NOT NULL DEFAULT 0, tools INTEGER NOT NULL DEFAULT 0, max_steps INTEGER NOT NULL, max_tools INTEGER NOT NULL, deadline_ms INTEGER, budget_ms INTEGER, checkpoint TEXT NOT NULL DEFAULT '');\
 CREATE TABLE sa_message(seq INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL);\
 CREATE TABLE sa_tool(operation TEXT PRIMARY KEY, run TEXT NOT NULL, call_id TEXT NOT NULL, name TEXT NOT NULL, arguments TEXT NOT NULL, state TEXT NOT NULL, receipt TEXT, UNIQUE(run,call_id));\
 CREATE TABLE sa_inbox(id TEXT PRIMARY KEY, channel TEXT NOT NULL, body TEXT NOT NULL, run TEXT NOT NULL);\
 CREATE TABLE sa_note(channel TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, source TEXT NOT NULL, PRIMARY KEY(channel,id));\
 CREATE TABLE sa_delivery(subscription TEXT NOT NULL, delivery TEXT NOT NULL, digest TEXT NOT NULL, run TEXT NOT NULL, event TEXT NOT NULL, PRIMARY KEY(subscription,delivery), UNIQUE(subscription,digest));";

fn exact_v2(db: &Connection) -> Result<()> {
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(LEGACY_SCHEMA)?;
    if schema_objects(db)? != schema_objects(&expected)? {
        return Err(Error::UnsupportedDatabase);
    }
    let mut q = db.prepare("SELECT version FROM sa_meta")?;
    let versions = q
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if versions != [2] {
        return Err(Error::UnsupportedDatabase);
    }
    let check: String = db.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if check != "ok" {
        return Err(Error::UnsupportedDatabase);
    }
    Ok(())
}

/// Snapshot and source must agree on every table, not only Coordinator rows:
/// the backing database also contains other tenant data.
fn matches_snapshot(db: &Connection) -> Result<bool> {
    let schema_diff: bool = db.query_row("SELECT EXISTS(SELECT type,name,tbl_name,sql FROM main.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM saved.sqlite_master) OR EXISTS(SELECT type,name,tbl_name,sql FROM saved.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM main.sqlite_master)", [], |r| r.get(0))?;
    if schema_diff {
        return Ok(false);
    }
    let mut stmt = db.prepare("SELECT name FROM main.sqlite_master WHERE type='table' AND (name NOT LIKE 'sqlite_%' OR name='sqlite_sequence') ORDER BY name")?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let sql = format!("SELECT (SELECT count(*) FROM main.{quoted}) != (SELECT count(*) FROM saved.{quoted}) OR EXISTS(SELECT * FROM main.{quoted} EXCEPT SELECT * FROM saved.{quoted}) OR EXISTS(SELECT * FROM saved.{quoted} EXCEPT SELECT * FROM main.{quoted})");
        if db.query_row(&sql, [], |r| r.get::<_, bool>(0))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The lease must already be held for this same server root. The operator must
/// separately stop older binaries, which cannot participate in the lease.
/// A new private backup is retained even if a later check or transaction fails.
pub fn migrate_v2(
    runtime: &TenantRuntime,
    backup: &Path,
    lease: &ExclusiveMaintenanceLease,
) -> Result<()> {
    migrate_v2_inner(runtime, backup, lease, || {})
}

fn migrate_v2_inner(
    runtime: &TenantRuntime,
    backup: &Path,
    lease: &ExclusiveMaintenanceLease,
    after_upgrade: impl FnOnce(),
) -> Result<()> {
    if !lease.valid_for(runtime) || !backup.is_absolute() {
        return Err(Error::InvalidPath);
    }
    let parent = backup.parent().ok_or(Error::InvalidPath)?;
    crate::directory(parent)?;
    let mut db = runtime.open_database()?;
    exact_v2(&db)?;
    let backup_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(backup)?;
    backup_file.sync_all()?;
    if !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    let backup_str = backup.to_str().ok_or(Error::InvalidPath)?;
    db.execute("VACUUM INTO ?1", [backup_str])?;
    File::open(backup)?.sync_all()?;
    File::open(parent)?.sync_all()?;
    let saved = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    exact_v2(&saved)?;
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [backup_str])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    exact_v2(&tx)?;
    if !matches_snapshot(&tx)? {
        return Err(Error::Conflict);
    }
    tx.execute_batch("CREATE TABLE sa_direct(run TEXT PRIMARY KEY, channel TEXT NOT NULL, agent TEXT NOT NULL, owner TEXT NOT NULL, member_instance TEXT NOT NULL, request_id TEXT NOT NULL, body TEXT NOT NULL, consent TEXT NOT NULL, UNIQUE(channel,agent,owner,member_instance,request_id)); CREATE TABLE sa_direct_message(id INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL, UNIQUE(run,role)); UPDATE sa_meta SET version=3 WHERE version=2;")?;
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(SCHEMA)?;
    if schema_objects(&tx)? != schema_objects(&expected)? || !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    let check: String = tx.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if check != "ok" {
        return Err(Error::UnsupportedDatabase);
    }
    after_upgrade();
    tx.commit()?;
    db.execute_batch("DETACH DATABASE saved")?;
    drop(db);
    if !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    drop(Coordinator::open(runtime)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        maintenance::{ExclusiveMaintenanceLease, HostLease},
        TenantCatalog, TenantId,
    };
    use std::{fs, os::unix::fs::DirBuilderExt};
    fn fixture() -> (std::path::PathBuf, TenantRuntime) {
        let root =
            std::env::temp_dir().join(format!("coordinator-migrate-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let catalog = TenantCatalog::initialize(root.join("catalog")).unwrap();
        let runtime = catalog
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let db = runtime.open_database().unwrap();
        db.execute_batch(LEGACY_SCHEMA).unwrap();
        db.execute_batch("INSERT INTO sa_meta VALUES(2); INSERT INTO sa_channel(channel) VALUES('channel'); INSERT INTO sa_run(id,channel,principal,member_instance,model_ref,agent,status,max_steps,max_tools) VALUES('run','channel','principal','member','model','agent','ready',3,3); INSERT INTO sa_message(run,kind,body) VALUES('run','user','old-history'); INSERT INTO sa_inbox VALUES('wake','channel','objective','run'); INSERT INTO sa_tool VALUES('op','run','call','tool','{}','unknown',NULL); INSERT INTO sa_note VALUES('channel','note','private-note','source'); INSERT INTO sa_delivery VALUES('sub','delivery','digest','run','event'); CREATE TABLE other_tenant_data(value TEXT); INSERT INTO other_tenant_data VALUES('preserve');").unwrap();
        drop(db);
        (root, runtime)
    }
    #[test]
    fn migration_preserves_entire_snapshot_and_reopens_v3() {
        let (root, runtime) = fixture();
        let shared = HostLease::acquire(&root).unwrap();
        assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
        drop(shared);
        // A concurrent spawn may briefly inherit this file description before
        // exec closes CLOEXEC descriptors. Wait only in the test; production
        // acquisition remains strictly nonblocking.
        let exclusive = (0..1000)
            .find_map(|_| match ExclusiveMaintenanceLease::acquire(&root) {
                Ok(lease) => Some(lease),
                Err(crate::Error::Conflict) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    None
                }
                Err(error) => panic!("unexpected lease error: {error:?}"),
            })
            .expect("exclusive lease remained unavailable after shared lease dropped");
        assert!(HostLease::acquire(&root).is_err());
        let backup = root.join("backup.sqlite3");
        migrate_v2(&runtime, &backup, &exclusive).unwrap();
        let db = runtime.open_database().unwrap();
        assert_eq!(
            db.query_row("SELECT version FROM sa_meta", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            db.query_row("SELECT body FROM sa_message", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "old-history"
        );
        assert_eq!(
            db.query_row("SELECT value FROM other_tenant_data", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "preserve"
        );
        assert_eq!(
            db.query_row("SELECT state FROM sa_tool", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "unknown"
        );
        drop(db);
        drop(Coordinator::open(&runtime).unwrap());
        let saved =
            Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        exact_v2(&saved).unwrap();
        assert_eq!(
            saved
                .query_row("SELECT value FROM other_tenant_data", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "preserve"
        );
        drop(saved);
        assert!(migrate_v2(&runtime, &backup, &exclusive).is_err());
        drop(exclusive);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn migration_rejects_modified_schema_and_foreign_lease_without_change() {
        let (root, runtime) = fixture();
        let (other, _) = fixture();
        let wrong = ExclusiveMaintenanceLease::acquire(&other).unwrap();
        assert!(migrate_v2(&runtime, &root.join("foreign.sqlite"), &wrong).is_err());
        assert!(!root.join("foreign.sqlite").exists());
        drop(wrong);
        let db = runtime.open_database().unwrap();
        db.execute_batch("ALTER TABLE sa_note ADD COLUMN unexpected TEXT;")
            .unwrap();
        drop(db);
        let lease = ExclusiveMaintenanceLease::acquire(&root).unwrap();
        assert!(migrate_v2(&runtime, &root.join("rejected.sqlite"), &lease).is_err());
        let db = runtime.open_database().unwrap();
        assert_eq!(
            db.query_row("SELECT version FROM sa_meta", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            db.query_row("SELECT body FROM sa_message", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "old-history"
        );
        drop(db);
        drop(lease);
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other).unwrap();
    }
    /// Spawned only by the crash regression; normal suite runs return directly.
    #[test]
    fn migration_crash_child() {
        let Some(root) = std::env::var_os("PHAROS_MIGRATION_CRASH_FIXTURE") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let catalog = TenantCatalog::open(root.join("catalog")).unwrap();
        let runtime = catalog
            .resolve(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let lease = ExclusiveMaintenanceLease::acquire(&root).unwrap();
        let _ = migrate_v2_inner(&runtime, &root.join("crash-backup.sqlite"), &lease, || {
            std::process::exit(73)
        });
        panic!("crash point was not reached");
    }
    #[test]
    fn migration_crash_rolls_back_and_backup_restores_on_fixture() {
        let (root, runtime) = fixture();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "superagent::migration::tests::migration_crash_child",
                "--nocapture",
            ])
            .env("PHAROS_MIGRATION_CRASH_FIXTURE", &root)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(73));
        let lease = ExclusiveMaintenanceLease::acquire(&root).unwrap();
        let db = runtime.open_database().unwrap();
        exact_v2(&db).unwrap();
        assert_eq!(
            db.query_row("SELECT body FROM sa_message", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "old-history"
        );
        drop(db);
        let backup = root.join("crash-backup.sqlite");
        let saved =
            Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        exact_v2(&saved).unwrap();
        let restored = root.join("restored-copy.sqlite");
        saved
            .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
            .unwrap();
        drop(saved);
        let restored_db =
            Connection::open_with_flags(&restored, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        exact_v2(&restored_db).unwrap();
        assert_eq!(
            restored_db
                .query_row("SELECT value FROM other_tenant_data", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "preserve"
        );
        drop(restored_db);
        drop(lease);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn migration_snapshot_includes_committed_wal_rows() {
        let (root, runtime) = fixture();
        let writer = runtime.open_database().unwrap();
        let mode: String = writer
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert!(mode.eq_ignore_ascii_case("delete") || mode.eq_ignore_ascii_case("wal"));
        let mode: String = writer
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        writer.execute_batch("PRAGMA wal_autocheckpoint=0; INSERT INTO other_tenant_data VALUES('wal-committed');").unwrap();
        let lease = ExclusiveMaintenanceLease::acquire(&root).unwrap();
        let backup = root.join("wal-backup.sqlite");
        migrate_v2(&runtime, &backup, &lease).unwrap();
        let saved =
            Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        assert_eq!(
            saved
                .query_row(
                    "SELECT count(*) FROM other_tenant_data WHERE value='wal-committed'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let migrated = runtime.open_database().unwrap();
        assert_eq!(
            migrated
                .query_row(
                    "SELECT count(*) FROM other_tenant_data WHERE value='wal-committed'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        drop(migrated);
        drop(saved);
        drop(writer);
        drop(lease);
        fs::remove_dir_all(root).unwrap();
    }
}
