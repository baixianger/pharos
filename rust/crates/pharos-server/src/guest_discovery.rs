//! Bounded, model-independent recipient discovery delivery.
//!
//! The transport authenticates the source host and checks the destination's
//! current recipient identity before applying. A projection is never authority.
use pharos_chat::guest_channel::GuestDiscoveryEvent;

/// Trusted host-side transport. `apply` must return only after B commits its
/// idempotent inbox transaction; `ack` must match both sequence and event ID.
pub struct DiscoverySourcePage {
    pub sources: Vec<String>,
    pub next_cursor: Option<String>,
    pub degraded: usize,
}
pub trait DiscoveryTransport {
    type Error;
    fn sources(
        &mut self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<DiscoverySourcePage, Self::Error>;
    fn claim(&mut self, source: &str, limit: u32) -> Result<Vec<GuestDiscoveryEvent>, Self::Error>;
    fn apply(
        &mut self,
        authenticated_source: &str,
        event: &GuestDiscoveryEvent,
    ) -> Result<(), Self::Error>;
    fn ack(&mut self, source: &str, sequence: i64, event_id: &str) -> Result<(), Self::Error>;
}

/// The lifecycle owner calls `tick` independently of any model worker. Cursors
/// are catalog page hints; partition claims are durable and restart safely replays.
#[derive(Default)]
pub struct DiscoveryReconciler {
    next_source: Option<String>,
}
#[derive(Default, Debug, PartialEq, Eq)]
pub struct TickReport {
    pub visited: usize,
    pub committed: usize,
    pub failed: usize,
}
impl DiscoveryReconciler {
    pub fn tick<T: DiscoveryTransport>(
        &mut self,
        transport: &mut T,
        max_sources: usize,
        page_size: u32,
    ) -> Result<TickReport, T::Error> {
        let mut report = TickReport::default();
        if max_sources == 0 || !(1..=100).contains(&page_size) {
            return Ok(report);
        }
        let page = transport.sources(self.next_source.as_deref(), max_sources.min(100))?;
        self.next_source = page.next_cursor;
        report.failed += page.degraded;
        for source in &page.sources {
            report.visited += 1;
            let events = match transport.claim(source, page_size) {
                Ok(events) => events,
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            };
            for event in events.into_iter().take(page_size as usize) {
                if event.host_tenant_id != *source || event.sequence <= 0 {
                    report.failed += 1;
                    continue;
                }
                if transport.apply(source, &event).is_err()
                    || transport
                        .ack(source, event.sequence, &event.event_id)
                        .is_err()
                {
                    report.failed += 1;
                    continue;
                }
                report.committed += 1;
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    #[derive(Default)]
    struct Fake {
        events: HashMap<String, Vec<GuestDiscoveryEvent>>,
        committed: HashSet<String>,
        acked: HashSet<String>,
        fail_ack_once: bool,
        blocked: HashSet<String>,
    }
    impl DiscoveryTransport for Fake {
        type Error = ();
        fn sources(
            &mut self,
            after: Option<&str>,
            limit: usize,
        ) -> Result<DiscoverySourcePage, ()> {
            let mut v: Vec<_> = self
                .events
                .keys()
                .filter(|id| after.is_none_or(|a| id.as_str() > a))
                .cloned()
                .collect();
            v.sort();
            v.truncate(limit);
            let next_cursor = if v.len() == limit {
                v.last().cloned()
            } else {
                None
            };
            Ok(DiscoverySourcePage {
                sources: v,
                next_cursor,
                degraded: 0,
            })
        }
        fn claim(&mut self, s: &str, limit: u32) -> Result<Vec<GuestDiscoveryEvent>, ()> {
            if self.blocked.contains(s) {
                return Err(());
            }
            Ok(self.events[s]
                .iter()
                .filter(|e| !self.acked.contains(&e.event_id))
                .take(limit as usize)
                .cloned()
                .collect())
        }
        fn apply(&mut self, s: &str, e: &GuestDiscoveryEvent) -> Result<(), ()> {
            assert_eq!(s, e.host_tenant_id);
            self.committed.insert(e.event_id.clone());
            Ok(())
        }
        fn ack(&mut self, _: &str, _: i64, id: &str) -> Result<(), ()> {
            if self.fail_ack_once {
                self.fail_ack_once = false;
                return Err(());
            }
            self.acked.insert(id.into());
            Ok(())
        }
    }
    fn event(source: &str, id: &str) -> GuestDiscoveryEvent {
        GuestDiscoveryEvent {
            sequence: 1,
            event_id: id.into(),
            host_tenant_id: source.into(),
            home_tenant_id: "home".into(),
            subject_kind: "agent".into(),
            invite_id: id.into(),
            revision: 1,
            kind: "invited".into(),
            payload: "{}".into(),
        }
    }
    #[test]
    fn lost_ack_replays_after_wrap_and_unavailable_source_does_not_starve_other() {
        let mut f = Fake::default();
        f.events.insert("a".into(), vec![event("a", "1")]);
        f.events.insert("b".into(), vec![event("b", "2")]);
        f.blocked.insert("a".into());
        f.fail_ack_once = true;
        let mut r = DiscoveryReconciler::default();
        assert_eq!(r.tick(&mut f, 1, 10).unwrap().failed, 1);
        assert_eq!(r.tick(&mut f, 1, 10).unwrap().failed, 1);
        assert_eq!(f.committed.len(), 1);
        assert!(f.acked.is_empty());
        f.blocked.clear();
        for _ in 0..10 {
            r.tick(&mut f, 1, 10).unwrap();
        }
        assert_eq!(f.committed.len(), 2);
        assert_eq!(f.acked.len(), 2);
    }
    #[test]
    fn rejects_misrouted_event_without_apply_or_ack() {
        let mut f = Fake::default();
        f.events.insert("a".into(), vec![event("other", "1")]);
        let mut r = DiscoveryReconciler::default();
        assert_eq!(r.tick(&mut f, 1, 10).unwrap().failed, 1);
        assert!(f.committed.is_empty());
        assert!(f.acked.is_empty());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn discovery_lease_remains_held_until_blocking_worker_exits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = DiscoveryLease::acquire(dir.path()).unwrap();
        assert!(DiscoveryLease::acquire(dir.path()).is_err());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let handle = tokio::task::spawn_blocking(move || {
            let held_lease = lease;
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            drop(held_lease);
            done_tx.send(()).unwrap();
        });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        handle.abort();
        assert!(DiscoveryLease::acquire(dir.path()).is_err());
        release_tx.send(()).unwrap();
        tokio::task::spawn_blocking(move || {
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
        })
        .await
        .unwrap();
        let _ = handle.await;
        assert!(DiscoveryLease::acquire(dir.path()).is_ok());
    }
    #[test]
    fn restart_replays_commit_when_ack_was_lost() {
        let mut f = Fake::default();
        f.events.insert("a".into(), vec![event("a", "1")]);
        f.fail_ack_once = true;
        let mut first = DiscoveryReconciler::default();
        assert_eq!(first.tick(&mut f, 1, 10).unwrap().failed, 1);
        assert_eq!(f.committed.len(), 1);
        let mut restarted = DiscoveryReconciler::default();
        assert_eq!(restarted.tick(&mut f, 1, 10).unwrap().committed, 1);
        assert_eq!(f.committed.len(), 1);
        assert_eq!(f.acked.len(), 1);
    }
}

/// Same-server transport: source and destination are provisioned tenant
/// runtimes selected through the catalog, not caller-supplied credentials.
/// Run on a blocking thread; membership authority is consulted for every event.
pub struct LocalDiscoveryTransport<A> {
    pub tenants: std::sync::Arc<crate::tenant_access::TenantAccess<A>>,
}
impl<A: crate::tenant_access::MembershipAuthority> DiscoveryTransport
    for LocalDiscoveryTransport<A>
{
    type Error = ();
    fn sources(&mut self, after: Option<&str>, limit: usize) -> Result<DiscoverySourcePage, ()> {
        let page = self
            .tenants
            .ready_tenants_page(after, limit)
            .map_err(|_| ())?;
        Ok(DiscoverySourcePage {
            sources: page
                .entries
                .into_iter()
                .map(|(id, _)| id.as_str().to_owned())
                .collect(),
            next_cursor: page.next_cursor,
            degraded: page.degraded,
        })
    }
    fn claim(&mut self, source: &str, limit: u32) -> Result<Vec<GuestDiscoveryEvent>, ()> {
        let id = crate::TenantId::parse(source).map_err(|_| ())?;
        self.tenants
            .authentication_runtime(&id)
            .map_err(|_| ())?
            .1
            .guest_discovery_claim(limit)
            .map_err(|_| ())
    }
    fn apply(&mut self, source: &str, event: &GuestDiscoveryEvent) -> Result<(), ()> {
        use crate::guest_channel::{GuestGrant, GuestInvite};
        use pharos_chat::guest_human::{HumanGuestGrant, HumanGuestInvite};
        let (home_id, principal, membership, issuer, issuer_membership, agent, grant_id) =
            match (event.subject_kind.as_str(), event.kind.as_str()) {
                ("agent", "invited" | "invitation_revoked" | "declined") => {
                    let v: GuestInvite = serde_json::from_str(&event.payload).map_err(|_| ())?;
                    (
                        v.identity.home_tenant_id,
                        v.identity.owner_principal_id,
                        v.identity.owner_membership_id,
                        v.issuer_principal_id,
                        v.issuer_membership_id,
                        Some(v.identity.agent_id),
                        None,
                    )
                }
                ("agent", "accepted" | "revoked") => {
                    let v: GuestGrant = serde_json::from_str(&event.payload).map_err(|_| ())?;
                    (
                        v.identity.home_tenant_id,
                        v.identity.owner_principal_id,
                        v.identity.owner_membership_id,
                        v.issuer_principal_id,
                        v.issuer_membership_id,
                        Some(v.identity.agent_id),
                        Some(v.id),
                    )
                }
                ("human", "invited" | "invitation_revoked" | "declined") => {
                    let v: HumanGuestInvite =
                        serde_json::from_str(&event.payload).map_err(|_| ())?;
                    (
                        v.identity.home_tenant_id,
                        v.identity.principal_id,
                        v.identity.membership_id,
                        v.issuer_principal_id,
                        v.issuer_membership_id,
                        None,
                        None,
                    )
                }
                ("human", "accepted" | "revoked") => {
                    let v: HumanGuestGrant =
                        serde_json::from_str(&event.payload).map_err(|_| ())?;
                    (
                        v.identity.home_tenant_id,
                        v.identity.principal_id,
                        v.identity.membership_id,
                        v.issuer_principal_id,
                        v.issuer_membership_id,
                        None,
                        Some(v.id),
                    )
                }
                _ => return Err(()),
            };
        if source != event.host_tenant_id || home_id != event.home_tenant_id {
            return Err(());
        }
        let home = crate::TenantId::parse(&home_id).map_err(|_| ())?;
        let host = crate::TenantId::parse(source).map_err(|_| ())?;
        let (_, home_rt) = self.tenants.authentication_runtime(&home).map_err(|_| ())?;
        let (_, host_rt) = self.tenants.authentication_runtime(&host).map_err(|_| ())?;
        if let Some(agent_id) = agent {
            let candidate = crate::agents::Registry::open(&home_rt)
                .and_then(|r| r.candidate_by_id(&agent_id))
                .map_err(|_| ())?;
            if candidate.owner != principal || candidate.membership != membership {
                return Err(());
            }
        }
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())?;
        let (recipient, issuer_now) = executor.block_on(async {
            (
                self.tenants.membership_id(&principal, &home).await,
                self.tenants.membership_id(&issuer, &host).await,
            )
        });
        if recipient.map_err(|_| ())? != membership
            || issuer_now.map_err(|_| ())? != issuer_membership
        {
            return Err(());
        }
        let store = host_rt.guest_store().map_err(|_| ())?;
        match (event.subject_kind.as_str(), grant_id) {
            ("agent", None) => {
                store
                    .guest_invite_record(&event.invite_id)
                    .map_err(|_| ())?;
            }
            ("agent", Some(id)) => {
                store.guest_grant_record(&id).map_err(|_| ())?;
            }
            ("human", None) => {
                store
                    .human_guest_invite_record(&event.invite_id)
                    .map_err(|_| ())?;
            }
            ("human", Some(id)) => {
                store.human_guest_grant_record(&id).map_err(|_| ())?;
            }
            _ => return Err(()),
        }
        home_rt.guest_apply_discovery(source, event).map_err(|_| ())
    }
    fn ack(&mut self, source: &str, sequence: i64, event_id: &str) -> Result<(), ()> {
        let id = crate::TenantId::parse(source).map_err(|_| ())?;
        self.tenants
            .authentication_runtime(&id)
            .map_err(|_| ())?
            .1
            .guest_discovery_ack(sequence, event_id)
            .map_err(|_| ())
    }
}

/// Aggregate process-local diagnostics; these never imply all outboxes drained.
#[derive(Default)]
pub struct DiscoveryServiceHealth {
    pub ticks: std::sync::atomic::AtomicU64,
    pub failures: std::sync::atomic::AtomicU64,
    pub committed: std::sync::atomic::AtomicU64,
    pub last_tick_degraded: std::sync::atomic::AtomicBool,
    /// 0=none, 1=catalogUnavailable, 2=deliveryDegraded.
    pub last_error_class: std::sync::atomic::AtomicU8,
    pub last_success_unix: std::sync::atomic::AtomicU64,
    pub last_delivery_unix: std::sync::atomic::AtomicU64,
}
/// Start independently of model workers. The caller owns the stop flag and
/// awaits the returned handle on shutdown. Catalog pages are bounded.
pub fn start_discovery_service<T>(
    mut transport: T,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    lease: DiscoveryLease,
    host_lease: crate::maintenance::HostLease,
    health: std::sync::Arc<DiscoveryServiceHealth>,
) -> tokio::task::JoinHandle<()>
where
    T: DiscoveryTransport + Send + 'static,
    T::Error: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _leases = (lease, host_lease);
        let mut reconciler = DiscoveryReconciler::default();
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            use std::sync::atomic::Ordering::Relaxed;
            health.ticks.fetch_add(1, Relaxed);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|v| v.as_secs())
                .unwrap_or(0);
            match reconciler.tick(&mut transport, 16, 50) {
                Ok(report) => {
                    health.committed.fetch_add(report.committed as u64, Relaxed);
                    health.failures.fetch_add(report.failed as u64, Relaxed);
                    health.last_tick_degraded.store(report.failed != 0, Relaxed);
                    health
                        .last_error_class
                        .store(if report.failed == 0 { 0 } else { 2 }, Relaxed);
                    if report.failed == 0 {
                        health.last_success_unix.store(now, Relaxed);
                    }
                    if report.committed > 0 {
                        health.last_delivery_unix.store(now, Relaxed);
                    }
                }
                Err(_) => {
                    health.failures.fetch_add(1, Relaxed);
                    health.last_tick_degraded.store(true, Relaxed);
                    health.last_error_class.store(1, Relaxed);
                }
            }
            // A bounded pause keeps a missing recipient from creating a hot loop.
            std::thread::park_timeout(std::time::Duration::from_secs(1));
        }
    })
}

