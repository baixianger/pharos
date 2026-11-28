//! Simulated Session seams with actual SQLite check wake identity and restart
//! replay. No native-provider acceptance is claimed.

#[path = "../../../test-support/chat_fixture.rs"]
mod chat_fixture;
use async_trait::async_trait;
use pharos_api::{
    CanonicalTurn, HostInventorySnapshot, PharosApiError, ProjectSummary, ResolveApprovalRequest,
    SendChatMessageRequest, SendSessionMessageRequest, SessionProgress, SessionSummary,
    SteerSessionRequest, TurnStatus,
};
use pharos_chat::{SenderIdentity, SqliteChatStore, WakeDeliveryState};
use pharos_http::{
    AppState, RealOptions, SessionLifecycleResponse, SessionService, build_real_app_state,
    services::thread_delivery::{
        deliver_single_wake, member_token_file_path, replay_pending_wakes_for_session,
        spawn_event_driven_wake_replay,
    },
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[test]
fn owner_qualified_chat_binding_never_becomes_local() {
    use pharos_http::services::thread_delivery::split_session_host;
    assert_eq!(
        split_session_host("peer:owner-a:native:session"),
        ("owner-a", "native:session")
    );
    assert_eq!(split_session_host("owner-a::legacy"), ("owner-a", "legacy"));
    assert_eq!(split_session_host("plain-local"), ("local", "plain-local"));
}

struct ObservedSession {
    store: Arc<SqliteChatStore>,
    resumed: AtomicBool,
    sent: AtomicBool,
    rebind_on_resume: bool,
    scoped_resume_mutation: Option<(pharos_chat::ConversationRef, bool)>,
    prompts: Mutex<Vec<(String, String)>>,
    lookups: AtomicUsize,
    simulate_busy_local: bool,
}

#[async_trait]
impl SessionService for ObservedSession {
    async fn get_session(&self, session_id: &str) -> Result<SessionSummary, PharosApiError> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        if self.simulate_busy_local {
            return Ok(serde_json::from_value(serde_json::json!({"sessionId":session_id,"machineId":"local","agentType":"simulation","workspacePath":"/owned","title":"Busy local collision","status":"working","updatedAt":"2026-11-20T00:00:00Z","avatarSeed":"local"})).unwrap());
        }
        Err(PharosApiError::SessionNotFound {
            id: session_id.into(),
        })
    }

    async fn revive_session(
        &self,
        session_id: &str,
    ) -> Result<SessionLifecycleResponse, PharosApiError> {
        self.resumed.store(true, Ordering::SeqCst);
        // Direct persistence mutation models another core client changing identity
        // while resume is awaited; production API binding locks remain unchanged.
        if self.rebind_on_resume {
            self.store
                .bind_chat_member(
                    &chat_fixture::channel_scope(&self.store, "room"),
                    "agent",
                    &pharos_chat::MemberSessionTarget {
                        host_id: ("local").into(),
                        provider: ("test").into(),
                        session_id: ("replacement-session").into(),
                    },
                )
                .unwrap();
        }
        if let Some((scope, leave)) = &self.scoped_resume_mutation {
            if *leave {
                self.store.leave_chat_member(scope, "agent").unwrap();
            } else {
                self.store
                    .bind_chat_member(
                        scope,
                        "agent",
                        &pharos_chat::MemberSessionTarget {
                            host_id: "local".into(),
                            provider: "test".into(),
                            session_id: "replacement-session".into(),
                        },
                    )
                    .unwrap();
            }
        }
        Ok(SessionLifecycleResponse {
            ok: true,
            session_id: session_id.into(),
            status: "idle".into(),
        })
    }

    async fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError> {
        self.sent.store(true, Ordering::SeqCst);
        let mut prompts = self.prompts.lock().unwrap();
        prompts.push((session_id.into(), request.text));
        // Intentionally emits no completion event: one replay must drain its
        // eligible snapshot without depending on a future callback to fix order.
        Ok(CanonicalTurn {
            turn_id: format!("observed-{}", prompts.len()),
            session_id: session_id.into(),
            turn_number: prompts.len() as u32,
            status: TurnStatus::Completed,
            created_at: "2026-11-17T00:00:00Z".into(),
            completed_at: Some("2026-11-17T00:00:00Z".into()),
            assistant_text: vec![],
            parts: vec![],
        })
    }

    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, PharosApiError> {
        unreachable!()
    }
    async fn list_history(&self, _: &str) -> Result<Vec<CanonicalTurn>, PharosApiError> {
        unreachable!()
    }
    async fn steer(&self, _: &str, _: SteerSessionRequest) -> Result<(), PharosApiError> {
        unreachable!()
    }
    async fn resolve_approval(
        &self,
        _: &str,
        _: ResolveApprovalRequest,
    ) -> Result<(), PharosApiError> {
        unreachable!()
    }
    async fn progress(&self, _: &str) -> Result<SessionProgress, PharosApiError> {
        unreachable!()
    }
    async fn list_projects(&self) -> Result<Vec<ProjectSummary>, PharosApiError> {
        unreachable!()
    }
    async fn inventory(&self) -> Result<HostInventorySnapshot, PharosApiError> {
        unreachable!()
    }
}

