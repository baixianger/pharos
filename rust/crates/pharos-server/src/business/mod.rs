//! Internal, unmounted PG tenant transaction core. Not a validated Host backend.
pub(crate) mod catalog;
pub(crate) mod schema;
pub(crate) mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod worker_lock_tests;

mod host_seam;
mod generic_agent_facade;
pub use generic_agent_facade::{GenericAgentOwner,GenericAgentSession};
mod worker_seam;
pub(crate) use worker_seam::PgWorkerCapability;
pub mod worker_api;
pub mod connections_pg;
pub mod webhooks_pg;
mod webhooks_migration;
mod origin_maintenance;
mod model_keys_migration;
pub(crate) use host_seam::HumanBusiness;
pub use host_seam::HumanBusinessError;
#[cfg(test)]
mod fixture_seed;
#[cfg(test)]
mod http_fixture_seed;
#[cfg(test)]
mod catalog_v1;
#[cfg(test)]
mod v1_rejection_tests;
mod ledger;
pub use ledger::{BusinessLedger,BusinessScope,BusinessError,BusinessChannel,BusinessThread,BusinessMessage,BusinessAuthor,BusinessChannelMessage,BusinessMember,pg_agent_channel_send,pg_agent_channel_membership};
#[cfg(test)]
mod v1_strong_rejection_tests;

#[cfg(test)]
mod catalog_v2;
#[cfg(test)]
mod v2_rejection_tests;
#[cfg(test)]
mod catalog_v3;
#[cfg(test)]
mod acl_tests;
#[cfg(test)]
mod v3_rejection_tests;
#[cfg(test)]
mod worker_replay_tests;
#[cfg(all(test, feature = "superagent"))]
mod worker_fullchain_tests;

pub(crate) mod agent_catalog;
pub(crate) mod superagent_catalog;

#[cfg(feature = "superagent")]
pub use store::superagent_model::ModelSupervisor;

#[cfg(feature = "superagent")]
mod pg_superagent;
#[cfg(feature = "superagent")]
pub use pg_superagent::{PgSuperAgentService, PgRunLease, PgSuperAgentError, PgToolDispatch, PgToolSettlement, PgSuperAgentOwner, PgSubscriptionConfig};

pub(crate) mod human_catalog;

#[cfg(all(feature = "identity", feature = "superagent-test"))]
pub use store::owner_http_test_support;
mod directory_facade;
pub use directory_facade::{PgTenantRegistry,PgDirectoryScope,PgProjectsScope,DirectoryError,ProjectRegistryError,DirectoryNodeView,DirectorySessionView,DirectoryPublish,ProjectView,ProjectCheckout};

pub use store::human_worker::{PgHumanWorker,PgExecutionTarget};


mod tenant_provision;

