use pharos_server::{
    TenantCatalog, TenantId,
    collaboration::{ChatActor, ChatActorKind},
};
#[test]
fn adapter_uses_explicit_tenant_bound_shared_chat() {
    let dir = std::env::temp_dir().join(format!("pharos-adapter-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&dir).unwrap();
    let id = TenantId::parse("tenant-one").unwrap();
    let runtime = catalog.bootstrap(&id).unwrap();
    assert!(runtime.collaboration().is_err());
    let store = runtime.initialize_collaboration().unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "alice".into(),
        owner_principal_id: "alice".into(),
        membership_instance: "membership".into(),
        session_ref: None,
    };
    let channel = store.create_channel(&actor, "c", "Channel").unwrap();
    let thread = store
        .create_thread(&actor, "t", &channel.channel_id, "Thread")
        .unwrap();
    let task = store
        .create_task(
            &actor,
            "task",
            &channel.channel_id,
            &thread.thread_id,
            "objective",
            "required",
        )
        .unwrap();
    assert_eq!(task.state, "ready");
    drop(store);
    drop(runtime);
    drop(catalog);
    let catalog = TenantCatalog::open(&dir).unwrap();
    let runtime = catalog.resolve(&id).unwrap();
    assert_eq!(
        runtime
            .collaboration()
            .unwrap()
            .task(&actor, &channel.channel_id, &thread.thread_id)
            .unwrap()
            .state,
        "ready"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