#[tokio::test]
async fn rebind_during_resume_prevents_capability_publication_and_body_send() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    chat_fixture::enroll_scenario(&store, "room", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "room", "agent", "Agent").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "room"),
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("original-session").into(),
            },
        )
        .unwrap();
    let sent = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "room"),
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "do not send after rebind".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            6,
        )
        .unwrap();
    let service = Arc::new(ObservedSession {
        store: store.clone(),
        resumed: AtomicBool::new(false),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: false,
        sent: AtomicBool::new(false),
        rebind_on_resume: true,
        scoped_resume_mutation: None,
        prompts: Mutex::new(vec![]),
    });
    state.sessions = service.clone();
    let conn = rusqlite::Connection::open(pharos_chat::resolve_db_path(dir.path())).unwrap();
    let before: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_member_tokens", [], |r| r.get(0))
        .unwrap();
    let result = deliver_single_wake(&state, &sent.deliveries[0], false)
        .await
        .unwrap();
    assert!(service.resumed.load(Ordering::SeqCst));
    assert!(
        !service.sent.load(Ordering::SeqCst),
        "stale wake must fail before submitting a body"
    );
    assert_eq!(result.state, WakeDeliveryState::Failed);
    assert_eq!(
        result.error.as_deref(),
        Some("member_reply_capability_unavailable")
    );
    assert_eq!(result.session_id, "original-session");
    assert_eq!(
        store
            .chat_bindings(&chat_fixture::channel_scope(&store, "room"))
            .unwrap()[0]
            .session_id,
        "replacement-session"
    );
    assert!(
        !member_token_file_path(dir.path(), result.conversation.channel_id(), "agent").exists()
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_member_tokens", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(
        count, before,
        "no replacement capability should have been minted"
    );
    let attempts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chat_member_tokens WHERE attempt_message_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        attempts, 0,
        "resume-time rebind must prevent a wake capability"
    );
}

