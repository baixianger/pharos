use pharos_server::{
    TenantCatalog, TenantId,
    tenant_directory::{Directory, PublishedSession},
};
#[test]
fn explicit_initialization_reopen_and_publication_removal() {
    let root = std::env::temp_dir().join(format!("pharos-directory-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let runtime = catalog
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    assert!(Directory::open(&runtime).is_err());
    let mut dir = Directory::initialize(&runtime).unwrap();
    assert!(Directory::initialize(&runtime).is_err());
    dir.heartbeat("node-a", "alice", "m1", "Desk", 100).unwrap();
    let s = PublishedSession {
        node_id: "node-a".into(),
        session_ref: "public-ref".into(),
        owner: "alice".into(),
        membership: "m1".into(),
        name: "Work".into(),
        provider: None,
        project: None,
        channels: vec!["channel-a".into()],
    };
    dir.upsert(&s).unwrap();
    drop(dir);
    let mut dir = Directory::open(&runtime).unwrap();
    assert_eq!(
        dir.presence("node-a").unwrap().unwrap().display_name,
        "Desk"
    );
    assert_eq!(dir.sessions().unwrap()[0].channels, ["channel-a"]);
    dir.remove("node-a", "public-ref", "alice", "m2").unwrap();
    assert_eq!(dir.sessions().unwrap().len(), 1);
    dir.remove("node-a", "public-ref", "alice", "m1").unwrap();
    dir.remove("node-a", "public-ref", "alice", "m1").unwrap();
    drop(dir);
    assert!(
        Directory::open(&runtime)
            .unwrap()
            .sessions()
            .unwrap()
            .is_empty()
    );
}
