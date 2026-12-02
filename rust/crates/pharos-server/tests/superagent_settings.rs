#![cfg(feature = "superagent")]
use pharos_server::{superagent::Coordinator, TenantCatalog, TenantId};

#[test]
fn user_thresholds_persist_reset_and_remain_tenant_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(dir.path().join("root")).unwrap();
    let runtime = catalog
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let other = catalog
        .bootstrap(&TenantId::parse("tenant-b").unwrap())
        .unwrap();
    let c = Coordinator::initialize(&runtime).unwrap();
    assert_eq!(c.context_compression_percent("alice").unwrap(), 85);
    assert_eq!(
        c.set_context_compression_percent("alice", Some(40))
            .unwrap(),
        40
    );
    assert_eq!(c.context_compression_percent("bob").unwrap(), 85);
    assert_eq!(
        Coordinator::initialize(&other)
            .unwrap()
            .context_compression_percent("alice")
            .unwrap(),
        85
    );
    for invalid in [0, 101, 255] {
        assert!(c
            .set_context_compression_percent("alice", Some(invalid))
            .is_err());
    }
    assert!(c.set_context_compression_percent("", Some(40)).is_err());
    drop(c);
    let c = Coordinator::open(&runtime).unwrap();
    assert_eq!(c.context_compression_percent("alice").unwrap(), 40);
    assert_eq!(
        c.set_context_compression_percent("alice", None).unwrap(),
        85
    );
    assert_eq!(c.context_compression_percent("alice").unwrap(), 85);
    assert_eq!(
        c.set_context_compression_percent("alice", Some(1)).unwrap(),
        1
    );
    assert_eq!(
        c.set_context_compression_percent("alice", Some(100))
            .unwrap(),
        100
    );
}
