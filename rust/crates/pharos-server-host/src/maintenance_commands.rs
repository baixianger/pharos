//! Explicit offline operator commands. Legacy processes must be stopped and
//! independently verified; the advisory lease cannot fence old binaries.
use std::path::Path;

pub fn migrate_projects(
    root: &Path,
    tenant: &str,
    backup: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    let id = pharos_server::TenantId::parse(tenant)?;
    let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
    let runtime = catalog.resolve(&id)?;
    pharos_server::projects::migrate_v1_offline(&runtime, backup, &lease)?;
    Ok(())
}

pub fn migrate_nodes(root: &Path, backup: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let _lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    pharos_server::nodes::NodeStore::migrate_v1(root.join("nodes.sqlite"), backup).map_err(
        |_| "Node store migration failed; inspect original and retained backup before retry",
    )?;
    Ok(())
}

pub fn migrate_chat(
    root: &Path,
    tenant: &str,
    backup: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    let id = pharos_server::TenantId::parse(tenant)?;
    let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
    let runtime = catalog.resolve(&id)?;
    runtime.migrate_collaboration_offline(backup, &lease)?;
    Ok(())
}

pub fn migrate_chat_v4(root: &Path, tenant: &str, backup: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    let id = pharos_server::TenantId::parse(tenant)?;
    let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
    catalog.resolve(&id)?.migrate_collaboration_v4_offline(backup, &lease)?;
    Ok(())
}

pub fn migrate_chat_v5(root: &Path, tenant: &str, backup: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    let id = pharos_server::TenantId::parse(tenant)?;
    let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
    catalog.resolve(&id)?.migrate_collaboration_v5_offline(backup, &lease)?;
    Ok(())
}

pub fn migrate_native_human(root: &Path, tenant: &str, backup: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root)?;
    let id = pharos_server::TenantId::parse(tenant)?;
    let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
    let runtime = catalog.resolve(&id)?;
    pharos_server::native_human_queue::migrate_v1_to_v2(&runtime, &lease, backup).map_err(|_| "native human migration failed")?;
    Ok(())
}
