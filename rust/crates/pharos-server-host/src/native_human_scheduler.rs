//! Independent expiry cleanup for explicitly enabled native Human Board queues.
use pharos_server::{
    maintenance::HostLease,
    tenant_access::{MembershipAuthority, TenantAccess},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Default)]
pub struct SweepHealth {
    pub pages: AtomicU64,
    pub failures: AtomicU64,
    pub tenants_swept: AtomicU64,
}

/// The blocking task retains the service and its exclusive lease until exit.
pub fn start_secret(
    service: Arc<pharos_server::native_human_queue::SecretTransitService>,
    stop: Arc<AtomicBool>,
    health: Arc<SweepHealth>,
) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || {
        while !stop.load(Ordering::Acquire) {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map(|v| v.as_secs().min(i64::MAX as u64) as i64);
            if now.ok().and_then(|n| service.sweep(n).ok()).is_none() {
                health.failures.fetch_add(1, Ordering::Relaxed);
            }
            std::thread::park_timeout(std::time::Duration::from_secs(1));
        }
    })
}

/// This independent timer keeps ephemeral cards and permits bounded even if a
/// tenant database sweep blocks. The caller stops and awaits both workers.
pub fn start_relay(
    relay: Arc<pharos_server::native_human_read::Relay>,
    stop: Arc<AtomicBool>,
    health: Arc<SweepHealth>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
        while !stop.load(Ordering::Acquire) {
            timer.tick().await;
            if stop.load(Ordering::Acquire) {
                break;
            }
            let result = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|now| relay.sweep(now.as_secs().min(i64::MAX as u64) as i64).ok());
            if result.is_none() {
                health.failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    })
}

/// The blocking worker owns the host lease until it really exits. Missing or
/// unsupported queues are reported as failures and are never initialized here.
pub fn start<A: MembershipAuthority + Send + Sync + 'static>(
    tenants: Arc<TenantAccess<A>>,
    stop: Arc<AtomicBool>,
    lease: HostLease,
    health: Arc<SweepHealth>,
) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        let mut cursor: Option<String> = None;
        while !stop.load(Ordering::Acquire) {
            match tenants.ready_tenants_page(cursor.as_deref(), 100) {
                Ok(page) => {
                    health.pages.fetch_add(1, Ordering::Relaxed);
                    health
                        .failures
                        .fetch_add(page.degraded as u64, Ordering::Relaxed);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|v| v.as_secs().min(i64::MAX as u64) as i64);
                    for (_, runtime) in page.entries {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        match now.as_ref().ok().and_then(|n| {
                            runtime
                                .native_human_queue()
                                .ok()
                                .and_then(|q| q.sweep(*n).ok())
                        }) {
                            Some(()) => {
                                health.tenants_swept.fetch_add(1, Ordering::Relaxed);
                            }
                            None => {
                                health.failures.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    cursor = page.next_cursor;
                }
                Err(_) => {
                    health.failures.fetch_add(1, Ordering::Relaxed);
                    cursor = None;
                }
            }
            std::thread::park_timeout(std::time::Duration::from_secs(1));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_server::{TenantCatalog, tenant_access::MembershipAuthority};
    struct Authority;
    impl MembershipAuthority for Authority {
        type Error = ();
        async fn membership_id(&self, _: &str, _: &str) -> Result<Option<String>, ()> {
            Ok(None)
        }
        async fn organizations_for(&self, _: &str) -> Result<Vec<String>, ()> {
            Ok(vec![])
        }
        async fn is_member(&self, _: &str, _: &str) -> Result<bool, ()> {
            Ok(false)
        }
    }
    #[tokio::test]
    async fn secret_sweeper_holds_exclusive_lease_until_exit() {
        let dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = pharos_server::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).unwrap();
        let service = Arc::new(pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 4096).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let task = start_secret(service.clone(), stop.clone(), Arc::new(SweepHealth::default()));
        drop(service);
        assert!(pharos_server::maintenance::NativeHumanExclusiveLease::acquire(dir.path()).is_err());
        assert!(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).is_err());
        stop.store(true, Ordering::Release);
        task.await.unwrap();
        pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).unwrap();
    }
    #[tokio::test]
    async fn sweeper_stops_and_releases_actual_lease() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        std::fs::create_dir(&root).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = TenantCatalog::initialize(root.join("catalog")).unwrap();
        let access = Arc::new(
            TenantAccess::initialize(catalog, root.join("mapping.sqlite3"), Authority).unwrap(),
        );
        let id = access.provision("org").unwrap();
        let runtime = access.authentication_runtime(&id).unwrap().1;
        runtime.native_human_queue().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let health = Arc::new(SweepHealth::default());
        let lease = HostLease::acquire(&root).unwrap();
        let task = start(access, stop.clone(), lease, health.clone());
        for _ in 0..50 {
            if health.tenants_swept.load(Ordering::Relaxed) > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(health.tenants_swept.load(Ordering::Relaxed) > 0);
        stop.store(true, Ordering::Release);
        task.await.unwrap();
        pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap();
    }
}
