use pharos_chat::{
    ChatService, ConversationRef, MemberSessionTarget, SendChatMessageRequest, SenderIdentity,
    SqliteChatStore, WakeDeliveryState,
};

fn sender(id: &str) -> SenderIdentity {
    SenderIdentity {
        member_id: id.into(),
        nick: id.into(),
    }
}
fn send(text: &str, targets: &[&str]) -> SendChatMessageRequest {
    SendChatMessageRequest {
        text: text.into(),
        target_member_ids: targets.iter().map(|s| (*s).into()).collect(),
        reply_to_message_id: None,
        idempotency_key: None,
    }
}
fn fixture() -> (SqliteChatStore, ConversationRef, ConversationRef) {
    fixture_from(SqliteChatStore::open_in_memory().unwrap())
}
fn fixture_from(store: SqliteChatStore) -> (SqliteChatStore, ConversationRef, ConversationRef) {
    let channel = store
        .create_channel("Work", &[], &["one".into(), "two".into()], "create")
        .unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Child", None, &[], "child")
        .unwrap();
    let main = ConversationRef::channel(&channel.channel_id);
    let child = ConversationRef::thread(&channel.channel_id, &child.thread_id);
    for member in ["one", "two"] {
        for scope in [&main, &child] {
            store
                .bind_chat_member(
                    scope,
                    member,
                    &MemberSessionTarget {
                        host_id: "local".into(),
                        provider: "test".into(),
                        session_id: format!("session-{member}"),
                    },
                )
                .unwrap();
        }
    }
    (store, main, child)
}

#[test]
fn replicated_archive_cancels_pending_without_replaying_unknown_or_blocking_other_scope() {
    let root = tempfile::tempdir().unwrap();
    let replica = pharos_replica::ReplicaStore::open(root.path()).unwrap();
    let (store, main, child) = fixture_from(SqliteChatStore::open(replica.path()).unwrap());
    store
        .enroll_chat_member(&main, "three", "Three", None)
        .unwrap();
    store
        .bind_chat_member(
            &child,
            "three",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "session-three".into(),
            },
        )
        .unwrap();
    let old = store
        .send_message(
            &child,
            &sender("human"),
            send("old child work", &["one", "two", "three"]),
        )
        .unwrap();
    let uncertain = store
        .claim_chat_wake(&child, &old.id, "two", None)
        .unwrap()
        .unwrap();
    assert!(
        store
            .complete_chat_wake(
                &child,
                &old.id,
                "two",
                uncertain.retry_token.as_deref().unwrap(),
                WakeDeliveryState::Uncertain,
                Some("unknown provider outcome")
            )
            .unwrap()
    );
    let in_flight = store
        .claim_chat_wake(&child, &old.id, "three", None)
        .unwrap()
        .unwrap();
    let next = store
        .send_message(
            &main,
            &sender("human"),
            send("independent main work", &["one"]),
        )
        .unwrap();
    assert!(
        store
            .claim_chat_wake(&main, &next.id, "one", None)
            .unwrap()
            .is_none()
    );
    let mut snapshot = pharos_replica::SyncedThread {
        channel_id: main.channel_id().into(),
        thread_id: child.id().into(),
        title: "Child".into(),
        root_message_id: None,
        status: "archived".into(),
        created_at: 1.0,
        updated_at: 1_000_000_000_000.0,
    };
    replica.upsert_thread(&snapshot).unwrap();
    let saved = store.chat_deliveries(&child, Some(&old.id)).unwrap();
    let pending = saved.iter().find(|r| r.member_id == "one").unwrap();
    assert_eq!(
        pending.state,
        WakeDeliveryState::Failed,
        "replicated archive must cancel definitely-unsent work"
    );
    assert_eq!(pending.error.as_deref(), Some("thread_archived"));
    assert_eq!(
        saved.iter().find(|r| r.member_id == "two").unwrap().state,
        WakeDeliveryState::Uncertain
    );
    let flight = saved.iter().find(|r| r.member_id == "three").unwrap();
    assert_eq!(flight.state, WakeDeliveryState::InFlight);
    assert_eq!(flight.retry_token, in_flight.retry_token);
    assert!(
        store
            .claim_chat_wake(&main, &next.id, "one", None)
            .unwrap()
            .is_some(),
        "an archived pending row must not block shared Session FIFO"
    );
    snapshot.status = "open".into();
    snapshot.updated_at += 1.0;
    replica.upsert_thread(&snapshot).unwrap();
    assert!(
        store
            .claim_chat_wake(&child, &old.id, "one", None)
            .unwrap()
            .is_none(),
        "reopen must not resurrect cancelled work"
    );
    let fresh = store
        .send_message(
            &child,
            &sender("human"),
            send("new work after reopen", &["one"]),
        )
        .unwrap();
    snapshot.status = "archived".into();
    snapshot.updated_at -= 1.0;
    replica.upsert_thread(&snapshot).unwrap();
    assert_eq!(
        store.chat_deliveries(&child, Some(&fresh.id)).unwrap()[0].state,
        WakeDeliveryState::Pending,
        "a stale rejected archive must not cancel current work"
    );
}

