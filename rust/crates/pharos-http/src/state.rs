//! Shared Axum state: service trait objects + event bus.

use std::sync::Arc;

use pharos_chat::SqliteChatStore;
use pharos_session::SurfaceHub;

use crate::hosts::HostRegistry;
use crate::services::{
    ApprovalService, AttachmentService, EventBus, InMemoryApprovalService,
    InMemoryAttachmentService, InMemoryMemberSettingsService, InMemoryQuestionService,
    MemberSettingsService, QuestionService, SessionService,
};

/// Per-`session_id` async mutex registry serializing Thread wake deliveries,
/// approval/question replay, and `drain_session_queue` so two tasks never
/// race a session's head-of-line queue.
#[derive(Clone, Default)]
pub struct SessionDispatchLocks {
    locks: Arc<std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl SessionDispatchLocks {
    pub fn lock_for(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
}

/// Application state mounted on every API route.
#[derive(Clone)]
pub struct AppState {
    pub(crate) peer_chat: Arc<crate::peer_chat::PeerChatHub>,
    pub(crate) machine_mesh: Option<Arc<crate::machine_mesh::MachineMeshController>>,
    /// Stable routing object shared by already-created HTTP/worker state clones.
    pub(crate) remote_session_routes: Option<Arc<crate::services::RemoteSessionMergedService>>,
    pub sessions: Arc<dyn SessionService>,
    pub events: EventBus,
    /// Durable pending approvals snapshot (in-memory unless wired to a file).
    pub approvals: Arc<dyn ApprovalService>,
    /// Durable pending questions snapshot (separate store namespace from
    /// approvals so both families can be pending at once).
    pub questions: Arc<dyn QuestionService>,
    /// Durable per-member settings / avatars (in-memory unless file-backed).
    pub members: Arc<dyn MemberSettingsService>,
    /// Durable session attachments (in-memory unless file-backed).
    pub attachments: Arc<dyn AttachmentService>,
    /// Right-panel session-surface hub (projection + durable store + WS pumps).
    ///
    /// In-memory unless [`AppState::with_surfaces`] is given a hub with a
    /// [`pharos_session::SurfaceStore`]; the fake/test constructors keep an
    /// empty in-memory hub so every existing call site stays valid.
    pub surfaces: Arc<SurfaceHub>,
    /// Local + mesh host descriptors and 60s cached agent presence probes (P8).
    pub hosts: Arc<HostRegistry>,
    /// Durable SQLite chat store for transactional wake deliveries, bindings,
    /// programmatic anti-loop chains, SuperAgent config, and GitHub repos.
    pub chat_store: Option<Arc<pharos_chat::SqliteChatStore>>,
    /// Host data directory for out-of-band member capability token files (`0600`)
    /// and local reachable `public-base-url` discovery.
    pub data_dir: Option<std::path::PathBuf>,
    /// Per-session async dispatch lock shared across Thread wakes and session queue drain.
    pub session_dispatch_locks: SessionDispatchLocks,
    /// Hook callbacks must remain independent of a running turn's dispatch
    /// lock; an agent can synchronously report its state during that turn.
    pub session_hook_locks: SessionDispatchLocks,
    /// Canonical (conversation, member) identity guards. Hook callbacks acquire these
    /// without waiting for dispatch; binding mutations acquire dispatch first.
    pub chat_member_locks: SessionDispatchLocks,
}

impl AppState {
    /// Build state with the in-memory approval/store services (tests / fake server).
    pub fn new(
        chat_store: Arc<SqliteChatStore>,
        sessions: Arc<dyn SessionService>,
        events: EventBus,
    ) -> Self {
        Self::with_approvals(
            chat_store,
            sessions,
            events,
            Arc::new(InMemoryApprovalService::new()),
        )
    }

    /// Build state with an explicit approval service (e.g. `FileApprovalService`)
    /// and in-memory web-endpoint stores (members / attachments).
    pub fn with_approvals(
        chat_store: Arc<SqliteChatStore>,
        sessions: Arc<dyn SessionService>,
        events: EventBus,
        approvals: Arc<dyn ApprovalService>,
    ) -> Self {
        Self::with_extras(
            chat_store,
            sessions,
            events,
            approvals,
            Arc::new(InMemoryQuestionService::new()),
            Arc::new(InMemoryMemberSettingsService::new()),
            Arc::new(InMemoryAttachmentService::new()),
        )
    }

    /// Build state with every service supplied explicitly. `build_real_app_state`
    /// uses this to wire the file-backed stores under the Host data dir.
    #[allow(clippy::too_many_arguments)]
    pub fn with_extras(
        chat_store: Arc<SqliteChatStore>,
        sessions: Arc<dyn SessionService>,
        events: EventBus,
        approvals: Arc<dyn ApprovalService>,
        questions: Arc<dyn QuestionService>,
        members: Arc<dyn MemberSettingsService>,
        attachments: Arc<dyn AttachmentService>,
    ) -> Self {
        Self::with_surfaces(
            chat_store,
            sessions,
            events,
            approvals,
            questions,
            members,
            attachments,
            Arc::new(SurfaceHub::new()),
        )
    }

    /// Build state with every service supplied explicitly, including the
    /// right-panel [`SurfaceHub`] (durable store + WS broadcasts).
    #[allow(clippy::too_many_arguments)]
    pub fn with_surfaces(
        chat_store: Arc<SqliteChatStore>,
        sessions: Arc<dyn SessionService>,
        events: EventBus,
        approvals: Arc<dyn ApprovalService>,
        questions: Arc<dyn QuestionService>,
        members: Arc<dyn MemberSettingsService>,
        attachments: Arc<dyn AttachmentService>,
        surfaces: Arc<SurfaceHub>,
    ) -> Self {
        Self {
            peer_chat: Arc::new(crate::peer_chat::PeerChatHub::default()),
            machine_mesh: None,
            remote_session_routes: None,
            sessions,
            events,
            approvals,
            questions,
            members,
            attachments,
            surfaces,
            hosts: Arc::new(HostRegistry::with_local_host()),
            chat_store: Some(chat_store),
            data_dir: None,
            session_dispatch_locks: SessionDispatchLocks::default(),
            session_hook_locks: SessionDispatchLocks::default(),
            chat_member_locks: SessionDispatchLocks::default(),
        }
    }

    /// The daemon retains this controller so endpoints created after startup
    /// are closed by its ordinary shutdown path as well.
    pub fn machine_mesh_controller(
        &self,
    ) -> Option<Arc<crate::machine_mesh::MachineMeshController>> {
        self.machine_mesh.clone()
    }

    /// Acquire the per-`session_id` async dispatch lock.
    pub fn session_dispatch_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.session_dispatch_locks.lock_for(session_id)
    }

    pub fn chat_member_lock(
        &self,
        scope: &pharos_api::ConversationRef,
        member: &str,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let key = serde_json::to_string(&(scope.channel_id(), member)).expect("serialize identity");
        self.chat_member_locks.lock_for(&key)
    }
    pub async fn lock_chat_binding_mutation(
        &self,
        scope: &pharos_api::ConversationRef,
        member: &str,
        target: Option<&str>,
    ) -> Result<Vec<tokio::sync::OwnedMutexGuard<()>>, crate::error::ApiError> {
        use pharos_chat::ChatService;
        let store = crate::services::chat::store(self)?;
        let snapshots =
            || -> Result<Vec<pharos_chat::ChatMemberBindingRecord>, crate::error::ApiError> {
                let mut refs = vec![scope.clone()];
                if scope.thread_id().is_none() {
                    refs.extend(
                        store
                            .list_threads(scope.channel_id())
                            .map_err(crate::services::chat::map_chat_error)?
                            .into_iter()
                            .map(|t| {
                                pharos_api::ConversationRef::thread(t.channel_id, t.thread_id)
                            }),
                    );
                }
                refs.iter()
                    .map(|r| {
                        store
                            .chat_binding(r, member)
                            .map_err(crate::services::chat::map_chat_error)
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(|rows| rows.into_iter().flatten().collect())
            };
        loop {
            let before = snapshots()?;
            let mut sessions: Vec<_> = before.iter().map(|b| b.session_id.clone()).collect();
            if let Some(target) = target {
                sessions.push(target.into());
            }
            sessions.sort();
            sessions.dedup();
            let mut guards = Vec::new();
            for session in sessions {
                guards.push(self.session_dispatch_lock(&session).lock_owned().await);
            }
            guards.push(self.chat_member_lock(scope, member).lock_owned().await);
            if snapshots()? == before {
                return Ok(guards);
            }
        }
    }

    /// Replace the host registry (tests / mesh peer wiring).
    pub fn with_hosts(mut self, hosts: Arc<HostRegistry>) -> Self {
        self.hosts = hosts;
        self
    }

    /// Attach the host data directory (used for `0600` out-of-band member
    /// capability token files and local base URL discovery).
    pub fn with_data_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.data_dir = Some(dir.into());
        self
    }

    /// Attach the durable SQLite Thread store (used for transactional wake
    /// deliveries, anti-loop chains, SuperAgent config, and GitHub bindings).
    pub fn with_chat_store(mut self, store: Arc<pharos_chat::SqliteChatStore>) -> Self {
        self.chat_store = Some(store);
        self
    }

    /// Persist approval lifecycle events published on the WS bus.
    ///
    /// Adapters / session services announce `ApprovalRequired` / `ApprovalUpdated`
    /// / `ApprovalResolved` / `ApprovalWithdrawn` on [`EventBus`]; without this
    /// tap a page reload would lose the approval because the event stream only
    /// carries *future* events. Call once per process/state after construction.
    pub fn spawn_approval_tap(&self) -> tokio::task::JoinHandle<()> {
        let mut subscriber = self.events.subscribe();
        let approvals = Arc::clone(&self.approvals);
        let questions = Arc::clone(&self.questions);
        tokio::spawn(async move {
            loop {
                match subscriber.recv().await {
                    Ok(event) => {
                        if let Err(error) = approvals.apply_event(&event).await {
                            tracing::warn!(
                                ?error,
                                event = ?event,
                                "approval tap failed to persist approval event"
                            );
                        }
                        if let Err(error) = questions.apply_event(&event).await {
                            tracing::warn!(
                                ?error,
                                event = ?event,
                                "question tap failed to persist question event"
                            );
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            skipped,
                            "approval tap lagged; durable pending snapshot may be incomplete"
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}
