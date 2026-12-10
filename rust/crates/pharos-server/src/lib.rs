//! Local tenant storage foundation. Authentication and authorization belong to the caller.
//!
//! Paths must be controlled by the server operator: concurrent hostile replacement of
//! path components is outside this local filesystem boundary. No provider is loaded.

#[cfg(feature = "identity")]
pub mod business;
#[cfg(feature = "identity")]
pub mod control;
#[cfg(feature = "identity")]
pub(crate) mod pg_invitation;
#[cfg(feature = "identity")]
pub use pg_invitation::{ManagedDeliveryKeyResolver, ManagedKeyVersion, ManagedDeliveryConfig, CreateError, InvitationCreateResult, InvitationCreateService};
#[cfg(feature = "identity")]
pub mod bootstrap;
pub mod chat_maintenance;
pub mod collaboration;
pub mod feedback;
pub mod files_memory;
#[cfg(feature = "identity")]
pub mod feedback_migration;
#[cfg(feature = "identity")]
pub mod feedback_release_migration;
#[cfg(feature = "identity")]
pub mod guest_channel;
#[cfg(feature = "identity")]
pub mod guest_discovery;
#[cfg(feature = "identity")]
pub mod guest_human;
pub mod human_requests;
#[cfg(feature = "identity")]
pub mod identity;
pub mod maintenance;
#[cfg(feature = "identity")]
pub mod model_keys_store;
pub mod model_keys_pg;
#[cfg(feature = "identity")]
pub mod connections_store;
#[cfg(feature = "identity")]
pub mod native_human_queue;
#[cfg(feature = "identity")]
pub mod node_hitl;
#[cfg(feature = "identity")]
pub mod native_human_read;
#[cfg(feature = "identity")]
pub mod nodes;
pub mod product_feedback;
pub mod product_feedback_evidence;
pub mod projects;
pub mod tenant_access;
#[cfg(feature = "identity")]
pub mod webhooks_store;

/// Authentication mode for `Source::Generic` webhooks (ADR-0013).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WebhookAuthMode {
    /// `X-Pharos-Signature: t=<unix ms>,v1=<hex>` over `"<t>."` + body, 5-min window.
    #[default]
    HmacSha256,
    /// `X-Pharos-Secret: <secret>` verified with constant-time compare against `sub.secret`.
    HeaderSecret,
}