#[test]
fn routing_matches_destination_author_and_explicit_targets() {
    let (store, main, child) = fixture();
    store.set_thread_assignee(&child, Some("one")).unwrap();
    for (scope, author, targets, expected) in [
        (&main, "human", vec![], vec![]),
        (&main, "human", vec!["two"], vec!["two"]),
        (&child, "human", vec![], vec!["one"]),
        (&child, "human", vec!["two"], vec!["two"]),
        (&main, "one", vec![], vec![]),
        (&child, "one", vec![], vec![]),
    ] {
        let result = store
            .send_message(scope, &sender(author), send("marker", &targets))
            .unwrap();
        let deliveries = store.chat_deliveries(scope, Some(&result.id)).unwrap();
        assert_eq!(
            deliveries
                .iter()
                .map(|d| d.member_id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
    store.set_thread_assignee(&child, None).unwrap();
    let result = store
        .send_message(&child, &sender("human"), send("unassigned", &[]))
        .unwrap();
    assert!(
        store
            .chat_deliveries(&child, Some(&result.id))
            .unwrap()
            .is_empty()
    );
    let bare = store
        .send_message(
            &main,
            &sender("human"),
            send("@one bare text has no capability", &[]),
        )
        .unwrap();
    assert!(bare.target_member_ids.is_empty());
    assert!(
        store
            .chat_deliveries(&main, Some(&bare.id))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn invalid_target_does_not_partially_publish() {
    let (store, main, _) = fixture();
    assert!(
        store
            .send_message(
                &main,
                &sender("human"),
                send("must not appear", &["one", "missing"])
            )
            .is_err()
    );
    assert!(store.list_messages(&main, None, None).unwrap().is_empty());
    assert!(store.chat_deliveries(&main, None).unwrap().is_empty());
}

#[test]
fn no_implicit_parent_session_fallback() {
    let (store, main, _) = fixture();
    let child = store
        .create_thread(main.channel_id(), "Unbound", None, &[], "unbound")
        .unwrap();
    let child = ConversationRef::thread(main.channel_id(), child.thread_id);
    assert!(store.set_thread_assignee(&child, Some("one")).is_err());
    assert!(
        store
            .send_message(&child, &sender("human"), send("unbound target", &["one"]))
            .is_err()
    );
    assert!(store.list_messages(&child, None, None).unwrap().is_empty());
}

#[test]
fn assignment_loss_does_not_choose_replacement() {
    let (store, _, child) = fixture();
    store.set_thread_assignee(&child, Some("one")).unwrap();
    store.remove_chat_binding(&child, "one").unwrap();
    assert!(
        store
            .get_thread(&child)
            .unwrap()
            .default_assignee_member_id
            .is_none()
    );
    let result = store
        .send_message(&child, &sender("human"), send("no replacement", &[]))
        .unwrap();
    assert!(
        store
            .chat_deliveries(&child, Some(&result.id))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn archive_blocks_unsent_but_preserves_uncertain() {
    let (store, _, child) = fixture();
    store.set_thread_assignee(&child, Some("one")).unwrap();
    let first = store
        .send_message(&child, &sender("human"), send("uncertain", &[]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &first.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &child,
            &first.id,
            "one",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("submission_unknown"),
        )
        .unwrap();
    let pending = store
        .send_message(&child, &sender("human"), send("pending", &[]))
        .unwrap();
    store
        .update_thread(&child, None, None, Some("archived"))
        .unwrap();
    let rows = store.chat_deliveries(&child, None).unwrap();
    assert_eq!(
        rows.iter()
            .find(|d| d.message_id == first.id)
            .unwrap()
            .state,
        WakeDeliveryState::Uncertain
    );
    assert_eq!(
        rows.iter()
            .find(|d| d.message_id == pending.id)
            .unwrap()
            .state,
        WakeDeliveryState::Failed
    );
    assert!(
        store
            .claim_chat_wake(&child, &pending.id, "one", Some(1))
            .is_err()
    );
}

#[test]
fn parent_leave_revokes_child_waiter() {
    let (store, main, child) = fixture();
    store.set_thread_assignee(&child, Some("one")).unwrap();
    let message = store
        .send_message(&child, &sender("human"), send("waiting for revive", &[]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store.leave_chat_member(&main, "one").unwrap();
    assert!(store.issue_chat_wake_token(&child, &claim, 600.0).is_err());
    assert!(
        store
            .get_thread(&child)
            .unwrap()
            .default_assignee_member_id
            .is_none()
    );
    assert!(
        store
            .send_message(&child, &sender("human"), send("revoked", &["one"]))
            .is_err()
    );
    assert_eq!(
        store.chat_deliveries(&child, Some(&message.id)).unwrap()[0].state,
        WakeDeliveryState::InFlight
    );
}

#[test]
fn child_rebind_during_revive_cannot_mint_token() {
    let (store, _, child) = fixture();
    let message = store
        .send_message(&child, &sender("human"), send("waiting", &["one"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .bind_chat_member(
            &child,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "replacement".into(),
            },
        )
        .unwrap();
    assert!(store.issue_chat_wake_token(&child, &claim, 600.0).is_err());
    assert_eq!(
        store.chat_deliveries(&child, Some(&message.id)).unwrap()[0].session_id,
        "session-one"
    );
}

#[test]
fn wake_tokens_are_exact_to_scope_parent_binding_and_attempt() {
    let (store, main, child) = fixture();
    let message = store
        .send_message(&child, &sender("human"), send("wake", &["one"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    let token = store.issue_chat_wake_token(&child, &claim, 600.0).unwrap();
    assert!(store.verify_chat_token(&child, "one", &token).unwrap());
    assert!(!store.verify_chat_token(&main, "one", &token).unwrap());
    assert!(
        !store
            .verify_chat_token(
                &ConversationRef::thread("wrong-parent", child.id()),
                "one",
                &token
            )
            .unwrap_or(false)
    );
    store
        .bind_chat_member(
            &child,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "replacement".into(),
            },
        )
        .unwrap();
    assert!(!store.verify_chat_token(&child, "one", &token).unwrap());
}

#[test]
fn shared_session_fifo_across_main_and_two_children_keeps_uncertainty() {
    let (store, main, child) = fixture();
    let other = store
        .create_thread(main.channel_id(), "Other", None, &[], "other")
        .unwrap();
    let other = ConversationRef::thread(main.channel_id(), other.thread_id);
    store
        .bind_chat_member(
            &other,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "session-one".into(),
            },
        )
        .unwrap();
    let a = store
        .send_message(&main, &sender("human"), send("first", &["one"]))
        .unwrap();
    let b = store
        .send_message(&child, &sender("human"), send("second", &["one"]))
        .unwrap();
    let c = store
        .send_message(&other, &sender("human"), send("third", &["one"]))
        .unwrap();
    assert!(
        store
            .claim_chat_wake(&other, &c.id, "one", Some(1))
            .unwrap()
            .is_none()
    );
    let claimed = store
        .claim_chat_wake(&main, &a.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &main,
            &a.id,
            "one",
            claimed.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("unknown"),
        )
        .unwrap();
    assert!(
        store
            .claim_chat_wake(&child, &b.id, "one", Some(1))
            .unwrap()
            .is_none()
    );
    let independent = store
        .send_message(&main, &sender("human"), send("other Session", &["two"]))
        .unwrap();
    assert!(
        store
            .claim_chat_wake(&main, &independent.id, "two", Some(1))
            .unwrap()
            .is_some()
    );
    store
        .reconcile_chat_wake(
            &main,
            &a.id,
            "one",
            WakeDeliveryState::Consumed,
            Some("independent evidence"),
        )
        .unwrap();
    let claimed = store
        .claim_chat_wake(&child, &b.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &child,
            &b.id,
            "one",
            claimed.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Consumed,
            None,
        )
        .unwrap();
    assert!(
        store
            .claim_chat_wake(&other, &c.id, "one", Some(1))
            .unwrap()
            .is_some()
    );
}

#[test]
fn hook_sequence_is_per_session_across_scopes_and_revoked_reports_fail() {
    let (store, main, child) = fixture();
    store
        .claim_chat_session_hook(&main, "one", "session-one", "event-1", 1, "working")
        .unwrap();
    store
        .claim_chat_session_hook(&child, "one", "session-one", "event-2", 2, "stop")
        .unwrap();
    assert!(
        store
            .claim_chat_session_hook(&main, "one", "session-one", "stale", 1, "working")
            .is_err()
    );
    store.leave_chat_member(&main, "one").unwrap();
    assert!(
        store
            .claim_chat_session_hook(&child, "one", "session-one", "event-3", 3, "stop")
            .is_err()
    );
    assert_eq!(
        store
            .latest_session_hook("session-one")
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
}

#[test]
fn receipt_tracks_durable_delivery_state() {
    use pharos_chat::ChatReceiptState;
    let (store, _, child) = fixture();
    let message = store
        .send_message(&child, &sender("human"), send("receipt", &["one"]))
        .unwrap();
    assert_eq!(message.receipt, ChatReceiptState::Pending);
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    // A durable claim precedes revive/submission; it is still only pending.
    assert_eq!(
        store.list_messages(&child, None, None).unwrap()[0].receipt,
        ChatReceiptState::Pending
    );
    store
        .complete_chat_wake(
            &child,
            &message.id,
            "one",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("unknown"),
        )
        .unwrap();
    assert_eq!(
        store.list_messages(&child, None, None).unwrap()[0].receipt,
        ChatReceiptState::DeliveryUncertain
    );
}

#[test]
fn agent_handoff_requires_current_origin_chain() {
    let (store, main, child) = fixture();
    let rejected = store
        .send_message(&child, &sender("one"), send("no provenance", &["two"]))
        .unwrap();
    assert!(
        store
            .chat_deliveries(&child, Some(&rejected.id))
            .unwrap()
            .is_empty()
    );
    let origin = store
        .send_message(&child, &sender("human"), send("origin", &["one"]))
        .unwrap();
    store
        .claim_chat_wake(&child, &origin.id, "one", Some(1))
        .unwrap()
        .unwrap();
    let mut request = send("handoff", &["two"]);
    request.reply_to_message_id = Some(origin.id.clone());
    let handed = store
        .send_message(&child, &sender("one"), request.clone())
        .unwrap();
    assert_eq!(
        store
            .chat_deliveries(&child, Some(&handed.id))
            .unwrap()
            .len(),
        1
    );
    assert!(store.send_message(&main, &sender("one"), request).is_err());
    store
        .bind_chat_member(
            &child,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "replacement".into(),
            },
        )
        .unwrap();
    let mut stale = send("stale origin", &["two"]);
    stale.reply_to_message_id = Some(origin.id);
    let stale = store.send_message(&child, &sender("one"), stale).unwrap();
    assert!(
        store
            .chat_deliveries(&child, Some(&stale.id))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn provider_acceptance_keeps_reply_capability_and_reply_consumes_origin() {
    let (store, _, child) = fixture();
    let message = store
        .send_message(&child, &sender("human"), send("accepted", &["one"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    let token = store.issue_chat_wake_token(&child, &claim, 600.0).unwrap();
    store
        .complete_chat_wake(
            &child,
            &message.id,
            "one",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Stored,
            None,
        )
        .unwrap();
    assert_eq!(
        store.chat_message(&child, &message.id).unwrap().receipt,
        pharos_chat::ChatReceiptState::Delivered
    );
    assert!(store.verify_chat_token(&child, "one", &token).unwrap());
    let reply = store
        .reply_once(
            &child,
            pharos_chat::ReplyChatMessageRequest {
                as_member: "one".into(),
                text: "done".into(),
                message_id: Some(message.id.clone()),
                target_member_ids: vec![],
                idempotency_key: None,
            },
        )
        .unwrap();
    assert_eq!(
        store.chat_deliveries(&child, Some(&message.id)).unwrap()[0].state,
        WakeDeliveryState::Consumed
    );
    assert!(
        store
            .chat_deliveries(&child, Some(&reply.id))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn archive_and_rebind_retain_provider_accepted_rows() {
    let (store, _, child) = fixture();
    let message = store
        .send_message(&child, &sender("human"), send("accepted", &["one"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &message.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &child,
            &message.id,
            "one",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Stored,
            None,
        )
        .unwrap();
    store
        .update_thread(&child, None, None, Some("archived"))
        .unwrap();
    assert_eq!(
        store.chat_deliveries(&child, Some(&message.id)).unwrap()[0].state,
        WakeDeliveryState::Stored
    );
    store
        .update_thread(&child, None, None, Some("open"))
        .unwrap();
    store
        .bind_chat_member(
            &child,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "replacement".into(),
            },
        )
        .unwrap();
    assert_eq!(
        store.chat_deliveries(&child, Some(&message.id)).unwrap()[0].state,
        WakeDeliveryState::Stored
    );
}

#[test]
fn scoped_restart_retains_fifo_uncertainty_and_hook_attribution() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scoped.sqlite3");
    let (store, main, child) = fixture_from(SqliteChatStore::open(&path).unwrap());
    let other = store
        .create_thread(main.channel_id(), "Second child", None, &[], "second-child")
        .unwrap();
    let other = ConversationRef::thread(main.channel_id(), other.thread_id);
    store
        .bind_chat_member(
            &other,
            "one",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "session-one".into(),
            },
        )
        .unwrap();
    let first = store
        .send_message(&main, &sender("human"), send("FIRST_IN_FLIGHT", &["one"]))
        .unwrap();
    let a = store
        .send_message(&child, &sender("human"), send("CHILD_A_PENDING", &["one"]))
        .unwrap();
    let b = store
        .send_message(&other, &sender("human"), send("CHILD_B_PENDING", &["one"]))
        .unwrap();
    store
        .claim_chat_wake(&main, &first.id, "one", Some(1))
        .unwrap()
        .unwrap();
    let blocked = store
        .send_message(&main, &sender("human"), send("OTHER_UNCERTAIN", &["two"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&main, &blocked.id, "two", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &main,
            &blocked.id,
            "two",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("known unknown"),
        )
        .unwrap();
    store
        .claim_chat_session_hook(&main, "one", "session-one", "main-hook", 1, "working")
        .unwrap();
    store
        .claim_chat_session_hook(&child, "one", "session-one", "child-hook", 2, "stop")
        .unwrap();
    drop(store);
    let store = SqliteChatStore::open(&path).unwrap();
    assert_eq!(store.recover_in_flight_on_startup().unwrap(), 1);
    assert!(
        store
            .claim_chat_wake(&child, &a.id, "one", Some(1))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .claim_chat_wake(&other, &b.id, "one", Some(1))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.chat_deliveries(&main, Some(&first.id)).unwrap()[0].state,
        WakeDeliveryState::Uncertain
    );
    assert_eq!(
        store.chat_deliveries(&main, Some(&blocked.id)).unwrap()[0].state,
        WakeDeliveryState::Uncertain
    );
    assert_eq!(
        store
            .latest_session_hook("session-one")
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
    drop(store);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(db.query_row("SELECT conversation_kind||'|'||thread_id||'|'||binding_version FROM chat_session_hook_events WHERE sequence=2",[],|r|r.get::<_,String>(0)).unwrap(),format!("thread|{}|1",child.id()));
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM chat_wake_deliveries WHERE state='pending'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    drop(db);
    if let Some(evidence) = std::env::var_os("PHAROS_CHAT_ROUTING_FIXTURE_PATH") {
        std::fs::copy(path, evidence).unwrap();
    }
}

#[test]
fn channel_tombstone_revokes_children_without_replaying_unknown_work() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let (store, main, child) = fixture_from(SqliteChatStore::open(&path).unwrap());
    let unknown = store
        .send_message(&child, &sender("human"), send("unknown", &["one"]))
        .unwrap();
    let claim = store
        .claim_chat_wake(&child, &unknown.id, "one", Some(1))
        .unwrap()
        .unwrap();
    store
        .complete_chat_wake(
            &child,
            &unknown.id,
            "one",
            claim.retry_token.as_deref().unwrap(),
            WakeDeliveryState::Uncertain,
            Some("submission_unknown"),
        )
        .unwrap();
    let unsent = store
        .send_message(&child, &sender("human"), send("unsent", &["one"]))
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE channels SET deleted=1 WHERE id=?1", [main.id()])
        .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT state FROM chat_wake_deliveries WHERE message_id=?1",
            [&unsent.id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "failed"
    );
    assert_eq!(
        db.query_row(
            "SELECT state FROM chat_wake_deliveries WHERE message_id=?1",
            [&unknown.id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "uncertain"
    );
    assert!(
        store
            .send_message(&child, &sender("human"), send("blocked", &["one"]))
            .is_err()
    );
    assert!(
        store
            .reconcile_chat_wake(
                &child,
                &unknown.id,
                "one",
                WakeDeliveryState::Pending,
                Some("must reject replay")
            )
            .is_err()
    );
    assert!(
        store
            .reconcile_chat_wake(
                &child,
                &unknown.id,
                "one",
                WakeDeliveryState::Consumed,
                Some("owner supplied completion evidence")
            )
            .unwrap()
    );
}

#[test]
fn binding_records_carry_the_exact_typed_destination() {
    let (store, main, child) = fixture();
    for scope in [&main, &child] {
        let binding = store.chat_binding(scope, "one").unwrap().unwrap();
        let value = serde_json::to_value(binding).unwrap();
        assert_eq!(value["conversation"], serde_json::to_value(scope).unwrap());
        assert!(value.get("threadId").is_none());
        for binding in store.chat_bindings(scope).unwrap() {
            let value = serde_json::to_value(binding).unwrap();
            assert_eq!(value["conversation"], serde_json::to_value(scope).unwrap());
            assert_eq!(
                value["sessionId"],
                format!("session-{}", value["memberId"].as_str().unwrap())
            );
            assert!(value.get("threadId").is_none());
        }
    }
}

#[test]
fn coordinator_config_records_keep_main_and_child_scope() {
    let (store, main, child) = fixture();
    for scope in [&main, &child] {
        let unconfigured = store.get_chat_superagent_config(scope).unwrap();
        assert_eq!(
            serde_json::to_value(unconfigured).unwrap()["conversation"],
            serde_json::to_value(scope).unwrap()
        );
        let configured = store
            .set_chat_superagent_config(
                scope,
                "builtin",
                Some("one"),
                Some("session-one"),
                Some("local"),
                "ready",
            )
            .unwrap();
        assert_eq!(
            serde_json::to_value(configured).unwrap()["conversation"],
            serde_json::to_value(scope).unwrap()
        );
        let reloaded =
            serde_json::to_value(store.get_chat_superagent_config(scope).unwrap()).unwrap();
        assert_eq!(
            reloaded["conversation"],
            serde_json::to_value(scope).unwrap()
        );
        assert!(reloaded.get("threadId").is_none());
    }
}

#[test]
fn automatic_chain_records_keep_the_exact_originating_scope() {
    let (store, main, child) = fixture();
    for scope in [&main, &child] {
        let message = store
            .send_message(scope, &sender("human"), send("chain scope", &["one"]))
            .unwrap();
        let admission = store.chat_admission(scope, &message.id).unwrap();
        let chain = admission.chain.unwrap();
        let reloaded = store.get_auto_chain(&chain.chain_id).unwrap().unwrap();
        for value in [
            serde_json::to_value(chain).unwrap(),
            serde_json::to_value(reloaded).unwrap(),
        ] {
            assert_eq!(value["conversation"], serde_json::to_value(scope).unwrap());
            assert!(value.get("threadId").is_none());
        }
    }
}

#[test]
fn parent_repository_operations_do_not_resolve_ids_as_display_titles() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let a = store.create_channel("A", &[], &[], "a").unwrap();
    let b = store.create_channel(&a.channel_id, &[], &[], "b").unwrap();
    let bound = store
        .bind_github_repo(&a.channel_id, "github.com", "repo", "owner/repo", None, &[])
        .unwrap();
    assert_eq!(bound.channel_id, a.channel_id);
    assert_eq!(store.list_github_repos(&a.channel_id).unwrap().len(), 1);
    assert!(store.list_github_repos(&b.channel_id).unwrap().is_empty());
    assert!(store.list_github_repos("A").is_err());
    assert!(
        store
            .unbind_github_repo(&a.channel_id, "github.com", "repo")
            .unwrap()
    );
    assert!(store.list_github_repos(&a.channel_id).unwrap().is_empty());
}

#[test]
fn retained_unknown_github_dispatches_are_not_automatically_replayed() {
    for state in ["uncertain", "in_progress", "failed"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replica.sqlite3");
        let store = SqliteChatStore::open(&path).unwrap();
        let c = store.create_channel("retained", &[], &[], "c").unwrap();
        let scope = ConversationRef::channel(&c.channel_id);
        let message = store
            .send_message(&scope, &sender("human"), send("retained webhook", &[]))
            .unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("INSERT INTO github_webhook_channel_dispatches (delivery_id,channel_id,status,message_id,error,updated_at) VALUES ('old-delivery',?1,?2,?3,'submission_unknown',1)", rusqlite::params![c.channel_id,state,message.id]).unwrap();
        let result = store.dispatch_github_channel_message_atomic(
            "old-delivery",
            &c.channel_id,
            &sender("human"),
            pharos_api::SendChatMessageRequest {
                text: "retained webhook".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            pharos_chat::DEFAULT_MAX_AUTO_HOPS,
        );
        assert!(
            result.is_err(),
            "retained {state} dispatch must need reconciliation"
        );
        assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 1);
        let saved: (String,String) = db.query_row("SELECT status,message_id FROM github_webhook_channel_dispatches WHERE delivery_id='old-delivery'", [], |r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(saved, (state.into(), message.id));
    }
}

#[test]
fn durable_engine_result_matches_the_canonical_persisted_message() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let c = store
        .create_channel("canonical producer", &[], &[], "c")
        .unwrap();
    let scope = ConversationRef::channel(&c.channel_id);
    let result = store
        .dispatch_github_channel_message_atomic(
            "canonical-event",
            &c.channel_id,
            &sender("human"),
            send("canonical producer marker", &[]),
            pharos_chat::DEFAULT_MAX_AUTO_HOPS,
        )
        .unwrap()
        .unwrap();
    let saved = store.chat_message(&scope, &result.message.id).unwrap();
    assert_eq!(
        serde_json::to_value(result.message).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
}

#[test]
fn malformed_repository_event_filters_never_become_allow_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.sqlite3");
    let store = SqliteChatStore::open(&path).unwrap();
    let c = store.create_channel("filters", &[], &[], "c").unwrap();
    store
        .bind_github_repo(
            &c.channel_id,
            "github.com",
            "repo",
            "owner/repo",
            None,
            &["issues".into()],
        )
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    for raw in ["{ invalid", "null", "[1]"] {
        db.execute("UPDATE channel_github_repos SET allowed_events=?1", [raw])
            .unwrap();
        let by_channel = store.list_github_repos(&c.channel_id);
        let by_repo = store.channels_for_github_repo("github.com", "repo");
        assert!(
            by_channel.is_err() && by_repo.is_err(),
            "invalid filter must fail closed: {by_channel:?}, {by_repo:?}"
        );
        let saved: String = db
            .query_row("SELECT allowed_events FROM channel_github_repos", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(saved, raw);
    }
}
