//! Versioned, separate identity database. Existing files are never adopted.
// Kept unreachable until migration, restore and caller ownership are tested.
#[allow(dead_code)]
pub(super) mod local_invite_migration;
use super::schema;
use better_auth::seaorm::sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, Statement, TransactionTrait,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::os::unix::fs::{MetadataExt,OpenOptionsExt};
use std::time::Duration;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const APP_ID: i64 = 0x50484944;
const VERSION: i64 = 2;
const REVISION: &str = "23c89f4e51999fe5767804879c82c60249cf9f84";
const PLUGINS: &str = "email-password,session-management,organization,teams,device-authorization";
type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn invalid(message: &'static str) -> Box<dyn std::error::Error + Send + Sync> {
    std::io::Error::other(message).into()
}

/// A validated identity database; its connection must not be substituted by a tenant database.
#[derive(Clone)]
pub struct IdentityStore {
    database: DatabaseConnection,
    path: Arc<PathBuf>,
    identity_file: Arc<std::fs::File>,
    invitation_v3: bool,
}

// Fixed debug-only labels. Never format paths, SQL, values, or raw errors.
fn identity_gate_diagnostic(stage:&'static str,class:&'static str) {
    #[cfg(debug_assertions)]
    if std::env::var_os("PHAROS_TEST_LOCAL_GATE_DIAGNOSTICS").is_some() {eprintln!("identity_gate stage={stage} class={class}");}
    #[cfg(not(debug_assertions))]
    let _=(stage,class);
}
fn identity_sqlite_class(e:&rusqlite::Error)->&'static str {
    match e {
        rusqlite::Error::SqliteFailure(code,_) if code.extended_code==rusqlite::ffi::SQLITE_CANTOPEN_SYMLINK => "cantopen_symlink",
        rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::DatabaseBusy => "busy",
        rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::DatabaseLocked => "locked",
        rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::CannotOpen => "cantopen_other",
        _=>"other",
    }
}
impl IdentityStore {
    /// Internal v3 validation seam only.  It is deliberately not used by
    /// normal Host startup or by the invitation capability yet.
    #[allow(dead_code)]
    async fn open_v3_checked(path:&Path)->StoreResult<Self> {
        validate_parent(path)?;
        validate_v3_file(path)?;
        let identity_file=open_pinned(path)?;
        let database=connect(path).await?;
        check_pinned(path,&identity_file)?;
        validate_v3_connection(&database).await?;
        check_pinned(path,&identity_file)?;
        Ok(Self {database,path:Arc::new(path.to_owned()),identity_file:Arc::new(identity_file),invitation_v3:true})
    }
    pub(super) fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity_file, &other.identity_file)
    }
    /// Atomically initialise a new database under an existing private directory.
    /// Failure leaves the newly reserved file in place for explicit operator inspection.
    pub async fn initialize(path: impl AsRef<Path>) -> StoreResult<Self> {
        let path = path.as_ref();
        validate_parent(path)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)?;
        let identity_file = open_pinned(path)?;
        let db = connect(path).await?;
        check_pinned(path, &identity_file)?;
        let tx = db.begin().await?;
        schema::create_auth_tables(&tx).await?;
        tx.execute_unprepared("CREATE TABLE pharos_identity_manifest (format_version INTEGER NOT NULL, framework_revision TEXT NOT NULL, plugins TEXT NOT NULL, schema_snapshot TEXT NOT NULL)").await?;
        let snapshot = snapshot_async(&tx).await?;
        if snapshot != expected_snapshot().await? {
            return Err(invalid("generated identity schema mismatch"));
        }
        tx.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO pharos_identity_manifest VALUES (?, ?, ?, ?)",
            [
                VERSION.into(),
                REVISION.into(),
                PLUGINS.into(),
                snapshot.into(),
            ],
        ))
        .await?;
        tx.execute_unprepared(&format!("PRAGMA application_id = {APP_ID}"))
            .await?;
        tx.execute_unprepared(&format!("PRAGMA user_version = {VERSION}"))
            .await?;
        tx.commit().await?;
        validate_file(path)?;
        validate_connection(&db).await?;
        Ok(Self {
            database: db,
            path: Arc::new(path.to_owned()),
            identity_file: Arc::new(identity_file),
            invitation_v3: false,
        })
    }

    /// Open only an existing database created by this version and plugin configuration.
    pub async fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        let path = path.as_ref();
        validate_parent(path)?;
        if validate_file(path).is_err() { return Self::open_v3_checked(path).await; }
        let identity_file = open_pinned(path)?;
        let db = connect(path).await?;
        check_pinned(path, &identity_file)?;
        validate_connection(&db).await?;
        Ok(Self {
            database: db,
            path: Arc::new(path.to_owned()),
            identity_file: Arc::new(identity_file),
            invitation_v3: false,
        })
    }

    /// Hold the identity writer lock through a separately committed local effect.
    /// Only the ledger can consume the returned opaque guard.
    pub(crate) fn begin_effect_gate(&self, proof: &super::AuthenticatedSession, organization: &str, membership: &str) -> StoreResult<IdentityEffectGuard> {
        if !Arc::ptr_eq(&self.identity_file, &proof.binding) {identity_gate_diagnostic("binding","mismatch");return Err(invalid("identity authority mismatch"));}
        check_pinned(&self.path,&self.identity_file).map_err(|e|{identity_gate_diagnostic("pin_before","failed");e})?;
        crate::check_sidecars(&self.path).map_err(|e|{identity_gate_diagnostic("sidecars","failed");e})?;
        let canonical=self.gate_sqlite_path().map_err(|e|{identity_gate_diagnostic("canonical_pin","failed");e})?;
        let c=Connection::open_with_flags(&canonical,OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|e|{identity_gate_diagnostic("open",identity_sqlite_class(&e));e})?;
        c.busy_timeout(Duration::from_secs(2)).map_err(|e|{identity_gate_diagnostic("busy_timeout",identity_sqlite_class(&e));e})?;
        c.execute_batch("BEGIN IMMEDIATE").map_err(|e|{identity_gate_diagnostic("begin",identity_sqlite_class(&e));e})?;
        check_pinned(&self.path,&self.identity_file).map_err(|e|{identity_gate_diagnostic("pin_after","failed");e})?;
        check_pinned(&canonical,&self.identity_file).map_err(|e|{identity_gate_diagnostic("canonical_after","failed");e})?;
        let rows:i64=c.query_row("SELECT count(*) FROM session s JOIN user u ON u.id=s.userId JOIN member m ON m.userId=u.id WHERE s.id=?1 AND s.userId=?2 AND m.organizationId=?3 AND m.id=?4 AND julianday(s.expiresAt)>julianday('now')",params![proof.session_id,proof.principal,organization,membership],|r|r.get(0)).map_err(|e|{identity_gate_diagnostic("session_query",identity_sqlite_class(&e));e})?;
        let exact:i64=c.query_row("SELECT count(*) FROM member WHERE userId=?1 AND organizationId=?2",params![proof.principal,organization],|r|r.get(0)).map_err(|e|{identity_gate_diagnostic("member_query",identity_sqlite_class(&e));e})?;
        let role:Option<String>=c.query_row("SELECT role FROM member WHERE id=?1 AND userId=?2 AND organizationId=?3",params![membership,proof.principal,organization],|r|r.get(0)).optional().map_err(|e|{identity_gate_diagnostic("role_query",identity_sqlite_class(&e));e})?;
        if rows != 1 || exact != 1 || !role.is_some_and(|value|!value.is_empty() && value.split(',').map(str::trim).all(|r|matches!(r,"owner"|"admin"|"member"))) {identity_gate_diagnostic("authority","denied");return Err(Box::new(IdentityGateDenied));}
        Ok(IdentityEffectGuard {_connection:c})
    }
    pub(crate) fn begin_agent_owner_gate(&self,proof:&crate::agents::AgentProof,organization:&str)->StoreResult<IdentityEffectGuard> {
        check_pinned(&self.path, &self.identity_file)?;
        crate::check_sidecars(&self.path)?;
        let canonical=self.gate_sqlite_path()?;
        let c=Connection::open_with_flags(&canonical,OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        c.busy_timeout(Duration::from_secs(2))?;
        c.execute_batch("BEGIN IMMEDIATE")?;
        check_pinned(&self.path,&self.identity_file)?;
        check_pinned(&canonical,&self.identity_file)?;
        let count:i64=c.query_row("SELECT count(*) FROM member WHERE userId=?1 AND organizationId=?2",params![proof.owner(),organization],|r|r.get(0))?;
        let role:Option<String>=c.query_row("SELECT role FROM member WHERE id=?1 AND userId=?2 AND organizationId=?3",params![proof.membership(),proof.owner(),organization],|r|r.get(0)).optional()?;
        if count!=1 || !role.is_some_and(|v|!v.is_empty() && v.split(',').map(str::trim).all(|r|matches!(r,"owner"|"admin"|"member"))) {return Err(Box::new(IdentityGateDenied));}
        Ok(IdentityEffectGuard {_connection:c})
    }
    /// SQLite NOFOLLOW rejects even a symlink in an ancestor. Canonicalize
    /// only after verifying the original final component and pinned inode,
    /// then independently verify the resulting name and sidecars.
    fn gate_sqlite_path(&self)->StoreResult<PathBuf> {
        check_pinned(&self.path,&self.identity_file)?;
        let canonical=self.path.canonicalize()?;
        check_pinned(&canonical,&self.identity_file)?;
        crate::check_sidecars(&canonical)?;
        Ok(canonical)
    }
    pub(super) fn identity_binding(&self) -> Arc<std::fs::File> { self.identity_file.clone() }
    /// Match the runtime's owned root by file identity rather than path spelling.
    /// Both paths must still designate the single-link, checked pinned file.
    pub(crate) fn matches_effect_root(&self, root: &Path) -> bool {
        root.is_absolute()
            && check_pinned(&self.path, &self.identity_file).is_ok()
            && check_pinned(&root.join("identity.sqlite"), &self.identity_file).is_ok()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(super) fn invitation_v3(&self)->bool {self.invitation_v3}
    pub(super) fn database(&self) -> DatabaseConnection {
        self.database.clone()
    }
}

#[derive(Debug)]
pub(crate) struct IdentityGateDenied;
impl std::fmt::Display for IdentityGateDenied { fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result { f.write_str("identity denied") } }
impl std::error::Error for IdentityGateDenied {}
/// Drop rolls back the read-only writer transaction and releases its lock.
pub(crate) struct IdentityEffectGuard { _connection: Connection }
fn open_pinned(path: &Path) -> StoreResult<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(path)?;
    check_pinned(path, &file)?;
    Ok(file)
}
fn check_pinned(path: &Path, file: &std::fs::File) -> StoreResult<()> {
    crate::regular_file(path)?;
    let disk=std::fs::symlink_metadata(path)?;
    let held=file.metadata()?;
    if disk.dev()!=held.dev() || disk.ino()!=held.ino() || disk.nlink()!=1 { return Err(invalid("identity instance changed")); }
    Ok(())
}

