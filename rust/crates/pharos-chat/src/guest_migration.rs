//! Offline collaboration migration. Caller must hold the host's exclusive maintenance lease.
use crate::{ChatError, SqliteChatStore};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    fs::{self, File, OpenOptions},
    path::Path,
};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use uuid::Uuid;
// Immutable historical templates: v1 and both observed v2 variants.
const HOSTED_V1_SCHEMA: &str = r#"CREATE TABLE hosted_tenant_metadata (tenant_id TEXT PRIMARY KEY NOT NULL) STRICT; CREATE TABLE hosted_actors (member_key TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, actor_id TEXT NOT NULL, owner_principal_id TEXT NOT NULL, membership_instance TEXT NOT NULL, session_ref TEXT) STRICT; CREATE TABLE hosted_message_authors (message_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_messages(id),member_key TEXT NOT NULL REFERENCES hosted_actors(member_key),session_ref TEXT) STRICT; CREATE TABLE hosted_roles (channel_id TEXT NOT NULL REFERENCES channels(id), member_key TEXT NOT NULL REFERENCES hosted_actors(member_key), role TEXT NOT NULL, PRIMARY KEY(channel_id,member_key)) STRICT; CREATE TABLE hosted_channel_owners (channel_id TEXT PRIMARY KEY NOT NULL REFERENCES channels(id), member_id TEXT NOT NULL) STRICT; CREATE TABLE hosted_tasks (thread_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_threads(id),channel_id TEXT NOT NULL REFERENCES channels(id),objective TEXT NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,result TEXT,review_policy TEXT NOT NULL) STRICT; CREATE TABLE hosted_grants (id TEXT NOT NULL,node_id TEXT NOT NULL,owner_principal TEXT NOT NULL,member_key TEXT NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),session_ref TEXT NOT NULL,project_ref TEXT,expires INTEGER NOT NULL,revision INTEGER NOT NULL,enabled INTEGER NOT NULL,PRIMARY KEY(node_id,id)) STRICT; CREATE TABLE hosted_attempts (operation_id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),channel_id TEXT NOT NULL REFERENCES channels(id),node_id TEXT NOT NULL,grant_id TEXT NOT NULL,grant_revision INTEGER NOT NULL,session_ref TEXT NOT NULL,project_ref TEXT,state TEXT NOT NULL,lease_epoch INTEGER NOT NULL,lease_expires INTEGER NOT NULL,result TEXT) STRICT; CREATE TABLE hosted_operations (actor TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,result_id TEXT NOT NULL,PRIMARY KEY(actor,key)) STRICT; CREATE TABLE hosted_reviews (id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),revision INTEGER NOT NULL,result_digest TEXT NOT NULL,actor TEXT NOT NULL,approved INTEGER NOT NULL) STRICT; CREATE TABLE hosted_outbox_cursors (channel_id TEXT NOT NULL REFERENCES channels(id), consumer_key TEXT NOT NULL, sequence INTEGER NOT NULL, PRIMARY KEY(channel_id,consumer_key)) STRICT; CREATE TABLE hosted_outbox (sequence INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT NOT NULL, event_kind TEXT NOT NULL, entity_id TEXT NOT NULL, origin_actor TEXT, created_at REAL NOT NULL, UNIQUE(event_kind,entity_id)) STRICT;"#;
const HUMAN_V2B_SCHEMA: &str = r#"CREATE TABLE hosted_cancel_reports (operation_id TEXT PRIMARY KEY NOT NULL REFERENCES hosted_attempts(operation_id), lease_epoch INTEGER NOT NULL, cancel_revision INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('unsupported','uncertain','not_authorized'))) STRICT; CREATE TABLE human_requests (id TEXT PRIMARY KEY NOT NULL, channel_id TEXT NOT NULL REFERENCES channels(id), thread_id TEXT NOT NULL REFERENCES chat_threads(id), creator TEXT NOT NULL, create_key TEXT NOT NULL, spec TEXT NOT NULL, source_kind TEXT NOT NULL, source_id TEXT NOT NULL, source_revision TEXT NOT NULL, source_hash TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(creator,create_key)) STRICT; CREATE TABLE human_decisions (id TEXT PRIMARY KEY NOT NULL, request_id TEXT NOT NULL REFERENCES human_requests(id), revision INTEGER NOT NULL, actor TEXT NOT NULL, key TEXT NOT NULL, answer TEXT NOT NULL, delivery TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(actor,key), UNIQUE(request_id,revision)) STRICT;"#;
type Result<T> = std::result::Result<T, ChatError>;
fn fail(s: &str) -> ChatError {
    ChatError::Store(s.into())
}
fn schema(c: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut q=c.prepare("SELECT type,name,coalesce(sql,'') FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name")?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
/// 1=v1, 2=original v2, 3=amended v2, 4=v3, 5=v4.
fn validate(c: &Connection, tenant: &str) -> Result<u8> {
    let app: i64 = c.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let tenants: Vec<String> = c
        .prepare("SELECT tenant_id FROM hosted_tenant_metadata")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if app != 0x50484348 || tenants != [tenant] {
        return Err(fail("foreign tenant database"));
    }
    let chat_meta: (u32, String) = c.query_row(
        "SELECT schema_version,contracts_version FROM chat_schema_meta WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if chat_meta
        != (
            pharos_store_schema::CHAT_SCHEMA_VERSION,
            pharos_store_schema::CHAT_CONTRACTS_VERSION.into(),
        )
    {
        return Err(fail("unsupported chat contracts"));
    }
    let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(fail("integrity check failed"));
    }
    if c.prepare("PRAGMA foreign_key_check")?
        .query([])?
        .next()?
        .is_some()
    {
        return Err(fail("foreign key check failed"));
    }
    let invalid:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM chat_messages m LEFT JOIN channels c ON c.id=m.channel_id LEFT JOIN chat_threads t ON t.id=m.thread_id AND t.channel_id=m.channel_id WHERE c.id IS NULL OR (m.thread_id IS NOT NULL AND t.id IS NULL) OR (m.reply_to_message_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM chat_messages p WHERE p.id=m.reply_to_message_id AND p.channel_id=m.channel_id AND p.thread_id IS m.thread_id))) OR EXISTS(SELECT 1 FROM chat_threads t LEFT JOIN channels c ON c.id=t.channel_id WHERE c.id IS NULL OR (t.root_message_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM chat_messages m WHERE m.id=t.root_message_id AND m.channel_id=t.channel_id AND m.thread_id IS NULL)))",[],|r|r.get(0))?;
    if invalid {
        return Err(fail("invalid chat provenance relationships"));
    }
    for variant in 1..=6 {
        if (variant == 1 && version != 1)
            || (variant == 2 && version != 2)
            || (variant == 3 && version != 2)
            || (variant == 4 && version != 3)
            || (variant == 5 && version != 4)
            || (variant == 6 && version != 5)
        {
            continue;
        }
        let mut expected = Connection::open_in_memory()?;
        pharos_store_schema::migrate_chat_v3(&mut expected)?;
        expected.execute_batch(HOSTED_V1_SCHEMA)?;
        if variant >= 2 {
            let ddl = if variant == 2 {
                HUMAN_V2B_SCHEMA.replace(
                    "'unsupported','uncertain','not_authorized'",
                    "'unsupported','uncertain'",
                )
            } else {
                HUMAN_V2B_SCHEMA.to_owned()
            };
            expected.execute_batch(&ddl)?
        }
        if variant >= 4 {
            expected.execute_batch(include_str!("guest_v3_schema.sql"))?;
            expected.execute_batch(include_str!("guest_v3_fair.sql"))?
        }
        if variant >= 5 {
            expected.execute_batch(crate::human_requests::V4_SCHEMA)?;
        }
        if variant >= 6 {
            expected.execute_batch(crate::store::HOSTED_V5_SCHEMA)?;
        }
        if schema(c)? == schema(&expected)? {
            return Ok(variant);
        }
    }
    Err(fail("unsupported collaboration schema"))
}
fn equal_tables(db: &Connection) -> Result<()> {
    let tables:Vec<String>=db.prepare("SELECT name FROM main.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?.query_map([],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let columns: i64 = db.query_row(
            "SELECT COUNT(*) FROM pragma_table_xinfo(?1) WHERE hidden != 1",
            [&table],
            |r| r.get(0),
        )?;
        if columns == 0 {
            return Err(fail("unsupported empty table"));
        }
        let group = (1..=columns)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        for (a, b) in [("main", "saved"), ("saved", "main")] {
            let sql = format!(
                "SELECT EXISTS(SELECT *,COUNT(*) FROM {a}.{quoted} GROUP BY {group} EXCEPT SELECT *,COUNT(*) FROM {b}.{quoted} GROUP BY {group})"
            );
            let different: bool = db.query_row(&sql, [], |r| r.get(0))?;
            if different {
                return Err(fail("backup content mismatch"));
            }
        }
    }
    let seq_diff:bool=db.query_row("SELECT EXISTS(SELECT name,seq FROM main.sqlite_sequence EXCEPT SELECT name,seq FROM saved.sqlite_sequence) OR EXISTS(SELECT name,seq FROM saved.sqlite_sequence EXCEPT SELECT name,seq FROM main.sqlite_sequence)",[],|r|r.get(0))?;
    if seq_diff {
        return Err(fail("backup sequence mismatch"));
    }
    Ok(())
}
#[cfg(unix)]
impl SqliteChatStore {
    /// Explicit offline v1/v2-to-v3 migration. Caller MUST hold the server's exclusive maintenance lease.
    /// Backup is create-new, private, verified, fsynced and retained on all later failures.
    pub fn migrate_tenant_to_v3(path: &Path, tenant: &str, backup: &Path) -> Result<()> {
        migrate_inner(path, tenant, backup, || {})
    }
}
#[cfg(unix)]
fn migrate_inner(
    path: &Path,
    tenant: &str,
    backup: &Path,
    before_commit: impl FnOnce(),
) -> Result<()> {
    if !path.is_absolute() || !backup.is_absolute() || path == backup || tenant.is_empty() {
        return Err(fail("invalid migration paths"));
    }
    let meta = fs::symlink_metadata(path).map_err(|e| fail(&e.to_string()))?;
    if !meta.file_type().is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid database permissions"));
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Ok(m) if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 => {
                return Err(fail("invalid database sidecar"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(fail(&e.to_string())),
        }
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let variant = validate(&db, tenant)?;
    if variant >= 4 {
        return Err(fail("already migrated"));
    }
    let parent = backup
        .parent()
        .ok_or_else(|| fail("invalid backup parent"))?;
    let parent_meta = fs::symlink_metadata(parent).map_err(|e| fail(&e.to_string()))?;
    if !parent_meta.file_type().is_dir() || parent_meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid backup parent permissions"));
    }
    let backup_str = backup.to_str().ok_or_else(|| fail("invalid backup path"))?;
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(backup)
        .map_err(|e| fail(&e.to_string()))?;
    created.sync_all().map_err(|e| fail(&e.to_string()))?;
    drop(created);
    db.execute("VACUUM INTO ?1", [backup_str])?;
    File::open(backup)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    let saved = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if validate(&saved, tenant)? != variant {
        return Err(fail("backup schema mismatch"));
    }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [backup_str])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if validate(&tx, tenant)? != variant {
        return Err(fail("source changed before migration"));
    }
    equal_tables(&tx)?;
    if variant == 1 {
        tx.execute_batch(HUMAN_V2B_SCHEMA)?
    } else if variant == 2 {
        tx.execute_batch("ALTER TABLE hosted_cancel_reports RENAME TO hosted_cancel_reports_old;")?;
        let create = HUMAN_V2B_SCHEMA
            .split(';')
            .next()
            .ok_or_else(|| fail("invalid schema"))?;
        tx.execute_batch(create)?;
        tx.execute_batch("INSERT INTO hosted_cancel_reports SELECT * FROM hosted_cancel_reports_old; DROP TABLE hosted_cancel_reports_old;")?;
    }
    tx.execute_batch(crate::guest_channel::SCHEMA)?;
    tx.execute_batch(crate::guest_discovery_fair::SCHEMA)?;
    let migration_id = Uuid::new_v4().to_string();
    tx.execute("INSERT INTO guest_provenance(channel_id,kind,object_id,origin,migration_id) SELECT channel_id,'thread',id,'legacy_migration',?1 FROM chat_threads ORDER BY channel_id,id",[&migration_id])?;
    tx.execute("INSERT INTO guest_provenance(channel_id,kind,object_id,origin,migration_id) SELECT channel_id,'message',id,'legacy_migration',?1 FROM chat_messages ORDER BY channel_id,id",[&migration_id])?;
    tx.pragma_update(None, "user_version", 3_i64)?;
    if validate(&tx, tenant)? != 4 {
        return Err(fail("migration validation failed"));
    }
    before_commit();
    tx.commit()?;
    db.execute("DETACH DATABASE saved", [])?;
    Ok(())
}

