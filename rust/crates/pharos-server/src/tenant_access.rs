//! Trusted identity-to-tenant resolution. The membership authority remains external.
use crate::{TenantCatalog, TenantId, TenantRuntime};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const APP: i64 = 0x50484d50;
const VERSION: i64 = 1;

/// Implementations must query the authoritative membership store on each call.
pub trait MembershipAuthority {
    type Error;
    /// Implementations that do not supply roles never grant administrator access.
    fn membership_role(
        &self,
        _principal: &str,
        _organization: &str,
    ) -> impl std::future::Future<Output = Result<Option<String>, Self::Error>> + Send {
        async { Ok(None) }
    }
    /// The stable identifier of the current membership row. Removing and
    /// re-adding a user creates a different instance and must not resurrect
    /// credentials bound to the removed row.
    fn membership_id(
        &self,
        principal: &str,
        organization: &str,
    ) -> impl std::future::Future<Output = Result<Option<String>, Self::Error>> + Send;
    fn organizations_for(
        &self,
        principal: &str,
    ) -> impl std::future::Future<Output = Result<Vec<String>, Self::Error>> + Send;
    fn is_member(
        &self,
        principal: &str,
        organization: &str,
    ) -> impl std::future::Future<Output = Result<bool, Self::Error>> + Send;
}

#[derive(Debug)]
pub enum AccessError {
    Denied,
    Unavailable,
}
#[derive(Debug, Clone)]
pub struct TenantGrant {
    pub org_id: String,
    pub tenant_id: TenantId,
}

/// Internal scheduling page only; these handles are not authorization grants.
pub struct ReadyTenantPage {
    pub entries: Vec<(TenantId, TenantRuntime)>,
    pub next_cursor: Option<String>,
    pub degraded: usize,
}

/// This database contains location and provisioning state, never membership grants.
pub struct TenantAccess<A> {
    catalog: TenantCatalog,
    path: PathBuf,
    authority: A,
}

impl TenantCatalog {
    // Only a mapping's random, persistent token can authorize recovery of a
    // published directory whose catalog transaction was interrupted.
    fn bootstrap_owned(&self, id: &TenantId, token: &str) -> crate::Result<TenantRuntime> {
        self.bootstrap_owned_with(id, token, |_| Ok(()))
    }
    fn bootstrap_owned_with(
        &self,
        id: &TenantId,
        token: &str,
        checkpoint: impl Fn(&str) -> crate::Result<()>,
    ) -> crate::Result<TenantRuntime> {
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let registered: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tenants WHERE id=?1)",
            [id.as_str()],
            |r| r.get(0),
        )?;
        let target = self.root.join("tenants").join(id.as_str());
        if !registered && !target.exists() {
            let staging = self.root.join("tenants").join(format!(
                ".creating-{}-{}",
                id.as_str(),
                Uuid::new_v4()
            ));
            crate::create_private_dir(&staging)?;
            let db_path = staging.join("tenant.sqlite3");
            crate::create_db(
                &db_path,
                crate::TENANT_APP,
                crate::TENANT_VERSION,
                crate::projects::PROJECT_SCHEMA,
            )?;
            let mut db = crate::open_db(&db_path, crate::TENANT_APP)?;
            let marker = db.transaction()?;
            marker.execute_batch(
                "CREATE TABLE pharos_provision_marker (token TEXT PRIMARY KEY NOT NULL) STRICT;",
            )?;
            marker.execute("INSERT INTO pharos_provision_marker VALUES (?1)", [token])?;
            marker.commit()?;
            drop(db);
            checkpoint("staged")?;
            fs::rename(staging, &target)?;
            checkpoint("published")?;
        }
        crate::directory(&target)?;
        let db = crate::open_db(&target.join("tenant.sqlite3"), crate::TENANT_APP)?;
        let stored: String =
            db.query_row("SELECT token FROM pharos_provision_marker", [], |r| {
                r.get(0)
            })?;
        if stored != token {
            return Err(crate::Error::OrphanedTenant);
        }
        if !registered {
            tx.execute("INSERT INTO tenants (id) VALUES (?1)", [id.as_str()])?;
        }
        tx.commit()?;
        checkpoint("catalogued")?;
        Ok(TenantRuntime {
            root: self.root.clone(),
            id: id.clone(),
        })
    }
}

