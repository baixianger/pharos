use pharos_server::{
    TenantCatalog, TenantId,
    tenant_access::{AccessError, MembershipAuthority, TenantAccess},
};
use std::{
    collections::HashMap,
    future::Future,
    path::PathBuf,
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Authority(Arc<Mutex<HashMap<String, Vec<String>>>>);
impl MembershipAuthority for Authority {
    type Error = ();
    async fn membership_id(&self, principal: &str, org: &str) -> Result<Option<String>, ()> {
        Ok(self
            .is_member(principal, org)
            .await?
            .then(|| format!("{principal}:{org}")))
    }
    async fn organizations_for(&self, principal: &str) -> Result<Vec<String>, ()> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(principal)
            .cloned()
            .unwrap_or_default())
    }
    async fn is_member(&self, principal: &str, org: &str) -> Result<bool, ()> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(principal)
            .is_some_and(|v| v.iter().any(|s| s == org)))
    }
}
struct Noop;
impl Wake for Noop {
    fn wake(self: Arc<Self>) {}
}
fn run<F: Future>(f: F) -> F::Output {
    let w = Waker::from(Arc::new(Noop));
    let mut cx = Context::from_waker(&w);
    let mut f = pin!(f);
    match f.as_mut().poll(&mut cx) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("mock unexpectedly pending"),
    }
}
fn fixture() -> (PathBuf, Authority, TenantAccess<Authority>) {
    let root = std::env::var_os("PHAROS_ACCESS_EVIDENCE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("access-{}", Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let auth = Authority::default();
    let access =
        TenantAccess::initialize(catalog, root.join("mapping.sqlite3"), auth.clone()).unwrap();
    (root, auth, access)
}
#[test]
fn membership_is_live_and_resources_are_isolated() {
    let (root, auth, access) = fixture();
    let a = access.provision("org-A").unwrap();
    let b = access.provision("org-B").unwrap();
    for (id, value) in [(&a, "alpha"), (&b, "beta")] {
        let db = TenantCatalog::open(&root)
            .unwrap()
            .resolve(id)
            .unwrap()
            .open_database()
            .unwrap();
        db.execute_batch("CREATE TABLE resources (id TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        db.execute("INSERT INTO resources VALUES ('same-id',?1)", [value])
            .unwrap();
    }
    auth.0
        .lock()
        .unwrap()
        .insert("alice".into(), vec!["org-A".into()]);
    auth.0
        .lock()
        .unwrap()
        .insert("bob".into(), vec!["org-B".into()]);
    for (user, own, other, value) in [("alice", &a, &b, "alpha"), ("bob", &b, &a, "beta")] {
        let grants = run(access.list(user)).unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(&grants[0].tenant_id, own);
        let db = run(access.resolve(user, own))
            .unwrap()
            .1
            .open_database()
            .unwrap();
        assert_eq!(
            db.query_row("SELECT value FROM resources WHERE id='same-id'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            value
        );
        assert!(matches!(
            run(access.resolve(user, other)),
            Err(AccessError::Denied)
        ));
    }
    auth.0.lock().unwrap().remove("alice");
    assert!(run(access.list("alice")).unwrap().is_empty());
    assert!(matches!(
        run(access.resolve("alice", &a)),
        Err(AccessError::Denied)
    ));
    assert!(matches!(
        run(access.resolve("alice", &TenantId::parse("unknown").unwrap())),
        Err(AccessError::Denied)
    ));
    drop(access);
    let reopened = TenantAccess::open(
        TenantCatalog::open(&root).unwrap(),
        root.join("mapping.sqlite3"),
        auth,
    )
    .unwrap();
    assert_eq!(reopened.provision("org-A").unwrap(), a);
}
#[test]
fn interrupted_marked_provision_retries_and_unknown_storage_is_not_adopted() {
    let (root, _, access) = fixture();
    let id = access.provision("org").unwrap();
    let c = rusqlite::Connection::open(root.join("mapping.sqlite3")).unwrap();
    // Durable reservation, before any tenant storage was created.
    c.execute("INSERT INTO mappings VALUES ('reserved','tenant-reserved','reserved-token','provisioning')", []).unwrap();
    assert_eq!(
        access.provision("reserved").unwrap().as_str(),
        "tenant-reserved"
    );
    c.execute(
        "UPDATE mappings SET state='provisioning' WHERE org_id='org'",
        [],
    )
    .unwrap();
    assert_eq!(access.provision("org").unwrap(), id);
    let other = TenantId::parse("tenant-existing").unwrap();
    TenantCatalog::open(&root)
        .unwrap()
        .bootstrap(&other)
        .unwrap();
    c.execute(
        "INSERT INTO mappings VALUES ('foreign','tenant-existing','not-owned','provisioning')",
        [],
    )
    .unwrap();
    assert!(matches!(
        access.provision("foreign"),
        Err(AccessError::Unavailable)
    ));
    assert!(matches!(
        run(access.resolve("any", &other)),
        Err(AccessError::Denied)
    ));
    let orphan = TenantId::parse("tenant-orphan").unwrap();
    std::fs::create_dir(root.join("tenants").join(orphan.as_str())).unwrap();
    c.execute(
        "INSERT INTO mappings VALUES ('orphan','tenant-orphan','orphan-token','provisioning')",
        [],
    )
    .unwrap();
    assert!(matches!(
        access.provision("orphan"),
        Err(AccessError::Unavailable)
    ));
    for (org, expected) in [
        ("reserved", "ready"),
        ("org", "ready"),
        ("foreign", "provisioning"),
        ("orphan", "provisioning"),
    ] {
        let state: String = c
            .query_row("SELECT state FROM mappings WHERE org_id=?1", [org], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, expected);
    }
}
#[cfg(unix)]
#[test]
fn private_mapping_and_unknown_version_fail_closed() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (root, _, access) = fixture();
    let path = root.join("mapping.sqlite3");
    assert_eq!(std::fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        run(access.list("alice")),
        Err(AccessError::Unavailable)
    ));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        run(access.list("alice")),
        Err(AccessError::Unavailable)
    ));
}