#[cfg(unix)]
impl SqliteChatStore {
    /// Explicit offline v3-to-v4 migration; caller holds the exclusive maintenance lease.
    pub fn migrate_tenant_v3_to_v4(path: &Path, tenant: &str, backup: &Path) -> Result<()> {
        migrate_v4_inner(path, tenant, backup, || {})
    }
}
#[cfg(unix)]
fn migrate_v4_inner(
    path: &Path,
    tenant: &str,
    backup: &Path,
    before_commit: impl FnOnce(),
) -> Result<()> {
    if !path.is_absolute() || !backup.is_absolute() || path == backup || tenant.is_empty() {
        return Err(fail("invalid migration paths"));
    }
    let meta = fs::symlink_metadata(path).map_err(|e| fail(&e.to_string()))?;
    if !meta.file_type().is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid database permissions"));
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Ok(m) if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 => {
                return Err(fail("invalid database sidecar"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(fail(&e.to_string())),
        }
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let variant = validate(&db, tenant)?;
    if variant != 4 {
        return Err(fail("expected exact v3 source"));
    }
    let parent = backup
        .parent()
        .ok_or_else(|| fail("invalid backup parent"))?;
    let parent_meta = fs::symlink_metadata(parent).map_err(|e| fail(&e.to_string()))?;
    if !parent_meta.file_type().is_dir() || parent_meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid backup parent permissions"));
    }
    let backup_str = backup.to_str().ok_or_else(|| fail("invalid backup path"))?;
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(backup)
        .map_err(|e| fail(&e.to_string()))?;
    created.sync_all().map_err(|e| fail(&e.to_string()))?;
    drop(created);
    db.execute("VACUUM INTO ?1", [backup_str])?;
    File::open(backup)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    let saved = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if validate(&saved, tenant)? != variant {
        return Err(fail("backup schema mismatch"));
    }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [backup_str])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if validate(&tx, tenant)? != variant {
        return Err(fail("source changed before migration"));
    }
    equal_tables(&tx)?;
    tx.execute_batch(crate::human_requests::V4_SCHEMA)?;
    tx.pragma_update(None, "user_version", 4_i64)?;
    if validate(&tx, tenant)? != 5 {
        return Err(fail("migration validation failed"));
    }
    before_commit();
    tx.commit()?;
    db.execute("DETACH DATABASE saved", [])?;
    Ok(())
}

