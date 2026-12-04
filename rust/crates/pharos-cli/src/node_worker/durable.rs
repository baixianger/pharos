//! Windows-only durable state for the two outbound worker state machines.
//! SQLite WAL/FULL commits precede external effects; the directory and database
//! handles remain pinned for the lifetime of the journal.
use std::{fs, path::Path, sync::Mutex};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

const APP_ID: i64 = 0x5048574a;
const VERSION: i64 = 1;
const META: &str = "CREATE TABLE metadata (scope TEXT NOT NULL)";
const SCHEMA: &str = "CREATE TABLE records (id TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL)";

pub(super) struct Journal {
    db: Mutex<Connection>,
    directory: pharos_platform::PrivateDirectory,
    lock: fs::File,
    database: fs::File,
    name: String,
    poisoned: std::sync::atomic::AtomicBool,
}
impl Journal {
    pub(super) fn open(path: &Path, name: &str, lock_name: &str, legacy_prefix: Option<&str>, scope: &str) -> Result<Self, &'static str> {
        if rusqlite::version_number() < 3_051_003 { return Err("SQLite version lacks WAL reset fix"); }
        let directory = pharos_platform::PrivateDirectory::open(path).map_err(|_| "insecure journal directory")?;
        // An existing operational lock identifies a previously initialized or
        // interrupted journal. It is not an independent anti-deletion marker.
        let known = match directory.open_file(lock_name, false) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => return Err("journal lock unavailable"),
        };
        let lock = directory.lock_file(lock_name).map_err(|_| "journal lock unavailable")?;
        lock.try_lock().map_err(|_| "journal locked")?;
        // Never silently abandon potentially executed commands from an old journal.
        for entry in fs::read_dir(path).map_err(|_| "journal unavailable")? {
            let entry = entry.map_err(|_| "journal unavailable")?;
            let filename = entry.file_name();
            let Some(filename) = filename.to_str() else { return Err("invalid journal filename") };
            if filename.ends_with(".json") && legacy_prefix.map_or(true, |prefix| filename.starts_with(prefix)) {
                return Err("legacy journal requires migration");
            }
        }
        let (created, database) = if known {
            let f = directory.open_existing_pinned_file(name).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound { "known journal database missing" } else { "journal unavailable" }
            })?;
            (false, f)
        } else {
            match directory.create_pinned_file(name) {
                Ok(f) => { f.sync_all().map_err(|_| "journal sync failed")?; (true, f) },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (false, directory.open_existing_pinned_file(name).map_err(|_| "journal unavailable")?),
                Err(_) => return Err("journal unavailable"),
            }
        };
        for suffix in ["-wal", "-shm"] {
            match directory.open_file(&format!("{name}{suffix}"), false) {
                Ok(f) => pharos_platform::verify_private_file(&f).map_err(|_| "insecure journal sidecar")?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("insecure journal sidecar"),
            }
        }
        // SQLite uses default security attributes for sidecars. Create missing
        // files with an explicit private owner before SQLite opens them.
        for suffix in ["-wal", "-shm"] {
            match directory.create_file(&format!("{name}{suffix}")) {
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(_) => return Err("journal sidecar unavailable"),
            }
        }
        let mut db = Connection::open(path.join(name)).map_err(|_| "journal unavailable")?;
        let reopened = directory.open_file(name, true).map_err(|_| "journal unavailable")?;
        if !pharos_platform::same_file_identity(&database, &reopened).map_err(|_| "journal unavailable")? { return Err("journal replaced"); }
        let mode: String = db.pragma_query_value(None, "journal_mode", |r| r.get(0)).map_err(|_| "journal mode failed")?;
        if mode.to_ascii_lowercase() != "wal" {
            let selected: String = db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0)).map_err(|_| "journal mode failed")?;
            if !selected.eq_ignore_ascii_case("wal") { return Err("journal mode failed"); }
        }
        db.pragma_update(None, "synchronous", "FULL").map_err(|_| "journal sync failed")?;
        let sync: i64 = db.pragma_query_value(None, "synchronous", |r| r.get(0)).map_err(|_| "journal sync failed")?;
        if sync != 2 { return Err("journal sync failed"); }
        if created {
            let tx = db.transaction().map_err(|_| "journal initialization failed")?;
            tx.pragma_update(None, "application_id", APP_ID).map_err(|_| "journal initialization failed")?;
            tx.pragma_update(None, "user_version", VERSION).map_err(|_| "journal initialization failed")?;
            tx.execute(SCHEMA, []).map_err(|_| "journal initialization failed")?;
            tx.execute(META, []).map_err(|_| "journal initialization failed")?;
            tx.execute("INSERT INTO metadata(scope) VALUES (?1)", [scope]).map_err(|_| "journal initialization failed")?;
            tx.commit().map_err(|_| "journal initialization failed")?;
        }
        let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0)).map_err(|_| "invalid journal")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(|_| "invalid journal")?;
        let integrity: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|_| "invalid journal")?;
        let schema: Vec<(String, String, String)> = {
            let mut s = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name").map_err(|_| "invalid journal")?;
            let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|_| "invalid journal")?;
            rows.collect::<Result<_, _>>().map_err(|_| "invalid journal")?
        };
        let scopes: Vec<String> = { let mut s = db.prepare("SELECT scope FROM metadata").map_err(|_| "invalid journal")?; let rows = s.query_map([], |r| r.get(0)).map_err(|_| "invalid journal")?; rows.collect::<Result<_, _>>().map_err(|_| "invalid journal")? };
        if app != APP_ID || version != VERSION || integrity != "ok" || scopes != vec![scope.to_owned()] || schema != vec![("table".into(), "metadata".into(), META.into()), ("table".into(), "records".into(), SCHEMA.into())] { return Err("invalid journal"); }
        let result = Self { db: Mutex::new(db), directory, lock, database, name: name.into(), poisoned: std::sync::atomic::AtomicBool::new(false) };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<(), &'static str> {
        if self.poisoned.load(std::sync::atomic::Ordering::Acquire) { return Err("journal outcome unknown"); }
        pharos_platform::verify_private_file(&self.lock).map_err(|_| "insecure journal")?;
        pharos_platform::verify_private_file(&self.database).map_err(|_| "insecure journal")?;
        let current = self.directory.open_file(&self.name, false).map_err(|_| "journal replaced")?;
        if !pharos_platform::same_file_identity(&self.database, &current).map_err(|_| "journal replaced")? { return Err("journal replaced"); }
        for suffix in ["-wal", "-shm"] {
            match self.directory.open_file(&format!("{}{suffix}", self.name), false) {
                Ok(f) => pharos_platform::verify_private_file(&f).map_err(|_| "insecure journal sidecar")?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("insecure journal sidecar"),
            }
        }
        Ok(())
    }
    pub(super) fn get(&self, id: &str) -> Result<Option<Value>, &'static str> {
        let db = self.db.lock().map_err(|_| "journal unavailable")?;
        self.verify()?;
        let text: Option<String> = db.query_row("SELECT value FROM records WHERE id=?1", [id], |r| r.get(0)).optional().map_err(|_| "journal read failed")?;
        text.map(|s| serde_json::from_str(&s).map_err(|_| "invalid journal")).transpose()
    }
    pub(super) fn list(&self) -> Result<Vec<(String, Value)>, &'static str> {
        let db = self.db.lock().map_err(|_| "journal unavailable")?;
        self.verify()?;
        let mut stmt = db.prepare("SELECT id, value FROM records ORDER BY id").map_err(|_| "journal read failed")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|_| "journal read failed")?;
        rows.map(|row| { let (id, value) = row.map_err(|_| "journal read failed")?; Ok((id, serde_json::from_str(&value).map_err(|_| "invalid journal")?)) }).collect()
    }
    pub(super) fn put_durable(&self, id: &str, value: &Value) -> Result<(), &'static str> {
        let mut db = self.db.lock().map_err(|_| "journal unavailable")?;
        self.verify()?;
        let value = serde_json::to_string(value).map_err(|_| "journal encoding failed")?;
        if value.len() > super::LIMIT as usize { return Err("journal too large"); }
        let tx = db.transaction().map_err(|_| "journal write failed")?;
        tx.execute("INSERT INTO records(id,value) VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET value=excluded.value", params![id, value]).map_err(|_| "journal write failed")?;
        self.verify()?;
        if tx.commit().is_err() { self.poisoned.store(true, std::sync::atomic::Ordering::Release); return Err("journal outcome unknown"); }
        if let Err(e) = self.verify() { self.poisoned.store(true, std::sync::atomic::Ordering::Release); return Err(e); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn open(path: &Path) -> Journal {
        Journal::open(path, "worker.sqlite3", "worker.lock", None, "worker:test:node").unwrap()
    }
    #[test]
    fn crash_writer() {
        let Some(dir) = std::env::var_os("PHAROS_TEST_CRASH_JOURNAL") else { return };
        let journal = open(Path::new(&dir));
        journal.put_durable("op", &json!({"state":"external_start"})).unwrap();
        std::process::exit(71);
    }
    #[test]
    fn committed_unknown_survives_abrupt_process_exit_and_blocks_duplicate_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private");
        pharos_platform::create_private_dir(&dir).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "node_worker::durable::tests::crash_writer", "--nocapture"])
            .env("PHAROS_TEST_CRASH_JOURNAL", &dir).status().unwrap();
        assert_eq!(status.code(), Some(71));
        let journal = open(&dir);
        assert_eq!(journal.get("op").unwrap().unwrap()["state"], "external_start");
        assert!(Journal::open(&dir, "worker.sqlite3", "worker.lock", None, "worker:test:node").is_err());
        assert_eq!(journal.list().unwrap().len(), 1);
        drop(journal);
        assert_eq!(open(&dir).get("op").unwrap().unwrap()["state"], "external_start");
    }
    #[test]
    fn known_journal_missing_database_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private");
        pharos_platform::create_private_dir(&dir).unwrap();
        assert!(rusqlite::version_number() >= 3_051_003);
        let journal = open(&dir);
        journal.put_durable("op", &json!({"state":"external_start"})).unwrap();
        drop(journal);
        fs::remove_file(dir.join("worker.sqlite3")).unwrap();
        assert!(Journal::open(&dir, "worker.sqlite3", "worker.lock", None, "worker:test:node").is_err());
        assert!(!dir.join("worker.sqlite3").exists());
    }
    #[test]
    fn wrong_scope_version_and_legacy_records_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private");
        pharos_platform::create_private_dir(&dir).unwrap();
        drop(open(&dir));
        assert!(Journal::open(&dir, "worker.sqlite3", "worker.lock", None, "another-scope").is_err());
        let db = Connection::open(dir.join("worker.sqlite3")).unwrap();
        db.pragma_update(None, "user_version", VERSION + 1).unwrap();
        drop(db);
        assert!(Journal::open(&dir, "worker.sqlite3", "worker.lock", None, "worker:test:node").is_err());
        let mut legacy = pharos_platform::create_private_file(&dir.join("old.json")).unwrap();
        std::io::Write::write_all(&mut legacy, b"{}").unwrap();
        assert!(Journal::open(&dir, "new.sqlite3", "new.lock", None, "worker:test:node").is_err());
    }
}
