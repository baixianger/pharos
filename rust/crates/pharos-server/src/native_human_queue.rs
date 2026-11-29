//! Bounded HITL answer transit, explicitly enabled by a Node's local grant.
//! The Node remains the only decision authority. This module has no HTTP mount.
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{path::Path, sync::Mutex};

const SCHEMA: &str = "PRAGMA journal_mode=DELETE; PRAGMA secure_delete=ON; PRAGMA application_id=1346914385; PRAGMA user_version=1; CREATE TABLE hitl_grants(tenant TEXT NOT NULL,node TEXT NOT NULL,grant_id TEXT NOT NULL,revision INTEGER NOT NULL,channel TEXT NOT NULL,session_ref TEXT NOT NULL,owner TEXT NOT NULL,owner_membership TEXT NOT NULL,expires_at INTEGER NOT NULL,enabled INTEGER NOT NULL,can_read INTEGER NOT NULL,can_answer INTEGER NOT NULL,server_durable INTEGER NOT NULL,PRIMARY KEY(tenant,node,grant_id)) STRICT; CREATE TABLE hitl_cards(tenant TEXT NOT NULL,node TEXT NOT NULL,grant_id TEXT NOT NULL,grant_revision INTEGER NOT NULL,channel TEXT NOT NULL,session_ref TEXT NOT NULL,kind TEXT NOT NULL,interaction TEXT NOT NULL,revision INTEGER NOT NULL,fingerprint TEXT NOT NULL,observed_at INTEGER NOT NULL,PRIMARY KEY(tenant,node,grant_id,kind,interaction)) STRICT; CREATE TABLE hitl_transit(tenant TEXT NOT NULL, channel TEXT NOT NULL, node TEXT NOT NULL, session_ref TEXT NOT NULL, grant_id TEXT NOT NULL, grant_revision INTEGER NOT NULL, human TEXT NOT NULL, human_membership TEXT NOT NULL, kind TEXT NOT NULL, interaction TEXT NOT NULL, revision INTEGER NOT NULL, fingerprint TEXT NOT NULL, operation TEXT NOT NULL, expires_at INTEGER NOT NULL, payload TEXT, state TEXT NOT NULL, epoch INTEGER NOT NULL DEFAULT 0, lease_until INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(tenant,operation), UNIQUE(tenant,node,session_ref,kind,interaction,revision)) STRICT;";

// Applied to fresh private staging stores and by explicit offline migration. Existing grants cannot gain
// the new capability by migration; existing transit is always durable.
const V2_UPGRADE: &str = "ALTER TABLE hitl_grants ADD COLUMN server_ephemeral INTEGER NOT NULL DEFAULT 0 CHECK(server_ephemeral IN (0,1)); ALTER TABLE hitl_transit ADD COLUMN transit_mode TEXT NOT NULL DEFAULT 'serverDurable' CHECK(transit_mode IN ('serverDurable','ephemeral')); CREATE TRIGGER ephemeral_no_payload_insert BEFORE INSERT ON hitl_transit WHEN NEW.transit_mode='ephemeral' AND NEW.payload IS NOT NULL BEGIN SELECT RAISE(ABORT,'ephemeral payload prohibited'); END; CREATE TRIGGER ephemeral_no_payload_update BEFORE UPDATE ON hitl_transit WHEN NEW.transit_mode='ephemeral' AND NEW.payload IS NOT NULL BEGIN SELECT RAISE(ABORT,'ephemeral payload prohibited'); END; PRAGMA user_version=2;";