fn check_file(path: &Path) -> Result<(), AccessError> {
    let m = fs::symlink_metadata(path).map_err(|_| AccessError::Unavailable)?;
    if !m.file_type().is_file() {
        return Err(AccessError::Unavailable);
    }
    #[cfg(unix)]
    if m.permissions().mode() & 0o077 != 0 {
        return Err(AccessError::Unavailable);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(PathBuf::from(name)) {
            Ok(m) => {
                if !m.file_type().is_file() {
                    return Err(AccessError::Unavailable);
                }
                #[cfg(unix)]
                if m.permissions().mode() & 0o077 != 0 {
                    return Err(AccessError::Unavailable);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(AccessError::Unavailable),
        }
    }
    Ok(())
}
fn connect(path: &Path) -> Result<Connection, AccessError> {
    check_file(path)?;
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| AccessError::Unavailable)?;
    c.busy_timeout(Duration::from_secs(5))
        .map_err(|_| AccessError::Unavailable)?;
    let app: i64 = c
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|_| AccessError::Unavailable)?;
    let version: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|_| AccessError::Unavailable)?;
    if app != APP || version != VERSION {
        return Err(AccessError::Unavailable);
    }
    Ok(c)
}
/// Internal mapping writer lock, acquired before identity then chat.
/// The connection is retained until the chat effect finishes.
pub(crate) struct BusinessMappingGuard { _connection:Connection, pub(crate) organization:String, token:String }
impl BusinessMappingGuard { pub(crate) fn token(&self)->&str {&self.token} }
pub(crate) fn business_mapping_gate(runtime:&TenantRuntime)->Result<BusinessMappingGuard,AccessError> {
    let root=runtime.root.parent().ok_or(AccessError::Unavailable)?;
    let path=root.join("mapping.sqlite");
    let c=connect(&path)?;
    c.busy_timeout(Duration::from_secs(2)).map_err(|_|AccessError::Unavailable)?;
    c.execute_batch("BEGIN IMMEDIATE").map_err(|_|AccessError::Unavailable)?;
    let (organization,token):(String,String)=c.query_row("SELECT org_id,token FROM mappings WHERE tenant_id=?1 AND state='ready'",[runtime.id().as_str()],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|AccessError::Denied)?;
    Ok(BusinessMappingGuard { _connection:c,organization,token })
}
/// Tenant registry writer gate also fences the provisioning marker.
pub(crate) struct BusinessTenantGuard { _connection:Connection }
pub(crate) fn business_tenant_gate(runtime:&TenantRuntime,token:&str)->crate::Result<BusinessTenantGuard> {
    let c=runtime.open_database()?;c.busy_timeout(Duration::from_secs(2))?;c.execute_batch("BEGIN IMMEDIATE")?;
    let marker:String=c.query_row("SELECT token FROM pharos_provision_marker",[],|r|r.get(0))?;
    let marker_count:i64=c.query_row("SELECT count(*) FROM pharos_provision_marker",[],|r|r.get(0))?;
    if marker_count!=1 || marker!=token {return Err(crate::Error::InvalidPath)}
    Ok(BusinessTenantGuard{_connection:c})
}
impl<A: MembershipAuthority> TenantAccess<A> {
    /// Provision only for a currently authorized organization administrator.
    pub async fn provision_for_admin(
        &self,
        principal: &str,
        org: &str,
    ) -> Result<TenantId, AccessError> {
        if org.is_empty() || org.len() > 256 || org.chars().any(char::is_control) {
            return Err(AccessError::Denied);
        }
        let role = self
            .authority
            .membership_role(principal, org)
            .await
            .map_err(|_| AccessError::Unavailable)?;
        if !role.as_deref().is_some_and(|v| {
            v.split(',')
                .map(str::trim)
                .any(|r| r == "owner" || r == "admin")
        }) {
            return Err(AccessError::Denied);
        }
        self.provision(org)
    }
    pub async fn is_admin(&self, principal: &str, tenant: &TenantId) -> Result<bool, AccessError> {
        let (grant, _) = self.resolve(principal, tenant).await?;
        let role = self
            .authority
            .membership_role(principal, &grant.org_id)
            .await
            .map_err(|_| AccessError::Unavailable)?;
        Ok(role.as_deref().is_some_and(|v| {
            v.split(',')
                .map(str::trim)
                .any(|r| r == "owner" || r == "admin")
        }))
    }
    /// Internal bounded keyset scan of provisioned mappings. Invalid stores are
    /// skipped and counted, while the cursor advances by scanned keys so one
    /// damaged tenant cannot starve healthy tenants. Callers must still perform
    /// live authorization at every effect boundary.
    pub fn ready_tenants_page(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<ReadyTenantPage, AccessError> {
        if !(1..=100).contains(&limit) {
            return Err(AccessError::Denied);
        }
        if after.is_some_and(|cursor| cursor.is_empty() || cursor.len() > 4096) {
            return Err(AccessError::Denied);
        }
        let db = connect(&self.path)?;
        let mut query=db.prepare("SELECT tenant_id FROM mappings WHERE state='ready' AND tenant_id>?1 ORDER BY tenant_id LIMIT ?2").map_err(|_|AccessError::Unavailable)?;
        let ids = query
            .query_map(params![after.unwrap_or(""), limit as i64], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|_| AccessError::Unavailable)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| AccessError::Unavailable)?;
        drop(query);
        let next_cursor = if ids.len() == limit {
            ids.last().cloned()
        } else {
            None
        };
        let mut entries = Vec::new();
        let mut degraded = 0;
        for id in ids {
            match TenantId::parse(&id).ok().and_then(|id| {
                self.authentication_runtime(&id)
                    .ok()
                    .map(|(_, runtime)| (id, runtime))
            }) {
                Some(entry) => entries.push(entry),
                None => degraded += 1,
            }
        }
        Ok(ReadyTenantPage {
            entries,
            next_cursor,
            degraded,
        })
    }