fn validate_parent(path: &Path) -> StoreResult<()> {
    if !path.is_absolute() {
        return Err(invalid("identity path must be absolute"));
    }
    crate::directory(
        path.parent()
            .ok_or_else(|| invalid("identity path has no parent"))?,
    )?;
    Ok(())
}

fn sqlite_url(path: &Path) -> StoreResult<String> {
    let text = path
        .to_str()
        .ok_or_else(|| invalid("identity path is not UTF-8"))?;
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(format!("sqlite://{encoded}?mode=rw"))
}

async fn connect(path: &Path) -> StoreResult<DatabaseConnection> {
    crate::regular_file(path)?;
    crate::check_sidecars(path)?;
    let mut options = ConnectOptions::new(sqlite_url(path)?);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    let fk = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "PRAGMA foreign_keys".to_owned(),
        ))
        .await?
        .ok_or_else(|| invalid("foreign key configuration unavailable"))?
        .try_get::<i64>("", "foreign_keys")?;
    if fk != 1 {
        return Err(invalid("foreign key enforcement is disabled"));
    }
    Ok(db)
}

const SNAPSHOT_QUERY: &str = "SELECT type, name, tbl_name, coalesce(sql, '') AS sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name";
async fn snapshot_async(tx: &impl ConnectionTrait) -> StoreResult<String> {
    let rows = tx
        .query_all_raw(Statement::from_string(
            tx.get_database_backend(),
            SNAPSHOT_QUERY.to_owned(),
        ))
        .await?;
    let mut result = Vec::new();
    for row in rows {
        result.push([
            row.try_get::<String>("", "type")?,
            row.try_get::<String>("", "name")?,
            row.try_get::<String>("", "tbl_name")?,
            row.try_get::<String>("", "sql")?,
        ]);
    }
    Ok(serde_json::to_string(&result)?)
}
async fn expected_snapshot() -> StoreResult<String> {
    // This database is only a reference for validating generated DDL; the runtime
    // and all user data use the separate on-disk database.
    let db = Database::connect("sqlite::memory:").await?;
    schema::create_auth_tables(&db).await?;
    db.execute_unprepared("CREATE TABLE pharos_identity_manifest (format_version INTEGER NOT NULL, framework_revision TEXT NOT NULL, plugins TEXT NOT NULL, schema_snapshot TEXT NOT NULL)").await?;
    let snapshot = snapshot_async(&db).await?;
    db.close().await?;
    Ok(snapshot)
}