pub(crate) mod generic_human_catalog;
pub mod collaboration_migration;
mod superagent_migration;
pub use superagent_migration::{migrate_v3_to_v4 as migrate_superagent_v3_offline_raw, migrate_v4_to_v5 as migrate_superagent_v4_offline_raw, migrate_v5_to_v6 as migrate_superagent_v5_offline_raw, migrate_v6_to_v7 as migrate_superagent_v6_offline_raw};
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_superagent_v6_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    migrate_superagent_v6_offline_raw(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn maintain_client_origins(checked:&crate::identity::PgIdentityStore,migration_url:&str,days:i64,dry_run:bool)->Result<(u64,u64,u64),BusinessError>{
    origin_maintenance::maintain(checked,migration_url,days,dry_run).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_model_keys_v1_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    model_keys_migration::migrate_v1_to_v2(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_webhooks_v1_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    webhooks_migration::migrate_v1_to_v2(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_superagent_v5_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    migrate_superagent_v5_offline_raw(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_superagent_v4_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    migrate_superagent_v4_offline_raw(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_superagent_v3_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<(),BusinessError>{
    migrate_superagent_v3_offline_raw(checked,migration_url).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
pub use collaboration_migration::CollaborationMigrationReport;
/// Public wrapper so the raw store error type stays private.
pub async fn migrate_collaboration_into_tenant(checked:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,sqlite_root:&std::path::Path)->Result<CollaborationMigrationReport,BusinessError>{
    collaboration_migration::migrate_collaboration(checked,tenant,sqlite_root).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}

/// Explicit fresh-schema setup only; production remains closed until independent
/// physical PG catalog measurement. Existing coordinator data is not migrated.
/// Explicit fresh-schema setup for the node/session directory.
pub async fn initialize_directory(checked:&crate::identity::PgIdentityStore, migration_url:&str)->Result<(),BusinessError>{
    crate::control::initializer::initialize(crate::control::initializer::ComponentKind::Directory,checked,crate::control::initializer::MigrationCredential(migration_url)).await.map_err(|_|BusinessError::Unavailable)
}
/// Explicit fresh-schema setup for the PostgreSQL project registry.
pub async fn initialize_projects(checked:&crate::identity::PgIdentityStore, migration_url:&str)->Result<(),BusinessError>{
    crate::control::initializer::initialize(crate::control::initializer::ComponentKind::Projects,checked,crate::control::initializer::MigrationCredential(migration_url)).await.map_err(|_|BusinessError::Unavailable)
}
/// Explicit fresh-schema setup for the generic Agent registry; production stays
/// closed until the measured catalog gate passes.
pub async fn initialize_generic_agent(checked:&crate::identity::PgIdentityStore, migration_url:&str)->Result<(),BusinessError>{
    crate::control::initializer::initialize(crate::control::initializer::ComponentKind::GenericAgentRegistry,checked,crate::control::initializer::MigrationCredential(migration_url)).await.map_err(|_|BusinessError::Unavailable)
}
pub async fn initialize_generic_human(checked:&crate::identity::PgIdentityStore, migration_url:&str)->Result<(),BusinessError>{
    crate::control::initializer::initialize(crate::control::initializer::ComponentKind::GenericHuman,checked,crate::control::initializer::MigrationCredential(migration_url)).await.map_err(|_|BusinessError::Unavailable)
}
#[cfg(test)]
mod generic_human_fixture;
pub use directory_facade::migrate_directory_v1_offline;
/// Offline v8 to v9 upgrade; all remote writers must be stopped separately.
pub async fn migrate_business_v8_offline(checked:&crate::identity::PgIdentityStore,migration_url:&str,root:&std::path::Path,lease:&crate::maintenance::ExclusiveMaintenanceLease)->Result<(),BusinessError>{
    store::root_migration::migrate_v8_to_v9(checked,migration_url,root,lease).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}


/// Client provenance is a claimed, record-only label. It never authorizes
/// anything and never enters model history or chat payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientOrigin { pub kind: String, pub instance: Option<String>, pub node: Option<String> }
impl ClientOrigin {
    pub fn parse(kind: &str, instance: Option<&str>, node: Option<&str>) -> Option<Self> {
        if !matches!(kind, "web"|"desktop"|"ios"|"android"|"node") { return None }
        let clean = |v: Option<&str>, max: usize| v.map(str::trim).filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)).map(str::to_owned);
        Some(Self { kind: kind.to_owned(), instance: clean(instance, 128), node: clean(node, 256) })
    }
}
#[cfg(feature = "superagent")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectChatMessage { pub id: String, pub run_id: String, pub role: String, pub body: String }
#[cfg(feature = "superagent")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectChatPage { pub messages: Vec<DirectChatMessage>, pub cursor: Option<i64> }
#[cfg(feature = "superagent")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectChatReceipt { pub message_id: String, pub run_id: String }
#[cfg(feature = "superagent")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuperAgentRunView { pub run_id: String, pub status: String }
#[cfg(feature = "superagent")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuperAgentBinding { pub channel_id: String, pub agent_id: String }

mod directory_witness;
pub(crate) use directory_witness::check_session_channel;

#[cfg(all(feature="identity",feature="superagent-test"))]
pub use store::receipt_test_support;
// Source-bound independent PG18 physical catalog measurements.
pub(crate) mod measured_pg;

/// Explicit per-component offline initialization on the checked identity pool.
/// Never accepts DDL or an arbitrary component name.
#[derive(Clone, Copy)]
pub enum MeasuredComponent { Business, Agents, SuperAgent, Human, ModelKeys, Connections, Webhooks }
/// Offline provisioning of a Super Agent identity: one credential and one
/// channel binding in pharos_agents, owned by the tenant's owner member.
/// The returned token is shown once and never stored in clear text.
pub async fn provision_superagent_agent(checked:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,channel:&str,model:&str,ttl_seconds:i64)->Result<(String,zeroize::Zeroizing<String>),BusinessError>{
    use rand::RngCore;
    use sha2::Digest;
    use crate::tenant_access::MembershipAuthority;
    if channel.is_empty()||channel.len()>256||model.is_empty()||model.len()>256||!(60..=90*86400).contains(&ttl_seconds){return Err(BusinessError::Invalid)}
    let control=crate::control::PgControlStore::open(checked).await.map_err(|_|BusinessError::Unavailable)?;
    let mapping=control.list_reservations(&tenant_owner_principal(checked,tenant).await?,None,64).await.map_err(|_|BusinessError::Unavailable)?;
    let org=mapping.mappings.iter().find(|m|&m.tenant_id==tenant).map(|m|m.organization_id.clone()).ok_or(BusinessError::Denied)?;
    let owner=tenant_owner_principal(checked,tenant).await?;
    let membership=crate::identity::IdentityMembership::new(&checked.clone().into()).membership_id(&owner,&org).await.map_err(|_|BusinessError::Unavailable)?.ok_or(BusinessError::Denied)?;
    let agent=uuid::Uuid::new_v4().to_string();
    let mut random=zeroize::Zeroizing::new([0u8;32]);rand::rngs::OsRng.fill_bytes(random.as_mut());
    let token=zeroize::Zeroizing::new(format!("pha1_{}",hex::encode(random.as_ref())));
    let digest=sha2::Sha256::digest(token.as_bytes()).to_vec();
    let db=checked.database();
    use better_auth::seaorm::sea_orm::{ConnectionTrait,TransactionTrait};
    let tx=db.begin().await.map_err(|_|BusinessError::Unavailable)?;
    let outcome:Result<(),BusinessError>=async {
        let sql1="INSERT INTO pharos_agents.credentials(tenant_id,agent_id,principal_id,membership_id,digest,expires_at) VALUES($1,$2,$3,$4,$5,clock_timestamp()+($6::bigint * interval '1 second'))";
        tx.execute_raw(better_auth::seaorm::sea_orm::Statement::from_sql_and_values(better_auth::seaorm::sea_orm::DbBackend::Postgres,sql1,vec![tenant.as_str().into(),agent.clone().into(),owner.into(),membership.into(),digest.into(),ttl_seconds.into()])).await.map_err(|_|BusinessError::Unavailable)?;
        let sql2="INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,$4,1)";
        tx.execute_raw(better_auth::seaorm::sea_orm::Statement::from_sql_and_values(better_auth::seaorm::sea_orm::DbBackend::Postgres,sql2,vec![tenant.as_str().into(),agent.clone().into(),channel.into(),model.into()])).await.map_err(|_|BusinessError::Unavailable)?;
        Ok(())
    }.await;
    match outcome {
        Ok(())=>{tx.commit().await.map_err(|_|BusinessError::UnknownCommit)?;Ok((agent,token))}
        Err(e)=>{let _=tx.rollback().await;Err(e)}
    }
}
async fn tenant_owner_principal(checked:&crate::identity::PgIdentityStore,tenant:&crate::TenantId)->Result<String,BusinessError>{
    use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
    let sql=format!("SELECT m.\"userId\" AS principal FROM pharos_identity.member m JOIN pharos_control.tenant_mappings t ON m.\"organizationId\"=t.organization_id WHERE t.tenant_id=$1 AND m.role='owner' ORDER BY m.id LIMIT 1");
    let row=checked.database().query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,sql,vec![tenant.as_str().into()])).await.map_err(|_|BusinessError::Unavailable)?.ok_or(BusinessError::Denied)?;
    row.try_get("","principal").map_err(|_|BusinessError::Unavailable)
}
/// Presence readiness for every mounted capability. This proves the store
/// exists and is reachable, not that its catalog matches; the per-request
/// validators still run on use.
pub async fn host_readiness(checked:&crate::identity::PgIdentityStore)->Vec<(&'static str,bool)> {
    use better_auth::seaorm::sea_orm::ConnectionTrait;
    let db=checked.database();
    let mut out=Vec::new();
    for (name,relation) in [
        ("control","pharos_control.control_manifest"),
        ("business","pharos_business.tenant_lifecycle"),
        ("directory","pharos_directory.sessions"),
        ("agents","pharos_agent_registry.agents"),
        ("nodes","pharos_nodes.credentials"),
        ("projects","pharos_projects.projects"),
        ("human","pharos_human_thread.requests"),
        ("superagent","pharos_superagent.manifest"),
        ("model_keys","pharos_model_keys.manifest"),
    ] {
        let sql=format!("SELECT to_regclass('{relation}') IS NOT NULL AS value");
        let ok=db.query_one_raw(better_auth::seaorm::sea_orm::Statement::from_string(better_auth::seaorm::sea_orm::DbBackend::Postgres,sql)).await.ok().flatten().and_then(|r|r.try_get::<bool>("","value").ok()).unwrap_or(false);
        out.push((name,ok));
    }
    out
}
/// Public Agent projection; never contains a bearer token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgAgentView {
    pub id: String,
    pub name: String,
    pub owner_principal_id: String,
    pub provider: Option<String>,
    pub session_ref: Option<String>,
    pub expires_at: i64,
    pub revoked: bool,
    pub capabilities: Vec<String>,
}
fn pg_agent_error(e: store::Error) -> BusinessError {
    match e {
        store::Error::Invalid => BusinessError::Invalid,
        store::Error::Denied => BusinessError::Denied,
        store::Error::Conflict => BusinessError::Conflict,
        store::Error::UnknownCommit => BusinessError::UnknownCommit,
        store::Error::MissingCapability => BusinessError::MissingCapability,
        store::Error::Unavailable => BusinessError::Unavailable,
    }
}
/// Registers one Agent for the authenticated human session; the token is returned once.
pub async fn pg_agent_register(
    checked: &crate::identity::PgIdentityStore,
    tenant: &crate::TenantId,
    proof: &crate::identity::PgAuthenticatedSession,
    name: &str,
    provider: Option<&str>,
    session_ref: Option<&str>,
    expires_at: i64,
    capabilities: &[String],
) -> Result<(PgAgentView, zeroize::Zeroizing<String>), BusinessError> {
    let (registry, actor) = store::generic_agent_registry::GenericAgentRegistry::open_user(checked, tenant, proof).await.map_err(pg_agent_error)?;
    let (id, token) = registry.register(&actor, name, provider, session_ref, expires_at, capabilities).await.map_err(pg_agent_error)?;
    let view = PgAgentView {
        id,
        name: name.trim().to_owned(),
        owner_principal_id: actor.principal.clone(),
        provider: provider.map(str::to_owned),
        session_ref: session_ref.map(str::to_owned),
        expires_at,
        revoked: false,
        capabilities: capabilities.to_vec(),
    };
    Ok((view, token))
}
/// Agents owned by the session principal, or all of them for an owner/admin.
pub async fn pg_agent_list(
    checked: &crate::identity::PgIdentityStore,
    tenant: &crate::TenantId,
    proof: &crate::identity::PgAuthenticatedSession,
) -> Result<Vec<PgAgentView>, BusinessError> {
    let (registry, actor) = store::generic_agent_registry::GenericAgentRegistry::open_user(checked, tenant, proof).await.map_err(pg_agent_error)?;
    let control = crate::control::PgControlStore::open(checked).await.map_err(|_| BusinessError::Unavailable)?;
    let mapping = control.lookup_reserved_tenant(&actor.principal, tenant).await.map_err(|e| match e {
        crate::control::ControlError::Denied => BusinessError::Denied,
        _ => BusinessError::Unavailable,
    })?;
    let membership = crate::identity::IdentityMembership::new(&checked.clone().into());
    let admin = membership.role(&actor.principal, &mapping.organization_id).await.ok().flatten().is_some_and(|role| role.split(',').map(str::trim).any(|r| matches!(r, "owner" | "admin")));
    let rows = registry.list(&actor, admin).await.map_err(pg_agent_error)?;
    Ok(rows.into_iter().map(|a| PgAgentView { id: a.id, name: a.name, owner_principal_id: a.owner_principal, provider: a.provider, session_ref: a.session_ref, expires_at: a.expires_at, revoked: a.revoked, capabilities: a.capabilities }).collect())
}
/// Revocation only reduces authority.
pub async fn pg_agent_revoke(
    checked: &crate::identity::PgIdentityStore,
    tenant: &crate::TenantId,
    proof: &crate::identity::PgAuthenticatedSession,
    agent: &str,
) -> Result<(), BusinessError> {
    let (registry, actor) = store::generic_agent_registry::GenericAgentRegistry::open_user(checked, tenant, proof).await.map_err(pg_agent_error)?;
    registry.revoke(&actor, agent).await.map_err(pg_agent_error)
}

/// Offline migration provisioning of an already reserved tenant; no session is minted.
pub async fn provision_tenant_offline(checked:&crate::identity::PgIdentityStore,org:&str,tenant:&crate::TenantId)->Result<(),BusinessError>{
    tenant_provision::provision_offline(checked,org,tenant).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
/// Tenants the principal currently holds with a ready business lifecycle row.
/// Reservation alone is not readiness; the Host must not treat it as such.
pub async fn ready_tenants(checked:&crate::identity::PgIdentityStore,principal:&str)->Result<Vec<(String,String)>,BusinessError>{
    tenant_provision::ready_tenants(checked,principal).await.map_err(|e|match e {store::Error::Invalid=>BusinessError::Invalid,store::Error::Denied=>BusinessError::Denied,store::Error::Conflict=>BusinessError::Conflict,store::Error::UnknownCommit=>BusinessError::UnknownCommit,store::Error::MissingCapability=>BusinessError::MissingCapability,store::Error::Unavailable=>BusinessError::Unavailable})
}
pub async fn initialize_measured_component(checked:&crate::identity::PgIdentityStore,migration_url:&str,component:MeasuredComponent)->Result<(),crate::control::ControlError>{
    use crate::control::initializer::{initialize,ComponentKind,MigrationCredential};
    let kind=match component {MeasuredComponent::Business=>ComponentKind::Business,MeasuredComponent::Agents=>ComponentKind::Agents,MeasuredComponent::SuperAgent=>ComponentKind::SuperAgent,MeasuredComponent::Human=>ComponentKind::Human,MeasuredComponent::ModelKeys=>ComponentKind::ModelKeys,MeasuredComponent::Connections=>ComponentKind::Connections,MeasuredComponent::Webhooks=>ComponentKind::Webhooks};
    initialize(kind,checked,MigrationCredential(migration_url)).await
}
/// Fixed diagnostic classes: no backend error, SQL, URL, or credential is exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasuredVerifyError { Unavailable, BusinessCatalogRejected, BusinessBindingRejected }
fn classify_delete_grant(value:Result<bool,()>)->Result<(),MeasuredVerifyError>{
    match value {Ok(true)=>Err(MeasuredVerifyError::BusinessCatalogRejected),Ok(false)=>Ok(()),Err(())=>Err(MeasuredVerifyError::Unavailable)}
}
#[cfg(test)] mod measured_diagnostic_tests {
    #[test] fn sql_error_is_not_a_catalog_mismatch() {
        use super::{classify_delete_grant as classify,MeasuredVerifyError as E};
        assert_eq!(classify(Ok(false)),Ok(()));
        assert_eq!(classify(Ok(true)),Err(E::BusinessCatalogRejected));
        assert_eq!(classify(Err(())),Err(E::Unavailable));
    }
}
/// Revalidate the actual namespace and identity binding as the app role.
pub async fn verify_measured_components(checked:&crate::identity::PgIdentityStore)->Result<(),MeasuredVerifyError>{
    use MeasuredVerifyError::*;
    if !(measured_pg::business()&&measured_pg::agent()&&measured_pg::superagent()){return Err(Unavailable)}
    let id=crate::control::initializer::checked_identity(checked).await.map_err(|_|Unavailable)?;
    crate::control::PgControlStore::open(checked).await.map_err(|_|Unavailable)?;
    use better_auth::seaorm::sea_orm::{ConnectionTrait,TransactionTrait,DbBackend,Statement};
    let db=checked.database();
    let tx=db.begin().await.map_err(|_|Unavailable)?;
    // Classify only the independently observed forbidden DELETE grant.
    // A query/decoding error is always Unavailable, never a mismatch.
    let privilege=tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT pg_catalog.has_table_privilege($1::text,'pharos_business.messages','DELETE') AS value",vec![id.2.clone().into()])).await.map_err(|_|Unavailable)?.ok_or(Unavailable)?;
    classify_delete_grant(privilege.try_get::<bool>("","value").map_err(|_|()))?;
    catalog::validate(&tx,&id.1,&id.2).await.map_err(|_|Unavailable)?;
    let rows=tx.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_business.manifest".to_owned())).await.map_err(|_|Unavailable)?;
    if rows.len()!=1{return Err(BusinessBindingRejected)}
    let row=&rows[0];
    let version:i32=row.try_get("","format_version").map_err(|_|Unavailable)?;
    let nonce:String=row.try_get("","nonce").map_err(|_|Unavailable)?;
    let database:String=row.try_get("","identity_database").map_err(|_|Unavailable)?;
    let owner:String=row.try_get("","owner_role").map_err(|_|Unavailable)?;
    let app:String=row.try_get("","app_role").map_err(|_|Unavailable)?;
    if version!=9 || (&database,&owner,&app,&nonce)!=(&id.0,&id.1,&id.2,&id.3){return Err(BusinessBindingRejected)}
    tx.rollback().await.map_err(|_|Unavailable)?;
    store::validate_namespace(checked).await.map_err(|_|Unavailable)?;
    store::validate_agents_namespace(checked).await.map_err(|_|Unavailable)?;
    superagent_catalog::validate(&db,&id.1,&id.2).await.map_err(|_|Unavailable)?;
    superagent_catalog::validate_manifest(&db,&id.1,&id.2,&id.0,&id.3).await.map_err(|_|Unavailable)?;Ok(())
}

#[cfg(all(test, feature = "superagent-test"))]
mod receipt_framework_seed;
#[cfg(all(test, feature = "superagent-test"))]
mod receipt_pending_real_identity;
#[cfg(all(test, feature = "superagent-test"))]
mod receipt_owner_fullchain;
#[cfg(test)] mod receipt_trace;
#[cfg(test)] pub(crate) mod receipt_target_guard;
#[cfg(test)] mod receipt_supervisor;

// Independent generic Agent credential registry; distinct from SA model bindings.
pub(crate) mod generic_agent_catalog;

pub mod files_memory;

/// Quote a validated application role identifier for grant text.
pub(crate) fn quoted_role(role:&str)->Result<String,store::Error>{
    if role.is_empty()||role.len()>63||!role.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'){return Err(store::Error::Invalid)}
    Ok(format!("\"{role}\""))
}