impl WebhookAuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HmacSha256 => "hmac_sha256",
            Self::HeaderSecret => "header_secret",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "hmac_sha256" => Some(Self::HmacSha256),
            "header_secret" => Some(Self::HeaderSecret),
            _ => None,
        }
    }
}
#[path = "directory.rs"]
pub mod tenant_directory;

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::{
    error::Error as StdError,
    fmt, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const CATALOG_APP: i64 = 0x50484341;
const TENANT_APP: i64 = 0x5048544e;
const CATALOG_VERSION: i64 = 1;
const TENANT_VERSION: i64 = 2;

#[derive(Debug)]
pub enum Error {
    InvalidTenantId,
    InvalidPath,
    /// An existing storage object grants access to group or other users.
    InsecurePermissions,
    NotFound,
    Conflict,
    /// A tenant directory exists without a catalog entry; operator inspection is required.
    OrphanedTenant,
    UnsupportedDatabase,
    Io(std::io::Error),
    Sql(rusqlite::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl StdError for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// A syntactically valid identifier, not proof that the caller is authorized for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantId(String);
impl TenantId {
    pub fn parse(value: &str) -> Result<Self> {
        let bytes = value.as_bytes();
        if bytes.is_empty()
            || bytes.len() > 63
            || !bytes[0].is_ascii_lowercase()
            || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
            || !bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        {
            return Err(Error::InvalidTenantId);
        }
        Ok(Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Local catalog; callers must resolve only an independently authenticated tenant.
pub struct TenantCatalog {
    root: PathBuf,
}
pub struct TenantRuntime {
    root: PathBuf,
    id: TenantId,
}

fn private_permissions(meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

fn directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotFound
        } else {
            e.into()
        }
    })?;
    if !meta.file_type().is_dir() {
        return Err(Error::InvalidPath);
    }
    private_permissions(&meta)?;
    Ok(())
}
fn regular_file(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotFound
        } else {
            e.into()
        }
    })?;
    if !meta.file_type().is_file() {
        return Err(Error::InvalidPath);
    }
    private_permissions(&meta)?;
    Ok(())
}
fn check_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(PathBuf::from(name)) {
            Ok(m) if !m.file_type().is_file() => return Err(Error::InvalidPath),
            Ok(m) => private_permissions(&m)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn open_db(path: &Path, app: i64) -> Result<Connection> {
    regular_file(path)?;
    check_sidecars(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let actual_app: i64 = conn.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if actual_app != app
        || !match app {
            CATALOG_APP => version == CATALOG_VERSION,
            TENANT_APP => version == 1 || version == TENANT_VERSION,
            _ => false,
        }
    {
        return Err(Error::UnsupportedDatabase);
    }
    Ok(conn)
}
fn create_db(path: &Path, app: i64, version: i64, schema: &str) -> Result<()> {
    // Reserve the name before SQLite can follow an existing path.
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)?;
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let tx = conn.transaction()?;
    tx.pragma_update(None, "application_id", app)?;
    tx.pragma_update(None, "user_version", version)?;
    tx.execute_batch(schema)?;
    tx.commit()?;
    Ok(())
}
impl TenantCatalog {
    /// Initialize a new root explicitly. The parent must already exist.
    pub fn initialize(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let parent = root.parent().ok_or(Error::InvalidPath)?.canonicalize()?;
        let name = root.file_name().ok_or(Error::InvalidPath)?;
        let root = parent.join(name);
        create_private_dir(&root).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Conflict
            } else {
                e.into()
            }
        })?;
        create_private_dir(&root.join("tenants"))?;
        create_db(
            &root.join("catalog.sqlite3"),
            CATALOG_APP,
            CATALOG_VERSION,
            "CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL) STRICT;",
        )?;
        Ok(Self { root })
    }
    /// Open an existing catalog without creating anything.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        directory(root.as_ref())?;
        let root = root.as_ref().canonicalize()?;
        directory(&root.join("tenants"))?;
        open_db(&root.join("catalog.sqlite3"), CATALOG_APP)?;
        Ok(Self { root })
    }
    fn connection(&self) -> Result<Connection> {
        directory(&self.root)?;
        directory(&self.root.join("tenants"))?;
        open_db(&self.root.join("catalog.sqlite3"), CATALOG_APP)
    }
    /// Provision a new tenant; duplicate IDs and pre-existing paths are conflicts.
    /// A crash may leave an unregistered directory; it is never adopted automatically.
    pub fn bootstrap(&self, id: &TenantId) -> Result<TenantRuntime> {
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tenants WHERE id = ?1)",
            [id.as_str()],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Conflict);
        }
        let tenants = self.root.join("tenants");
        let target = tenants.join(id.as_str());
        match fs::symlink_metadata(&target) {
            Ok(_) => return Err(Error::OrphanedTenant),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let staging = tenants.join(format!(".creating-{}-{}", id.as_str(), Uuid::new_v4()));
        create_private_dir(&staging)?;
        create_db(
            &staging.join("tenant.sqlite3"),
            TENANT_APP,
            TENANT_VERSION,
            projects::PROJECT_SCHEMA,
        )?;
        fs::rename(&staging, &target)?;
        tx.execute("INSERT INTO tenants (id) VALUES (?1)", params![id.as_str()])?;
        tx.commit()?;
        Ok(TenantRuntime {
            root: self.root.clone(),
            id: id.clone(),
        })
    }
    /// Resolve a known tenant selected by a trusted caller; no default exists.
    pub fn resolve(&self, id: &TenantId) -> Result<TenantRuntime> {
        let conn = self.connection()?;
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tenants WHERE id = ?1)",
            [id.as_str()],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::NotFound);
        }
        let runtime = TenantRuntime {
            root: self.root.clone(),
            id: id.clone(),
        };
        runtime.open_database()?;
        Ok(runtime)
    }
}
impl TenantRuntime {
    pub fn id(&self) -> &TenantId {
        &self.id
    }
    /// Open only the provisioned tenant database; never create it on read.
    pub fn open_database(&self) -> Result<Connection> {
        directory(&self.root)?;
        let tenants = self.root.join("tenants");
        directory(&tenants)?;
        let tenant = tenants.join(self.id.as_str());
        directory(&tenant)?;
        open_db(&tenant.join("tenant.sqlite3"), TENANT_APP)
    }
}

#[cfg(feature = "superagent")]
pub mod superagent;
#[cfg(feature = "superagent")]
pub mod superagent_surface;
#[cfg(feature = "superagent")]
pub mod superagent_skills;

#[cfg(feature = "superagent")]
pub mod integrations;
#[cfg(feature = "superagent")]
pub mod orchestration;

pub mod agents;