async fn validate_connection(db: &DatabaseConnection) -> StoreResult<()> {
    let expected = expected_snapshot().await?;
    if snapshot_async(db).await? != expected {
        return Err(invalid("identity schema mismatch"));
    }
    let backend = db.get_database_backend();
    for (pragma, expected_value) in [
        ("application_id", APP_ID),
        ("user_version", VERSION),
        ("foreign_keys", 1),
    ] {
        let row = db
            .query_one_raw(Statement::from_string(backend, format!("PRAGMA {pragma}")))
            .await?
            .ok_or_else(|| invalid("identity pragma unavailable"))?;
        if row.try_get::<i64>("", pragma)? != expected_value {
            return Err(invalid("identity pragma mismatch"));
        }
    }
    let rows = db.query_all_raw(Statement::from_string(backend, "SELECT format_version, framework_revision, plugins, schema_snapshot FROM pharos_identity_manifest".to_owned())).await?;
    if rows.len() != 1
        || rows[0].try_get::<i64>("", "format_version")? != VERSION
        || rows[0].try_get::<String>("", "framework_revision")? != REVISION
        || rows[0].try_get::<String>("", "plugins")? != PLUGINS
        || rows[0].try_get::<String>("", "schema_snapshot")? != expected
    {
        return Err(invalid("identity manifest mismatch"));
    }
    if !db
        .query_all_raw(Statement::from_string(
            backend,
            "PRAGMA foreign_key_check".to_owned(),
        ))
        .await?
        .is_empty()
    {
        return Err(invalid("identity foreign key check failed"));
    }
    Ok(())
}

