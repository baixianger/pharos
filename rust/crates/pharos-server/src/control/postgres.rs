//! Central mapping operations. Staging draft, not compiled or accepted.
mod reserve_session;
pub use reserve_session::{SessionReservation, SessionReservationError};
use super::{ControlError as E, ControlMapping, ReservationPage, catalog, schema, valid_input};
use crate::{
    TenantId,
    identity::{PgIdentityError, PgIdentityStore, control_validate_app},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};

type Result<T> = std::result::Result<T, E>;
#[cfg(test)]
tokio::task_local! { pub(super) static INITIALIZE_PHASE: std::sync::Arc<std::sync::Mutex<&'static str>>; }
#[cfg(test)]
pub(super) fn phase(value: &'static str) {
    let _ = INITIALIZE_PHASE.try_with(|observer| {
        if let Ok(mut current) = observer.lock() {
            *current = value;
        }
    });
}
macro_rules! mark_phase {
    ($value:literal) => {
        #[cfg(test)]
        phase($value);
    };
}

fn identity_error(e: PgIdentityError) -> E {
    match e {
        PgIdentityError::UnsupportedSchema => E::UnsupportedSchema,
        _ => E::Unavailable,
    }
}
async fn bounded<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(30), future)
        .await
        .map_err(|_| E::Unavailable)?
}
async fn rollback(tx: DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
async fn commit(tx: DatabaseTransaction) -> Result<()> {
    // Timeout or transport error means the commit outcome is unknown.
    tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
#[cfg(test)]
pub(super) struct MembershipHook {
    pub principal: String,
    pub organization: String,
    pub entered: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}
#[cfg(test)]
pub(super) struct DirectoryCandidatesHook {
    pub principal: String,
    pub backend_pid: std::sync::atomic::AtomicI32,
    pub release_observed: std::sync::atomic::AtomicBool,
    pub entered: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}
#[derive(Clone)]
pub struct PgControlStore {
    identity_binding: std::sync::Arc<()>,
    db: DatabaseConnection,
    nonce: String,
    owner: String,
    app: String,
    database: String,
    #[cfg(test)]
    pub(super) test_hook: Option<std::sync::Arc<MembershipHook>>,
    #[cfg(test)]
    pub(super) directory_hook: Option<std::sync::Arc<DirectoryCandidatesHook>>,
}
fn stmt(sql: &str, args: Vec<better_auth::seaorm::sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, args)
}
async fn exec<C: ConnectionTrait>(c: &C, sql: &str) -> Result<()> {
    c.execute_unprepared(sql)
        .await
        .map(|_| ())
        .map_err(|_| E::Unavailable)
}
async fn identity<C: ConnectionTrait>(c: &C) -> Result<(String, String, String, String)> {
    let rows = c.query_all_raw(stmt("SELECT format_version, current_database()::text AS db, current_user::text AS role, owner_role, app_role, instance_nonce FROM pharos_identity.pharos_identity_manifest", vec![])).await.map_err(|_| E::Unavailable)?;
    if rows.len() != 1 {
        return Err(E::UnsupportedSchema);
    }
    let row = &rows[0];
    if row
        .try_get::<i32>("", "format_version")
        .map_err(|_| E::UnsupportedSchema)?
        != 2
    {
        return Err(E::UnsupportedSchema);
    }
    let db: String = row.try_get("", "db").map_err(|_| E::UnsupportedSchema)?;
    let role: String = row.try_get("", "role").map_err(|_| E::UnsupportedSchema)?;
    let owner: String = row
        .try_get("", "owner_role")
        .map_err(|_| E::UnsupportedSchema)?;
    let app: String = row
        .try_get("", "app_role")
        .map_err(|_| E::UnsupportedSchema)?;
    let nonce: String = row
        .try_get("", "instance_nonce")
        .map_err(|_| E::UnsupportedSchema)?;
    if owner == app || uuid::Uuid::parse_str(&nonce).is_err() || (role != owner && role != app) {
        return Err(E::UnsupportedSchema);
    }
    Ok((db, owner, app, nonce))
}
async fn manifest<C: ConnectionTrait>(c: &C, id: &(String, String, String, String)) -> Result<()> {
    let rows = c.query_all_raw(stmt("SELECT format_version, identity_nonce::text AS nonce, identity_database, owner_role, app_role FROM pharos_control.control_manifest",vec![])).await.map_err(|_| E::Unavailable)?;
    if rows.len() != 1 {
        return Err(E::UnsupportedSchema);
    }
    let r = &rows[0];
    let v: i32 = r
        .try_get("", "format_version")
        .map_err(|_| E::UnsupportedSchema)?;
    let nonce: String = r.try_get("", "nonce").map_err(|_| E::UnsupportedSchema)?;
    let db: String = r
        .try_get("", "identity_database")
        .map_err(|_| E::UnsupportedSchema)?;
    let owner: String = r
        .try_get("", "owner_role")
        .map_err(|_| E::UnsupportedSchema)?;
    let app: String = r
        .try_get("", "app_role")
        .map_err(|_| E::UnsupportedSchema)?;
    if v != 1 || (&db, &owner, &app, &nonce) != (&id.0, &id.1, &id.2, &id.3) {
        return Err(E::UnsupportedSchema);
    }
    Ok(())
}
async fn current_role<C: ConnectionTrait>(c: &C) -> Result<String> {
    c.query_one_raw(stmt("SELECT current_user::text AS role", vec![]))
        .await
        .map_err(|_| E::Unavailable)?
        .ok_or(E::Unavailable)?
        .try_get("", "role")
        .map_err(|_| E::Unavailable)
}
const RESERVATION_CAP: usize = 256;
const PAGE_CAP: u32 = 64;
pub(super) fn validate_unique_candidates(candidates: &[(ControlMapping, String)]) -> Result<()> {
    let mut orgs = std::collections::HashSet::new();
    let mut tenants = std::collections::HashSet::new();
    for (mapping, member) in candidates {
        if !valid_input(member, 512)
            || !orgs.insert(&mapping.organization_id)
            || !tenants.insert(mapping.tenant_id.as_str())
        {
            return Err(E::Unavailable);
        }
    }
    Ok(())
}
pub(super) fn valid_member_roles(role: &str) -> bool {
    let mut saw = false;
    for item in role.split(',').map(str::trim) {
        if !matches!(item, "owner" | "admin" | "member") {
            return false;
        }
        saw = true;
    }
    saw
}
impl PgControlStore {
    pub async fn initialize(migration_url: &str, checked: &PgIdentityStore) -> Result<Self> {
        Self::initialize_inner(migration_url, checked).await
    }
    async fn initialize_inner(migration_url: &str, checked: &PgIdentityStore) -> Result<Self> {
        super::initializer::initialize(
            super::initializer::ComponentKind::Control,
            checked,
            super::initializer::MigrationCredential(migration_url),
        )
        .await?;
        mark_phase!("reopen");
        bounded(Self::open_inner(checked)).await
    }
    pub async fn open(checked: &PgIdentityStore) -> Result<Self> {
        bounded(Self::open_inner(checked)).await
    }
    async fn open_inner(checked: &PgIdentityStore) -> Result<Self> {
        let db = checked.database();
        let nonce = control_validate_app(&db).await.map_err(identity_error)?;
        let id = identity(&db).await?;
        if nonce != id.3 {
            return Err(E::UnsupportedSchema);
        }
        manifest(&db, &id).await?;
        catalog::validate(&db, &id.1, &id.2).await?;
        Ok(Self {
            identity_binding: checked.identity_binding(),
            db,
            database: id.0,
            owner: id.1,
            app: id.2,
            nonce: id.3,
            #[cfg(test)]
            test_hook: None,
            #[cfg(test)]
            directory_hook: None,
        })
    }
    async fn membership<C: ConnectionTrait>(
        &self,
        tx: &C,
        principal: &str,
        org: &str,
        reserve: bool,
    ) -> Result<String> {
        let rows=tx.query_all_raw(stmt("SELECT id, role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.into(),principal.into()])).await.map_err(|_| E::Unavailable)?;
        if rows.is_empty() {
            return Err(E::Denied);
        }
        if rows.len() != 1 {
            return Err(E::Unavailable);
        }
        let id: String = rows[0].try_get("", "id").map_err(|_| E::Unavailable)?;
        let role: String = rows[0].try_get("", "role").map_err(|_| E::Unavailable)?;
        if reserve
            && !role
                .split(',')
                .map(str::trim)
                .any(|r| r == "owner" || r == "admin")
        {
            return Err(E::Denied);
        }
        #[cfg(test)]
        if let Some(hook) = &self.test_hook {
            if hook.principal == principal && hook.organization == org {
                hook.entered.notify_one();
                tokio::time::timeout(std::time::Duration::from_secs(10), hook.release.notified())
                    .await
                    .map_err(|_| E::Unavailable)?;
            }
        }
        Ok(id)
    }
    // Validate exact one live membership and hold its share lock through commit.
    async fn directory_member<C: ConnectionTrait>(
        &self,
        tx: &C,
        principal: &str,
        org: &str,
    ) -> Result<String> {
        let rows = tx.query_all_raw(stmt("SELECT id, role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE", vec![org.into(), principal.into()])).await.map_err(|_| E::Unavailable)?;
        if rows.is_empty() {
            return Err(E::Denied);
        }
        if rows.len() != 1 {
            return Err(E::Unavailable);
        }
        let role: String = rows[0].try_get("", "role").map_err(|_| E::Unavailable)?;
        if !valid_member_roles(&role) {
            return Err(E::Unavailable);
        }
        let id: String = rows[0].try_get("", "id").map_err(|_| E::Unavailable)?;
        if !valid_input(&id, 512) {
            return Err(E::Unavailable);
        }
        Ok(id)
    }
    /// Read a reservation by tenant after current exact-one membership check.
    /// It conveys neither tenant runtime nor business readiness.
    pub async fn lookup_reserved_tenant(
        &self,
        principal: &str,
        tenant: &TenantId,
    ) -> Result<ControlMapping> {
        if !valid_input(principal, 512) {
            return Err(E::Invalid);
        }
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome = bounded(async {
            exec(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
            let expected = (
                self.database.clone(),
                self.owner.clone(),
                self.app.clone(),
                self.nonce.clone(),
            );
            if identity(&tx).await? != expected || current_role(&tx).await? != self.app {
                return Err(E::UnsupportedSchema);
            }
            manifest(&tx, &expected).await?;
            let row = tx
                .query_one_raw(stmt(
                    "SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",
                    vec![tenant.as_str().into()],
                ))
                .await
                .map_err(|_| E::Unavailable)?
                .ok_or(E::Denied)?;
            let org: String = row
                .try_get("", "organization_id")
                .map_err(|_| E::Unavailable)?;
            self.directory_member(&tx, principal, &org).await?;
            Ok(ControlMapping {
                organization_id: org,
                tenant_id: tenant.clone(),
            })
        })
        .await;
        match outcome {
            Ok(value) => {
                commit(tx).await?;
                Ok(value)
            }
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    /// Bounded keyset page, cap applies to the caller's whole reservation set.
    /// This is not a ready-tenant listing. Any visible duplicate/invalid role,
    /// concurrent removal during collection or overflow fails the whole request.
    pub async fn list_reservations(
        &self,
        principal: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ReservationPage> {
        if !valid_input(principal, 512)
            || after.is_some_and(|v| !valid_input(v, 512))
            || !(1..=PAGE_CAP).contains(&limit)
        {
            return Err(E::Invalid);
        }
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome=bounded(async {
            exec(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
            let expected=(self.database.clone(),self.owner.clone(),self.app.clone(),self.nonce.clone());
            if identity(&tx).await?!=expected || current_role(&tx).await?!=self.app { return Err(E::UnsupportedSchema); }
            manifest(&tx,&expected).await?;
            let rows=tx.query_all_raw(stmt("SELECT t.organization_id,t.tenant_id,m.id AS member_id FROM pharos_identity.member m JOIN pharos_control.tenant_mappings t ON m.\"organizationId\"=(t.organization_id COLLATE \"default\") WHERE m.\"userId\"=$1 ORDER BY t.organization_id COLLATE \"C\",m.id COLLATE \"C\" LIMIT 257",vec![principal.into()])).await.map_err(|_|E::Unavailable)?;
            if rows.len()>RESERVATION_CAP {return Err(E::Unavailable)}
            let mut candidates=Vec::with_capacity(rows.len());
            for row in rows {
                let org:String=row.try_get("","organization_id").map_err(|_|E::Unavailable)?;
                let tenant:String=row.try_get("","tenant_id").map_err(|_|E::Unavailable)?;
                let member:String=row.try_get("","member_id").map_err(|_|E::Unavailable)?;
                candidates.push((ControlMapping{organization_id:org,tenant_id:TenantId::parse(&tenant).map_err(|_|E::UnsupportedSchema)?},member));
            }
            validate_unique_candidates(&candidates)?;
            #[cfg(test)]
            if let Some(hook)=&self.directory_hook {
                if hook.principal==principal {
                    let pid:i32=tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get("","pid").map_err(|_|E::Unavailable)?;
                    hook.backend_pid.store(pid,std::sync::atomic::Ordering::SeqCst);
                    hook.entered.notify_one();
                    tokio::time::timeout(std::time::Duration::from_secs(10),hook.release.notified()).await.map_err(|_|E::Unavailable)?;
                    hook.release_observed.store(true,std::sync::atomic::Ordering::SeqCst);
                }
            }
            let mut all=Vec::with_capacity(candidates.len());
            for (mapping,selected_member) in candidates {
                let locked=self.directory_member(&tx,principal,&mapping.organization_id).await.map_err(|e|if matches!(e,E::Denied){E::Unavailable}else{e})?;
                if locked!=selected_member {return Err(E::Unavailable)}
                all.push(mapping);
            }
            let mut remaining=all.into_iter().filter(|m|after.is_none_or(|a|m.organization_id.as_bytes()>a.as_bytes()));
            let mappings:Vec<_>=remaining.by_ref().take(limit as usize).collect();
            let next_cursor=if remaining.next().is_some(){mappings.last().map(|m|m.organization_id.clone())}else{None};
            Ok(ReservationPage{mappings,next_cursor})
        }).await;
        match outcome {
            Ok(value) => {
                commit(tx).await?;
                Ok(value)
            }
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    pub async fn lookup_org(&self, principal: &str, org: &str) -> Result<Option<ControlMapping>> {
        self.lookup_org_inner(principal, org).await
    }
    async fn lookup_org_inner(&self, principal: &str, org: &str) -> Result<Option<ControlMapping>> {
        if !valid_input(principal, 512) || !valid_input(org, 512) {
            return Err(E::Invalid);
        }
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome = bounded(async {
            exec(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
            let expected = (self.database.clone(), self.owner.clone(), self.app.clone(), self.nonce.clone());
            if identity(&tx).await? != expected || current_role(&tx).await? != self.app { return Err(E::UnsupportedSchema); }
            manifest(&tx, &expected).await?;
        self.membership(&tx,principal,org,false).await?;
        let row=tx.query_one_raw(stmt("SELECT tenant_id FROM pharos_control.tenant_mappings WHERE organization_id=$1 COLLATE \"C\"",vec![org.into()])).await.map_err(|_| E::Unavailable)?;
        let mapping = row.map(|r| {let s:String=r.try_get("","tenant_id").map_err(|_| E::UnsupportedSchema)?; Ok(ControlMapping{organization_id:org.into(),tenant_id:TenantId::parse(&s).map_err(|_| E::UnsupportedSchema)?})}).transpose()?;
            Ok(mapping)
        }).await;
        match outcome {
            Ok(value) => {
                commit(tx).await?;
                Ok(value)
            }
            Err(error) => {
                if rollback(tx).await.is_err() {
                    Err(E::Unavailable)
                } else {
                    Err(error)
                }
            }
        }
    }
    pub async fn reserve_org(
        &self,
        principal: &str,
        org: &str,
        key: &str,
    ) -> Result<ControlMapping> {
        self.reserve_org_inner(principal, org, key).await
    }
    async fn reserve_org_inner(
        &self,
        principal: &str,
        org: &str,
        key: &str,
    ) -> Result<ControlMapping> {
        if !valid_input(principal, 512) || !valid_input(org, 512) || !valid_input(key, 200) {
            return Err(E::Invalid);
        }
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome = bounded(async {
            exec(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
            let expected = (self.database.clone(), self.owner.clone(), self.app.clone(), self.nonce.clone());
            if identity(&tx).await? != expected || current_role(&tx).await? != self.app { return Err(E::UnsupportedSchema); }
            manifest(&tx, &expected).await?;
        let member=self.membership(&tx,principal,org,true).await?;
        tx.execute_raw(stmt("INSERT INTO pharos_control.mapping_receipts(principal_id,request_key,membership_id,organization_id) VALUES ($1,$2,$3,$4) ON CONFLICT (principal_id,request_key) DO NOTHING",vec![principal.into(),key.into(),member.clone().into(),org.into()])).await.map_err(|_| E::Unavailable)?;
        let r=tx.query_one_raw(stmt("SELECT membership_id,organization_id FROM pharos_control.mapping_receipts WHERE principal_id=$1 AND request_key=$2",vec![principal.into(),key.into()])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?;
        let old_member:String=r.try_get("","membership_id").map_err(|_| E::Unavailable)?; let old_org:String=r.try_get("","organization_id").map_err(|_| E::Unavailable)?;
        if old_member!=member || old_org!=org {return Err(E::Conflict)}
        let candidate=format!("tenant-{}",uuid::Uuid::new_v4().simple());
        tx.execute_raw(stmt("INSERT INTO pharos_control.tenant_mappings(organization_id,tenant_id) VALUES($1,$2) ON CONFLICT (organization_id) DO NOTHING",vec![org.into(),candidate.into()])).await.map_err(|_| E::Unavailable)?;
        let r=tx.query_one_raw(stmt("SELECT tenant_id FROM pharos_control.tenant_mappings WHERE organization_id=$1",vec![org.into()])).await.map_err(|_| E::Unavailable)?.ok_or(E::Unavailable)?;
        let tenant:String=r.try_get("","tenant_id").map_err(|_| E::Unavailable)?;
        let result=ControlMapping{organization_id:org.into(),tenant_id:TenantId::parse(&tenant).map_err(|_| E::UnsupportedSchema)?};
            Ok(result)
        }).await;
        match outcome {
            Ok(value) => {
                commit(tx).await?;
                Ok(value)
            }
            Err(error) => {
                if rollback(tx).await.is_err() {
                    Err(E::Unavailable)
                } else {
                    Err(error)
                }
            }
        }
    }
}