#[cfg(unix)]
impl SqliteChatStore {
    /// Explicit offline v4-to-v5 migration. Caller holds the exclusive maintenance lease.
    pub fn migrate_tenant_v4_to_v5(path: &Path, tenant: &str, backup: &Path) -> Result<()> {
        migrate_v5_inner(path, tenant, backup, || {})
    }
}
#[cfg(unix)]
fn migrate_v5_inner(
    path: &Path,
    tenant: &str,
    backup: &Path,
    before_commit: impl FnOnce(),
) -> Result<()> {
    if !path.is_absolute() || !backup.is_absolute() || path == backup || tenant.is_empty() {
        return Err(fail("invalid migration paths"));
    }
    let meta = fs::symlink_metadata(path).map_err(|e| fail(&e.to_string()))?;
    if !meta.file_type().is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid database permissions"));
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Ok(m) if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 => {
                return Err(fail("invalid database sidecar"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(fail(&e.to_string())),
        }
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let variant = validate(&db, tenant)?;
    if variant != 5 {
        return Err(fail("expected exact v4 source"));
    }
    let parent = backup
        .parent()
        .ok_or_else(|| fail("invalid backup parent"))?;
    let parent_meta = fs::symlink_metadata(parent).map_err(|e| fail(&e.to_string()))?;
    if !parent_meta.file_type().is_dir() || parent_meta.permissions().mode() & 0o077 != 0 {
        return Err(fail("invalid backup parent permissions"));
    }
    let backup_str = backup.to_str().ok_or_else(|| fail("invalid backup path"))?;
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(backup)
        .map_err(|e| fail(&e.to_string()))?;
    created.sync_all().map_err(|e| fail(&e.to_string()))?;
    drop(created);
    db.execute("VACUUM INTO ?1", [backup_str])?;
    File::open(backup)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| fail(&e.to_string()))?;
    let saved = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if validate(&saved, tenant)? != variant {
        return Err(fail("backup schema mismatch"));
    }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [backup_str])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if validate(&tx, tenant)? != variant {
        return Err(fail("source changed before migration"));
    }
    equal_tables(&tx)?;
    tx.execute_batch(crate::store::HOSTED_V5_SCHEMA)?;
    tx.pragma_update(None, "user_version", 5_i64)?;
    if validate(&tx, tenant)? != 6 {
        return Err(fail("migration validation failed"));
    }
    before_commit();
    tx.commit()?;
    db.execute("DETACH DATABASE saved", [])?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::OpenOptionsExt;
    fn fixture(path: &Path, variant: u8) {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        let mut c = Connection::open(path).unwrap();
        pharos_store_schema::migrate_chat_v3(&mut c).unwrap();
        c.pragma_update(None, "application_id", 0x50484348_i64)
            .unwrap();
        c.pragma_update(
            None,
            "user_version",
            if variant == 1 { 1_i64 } else { 2_i64 },
        )
        .unwrap();
        c.execute_batch(HOSTED_V1_SCHEMA).unwrap();
        if variant > 1 {
            let ddl = if variant == 2 {
                HUMAN_V2B_SCHEMA.replace(
                    "'unsupported','uncertain','not_authorized'",
                    "'unsupported','uncertain'",
                )
            } else {
                HUMAN_V2B_SCHEMA.to_owned()
            };
            c.execute_batch(&ddl).unwrap()
        }
        c.execute("INSERT INTO hosted_tenant_metadata VALUES ('tenant')", [])
            .unwrap();
        c.execute(
            "INSERT INTO channels VALUES ('channel','Preserved',1,0)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO chat_threads (id,channel_id,title,created_at,updated_at) VALUES ('thread','channel','Old',1,1)",[]).unwrap();
        c.execute("INSERT INTO chat_messages (id,channel_id,thread_id,author_nick,text,ts) VALUES ('message','channel','thread','Human','History',1)",[]).unwrap();
    }
    #[test]
    fn v1_and_both_v2_schemas_preserve_baseline_and_backup() {
        for variant in 1..=3 {
            let dir = tempfile::tempdir().unwrap();
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let path = dir.path().join("db");
            let backup = dir.path().join("backup");
            fixture(&path, variant);
            SqliteChatStore::migrate_tenant_to_v3(&path, "tenant", &backup).unwrap();
            let c = Connection::open(&path).unwrap();
            assert_eq!(validate(&c, "tenant").unwrap(), 4);
            let rows: Vec<(String, String)> = c
                .prepare("SELECT origin,object_id FROM guest_provenance ORDER BY sequence")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    ("legacy_migration".into(), "thread".into()),
                    ("legacy_migration".into(), "message".into())
                ]
            );
            let backup_db = Connection::open(&backup).unwrap();
            assert_eq!(validate(&backup_db, "tenant").unwrap(), variant);
            let text: String = backup_db
                .query_row(
                    "SELECT text FROM chat_messages WHERE id='message'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(text, "History");
            assert!(SqliteChatStore::migrate_tenant_to_v3(&path, "tenant", &backup).is_err());
        }
    }
    #[test]
    fn crash_worker() {
        let Ok(path) = std::env::var("PHAROS_GUEST_CRASH_DB") else {
            return;
        };
        let backup = std::env::var("PHAROS_GUEST_CRASH_BACKUP").unwrap();
        let _ = migrate_inner(Path::new(&path), "tenant", Path::new(&backup), || {
            std::process::exit(73)
        });
        panic!("crash hook did not execute")
    }
    #[test]
    fn interrupted_transaction_and_backup_restore_keep_v2() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("db");
        let backup = dir.path().join("backup");
        fixture(&path, 3);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "guest_migration::tests::crash_worker",
                "--nocapture",
            ])
            .env("PHAROS_GUEST_CRASH_DB", &path)
            .env("PHAROS_GUEST_CRASH_BACKUP", &backup)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73));
        let db = Connection::open(&path).unwrap();
        assert_eq!(validate(&db, "tenant").unwrap(), 3);
        drop(db);
        let saved = Connection::open(&backup).unwrap();
        assert_eq!(validate(&saved, "tenant").unwrap(), 3);
        let restored = dir.path().join("restored");
        saved
            .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
            .unwrap();
        drop(saved);
        std::fs::set_permissions(&restored, std::fs::Permissions::from_mode(0o600)).unwrap();
        let restored = Connection::open(&restored).unwrap();
        assert_eq!(validate(&restored, "tenant").unwrap(), 3);
        let text: String = restored
            .query_row(
                "SELECT text FROM chat_messages WHERE id='message'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, "History");
    }
    #[test]
    fn v4_to_v5_preserves_grants_without_desktop_authority() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("chat.sqlite3");
        let store = SqliteChatStore::initialize_tenant(&path, "tenant").unwrap();
        let owner = crate::ChatActor {
            kind: crate::ChatActorKind::User,
            actor_id: "owner".into(),
            owner_principal_id: "owner".into(),
            membership_instance: "membership".into(),
            session_ref: None,
        };
        let channel = store
            .hosted_create_channel(&owner, "channel", "test")
            .unwrap();
        let grant = crate::HostedGrant {
            id: "grant".into(),
            node_id: "node".into(),
            owner_principal: "owner".into(),
            member_key: owner.member_key(),
            channel_id: channel.channel_id,
            session_ref: "session".into(),
            project_ref: None,
            allowed_operations: vec!["session.send".into()],
            expires: i64::MAX,
            revision: 1,
            enabled: true,
        };
        store.hosted_publish_grant(&owner, &grant).unwrap();
        drop(store);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("DROP TABLE hosted_grant_desktop; PRAGMA user_version=4;")
            .unwrap();
        drop(db);
        let backup = dir.path().join("backup.sqlite3");
        SqliteChatStore::migrate_tenant_v4_to_v5(&path, "tenant", &backup).unwrap();
        let db = Connection::open(&path).unwrap();
        assert_eq!(validate(&db, "tenant").unwrap(), 6);
        let rows: i64 = db
            .query_row("SELECT count(*) FROM hosted_grant_desktop", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0);
        let saved = Connection::open(&backup).unwrap();
        assert_eq!(validate(&saved, "tenant").unwrap(), 5);
        drop(db);
        let store = SqliteChatStore::open_tenant(&path, "tenant").unwrap();
        assert_eq!(
            store
                .hosted_grant("node", "grant")
                .unwrap()
                .allowed_operations,
            ["session.send"]
        );
        let mut upgraded = grant;
        upgraded.allowed_operations.push("desktop.control".into());
        assert!(store.hosted_publish_grant(&owner, &upgraded).is_err());
        upgraded.revision += 1;
        store.hosted_publish_grant(&owner, &upgraded).unwrap();
        assert_eq!(
            store
                .hosted_grant("node", "grant")
                .unwrap()
                .allowed_operations,
            ["session.send", "desktop.control"]
        );
    }

    #[test]
    fn v3_to_v4_backup_preserves_data_and_rejects_unknown_schema() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("db");
        let v2_backup = dir.path().join("v2-backup");
        let v3_backup = dir.path().join("v3-backup");
        fixture(&path, 3);
        SqliteChatStore::migrate_tenant_to_v3(&path, "tenant", &v2_backup).unwrap();
        let before = Connection::open(&path).unwrap();
        assert_eq!(validate(&before, "tenant").unwrap(), 4);
        let owner = crate::ChatActor {
            kind: crate::ChatActorKind::User,
            actor_id: "owner".into(),
            owner_principal_id: "owner".into(),
            membership_instance: "m1".into(),
            session_ref: None,
        };
        let member = owner.member_key();
        before
            .execute(
                "INSERT INTO hosted_actors VALUES(?1,'user','owner','owner','m1',NULL)",
                [&member],
            )
            .unwrap();
        before.execute("INSERT INTO channel_memberships VALUES('membership','channel',?1,'Owner','human',0)",[&member]).unwrap();
        before
            .execute(
                "INSERT INTO hosted_roles VALUES('channel',?1,'owner')",
                [&member],
            )
            .unwrap();
        before.execute("INSERT INTO human_requests VALUES('old','channel','thread',?1,'key','{}','product_feedback_evidence','thread','1','hash',2,'answered',1)", [&member]).unwrap();
        before.execute("INSERT INTO human_requests VALUES('old-pending','channel','thread',?1,'key2','{}','product_feedback_evidence','thread','1','hash2',1,'pending',1)", [&member]).unwrap();
        before.execute("INSERT INTO human_decisions VALUES('old-decision','old',1,?1,'decision','{}','pending',1)", [&member]).unwrap();
        drop(before);
        SqliteChatStore::migrate_tenant_v3_to_v4(&path, "tenant", &v3_backup).unwrap();
        let after = Connection::open(&path).unwrap();
        assert_eq!(validate(&after, "tenant").unwrap(), 5);
        let text: String = after
            .query_row(
                "SELECT text FROM chat_messages WHERE id='message'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, "History");
        let initiator: (Option<String>, Option<String>) = after.query_row("SELECT initiator_principal_id,initiator_membership_id FROM human_requests WHERE id='old'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(initiator, (None, None));
        drop(after);
        let saved = Connection::open(&v3_backup).unwrap();
        assert_eq!(validate(&saved, "tenant").unwrap(), 4);
        let restored = dir.path().join("restored");
        saved
            .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
            .unwrap();
        drop(saved);
        std::fs::set_permissions(&restored, std::fs::Permissions::from_mode(0o600)).unwrap();
        let restored = Connection::open(&restored).unwrap();
        assert_eq!(validate(&restored, "tenant").unwrap(), 4);
        restored
            .execute_batch("CREATE TABLE unknown_extra(x TEXT)")
            .unwrap();
        drop(restored);
        assert!(
            SqliteChatStore::migrate_tenant_v3_to_v4(
                &dir.path().join("restored"),
                "tenant",
                &dir.path().join("unknown-backup")
            )
            .is_err()
        );
        let opened = SqliteChatStore::open_tenant(&path, "tenant").unwrap();
        let source = crate::human_requests::Source {
            kind: "product_feedback_evidence".into(),
            id: "thread".into(),
            revision: "1".into(),
            hash: "hash".into(),
        };
        assert!(
            !opened
                .human_evidence_decision_authorized(&owner, "channel", "old", &source)
                .unwrap()
        );
        drop(opened);
    }
}