/// Reference validator for the proposed offline v3 format.  Normal open stays
/// v2-only until migration, legacy acceptance and lifecycle wiring are proven.
#[allow(dead_code)]
async fn validate_v3_connection(db: &DatabaseConnection) -> StoreResult<()> {
    let backend=db.get_database_backend();
    for (pragma,value) in [("application_id",APP_ID),("user_version",3),("foreign_keys",1)] {
        let row=db.query_one_raw(Statement::from_string(backend,format!("PRAGMA {pragma}"))).await?
            .ok_or_else(||invalid("identity v3 pragma unavailable"))?;
        if row.try_get::<i64>("",pragma)? != value {return Err(invalid("identity v3 pragma mismatch"));}
    }
    let rows=db.query_all_raw(Statement::from_string(backend,"SELECT format_version, framework_revision, plugins, schema_snapshot FROM pharos_identity_manifest".to_owned())).await?;
    if rows.len()!=1 {return Err(invalid("identity v3 manifest mismatch"));}
    let stored_snapshot=rows[0].try_get::<String>("","schema_snapshot")?;
    if snapshot_async(db).await? != stored_snapshot {return Err(invalid("identity v3 schema mismatch"));}
    if rows[0].try_get::<i64>("","format_version")? != 3
        || rows[0].try_get::<String>("","framework_revision")? != REVISION
        || rows[0].try_get::<String>("","plugins")? != PLUGINS {
        return Err(invalid("identity v3 manifest mismatch"));
    }
    if !db.query_all_raw(Statement::from_string(backend,"PRAGMA foreign_key_check".to_owned())).await?.is_empty() {
        return Err(invalid("identity v3 foreign key check failed"));
    }
    Ok(())
}
fn snapshot_sync(conn: &Connection) -> StoreResult<String> {
    let mut stmt = conn.prepare(SNAPSHOT_QUERY)?;
    let rows = stmt.query_map([], |r| {
        Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?])
    })?;
    let result: Vec<_> = rows.collect::<Result<_, _>>()?;
    Ok(serde_json::to_string(&result)?)
}
pub(super) fn validate_file(path: &Path) -> StoreResult<()> {
    crate::regular_file(path)?;
    crate::check_sidecars(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let app: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app != APP_ID || version != VERSION {
        return Err(invalid("unsupported identity database"));
    }
    let mut stmt = conn.prepare("SELECT format_version, framework_revision, plugins, schema_snapshot FROM pharos_identity_manifest")?;
    let mut rows = stmt.query([])?;
    let row = rows
        .next()?
        .ok_or_else(|| invalid("missing identity manifest"))?;
    let stored_version: i64 = row.get(0)?;
    let revision: String = row.get(1)?;
    let plugins: String = row.get(2)?;
    let snapshot: String = row.get(3)?;
    if rows.next()?.is_some()
        || stored_version != VERSION
        || revision != REVISION
        || plugins != PLUGINS
        || snapshot != snapshot_sync(&conn)?
    {
        return Err(invalid("identity schema or manifest mismatch"));
    }
    let integrity: String = conn.pragma_query_value(None, "quick_check", |r| r.get(0))?;
    if integrity != "ok" {
        return Err(invalid("identity database integrity check failed"));
    }
    let mut check = conn.prepare("PRAGMA foreign_key_check")?;
    if check.query([])?.next()?.is_some() {
        return Err(invalid("identity database foreign key check failed"));
    }
    Ok(())
}

/// Offline preparation only.  Pair this file-level validation with the
/// independently generated v3 connection catalog and a pinned descriptor.
#[allow(dead_code)]
fn validate_v3_file(path:&Path)->StoreResult<()> {
    crate::regular_file(path)?;
    crate::check_sidecars(path)?;
    let held=open_pinned(path)?;
    let canonical=path.canonicalize()?;
    check_pinned(&canonical,&held)?;
    let conn=Connection::open_with_flags(&canonical,OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    check_pinned(path,&held)?;
    let app:i64=conn.pragma_query_value(None,"application_id",|r|r.get(0))?;
    let version:i64=conn.pragma_query_value(None,"user_version",|r|r.get(0))?;
    if app!=APP_ID || version!=3 {return Err(invalid("unsupported identity v3 database"));}
    let mut stmt=conn.prepare("SELECT format_version, framework_revision, plugins, schema_snapshot FROM pharos_identity_manifest")?;
    let mut rows=stmt.query([])?;
    let row=rows.next()?.ok_or_else(||invalid("missing identity v3 manifest"))?;
    let stored_version:i64=row.get(0)?;let revision:String=row.get(1)?;
    let plugins:String=row.get(2)?;let snapshot:String=row.get(3)?;
    if rows.next()?.is_some() || stored_version!=3 || revision!=REVISION || plugins!=PLUGINS || snapshot!=snapshot_sync(&conn)? {
        return Err(invalid("identity v3 manifest mismatch"));
    }
    let integrity:String=conn.pragma_query_value(None,"quick_check",|r|r.get(0))?;
    if integrity!="ok" || conn.prepare("PRAGMA foreign_key_check")?.query([])?.next()?.is_some() {
        return Err(invalid("identity v3 integrity check failed"));
    }
    check_pinned(path,&held)?;
    Ok(())
}