    /// Open a tenant solely to authenticate a credential stored there. No
    /// tenant data may be exposed until the credential and its owner have been
    /// independently verified against current membership.
    pub fn authentication_runtime(
        &self,
        id: &TenantId,
    ) -> Result<(String, TenantRuntime), AccessError> {
        let c = connect(&self.path)?;
        let org: Option<String> = c
            .query_row(
                "SELECT org_id FROM mappings WHERE tenant_id=?1 AND state='ready'",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AccessError::Unavailable)?;
        let org = org.ok_or(AccessError::Denied)?;
        let runtime = self.validate_mapping(&org, id)?;
        Ok((org, runtime))
    }
    /// Operator/readiness check for a persisted mapping, without granting a
    /// principal access. Verify the provisioning marker as well as catalog.
    pub fn validate_mapping(&self, org: &str, id: &TenantId) -> Result<TenantRuntime, AccessError> {
        let c = connect(&self.path)?;
        let token: Option<String> = c
            .query_row(
                "SELECT token FROM mappings WHERE org_id=?1 AND tenant_id=?2 AND state='ready'",
                params![org, id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AccessError::Unavailable)?;
        let token = token.ok_or(AccessError::Denied)?;
        let runtime = self
            .catalog
            .resolve(id)
            .map_err(|_| AccessError::Unavailable)?;
        let db = runtime
            .open_database()
            .map_err(|_| AccessError::Unavailable)?;
        let marker: String = db
            .query_row("SELECT token FROM pharos_provision_marker", [], |r| {
                r.get(0)
            })
            .map_err(|_| AccessError::Unavailable)?;
        if marker != token {
            return Err(AccessError::Unavailable);
        }
        Ok(runtime)
    }
    /// Resolve authorization and obtain the identity provider's current
    /// membership instance, never an identifier supplied by a client.
    pub async fn membership_id(
        &self,
        principal: &str,
        tenant: &TenantId,
    ) -> Result<String, AccessError> {
        let (grant, _) = self.resolve(principal, tenant).await?;
        self.authority
            .membership_id(principal, &grant.org_id)
            .await
            .map_err(|_| AccessError::Unavailable)?
            .ok_or(AccessError::Denied)
    }
    /// Explicitly create a fresh mapping store in an operator-controlled private directory.
    pub fn initialize(
        catalog: TenantCatalog,
        path: impl AsRef<Path>,
        authority: A,
    ) -> Result<Self, AccessError> {
        let path = path.as_ref().to_path_buf();
        let parent = path.parent().ok_or(AccessError::Unavailable)?;
        let metadata = fs::symlink_metadata(parent).map_err(|_| AccessError::Unavailable)?;
        if !metadata.file_type().is_dir() {
            return Err(AccessError::Unavailable);
        }
        #[cfg(unix)]
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(AccessError::Unavailable);
        }
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
        opts.open(&path).map_err(|_| AccessError::Unavailable)?;
        let mut c = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| AccessError::Unavailable)?;
        let tx = c.transaction().map_err(|_| AccessError::Unavailable)?;
        tx.pragma_update(None, "application_id", APP)
            .map_err(|_| AccessError::Unavailable)?;
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(|_| AccessError::Unavailable)?;
        tx.execute_batch("CREATE TABLE mappings (org_id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL UNIQUE, token TEXT NOT NULL UNIQUE, state TEXT NOT NULL CHECK(state IN ('provisioning','ready'))) STRICT;").map_err(|_| AccessError::Unavailable)?;
        tx.commit().map_err(|_| AccessError::Unavailable)?;
        Ok(Self {
            catalog,
            path,
            authority,
        })
    }
    pub fn open(
        catalog: TenantCatalog,
        path: impl AsRef<Path>,
        authority: A,
    ) -> Result<Self, AccessError> {
        let path = path.as_ref().to_path_buf();
        connect(&path)?;
        Ok(Self {
            catalog,
            path,
            authority,
        })
    }
    /// Operator-only provisioning, never invoked by reads. Unknown or unmarked storage is not adopted.
    pub fn provision(&self, org: &str) -> Result<TenantId, AccessError> {
        if org.is_empty() {
            return Err(AccessError::Unavailable);
        }
        let mut c = connect(&self.path)?;
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| AccessError::Unavailable)?;
        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT tenant_id, token, state FROM mappings WHERE org_id=?1",
                [org],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|_| AccessError::Unavailable)?;
        let (tenant, token, state) = match existing {
            Some(row) => row,
            None => {
                let id = format!("tenant-{}", Uuid::new_v4().simple());
                let token = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO mappings VALUES (?1,?2,?3,'provisioning')",
                    params![org, id, token],
                )
                .map_err(|_| AccessError::Unavailable)?;
                (id, token, "provisioning".to_string())
            }
        };
        tx.commit().map_err(|_| AccessError::Unavailable)?;
        // Serialize the full publish sequence across processes. The mapping and
        // token were committed first so a crash retains the recovery identity.
        let mut publication = connect(&self.path)?;
        let publication_tx = publication
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| AccessError::Unavailable)?;
        let id = TenantId::parse(&tenant).map_err(|_| AccessError::Unavailable)?;
        let current: String = publication_tx
            .query_row(
                "SELECT state FROM mappings WHERE org_id=?1 AND tenant_id=?2 AND token=?3",
                params![org, tenant, token],
                |r| r.get(0),
            )
            .map_err(|_| AccessError::Unavailable)?;
        if state == "ready" || current == "ready" {
            self.catalog
                .resolve(&id)
                .map_err(|_| AccessError::Unavailable)?;
            publication_tx
                .commit()
                .map_err(|_| AccessError::Unavailable)?;
            return Ok(id);
        }
        self.catalog
            .bootstrap_owned(&id, &token)
            .map_err(|_| AccessError::Unavailable)?;
        let runtime = self
            .catalog
            .resolve(&id)
            .map_err(|_| AccessError::Unavailable)?;
        let db = runtime
            .open_database()
            .map_err(|_| AccessError::Unavailable)?;
        let marker: String = db
            .query_row("SELECT token FROM pharos_provision_marker", [], |r| {
                r.get(0)
            })
            .map_err(|_| AccessError::Unavailable)?;
        if marker != token {
            return Err(AccessError::Unavailable);
        }
        // Provision the registry before publishing the tenant as ready. A retry
        // accepts only a fully valid registry; initialize refuses partial or
        // unknown schemas, so existing data is never repaired implicitly.
        if crate::agents::Registry::open(&runtime).is_err()
            && crate::agents::Registry::initialize(&runtime).is_err()
        {
            crate::agents::Registry::open(&runtime).map_err(|_| AccessError::Unavailable)?;
        }
        if runtime.collaboration().is_err() && runtime.initialize_collaboration().is_err() {
            runtime
                .collaboration()
                .map_err(|_| AccessError::Unavailable)?;
        }
        if crate::tenant_directory::Directory::open(&runtime).is_err()
            && crate::tenant_directory::Directory::initialize(&runtime).is_err()
        {
            crate::tenant_directory::Directory::open(&runtime)
                .map_err(|_| AccessError::Unavailable)?;
        }
        if crate::feedback::Ledger::open(&runtime).is_err()
            && crate::feedback::Ledger::initialize(&runtime).is_err()
        {
            crate::feedback::Ledger::open(&runtime).map_err(|_| AccessError::Unavailable)?;
        }
        crate::product_feedback::initialize(&runtime).map_err(|_| AccessError::Unavailable)?;
        #[cfg(feature = "identity")]
        if runtime.native_human_queue_v2().is_err() && runtime.initialize_native_human_queue_v2().is_err()
        {
            runtime
                .native_human_queue_v2()
                .map_err(|_| AccessError::Unavailable)?;
        }
        #[cfg(feature = "superagent")]
        if crate::superagent::Coordinator::open(&runtime).is_err()
            && crate::superagent::Coordinator::initialize(&runtime).is_err()
        {
            crate::superagent::Coordinator::open(&runtime).map_err(|_| AccessError::Unavailable)?;
        }
        let changed = publication_tx.execute("UPDATE mappings SET state='ready' WHERE org_id=?1 AND tenant_id=?2 AND token=?3 AND state='provisioning'", params![org,tenant,token]).map_err(|_| AccessError::Unavailable)?;
        if changed != 1 {
            let ready: bool = publication_tx.query_row("SELECT EXISTS(SELECT 1 FROM mappings WHERE org_id=?1 AND tenant_id=?2 AND token=?3 AND state='ready')", params![org, tenant, token], |r| r.get(0)).map_err(|_| AccessError::Unavailable)?;
            if !ready {
                return Err(AccessError::Unavailable);
            }
        }
        publication_tx
            .commit()
            .map_err(|_| AccessError::Unavailable)?;
        Ok(id)
    }
    pub async fn list(&self, principal: &str) -> Result<Vec<TenantGrant>, AccessError> {
        let orgs = self
            .authority
            .organizations_for(principal)
            .await
            .map_err(|_| AccessError::Unavailable)?;
        let c = connect(&self.path)?;
        let mut grants = Vec::new();
        for org in orgs {
            let tenant: Option<String> = c
                .query_row(
                    "SELECT tenant_id FROM mappings WHERE org_id=?1 AND state='ready'",
                    [&org],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|_| AccessError::Unavailable)?;
            if let Some(tenant) = tenant {
                let id = TenantId::parse(&tenant).map_err(|_| AccessError::Unavailable)?;
                self.catalog
                    .resolve(&id)
                    .map_err(|_| AccessError::Unavailable)?;
                grants.push(TenantGrant {
                    org_id: org,
                    tenant_id: id,
                });
            }
        }
        Ok(grants)
    }
    pub async fn resolve(
        &self,
        principal: &str,
        id: &TenantId,
    ) -> Result<(TenantGrant, TenantRuntime), AccessError> {
        let org: Option<String> = {
            let c = connect(&self.path)?;
            c.query_row(
                "SELECT org_id FROM mappings WHERE tenant_id=?1 AND state='ready'",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AccessError::Unavailable)?
        };
        let org = org.ok_or(AccessError::Denied)?;
        if !self
            .authority
            .is_member(principal, &org)
            .await
            .map_err(|_| AccessError::Unavailable)?
        {
            return Err(AccessError::Denied);
        }
        let runtime = self
            .catalog
            .resolve(id)
            .map_err(|_| AccessError::Unavailable)?;
        Ok((
            TenantGrant {
                org_id: org,
                tenant_id: id.clone(),
            },
            runtime,
        ))
    }
}