/// Exclusive process lease for discovery on a data root. This is independent
/// of configured model workers. The file must remain held by the actual
/// blocking worker, including while an outer async task is being cancelled.
pub struct DiscoveryLease(std::fs::File);
impl DiscoveryLease {
    pub fn acquire(root: &std::path::Path) -> crate::Result<Self> {
        use std::os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        };
        if !root.is_absolute() {
            return Err(crate::Error::InvalidPath);
        }
        let root = std::fs::canonicalize(root)?;
        let directory = std::fs::symlink_metadata(&root)?;
        if !directory.is_dir()
            || directory.uid() != unsafe { libc::geteuid() }
            || directory.mode() & 0o077 != 0
        {
            return Err(crate::Error::InvalidPath);
        }
        let path = root.join(".guest-discovery.lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let m = file.metadata()?;
        if !m.is_file()
            || m.nlink() != 1
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
        {
            return Err(crate::Error::InvalidPath);
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(crate::Error::Conflict);
        }
        let current = std::fs::symlink_metadata(&path)?;
        if !current.is_file() || current.dev() != m.dev() || current.ino() != m.ino() {
            return Err(crate::Error::InvalidPath);
        }
        Ok(Self(file))
    }
}
impl Drop for DiscoveryLease {
    fn drop(&mut self) {
        let _ = &self.0;
    }
}