// Offline tenant migration requires a durably synced backup directory. Windows
// Node does not host this database, and the equivalent directory durability
// contract has not been established there. Fail closed rather than report a
// migration as safely backed up without that guarantee.
#[cfg(windows)]
impl SqliteChatStore {
    pub fn migrate_tenant_to_v3(_: &Path, _: &str, _: &Path) -> Result<()> {
        Err(fail("offline tenant migration is unsupported on Windows"))
    }
    pub fn migrate_tenant_v3_to_v4(_: &Path, _: &str, _: &Path) -> Result<()> {
        Err(fail("offline tenant migration is unsupported on Windows"))
    }
    pub fn migrate_tenant_v4_to_v5(_: &Path, _: &str, _: &Path) -> Result<()> {
        Err(fail("offline tenant migration is unsupported on Windows"))
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn offline_migrations_fail_before_touching_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.sqlite");
        let backup = dir.path().join("backup.sqlite");
        for migrate in [
            SqliteChatStore::migrate_tenant_to_v3,
            SqliteChatStore::migrate_tenant_v3_to_v4,
            SqliteChatStore::migrate_tenant_v4_to_v5,
        ] {
            assert!(migrate(&source, "tenant", &backup).is_err());
            assert!(!source.exists());
            assert!(!backup.exists());
        }
    }
}