#[cfg(test)]
mod provisioning_checkpoint_tests {
    use super::*;
    #[test]
    fn process_crash_worker() {
        let Some(path) = std::env::var_os("PHAROS_PROVISION_CRASH_CATALOG") else {
            return;
        };
        let stage = std::env::var("PHAROS_PROVISION_CRASH_STAGE").unwrap();
        let catalog = TenantCatalog::open(path).unwrap();
        let id = TenantId::parse("tenant-crash").unwrap();
        catalog
            .bootstrap_owned_with(&id, "owned-crash-token", |at| {
                if at == stage {
                    std::process::exit(73);
                }
                Ok(())
            })
            .unwrap();
        panic!("crash checkpoint did not execute");
    }

    #[test]
    fn process_exit_at_publication_recovers_with_owned_marker() {
        for stage in ["published", "catalogued"] {
            let parent = tempfile::tempdir().unwrap();
            let path = parent.path().join("catalog");
            TenantCatalog::initialize(&path).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tenant_access::provisioning_checkpoint_tests::process_crash_worker",
                    "--nocapture",
                ])
                .env("PHAROS_PROVISION_CRASH_CATALOG", &path)
                .env("PHAROS_PROVISION_CRASH_STAGE", stage)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(73));
            let catalog = TenantCatalog::open(path).unwrap();
            let id = TenantId::parse("tenant-crash").unwrap();
            assert!(catalog.bootstrap_owned(&id, "wrong-token").is_err());
            assert_eq!(
                catalog
                    .bootstrap_owned(&id, "owned-crash-token")
                    .unwrap()
                    .id(),
                &id
            );
        }
    }
    #[test]
    fn interrupted_owned_publication_recovers_only_with_matching_token() {
        for checkpoint in ["staged", "published", "catalogued"] {
            let parent = tempfile::tempdir().unwrap();
            let catalog = TenantCatalog::initialize(parent.path().join("catalog")).unwrap();
            let id = TenantId::parse("tenant-checkpoint").unwrap();
            let result = catalog.bootstrap_owned_with(&id, "secret-owner-token", |stage| {
                if stage == checkpoint {
                    Err(crate::Error::Conflict)
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            if checkpoint != "staged" {
                assert!(catalog.bootstrap_owned(&id, "wrong-token").is_err());
            }
            let runtime = catalog.bootstrap_owned(&id, "secret-owner-token").unwrap();
            assert_eq!(runtime.id(), &id);
            let stored: String = runtime
                .open_database()
                .unwrap()
                .query_row("SELECT token FROM pharos_provision_marker", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(stored, "secret-owner-token");
        }
    }
}

// Internal identity binding for the invitation coordinator; no raw DB escapes.
#[cfg(feature = "identity")]
impl TenantAccess<crate::identity::IdentityMembership> {
    pub(crate) fn matches_checked_store(&self, store: &crate::identity::CheckedIdentity) -> bool {
        self.authority.matches_checked_store(store)
    }
}
