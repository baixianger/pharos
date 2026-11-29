//! Cross-process ownership of the volatile Native Human Board service.
use pharos_server::{
    TenantCatalog, TenantId,
    maintenance::{ExclusiveMaintenanceLease, HostLease, NativeHumanExclusiveLease},
};
use std::{os::unix::fs::PermissionsExt, process::Command};

#[test]
fn native_lease_child() {
    let Some(root) = std::env::var_os("PHAROS_TEST_NATIVE_LEASE_ROOT") else {
        return;
    };
    if std::env::var_os("PHAROS_TEST_MAINTENANCE").is_some() {
        if ExclusiveMaintenanceLease::acquire(std::path::Path::new(&root)).is_err() {
            std::process::exit(74);
        }
    } else if NativeHumanExclusiveLease::acquire(std::path::Path::new(&root)).is_err() {
        std::process::exit(73);
    }
}
#[test]
fn native_lease_is_exclusive_across_processes_and_bound_to_root() {
    let parent = tempfile::tempdir().unwrap();
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(parent.path().join("catalog")).unwrap();
    let runtime = catalog
        .bootstrap(&TenantId::parse("tenant-native").unwrap())
        .unwrap();
    let host = HostLease::acquire(parent.path()).unwrap();
    let lease = NativeHumanExclusiveLease::acquire(parent.path()).unwrap();
    assert!(lease.valid_for(&runtime));
    assert!(NativeHumanExclusiveLease::acquire(parent.path()).is_err());
    let child = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "native_lease_child"])
            .env("PHAROS_TEST_NATIVE_LEASE_ROOT", parent.path())
            .status()
            .unwrap()
    };
    assert_eq!(child().code(), Some(73));
    drop(host);
    assert!(ExclusiveMaintenanceLease::acquire(parent.path()).is_err());
    let maintenance_child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "native_lease_child"])
        .env("PHAROS_TEST_NATIVE_LEASE_ROOT", parent.path())
        .env("PHAROS_TEST_MAINTENANCE", "1")
        .status()
        .unwrap();
    assert_eq!(maintenance_child.code(), Some(74));
    drop(lease);
    assert!(child().success());
    let maintenance = ExclusiveMaintenanceLease::acquire(parent.path()).unwrap();
    assert_eq!(child().code(), Some(73));
    drop(maintenance);
    assert!(child().success());
}