/// Offline only. The Host must be stopped, including older binaries that do not
/// honor the maintenance lease. An existing backup is never overwritten.
pub fn migrate_v1_to_v2(
    runtime: &crate::TenantRuntime,
    lease: &crate::maintenance::ExclusiveMaintenanceLease,
    backup: &Path,
) -> Result<(), Error> {
    use std::{
        fs::{File, OpenOptions},
        os::unix::fs::OpenOptionsExt,
    };
    if !lease.valid_for(runtime) || !backup.is_absolute() {
        return Err(Error::Invalid);
    }
    let parent = backup.parent().ok_or(Error::Invalid)?;
    crate::directory(parent).map_err(|_| Error::Invalid)?;
    runtime.open_database().map_err(|_| Error::Unavailable)?;
    let path = runtime
        .root
        .join("tenants")
        .join(runtime.id.as_str())
        .join("native-human-transit.sqlite3");
    // Validates file permissions, application ID, schema and journal mode.
    drop(Queue::open(&path)?);
    let mut db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| Error::Unavailable)?;
    if db
        .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
        .map_err(|_| Error::Unavailable)?
        != 1
    {
        return Err(Error::Invalid);
    }
    let integrity: String = db
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|_| Error::Unavailable)?;
    if integrity != "ok" {
        return Err(Error::Invalid);
    }
    let foreign: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM hitl_grants WHERE tenant<>?1) OR EXISTS(SELECT 1 FROM hitl_cards WHERE tenant<>?1) OR EXISTS(SELECT 1 FROM hitl_transit WHERE tenant<>?1)", [runtime.id.as_str()], |r| r.get(0)).map_err(|_| Error::Unavailable)?;
    if foreign {
        return Err(Error::Invalid);
    }
    let name = backup.to_str().ok_or(Error::Invalid)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(backup)
        .map_err(|_| Error::Unavailable)?;
    file.sync_all().map_err(|_| Error::Unavailable)?;
    db.execute("VACUUM INTO ?1", [name])
        .map_err(|_| Error::Unavailable)?;
    File::open(backup)
        .and_then(|f| f.sync_all())
        .map_err(|_| Error::Unavailable)?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| Error::Unavailable)?;
    drop(Queue::open(backup)?);
    db.execute("ATTACH DATABASE ?1 AS saved", [name])
        .map_err(|_| Error::Unavailable)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| Error::Unavailable)?;
    if !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    let schema_diff: bool = tx.query_row("SELECT EXISTS(SELECT type,name,tbl_name,sql FROM main.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM saved.sqlite_master) OR EXISTS(SELECT type,name,tbl_name,sql FROM saved.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM main.sqlite_master)", [], |r| r.get(0)).map_err(|_| Error::Unavailable)?;
    if schema_diff
        || tx
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Error::Unavailable)?
            != 1
    {
        return Err(Error::Conflict);
    }
    for table in ["hitl_grants", "hitl_cards", "hitl_transit"] {
        let sql = format!(
            "SELECT (SELECT count(*) FROM main.{table}) != (SELECT count(*) FROM saved.{table}) OR EXISTS(SELECT * FROM main.{table} EXCEPT SELECT * FROM saved.{table}) OR EXISTS(SELECT * FROM saved.{table} EXCEPT SELECT * FROM main.{table})"
        );
        if tx
            .query_row(&sql, [], |r| r.get::<_, bool>(0))
            .map_err(|_| Error::Unavailable)?
        {
            return Err(Error::Conflict);
        }
    }
    tx.execute_batch(V2_UPGRADE)
        .map_err(|_| Error::Unavailable)?;
    let check: String = tx
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|_| Error::Unavailable)?;
    if check != "ok" || !lease.valid_for(runtime) {
        return Err(Error::Conflict);
    }
    tx.commit().map_err(|_| Error::Unavailable)?;
    db.execute_batch("DETACH DATABASE saved")
        .map_err(|_| Error::Unavailable)?;
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub struct Command {
    pub tenant: String,
    pub channel: String,
    pub node: String,
    pub session_ref: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub human: String,
    pub human_membership: String,
    pub kind: String,
    pub interaction: String,
    pub revision: i64,
    pub fingerprint: String,
    pub operation: String,
    pub expires_at: i64,
    pub answer_json: String,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Grant {
    pub tenant: String,
    pub node: String,
    pub grant_id: String,
    pub revision: i64,
    pub channel: String,
    pub session_ref: String,
    pub owner: String,
    pub owner_membership: String,
    pub expires_at: i64,
    pub enabled: bool,
    pub can_read: bool,
    pub can_answer: bool,
    pub server_durable: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    pub tenant: String,
    pub node: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub channel: String,
    pub session_ref: String,
    pub kind: String,
    pub interaction: String,
    pub revision: i64,
    pub fingerprint: String,
    pub observed_at: i64,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Lease {
    pub command: Command,
    pub epoch: i64,
    pub expires_at: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Denied,
    Invalid,
    Conflict,
    Unavailable,
}
/// All implementations must use authenticated user and Node credentials, recheck
/// current membership and Channel, and require an explicit live server_durable
/// grant. An untrusted request body alone is never authorization.
pub trait Authority {
    fn authorize_enqueue(&self, command: &Command) -> Result<(), Error>;
    fn authorize_claim(&self, command: &Command) -> Result<(), Error>;
}
pub struct Queue {
    db: Mutex<Connection>,
}
impl Queue {
    /// Create a complete, private same-directory staging database, then publish
    /// without replacing a target. A crash before publication leaves only an
    /// untrusted uniquely named staging file, never a partial canonical store.
    pub fn initialize(path: &Path) -> Result<Self, Error> {
        Self::initialize_with(path, || Ok(()))
    }
    fn initialize_with(
        path: &Path,
        before_publish: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Self, Error> {
        Self::initialize_version_with(path, false, before_publish)
    }
    /// Create a new v2 store only; never migrate or replace an existing store.
    pub fn initialize_v2(path: &Path) -> Result<Self, Error> {
        Self::initialize_version_with(path, true, || Ok(()))
    }
    fn initialize_version_with(
        path: &Path,
        v2: bool,
        before_publish: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Self, Error> {
        use std::os::unix::fs::OpenOptionsExt;
        if !path.is_absolute() {
            return Err(Error::Invalid);
        }
        let parent = path.parent().ok_or(Error::Invalid)?;
        crate::directory(parent).map_err(|_| Error::Invalid)?;
        let staging = parent.join(format!(".native-human-stage-{}", uuid::Uuid::new_v4()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&staging)
            .map_err(|_| Error::Unavailable)?;
        let guard = Cleanup(staging.clone());
        let db = Connection::open_with_flags(&staging, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| Error::Unavailable)?;
        db.execute_batch(SCHEMA).map_err(|_| Error::Unavailable)?;
        if v2 {
            db.execute_batch(V2_UPGRADE).map_err(|_| Error::Unavailable)?;
        }
        let integrity: String = db
            .pragma_query_value(None, "integrity_check", |r| r.get(0))
            .map_err(|_| Error::Unavailable)?;
        if integrity != "ok" {
            return Err(Error::Unavailable);
        }
        drop(db);
        file.sync_all().map_err(|_| Error::Unavailable)?;
        drop(file);
        // Strict reopen validates application id, version and complete schema.
        drop(Self::open(&staging)?);
        before_publish()?;
        std::fs::hard_link(&staging, path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Conflict
            } else {
                Error::Unavailable
            }
        })?;
        std::fs::remove_file(&staging).map_err(|_| Error::Unavailable)?;
        drop(guard);
        std::fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|_| Error::Unavailable)?;
        Self::open(path)
    }
    /// Only accept an explicitly initialized or migrated v2 store.
    pub fn open_v2(path: &Path) -> Result<Self, Error> {
        let queue = Self::open(path)?;
        let version = queue.db.lock().map_err(|_| Error::Unavailable)?
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Error::Unavailable)?;
        if version != 2 { return Err(Error::Invalid); }
        Ok(queue)
    }
    pub fn open(path: &Path) -> Result<Self, Error> {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::symlink_metadata(path).map_err(|_| Error::Unavailable)?;
        if !path.is_absolute() || !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 {
            return Err(Error::Invalid);
        }
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            match std::fs::symlink_metadata(name) {
                Ok(m) if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 => {
                    return Err(Error::Invalid);
                }
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err(Error::Unavailable),
            }
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| Error::Unavailable)?;
        let version = db
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Error::Unavailable)?;
        if db
            .pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))
            .map_err(|_| Error::Unavailable)?
            != 1346914385
            || !matches!(version, 1 | 2)
        {
            return Err(Error::Unavailable);
        }
        let expected = Connection::open_in_memory().map_err(|_| Error::Unavailable)?;
        expected
            .execute_batch(SCHEMA)
            .map_err(|_| Error::Unavailable)?;
        if version == 2 {
            expected
                .execute_batch(V2_UPGRADE)
                .map_err(|_| Error::Unavailable)?;
        }
        if Self::schema(&db)? != Self::schema(&expected)? {
            return Err(Error::Unavailable);
        }
        db.execute_batch("PRAGMA secure_delete=ON;")
            .map_err(|_| Error::Unavailable)?;
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .map_err(|_| Error::Unavailable)?;
        if mode != "delete" {
            return Err(Error::Unavailable);
        }
        Ok(Self { db: Mutex::new(db) })
    }
    /// Caller is the currently authenticated owner Node, bound to the given tenant and membership.
    pub fn publish_grant(&self, g: &Grant) -> Result<(), Error> {
        if [
            &g.tenant,
            &g.node,
            &g.grant_id,
            &g.channel,
            &g.session_ref,
            &g.owner,
            &g.owner_membership,
        ]
        .iter()
        .any(|v| v.is_empty() || v.len() > 512)
            || g.revision < 1
            || g.expires_at < 1
        {
            return Err(Error::Invalid);
        }
        let mut db = self.db.lock().map_err(|_| Error::Unavailable)?;
        // v2 grant changes must include the explicit ephemeral capability and
        // therefore go through SecretTransitService::publish_grant.
        if db
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Error::Unavailable)?
            != 1
        {
            return Err(Error::Denied);
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let old: Option<(i64,String,String,String,String,i64,bool,bool,bool,bool)> = tx.query_row("SELECT revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3",params![g.tenant,g.node,g.grant_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?))).optional().map_err(|_|Error::Unavailable)?;
        if let Some((
            rev,
            ch,
            session,
            owner,
            membership,
            expires,
            enabled,
            read,
            answer,
            durable,
        )) = old
        {
            if rev > g.revision
                || (rev == g.revision
                    && (ch != g.channel
                        || session != g.session_ref
                        || owner != g.owner
                        || membership != g.owner_membership
                        || expires != g.expires_at
                        || enabled != g.enabled
                        || read != g.can_read
                        || answer != g.can_answer
                        || durable != g.server_durable))
            {
                return Err(Error::Conflict);
            }
            if owner != g.owner || membership != g.owner_membership {
                return Err(Error::Denied);
            }
        }
        tx.execute("INSERT INTO hitl_grants(tenant,node,grant_id,revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) ON CONFLICT(tenant,node,grant_id) DO UPDATE SET revision=excluded.revision,channel=excluded.channel,session_ref=excluded.session_ref,expires_at=excluded.expires_at,enabled=excluded.enabled,can_read=excluded.can_read,can_answer=excluded.can_answer,server_durable=excluded.server_durable",params![g.tenant,g.node,g.grant_id,g.revision,g.channel,g.session_ref,g.owner,g.owner_membership,g.expires_at,g.enabled,g.can_read,g.can_answer,g.server_durable]).map_err(|_|Error::Unavailable)?;
        tx.commit().map_err(|_| Error::Unavailable)?;
        Ok(())
    }
    fn schema(db: &Connection) -> Result<Vec<(String, String, String)>, Error> {
        let mut q=db.prepare("SELECT type,name,coalesce(sql,'') FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").map_err(|_|Error::Unavailable)?;
        let rows = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|_| Error::Unavailable)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| Error::Unavailable)
    }
    pub fn grant_allows(&self, c: &Command, now: i64) -> Result<bool, Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        grant_allows(&db, c, now)
    }
    /// Only a Node-authenticated adapter can publish opaque, non-content references.
    pub fn publish_card(&self, c: &Card, now: i64) -> Result<(), Error> {
        if [
            &c.tenant,
            &c.node,
            &c.grant_id,
            &c.channel,
            &c.session_ref,
            &c.kind,
            &c.interaction,
            &c.fingerprint,
        ]
        .iter()
        .any(|v| v.is_empty() || v.len() > 512)
            || !matches!(c.kind.as_str(), "approval" | "question")
            || c.revision < 1
            || c.grant_revision < 1
            || c.observed_at > now
            || c.observed_at < now - 300
        {
            return Err(Error::Invalid);
        }
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let allowed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3 AND revision=?4 AND channel=?5 AND session_ref=?6 AND enabled=1 AND can_read=1 AND expires_at>?7)",params![c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,now],|r|r.get(0)).map_err(|_|Error::Unavailable)?;
        if !allowed {
            return Err(Error::Denied);
        }
        let old:Option<(i64,String)>=db.query_row("SELECT revision,fingerprint FROM hitl_cards WHERE tenant=?1 AND node=?2 AND grant_id=?3 AND kind=?4 AND interaction=?5",params![c.tenant,c.node,c.grant_id,c.kind,c.interaction],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|Error::Unavailable)?;
        if old.is_some_and(|(revision, fingerprint)| {
            revision > c.revision || (revision == c.revision && fingerprint != c.fingerprint)
        }) {
            return Err(Error::Conflict);
        }
        db.execute("INSERT INTO hitl_cards VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(tenant,node,grant_id,kind,interaction) DO UPDATE SET grant_revision=excluded.grant_revision,channel=excluded.channel,session_ref=excluded.session_ref,revision=excluded.revision,fingerprint=excluded.fingerprint,observed_at=excluded.observed_at WHERE excluded.revision>hitl_cards.revision OR (excluded.revision=hitl_cards.revision AND excluded.fingerprint=hitl_cards.fingerprint)",params![c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,c.kind,c.interaction,c.revision,c.fingerprint,c.observed_at]).map_err(|_|Error::Unavailable)?;
        Ok(())
    }
    /// Adapter must authenticate the owner and require live Channel access.
    pub fn cards(
        &self,
        tenant: &str,
        owner: &str,
        membership: &str,
        channel: &str,
        now: i64,
    ) -> Result<Vec<Card>, Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let mut q=db.prepare("SELECT c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,c.kind,c.interaction,c.revision,c.fingerprint,c.observed_at FROM hitl_cards c JOIN hitl_grants g ON g.tenant=c.tenant AND g.node=c.node AND g.grant_id=c.grant_id AND g.revision=c.grant_revision WHERE c.tenant=?1 AND c.channel=?2 AND g.owner=?3 AND g.owner_membership=?4 AND g.enabled=1 AND g.can_read=1 AND g.expires_at>?5 ORDER BY c.observed_at DESC LIMIT 500").map_err(|_|Error::Unavailable)?;
        let rows = q
            .query_map(params![tenant, channel, owner, membership, now], |r| {
                Ok(Card {
                    tenant: r.get(0)?,
                    node: r.get(1)?,
                    grant_id: r.get(2)?,
                    grant_revision: r.get(3)?,
                    channel: r.get(4)?,
                    session_ref: r.get(5)?,
                    kind: r.get(6)?,
                    interaction: r.get(7)?,
                    revision: r.get(8)?,
                    fingerprint: r.get(9)?,
                    observed_at: r.get(10)?,
                })
            })
            .map_err(|_| Error::Unavailable)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| Error::Unavailable)
    }
    pub fn read_scope_allowed(
        &self,
        c: &crate::native_human_read::Scope,
        now: i64,
    ) -> Result<bool, Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        db.query_row("SELECT EXISTS(SELECT 1 FROM hitl_cards c JOIN hitl_grants g ON g.tenant=c.tenant AND g.node=c.node AND g.grant_id=c.grant_id AND g.revision=c.grant_revision WHERE c.tenant=?1 AND c.channel=?2 AND c.node=?3 AND c.session_ref=?4 AND c.grant_id=?5 AND c.grant_revision=?6 AND c.kind=?7 AND c.interaction=?8 AND c.revision=?9 AND c.fingerprint=?10 AND g.owner=?11 AND g.owner_membership=?12 AND g.enabled=1 AND g.can_read=1 AND g.expires_at>?13)",params![c.tenant,c.channel,c.node,c.session_ref,c.grant_id,c.grant_revision,c.kind,c.interaction,c.revision,c.fingerprint,c.human,c.human_membership,now],|r|r.get(0)).map_err(|_|Error::Unavailable)
    }
    pub fn enqueue(&self, authority: &impl Authority, c: &Command, proof: crate::native_human_read::AuthorizedDurableAnswer, now: i64) -> Result<(), Error> {
        proof.verify(c, now).map_err(|_| Error::Denied)?;
        if [
            &c.tenant,
            &c.channel,
            &c.node,
            &c.session_ref,
            &c.grant_id,
            &c.human,
            &c.human_membership,
            &c.kind,
            &c.interaction,
            &c.fingerprint,
            &c.operation,
        ]
        .iter()
        .any(|v| v.is_empty() || v.len() > 512)
            || !matches!(c.kind.as_str(), "approval" | "question")
            || c.grant_revision < 1
            || c.revision < 1
            || c.answer_json.is_empty()
            || c.answer_json.len() > 16384
            || !valid_answer(&c.kind, &c.answer_json)
            || c.expires_at <= now
            || c.expires_at - now > 600
        {
            return Err(Error::Invalid);
        }
        authority.authorize_enqueue(c)?;
        let mut db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| Error::Unavailable)?;
        if !grant_allows(&tx, c, now)? {
            return Err(Error::Denied);
        }
        let bound:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM hitl_cards WHERE tenant=?1 AND node=?2 AND grant_id=?3 AND grant_revision=?4 AND channel=?5 AND session_ref=?6 AND kind=?7 AND interaction=?8 AND revision=?9 AND fingerprint=?10)",params![c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,c.kind,c.interaction,c.revision,c.fingerprint],|r|r.get(0)).map_err(|_|Error::Unavailable)?;
        if !bound {
            return Err(Error::Conflict);
        }
        tx.execute("INSERT INTO hitl_transit(tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,state,epoch,lease_until) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,'queued',0,0)",params![c.tenant,c.channel,c.node,c.session_ref,c.grant_id,c.grant_revision,c.human,c.human_membership,c.kind,c.interaction,c.revision,c.fingerprint,c.operation,c.expires_at,c.answer_json]).map_err(|e|if matches!(e,rusqlite::Error::SqliteFailure(ref e,_) if e.code==rusqlite::ErrorCode::ConstraintViolation) {Error::Conflict} else {Error::Unavailable})?;
        tx.commit().map_err(|_| Error::Unavailable)?;
        Ok(())
    }
    /// Node identity is derived from its verified machine credential, not body.
    pub fn claim(
        &self,
        authority: &impl Authority,
        tenant: &str,
        node: &str,
        now: i64,
    ) -> Result<Option<Lease>, Error> {
        let mut db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        expire(&tx, now)?;
        let found=tx.query_row("SELECT tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,epoch FROM hitl_transit WHERE tenant=?1 AND node=?2 AND state='queued' AND payload IS NOT NULL AND expires_at>?3 ORDER BY rowid LIMIT 1",params![tenant,node,now],|r| Ok((Command{tenant:r.get(0)?,channel:r.get(1)?,node:r.get(2)?,session_ref:r.get(3)?,grant_id:r.get(4)?,grant_revision:r.get(5)?,human:r.get(6)?,human_membership:r.get(7)?,kind:r.get(8)?,interaction:r.get(9)?,revision:r.get(10)?,fingerprint:r.get(11)?,operation:r.get(12)?,expires_at:r.get(13)?,answer_json:r.get(14)?},r.get::<_,i64>(15)?))).optional().map_err(|_|Error::Unavailable)?;
        let Some((c, epoch)) = found else {
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Ok(None);
        };
        let auth = authority.authorize_claim(&c);
        if matches!(auth, Err(Error::Unavailable)) {
            return Err(Error::Unavailable);
        }
        if auth.is_err() || !grant_allows(&tx, &c, now)? {
            tx.execute("UPDATE hitl_transit SET state='denied',payload=NULL WHERE tenant=?1 AND operation=?2",params![tenant,c.operation]).map_err(|_|Error::Unavailable)?;
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Err(Error::Denied);
        }
        let epoch = epoch.checked_add(1).ok_or(Error::Unavailable)?;
        let until = (now + 60).min(c.expires_at);
        tx.execute("UPDATE hitl_transit SET state='leased',epoch=?1,lease_until=?2 WHERE tenant=?3 AND operation=?4 AND state='queued'",params![epoch,until,tenant,c.operation]).map_err(|_|Error::Unavailable)?;
        tx.commit().map_err(|_| Error::Unavailable)?;
        Ok(Some(Lease {
            command: c,
            epoch,
            expires_at: until,
        }))
    }
    /// Must complete immediately before Node initiates its local side effect.
    pub fn start(
        &self,
        authority: &impl Authority,
        tenant: &str,
        node: &str,
        operation: &str,
        epoch: i64,
        now: i64,
    ) -> Result<(), Error> {
        let mut db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let c=tx.query_row("SELECT tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload FROM hitl_transit WHERE tenant=?1 AND node=?2 AND operation=?3 AND epoch=?4 AND state='leased' AND lease_until>?5 AND expires_at>?5",params![tenant,node,operation,epoch,now],|r| Ok(Command{tenant:r.get(0)?,channel:r.get(1)?,node:r.get(2)?,session_ref:r.get(3)?,grant_id:r.get(4)?,grant_revision:r.get(5)?,human:r.get(6)?,human_membership:r.get(7)?,kind:r.get(8)?,interaction:r.get(9)?,revision:r.get(10)?,fingerprint:r.get(11)?,operation:r.get(12)?,expires_at:r.get(13)?,answer_json:r.get(14)?})).optional().map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let auth = authority.authorize_claim(&c);
        if matches!(auth, Err(Error::Unavailable)) {
            return Err(Error::Unavailable);
        }
        if auth.is_err() || !grant_allows(&tx, &c, now)? {
            tx.execute("UPDATE hitl_transit SET state='denied',payload=NULL WHERE tenant=?1 AND operation=?2",params![tenant,operation]).map_err(|_|Error::Unavailable)?;
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Err(Error::Denied);
        }
        let n=tx.execute("UPDATE hitl_transit SET state='started',payload=NULL WHERE tenant=?1 AND node=?2 AND operation=?3 AND epoch=?4 AND state='leased' AND lease_until>?5 AND expires_at>?5",params![tenant,node,operation,epoch,now]).map_err(|_|Error::Unavailable)?;
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().map_err(|_| Error::Unavailable)?;
        Ok(())
    }
    pub fn report(
        &self,
        tenant: &str,
        node: &str,
        operation: &str,
        epoch: i64,
        status: &str,
    ) -> Result<(), Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        let state = match status {
            "acknowledged" | "sentUnconfirmed" | "withdrawn" | "rejected" | "unknown" => status,
            _ => return Err(Error::Invalid),
        };
        let n=db.execute("UPDATE hitl_transit SET state=?1,payload=NULL WHERE tenant=?2 AND node=?3 AND operation=?4 AND epoch=?5 AND (state IN ('started','unknown','sentUnconfirmed') OR state=?1)",params![state,tenant,node,operation,epoch]).map_err(|_|Error::Unavailable)?;
        if n != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    /// Only authenticated, currently authorized adapters may expose this scope.
    pub fn status(
        &self,
        tenant: &str,
        node: &str,
        operation: &str,
    ) -> Result<Option<(String, i64)>, Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        db.query_row(
            "SELECT state,epoch FROM hitl_transit WHERE tenant=?1 AND node=?2 AND operation=?3",
            params![tenant, node, operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| Error::Unavailable)
    }
    pub fn human_status(
        &self,
        tenant: &str,
        channel: &str,
        human: &str,
        membership: &str,
        operation: &str,
    ) -> Result<Option<String>, Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        db.query_row("SELECT state FROM hitl_transit WHERE tenant=?1 AND channel=?2 AND human=?3 AND human_membership=?4 AND operation=?5",params![tenant,channel,human,membership,operation],|r|r.get(0)).optional().map_err(|_|Error::Unavailable)
    }
    pub fn sweep(&self, now: i64) -> Result<(), Error> {
        let db = self.db.lock().map_err(|_| Error::Unavailable)?;
        expire(&db, now)
    }
}
fn grant_allows(db: &Connection, c: &Command, now: i64) -> Result<bool, Error> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3 AND revision=?4 AND channel=?5 AND session_ref=?6 AND owner=?7 AND owner_membership=?8 AND enabled=1 AND can_answer=1 AND server_durable=1 AND expires_at>?9)",params![c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,c.human,c.human_membership,now],|r|r.get(0)).map_err(|_|Error::Unavailable)
}
fn valid_answer(kind: &str, text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let Some(o) = v.as_object() else { return false };
    match kind {
        "approval" => {
            if o.contains_key("questionnaireAnswers") { return valid_ephemeral_answer(kind, text); }
            o.len() == 1
                && matches!(
                    o.get("decision").and_then(|v| v.as_str()),
                    Some(
                        "allowedOnce"
                            | "allowedSession"
                            | "allowedAlways"
                            | "rejected"
                            | "cancelled"
                            | "skipped"
                    )
                )
        }
        "question" => {
            if o.keys().any(|k| k != "outcome" && k != "answers")
                || !matches!(
                    o.get("outcome").and_then(|v| v.as_str()),
                    Some("answered" | "skipped" | "cancelled" | "timedOut")
                )
            {
                return false;
            }
            match o.get("answers").and_then(|v| v.as_array()) {
                Some(items) if items.len() <= 64 => items.iter().all(|q| {
                    q.as_object().is_some_and(|o| {
                        o.keys()
                            .all(|k| matches!(k.as_str(), "questionId" | "selected" | "text"))
                            && o.get("questionId")
                                .and_then(|v| v.as_str())
                                .is_some_and(|id| !id.is_empty() && id.len() <= 512)
                            && o.get("selected").is_none_or(|v| {
                                v.as_array().is_some_and(|a| {
                                    a.len() <= 64
                                        && a.iter()
                                            .all(|x| x.as_str().is_some_and(|s| s.len() <= 4096))
                                })
                            })
                            && o.get("text")
                                .is_none_or(|v| v.as_str().is_some_and(|s| s.len() <= 4096))
                    })
                }),
                _ => false,
            }
        }
        _ => false,
    }
}
fn valid_ephemeral_answer(kind: &str, text: &str) -> bool {
    if kind != "approval" {
        return valid_answer(kind, text);
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let Some(o) = v.as_object() else {
        return false;
    };
    if o.keys()
        .any(|k| k != "decision" && k != "questionnaireAnswers")
        || !o.get("decision").and_then(|v| v.as_str()).is_some_and(|s| {
            matches!(
                s,
                "allowedOnce"
                    | "allowedSession"
                    | "allowedAlways"
                    | "rejected"
                    | "cancelled"
                    | "skipped"
            )
        })
    {
        return false;
    }
    let Some(items) = o.get("questionnaireAnswers").and_then(|v| v.as_array()) else {
        return false;
    };
    if items.len() > 64 {
        return false;
    }
    items.iter().all(|item| {
        item.as_object().is_some_and(|a| {
            a.keys()
                .all(|k| matches!(k.as_str(), "questionId" | "selected" | "text"))
                && a.get("questionId")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty() && s.len() <= 512)
                && a.get("selected").is_none_or(|v| {
                    v.as_array().is_some_and(|x| {
                        x.len() <= 64
                            && x.iter()
                                .all(|v| v.as_str().is_some_and(|s| s.len() <= 4096))
                    })
                })
                && a.get("text")
                    .is_none_or(|v| v.as_str().is_some_and(|s| s.len() <= 4096))
        })
    })
}
fn expire(db: &Connection, now: i64) -> Result<(), Error> {
    // A lease can be reissued only before started; the prior epoch cannot start.
    db.execute("UPDATE hitl_transit SET state='queued' WHERE state='leased' AND payload IS NOT NULL AND lease_until<=?1 AND expires_at>?1",[now]).map_err(|_|Error::Unavailable)?;
    db.execute("UPDATE hitl_transit SET state=CASE WHEN state='started' THEN 'unknown' ELSE 'expired' END,payload=NULL WHERE expires_at<=?1 AND state IN ('queued','leased','started') AND (payload IS NOT NULL OR state='started')",[now]).map_err(|_|Error::Unavailable)?;
    Ok(())
}