#[test]
fn readiness_mapping_checks_marker_without_granting_membership() {
    let (root, _auth, access) = fixture();
    let tenant = access.provision("org-ready").unwrap();
    assert!(access.validate_mapping("org-ready", &tenant).is_ok());
    assert!(access.validate_mapping("wrong-org", &tenant).is_err());
    let runtime = access.validate_mapping("org-ready", &tenant).unwrap();
    runtime
        .open_database()
        .unwrap()
        .execute("UPDATE pharos_provision_marker SET token='tampered'", [])
        .unwrap();
    assert!(access.validate_mapping("org-ready", &tenant).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn internal_ready_pages_advance_past_damaged_first_tenant_and_reopen_fairly() {
    let (root, authority, access) = fixture();
    let mut ids = Vec::new();
    for n in 0..103 {
        ids.push(access.provision(&format!("synthetic-org-{n}")).unwrap());
    }
    ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let damaged = TenantCatalog::open(&root)
        .unwrap()
        .resolve(&ids[0])
        .unwrap();
    damaged
        .open_database()
        .unwrap()
        .execute("UPDATE pharos_provision_marker SET token='damaged'", [])
        .unwrap();
    let one = access.ready_tenants_page(None, 1).unwrap();
    assert!(one.entries.is_empty());
    assert_eq!(one.degraded, 1);
    assert_eq!(one.next_cursor.as_deref(), Some(ids[0].as_str()));
    let page = access.ready_tenants_page(None, 100).unwrap();
    assert_eq!(page.entries.len(), 99);
    assert_eq!(page.degraded, 1);
    assert_eq!(page.next_cursor.as_deref(), Some(ids[99].as_str()));
    let reopened = TenantAccess::open(
        TenantCatalog::open(&root).unwrap(),
        root.join("mapping.sqlite3"),
        authority,
    )
    .unwrap();
    let next = reopened
        .ready_tenants_page(page.next_cursor.as_deref(), 100)
        .unwrap();
    assert_eq!(next.entries.len(), 3);
    assert_eq!(next.degraded, 0);
    assert!(next.next_cursor.is_none());
    assert_eq!(
        next.entries
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ids[100..].iter().map(|id| id.as_str()).collect::<Vec<_>>()
    );
    assert!(reopened.ready_tenants_page(None, 0).is_err());
    assert!(reopened.ready_tenants_page(None, 101).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_provisioning_publishes_one_complete_tenant() {
    let (root, authority, access) = fixture();
    let access = Arc::new(access);
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let access = access.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                access.provision("concurrent-org").unwrap()
            })
        })
        .collect();
    let ids: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(ids.iter().all(|id| id == &ids[0]));
    let reopened = TenantAccess::open(
        TenantCatalog::open(&root).unwrap(),
        root.join("mapping.sqlite3"),
        authority,
    )
    .unwrap();
    let runtime = reopened
        .validate_mapping("concurrent-org", &ids[0])
        .unwrap();
    pharos_server::agents::Registry::open(&runtime).unwrap();
    runtime.collaboration().unwrap();
    pharos_server::tenant_directory::Directory::open(&runtime).unwrap();
    pharos_server::feedback::Ledger::open(&runtime).unwrap();
    drop(reopened);
    drop(access);
    std::fs::remove_dir_all(root).unwrap();
}
