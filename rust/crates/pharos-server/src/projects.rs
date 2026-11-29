//! Tenant-owned logical projects. Locations are metadata, not execution grants.
use crate::{TENANT_VERSION, TenantRuntime};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

pub(crate) const PROJECT_SCHEMA: &str = r#"
CREATE TABLE projects (project_id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL) STRICT;
CREATE TABLE project_locations (host_id TEXT NOT NULL, path TEXT NOT NULL, project_id TEXT NOT NULL REFERENCES projects(project_id), PRIMARY KEY (host_id, path)) STRICT;
CREATE INDEX project_locations_project_id_idx ON project_locations(project_id);
CREATE TABLE project_create_receipts (principal TEXT NOT NULL, request_key TEXT NOT NULL, request_name TEXT NOT NULL, host_id TEXT NOT NULL, path TEXT NOT NULL, project_id TEXT NOT NULL REFERENCES projects(project_id), PRIMARY KEY (principal, request_key)) STRICT;
"#;
const OBJECTS: &str = "SELECT type, name, tbl_name, coalesce(sql,'') FROM sqlite_schema WHERE tbl_name IN ('projects','project_locations','project_create_receipts') ORDER BY type,name";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLocation {
    pub host_id: String,
    pub path: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub project_id: String,
    pub name: String,
    pub locations: Vec<ProjectLocation>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateResult {
    pub project: Project,
    pub created: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectError {
    Invalid,
    NotFound,
    LocationConflict,
    IdempotencyConflict,
    Unavailable,
}
impl std::fmt::Display for ProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ProjectError {}
impl From<rusqlite::Error> for ProjectError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

type Result<T> = std::result::Result<T, ProjectError>;
pub struct ProjectStore {
    runtime: TenantRuntime,
}

impl TenantRuntime {
    /// Read/write projects only on an already-upgraded tenant. This does not migrate.
    pub fn projects(&self) -> Result<ProjectStore> {
        let store = ProjectStore {
            runtime: TenantRuntime {
                root: self.root.clone(),
                id: self.id.clone(),
            },
        };
        store.connection()?;
        Ok(store)
    }

    /// Operator-only explicit v1-to-v2 migration. Never called during a read.
    pub fn upgrade_projects_v1_to_v2(&self) -> Result<()> {
        let mut conn = self
            .open_database()
            .map_err(|_| ProjectError::Unavailable)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != 1 {
            return Err(ProjectError::Unavailable);
        }
        tx.execute_batch(PROJECT_SCHEMA)?;
        tx.pragma_update(None, "user_version", TENANT_VERSION)?;
        tx.commit()?;
        Ok(())
    }
}

impl ProjectStore {
    fn connection(&self) -> Result<Connection> {
        let conn = self
            .runtime
            .open_database()
            .map_err(|_| ProjectError::Unavailable)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let fk: i64 = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if fk != 1 || version != TENANT_VERSION || catalog(&conn)? != expected_catalog()? {
            return Err(ProjectError::Unavailable);
        }
        Ok(conn)
    }
    pub fn list(&self) -> Result<Vec<Project>> {
        let mut conn = self.connection()?;
        let tx = conn.transaction()?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare("SELECT project_id FROM projects ORDER BY project_id")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let result = ids
            .iter()
            .map(|id| load(&tx, id))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(result)
    }
    /// `principal` must come from the authenticated server context.
    pub fn create(
        &self,
        principal: &str,
        key: &str,
        name: &str,
        location: ProjectLocation,
    ) -> Result<CreateResult> {
        validate_text(principal, 512)?;
        validate_text(key, 128)?;
        validate_text(name, 256)?;
        validate_location(&location)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipt: Option<(String, String, String, String)> = tx.query_row(
            "SELECT request_name, host_id, path, project_id FROM project_create_receipts WHERE principal=?1 AND request_key=?2",
            params![principal,key], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        ).optional()?;
        if let Some((old_name, old_host, old_path, id)) = receipt {
            if old_name != name || old_host != location.host_id || old_path != location.path {
                return Err(ProjectError::IdempotencyConflict);
            }
            let project = Project {
                project_id: id,
                name: old_name,
                locations: vec![ProjectLocation {
                    host_id: old_host,
                    path: old_path,
                }],
            };
            tx.commit()?;
            return Ok(CreateResult {
                project,
                created: false,
            });
        }
        let claimed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_locations WHERE host_id=?1 AND path=?2)",
            params![location.host_id, location.path],
            |r| r.get(0),
        )?;
        if claimed {
            return Err(ProjectError::LocationConflict);
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO projects VALUES (?1,?2)", params![id, name])?;
        tx.execute(
            "INSERT INTO project_locations VALUES (?1,?2,?3)",
            params![location.host_id, location.path, id],
        )?;
        tx.execute(
            "INSERT INTO project_create_receipts VALUES (?1,?2,?3,?4,?5,?6)",
            params![principal, key, name, location.host_id, location.path, id],
        )?;
        tx.commit()?;
        Ok(CreateResult {
            project: Project {
                project_id: id,
                name: name.to_owned(),
                locations: vec![location],
            },
            created: true,
        })
    }
    pub fn attach(&self, project_id: &str, location: ProjectLocation) -> Result<Project> {
        if Uuid::parse_str(project_id).is_err() {
            return Err(ProjectError::Invalid);
        }
        validate_location(&location)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE project_id=?1)",
            [project_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(ProjectError::NotFound);
        }
        let old: Option<String> = tx
            .query_row(
                "SELECT project_id FROM project_locations WHERE host_id=?1 AND path=?2",
                params![location.host_id, location.path],
                |r| r.get(0),
            )
            .optional()?;
        match old {
            Some(id) if id != project_id => return Err(ProjectError::LocationConflict),
            Some(_) => (),
            None => {
                tx.execute(
                    "INSERT INTO project_locations VALUES (?1,?2,?3)",
                    params![location.host_id, location.path, project_id],
                )?;
            }
        }
        let project = load(&tx, project_id)?;
        tx.commit()?;
        Ok(project)
    }
}
fn load(conn: &Connection, id: &str) -> Result<Project> {
    let name = conn
        .query_row("SELECT name FROM projects WHERE project_id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(ProjectError::NotFound)?;
    let mut stmt = conn.prepare(
        "SELECT host_id,path FROM project_locations WHERE project_id=?1 ORDER BY host_id,path",
    )?;
    let locations = stmt
        .query_map([id], |r| {
            Ok(ProjectLocation {
                host_id: r.get(0)?,
                path: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Project {
        project_id: id.to_owned(),
        name,
        locations,
    })
}
fn validate_text(value: &str, max: usize) -> Result<()> {
    if value.is_empty()
        || value.len() > max
        || value.trim().is_empty()
        || value.chars().any(char::is_control)
    {
        return Err(ProjectError::Invalid);
    }
    Ok(())
}
fn validate_location(location: &ProjectLocation) -> Result<()> {
    validate_text(&location.host_id, 256)?;
    let path = &location.path;
    validate_text(path, 4096)?;
    if !path.starts_with('/')
        || (path != "/" && path.ends_with('/'))
        || path.contains("//")
        || path.split('/').any(|part| part == "." || part == "..")
    {
        return Err(ProjectError::Invalid);
    }
    Ok(())
}
fn catalog(conn: &Connection) -> Result<Vec<(String, String, String, String)>> {
    let mut stmt = conn.prepare(OBJECTS)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
fn expected_catalog() -> Result<Vec<(String, String, String, String)>> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(PROJECT_SCHEMA)?;
    catalog(&conn)
}

/// Offline v1 upgrade with a validated, durable snapshot. The caller must stop
/// older binaries separately: they do not participate in the maintenance lease.
pub fn migrate_v1_offline(
    runtime: &TenantRuntime,
    backup: &std::path::Path,
    lease: &crate::maintenance::ExclusiveMaintenanceLease,
) -> crate::Result<()> {
    use std::{
        fs::{File, OpenOptions},
        os::unix::fs::OpenOptionsExt,
    };
    if !lease.valid_for(runtime) || !backup.is_absolute() {
        return Err(crate::Error::InvalidPath);
    }
    let parent = backup.parent().ok_or(crate::Error::InvalidPath)?;
    crate::directory(parent)?;
    let mut db = runtime.open_database()?;
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let integrity: String = db.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if version != 1 || integrity != "ok" {
        return Err(crate::Error::UnsupportedDatabase);
    }
    let name = backup.to_str().ok_or(crate::Error::InvalidPath)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(backup)?;
    file.sync_all()?;
    db.execute("VACUUM INTO ?1", [name])?;
    File::open(backup)?.sync_all()?;
    File::open(parent)?.sync_all()?;
    let saved = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let saved_integrity: String =
        saved.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    let saved_version: i64 = saved.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let saved_app: i64 = saved.pragma_query_value(None, "application_id", |r| r.get(0))?;
    if saved_integrity != "ok" || saved_version != 1 || saved_app != crate::TENANT_APP {
        return Err(crate::Error::UnsupportedDatabase);
    }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [name])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !lease.valid_for(runtime)
        || tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? != 1
    {
        return Err(crate::Error::Conflict);
    }
    let different: bool = tx.query_row("SELECT EXISTS(SELECT type,name,tbl_name,sql FROM main.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM saved.sqlite_master) OR EXISTS(SELECT type,name,tbl_name,sql FROM saved.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM main.sqlite_master)", [], |r| r.get(0))?;
    if different {
        return Err(crate::Error::Conflict);
    }
    let tables = {
        let mut q = tx.prepare("SELECT name FROM main.sqlite_master WHERE type='table' AND (name NOT LIKE 'sqlite_%' OR name='sqlite_sequence')")?;
        let rows = q.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for table in tables {
        let q = format!("\"{}\"", table.replace('"', "\"\""));
        let statement = format!(
            "SELECT (SELECT count(*) FROM main.{q}) != (SELECT count(*) FROM saved.{q}) OR EXISTS(SELECT * FROM main.{q} EXCEPT SELECT * FROM saved.{q}) OR EXISTS(SELECT * FROM saved.{q} EXCEPT SELECT * FROM main.{q})"
        );
        if tx.query_row(&statement, [], |r| r.get::<_, bool>(0))? {
            return Err(crate::Error::Conflict);
        }
    }
    tx.execute_batch(PROJECT_SCHEMA)?;
    tx.pragma_update(None, "user_version", TENANT_VERSION)?;
    let check: String = tx.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if check != "ok" || !lease.valid_for(runtime) {
        return Err(crate::Error::Conflict);
    }
    tx.commit()?;
    db.execute_batch("DETACH DATABASE saved")?;
    drop(db);
    runtime
        .projects()
        .map_err(|_| crate::Error::UnsupportedDatabase)?;
    Ok(())
}