/// One root-wide owner of all volatile answers. The exclusive lease is moved
/// into this object, preventing independently constructed service instances.
pub struct SecretTransitService {
    lease: crate::maintenance::NativeHumanExclusiveLease,
    tenants: Mutex<std::collections::HashMap<String, SecretTenant>>,
    max_entries: usize,
    max_bytes: usize,
}
/// A claimed secret can only be consumed once; it is never Debug or Clone.
pub struct SecretLease {
    pub command: Command,
    pub epoch: i64,
    pub expires_at: i64,
    answer: String,
}
impl SecretLease {
    pub fn into_parts(self) -> (Command, i64, i64, String) {
        (self.command, self.epoch, self.expires_at, self.answer)
    }
}
struct SecretTenant {
    db: Connection,
    slots: std::collections::HashMap<String, (String, i64)>,
}
impl SecretTransitService {
    pub fn new(
        lease: crate::maintenance::NativeHumanExclusiveLease,
        max_entries: usize,
        max_bytes: usize,
    ) -> Result<Self, Error> {
        if max_entries == 0 || max_bytes == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            lease,
            tenants: Mutex::new(std::collections::HashMap::new()),
            max_entries,
            max_bytes,
        })
    }
    /// Caller must derive the grant owner and Node from authenticated context.
    pub fn publish_grant(
        &self,
        runtime: &crate::TenantRuntime,
        grant: &Grant,
        ephemeral: bool,
    ) -> Result<(), Error> {
        if grant.tenant != runtime.id.as_str()
            || grant.revision < 1
            || grant.expires_at < 1
            || [
                &grant.node,
                &grant.grant_id,
                &grant.channel,
                &grant.session_ref,
                &grant.owner,
                &grant.owner_membership,
            ]
            .iter()
            .any(|s| s.is_empty() || s.len() > 512)
        {
            return Err(Error::Invalid);
        }
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let old: Option<(i64,String,String,String,String,i64,bool,bool,bool,bool,bool)> = tx.query_row("SELECT revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable,server_ephemeral FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3",params![grant.tenant,grant.node,grant.grant_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?))).optional().map_err(|_| Error::Unavailable)?;
        if let Some((
            rev,
            ch,
            s,
            owner,
            member,
            expires,
            enabled,
            read,
            answer,
            durable,
            old_ephemeral,
        )) = old
        {
            if owner != grant.owner || member != grant.owner_membership {
                return Err(Error::Denied);
            }
            if rev > grant.revision
                || (rev == grant.revision
                    && (ch != grant.channel
                        || s != grant.session_ref
                        || expires != grant.expires_at
                        || enabled != grant.enabled
                        || read != grant.can_read
                        || answer != grant.can_answer
                        || durable != grant.server_durable
                        || old_ephemeral != ephemeral))
            {
                return Err(Error::Conflict);
            }
        }
        tx.execute("INSERT INTO hitl_grants(tenant,node,grant_id,revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable,server_ephemeral) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14) ON CONFLICT(tenant,node,grant_id) DO UPDATE SET revision=excluded.revision,channel=excluded.channel,session_ref=excluded.session_ref,expires_at=excluded.expires_at,enabled=excluded.enabled,can_read=excluded.can_read,can_answer=excluded.can_answer,server_durable=excluded.server_durable,server_ephemeral=excluded.server_ephemeral",params![grant.tenant,grant.node,grant.grant_id,grant.revision,grant.channel,grant.session_ref,grant.owner,grant.owner_membership,grant.expires_at,grant.enabled,grant.can_read,grant.can_answer,grant.server_durable,ephemeral]).map_err(|_| Error::Unavailable)?;
        tx.commit().map_err(|_| Error::Unavailable)
    }
    fn tenant<'a>(
        &self,
        all: &'a mut std::collections::HashMap<String, SecretTenant>,
        runtime: &crate::TenantRuntime,
    ) -> Result<&'a mut SecretTenant, Error> {
        if !self.lease.valid_for(runtime) {
            return Err(Error::Denied);
        }
        let tenant = runtime.id.as_str().to_owned();
        if !all.contains_key(&tenant) {
            runtime.open_database().map_err(|_| Error::Unavailable)?;
            let path = runtime
                .root
                .join("tenants")
                .join(&tenant)
                .join("native-human-transit.sqlite3");
            // Reuse the ordinary strict file, sidecar, schema and journal checks.
            let db = Queue::open(&path)?
                .db
                .into_inner()
                .map_err(|_| Error::Unavailable)?;
            if db
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .map_err(|_| Error::Unavailable)?
                != 2
            {
                return Err(Error::Invalid);
            }
            db.execute_batch("PRAGMA secure_delete=ON; UPDATE hitl_transit SET state='not_sent',payload=NULL WHERE transit_mode='ephemeral' AND state IN ('queued','leased'); UPDATE hitl_transit SET state='unknown',payload=NULL WHERE transit_mode='ephemeral' AND state='started';").map_err(|_| Error::Unavailable)?;
            all.insert(
                tenant.clone(),
                SecretTenant {
                    db,
                    slots: std::collections::HashMap::new(),
                },
            );
        }
        all.get_mut(&tenant).ok_or(Error::Unavailable)
    }
    pub fn enqueue(
        &self,
        runtime: &crate::TenantRuntime,
        authority: &impl Authority,
        c: &Command,
        answer: crate::native_human_read::AuthorizedEphemeralAnswer,
        now: i64,
    ) -> Result<(), Error> {
        if c.tenant != runtime.id.as_str()
            || !c.answer_json.is_empty()
            || c.operation.is_empty()
            || c.operation.len() > 512
            || c.expires_at <= now
            || c.expires_at - now > 30
        {
            return Err(Error::Invalid);
        }
        let value = answer.into_answer(c, now).map_err(|_| Error::Denied)?;
        if value.len() > 16384 || !valid_ephemeral_answer(&c.kind, &value) {
            return Err(Error::Invalid);
        }
        authority.authorize_enqueue(c)?;
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let count: usize = all.values().map(|x| x.slots.len()).sum();
        let bytes: usize = all
            .values()
            .flat_map(|x| x.slots.values())
            .map(|(v, _)| v.len())
            .sum();
        if count >= self.max_entries || bytes.saturating_add(value.len()) > self.max_bytes {
            return Err(Error::Unavailable);
        }
        let state = self.tenant(&mut all, runtime)?;
        if !ephemeral_allowed(&state.db, c, now)? {
            return Err(Error::Denied);
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        tx.execute("INSERT INTO hitl_transit(tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,state,epoch,lease_until,transit_mode) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,NULL,'queued',0,0,'ephemeral')", params![c.tenant,c.channel,c.node,c.session_ref,c.grant_id,c.grant_revision,c.human,c.human_membership,c.kind,c.interaction,c.revision,c.fingerprint,c.operation,c.expires_at]).map_err(|e| if matches!(e,rusqlite::Error::SqliteFailure(ref e,_) if e.code==rusqlite::ErrorCode::ConstraintViolation) {Error::Conflict} else {Error::Unavailable})?;
        state
            .slots
            .insert(c.operation.clone(), (value, c.expires_at));
        if tx.commit().is_err() {
            state.slots.remove(&c.operation);
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    pub fn claim(
        &self,
        runtime: &crate::TenantRuntime,
        authority: &impl Authority,
        node: &str,
        now: i64,
    ) -> Result<Option<SecretLease>, Error> {
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        state.db.execute("UPDATE hitl_transit SET state='not_sent' WHERE transit_mode='ephemeral' AND ((state='queued' AND expires_at<=?1) OR (state='leased' AND lease_until<=?1))", [now]).map_err(|_| Error::Unavailable)?;
        state.slots.retain(|_, (_, until)| *until > now);
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let found = tx.query_row("SELECT tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,epoch FROM hitl_transit WHERE tenant=?1 AND node=?2 AND transit_mode='ephemeral' AND state='queued' ORDER BY rowid LIMIT 1", params![runtime.id.as_str(),node], |r| Ok((read_secret_command(r)?,r.get::<_,i64>(14)?))).optional().map_err(|_| Error::Unavailable)?;
        let Some((c, old_epoch)) = found else {
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Ok(None);
        };
        let auth = authority.authorize_claim(&c);
        if matches!(auth, Err(Error::Unavailable)) {
            return Err(Error::Unavailable);
        }
        if auth.is_err() || !ephemeral_allowed(&tx, &c, now)? {
            tx.execute("UPDATE hitl_transit SET state='denied' WHERE tenant=?1 AND operation=?2 AND state='queued'",params![c.tenant,c.operation]).map_err(|_| Error::Unavailable)?;
            state.slots.remove(&c.operation);
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Err(Error::Denied);
        }
        let Some((value, until)) = state.slots.remove(&c.operation) else {
            tx.execute("UPDATE hitl_transit SET state='not_sent' WHERE tenant=?1 AND operation=?2 AND state='queued'",params![c.tenant,c.operation]).map_err(|_| Error::Unavailable)?;
            tx.commit().map_err(|_| Error::Unavailable)?;
            return Ok(None);
        };
        if until <= now {
            return Err(Error::Conflict);
        }
        let epoch = old_epoch.checked_add(1).ok_or(Error::Unavailable)?;
        let deadline = c.expires_at.min(now + 30);
        tx.execute("UPDATE hitl_transit SET state='leased',epoch=?1,lease_until=?2 WHERE tenant=?3 AND operation=?4 AND state='queued'",params![epoch,deadline,c.tenant,c.operation]).map_err(|_| Error::Unavailable)?;
        tx.commit().map_err(|_| Error::Unavailable)?;
        Ok(Some(SecretLease {
            command: c,
            epoch,
            expires_at: deadline,
            answer: value,
        }))
    }
    pub fn start(
        &self,
        runtime: &crate::TenantRuntime,
        authority: &impl Authority,
        node: &str,
        operation: &str,
        epoch: i64,
        now: i64,
    ) -> Result<(), Error> {
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let c = tx.query_row("SELECT tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at FROM hitl_transit WHERE tenant=?1 AND node=?2 AND operation=?3 AND transit_mode='ephemeral' AND state='leased' AND epoch=?4 AND lease_until>?5 AND expires_at>?5",params![runtime.id.as_str(),node,operation,epoch,now],read_secret_command).optional().map_err(|_| Error::Unavailable)?.ok_or(Error::Conflict)?;
        authority.authorize_claim(&c)?;
        if !ephemeral_allowed(&tx, &c, now)? {
            return Err(Error::Denied);
        }
        let changed = tx.execute("UPDATE hitl_transit SET state='started' WHERE tenant=?1 AND node=?2 AND operation=?3 AND epoch=?4 AND state='leased'",params![c.tenant,node,operation,epoch]).map_err(|_| Error::Unavailable)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().map_err(|_| Error::Unavailable)
    }
    pub fn report(
        &self,
        runtime: &crate::TenantRuntime,
        node: &str,
        operation: &str,
        epoch: i64,
        status: &str,
    ) -> Result<(), Error> {
        if !matches!(
            status,
            "acknowledged" | "sentUnconfirmed" | "withdrawn" | "rejected" | "unknown"
        ) {
            return Err(Error::Invalid);
        }
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        let changed = state.db.execute("UPDATE hitl_transit SET state=?1 WHERE tenant=?2 AND node=?3 AND operation=?4 AND epoch=?5 AND transit_mode='ephemeral' AND (state IN ('started','unknown','sentUnconfirmed') OR state=?1)",params![status,runtime.id.as_str(),node,operation,epoch]).map_err(|_| Error::Unavailable)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub fn status(
        &self,
        runtime: &crate::TenantRuntime,
        node: &str,
        operation: &str,
    ) -> Result<Option<(String, i64)>, Error> {
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        state.db.query_row("SELECT state,epoch FROM hitl_transit WHERE tenant=?1 AND node=?2 AND operation=?3 AND transit_mode='ephemeral'",params![runtime.id.as_str(),node,operation],|r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_| Error::Unavailable)
    }
    pub fn human_status(
        &self,
        runtime: &crate::TenantRuntime,
        channel: &str,
        human: &str,
        membership: &str,
        operation: &str,
    ) -> Result<Option<String>, Error> {
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        let state = self.tenant(&mut all, runtime)?;
        state.db.query_row("SELECT state FROM hitl_transit WHERE tenant=?1 AND channel=?2 AND human=?3 AND human_membership=?4 AND operation=?5 AND transit_mode='ephemeral'",params![runtime.id.as_str(),channel,human,membership,operation],|r|r.get(0)).optional().map_err(|_| Error::Unavailable)
    }
    pub fn sweep(&self, now: i64) -> Result<(), Error> {
        let mut all = self.tenants.lock().map_err(|_| Error::Unavailable)?;
        for state in all.values_mut() {
            state.db.execute("UPDATE hitl_transit SET state=CASE WHEN state='started' THEN 'unknown' ELSE 'not_sent' END WHERE transit_mode='ephemeral' AND ((state IN ('queued','started') AND expires_at<=?1) OR (state='leased' AND lease_until<=?1))",[now]).map_err(|_| Error::Unavailable)?;
            state.slots.retain(|_, (_, expires)| *expires > now);
        }
        Ok(())
    }
}
fn read_secret_command(r: &rusqlite::Row<'_>) -> rusqlite::Result<Command> {
    Ok(Command {
        tenant: r.get(0)?,
        channel: r.get(1)?,
        node: r.get(2)?,
        session_ref: r.get(3)?,
        grant_id: r.get(4)?,
        grant_revision: r.get(5)?,
        human: r.get(6)?,
        human_membership: r.get(7)?,
        kind: r.get(8)?,
        interaction: r.get(9)?,
        revision: r.get(10)?,
        fingerprint: r.get(11)?,
        operation: r.get(12)?,
        expires_at: r.get(13)?,
        answer_json: String::new(),
    })
}
fn ephemeral_allowed(db: &Connection, c: &Command, now: i64) -> Result<bool, Error> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM hitl_grants g JOIN hitl_cards k ON k.tenant=g.tenant AND k.node=g.node AND k.grant_id=g.grant_id AND k.grant_revision=g.revision WHERE g.tenant=?1 AND g.node=?2 AND g.grant_id=?3 AND g.revision=?4 AND g.channel=?5 AND g.session_ref=?6 AND g.owner=?7 AND g.owner_membership=?8 AND g.enabled=1 AND g.can_read=1 AND g.can_answer=1 AND g.server_ephemeral=1 AND g.expires_at>?9 AND k.channel=?5 AND k.session_ref=?6 AND k.kind=?10 AND k.interaction=?11 AND k.revision=?12 AND k.fingerprint=?13)", params![c.tenant,c.node,c.grant_id,c.grant_revision,c.channel,c.session_ref,c.human,c.human_membership,now,c.kind,c.interaction,c.revision,c.fingerprint], |r| r.get(0)).map_err(|_| Error::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Auth(bool);
    impl Authority for Auth {
        fn authorize_enqueue(&self, c: &Command) -> Result<(), Error> {
            if self.0
                && c.human == "owner"
                && c.tenant == "tenant"
                && c.channel == "channel"
                && c.grant_id == "grant"
            {
                Ok(())
            } else {
                Err(Error::Denied)
            }
        }
        fn authorize_claim(&self, c: &Command) -> Result<(), Error> {
            self.authorize_enqueue(c)
        }
    }
    fn command() -> Command {
        Command {
            tenant: "tenant".into(),
            channel: "channel".into(),
            node: "node".into(),
            session_ref: "session-ref".into(),
            grant_id: "grant".into(),
            grant_revision: 1,
            human: "owner".into(),
            human_membership: "membership".into(),
            kind: "approval".into(),
            interaction: "approval".into(),
            revision: 1,
            fingerprint: "fingerprint".into(),
            operation: "op".into(),
            expires_at: 200,
            answer_json: "{\"decision\":\"allowedOnce\"}".into(),
        }
    }
    fn grant() -> Grant {
        Grant {
            tenant: "tenant".into(),
            node: "node".into(),
            grant_id: "grant".into(),
            revision: 1,
            channel: "channel".into(),
            session_ref: "session-ref".into(),
            owner: "owner".into(),
            owner_membership: "membership".into(),
            expires_at: 300,
            enabled: true,
            can_read: true,
            can_answer: true,
            server_durable: true,
        }
    }
    #[test]
    fn fresh_v2_is_atomic_strict_and_never_adopts_v1() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let fresh = dir.path().join("fresh.sqlite");
        assert!(Queue::initialize_version_with(&fresh, true, || Err(Error::Unavailable)).is_err());
        assert!(!fresh.exists());
        let v2 = Queue::initialize_v2(&fresh).unwrap();
        drop(v2);
        Queue::open_v2(&fresh).unwrap();
        let v1 = dir.path().join("v1.sqlite");
        drop(Queue::initialize(&v1).unwrap());
        let before = std::fs::read(&v1).unwrap();
        assert!(Queue::open_v2(&v1).is_err());
        assert!(Queue::initialize_v2(&v1).is_err());
        assert_eq!(std::fs::read(&v1).unwrap(), before);
        let db = Connection::open(&v1).unwrap();
        db.execute_batch(V2_UPGRADE).unwrap();
        let schema = |db: &Connection| {
            let mut stmt = db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").unwrap();
            stmt.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap()
        };
        assert_eq!(schema(&db), schema(&Connection::open(&fresh).unwrap()));
        let unknown = dir.path().join("unknown.sqlite");
        std::fs::write(&unknown, b"unknown").unwrap();
        std::fs::set_permissions(&unknown, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Queue::initialize_v2(&unknown).is_err());
        assert_eq!(std::fs::read(&unknown).unwrap(), b"unknown");
    }
    #[test]
    fn concurrent_fresh_v2_has_one_winner_and_complete_store() {
        use std::{os::unix::fs::PermissionsExt, sync::{Arc, Barrier}};
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("queue.sqlite");
        let barrier = Arc::new(Barrier::new(2));
        let tasks: Vec<_> = (0..2).map(|_| {
            let path=path.clone(); let barrier=barrier.clone();
            std::thread::spawn(move || { barrier.wait(); Queue::initialize_v2(&path).is_ok() })
        }).collect();
        assert_eq!(tasks.into_iter().map(|t| t.join().unwrap()).filter(|won| *won).count(),1);
        Queue::open_v2(&path).unwrap();
    }
    #[test]
    fn initialization_publishes_only_complete_store_and_never_adopts_unknown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let path = dir.path().join("queue.sqlite");
        assert!(matches!(
            Queue::initialize_with(&path, || Err(Error::Unavailable)),
            Err(Error::Unavailable)
        ));
        assert!(!path.exists());
        let q = Queue::initialize(&path).unwrap();
        drop(q);
        assert!(Queue::open(&path).is_ok());
        assert!(matches!(Queue::initialize(&path), Err(Error::Conflict)));
        let unknown = dir.path().join("unknown.sqlite");
        std::fs::write(&unknown, b"unknown").unwrap();
        std::fs::set_permissions(
            &unknown,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        assert!(matches!(Queue::initialize(&unknown), Err(Error::Conflict)));
        assert_eq!(std::fs::read(&unknown).unwrap(), b"unknown");
    }

    #[test]
    fn v2_upgrade_defaults_to_durable_and_rejects_ephemeral_payload() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(V2_UPGRADE).unwrap();
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);
        db.execute("INSERT INTO hitl_grants(tenant,node,grant_id,revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable) VALUES ('t','n','g',1,'c','s','h','m',100,1,1,1,1)", []).unwrap();
        assert_eq!(
            db.query_row("SELECT server_ephemeral FROM hitl_grants", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        let insert = "INSERT INTO hitl_transit(tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,state,transit_mode) VALUES ('t','c','n','s','g',1,'h','m','question','i',1,'f','op',100,?1,'queued','ephemeral')";
        assert!(db.execute(insert, [Some("secret")]).is_err());
        db.execute(insert, [None::<&str>]).unwrap();
        assert!(
            db.execute(
                "UPDATE hitl_transit SET payload='secret' WHERE operation='op'",
                []
            )
            .is_err()
        );
    }
    #[test]
    fn ephemeral_approval_uses_questionnaire_wire_without_expanding_durable_shape() {
        let answer = r#"{"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"secret","text":"synthetic"}]}"#;
        assert!(valid_ephemeral_answer("approval", answer));
        assert!(valid_answer("approval", answer)); // Shape only; durable admission also requires nonsecret proof.
        assert!(!valid_ephemeral_answer(
            "approval",
            r#"{"decision":"allowedOnce","questionnaireAnswers":[],"notes":"private"}"#
        ));
    }
    #[test]
    fn ephemeral_permission_requires_live_explicit_exact_grant_and_card() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(V2_UPGRADE).unwrap();
        db.execute("INSERT INTO hitl_grants(tenant,node,grant_id,revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable,server_ephemeral) VALUES ('tenant','node','grant',1,'channel','session-ref','owner','membership',150,1,1,1,1,0)",[]).unwrap();
        db.execute("INSERT INTO hitl_cards VALUES ('tenant','node','grant',1,'channel','session-ref','approval','approval',1,'fingerprint',100)",[]).unwrap();
        let c = command();
        assert!(!ephemeral_allowed(&db, &c, 100).unwrap());
        db.execute("UPDATE hitl_grants SET server_ephemeral=1", [])
            .unwrap();
        assert!(ephemeral_allowed(&db, &c, 100).unwrap());
        assert!(!ephemeral_allowed(&db, &c, 150).unwrap());
        let mut wrong = c.clone();
        wrong.fingerprint = "other".into();
        assert!(!ephemeral_allowed(&db, &wrong, 100).unwrap());
        wrong = c.clone();
        wrong.channel = "foreign".into();
        assert!(!ephemeral_allowed(&db, &wrong, 100).unwrap());
        db.execute("UPDATE hitl_grants SET enabled=0", []).unwrap();
        assert!(!ephemeral_allowed(&db, &c, 100).unwrap());
    }
    #[test]
    fn ephemeral_claim_is_single_use_and_started_reopens_unknown() {
        use std::os::unix::fs::PermissionsExt;
        struct ReadAuth;
        impl crate::native_human_read::Authority for ReadAuth {
            fn authorize(
                &self,
                _: &crate::native_human_read::Scope,
            ) -> Result<(), crate::native_human_read::Error> {
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = crate::TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let rt = catalog
            .bootstrap(&crate::TenantId::parse("tenant").unwrap())
            .unwrap();
        let q = rt.initialize_native_human_queue().unwrap();
        q.publish_grant(&grant()).unwrap();
        let mut c = command();
        c.kind = "question".into();
        c.interaction = "i".into();
        c.revision = 2;
        c.grant_revision = 2;
        c.fingerprint = "f".into();
        c.expires_at = 125;
        c.answer_json.clear();
        q.db.lock().unwrap().execute("INSERT INTO hitl_cards VALUES ('tenant','node','grant',2,'channel','session-ref','question','i',2,'f',100)", []).unwrap();
        drop(q);
        let maintenance =
            crate::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).unwrap();
        migrate_v1_to_v2(&rt, &maintenance, &dir.path().join("native-backup.sqlite")).unwrap();
        drop(maintenance);
        let lease = crate::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).unwrap();
        let service = SecretTransitService::new(lease, 4, 65536).unwrap();
        let mut opt_in = grant();
        opt_in.revision = 2;
        service.publish_grant(&rt, &opt_in, true).unwrap();
        let scope = crate::native_human_read::Scope {
            tenant: c.tenant.clone(),
            channel: c.channel.clone(),
            node: c.node.clone(),
            session_ref: c.session_ref.clone(),
            grant_id: c.grant_id.clone(),
            grant_revision: c.grant_revision,
            human: c.human.clone(),
            human_membership: c.human_membership.clone(),
            kind: c.kind.clone(),
            interaction: c.interaction.clone(),
            revision: c.revision,
            fingerprint: c.fingerprint.clone(),
        };
        let relay = crate::native_human_read::Relay::default();
        let id = relay.request(&ReadAuth, scope.clone(), 100).unwrap();
        let read = relay
            .claim(&ReadAuth, "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let card = r#"{"kind":"question","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"Password","secret":true,"allowFreeText":true}]}}"#;
        relay
            .complete(
                &ReadAuth,
                "tenant",
                "node",
                &id,
                read.epoch,
                card.into(),
                102,
            )
            .unwrap();
        relay
            .take(&ReadAuth, "tenant", "owner", "membership", &id, 103)
            .unwrap();
        let answer = serde_json::json!({"outcome":"answered","answers":[{"questionId":"q","text":"synthetic-secret-7813"}]});
        let authorized = relay
            .authorize_ephemeral_answer(&ReadAuth, &id, &scope, &answer, 104)
            .unwrap();
        service
            .enqueue(&rt, &Auth(true), &c, authorized, 104)
            .unwrap();
        let sent = service
            .claim(&rt, &Auth(true), "node", 105)
            .unwrap()
            .unwrap();
        let (_, epoch, _, value) = sent.into_parts();
        assert!(value.contains("synthetic-secret-7813"));
        assert!(
            service
                .claim(&rt, &Auth(true), "node", 106)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            service.start(&rt, &Auth(true), "node", "op", epoch + 1, 106),
            Err(Error::Conflict)
        );
        service
            .start(&rt, &Auth(true), "node", "op", epoch, 107)
            .unwrap();
        let db_path = rt
            .root
            .join("tenants")
            .join("tenant")
            .join("native-human-transit.sqlite3");
        let assert_no_secret = || {
            use sha2::{Digest, Sha256};
            let marker = b"synthetic-secret-7813";
            let digest = Sha256::digest(marker);
            let digest_hex = format!("{:x}", digest);
            for suffix in ["", "-wal", "-journal", "-shm"] {
                let file = std::path::PathBuf::from(format!("{}{suffix}", db_path.display()));
                let bytes = match std::fs::read(&file) {
                    Ok(bytes) => bytes,
                    Err(error) if suffix != "" && error.kind() == std::io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(error) => panic!(
                        "cannot read persistence artifact {}: {error}",
                        file.display()
                    ),
                };
                if suffix == "" {
                    assert!(!bytes.is_empty(), "empty main database {}", file.display());
                }
                assert!(!bytes.windows(marker.len()).any(|w| w == marker));
                assert!(!bytes.windows(digest.len()).any(|w| w == digest.as_slice()));
                assert!(
                    !bytes
                        .windows(digest_hex.len())
                        .any(|w| w == digest_hex.as_bytes())
                );
            }
        };
        assert_no_secret();
        drop(service);
        let lease = crate::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).unwrap();
        let service = SecretTransitService::new(lease, 4, 65536).unwrap();
        assert_eq!(
            service.status(&rt, "node", "op").unwrap(),
            Some(("unknown".into(), epoch))
        );
        assert_eq!(
            service.report(&rt, "node", "op", epoch + 1, "acknowledged"),
            Err(Error::Conflict)
        );
        service
            .report(&rt, "node", "op", epoch, "acknowledged")
            .unwrap();
        assert_eq!(
            service.status(&rt, "node", "op").unwrap(),
            Some(("acknowledged".into(), epoch))
        );
        assert_no_secret();
    }
    #[test]
    fn ephemeral_sweep_fences_expired_lease_and_preserves_started_uncertainty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = crate::TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let rt = catalog
            .bootstrap(&crate::TenantId::parse("tenant").unwrap())
            .unwrap();
        drop(rt.initialize_native_human_queue().unwrap());
        let maintenance =
            crate::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).unwrap();
        migrate_v1_to_v2(&rt, &maintenance, &dir.path().join("backup.sqlite")).unwrap();
        drop(maintenance);
        let service = SecretTransitService::new(
            crate::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).unwrap(),
            2,
            1024,
        )
        .unwrap();
        {
            let mut all = service.tenants.lock().unwrap();
            let state = service.tenant(&mut all, &rt).unwrap();
            for (operation, status, epoch, until) in [
                ("leased-op", "leased", 1, 105),
                ("started-op", "started", 2, 120),
            ] {
                state.db.execute("INSERT INTO hitl_transit(tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,state,epoch,lease_until,transit_mode) VALUES ('tenant','channel','node','session-ref','grant',1,'owner','membership','question',?1,1,'f',?1,120,NULL,?2,?3,?4,'ephemeral')",params![operation,status,epoch,until]).unwrap();
            }
            state
                .slots
                .insert("leased-op".into(), ("synthetic-only".into(), 105));
        }
        service.sweep(105).unwrap();
        assert_eq!(
            service.status(&rt, "node", "leased-op").unwrap(),
            Some(("not_sent".into(), 1))
        );
        assert_eq!(
            service.start(&rt, &Auth(true), "node", "leased-op", 1, 106),
            Err(Error::Conflict)
        );
        service.sweep(120).unwrap();
        assert_eq!(
            service.status(&rt, "node", "started-op").unwrap(),
            Some(("unknown".into(), 2))
        );
        assert!(
            service
                .tenants
                .lock()
                .unwrap()
                .get("tenant")
                .unwrap()
                .slots
                .is_empty()
        );
    }
    #[test]
    fn leased_epoch_fences_old_worker_and_started_never_replays() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let path = dir.path().join("queue.sqlite");
        let q = Queue::initialize(&path).unwrap();
        let c = command();
        q.publish_grant(&grant()).unwrap();
        q.publish_card(
            &Card {
                tenant: "tenant".into(),
                node: "node".into(),
                grant_id: "grant".into(),
                grant_revision: 1,
                channel: "channel".into(),
                session_ref: "session-ref".into(),
                kind: "approval".into(),
                interaction: "approval".into(),
                revision: 1,
                fingerprint: "fingerprint".into(),
                observed_at: 100,
            },
            100,
        )
        .unwrap();
        assert_eq!(q.enqueue(&Auth(false), &c, crate::native_human_read::synthetic_durable_proof(&c), 100), Err(Error::Denied));
        q.enqueue(&Auth(true), &c, crate::native_human_read::synthetic_durable_proof(&c), 100).unwrap();
        let first = q
            .claim(&Auth(true), "tenant", "node", 100)
            .unwrap()
            .unwrap();
        assert_eq!(first.epoch, 1);
        assert!(
            q.claim(&Auth(true), "foreign", "node", 101)
                .unwrap()
                .is_none()
        );
        let second = q
            .claim(&Auth(true), "tenant", "node", 161)
            .unwrap()
            .unwrap();
        assert_eq!(second.epoch, 2);
        assert_eq!(
            q.start(&Auth(true), "tenant", "node", "op", 1, 162),
            Err(Error::Conflict)
        );
        q.start(&Auth(true), "tenant", "node", "op", 2, 162)
            .unwrap();
        drop(q);
        let q = Queue::open(&path).unwrap();
        assert!(
            q.claim(&Auth(true), "tenant", "node", 163)
                .unwrap()
                .is_none()
        );
        q.sweep(201).unwrap();
        assert!(
            q.claim(&Auth(true), "tenant", "node", 202)
                .unwrap()
                .is_none()
        );
        q.report("tenant", "node", "op", 2, "acknowledged").unwrap();
        let db = Connection::open(path).unwrap();
        let (state, payload): (String, Option<String>) = db
            .query_row("SELECT state,payload FROM hitl_transit", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(state, "acknowledged");
        assert!(payload.is_none());
    }
    #[test]
    fn grant_replacement_invalidates_claim_and_old_projection() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let q = Queue::initialize(&dir.path().join("queue.sqlite")).unwrap();
        q.publish_grant(&grant()).unwrap();
        let c = command();
        q.publish_card(
            &Card {
                tenant: c.tenant.clone(),
                node: c.node.clone(),
                grant_id: c.grant_id.clone(),
                grant_revision: c.grant_revision,
                channel: c.channel.clone(),
                session_ref: c.session_ref.clone(),
                kind: c.kind.clone(),
                interaction: c.interaction.clone(),
                revision: c.revision,
                fingerprint: c.fingerprint.clone(),
                observed_at: 100,
            },
            100,
        )
        .unwrap();
        assert_eq!(
            q.cards("tenant", "owner", "membership", "channel", 100)
                .unwrap()
                .len(),
            1
        );
        let mut invalid = c.clone();
        invalid.answer_json = "{\"decision\":\"surprise\"}".into();
        assert_eq!(q.enqueue(&Auth(true), &invalid, crate::native_human_read::synthetic_durable_proof(&invalid), 100), Err(Error::Invalid));
        q.enqueue(&Auth(true), &c, crate::native_human_read::synthetic_durable_proof(&c), 100).unwrap();
        let lease = q
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let mut changed = grant();
        changed.revision = 2;
        changed.enabled = false;
        q.publish_grant(&changed).unwrap();
        assert!(
            q.cards("tenant", "owner", "membership", "channel", 102)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            q.start(&Auth(true), "tenant", "node", "op", lease.epoch, 102),
            Err(Error::Denied)
        );
        assert_eq!(
            q.status("tenant", "node", "op").unwrap().unwrap().0,
            "denied"
        );
    }
    #[test]
    fn authority_outage_preserves_queued_answer() {
        struct Outage;
        impl Authority for Outage {
            fn authorize_enqueue(&self, _: &Command) -> Result<(), Error> {
                Err(Error::Unavailable)
            }
            fn authorize_claim(&self, _: &Command) -> Result<(), Error> {
                Err(Error::Unavailable)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let path = dir.path().join("queue.sqlite");
        let q = Queue::initialize(&path).unwrap();
        let c = command();
        q.publish_grant(&grant()).unwrap();
        q.publish_card(
            &Card {
                tenant: c.tenant.clone(),
                node: c.node.clone(),
                grant_id: c.grant_id.clone(),
                grant_revision: 1,
                channel: c.channel.clone(),
                session_ref: c.session_ref.clone(),
                kind: c.kind.clone(),
                interaction: c.interaction.clone(),
                revision: 1,
                fingerprint: c.fingerprint.clone(),
                observed_at: 100,
            },
            100,
        )
        .unwrap();
        q.enqueue(&Auth(true), &c, crate::native_human_read::synthetic_durable_proof(&c), 100).unwrap();
        assert!(matches!(
            q.claim(&Outage, "tenant", "node", 101),
            Err(Error::Unavailable)
        ));
        assert_eq!(
            q.status("tenant", "node", "op").unwrap().unwrap().0,
            "queued"
        );
        assert!(
            q.claim(&Auth(true), "tenant", "node", 102)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn expired_or_revoked_grant_never_delivers_and_clears_payload() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let path = dir.path().join("queue.sqlite");
        let q = Queue::initialize(&path).unwrap();
        let c = command();
        q.publish_grant(&grant()).unwrap();
        q.publish_card(
            &Card {
                tenant: "tenant".into(),
                node: "node".into(),
                grant_id: "grant".into(),
                grant_revision: 1,
                channel: "channel".into(),
                session_ref: "session-ref".into(),
                kind: "approval".into(),
                interaction: "approval".into(),
                revision: 1,
                fingerprint: "fingerprint".into(),
                observed_at: 100,
            },
            100,
        )
        .unwrap();
        q.enqueue(&Auth(true), &c, crate::native_human_read::synthetic_durable_proof(&c), 100).unwrap();
        assert!(matches!(
            q.claim(&Auth(false), "tenant", "node", 101),
            Err(Error::Denied)
        ));
        assert!(
            q.claim(&Auth(true), "tenant", "node", 102)
                .unwrap()
                .is_none()
        );
        let db = Connection::open(path).unwrap();
        let (state, payload): (String, Option<String>) = db
            .query_row("SELECT state,payload FROM hitl_transit", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(state, "denied");
        assert!(payload.is_none());
    }
// Candidate to append within native_human_queue.rs tests; uncompiled.
// Deliberately uses actual Relay lifecycle, never synthetic_durable_proof.
#[test]
fn durable_structured_proof_fences_payload_and_secret_before_sqlite() {
    use std::os::unix::fs::PermissionsExt;
    struct ReadAuth(bool);
    impl crate::native_human_read::Authority for ReadAuth {
        fn authorize(&self, _: &crate::native_human_read::Scope) -> Result<(), crate::native_human_read::Error> {
            if self.0 { Ok(()) } else { Err(crate::native_human_read::Error::Denied) }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = crate::TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let rt = catalog.bootstrap(&crate::TenantId::parse("tenant").unwrap()).unwrap();
    let path = dir.path().join("catalog/tenants/tenant/native-human-transit.sqlite3");
    let q = rt.initialize_native_human_queue_v2().unwrap();
    let lease = crate::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).unwrap();
    let service = SecretTransitService::new(lease, 4, 65536).unwrap();
    let mut c = command();
    c.expires_at = 120;
    let scope = crate::native_human_read::Scope {
        tenant:c.tenant.clone(), channel:c.channel.clone(), node:c.node.clone(), session_ref:c.session_ref.clone(),
        grant_id:c.grant_id.clone(), grant_revision:c.grant_revision, human:c.human.clone(), human_membership:c.human_membership.clone(),
        kind:c.kind.clone(), interaction:c.interaction.clone(), revision:c.revision, fingerprint:c.fingerprint.clone(),
    };
    let initial_grant = grant();
    assert!(initial_grant.server_durable);
    service.publish_grant(&rt, &initial_grant, false).unwrap();
    let modes: (bool, bool) = q.db.lock().unwrap().query_row(
        "SELECT server_durable,server_ephemeral FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3",
        params![initial_grant.tenant, initial_grant.node, initial_grant.grant_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(modes, (true, false));
    q.publish_card(&Card { tenant:c.tenant.clone(),node:c.node.clone(),grant_id:c.grant_id.clone(),grant_revision:c.grant_revision,
        channel:c.channel.clone(),session_ref:c.session_ref.clone(),kind:c.kind.clone(),interaction:c.interaction.clone(),
        revision:c.revision,fingerprint:c.fingerprint.clone(),observed_at:100 },100).unwrap();
    let relay = crate::native_human_read::Relay::default();
    let bind = |secret: Option<bool>, other_secret: bool| {
        let mut first = serde_json::json!({"id":"q","question":"Choose","options":["Yes","No"],"isMultiSelect":false,"allowsFreeText":false});
        if let Some(secret) = secret { first["isSecret"] = serde_json::json!(secret); }
        let mut questions = vec![first];
        if other_secret { questions.push(serde_json::json!({"id":"s","question":"Secret","options":[],"allowsFreeText":true,"isMultiSelect":false,"isSecret":true})); }
        let card = serde_json::json!({"kind":"approval","interactionId":c.interaction,"revision":c.revision,"fingerprint":c.fingerprint,
          "state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce","rejected"],
          "context":{"type":"structuredQuestionnaire","intent":"question","questions":questions}});
        let id = relay.request(&ReadAuth(true),scope.clone(),100).unwrap();
        let claim = relay.claim(&ReadAuth(true),&c.tenant,&c.node,101).unwrap().unwrap();
        relay.complete(&ReadAuth(true),&c.tenant,&c.node,&id,claim.epoch,card.to_string(),102).unwrap();
        relay.take(&ReadAuth(true),&c.tenant,&c.human,&c.human_membership,&id,103).unwrap();
        id
    };
    let answer = serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","selected":["Yes"]}]});
    // A secret/unknown card cannot produce the proof needed to write the marker.
    for (secret,mixed) in [(Some(true),false),(None,false),(Some(false),true)] {
        let id = bind(secret,mixed);
        let marker_answer = serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","text":"SYNTHETIC_DENIED_SECRET_MARKER"}]});
        assert!(relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&marker_answer,104).is_err());
        assert_eq!(q.db.lock().unwrap().query_row("SELECT count(*) FROM hitl_transit",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    fn scan(path: &std::path::Path, marker: &[u8], encoded: &[u8]) -> (bool, bool) {
        let bytes = std::fs::read(path).expect("required scan file must be readable");
        (bytes.windows(marker.len()).any(|v| v == marker), bytes.windows(encoded.len()).any(|v| v == encoded))
    }
    let marker = b"SYNTHETIC_DENIED_SECRET_MARKER";
    let encoded = hex::encode(marker);
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let raw_control = dir.path().join("raw-control");
    let hex_control = dir.path().join("hex-control");
    for (control, value) in [(&raw_control, marker.as_slice()), (&hex_control, encoded.as_bytes())] {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(control).unwrap();
        file.write_all(value).unwrap();
        file.sync_all().unwrap();
    }
    assert_eq!(scan(&raw_control,marker,encoded.as_bytes()),(true,false));
    assert_eq!(scan(&hex_control,marker,encoded.as_bytes()),(false,true));
    assert!(path.is_file(), "the actual queue database is mandatory");
    let mut scanned = 0;
    for candidate in [path.clone(), path.with_extension("sqlite-wal"), path.with_extension("sqlite-shm"), path.with_extension("sqlite-journal")] {
        if candidate.exists() {
            assert_eq!(scan(&candidate,marker,encoded.as_bytes()),(false,false));
            scanned += 1;
        }
    }
    assert!(scanned >= 1 && path.is_file());
    let id = bind(Some(false),false);
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    c.answer_json = answer.to_string();
    let mut changed = c.clone(); changed.answer_json.push(' ');
    assert_eq!(q.enqueue(&Auth(true),&changed,proof,104),Err(Error::Denied));
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    assert_eq!(q.enqueue(&Auth(false),&c,proof,104),Err(Error::Denied));
    assert_eq!(q.db.lock().unwrap().query_row("SELECT count(*) FROM hitl_transit",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    assert_eq!(q.enqueue(&Auth(true),&c,proof,130),Err(Error::Denied));
    for field in 0..12 {
        let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
        let mut stale = c.clone();
        match field {
            0 => stale.tenant = "other".into(), 1 => stale.channel = "other".into(),
            2 => stale.node = "other".into(), 3 => stale.session_ref = "other".into(),
            4 => stale.grant_id = "other".into(), 5 => stale.grant_revision += 1,
            6 => stale.human = "other".into(), 7 => stale.human_membership = "other".into(),
            8 => stale.interaction = "other".into(), 9 => stale.revision += 1,
            10 => stale.kind = "question".into(),
            _ => stale.fingerprint = "other".into(),
        }
        assert_eq!(q.enqueue(&Auth(true),&stale,proof,104),Err(Error::Denied));
        assert_eq!(q.db.lock().unwrap().query_row("SELECT count(*) FROM hitl_transit",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    q.enqueue(&Auth(true),&c,proof,104).unwrap();
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    assert_eq!(q.enqueue(&Auth(true),&c,proof,104),Err(Error::Conflict));
    drop(q);
    let q = Queue::open_v2(&path).unwrap();
    let claimed = q.claim(&Auth(true),&c.tenant,&c.node,105).unwrap().unwrap();
    assert_eq!(claimed.command.answer_json,c.answer_json);
    assert!(q.claim(&Auth(true),&c.tenant,&c.node,105).unwrap().is_none());
    let replacement = Card { tenant:c.tenant.clone(),node:c.node.clone(),grant_id:c.grant_id.clone(),grant_revision:c.grant_revision,
        channel:c.channel.clone(),session_ref:c.session_ref.clone(),kind:c.kind.clone(),interaction:c.interaction.clone(),
        revision:c.revision + 1,fingerprint:"new-fingerprint".into(),observed_at:105 };
    q.publish_card(&replacement,105).unwrap();
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    assert_eq!(q.enqueue(&Auth(true),&c,proof,105),Err(Error::Conflict));
    let mut revoked = grant(); revoked.revision = 2; revoked.enabled = false;
    assert!(revoked.server_durable);
    service.publish_grant(&rt, &revoked, false).unwrap();
    let modes: (bool, bool, bool) = q.db.lock().unwrap().query_row(
        "SELECT enabled,server_durable,server_ephemeral FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id=?3",
        params![revoked.tenant, revoked.node, revoked.grant_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(modes, (false, true, false));
    let proof = relay.authorize_durable_answer(&ReadAuth(true),&id,&scope,&answer,104).unwrap();
    assert_eq!(q.enqueue(&Auth(true),&c,proof,104),Err(Error::Denied));
}

}

impl crate::TenantRuntime {
    /// Provision a fresh v2 queue; existing v1 requires explicit offline migration.
    pub fn initialize_native_human_queue_v2(&self) -> Result<Queue, Error> {
        self.open_database().map_err(|_| Error::Unavailable)?;
        Queue::initialize_v2(&self.root.join("tenants").join(self.id.as_str()).join("native-human-transit.sqlite3"))
    }
    pub fn native_human_queue_v2(&self) -> Result<Queue, Error> {
        self.open_database().map_err(|_| Error::Unavailable)?;
        Queue::open_v2(&self.root.join("tenants").join(self.id.as_str()).join("native-human-transit.sqlite3"))
    }
    /// Explicit opt-in per tenant; opening a missing queue never creates it.
    pub fn initialize_native_human_queue(&self) -> Result<Queue, Error> {
        self.open_database().map_err(|_| Error::Unavailable)?;
        Queue::initialize(
            &self
                .root
                .join("tenants")
                .join(self.id.as_str())
                .join("native-human-transit.sqlite3"),
        )
    }
    pub fn native_human_queue(&self) -> Result<Queue, Error> {
        self.open_database().map_err(|_| Error::Unavailable)?;
        Queue::open(
            &self
                .root
                .join("tenants")
                .join(self.id.as_str())
                .join("native-human-transit.sqlite3"),
        )
    }
}