fn restarted_fixture() -> (tempfile::TempDir, AppState, Arc<ObservedSession>) {
    let dir = tempfile::tempdir().unwrap();
    {
        let state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
        let store = state.chat_store.as_ref().unwrap();
        for (room, session) in [
            ("first-room", "eligible"),
            ("second-room", "eligible"),
            ("blocked-room", "blocked"),
        ] {
            chat_fixture::enroll_scenario(store, room, "human", "Human").unwrap();
            chat_fixture::enroll_scenario(store, room, "agent", "Agent").unwrap();
            store
                .bind_chat_member(
                    &chat_fixture::channel_scope(store, room),
                    "agent",
                    &pharos_chat::MemberSessionTarget {
                        host_id: ("local").into(),
                        provider: ("test").into(),
                        session_id: (session).into(),
                    },
                )
                .unwrap();
        }
        let send = |room: &str, text: &str| {
            store
                .send_chat_with_deliveries(
                    &chat_fixture::channel_scope(store, room),
                    &SenderIdentity {
                        member_id: "human".into(),
                        nick: "Human".into(),
                    },
                    SendChatMessageRequest {
                        text: text.into(),
                        target_member_ids: vec!["agent".into()],
                        reply_to_message_id: None,
                        idempotency_key: None,
                    },
                    6,
                )
                .unwrap()
        };
        let first = send("first-room", "FIRST_RESTART_MARKER");
        let claimed = store
            .claim_chat_wake(
                &chat_fixture::channel_scope(store, "first-room"),
                &first.message.id,
                "agent",
                Some(1),
            )
            .unwrap()
            .unwrap();
        assert!(
            store
                .complete_chat_wake(
                    &chat_fixture::channel_scope(store, "first-room"),
                    &first.message.id,
                    "agent",
                    claimed.retry_token.as_deref().unwrap(),
                    WakeDeliveryState::Failed,
                    Some("known unsent")
                )
                .unwrap()
        );
        send("second-room", "SECOND_RESTART_MARKER");
        assert!(
            store
                .reconcile_chat_wake(
                    &chat_fixture::channel_scope(store, "first-room"),
                    &first.message.id,
                    "agent",
                    WakeDeliveryState::Pending,
                    Some("operator verified unsent")
                )
                .unwrap()
        );
        let unknown = send("blocked-room", "UNKNOWN_DO_NOT_REPLAY");
        store
            .claim_chat_wake(
                &chat_fixture::channel_scope(store, "blocked-room"),
                &unknown.message.id,
                "agent",
                Some(1),
            )
            .unwrap()
            .unwrap();
        send("blocked-room", "PENDING_BEHIND_UNKNOWN");
        let conn = rusqlite::Connection::open(pharos_chat::resolve_db_path(dir.path())).unwrap();
        conn.execute("UPDATE chat_wake_deliveries SET updated_at=CASE WHEN message_id=?1 THEN 100 ELSE 1 END", [first.message.id]).unwrap();
    }
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let service = Arc::new(ObservedSession {
        store: state.chat_store.as_ref().unwrap().clone(),
        resumed: AtomicBool::new(false),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: false,
        sent: AtomicBool::new(false),
        rebind_on_resume: false,
        scoped_resume_mutation: None,
        prompts: Mutex::new(vec![]),
    });
    state.sessions = service.clone();
    (dir, state, service)
}

