//! Durable, owner-fenced operation records. Callers must authenticate the identity
//! again before each access; an operation ID alone is never authorization.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

pub type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const APPLICATION_ID: i64 = 0x50484f50;
const SCHEMA_VERSION: i64 = 2;
const OPERATIONS_SCHEMA: &str = "CREATE TABLE operations(tenant TEXT NOT NULL,node TEXT NOT NULL,operation_id TEXT NOT NULL,principal TEXT NOT NULL,membership_id TEXT NOT NULL,idempotency_key TEXT NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,status TEXT NOT NULL,receipt TEXT,PRIMARY KEY(tenant,node,principal,membership_id,operation_id))";
const EVENTS_SCHEMA: &str = "CREATE TABLE events(sequence INTEGER PRIMARY KEY AUTOINCREMENT,tenant TEXT NOT NULL,node TEXT NOT NULL,operation_id TEXT NOT NULL,principal TEXT NOT NULL,membership_id TEXT NOT NULL,event TEXT NOT NULL,FOREIGN KEY(tenant,node,principal,membership_id,operation_id) REFERENCES operations(tenant,node,principal,membership_id,operation_id))";
const CHUNKS_SCHEMA: &str = "CREATE TABLE chunks(tenant TEXT NOT NULL,node TEXT NOT NULL,operation_id TEXT NOT NULL,principal TEXT NOT NULL,membership_id TEXT NOT NULL,chunk_seq INTEGER NOT NULL,digest BLOB NOT NULL,event_sequence INTEGER,PRIMARY KEY(tenant,node,principal,membership_id,operation_id,chunk_seq),FOREIGN KEY(tenant,node,principal,membership_id,operation_id) REFERENCES operations(tenant,node,principal,membership_id,operation_id))";
const MAX_EVENTS: i64 = 1024;
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationIdentity {
    pub tenant: String,
    pub node: String,
    pub principal: String,
    pub membership_id: String,
    pub idempotency_key: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub operation_id: String,
    pub identity: OperationIdentity,
    pub kind: String,
    pub payload: Value,
    pub status: String,
    pub receipt: Option<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationEvent {
    pub sequence: i64,
    pub event: Value,
}
#[derive(Debug)]
pub enum CreateOutcome {
    Created(Operation),
    Existing(Operation),
    Conflict,
}
pub struct OwnerOperationStore {
    db: Mutex<Connection>,
    _exclusive_lock: std::fs::File,
    root: std::path::PathBuf,
    lease: Arc<pharos_server::maintenance::HostLease>,
}
fn invalid(message: &str) -> Box<dyn std::error::Error + Send + Sync> {
    io::Error::new(io::ErrorKind::InvalidData, message).into()
}
fn canonical(value: &Value) -> StoreResult<String> {
    // serde_json's default map representation is sorted; recursively sort also
    // when another crate enables preserve_order through Cargo feature unification.
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<_> = m.keys().collect();
                keys.sort();
                let mut out = serde_json::Map::new();
                for key in keys {
                    out.insert(key.clone(), sorted(&m[key]));
                }
                Value::Object(out)
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            _ => v.clone(),
        }
    }
    Ok(serde_json::to_string(&sorted(value))?)
}
fn validate(i: &OperationIdentity, id: &str) -> StoreResult<()> {
    if id != i.idempotency_key
        || id.is_empty()
        || id == "."
        || id == ".."
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~'))
        || [&i.tenant, &i.node, &i.principal, &i.membership_id]
            .iter()
            .any(|s| s.is_empty() || s.len() > 4096 || s.chars().any(char::is_control))
    {
        return Err(invalid("invalid operation identity"));
    }
    Ok(())
}
fn operation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Operation> {
    let payload: String = row.get(7)?;
    let receipt: Option<String> = row.get(9)?;
    let parse = |s: &str, index| {
        serde_json::from_str(s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })
    };
    Ok(Operation {
        operation_id: row.get(0)?,
        identity: OperationIdentity {
            tenant: row.get(1)?,
            node: row.get(2)?,
            principal: row.get(3)?,
            membership_id: row.get(4)?,
            idempotency_key: row.get(5)?,
        },
        kind: row.get(6)?,
        payload: parse(&payload, 7)?,
        status: row.get(8)?,
        receipt: receipt.map(|s| parse(&s, 9)).transpose()?,
    })
}
const SELECT: &str = "SELECT operation_id,tenant,node,principal,membership_id,idempotency_key,kind,payload,status,receipt FROM operations WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5";
fn get_raw(db: &Connection, i: &OperationIdentity, id: &str) -> StoreResult<Option<Operation>> {
    Ok(db
        .query_row(
            SELECT,
            params![i.tenant, i.node, id, i.principal, i.membership_id],
            operation,
        )
        .optional()?)
}
fn matches_identity(op: &Operation, i: &OperationIdentity) -> bool {
    op.identity == *i
}
fn event(db: &Connection, i: &OperationIdentity, id: &str, value: &Value) -> StoreResult<i64> {
    let encoded = canonical(value)?;
    if encoded.len() > MAX_EVENT_BYTES {
        return Err(invalid("event too large"));
    }
    db.execute(
        "INSERT INTO events(tenant,node,operation_id,principal,membership_id,event) VALUES(?1,?2,?3,?4,?5,?6)",
        params![i.tenant, i.node, id, i.principal, i.membership_id, encoded],
    )?;
    Ok(db.last_insert_rowid())
}
impl OwnerOperationStore {
    fn valid_lock(&self) -> bool {
        let Ok(file) = self._exclusive_lock.metadata() else {
            return false;
        };
        let Ok(path) = std::fs::symlink_metadata(self.root.join("owner-operations/store.lock"))
        else {
            return false;
        };
        let Ok(root) = std::fs::metadata(&self.root) else {
            return false;
        };
        path.file_type().is_file()
            && file.is_file()
            && file.nlink() == 1
            && path.nlink() == 1
            && file.mode() & 0o077 == 0
            && path.uid() == root.uid()
            && file.uid() == root.uid()
            && file.ino() == path.ino()
            && file.dev() == path.dev()
    }
    pub fn open(
        root: &Path,
        lease: Arc<pharos_server::maintenance::HostLease>,
    ) -> StoreResult<Self> {
        if !lease.valid_for_root(root) {
            return Err(invalid("invalid host lease"));
        }
        let dir = root.join("owner-operations");
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        match builder.create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        // Persist the directory entry before any operation may be dispatched.
        std::fs::File::open(root)?.sync_all()?;
        #[cfg(unix)]
        {
            let m = std::fs::symlink_metadata(&dir)?;
            if !m.file_type().is_dir()
                || m.mode() & 0o077 != 0
                || m.uid() != std::fs::metadata(root)?.uid()
            {
                return Err(invalid("owner operation directory is not private"));
            }
        }
        use std::os::fd::AsRawFd;
        let lock_path = dir.join("store.lock");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)?;
        let lm = lock.metadata()?;
        let pm = std::fs::symlink_metadata(&lock_path)?;
        if !lm.is_file()
            || lm.nlink() != 1
            || lm.mode() & 0o077 != 0
            || lm.uid() != std::fs::metadata(root)?.uid()
            || lm.ino() != pm.ino()
            || lm.dev() != pm.dev()
        {
            return Err(invalid("owner operation lock is not private"));
        }
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(invalid("owner operation store already open"));
        }
        let path = dir.join("operations.sqlite");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let created = match options.open(&path) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e.into()),
        };
        let m = std::fs::symlink_metadata(&path)?;
        if !m.file_type().is_file() {
            return Err(invalid("operation database is not a regular file"));
        }
        #[cfg(unix)]
        if m.mode() & 0o077 != 0 || m.nlink() != 1 || m.uid() != std::fs::metadata(root)?.uid() {
            return Err(invalid("operation database is not private"));
        }
        std::fs::File::open(&path)?.sync_all()?;
        std::fs::File::open(&dir)?.sync_all()?;
        let mut db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;",
        )?;
        if created {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(OPERATIONS_SCHEMA)?;
            tx.execute_batch(EVENTS_SCHEMA)?;
            tx.execute_batch(CHUNKS_SCHEMA)?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        // Never initialize or repair an existing file: an interrupted creation,
        // incompatible database, or damaged schema must stop the service.
        let app_id: i64 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if app_id != APPLICATION_ID || version != SCHEMA_VERSION {
            return Err(invalid(
                "owner operation database identity or version mismatch",
            ));
        }
        let schemas: Vec<(String, String, String)> = {
            let mut statement = db.prepare("SELECT type,name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name")?;
            let rows =
                statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if schemas
            != vec![
                ("table".into(), "chunks".into(), CHUNKS_SCHEMA.into()),
                ("table".into(), "events".into(), EVENTS_SCHEMA.into()),
                (
                    "table".into(),
                    "operations".into(),
                    OPERATIONS_SCHEMA.into(),
                ),
            ]
        {
            return Err(invalid("owner operation database schema mismatch"));
        }
        let checks: Vec<String> = {
            let mut statement = db.prepare("PRAGMA quick_check")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if checks != ["ok"] {
            return Err(invalid("owner operation database integrity check failed"));
        }
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA secure_delete=ON;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO events(tenant,node,operation_id,principal,membership_id,event) SELECT tenant,node,operation_id,principal,membership_id,'{\"status\":\"outcomeUnknown\"}' FROM operations WHERE status='pending'", [])?;
        tx.execute(
            "UPDATE operations SET status='outcomeUnknown' WHERE status='pending'",
            [],
        )?;
        tx.commit()?;
        Ok(Self {
            db: Mutex::new(db),
            _exclusive_lock: lock,
            root: root.to_path_buf(),
            lease,
        })
    }
    pub fn create(
        &self,
        i: &OperationIdentity,
        id: &str,
        kind: &str,
        payload: &Value,
    ) -> StoreResult<CreateOutcome> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        if kind.is_empty() || kind.len() > 128 {
            return Err(invalid("invalid operation kind"));
        }
        let payload = canonical(payload)?;
        if payload.len() > MAX_RECEIPT_BYTES {
            return Err(invalid("payload too large"));
        }
        let mut db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(op) = get_raw(&tx, i, id)? {
            return Ok(
                if matches_identity(&op, i) && op.kind == kind && canonical(&op.payload)? == payload
                {
                    CreateOutcome::Existing(op)
                } else {
                    CreateOutcome::Conflict
                },
            );
        }
        tx.execute("INSERT INTO operations(tenant,node,operation_id,principal,membership_id,idempotency_key,kind,payload,status) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending')",params![i.tenant,i.node,id,i.principal,i.membership_id,i.idempotency_key,kind,payload])?;
        event(&tx, i, id, &json!({"status":"pending"}))?;
        let op = get_raw(&tx, i, id)?.ok_or_else(|| invalid("created operation missing"))?;
        tx.commit()?;
        Ok(CreateOutcome::Created(op))
    }
    pub fn get(&self, i: &OperationIdentity, id: &str) -> StoreResult<Option<Operation>> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        let db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        Ok(get_raw(&db, i, id)?.filter(|op| matches_identity(op, i)))
    }
    pub fn append_event(
        &self,
        i: &OperationIdentity,
        id: &str,
        value: &Value,
    ) -> StoreResult<Option<i64>> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        let mut db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(op) = get_raw(&tx, i, id)?.filter(|op| matches_identity(op, i)) else {
            return Ok(None);
        };
        let encoded = canonical(value)?;
        let chunk = if let Some(chunk_seq) = value.get("seq").and_then(Value::as_u64) {
            if chunk_seq > i64::MAX as u64 {
                return Err(invalid("invalid stream chunk sequence"));
            }
            let digest = Sha256::digest(encoded.as_bytes()).to_vec();
            let existing: Option<(Vec<u8>, Option<i64>)> = tx.query_row(
                "SELECT digest,event_sequence FROM chunks WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5 AND chunk_seq=?6",
                params![i.tenant,i.node,id,i.principal,i.membership_id,chunk_seq as i64], |r| Ok((r.get(0)?,r.get(1)?))
            ).optional()?;
            if let Some((prior, sequence)) = existing {
                if prior != digest {
                    return Err(invalid("conflicting stream chunk sequence"));
                }
                return Ok(sequence);
            }
            Some((chunk_seq, digest))
        } else {
            None
        };
        if op.status == "completed" || op.status == "failed" {
            return Ok(None);
        }
        let marker = canonical(&json!({"eventsTruncated": true}))?;
        let existing: Option<i64> = tx.query_row(
            "SELECT sequence FROM events WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5 AND event=?6 LIMIT 1",
            params![i.tenant, i.node, id, i.principal, i.membership_id, marker], |r| r.get(0),
        ).optional()?;
        let (count, bytes): (i64, i64) = tx.query_row(
            "SELECT count(*), coalesce(sum(length(CAST(event AS BLOB))),0) FROM events WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5",
            params![i.tenant, i.node, id, i.principal, i.membership_id], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if existing.is_some()
            || count >= MAX_EVENTS
            || bytes as usize + encoded.len() > MAX_EVENT_BYTES
        {
            if existing.is_none() {
                event(&tx, i, id, &json!({"eventsTruncated": true}))?;
            }
            tx.commit()?;
            return Ok(None);
        }
        let seq = event(&tx, i, id, value)?;
        if let Some((chunk_seq, digest)) = chunk {
            tx.execute("INSERT INTO chunks(tenant,node,operation_id,principal,membership_id,chunk_seq,digest) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![i.tenant,i.node,id,i.principal,i.membership_id,chunk_seq as i64,digest])?;
            tx.execute("UPDATE chunks SET event_sequence=?7 WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5 AND chunk_seq=?6",params![i.tenant,i.node,id,i.principal,i.membership_id,chunk_seq as i64,seq])?;
        }
        tx.commit()?;
        Ok(Some(seq))
    }
    pub fn unknown(&self, i: &OperationIdentity, id: &str) -> StoreResult<bool> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        let mut db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(op) = get_raw(&tx, i, id)?.filter(|op| matches_identity(op, i)) else {
            return Ok(false);
        };
        if op.status == "pending" {
            tx.execute("UPDATE operations SET status='outcomeUnknown' WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5",params![i.tenant,i.node,id,i.principal,i.membership_id])?;
            event(&tx, i, id, &json!({"status":"outcomeUnknown"}))?;
        }
        tx.commit()?;
        Ok(true)
    }
    pub fn finish(&self, i: &OperationIdentity, id: &str, receipt: &Value) -> StoreResult<bool> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        if receipt.get("errorCode").and_then(Value::as_str) == Some("outcomeUnknown") {
            return self.unknown(i, id);
        }
        let encoded = canonical(receipt)?;
        if encoded.len() > MAX_RECEIPT_BYTES {
            return Err(invalid("receipt too large"));
        }
        let mut db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(op) = get_raw(&tx, i, id)?.filter(|op| matches_identity(op, i)) else {
            return Ok(false);
        };
        if op.status == "completed" || op.status == "failed" {
            if op.receipt.as_ref().map(canonical).transpose()?.as_deref() != Some(&encoded) {
                return Err(invalid("conflicting receipt"));
            }
            return Ok(true);
        }
        let status = match receipt.get("ok").and_then(Value::as_bool) {
            Some(true) => "completed",
            Some(false) => "failed",
            None => return Err(invalid("invalid operation receipt")),
        };
        tx.execute("UPDATE operations SET status=?7,receipt=?6 WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5",params![i.tenant,i.node,id,i.principal,i.membership_id,encoded,status])?;
        event(&tx, i, id, &json!({"status":status}))?;
        tx.commit()?;
        Ok(true)
    }
    pub fn events(
        &self,
        i: &OperationIdentity,
        id: &str,
        after: i64,
        limit: usize,
    ) -> StoreResult<Vec<OperationEvent>> {
        if !self.lease.valid_for_root(&self.root) || !self.valid_lock() {
            return Err(invalid("invalid host lease"));
        }
        validate(i, id)?;
        if after < 0 || limit == 0 || limit > 1024 {
            return Err(invalid("invalid event cursor or limit"));
        }
        let db = self.db.lock().map_err(|_| invalid("store lock poisoned"))?;
        if !get_raw(&db, i, id)?.is_some_and(|op| matches_identity(&op, i)) {
            return Ok(Vec::new());
        }
        let mut stmt = db.prepare("SELECT sequence,event FROM events WHERE tenant=?1 AND node=?2 AND operation_id=?3 AND principal=?4 AND membership_id=?5 AND sequence>?6 ORDER BY sequence LIMIT ?7")?;
        let rows = stmt.query_map(
            params![
                i.tenant,
                i.node,
                id,
                i.principal,
                i.membership_id,
                after,
                limit as i64
            ],
            |r| {
                let s: String = r.get(1)?;
                Ok(OperationEvent {
                    sequence: r.get(0)?,
                    event: serde_json::from_str(&s).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> OperationIdentity {
        OperationIdentity {
            tenant: "tenant".into(),
            node: "node".into(),
            principal: "owner".into(),
            membership_id: "member".into(),
            idempotency_key: "key".into(),
        }
    }
    fn open(root: &Path) -> OwnerOperationStore {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        OwnerOperationStore::open(
            root,
            Arc::new(pharos_server::maintenance::HostLease::acquire(root).unwrap()),
        )
        .unwrap()
    }
    #[test]
    fn replay_fencing_and_restart_convergence() {
        let dir = tempfile::tempdir().unwrap();
        let i = identity();
        {
            let store = open(dir.path());
            assert!(matches!(
                store.create(&i, "key", "shell", &json!({"a":1})).unwrap(),
                CreateOutcome::Created(_)
            ));
            assert!(matches!(
                store.create(&i, "key", "shell", &json!({"a":1})).unwrap(),
                CreateOutcome::Existing(_)
            ));
            assert!(matches!(
                store.create(&i, "key", "shell", &json!({"a":2})).unwrap(),
                CreateOutcome::Conflict
            ));
            let mut other = i.clone();
            other.membership_id = "other".into();
            assert!(matches!(
                store
                    .create(&other, "key", "shell", &json!({"a":1}))
                    .unwrap(),
                CreateOutcome::Created(_)
            ));
            assert!(store.get(&other, "key").unwrap().is_some());
            assert!(store.finish(&other, "key", &json!({"ok":true})).unwrap());
            assert_eq!(store.get(&i, "key").unwrap().unwrap().status, "pending");
        }
        let store = open(dir.path());
        assert_eq!(
            store.get(&i, "key").unwrap().unwrap().status,
            "outcomeUnknown"
        );
        assert!(store.finish(&i, "key", &json!({"ok":true})).unwrap());
        assert!(store.finish(&i, "key", &json!({"ok":true})).unwrap());
        assert!(store.finish(&i, "key", &json!({"ok":false})).is_err());
        let events = store.events(&i, "key", 0, 10).unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| e.event["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["pending", "outcomeUnknown", "completed"]
        );
        assert_eq!(
            store
                .events(&i, "key", events[0].sequence, 10)
                .unwrap()
                .len(),
            2
        );
    }
    #[test]
    fn concurrent_create_has_one_winner_and_permissions_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(open(dir.path()));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let store = store.clone();
                std::thread::spawn(move || {
                    matches!(
                        store
                            .create(&identity(), "key", "shell", &json!({}))
                            .unwrap(),
                        CreateOutcome::Created(_)
                    )
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|created| *created)
                .count(),
            1
        );
        #[cfg(unix)]
        {
            assert_eq!(
                std::fs::metadata(dir.path().join("owner-operations"))
                    .unwrap()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(dir.path().join("owner-operations/operations.sqlite"))
                    .unwrap()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[test]
    fn rejects_non_private_storage_and_oversized_events() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let i = identity();
        store.create(&i, "key", "shell", &json!({})).unwrap();
        assert!(store
            .append_event(&i, "key", &json!("x".repeat(MAX_EVENT_BYTES)))
            .unwrap()
            .is_none());
        assert!(store
            .append_event(&i, "key", &json!("more"))
            .unwrap()
            .is_none());
        assert_eq!(
            store
                .events(&i, "key", 0, 10)
                .unwrap()
                .iter()
                .filter(|e| e.event["eventsTruncated"] == true)
                .count(),
            1
        );
        assert!(store.finish(&i, "key", &json!({"ok": true})).unwrap());
        drop(store);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                dir.path().join("owner-operations/operations.sqlite"),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            assert!(OwnerOperationStore::open(
                dir.path(),
                Arc::new(pharos_server::maintenance::HostLease::acquire(dir.path()).unwrap())
            )
            .is_err());
        }
    }
    #[test]
    fn exclusive_store_and_invalid_existing_database_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let lease = Arc::new(pharos_server::maintenance::HostLease::acquire(dir.path()).unwrap());
        assert!(OwnerOperationStore::open(dir.path(), lease.clone()).is_err());
        drop(store);
        let path = dir.path().join("owner-operations/operations.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE unexpected(value TEXT)")
            .unwrap();
        drop(db);
        assert!(OwnerOperationStore::open(dir.path(), lease).is_err());
        let other = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(other.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::create_dir(other.path().join("owner-operations")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                other.path().join("owner-operations"),
                std::fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
        let p = other.path().join("owner-operations/operations.sqlite");
        std::fs::File::create(&p).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(OwnerOperationStore::open(
            other.path(),
            Arc::new(pharos_server::maintenance::HostLease::acquire(other.path()).unwrap())
        )
        .is_err());
    }
    #[test]
    fn stream_chunks_are_deduplicated_and_conflicts_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let i = identity();
        store.create(&i, "key", "shell", &json!({})).unwrap();
        let chunk = json!({"seq":1,"stream":"stdout","data":"one"});
        let first = store.append_event(&i, "key", &chunk).unwrap();
        assert_eq!(store.append_event(&i, "key", &chunk).unwrap(), first);
        assert!(store
            .append_event(
                &i,
                "key",
                &json!({"seq":1,"stream":"stdout","data":"different"})
            )
            .is_err());
        assert_eq!(store.events(&i, "key", 0, 10).unwrap().len(), 2);
    }
    #[test]
    fn failed_receipt_is_terminal_and_cannot_be_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let i = identity();
        store.create(&i, "key", "shell", &json!({})).unwrap();
        let receipt = json!({"ok":false,"errorCode":"invalidRequest"});
        assert!(store.finish(&i, "key", &receipt).unwrap());
        assert_eq!(store.get(&i, "key").unwrap().unwrap().status, "failed");
        assert!(store.finish(&i, "key", &receipt).unwrap());
        assert!(store.finish(&i, "key", &json!({"ok":true})).is_err());
    }
    #[test]
    fn truncated_chunks_keep_digests_and_accept_final_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let i = identity();
        {
            let store = open(dir.path());
            store.create(&i, "key", "shell", &json!({})).unwrap();
            for seq in 0..1030 {
                store
                    .append_event(&i, "key", &json!({"seq":seq,"stream":"stdout","data":"x"}))
                    .unwrap();
            }
            assert!(store
                .append_event(&i, "key", &json!({"seq":1029,"stream":"stdout","data":"x"}))
                .unwrap()
                .is_none());
            assert!(store
                .append_event(
                    &i,
                    "key",
                    &json!({"seq":1029,"stream":"stdout","data":"bad"})
                )
                .unwrap()
                .is_none());
            assert!(store
                .append_event(&i, "key", &json!({"seq":1,"stream":"stdout","data":"bad"}))
                .is_err());
            let chunk_count: i64 = store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM chunks", [], |r| r.get(0))
                .unwrap();
            assert_eq!(chunk_count, MAX_EVENTS - 1);
            let receipt = json!({"ok":true,"result":{"output":"complete"}});
            assert!(store.finish(&i, "key", &receipt).unwrap());
            assert_eq!(
                store.get(&i, "key").unwrap().unwrap().receipt,
                Some(receipt)
            );
            let first = store.events(&i, "key", 0, 1024).unwrap();
            let rest = store
                .events(&i, "key", first.last().unwrap().sequence, 1024)
                .unwrap();
            assert_eq!(
                rest.iter()
                    .filter(|e| e.event["eventsTruncated"] == true)
                    .count(),
                1
            );
        }
        let store = open(dir.path());
        assert!(store
            .append_event(&i, "key", &json!({"seq":1,"stream":"stdout","data":"bad"}))
            .is_err());
        assert!(store
            .append_event(
                &i,
                "key",
                &json!({"seq":1029,"stream":"stdout","data":"bad"})
            )
            .unwrap()
            .is_none());
    }
}
