//! Private durable deduplication for generic owner operations.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

const APP_ID: i64 = 0x50484f4a;
const VERSION: i64 = 1;
pub(super) enum Begin { Execute, Pending, Receipt(NodeStreamClientFrame), Conflict }
pub(super) struct Journal {
    db: Connection,
    poisoned: bool,
    #[cfg(unix)] lock_path: PathBuf,
    lock: fs::File,
    // These handles pin the directory and database names while SQLite uses its path.
    #[cfg(windows)] _directory: pharos_platform::PrivateDirectory,
    #[cfg(windows)] database_guard: fs::File,
}
fn digest(payload: &Value) -> Result<String, String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(payload).map_err(|e| e.to_string())?)))
}
#[cfg(unix)]
fn secure_file(file: &fs::File) -> Result<(), String> {
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 { return Err("insecure operation journal file".into()); }
    Ok(())
}
#[cfg(windows)]
fn verify_sidecars(directory: &pharos_platform::PrivateDirectory) -> Result<(), String> {
    for name in ["operations.sqlite3-wal", "operations.sqlite3-shm"] {
        match directory.open_file(name, true) {
            Ok(file) => pharos_platform::verify_private_file(&file).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("insecure operation journal sidecar: {e}")),
        }
    }
    Ok(())
}
#[cfg(windows)]
fn prepare_sidecars(directory: &pharos_platform::PrivateDirectory) -> Result<(), String> {
    // SQLite creates these with no security descriptor. On elevated Windows
    // tokens that can make Administrators the owner, even in a private folder.
    // Create missing files atomically with the same explicit owner as the DB.
    for name in ["operations.sqlite3-wal", "operations.sqlite3-shm"] {
        match directory.create_file(name) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(format!("cannot prepare operation journal sidecar: {e}")),
        }
    }
    verify_sidecars(directory)
}
#[cfg(unix)]
fn sync_dir(path: &Path) -> Result<(), String> { fs::File::open(path).and_then(|d| d.sync_all()).map_err(|e| e.to_string()) }
impl Journal {
    pub fn open_scoped(device_file: &Path, scope: String) -> Result<Self, String> {
        let parent = device_file.parent().ok_or("invalid device file path")?;
        let name = format!("owner-operation-journal-{}", hex::encode(Sha256::digest(scope.as_bytes())));
        Self::open(parent.join(name), scope)
    }
    fn open(dir: PathBuf, scope: String) -> Result<Self, String> {
        #[cfg(unix)]
        let (created, lock) = {
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => sync_dir(dir.parent().ok_or("invalid journal parent")?)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string())
        }
        let m = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 { return Err("insecure operation journal directory".into()); }
        let lock = OpenOptions::new().read(true).write(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(dir.join("lock")).map_err(|e| e.to_string())?;
        secure_file(&lock)?;
        // A forked child can briefly inherit this descriptor before exec, so a
        // concurrent test run may observe a lock that no writer owns. Retry
        // briefly; a real second owner still fails with the same error.
        let mut attempts = 0;
        loop {
            if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) } == 0 { break; }
            attempts += 1;
            if attempts >= 5 { return Err("operation journal locked".into()); }
            std::thread::sleep(std::time::Duration::from_millis(20 * attempts));
        }
        // Never silently abandon an older journal: doing so could repeat side effects.
        match fs::symlink_metadata(dir.join("operations.json")) { Ok(_) => return Err("legacy operation journal requires migration".into()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => (), Err(e) => return Err(e.to_string()) }
        let path = dir.join("operations.sqlite3");
        let created = match OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path) {
            Ok(f) => { secure_file(&f)?; f.sync_all().map_err(|e| e.to_string())?; sync_dir(&dir)?; true },
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => { let f = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|e| e.to_string())?; secure_file(&f)?; false },
            Err(e) => return Err(e.to_string())
        };
        (created, lock)
        };
        #[cfg(windows)]
        let (created, lock, directory, database_guard) = {
            if rusqlite::version_number() < 3_051_003 { return Err("SQLite version lacks WAL reset fix".into()); }
            pharos_platform::create_private_dir(&dir).map_err(|e| e.to_string())?;
            let directory = pharos_platform::PrivateDirectory::open(&dir).map_err(|e| e.to_string())?;
            let known = match directory.open_file("lock", false) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.to_string()),
            };
            let lock = directory.lock_file("lock").map_err(|e| e.to_string())?;
            lock.try_lock().map_err(|_| "operation journal locked".to_string())?;
            match directory.open_file("operations.json", false) {
                Ok(_) => return Err("legacy operation journal requires migration".into()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
            // The held handle prevents replacement from creation/open until SQLite closes.
            let (created, database_guard) = if known {
                (false, directory.open_existing_pinned_file("operations.sqlite3").map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound { "known operation journal database missing".to_string() } else { e.to_string() }
                })?)
            } else { match directory.create_pinned_file("operations.sqlite3") {
                Ok(file) => { file.sync_all().map_err(|e| e.to_string())?; (true, file) },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (
                    false,
                    directory.open_existing_pinned_file("operations.sqlite3").map_err(|e| e.to_string())?,
                ),
                Err(e) => return Err(e.to_string()),
            }};
            verify_sidecars(&directory)?;
            prepare_sidecars(&directory)?;
            (created, lock, directory, database_guard)
        };
        let path = dir.join("operations.sqlite3");
        let mut db = Connection::open(&path).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            let reopened = directory.open_file("operations.sqlite3", true).map_err(|e| e.to_string())?;
            if !pharos_platform::same_file_identity(&database_guard, &reopened).map_err(|e| e.to_string())? {
                return Err("operation journal database replaced".into());
            }
        }
        #[cfg(unix)]
        db.pragma_update(None, "journal_mode", "DELETE").map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            if !mode.eq_ignore_ascii_case("wal") { return Err("operation journal WAL unavailable".into()); }
        }
        db.pragma_update(None, "synchronous", "FULL").map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            let sync: i64 = db.pragma_query_value(None, "synchronous", |r| r.get(0)).map_err(|e| e.to_string())?;
            if sync != 2 { return Err("operation journal FULL synchronization unavailable".into()); }
            verify_sidecars(&directory)?;
        }
        if created {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            tx.pragma_update(None, "application_id", APP_ID).map_err(|e| e.to_string())?;
            tx.pragma_update(None, "user_version", VERSION).map_err(|e| e.to_string())?;
            tx.execute_batch("CREATE TABLE metadata(scope TEXT NOT NULL); CREATE TABLE operations(id TEXT PRIMARY KEY, key TEXT NOT NULL, kind TEXT NOT NULL, payload_digest TEXT NOT NULL, state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 2), receipt TEXT); CREATE INDEX operations_replay ON operations(state); ").map_err(|e| e.to_string())?;
            tx.execute("INSERT INTO metadata(scope) VALUES (?1)", [&scope]).map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0)).map_err(|e| e.to_string())?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(|e| e.to_string())?;
        if app != APP_ID || version != VERSION { return Err("invalid operation journal database identity".into()); }
        let integrity: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if integrity != "ok" { return Err("operation journal integrity check failed".into()); }
        let mut schema = db.prepare("SELECT type,name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name").map_err(|e| e.to_string())?;
        let objects = schema.query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?))).map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        drop(schema);
        let expected = vec![
            ("table", "metadata", "CREATE TABLE metadata(scope TEXT NOT NULL)"),
            ("table", "operations", "CREATE TABLE operations(id TEXT PRIMARY KEY, key TEXT NOT NULL, kind TEXT NOT NULL, payload_digest TEXT NOT NULL, state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 2), receipt TEXT)"),
            ("index", "operations_replay", "CREATE INDEX operations_replay ON operations(state)"),
        ];
        if objects.len() != expected.len() || !objects.iter().zip(expected).all(|((t,n,s),(et,en,es))| t == et && n == en && s == es) { return Err("invalid operation journal schema".into()); }
        let count: i64 = db.query_row("SELECT count(*) FROM metadata", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if count != 1 { return Err("invalid operation journal metadata".into()); }
        let stored: String = db.query_row("SELECT scope FROM metadata", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if stored != scope { return Err("operation journal scope mismatch".into()); }
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let started: Vec<String> = { let mut q = tx.prepare("SELECT id FROM operations WHERE state=0").map_err(|e| e.to_string())?; let rows = q.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?; rows.collect::<Result<_, _>>().map_err(|e| e.to_string())? };
        for id in started {
            let receipt = error_receipt(&id, NodeStreamErrorCode::OutcomeUnknown, "operation outcome unknown after node restart");
            tx.execute("UPDATE operations SET state=1, receipt=?2 WHERE id=?1", params![id, serde_json::to_string(&receipt).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        verify_sidecars(&directory)?;
        Ok(Self { db, poisoned: false, #[cfg(unix)] lock_path: dir.join("lock"), lock,
            #[cfg(windows)] _directory: directory, #[cfg(windows)] database_guard })
    }
    fn verify_lock(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
        secure_file(&self.lock)?;
        let held = self.lock.metadata().map_err(|e| e.to_string())?;
        let path = fs::symlink_metadata(&self.lock_path).map_err(|e| e.to_string())?;
        if !path.is_file() || path.nlink() != 1 || held.dev() != path.dev() || held.ino() != path.ino() { return Err("operation journal lock replaced".into()); }
        }
        #[cfg(windows)]
        {
            verify_sidecars(&self._directory)?;
            pharos_platform::verify_private_file(&self.lock).map_err(|e| e.to_string())?;
            pharos_platform::verify_private_file(&self.database_guard).map_err(|e| e.to_string())?;
            for (name, held) in [("lock", &self.lock), ("operations.sqlite3", &self.database_guard)] {
                let current = self._directory.open_file(name, true).map_err(|e| e.to_string())?;
                if !pharos_platform::same_file_identity(held, &current).map_err(|e| e.to_string())? {
                    return Err("operation journal file replaced".into());
                }
            }
        }
        Ok(())
    }
    pub fn begin(&mut self, id: &str, key: &str, kind: NodeOperationKind, payload: &Value) -> Result<Begin, String> {
        if self.poisoned { return Err("operation journal persistence failed; restart required".into()); }
        self.verify_lock()?;
        let safe = |value: &str, max: usize| !value.is_empty() && value.len() <= max && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'));
        if !safe(id, 256) || !safe(key, 128) { return Ok(Begin::Conflict); }
        let kind = serde_json::to_string(&kind).map_err(|e| e.to_string())?;
        let hash = digest(payload)?;
        let row: Option<(String, String, String, i64, Option<String>)> = self.db.query_row("SELECT key,kind,payload_digest,state,receipt FROM operations WHERE id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e| e.to_string())?;
        if let Some((old_key, old_kind, old_hash, state, receipt)) = row {
            if old_key != key || old_kind != kind || old_hash != hash { return Ok(Begin::Conflict); }
            return match state { 0 => Ok(Begin::Pending), 1 => Ok(Begin::Receipt(serde_json::from_str(receipt.as_deref().ok_or("missing receipt")?).map_err(|e| e.to_string())?)), 2 => Ok(Begin::Receipt(error_receipt(id, NodeStreamErrorCode::OutcomeUnknown, "confirmed operation receipt no longer retained"))), _ => Err("invalid journal state".into()) };
        }
        if let Err(e) = self.db.execute("INSERT INTO operations(id,key,kind,payload_digest,state,receipt) VALUES (?1,?2,?3,?4,0,NULL)", params![id,key,kind,hash]) { self.poisoned = true; return Err(e.to_string()); }
        #[cfg(windows)]
        if let Err(e) = self.verify_lock() { self.poisoned = true; return Err(e); }
        Ok(Begin::Execute)
    }
    pub fn complete(&mut self, id: &str, receipt: NodeStreamClientFrame) -> Result<(), String> {
        if self.poisoned { return Err("operation journal persistence failed; restart required".into()); }
        self.verify_lock()?;
        let value = serde_json::to_string(&receipt).map_err(|e| e.to_string())?;
        match self.db.execute("UPDATE operations SET state=1,receipt=?2 WHERE id=?1", params![id,value]) { Ok(1) => (), Ok(_) => return Err("missing started operation".into()), Err(e) => { self.poisoned = true; return Err(e.to_string()) } }
        #[cfg(windows)]
        if let Err(e) = self.verify_lock() { self.poisoned = true; return Err(e); }
        Ok(())
    }
    pub fn acknowledge(&mut self, id: &str, receipt: &NodeStreamClientFrame) -> Result<(), String> {
        if self.poisoned { return Err("operation journal persistence failed; restart required".into()); }
        self.verify_lock()?;
        let value = serde_json::to_string(receipt).map_err(|e| e.to_string())?;
        match self.db.execute("UPDATE operations SET state=2,receipt=NULL WHERE id=?1 AND state=1 AND receipt=?2", params![id,value]) { Ok(_) => (), Err(e) => { self.poisoned = true; return Err(e.to_string()) } }
        #[cfg(windows)]
        if let Err(e) = self.verify_lock() { self.poisoned = true; return Err(e); }
        Ok(())
    }
    pub fn next_receipt(&self, cursor: &mut usize) -> Result<Option<NodeStreamClientFrame>, String> {
        self.verify_lock()?;
        let fetch = |after: i64| self.db.query_row("SELECT rowid, receipt FROM operations WHERE state=1 AND rowid>?1 ORDER BY rowid LIMIT 1", [after], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?))).optional().map_err(|e| e.to_string());
        let found = match fetch(*cursor as i64)? { Some(value) => Some(value), None => fetch(0)? };
        let Some((row, value)) = found else { return Ok(None); };
        *cursor = row as usize;
        Ok(Some(serde_json::from_str(&value).map_err(|e| e.to_string())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_ack_conflicts_and_scope_isolation() {
        let root = tempfile::tempdir().unwrap();
        let device = root.path().join("device");
        let payload = json!({"path":"/tmp"});
        {
            let mut j = Journal::open_scoped(&device, "a".into()).unwrap();
            assert!(matches!(j.begin("wire1", "key", NodeOperationKind::FsBrowse, &payload).unwrap(), Begin::Execute));
            assert!(matches!(j.begin("wire2", "key", NodeOperationKind::FsBrowse, &payload).unwrap(), Begin::Execute));
            assert!(matches!(j.begin("wire1", "key", NodeOperationKind::FsBrowse, &json!({"path":"/other"})).unwrap(), Begin::Conflict));
            assert!(matches!(j.begin(&"x".repeat(257), "key", NodeOperationKind::FsBrowse, &payload).unwrap(), Begin::Conflict));
            assert!(Journal::open_scoped(&device, "b".into()).is_ok());
        }
        let mut j = Journal::open_scoped(&device, "a".into()).unwrap();
        let unknown = match j.begin("wire1", "key", NodeOperationKind::FsBrowse, &payload).unwrap() { Begin::Receipt(r) => r, _ => panic!("expected unknown") };
        j.acknowledge("wire1", &unknown).unwrap();
        let actual = ok_receipt("wire1", json!({"result":"secret"}));
        j.complete("wire1", actual.clone()).unwrap();
        j.acknowledge("wire1", &unknown).unwrap();
        assert_eq!(j.db.query_row("SELECT receipt FROM operations WHERE id='wire1'", [], |r| r.get::<_,Option<String>>(0)).unwrap(), Some(serde_json::to_string(&actual).unwrap()));
        j.acknowledge("wire1", &actual).unwrap();
        assert_eq!(j.db.query_row("SELECT receipt FROM operations WHERE id='wire1'", [], |r| r.get::<_,Option<String>>(0)).unwrap(), None);
        drop(j);
        let mut j = Journal::open_scoped(&device, "a".into()).unwrap();
        assert!(matches!(j.begin("wire1", "key", NodeOperationKind::FsBrowse, &payload).unwrap(), Begin::Receipt(NodeStreamClientFrame::OperationReceipt { error_code: Some(NodeStreamErrorCode::OutcomeUnknown), .. })));
        assert!(matches!(j.begin("wire1", "key", NodeOperationKind::FsBrowse, &json!({})).unwrap(), Begin::Conflict));
    }
    #[cfg(windows)]
    #[test]
    fn known_journal_missing_database_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("journal");
        drop(Journal::open(dir.clone(), "s".into()).unwrap());
        fs::remove_file(dir.join("operations.sqlite3")).unwrap();
        assert!(Journal::open(dir.clone(), "s".into()).is_err());
        assert!(!dir.join("operations.sqlite3").exists());
    }
    #[cfg(windows)]
    #[test]
    fn rejects_hardlinked_wal_before_opening_database() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("journal");
        drop(Journal::open(dir.clone(), "s".into()).unwrap());
        let outside = root.path().join("outside");
        fs::write(&outside, b"untrusted").unwrap();
        fs::hard_link(&outside, dir.join("operations.sqlite3-wal")).unwrap();
        assert!(Journal::open(dir, "s".into()).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"untrusted");
    }
    #[cfg(windows)]
    #[test]
    fn wal_crash_recovers_as_unknown() {
        const CHILD_DIR: &str = "PHAROS_JOURNAL_CRASH_TEST_DIR";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            let mut j = Journal::open(PathBuf::from(dir), "crash".into()).unwrap();
            let mode: String = j.db.pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
            let sync: i64 = j.db.pragma_query_value(None, "synchronous", |r| r.get(0)).unwrap();
            assert_eq!(mode.to_ascii_lowercase(), "wal");
            assert_eq!(sync, 2);
            assert!(matches!(j.begin("crash-id", "key", NodeOperationKind::FsBrowse, &json!({})).unwrap(), Begin::Execute));
            // Skip Rust and SQLite destructors to model abrupt process loss.
            std::process::exit(73);
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("journal");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "node_connect::operation_journal::tests::wal_crash_recovers_as_unknown", "--nocapture"])
            .env(CHILD_DIR, &dir).status().unwrap();
        assert_eq!(status.code(), Some(73));
        let mut j = Journal::open(dir, "crash".into()).unwrap();
        assert!(matches!(j.begin("crash-id", "key", NodeOperationKind::FsBrowse, &json!({})).unwrap(),
            Begin::Receipt(NodeStreamClientFrame::OperationReceipt { error_code: Some(NodeStreamErrorCode::OutcomeUnknown), .. })));
    }
    #[test]
    fn large_tombstones_do_not_exhaust_journal() {
        let root = tempfile::tempdir().unwrap();
        let mut j = Journal::open(root.path().join("journal"), "s".into()).unwrap();
        let tx = j.db.transaction().unwrap();
        for n in 0..65537 { tx.execute("INSERT INTO operations VALUES (?1,'k','kind','hash',2,NULL)", [format!("id{n}")]).unwrap(); }
        tx.commit().unwrap();
        assert!(matches!(j.begin("new", "k", NodeOperationKind::FsBrowse, &json!({})).unwrap(), Begin::Execute));
    }
    #[test]
    fn rejects_changed_schema_metadata_and_replaced_lock() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("schema");
        drop(Journal::open(dir.clone(), "s".into()).unwrap());
        let db = Connection::open(dir.join("operations.sqlite3")).unwrap();
        db.execute("INSERT INTO metadata VALUES ('s')", []).unwrap();
        drop(db);
        assert!(Journal::open(dir.clone(), "s".into()).is_err());
        let db = Connection::open(dir.join("operations.sqlite3")).unwrap();
        db.execute("DELETE FROM metadata WHERE rowid = (SELECT max(rowid) FROM metadata)", []).unwrap();
        db.execute("CREATE TABLE unexpected(x)", []).unwrap();
        drop(db);
        assert!(Journal::open(dir, "s".into()).is_err());
        let dir = root.path().join("lock-test");
        let mut j = Journal::open(dir.clone(), "s".into()).unwrap();
        #[cfg(unix)]
        {
        fs::rename(dir.join("lock"), dir.join("old-lock")).unwrap();
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join("lock")).unwrap();
        assert!(j.begin("id", "key", NodeOperationKind::FsBrowse, &json!({})).is_err());
        assert!(j.next_receipt(&mut 0).is_err());
        }
        #[cfg(windows)]
        {
            assert!(fs::rename(dir.join("lock"), dir.join("old-lock")).is_err());
            assert!(fs::rename(dir.join("operations.sqlite3"), dir.join("old-db")).is_err());
            assert!(Journal::open(dir.clone(), "s".into()).is_err());
            assert!(matches!(j.begin("id", "key", NodeOperationKind::FsBrowse, &json!({})).unwrap(), Begin::Execute));
        }
    }
    #[test]
    fn rejects_old_or_invalid_database_and_hardlinks() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("journal");
        drop(Journal::open(dir.clone(), "s".into()).unwrap());
        fs::hard_link(dir.join("operations.sqlite3"), root.path().join("link")).unwrap();
        assert!(Journal::open(dir.clone(), "s".into()).is_err());
        fs::remove_file(root.path().join("link")).unwrap();
        fs::write(dir.join("operations.json"), "{}").unwrap();
        assert!(Journal::open(dir.clone(), "s".into()).is_err());
        fs::remove_file(dir.join("operations.json")).unwrap();
        let db = Connection::open(dir.join("operations.sqlite3")).unwrap();
        db.pragma_update(None, "application_id", 42).unwrap();
        drop(db);
        assert!(Journal::open(dir, "s".into()).is_err());
    }
}