async fn child_revive_guard(leave_parent: bool) {
    use pharos_chat::{ChatService, ConversationRef, MemberSessionTarget, SendChatMessageRequest};
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let channel = store
        .create_channel("Channel", &[], &["agent".into()], "create")
        .unwrap();
    let main = ConversationRef::channel(&channel.channel_id);
    let child = store
        .create_thread(&channel.channel_id, "Child", None, &[], "child")
        .unwrap();
    let child = ConversationRef::thread(&channel.channel_id, child.thread_id);
    store
        .bind_chat_member(
            &child,
            "agent",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "original-session".into(),
            },
        )
        .unwrap();
    let sent = ChatService::send_message(
        store.as_ref(),
        &child,
        &SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        },
        SendChatMessageRequest {
            text: "must not submit after await".into(),
            target_member_ids: vec!["agent".into()],
            reply_to_message_id: None,
            idempotency_key: None,
        },
    )
    .unwrap();
    let delivery = store
        .chat_deliveries(&child, Some(&sent.id))
        .unwrap()
        .remove(0);
    let service = Arc::new(ObservedSession {
        store: store.clone(),
        resumed: AtomicBool::new(false),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: false,
        sent: AtomicBool::new(false),
        rebind_on_resume: false,
        scoped_resume_mutation: Some((
            if leave_parent { main } else { child.clone() },
            leave_parent,
        )),
        prompts: Mutex::new(vec![]),
    });
    state.sessions = service.clone();
    let result = deliver_single_wake(&state, &delivery, false).await.unwrap();
    assert!(service.resumed.load(Ordering::SeqCst));
    assert!(!service.sent.load(Ordering::SeqCst));
    assert_eq!(result.state, WakeDeliveryState::Failed);
    assert_eq!(result.session_id, "original-session");
    let conn = rusqlite::Connection::open(pharos_chat::resolve_db_path(dir.path())).unwrap();
    assert_eq!(
        conn.query_row("SELECT count(*) FROM chat_member_tokens", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn parent_leave_during_child_revive_prevents_body_and_token() {
    child_revive_guard(true).await;
}

#[tokio::test]
async fn child_rebind_during_revive_prevents_body_and_token() {
    child_revive_guard(false).await;
}

#[tokio::test]
async fn child_delivery_captures_scope_and_uses_a_private_file_per_attempt() {
    use pharos_chat::{ChatService, ConversationRef, MemberSessionTarget, SendChatMessageRequest};
    use pharos_http::services::thread_delivery::wake_member_token_file_path;
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let channel = store
        .create_channel("Parent", &[], &["agent".into()], "parent")
        .unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Subject", None, &[], "child")
        .unwrap();
    let scope = ConversationRef::thread(&channel.channel_id, &child.thread_id);
    store
        .bind_chat_member(
            &scope,
            "agent",
            &MemberSessionTarget {
                host_id: "local".into(),
                provider: "test".into(),
                session_id: "same-session".into(),
            },
        )
        .unwrap();
    let service = Arc::new(ObservedSession {
        store: store.clone(),
        resumed: AtomicBool::new(false),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: false,
        sent: AtomicBool::new(false),
        rebind_on_resume: false,
        scoped_resume_mutation: None,
        prompts: Mutex::new(vec![]),
    });
    state.sessions = service.clone();
    let mut paths = vec![];
    for marker in ["CHILD_FIRST_MARKER", "CHILD_SECOND_MARKER"] {
        let message = store
            .send_message(
                &scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: marker.into(),
                    target_member_ids: vec!["agent".into()],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
        let row = store
            .chat_deliveries(&scope, Some(&message.id))
            .unwrap()
            .remove(0);
        let delivered = deliver_single_wake(&state, &row, false).await.unwrap();
        assert_eq!(delivered.state, WakeDeliveryState::Stored);
        assert_eq!(delivered.conversation, scope);
        let path = wake_member_token_file_path(dir.path(), &delivered);
        assert!(path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        paths.push(path);
    }
    assert_ne!(paths[0], paths[1]);
    let prompts = service.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    for (index, (session, prompt)) in prompts.iter().enumerate() {
        assert_eq!(session, "same-session");
        assert!(prompt.contains(&format!(
            "thread reply --channel '{}' --thread '{}'",
            channel.channel_id, child.thread_id
        )));
        assert!(prompt.contains(&format!("--token-file '{}'", paths[index].display())));
    }
}

#[tokio::test]
async fn missing_private_capability_transport_prevents_submission() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    chat_fixture::enroll_scenario(&store, "room", "agent", "Agent").unwrap();
    store
        .bind_chat_member(
            &chat_fixture::channel_scope(&store, "room"),
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: ("local").into(),
                provider: ("test").into(),
                session_id: ("session").into(),
            },
        )
        .unwrap();
    let sent = store
        .send_chat_with_deliveries(
            &chat_fixture::channel_scope(&store, "room"),
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "must wait for private transport".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            6,
        )
        .unwrap();
    let service = Arc::new(ObservedSession {
        store: store.clone(),
        resumed: AtomicBool::new(false),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: false,
        sent: AtomicBool::new(false),
        rebind_on_resume: false,
        scoped_resume_mutation: None,
        prompts: Mutex::new(vec![]),
    });
    state.sessions = service.clone();
    state.data_dir = None;
    let result = deliver_single_wake(&state, &sent.deliveries[0], false)
        .await
        .unwrap();
    assert_eq!(result.state, WakeDeliveryState::Failed);
    assert!(!service.sent.load(Ordering::SeqCst));
}

fn assert_replayed(state: &AppState, service: &ObservedSession) {
    let prompts = service.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        2,
        "one replay must drain both eligible messages"
    );
    assert_eq!(prompts[0].0, "eligible");
    assert_eq!(prompts[1].0, "eligible");
    assert!(prompts[0].1.contains("FIRST_RESTART_MARKER"));
    assert!(prompts[1].1.contains("SECOND_RESTART_MARKER"));
    let store = state.chat_store.as_ref().unwrap();
    for room in ["first-room", "second-room"] {
        assert_eq!(
            store
                .chat_deliveries(&chat_fixture::channel_scope(store, room), None)
                .unwrap()[0]
                .state,
            WakeDeliveryState::Stored
        );
    }
    let blocked = store
        .chat_deliveries(&chat_fixture::channel_scope(store, "blocked-room"), None)
        .unwrap();
    assert_eq!(
        blocked
            .iter()
            .filter(|d| d.state == WakeDeliveryState::Uncertain)
            .count(),
        1
    );
    assert_eq!(
        blocked
            .iter()
            .filter(|d| d.state == WakeDeliveryState::Pending)
            .count(),
        1
    );
}

#[tokio::test]
async fn one_replay_drains_reconciled_cross_group_fifo_without_a_future_event() {
    let (_dir, state, service) = restarted_fixture();
    replay_pending_wakes_for_session(&state, "eligible", None).await;
    replay_pending_wakes_for_session(&state, "blocked", None).await;
    assert_replayed(&state, &service);
}

#[tokio::test]
async fn startup_replays_pending_fifo_and_retains_unknown_and_its_later_work() {
    let (_dir, state, service) = restarted_fixture();
    let (stop, rx) = tokio::sync::watch::channel(false);
    let listener = spawn_event_driven_wake_replay(state.clone(), rx);
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let store = state.chat_store.as_ref().unwrap();
            if ["first-room", "second-room"].iter().all(|room| {
                store
                    .chat_deliveries(&chat_fixture::channel_scope(store, room), None)
                    .unwrap()[0]
                    .state
                    == WakeDeliveryState::Stored
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    let _ = stop.send(true);
    let _ = listener.await;
    assert!(
        result.is_ok(),
        "startup must drain eligible pending work without a new event"
    );
    assert_replayed(&state, &service);
}

fn host_scope_fixture(
    persistent_self: bool,
) -> (
    tempfile::TempDir,
    AppState,
    pharos_chat::WakeDeliveryRecord,
    Arc<ObservedSession>,
) {
    let root = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(root.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    chat_fixture::enroll_scenario(&store, "room", "human", "Human").unwrap();
    chat_fixture::enroll_scenario(&store, "room", "agent", "Agent").unwrap();
    let local = state.hosts.get_host("local").unwrap();
    assert_ne!(
        local.host_id, "local",
        "fixture must use a persistent owner ID"
    );
    let host = if persistent_self {
        local.host_id.clone()
    } else {
        let mut remote = local.clone();
        remote.host_id = "paired-other-owner".into();
        remote.is_this_host = false;
        state.hosts.upsert_host(remote);
        "paired-other-owner".into()
    };
    let scope = chat_fixture::channel_scope(&store, "room");
    store
        .bind_chat_member(
            &scope,
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: host,
                provider: "test".into(),
                session_id: "collision-session".into(),
            },
        )
        .unwrap();
    let sent = store
        .send_chat_with_deliveries(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "route only to the owning machine".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
            6,
        )
        .unwrap();
    let service = Arc::new(ObservedSession {
        store,
        resumed: AtomicBool::new(false),
        sent: AtomicBool::new(false),
        rebind_on_resume: false,
        scoped_resume_mutation: None,
        prompts: Mutex::new(vec![]),
        lookups: AtomicUsize::new(0),
        simulate_busy_local: !persistent_self,
    });
    state.sessions = service.clone();
    (
        root,
        state,
        sent.deliveries.into_iter().next().unwrap(),
        service,
    )
}

#[tokio::test]
async fn remote_wake_does_not_wait_on_or_read_a_colliding_local_session() {
    let (_root, state, delivery, service) = host_scope_fixture(false);
    let local_lock = state.session_dispatch_lock("collision-session");
    let _local_activity = local_lock.lock().await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        deliver_single_wake(&state, &delivery, false),
    )
    .await
    .expect("remote owner must not wait for an unrelated local Session lock")
    .expect("unsupported remote wake must produce an explicit receipt");
    assert_eq!(result.state, WakeDeliveryState::Failed);
    assert_eq!(result.error.as_deref(), Some("remote_owner_not_paired"));
    assert_eq!(service.lookups.load(Ordering::SeqCst), 0);
    assert!(!service.resumed.load(Ordering::SeqCst));
    assert!(!service.sent.load(Ordering::SeqCst));
}

#[tokio::test]
async fn persistent_local_machine_id_uses_the_existing_local_wake_path() {
    let (_root, state, delivery, service) = host_scope_fixture(true);
    let result = deliver_single_wake(&state, &delivery, false).await.unwrap();
    assert_eq!(
        result.state,
        WakeDeliveryState::Stored,
        "persistent self owner must not be classified as remote"
    );
    assert!(service.lookups.load(Ordering::SeqCst) > 0);
    assert!(service.resumed.load(Ordering::SeqCst));
    assert!(service.sent.load(Ordering::SeqCst));
}
