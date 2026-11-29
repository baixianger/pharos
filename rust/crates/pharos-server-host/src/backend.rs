//! Checked Host composition candidate. No router is mounted by this module.
use pharos_server::{
    bootstrap::{self, BootstrapHandles},
    control::PgControlStore,
    identity::{CheckedIdentity, InvitationLedger, PgIdentityStore, invitations::InvitationStore},
    maintenance::HostLease,
    nodes::NodeLedger,
};
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::watch, task::JoinHandle};

/// Values come from operator configuration; credentials must never be formatted or logged.
pub(crate) enum BackendConfig {
    Local { root: PathBuf },
    Postgres { app_url: String },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackendError {
    InvalidConfig,
    Unavailable,
    MissingCapability,
    TaskFailed,
}

/// Requirements are fixed by composition, not accepted from an HTTP caller.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Requirements {
    pub invitations: bool,
    pub nodes: bool,
    pub tenant_business: bool,
    pub workers: bool,
    pub guest: bool,
    pub native_human: bool,
}
impl Requirements {
    fn needs_unattached_capability(self) -> bool {
        self.nodes || self.tenant_business || self.workers || self.guest || self.native_human
    }
}

/// Private, validated handles, not a generic database or raw connection.
enum Backend {
    Local {
        handles: BootstrapHandles,
        _lease: Arc<HostLease>,
    },
    Postgres {
        control: PgControlStore,
    },
}
pub(crate) struct HostBackend {
    backend: Backend,
    identity: CheckedIdentity,
    invitations: Option<InvitationLedger>,
    nodes: Option<NodeLedger>,
    lifecycle: OwnedTasks,
}
impl HostBackend {
    /// Only checked existing stores are opened; this never creates or migrates data.
    pub(crate) async fn open(
        config: BackendConfig,
        requirements: Requirements,
    ) -> Result<Self, BackendError> {
        let (backend, identity, invitations, nodes) = match config {
            BackendConfig::Local { root } => {
                if !root.is_absolute() {
                    return Err(BackendError::InvalidConfig);
                }
                let lease =
                    Arc::new(HostLease::acquire(&root).map_err(|_| BackendError::Unavailable)?);
                let handles = bootstrap::open_ready(&root)
                    .await
                    .map_err(|_| BackendError::Unavailable)?;
                let tenant = handles
                    .status
                    .tenant_id
                    .as_deref()
                    .ok_or(BackendError::Unavailable)?;
                let org = handles
                    .status
                    .organization_id
                    .as_deref()
                    .ok_or(BackendError::Unavailable)?;
                let tenant = pharos_server::TenantId::parse(tenant)
                    .map_err(|_| BackendError::Unavailable)?;
                let runtime = handles
                    .tenants
                    .validate_mapping(org, &tenant)
                    .map_err(|_| BackendError::Unavailable)?;
                require_lease_binding(&lease, &runtime)?;
                let identity = handles.identity.clone();
                // v3 must never open the retained v1 ledger as a live writer.
                // Router startup separately requires its checked v3 service.
                let invitations = if identity.requires_atomic_local_invitations() {None} else {
                    open_local_invitations(&root, lease.clone(), requirements.invitations)?
                };
                let nodes = if requirements.nodes {
                    Some(
                        NodeLedger::open_local(&root, lease.clone())
                            .await
                            .map_err(|_| BackendError::Unavailable)?,
                    )
                } else {
                    None
                };
                (
                    Backend::Local {
                        handles,
                        _lease: lease,
                    },
                    identity,
                    invitations,
                    nodes,
                )
            }
            BackendConfig::Postgres { app_url } => {
                let pg = PgIdentityStore::open(&app_url)
                    .await
                    .map_err(|_| BackendError::Unavailable)?;
                let control = PgControlStore::open(&pg)
                    .await
                    .map_err(|_| BackendError::Unavailable)?;
                let invitations = if requirements.invitations {
                    Some(
                        InvitationLedger::open_postgres(&pg)
                            .await
                            .map_err(|_| BackendError::Unavailable)?,
                    )
                } else {
                    None
                };
                let nodes = if requirements.nodes {
                    Some(
                        NodeLedger::open_postgres(&pg)
                            .await
                            .map_err(|_| BackendError::Unavailable)?,
                    )
                } else {
                    None
                };
                (
                    Backend::Postgres { control },
                    CheckedIdentity::from(pg),
                    invitations,
                    nodes,
                )
            }
        };
        Ok(Self {
            backend,
            identity,
            invitations,
            nodes,
            lifecycle: OwnedTasks::new(),
        })
    }
    pub(crate) fn identity(&self) -> &CheckedIdentity {
        &self.identity
    }
    pub(crate) fn invitations(&self) -> Option<&InvitationLedger> {
        self.invitations.as_ref()
    }
    pub(crate) fn nodes(&self) -> Option<&NodeLedger> {
        self.nodes.as_ref()
    }
    /// Reservation lookup is deliberately not tenant readiness.
    pub(crate) fn postgres_control(&self) -> Option<&PgControlStore> {
        match &self.backend {
            Backend::Postgres { control } => Some(control),
            _ => None,
        }
    }
    pub(crate) fn local_handles(&self) -> Option<&BootstrapHandles> {
        match &self.backend {
            Backend::Local { handles, .. } => Some(handles),
            _ => None,
        }
    }
    /// No PG route can claim ready until its actual capabilities are attached.
    /// The local variant retains current composition and is checked by its existing router.
    pub(crate) fn require_ready(&self, requirements: Requirements) -> Result<(), BackendError> {
        if requirements.invitations && self.invitations.is_none() {
            return Err(BackendError::MissingCapability);
        }
        if requirements.nodes && self.nodes.is_none() {
            return Err(BackendError::MissingCapability);
        }
        match &self.backend {
            Backend::Local { .. } => Ok(()),
            Backend::Postgres { .. } => {
                let _ = requirements.needs_unattached_capability();
                // Baseline tenant readiness and business capabilities are mandatory.
                Err(BackendError::MissingCapability)
            }
        }
    }
    pub(crate) fn cancellation(&self) -> watch::Receiver<bool> {
        self.lifecycle.stop.subscribe()
    }
    pub(crate) fn own_task(&mut self, task: JoinHandle<()>) {
        self.lifecycle.tasks.push(task);
    }
    /// Call inside a live Tokio runtime. Once returned, dropping any receipt
    /// cannot drop backend resources or detach their still-running children.
    pub(crate) fn begin_close(self) -> CloseReceipt {
        let Self {
            backend,
            identity,
            invitations,
            nodes,
            lifecycle,
        } = self;
        lifecycle.begin_close((backend, identity, invitations, nodes))
    }
}

