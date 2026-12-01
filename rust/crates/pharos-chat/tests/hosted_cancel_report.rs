use pharos_chat::{ChatActor, ChatActorKind, HostedGrant, SqliteChatStore};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn cancellation_failure_report_is_fenced_idempotent_and_never_overwrites_completion() {
    let dir = tempfile::tempdir().unwrap();
    let store =
        SqliteChatStore::initialize_tenant(&dir.path().join("tenant.sqlite"), "tenant").unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "user".into(),
        owner_principal_id: "user".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let channel = store.hosted_create_channel(&actor, "channel", "c").unwrap();
    let thread = store
        .hosted_create_thread(&actor, &channel.channel_id, "thread", "t")
        .unwrap();
    let task = store
        .hosted_create_task(
            &actor,
            &channel.channel_id,
            &thread.thread_id,
            "task",
            "work",
            "required",
        )
        .unwrap();
    assert_eq!(task.author.as_deref(), Some(actor.member_key().as_str()));
    assert!(task.created_at.is_some());
    let newer = store.hosted_create_thread(&actor, &channel.channel_id, "newer", "newer-thread").unwrap();
    store.hosted_create_task(&actor, &channel.channel_id, &newer.thread_id, "newer-task", "other", "none").unwrap();
    let page = store.hosted_tasks_page(&actor, &channel.channel_id, Some("ready"), None, 1).unwrap();
    assert_eq!(page[0].thread_id, newer.thread_id);
    let page = store.hosted_tasks_page(&actor, &channel.channel_id, Some("ready"), Some(&page[0].thread_id), 1).unwrap();
    assert_eq!(page[0].thread_id, thread.thread_id);
    assert!(store.hosted_tasks_page(&actor, &channel.channel_id, Some("ready"), Some(&page[0].thread_id), 1).unwrap().is_empty());
    assert!(store.hosted_tasks_page(&actor, &channel.channel_id, Some("bogus"), None, 1).is_err());
    assert!(store.hosted_tasks_page(&actor, &channel.channel_id, None, Some("missing"), 1).is_err());
    let outsider = ChatActor { actor_id: "outsider".into(), owner_principal_id: "outsider".into(), membership_instance: "other".into(), ..actor.clone() };
    assert!(store.hosted_tasks_page(&outsider, &channel.channel_id, None, None, 1).is_err());
    let grant = HostedGrant {
        id: "grant".into(),
        node_id: "node".into(),
        owner_principal: "user".into(),
        member_key: actor.member_key(),
        channel_id: channel.channel_id.clone(),
        session_ref: "opaque".into(),
        project_ref: None,
        allowed_operations: vec!["session.send".into()],
        expires: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600,
        revision: 1,
        enabled: true,
    };
    store.hosted_publish_grant(&actor, &grant).unwrap();
    let op = store
        .hosted_dispatch(
            &actor,
            &channel.channel_id,
            &thread.thread_id,
            "dispatch",
            "node",
            "grant",
            task.revision,
        )
        .unwrap();
    let cmd = store.hosted_claim("node", &actor).unwrap().unwrap();
    store
        .hosted_receipt("node", &actor, &op, cmd.lease_epoch, "started", None)
        .unwrap();
    let requested = store
        .hosted_cancel(&actor, &channel.channel_id, &thread.thread_id, 3)
        .unwrap();
    store.hosted_receipt("node", &actor, &op, cmd.lease_epoch, "uncertain", Some("outcome_unknown")).unwrap();
    let after_uncertain = store.hosted_task(&actor, &channel.channel_id, &thread.thread_id).unwrap();
    assert_eq!(after_uncertain.state, "cancel_requested");
    assert_eq!(after_uncertain.revision, requested.revision);
    assert_eq!(after_uncertain.attempts[0]["state"], "uncertain");
    assert_eq!(store.hosted_cancel_control("node", &actor, &op, cmd.lease_epoch).unwrap(), Some(requested.revision));
    // A transport lease expiring does not prove that the external operation stopped.
    let db = rusqlite::Connection::open(dir.path().join("tenant.sqlite")).unwrap();
    db.execute("UPDATE hosted_attempts SET lease_expires=0 WHERE operation_id=?1", [&op]).unwrap();
    let after_expiry = store.hosted_task(&actor, &channel.channel_id, &thread.thread_id).unwrap();
    assert_eq!(after_expiry.state, "cancel_requested");
    assert_eq!(after_expiry.revision, requested.revision);
    assert_eq!(store.hosted_pending_cancellations("node", &actor).unwrap(), vec![op.clone()]);
    assert_eq!(store.hosted_cancel_control("node", &actor, &op, cmd.lease_epoch).unwrap(), Some(requested.revision));
    assert!(
        store
            .hosted_cancel_report(
                "node",
                &actor,
                &op,
                cmd.lease_epoch + 1,
                requested.revision,
                "unsupported"
            )
            .is_err()
    );
    assert!(
        store
            .hosted_cancel_report(
                "node",
                &actor,
                &op,
                cmd.lease_epoch,
                requested.revision + 1,
                "unsupported"
            )
            .is_err()
    );
    assert!(
        store
            .hosted_cancel_report(
                "other",
                &actor,
                &op,
                cmd.lease_epoch,
                requested.revision,
                "unsupported"
            )
            .is_err()
    );
    store
        .hosted_cancel_report(
            "node",
            &actor,
            &op,
            cmd.lease_epoch,
            requested.revision,
            "not_authorized",
        )
        .unwrap();
    store
        .hosted_cancel_report(
            "node",
            &actor,
            &op,
            cmd.lease_epoch,
            requested.revision,
            "not_authorized",
        )
        .unwrap();
    assert!(
        store
            .hosted_cancel_report(
                "node",
                &actor,
                &op,
                cmd.lease_epoch,
                requested.revision,
                "uncertain"
            )
            .is_err()
    );
    let reported = store
        .hosted_task(&actor, &channel.channel_id, &thread.thread_id)
        .unwrap();
    assert_eq!(reported.state, "cancel_requested");
    assert_eq!(reported.cancel_status.as_deref(), Some("not_authorized"));
    assert_eq!(reported.revision, requested.revision);
    drop(store);
    let store = SqliteChatStore::open_tenant(&dir.path().join("tenant.sqlite"), "tenant").unwrap();
    assert_eq!(
        store
            .hosted_task(&actor, &channel.channel_id, &thread.thread_id)
            .unwrap()
            .cancel_status
            .as_deref(),
        Some("not_authorized")
    );
    store
        .hosted_receipt(
            "node",
            &actor,
            &op,
            cmd.lease_epoch,
            "completed",
            Some("finished"),
        )
        .unwrap();
    let completed = store
        .hosted_task(&actor, &channel.channel_id, &thread.thread_id)
        .unwrap();
    assert_eq!(completed.state, "awaiting_review");
    assert_eq!(completed.result.as_deref(), Some("finished"));
    assert_eq!(completed.cancel_status, None);
    let thread2 = store
        .hosted_create_thread(&actor, &channel.channel_id, "other thread", "t2")
        .unwrap();
    let task2 = store
        .hosted_create_task(
            &actor,
            &channel.channel_id,
            &thread2.thread_id,
            "task2",
            "other work",
            "required",
        )
        .unwrap();
    let op2 = store
        .hosted_dispatch(
            &actor,
            &channel.channel_id,
            &thread2.thread_id,
            "dispatch2",
            "node",
            "grant",
            task2.revision,
        )
        .unwrap();
    let cmd2 = store.hosted_claim("node", &actor).unwrap().unwrap();
    store
        .hosted_receipt("node", &actor, &op2, cmd2.lease_epoch, "started", None)
        .unwrap();
    store
        .hosted_cancel(&actor, &channel.channel_id, &thread2.thread_id, 3)
        .unwrap();
    store.hosted_receipt("node", &actor, &op2, cmd2.lease_epoch, "uncertain", Some("outcome_unknown")).unwrap();
    let sql = rusqlite::Connection::open(dir.path().join("tenant.sqlite")).unwrap();
    sql.execute(
        "UPDATE hosted_attempts SET lease_expires=0 WHERE operation_id=?1",
        [&op2],
    )
    .unwrap();
    drop(sql);
    assert_eq!(
        store
            .hosted_task(&actor, &channel.channel_id, &thread2.thread_id)
            .unwrap()
            .state,
        "cancel_requested"
    );
    let requested2 = store.hosted_task(&actor, &channel.channel_id, &thread2.thread_id).unwrap();
    store.hosted_receipt_with_cancel_revision("node", &actor, &op2, cmd2.lease_epoch, "cancelled", None, Some(requested2.revision)).unwrap();
    assert_eq!(store.hosted_task(&actor, &channel.channel_id, &thread2.thread_id).unwrap().state, "cancelled");
}