fn require_lease_binding(
    lease: &HostLease,
    runtime: &pharos_server::TenantRuntime,
) -> Result<(), BackendError> {
    if lease.valid_for(runtime) {
        Ok(())
    } else {
        Err(BackendError::Unavailable)
    }
}

/// Existing file is validated even when invitations are not required, matching
/// current Host behavior; only true NotFound permits the optional case.
fn open_local_invitations(
    root: &std::path::Path,
    lease: Arc<HostLease>,
    required: bool,
) -> Result<Option<InvitationLedger>, BackendError> {
    let path = root.join("invitations.sqlite");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => InvitationStore::open(path)
            .map(|s| Some(InvitationLedger::from_local(s, lease)))
            .map_err(|_| BackendError::Unavailable),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !required => Ok(None),
        Err(_) => Err(BackendError::Unavailable),
    }
}

#[derive(Clone)]
pub(crate) struct CloseReceipt {
    result: watch::Receiver<Option<Result<(), BackendError>>>,
}
impl CloseReceipt {
    pub(crate) async fn wait(&self) -> Result<(), BackendError> {
        let mut result = self.result.clone();
        loop {
            if let Some(outcome) = *result.borrow() {
                return outcome;
            }
            if result.changed().await.is_err() {
                return Err(BackendError::TaskFailed);
            }
        }
    }
}
struct OwnedTasks {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}
impl OwnedTasks {
    fn new() -> Self {
        let (stop, _) = watch::channel(false);
        Self {
            stop,
            tasks: Vec::new(),
        }
    }
    fn begin_close<H: Send + 'static>(mut self, held: H) -> CloseReceipt {
        let (tx, result) = watch::channel(None);
        tokio::spawn(async move {
            let _ = self.stop.send(true);
            let mut failed = false;
            for task in self.tasks.drain(..) {
                if task.await.is_err() {
                    failed = true;
                }
            }
            drop(held);
            tx.send_replace(Some(if failed {
                Err(BackendError::TaskFailed)
            } else {
                Ok(())
            }));
        });
        CloseReceipt { result }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrated_v3_never_reopens_retained_legacy_ledger() {
        use pharos_server::{bootstrap::{initialize_new,BootstrapOwner},identity::local_atomic::migrate_offline,maintenance::ExclusiveMaintenanceLease};
        use std::os::unix::fs::PermissionsExt;
        let parent=tempfile::tempdir().unwrap();
        std::fs::set_permissions(parent.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let root=parent.path().join("root");
        let cfg=crate::HostConfig::local_loopback("http://127.0.0.1:19001").unwrap();
        initialize_new(&root,crate::auth_config("synthetic-isolated-test-secret-32-bytes".into(),&cfg),BootstrapOwner {
            email:"owner@example.invalid",name:"Owner",password:"SyntheticPassword123!",organization_name:"Fixture",organization_slug:"fixture",
        }).await.unwrap();
        let legacy=InvitationStore::open(root.join("invitations.sqlite")).unwrap();
        let (_,token)=legacy.create("tenant-a","org-a","member@example.invalid","member","framework-fixture").unwrap();
        let live=HostBackend::open(BackendConfig::Local {root:root.clone()},Requirements::default()).await.unwrap();
        assert!(live.invitations().is_some());
        assert!(live.begin_close().wait().await.is_ok());
        let lease=ExclusiveMaintenanceLease::acquire(&root).unwrap();
        migrate_offline(&root,&root.join("identity-before.sqlite"),&root.join("invitations-before.sqlite"),&lease).await.unwrap();
        drop(lease);
        let checked=pharos_server::identity::IdentityStore::open(root.join("identity.sqlite")).await.unwrap();
        assert!(CheckedIdentity::from(checked).requires_atomic_local_invitations());
        let migrated=HostBackend::open(BackendConfig::Local {root:root.clone()},Requirements::default()).await.unwrap();
        assert!(migrated.invitations().is_none());
        assert_eq!(migrated.require_ready(Requirements {invitations:true,..Requirements::default()}),Err(BackendError::MissingCapability));
        assert!(migrated.begin_close().wait().await.is_ok());
        // The retained v1 file is untouched and was never selected as a v3 backend.
        assert_eq!(legacy.lookup(&token).unwrap().status,"pending");
    }
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn invalid_local_configuration_and_missing_dependency_fail_closed() {
        assert!(matches!(
            HostBackend::open(
                BackendConfig::Local {
                    root: PathBuf::from("relative")
                },
                Requirements::default()
            )
            .await,
            Err(BackendError::InvalidConfig)
        ));
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            HostBackend::open(
                BackendConfig::Local {
                    root: tmp.path().to_owned()
                },
                Requirements::default()
            )
            .await,
            Err(BackendError::Unavailable)
        ));
    }
    #[test]
    fn optional_local_invitation_validates_existing_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = Arc::new(HostLease::acquire(dir.path()).unwrap());
        assert!(matches!(
            open_local_invitations(dir.path(), lease.clone(), false),
            Ok(None)
        ));
        assert!(matches!(
            open_local_invitations(dir.path(), lease.clone(), true),
            Err(BackendError::Unavailable)
        ));
        let path = dir.path().join("invitations.sqlite");
        InvitationStore::initialize(&path).unwrap();
        assert!(matches!(
            open_local_invitations(dir.path(), lease.clone(), true),
            Ok(Some(_))
        ));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            open_local_invitations(dir.path(), lease.clone(), false),
            Err(BackendError::Unavailable)
        ));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&path, b"synthetic malformed database").unwrap();
        assert!(matches!(
            open_local_invitations(dir.path(), lease, false),
            Err(BackendError::Unavailable)
        ));
    }
    #[test]
    fn foreign_root_lease_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for root in [a.path(), b.path()] {
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let catalog = pharos_server::TenantCatalog::initialize(a.path().join("catalog")).unwrap();
        let tenant = pharos_server::TenantId::parse("tenant-fixture").unwrap();
        let rt = catalog.bootstrap(&tenant).unwrap();
        let own = HostLease::acquire(a.path()).unwrap();
        let foreign = HostLease::acquire(b.path()).unwrap();
        assert_eq!(require_lease_binding(&own, &rt), Ok(()));
        assert_eq!(
            require_lease_binding(&foreign, &rt),
            Err(BackendError::Unavailable)
        );
    }
    #[test]
    fn all_optional_requirements_are_detected() {
        assert!(!Requirements::default().needs_unattached_capability());
        for r in [
            Requirements {
                nodes: true,
                ..Requirements::default()
            },
            Requirements {
                tenant_business: true,
                ..Requirements::default()
            },
            Requirements {
                workers: true,
                ..Requirements::default()
            },
            Requirements {
                guest: true,
                ..Requirements::default()
            },
            Requirements {
                native_human: true,
                ..Requirements::default()
            },
        ] {
            assert!(r.needs_unattached_capability());
        }
    }
    #[tokio::test]
    async fn all_receipts_dropped_supervisor_retains_lease_until_child_finishes() {
        use pharos_server::maintenance::ExclusiveMaintenanceLease;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = HostLease::acquire(dir.path()).unwrap();
        let mut lifecycle = OwnedTasks::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        struct Completion(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for Completion {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(());
                }
            }
        }
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        lifecycle.tasks.push(tokio::spawn(async move {
            entered_tx.send(()).unwrap();
            release_rx.await.unwrap();
        }));
        tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let receipt = lifecycle.begin_close((lease, Completion(Some(done_tx))));
        let another = receipt.clone();
        drop(receipt);
        drop(another);
        assert!(ExclusiveMaintenanceLease::acquire(dir.path()).is_err());
        release_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), done_rx)
            .await
            .unwrap()
            .unwrap();
        // Completion is emitted by the supervisor-owned resource drop, after
        // the lease's tuple field has dropped, independently of any receipt.
        assert!(ExclusiveMaintenanceLease::acquire(dir.path()).is_ok());
    }
    #[tokio::test]
    async fn cancelled_first_waiter_preserves_lease_until_all_tasks_finish() {
        use pharos_server::maintenance::ExclusiveMaintenanceLease;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = HostLease::acquire(dir.path()).unwrap();
        let mut lifecycle = OwnedTasks::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        let child_gate = gate.clone();
        let entered = Arc::new(tokio::sync::Notify::new());
        let child_entered = entered.clone();
        lifecycle.tasks.push(tokio::spawn(async move {
            child_entered.notify_one();
            child_gate.notified().await;
        }));
        entered.notified().await;
        lifecycle
            .tasks
            .push(tokio::spawn(async { panic!("synthetic task failure") }));
        let receipt = lifecycle.begin_close(lease);
        let first_receipt = receipt.clone();
        let first = tokio::spawn(async move { first_receipt.wait().await });
        tokio::task::yield_now().await;
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(ExclusiveMaintenanceLease::acquire(dir.path()).is_err());
        gate.notify_one();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(5), receipt.wait())
                .await
                .unwrap(),
            Err(BackendError::TaskFailed)
        );
        assert_eq!(receipt.clone().wait().await, Err(BackendError::TaskFailed));
        assert!(ExclusiveMaintenanceLease::acquire(dir.path()).is_ok());
    }
    #[tokio::test]
    async fn close_awaits_all_tasks_even_after_failure() {
        let mut lifecycle = OwnedTasks::new();
        let mut stop = lifecycle.stop.subscribe();
        let done = Arc::new(AtomicBool::new(false));
        let child_done = done.clone();
        lifecycle
            .tasks
            .push(tokio::spawn(async { panic!("synthetic failure") }));
        lifecycle.tasks.push(tokio::spawn(async move {
            if !*stop.borrow() {
                stop.changed().await.unwrap();
            }
            child_done.store(true, Ordering::SeqCst);
        }));
        assert_eq!(
            lifecycle.begin_close(()).wait().await,
            Err(BackendError::TaskFailed)
        );
        assert!(done.load(Ordering::SeqCst));
    }
}
