//! Real S2-backed Session service for `pharos-daemon`.
//!
//! Wraps [`pharos_session::AdapterSessionService`] over a `dyn SessionAdapter`:
//!
//! - **live mode** (`--session-adapter codex`): real vendor sessions; list,
//!   history, send, steer and approval resolution go through the adapter.
//! - **unconfigured mode** (default): no vendor process is spawned. Reads are
//!   empty / not-found, and every live action returns an explicit
//!   [`PharosApiError::OperationFailed`] — never a fabricated success.
//!
//! Goal/Todo progress reads come from the durable `pharos-goals` store under
//! the server data dir. Session events are forwarded to the WS [`EventBus`].

use super::map_session_error;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pharos_agent_session::SessionAdapter;
use pharos_api::{
    ApprovalRequest, CanonicalTurn, ClientEvent, HostInventorySnapshot, HostInventoryStatus,
    NativeQuestionRequest, PharosApiError, ProjectSummary, QuestionRequest, QuestionResponse,
    ResolveApprovalRequest, SendSessionMessageRequest, SessionLifecycleRequest,
    SessionLifecycleResponse as WireSessionLifecycleResponse, SessionProgress, SessionSummary,
    SteerSessionRequest,
};
use pharos_goals::GoalsStore;
use pharos_hitl::{
    QuestionProvider, QuestionnaireAnswer, StoredDecision, map_approval_inbound,
    map_approval_outbound, map_inbound, map_outbound,
};
use pharos_protocol::AdapterKind;
use pharos_protocol::session_surface::SurfaceAdapterKind;
use pharos_session::{
    AdapterSessionService, ArchivedFilter, EventSink, LifecycleStore,
    SessionService as CoreSessionService, SurfaceHub,
};

use super::session::{
    CreateSessionRequest, EnqueueSessionPromptRequest, PatchSessionQueueItemRequest,
    ProviderHookRequest, ProviderHookResponse, SessionCapabilities, SessionConfigPatch,
    SessionConfigView, SessionLifecycleResponse, SessionQueueItemView, SessionQueueListResponse,
    directory_unreadable_error, parse_provider_hook_event, standard_modes, unsupported_field,
    unsupported_operation,
};
use super::{EventBus, SessionService};

mod worktree;

/// Honest error message for live actions when no vendor adapter was configured.
pub const NO_ADAPTER_MESSAGE: &str =
    "no live session adapter configured; restart pharos serve with --session-adapter codex";

fn queue_receipt(store: &LifecycleStore, session: &str, request: &str) -> Result<pharos_api::NativeQueueReceipt, PharosApiError> {
    let receipt=store.native_queue_receipt(session,request).map_err(map_session_error)?
        .ok_or_else(||PharosApiError::SessionNotFound {id:session.into()})?;
    Ok(pharos_api::NativeQueueReceipt {session_id:receipt.session_id,request_id:receipt.request_id,state:if receipt.state=="queued" {"queued"} else {"unknown"}.into(),submission_id:receipt.submission_id})
}

/// Session service backed by the S2 adapter service (live) or by a durable
/// goals store only (unconfigured).
pub struct RealSessionService {
    /// `Some` only when a live vendor adapter was configured at startup.
    ///
    /// `AdapterSessionService` is already internally synchronized. An outer
    /// `Mutex` around the whole service would be held for the duration of
    /// `send_message` (up to the 180s turn wait) and would block the native
    /// question poller from draining mid-turn HITL frames.
    live: Option<Arc<AdapterSessionService>>,
    /// Goals store used for progress reads when there is no live service.
    goals: Option<Mutex<GoalsStore>>,
    agent_type: String,
    supported_agents: Vec<String>,
    unavailable_agents: Vec<String>,
    /// WS bus used to announce provider questions/permission prompts plus the
    /// resolved events (the durable approval tap subscribes to it).
    events: EventBus,
    /// Native frames awaiting a human answer, keyed by the canonical approval
    /// id so the answer route can deliver on the provider's real channel.
    native_pending: Mutex<HashMap<String, PendingNative>>,
    /// Approval ids already announced, so the poller never duplicates cards.
    native_seen: Mutex<HashSet<String>>,
    /// Retired ACP connections cannot reannounce buffered frames or regain a
    /// pending card when a failed native reply returns after the retirement poll.
    retired_native_connections: Mutex<HashSet<String>>,
    /// Public interaction IDs must not collide with durable records after a
    /// backend restart; provider RPC IDs remain unchanged for native replies.
    native_request_namespace: uuid::Uuid,
    /// Current permission mode per live session (`safe`/`yolo`), recorded from
    /// `start_session` and updated on a successful config PATCH. `SessionSummary`
    /// has no `mode` field, so this stays a side map and never changes the wire.
    modes: Mutex<HashMap<String, String>>,
    /// Right-panel surface hub (REPORT §9 Phase 3): adapter ingestion items are
    /// applied here on the provider poll tick. `None` when the web layer did not
    /// wire a hub (tests / --fake), in which case the surface routes 404
    /// honestly instead of inventing data.
    surfaces: Option<Arc<SurfaceHub>>,
    lifecycle: Option<Arc<LifecycleStore>>,
    client_update_enabled: std::sync::atomic::AtomicBool,
    /// Per-session async submission gate shared across normal `send_message`,
    /// `drain_session_queue`, and Thread direct deliveries (never held by
    /// `steer` or approval/question resolution).
    submission_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// One deferred provider interaction tracked for answer delivery.
struct PendingNative {
    native: NativeQuestionRequest,
    provider: QuestionProvider,
    family: PendingFamily,
}

/// The two independent interaction families (REPORT §4.1).
enum PendingFamily {
    Approval { request: ApprovalRequest },
    Question { request: QuestionRequest },
}

impl PendingFamily {
    fn id(&self) -> &str {
        match self {
            Self::Approval { request } => &request.approval_id,
            Self::Question { request } => &request.request_id,
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Approval { request } => format!("a:{}", request.approval_id),
            Self::Question { request } => format!("q:{}", request.request_id),
        }
    }
}

/// Normalize one adapter-native frame into the shared web contract.
fn map_native_frame(
    agent_type: &str,
    native: &NativeQuestionRequest,
) -> Option<(PendingFamily, QuestionProvider)> {
    let provider = QuestionProvider::from_adapter_label(agent_type)?;
    // dsh frames carry an event name + payload; the JSON-RPC/ACP providers use
    // method + params. Reconstruct the exact shape the mapper expects, and keep
    // the raw payload so dsh correlation (`eventId`/`clientId`) survives.
    let mut public_payload = native.payload.clone();
    if let Some(payload) = public_payload.as_object_mut() {
        payload.remove("_pharosExternalUrls");
        payload.remove("_pharosAcpConnectionId");
    }
    let message = if matches!(provider, QuestionProvider::Dsh) {
        serde_json::json!({
            "id": native.native_id,
            "event": native.method,
            "payload": public_payload,
            "clientId": native.payload.get("clientId").cloned(),
        })
    } else {
        serde_json::json!({
            "id": native.native_id,
            "method": native.method,
            "params": public_payload,
        })
    };
    let is_opencode_http = native
        .payload
        .get("_pharosTransport")
        .and_then(serde_json::Value::as_str)
        == Some("opencode-http");
    if let Some(mut mapped) = map_inbound(provider, &message, &native.session_id) {
        if is_opencode_http {
            mapped.request.native.provider = pharos_api::Provider::OpenCode;
            mapped.request.native.transport = pharos_api::Transport::HttpSse;
        }
        mapped.request.scope = native
            .payload
            .get("_pharosServerScope")
            .filter(|scope| !scope.is_null())
            .and_then(|scope| serde_json::from_value(scope.clone()).ok());
        return Some((
            PendingFamily::Question {
                request: mapped.request,
            },
            provider,
        ));
    }
    map_approval_inbound(provider, &message, &native.session_id).map(|mut request| {
        if is_opencode_http {
            request.native.provider = pharos_api::Provider::OpenCode;
            request.native.transport = pharos_api::Transport::HttpSse;
        }
        (PendingFamily::Approval { request }, provider)
    })
}

impl RealSessionService {
    /// Enable host-wide update admission only for the standalone Node runtime.
    pub(crate) fn enable_client_update_admission(&self) {
        #[cfg(unix)]
        if let Some(live) = &self.live {
            live.enable_client_update_admission();
        }
        #[cfg(unix)]
        self.client_update_enabled.store(true, std::sync::atomic::Ordering::Release);
    }

    /// The caller must hold the exclusive client-update lease while reading.
    pub(crate) fn client_update_blockers(&self) -> Result<usize, ()> {
        #[cfg(unix)]
        {
            if !self.client_update_enabled.load(std::sync::atomic::Ordering::Acquire) {
                return Err(());
            }
            let pending = self.native_pending.lock().map_err(|_| ())?.len();
            let count = match &self.live {
                Some(live) => live.client_update_blockers().map_err(|_| ())?,
                None => self.lifecycle.as_ref().ok_or(())?.client_update_blockers().map_err(|_| ())?,
            };
            return count.checked_add(pending).ok_or(());
        }
        #[cfg(not(unix))]
        Err(())
    }
    async fn dispatch_fenced_approval(
        &self,
        session_id: &str,
        id: &str,
        expected: &pharos_api::NativeRef,
        kind: &pharos_api::ApprovalKind,
        choices: Option<&[String]>,
        decision: StoredDecision,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        let pending = {
            let mut guard = self.native_pending.lock().map_err(|_| Self::lock_error())?;
            let entry = guard.get(id).ok_or_else(|| PharosApiError::Conflict {
                message: "native approval is no longer active".into(),
            })?;
            let matches = entry.native.session_id == session_id
                && matches!(&entry.family, PendingFamily::Approval { request } if &request.native == expected && &request.kind == kind && request.available_choices.as_deref() == choices);
            if !matches {
                return Err(PharosApiError::Conflict {
                    message: "native approval generation changed".into(),
                });
            }
            guard.remove(id).expect("entry checked while locked")
        };
        let PendingFamily::Approval { request } = &pending.family else {
            unreachable!()
        };
        let reply = if matches!(
            pending.provider,
            QuestionProvider::CursorAcp | QuestionProvider::Acp | QuestionProvider::AgyAcp
        ) && pending.native.method == "session/request_permission"
        {
            acp_permission_reply(&pending.native.payload, decision)?
        } else {
            map_approval_outbound(
                pending.provider,
                request
                    .native
                    .native_id
                    .as_ref()
                    .or(Some(&pending.native.native_id)),
                matches!(
                    decision,
                    StoredDecision::AllowedOnce
                        | StoredDecision::AllowedSession
                        | StoredDecision::AllowedAlways
                ),
                matches!(decision, StoredDecision::Cancelled),
            )
        };
        let delivery = self.respond_native(pending.native.clone(), reply).await?;
        if delivery == pharos_hitl::NativeDelivery::Acknowledged
            && let Some(decision) = decision.to_api()
        {
            self.events.publish(ClientEvent::ApprovalResolved {
                approval_id: id.to_owned(),
                decision,
            });
        }
        Ok(delivery)
    }
    async fn dispatch_fenced_question(
        &self,
        session_id: &str,
        id: &str,
        card: &super::question::QuestionView,
        response: &QuestionResponse,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        let pending = {
            let mut guard = self.native_pending.lock().map_err(|_| Self::lock_error())?;
            let entry = guard.get(id).ok_or_else(|| PharosApiError::Conflict {
                message: "native question is no longer active".into(),
            })?;
            let matches = entry.native.session_id == session_id
                && matches!(&entry.family, PendingFamily::Question { request } if request.native == card.native && request.questions == card.questions && request.scope == card.scope && request.intent == card.intent && request.title == card.title && request.is_blocking == card.is_blocking && request.timeout_ms == card.timeout_ms);
            if !matches {
                return Err(PharosApiError::Conflict {
                    message: "native question generation or content changed".into(),
                });
            }
            guard.remove(id).expect("entry checked while locked")
        };
        let PendingFamily::Question { request } = &pending.family else {
            unreachable!()
        };
        let reply = map_outbound(
            pending.provider,
            &request.native,
            &request.questions,
            &response.answers,
            response.outcome,
        );
        let delivery = self.respond_native(pending.native.clone(), reply).await?;
        if delivery == pharos_hitl::NativeDelivery::Acknowledged {
            self.events.publish(ClientEvent::QuestionResolved {
                request_id: id.to_owned(),
                outcome: response.outcome,
                answers: Vec::new(),
                notes: response.notes.clone(),
            });
        }
        Ok(delivery)
    }
    /// Unconfigured service: no vendor adapter, empty session list, explicit
    /// errors for live actions.
    pub fn unconfigured(goals: GoalsStore, _events: EventBus) -> Self {
        let supported = Vec::new();
        Self {
            live: None,
            goals: Some(Mutex::new(goals)),
            agent_type: "none".into(),
            unavailable_agents: known_agent_names(&supported),
            supported_agents: supported,
            events: EventBus::new(16),
            native_pending: Mutex::new(HashMap::new()),
            native_seen: Mutex::new(HashSet::new()),
            retired_native_connections: Mutex::new(HashSet::new()),
            native_request_namespace: uuid::Uuid::new_v4(),
            modes: Mutex::new(HashMap::new()),
            surfaces: None,
            lifecycle: None,
            client_update_enabled: std::sync::atomic::AtomicBool::new(false),
            submission_gates: Mutex::new(HashMap::new()),
        }
    }

    /// Live service over a vendor [`SessionAdapter`].
    pub fn with_live_adapter(
        adapter: Box<dyn SessionAdapter>,
        goals: GoalsStore,
        events: EventBus,
        agent_type: impl Into<String>,
    ) -> Self {
        Self::with_live_adapter_on_host(machine_id(), adapter, goals, events, agent_type)
    }

    /// Bind newly managed Sessions to the existing owning mesh device.
    pub fn with_live_adapter_on_host(
        owner_device_id: impl Into<String>,
        adapter: Box<dyn SessionAdapter>,
        goals: GoalsStore,
        events: EventBus,
        agent_type: impl Into<String>,
    ) -> Self {
        let agent_type = agent_type.into();
        let sink: Arc<dyn EventSink> = Arc::new(EventBusSink {
            bus: events.clone(),
        });
        let service =
            AdapterSessionService::new(adapter, goals, sink, owner_device_id, agent_type.clone());
        let lifecycle = Arc::clone(service.lifecycle_store());
        let supported_agents = vec![agent_type.clone()];
        Self {
            live: Some(Arc::new(service)),
            goals: None,
            agent_type,
            unavailable_agents: known_agent_names(&supported_agents),
            supported_agents,
            events,
            native_pending: Mutex::new(HashMap::new()),
            native_seen: Mutex::new(HashSet::new()),
            retired_native_connections: Mutex::new(HashSet::new()),
            native_request_namespace: uuid::Uuid::new_v4(),
            modes: Mutex::new(HashMap::new()),
            surfaces: None,
            lifecycle: Some(lifecycle),
            client_update_enabled: std::sync::atomic::AtomicBool::new(false),
            submission_gates: Mutex::new(HashMap::new()),
        }
    }

    fn submission_gate(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .submission_gates
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    async fn send_message_unlocked(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError> {
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .send_message(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    /// Attach the right-panel surface hub (builder form) so adapter ingestion
    /// reaches the projection/store (REPORT §9 Phase 2/3).
    pub fn attach_surface_hub(mut self, hub: Arc<SurfaceHub>) -> Self {
        self.surfaces = Some(hub);
        self
    }

    pub fn with_supported_agents(mut self, supported: Vec<String>) -> Self {
        self.unavailable_agents = known_agent_names(&supported);
        self.supported_agents = supported;
        self
    }

    pub fn with_lifecycle_store(mut self, store: Arc<LifecycleStore>) -> Self {
        self.lifecycle = Some(Arc::clone(&store));
        if let Some(live) = self.live.as_mut().and_then(Arc::get_mut) {
            live.set_lifecycle_store(store);
        }
        self
    }

    fn queue_store(&self) -> Result<&Arc<LifecycleStore>, PharosApiError> {
        self.live
            .as_ref()
            .map(|live| live.lifecycle_store())
            .or(self.lifecycle.as_ref())
            .ok_or_else(|| {
                unsupported_operation(
                    "queue",
                    "no lifecycle store is configured for queued prompts",
                )
            })
    }

    async fn ensure_session_known_or_discovered(
        &self,
        session_id: &str,
    ) -> Result<(), PharosApiError> {
        if self.get_session(session_id).await.is_ok() {
            return Ok(());
        }
        if let Ok(store) = self.queue_store() {
            if store
                .get_session_metadata(session_id)
                .map_err(|e| PharosApiError::OperationFailed {
                    message: e.to_string(),
                })?
                .is_some()
            {
                return Ok(());
            }
            if store
                .resolve_discovered_session(session_id)
                .map_err(map_session_error)?
                .is_some()
            {
                return Ok(());
            }
        }
        Err(PharosApiError::SessionNotFound {
            id: session_id.to_owned(),
        })
    }

    /// Right-panel capability-matrix adapter kind for the configured vendor
    /// adapter (`cursor` argv and `none` have no surface manifest).
    fn surface_adapter(&self) -> Option<SurfaceAdapterKind> {
        surface_adapter_for_agent(&self.agent_type)
    }

    /// Register a newly started live session with the surface hub (idempotent;
    /// a hub failure is logged and never faked).
    fn open_surface_session(&self, session_id: &str) {
        let adapter = if self.agent_type == "auto" {
            self.live
                .as_ref()
                .and_then(|service| service.get_session(session_id).ok())
                .and_then(|session| surface_adapter_for_agent(&session.agent_type))
        } else {
            self.surface_adapter()
        };
        let (Some(hub), Some(adapter)) = (self.surfaces.as_ref(), adapter) else {
            return;
        };
        if let Err(error) = hub.open_session(session_id, adapter) {
            tracing::warn!(?error, session_id, "surface hub could not open session");
        }
    }

    fn ingest_item_session_id(item: &pharos_api::SurfaceIngestItem) -> &str {
        match item {
            pharos_api::SurfaceIngestItem::Event(event) => &event.session_id,
            pharos_api::SurfaceIngestItem::TerminalOutput { session_id, .. }
            | pharos_api::SurfaceIngestItem::CommandOutput { session_id, .. }
            | pharos_api::SurfaceIngestItem::Artifact { session_id, .. } => session_id,
        }
    }

    /// Drain adapter right-panel ingestion items into the hub. Per-item failures
    /// are logged, never faked; the count of drained items is returned for tests.
    pub fn drain_surface_ingest(&self) -> Result<usize, PharosApiError> {
        let (Some(service), Some(hub)) = (self.live.as_ref(), self.surfaces.as_ref()) else {
            return Ok(0);
        };
        let items = service.take_surface_ingest().map_err(map_session_error)?;
        // Close the startup race where the 350ms poller drains initial items
        // after `AdapterSessionService::start_session` registers the session
        // but before `create_session` / `start_session` finishes `open_surface_session`.
        for item in &items {
            let sid = Self::ingest_item_session_id(item);
            if CoreSessionService::get_session(service.as_ref(), sid).is_ok() {
                self.open_surface_session(sid);
            }
        }
        let count = items.len();
        for result in hub.ingest(items) {
            if let Err(error) = result {
                tracing::warn!(?error, "surface ingest item rejected");
            }
        }
        Ok(count)
    }

    /// Configured vendor adapter label (`"none"` when unconfigured).
    pub fn agent_type(&self) -> &str {
        &self.agent_type
    }

    /// Start a live session. Exposed for composition and tests; the HTTP route
    /// `POST /api/v1/sessions` calls this through [`SessionService`].
    pub fn start_session(
        &self,
        workspace_path: &str,
        mode: Option<&str>,
    ) -> Result<SessionSummary, PharosApiError> {
        let Some(service) = self.live.as_ref() else {
            return Err(no_adapter_error());
        };
        let summary = service
            .start_session(workspace_path, mode)
            .map_err(map_session_error)?;
        // Record the requested mode (`safe` when none was given) so the config
        // view can report a real current mode without a SessionSummary change.
        self.record_mode(&summary.session_id, mode)?;
        self.open_surface_session(&summary.session_id);
        let _ = self.drain_surface_ingest();
        Ok(summary)
    }

    /// Record the mode a live session was started with.
    fn record_mode(&self, session_id: &str, mode: Option<&str>) -> Result<(), PharosApiError> {
        let stored = mode.unwrap_or("safe").to_owned();
        self.modes
            .lock()
            .map_err(|_| Self::lock_error())?
            .insert(session_id.to_owned(), stored);
        Ok(())
    }

    /// Mode recorded for a live session (`safe` when it was started without one).
    fn stored_mode(&self, session_id: &str) -> Result<String, PharosApiError> {
        Ok(self
            .modes
            .lock()
            .map_err(|_| Self::lock_error())?
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| "safe".to_owned()))
    }

    /// The config view for an existing live session: a real mode control plus
    /// read-only capabilities. The model is omitted because no adapter exposes
    /// a model list here — never invent one.
    async fn session_mode_config(
        &self,
        session_id: &str,
    ) -> Result<SessionConfigView, PharosApiError> {
        let sid_mode = session_id.to_owned();
        let readonly = !self
            .on_live(move |service| Ok(service.supports_mode_update_for_session(&sid_mode)))
            .await?;
        let sid_resume = session_id.to_owned();
        let revive = self
            .on_live(move |service| Ok(service.supports_resume_for_session(&sid_resume)))
            .await
            .unwrap_or(false);
        let sid_caps = session_id.to_owned();
        let lifecycle = self
            .on_live(move |service| Ok(service.lifecycle_capabilities_for_session(&sid_caps)))
            .await
            .unwrap_or_default();
        let sid_commands = session_id.to_owned();
        let native_commands = self.on_live(move |service| Ok(service.native_commands(&sid_commands))).await?;
        let sid_input = session_id.to_owned();
        let input_config = Some(
            match self
                .on_live(move |service| {
                    service
                        .session_input_config(&sid_input)
                        .map_err(map_session_error)
                })
                .await
            {
                Ok(Some(config)) => config,
                Ok(None) => pharos_protocol::session_config::SessionInputConfig::unavailable(
                    "notExposedByAdapter",
                ),
                Err(_) => pharos_protocol::session_config::SessionInputConfig::unavailable(
                    "providerCapabilityUnavailable",
                ),
            },
        );
        let input_writable = input_config
            .as_ref()
            .is_some_and(|c| c.model.writable || c.reasoning_effort.writable);
        let mut supported_fields = vec!["mode".to_owned()];
        if input_config.as_ref().is_some_and(|c| c.model.writable) {
            supported_fields.push("model".to_owned());
        }
        if input_config
            .as_ref()
            .is_some_and(|c| c.reasoning_effort.writable)
        {
            supported_fields.push("reasoningEffort".to_owned());
        }
        Ok(SessionConfigView {
            session_id: session_id.to_owned(),
            supported: true,
            supported_fields,
            model: None,
            mode: Some(self.stored_mode(session_id)?),
            models: Vec::new(),
            modes: standard_modes(),
            capabilities: SessionCapabilities {
                revive,
                lifecycle,
                commands: native_commands.is_some(),
                ..Default::default()
            },
            native_commands,
            readonly: readonly && !input_writable,
            input_config,
        })
    }

    fn lock_error() -> PharosApiError {
        PharosApiError::OperationFailed {
            message: "session service lock poisoned".into(),
        }
    }

    fn worker_panic(error: tokio::task::JoinError) -> PharosApiError {
        PharosApiError::OperationFailed {
            message: format!("session worker panicked: {error}"),
        }
    }

    /// Run live adapter I/O off the tokio worker.
    ///
    /// Live E2E (2026-11-12): `send_message` waited out the full turn on a
    /// `#[tokio::main]` worker. That starved the I/O reactor — `/health`
    /// accepted TCP but never responded — and the native-question poller
    /// (blocked on the old outer mutex) could not drain mid-turn HITL frames.
    async fn on_live<T, F>(&self, op: F) -> Result<T, PharosApiError>
    where
        T: Send + 'static,
        F: FnOnce(&AdapterSessionService) -> Result<T, PharosApiError> + Send + 'static,
    {
        let Some(service) = self.live.clone() else {
            return Err(no_adapter_error());
        };
        tokio::task::spawn_blocking(move || op(&service))
            .await
            .unwrap_or_else(|error| Err(Self::worker_panic(error)))
    }

    async fn respond_native(
        &self,
        native: NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        self.on_live(move |service| {
            service
                .respond_native_question_delivery(&native, reply)
                .map(|delivery| match delivery {
                    pharos_agent_session::NativeReplyDelivery::SentUnconfirmed => {
                        pharos_hitl::NativeDelivery::SentUnconfirmed
                    }
                    pharos_agent_session::NativeReplyDelivery::Acknowledged => {
                        pharos_hitl::NativeDelivery::Acknowledged
                    }
                })
                .map_err(map_session_error)
        })
        .await
    }

    /// Drain provider-native question/permission frames and announce each new
    /// one as `ApprovalRequired` on the WS bus. The approval tap persists them,
    /// so the web UI sees pending questions and can answer them.
    pub fn drain_native_questions(&self) -> Result<usize, PharosApiError> {
        // Right-panel ingestion rides the same provider poll tick (REPORT §9
        // Phase 3): terminal/artifact bytes and section events are drained even
        // when the provider has no HITL frames pending.
        if let Err(error) = self.drain_surface_ingest() {
            tracing::warn!(?error, "surface ingest drain failed");
        }
        let Some(service) = self.live.as_ref() else {
            return Ok(0);
        };
        let natives = service.take_native_questions().map_err(map_session_error)?;
        let withdrawn = service.take_withdrawn_native().map_err(map_session_error)?;
        // Retire old connections before announcing their replacements. The
        // native adapter also rejects stale replies at its write boundary.
        for native_id in withdrawn {
            self.withdraw_native_interaction(&native_id)?;
        }
        let progress_updates = service.take_progress_updates().map_err(map_session_error)?;
        for (session_id, progress) in progress_updates {
            service
                .set_progress(&session_id, &progress)
                .map_err(map_session_error)?;
        }
        let mut announced = 0;
        for native in natives {
            let agent_type = if self.agent_type == "auto" {
                native
                    .payload
                    .get("_pharosProviderKey")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        service
                            .get_session(&native.session_id)
                            .ok()
                            .map(|session| session.agent_type)
                            .or_else(|| {
                                self.lifecycle
                                    .as_ref()
                                    .and_then(|store| {
                                        store
                                            .get_session_metadata(&native.session_id)
                                            .ok()
                                            .flatten()
                                    })
                                    .map(|metadata| metadata.agent_type)
                            })
                    })
            } else {
                Some(self.agent_type.clone())
            };
            let Some((mut family, provider)) = agent_type
                .as_deref()
                .and_then(|agent| map_native_frame(agent, &native))
            else {
                continue;
            };
            // RPC IDs are scoped to their provider connection, not to the
            // durable approval/question store. A fresh service must never hide
            // a new request behind an old resolved record with the same ID.
            let connection_id = native
                .payload
                .get("_pharosAcpConnectionId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unscoped");
            // Hold through announcement so retirement cannot publish a
            // withdrawal before a delayed old ApprovalRequired event.
            let retired = self
                .retired_native_connections
                .lock()
                .map_err(|_| Self::lock_error())?;
            if retired.contains(connection_id) {
                continue;
            }
            let prefix = format!(
                "native:{}:{}:{}",
                self.native_request_namespace, native.session_id, connection_id
            );
            match &mut family {
                PendingFamily::Approval { request } => {
                    request.approval_id = format!("{prefix}:{}", request.approval_id);
                }
                PendingFamily::Question { request } => {
                    request.request_id = format!("{prefix}:{}", request.request_id);
                }
            }
            let mut key = family.key();
            {
                let mut seen = self.native_seen.lock().map_err(|_| Self::lock_error())?;
                if !seen.insert(key.clone()) {
                    if self
                        .native_pending
                        .lock()
                        .map_err(|_| Self::lock_error())?
                        .contains_key(family.id())
                    {
                        continue;
                    }
                    // JSON-RPC request IDs may restart from zero when a CLI
                    // reconnects. Give the new interaction a fresh durable ID.
                    let suffix = uuid::Uuid::new_v4();
                    match &mut family {
                        PendingFamily::Approval { request } => {
                            request.approval_id = format!("{}:{suffix}", request.approval_id)
                        }
                        PendingFamily::Question { request } => {
                            request.request_id = format!("{}:{suffix}", request.request_id)
                        }
                    }
                    key = family.key();
                    seen.insert(key);
                }
            }
            let event = match &family {
                PendingFamily::Approval { request } => ClientEvent::ApprovalRequired {
                    approval: request.clone(),
                },
                PendingFamily::Question { request } => ClientEvent::QuestionRequested {
                    request: request.clone(),
                },
            };
            let id = family.id().to_owned();
            self.native_pending
                .lock()
                .map_err(|_| Self::lock_error())?
                .insert(
                    id,
                    PendingNative {
                        native,
                        provider,
                        family,
                    },
                );
            self.events.publish(event);
            drop(retired);
            announced += 1;
        }
        Ok(announced)
    }

    /// A failed write may return after the poll retired its connection. Retry
    /// only live requests; withdrawing an in-flight card must not resurrect it.
    fn restore_native_pending(
        &self,
        id: &str,
        pending: PendingNative,
    ) -> Result<(), PharosApiError> {
        let retired = self
            .retired_native_connections
            .lock()
            .map_err(|_| Self::lock_error())?;
        if pending
            .native
            .payload
            .get("_pharosAcpConnectionId")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|id| retired.contains(id))
        {
            self.events.publish(match pending.family {
                PendingFamily::Approval { .. } => ClientEvent::ApprovalWithdrawn {
                    approval_id: id.to_owned(),
                },
                PendingFamily::Question { .. } => ClientEvent::QuestionExpired {
                    request_id: id.to_owned(),
                    reason: "the native connection was replaced".to_owned(),
                },
            });
        } else {
            self.native_pending
                .lock()
                .map_err(|_| Self::lock_error())?
                .insert(id.to_owned(), pending);
        }
        Ok(())
    }

    /// Remove withdrawn native interactions from the answerable set and tell the
    /// UI to hide them. Never synthesizes a resolution.
    fn withdraw_native_interaction(&self, native_id: &str) -> Result<(), PharosApiError> {
        // Same lock order as announcement/restoration: retirement then pending.
        let mut retired = self
            .retired_native_connections
            .lock()
            .map_err(|_| Self::lock_error())?;
        if native_id.starts_with("acp-connection:") {
            retired.insert(native_id.to_owned());
        }
        let removed: Vec<(String, PendingNative)> = {
            let mut pending = self.native_pending.lock().map_err(|_| Self::lock_error())?;
            let keys: Vec<String> = pending
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .native
                        .payload
                        .get("_pharosAcpConnectionId")
                        .and_then(serde_json::Value::as_str)
                        == Some(native_id)
                        || entry.native.native_id.as_str() == Some(native_id)
                        || entry
                            .native
                            .payload
                            .get("eventId")
                            .and_then(serde_json::Value::as_str)
                            == Some(native_id)
                })
                .map(|(id, _)| id.clone())
                .collect();
            keys.into_iter()
                .filter_map(|id| pending.remove(&id).map(|entry| (id, entry)))
                .collect()
        };
        drop(retired);
        for (id, entry) in removed {
            let event = match entry.family {
                PendingFamily::Approval { .. } => {
                    ClientEvent::ApprovalWithdrawn { approval_id: id }
                }
                PendingFamily::Question { .. } => ClientEvent::QuestionExpired {
                    request_id: id,
                    reason: "the Host cancelled the request".to_owned(),
                },
            };
            self.events.publish(event);
        }
        Ok(())
    }

    /// Background poller for deferred provider interactions. Returns `None`
    /// when no live adapter is configured.
    pub fn spawn_native_question_poller(
        self: &Arc<Self>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        self.live.as_ref()?;
        // `build_real_app_state` is also called from plain `#[test]` functions;
        // only start the poller when a Tokio runtime is actually available.
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let service = Arc::clone(self);
        Some(handle.spawn(async move {
            loop {
                let polled = tokio::task::spawn_blocking({
                    let service = Arc::clone(&service);
                    move || service.drain_native_questions()
                })
                .await;
                match polled {
                    Ok(Err(error)) => {
                        tracing::warn!(?error, "provider question poll failed")
                    }
                    Err(error) => {
                        tracing::warn!(?error, "provider question poll worker panicked")
                    }
                    Ok(Ok(_)) => {}
                }
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(350)) => {}
                }
            }
        }))
    }
}

#[async_trait]
impl SessionService for RealSessionService {
    async fn list_sessions_for_machine(
        &self,
        owner: &pharos_api::HostDescriptor,
        filter: ArchivedFilter,
    ) -> Result<Vec<SessionSummary>, PharosApiError> {
        if !owner.is_this_host {
            // The local adapter cannot supply an unconnected peer's inventory.
            return Ok(Vec::new());
        }
        let mut sessions = self.list_sessions_filtered(filter).await?;
        // This implementation only reads the local adapter/store. Historical
        // metadata may contain a hostname or a process-local alias; neither
        // overrides the persisted mesh owner established at startup.
        for session in &mut sessions {
            session.machine_id.clone_from(&owner.host_id);
        }
        Ok(sessions)
    }

    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, PharosApiError> {
        let Some(service) = self.live.clone() else {
            return Ok(Vec::new());
        };
        tokio::task::spawn_blocking(move || service.list_sessions().map_err(map_session_error))
            .await
            .unwrap_or_else(|error| Err(Self::worker_panic(error)))
    }

    async fn get_session(&self, session_id: &str) -> Result<SessionSummary, PharosApiError> {
        if self.live.is_none() {
            return Err(PharosApiError::SessionNotFound {
                id: session_id.to_string(),
            });
        }
        let session_id = session_id.to_owned();
        self.on_live(move |service| service.get_session(&session_id).map_err(map_session_error))
            .await
    }

    async fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, PharosApiError> {
        let result = if self.live.is_some() {
            let id = session_id.to_owned();
            self.on_live(move |service| service.list_history(&id).map_err(map_session_error))
                .await
        } else {
            Err(PharosApiError::SessionNotFound {
                id: session_id.to_owned(),
            })
        };
        match result {
            Err(error @ PharosApiError::SessionNotFound { .. }) => {
                let Ok(store) = self.queue_store() else {
                    return Err(error);
                };
                if store
                    .resolve_discovered_session(session_id)
                    .map_err(map_session_error)?
                    .is_some()
                {
                    // Native discovery is not a transcript reader. Do not
                    // attach/resume merely to satisfy a read, or fabricate an
                    // empty canonical history for a known native Session.
                    Err(unsupported_operation(
                        "history",
                        "native history is not imported into Pharos; only Pharos-managed turns are readable. Discovery alone does not establish whether the agent is connected",
                    ))
                } else {
                    Err(error)
                }
            }
            result => result,
        }
    }

    async fn history_page(&self, session_id: &str, cursor: Option<&str>, limit: usize) -> Result<pharos_api::SessionHistoryPage, PharosApiError> {
        use pharos_api::{SessionHistoryCapabilities, SessionHistoryPage};
        if !(1..=100).contains(&limit) || cursor.is_some_and(|c| c.is_empty() || c.len() > 4096) {
            return Err(PharosApiError::InvalidRequest { message: "invalid history page".into() });
        }
        let store = self.queue_store()?;
        if store.is_deleted(session_id).map_err(map_session_error)? {
            return Err(PharosApiError::SessionNotFound { id: session_id.into() });
        }
        use sha2::{Digest, Sha256};
        let binding_hash = hex::encode(Sha256::digest(session_id.as_bytes()));
        let bound_source = store.native_binding(session_id).map_err(map_session_error)?;
        // A discovered Session that adopted metadata without a binding still
        // reads through its discovered source; only a genuinely adopted
        // non-discovered Session needs the binding.
        if bound_source.is_none() && !session_id.starts_with("discovered:") && store.get_session_metadata(session_id).map_err(map_session_error)?.is_some() {
            let prefix = format!("m:{binding_hash}:");
            let before = cursor.map(|c| c.strip_prefix(&prefix).and_then(|s| s.parse::<i64>().ok())
                .filter(|n| *n > 0).ok_or_else(|| PharosApiError::InvalidRequest { message: "invalid history cursor".into() })).transpose()?;
            let (turns, next) = store.session_turns_page(session_id, before, limit).map_err(map_session_error)?;
            let send = self.live.as_ref().is_some_and(|live| live.owns_live_session(session_id));
            return Ok(SessionHistoryPage { turns, next_cursor: next.map(|n| format!("{prefix}{n}")), capabilities: SessionHistoryCapabilities { read_history: true, send_message: send } });
        }
        let (source, native) = if let Some(binding) = bound_source {
            // A bound Session keeps its source path, so a Claude binding stays
            // readable through the same Claude reader used for discovery.
            if binding.provider == "claude" {
                let prefix = format!("a:{binding_hash}:");
                let vendor_cursor = cursor.map(|c| c.strip_prefix(&prefix).filter(|s| !s.is_empty()).ok_or_else(|| PharosApiError::InvalidRequest { message: "invalid history cursor".into() })).transpose()?.map(str::to_owned);
                let session = session_id.to_owned();
                let (source, native, cwd) = (binding.source_path.clone(), binding.native_id.clone(), binding.cwd.clone());
                let (turns, next) = tokio::task::spawn_blocking(move || pharos_adapter_claude::history::page(std::path::Path::new(&source), &native, &cwd, &session, vendor_cursor.as_deref(), limit)).await.map_err(|_| unsupported_operation("history", "Claude history reader unavailable"))?.map_err(|reason| unsupported_operation("history", reason))?;
                return Ok(SessionHistoryPage { turns, next_cursor: next.map(|s| format!("{prefix}{s}")), capabilities: SessionHistoryCapabilities { read_history: true, send_message: false } });
            }
            if binding.provider != "codex" { return Err(unsupported_operation("history", "paged history unavailable")); }
            (binding.source_path, binding.native_id)
        } else {
            let record = store.resolve_discovered_session(session_id).map_err(map_session_error)?
                .ok_or_else(|| PharosApiError::SessionNotFound { id: session_id.into() })?;
            if record.machine_id != "local" { return Err(unsupported_operation("history", "paged history is unavailable for this source")); }
            if record.agent == "claude" {
                let prefix = format!("a:{binding_hash}:");
                let vendor_cursor = cursor.map(|c| c.strip_prefix(&prefix).filter(|s| !s.is_empty()).ok_or_else(|| PharosApiError::InvalidRequest { message: "invalid history cursor".into() })).transpose()?.map(str::to_owned);
                let session = session_id.to_owned();
                let (turns, next) = tokio::task::spawn_blocking(move || pharos_adapter_claude::history::page(std::path::Path::new(&record.source_path), &record.native_id, &record.cwd, &session, vendor_cursor.as_deref(), limit)).await.map_err(|_| unsupported_operation("history", "Claude history reader unavailable"))?.map_err(|reason| unsupported_operation("history", reason))?;
                return Ok(SessionHistoryPage { turns, next_cursor: next.map(|s| format!("{prefix}{s}")), capabilities: SessionHistoryCapabilities { read_history: true, send_message: false } });
            }
            if record.agent != "codex" { return Err(unsupported_operation("history", "paged history is unavailable for this source")); }
            (record.source_path, record.native_id)
        };
        let prefix = format!("c:{binding_hash}:");
        let vendor_cursor = cursor.map(|c| c.strip_prefix(&prefix).filter(|s| !s.is_empty()).ok_or_else(|| PharosApiError::InvalidRequest { message: "invalid history cursor".into() })).transpose()?.map(str::to_owned);
        let session = session_id.to_owned();
        let (turns, next) = tokio::task::spawn_blocking(move || pharos_codex_adapter::history::page(
            std::path::Path::new(&source), &native, &session, vendor_cursor.as_deref(), limit,
        )).await.map_err(|_| unsupported_operation("history", "Codex history reader unavailable"))?
            .map_err(|reason| unsupported_operation("history", reason))?;
        let send = self.live.as_ref().is_some_and(|live| live.owns_live_session(session_id));
        Ok(SessionHistoryPage { turns, next_cursor: next.map(|s| format!("{prefix}{s}")), capabilities: SessionHistoryCapabilities { read_history: true, send_message: send } })
    }

    async fn delivery_options(&self, session_id: &str) -> Result<pharos_api::SessionDeliveryOptions, PharosApiError> {
        let store = self.queue_store()?.clone();
        if store.is_deleted(session_id).map_err(map_session_error)? { return Err(PharosApiError::SessionNotFound {id:session_id.into()}); }
        let metadata = store.get_session_metadata(session_id).map_err(map_session_error)?;
        let discovered = store.resolve_discovered_session(session_id).map_err(map_session_error)?;
        let provider = metadata.as_ref().map(|m|m.agent_type.clone()).or_else(||discovered.as_ref().map(|d|d.agent.clone()))
            .ok_or_else(||PharosApiError::SessionNotFound {id:session_id.into()})?;
        if store.get(session_id).map_err(map_session_error)?.is_some_and(|r|r.archived || r.deleted) {
            return Ok(pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:"readOnly".into(),reason:Some("sessionArchived".into())});
        }
        if self.live.as_ref().is_some_and(|s|s.owns_live_session(session_id)) {
            return Ok(pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:"live".into(),reason:None});
        }
        // A discovered Session belongs to another process. Pharos never revives
        // it; the only delivery it can offer is Codex's official external queue,
        // and that delivery is not guaranteed to be processed.
        if session_id.starts_with("discovered:") {
            let codex = provider == "codex";
            let id = session_id.to_owned();
            let store_for_queue = store.clone();
            let queued = codex && tokio::task::spawn_blocking(move || {
                super::codex_external_queue::binding(&store_for_queue, &id)
                    .and_then(|binding| super::codex_external_queue::connect(&binding))
                    .is_ok()
            }).await.unwrap_or(false);
            return Ok(if queued {
                pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:"nativeQueue".into(),reason:Some("externalQueue".into())}
            } else {
                pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:"readOnly".into(),reason:Some("notOwned".into())}
            });
        }
        let can_recover = self.live.as_ref().is_some_and(|s| s.supports_source_bound());
        let id=session_id.to_owned();
        let outcome=tokio::task::spawn_blocking(move || {
            let binding=super::codex_external_queue::binding(&store,&id)?;
            if super::codex_external_queue::connect(&binding).is_ok() { return Ok::<&'static str, &'static str>("nativeQueue"); }
            if !can_recover { return Err("sourceRecoveryUnavailable"); }
            super::codex_external_queue::verify_dormant_source(&binding)?;
            Ok("dormant")
        }).await.unwrap_or(Err("daemonUnavailable"));
        match outcome {
            Ok(mode) => Ok(pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:mode.into(),reason:(mode == "dormant").then(||"requiresReadOnlyPolicyConsent".into())}),
            Err(reason) => Ok(pharos_api::SessionDeliveryOptions {session_id:session_id.into(),provider,mode:"readOnly".into(),reason:Some(reason.into())}),
        }
    }

    async fn native_queue_submit(&self, session_id: &str, request: pharos_api::NativeQueueRequest) -> Result<pharos_api::NativeQueueReceipt, PharosApiError> {
        if request.request_id.is_empty() || request.request_id.len()>128 || !request.request_id.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.')) || request.text.trim().is_empty() || request.text.len()>65536 {
            return Err(PharosApiError::InvalidRequest {message:"invalid queue request".into()});
        }
        let store=self.queue_store()?.clone();
        if store.is_deleted(session_id).map_err(map_session_error)? || store.get(session_id).map_err(map_session_error)?.is_some_and(|r|r.archived || r.deleted) {
            return Err(unsupported_operation("queue","session is archived or deleted"));
        }
        let id=session_id.to_owned();
        let live=self.live.clone();
        tokio::task::spawn_blocking(move || {
            #[cfg(unix)]
            let _activity=pharos_platform::ClientActivityLease::acquire().map_err(|_|unsupported_operation("queue","client maintenance in progress"))?;
            use sha2::{Digest,Sha256};
            let fingerprint=hex::encode(Sha256::digest(request.text.as_bytes()));
            if store.native_queue_receipt(&id,&request.request_id).map_err(map_session_error)?.is_some() {
                let binding=store.native_binding(&id).map_err(map_session_error)?.ok_or_else(||unsupported_operation("queue","source binding unavailable"))?;
                store.claim_native_queue(&id,&request.request_id,&fingerprint,&super::codex_external_queue::binding_hash(&binding)).map_err(map_session_error)?;
                return queue_receipt(&store,&id,&request.request_id);
            }
            let action=|| {
                if live.as_ref().is_some_and(|s|s.owns_live_session(&id)) { return Err(unsupported_operation("queue","session is owned by Pharos")); }
                if store.is_deleted(&id).map_err(map_session_error)? || store.get(&id).map_err(map_session_error)?.is_some_and(|r|r.archived || r.deleted) { return Err(unsupported_operation("queue","session is archived or deleted")); }
                let binding=super::codex_external_queue::binding(&store,&id).map_err(|r|unsupported_operation("queue",r))?;
                let mut rpc=super::codex_external_queue::connect(&binding).map_err(|r|unsupported_operation("queue",r))?;
                store.bind_native_session(&binding).map_err(map_session_error)?;
                let claimed=store.claim_native_queue(&id,&request.request_id,&fingerprint,&super::codex_external_queue::binding_hash(&binding)).map_err(map_session_error)?;
                if claimed {
                    let submission=super::codex_external_queue::submit(&mut rpc,&binding,&request.text,&request.request_id);
                    store.mark_native_queue(&id,&request.request_id,submission.as_deref()).map_err(map_session_error)?;
                }
                queue_receipt(&store,&id,&request.request_id)
            };
            if let Some(live)=live.as_ref() { live.with_native_delivery_gate(&id,action).map_err(map_session_error)? } else { action() }
        }).await.map_err(|_|unsupported_operation("queue","queue worker unavailable"))?
    }

    async fn native_queue_receipt(&self, session_id: &str, request_id: &str) -> Result<pharos_api::NativeQueueReceipt, PharosApiError> {
        if request_id.is_empty() || request_id.len()>128 || !request_id.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.')) { return Err(PharosApiError::InvalidRequest {message:"invalid queue request id".into()}); }
        let store=self.queue_store()?.clone();
        let current=queue_receipt(&store,session_id,request_id)?;
        if current.state=="queued" { return Ok(current); }
        let session=session_id.to_owned();let request=request_id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Ok(Some(binding))=store.native_binding(&session) {
                if let Ok(mut rpc)=super::codex_external_queue::connect(&binding) {
                    if let Some(submission)=super::codex_external_queue::find_queued(&mut rpc,&binding,&request) {
                        store.reconcile_native_queue(&session,&request,&submission).map_err(map_session_error)?;
                    }
                }
            }
            queue_receipt(&store,&session,&request)
        }).await.map_err(|_|unsupported_operation("queue","receipt lookup unavailable"))?
    }

    async fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError> {
        let gate = self.submission_gate(session_id);
        let _guard = gate.lock().await;
        self.send_message_unlocked(session_id, request).await
    }

    async fn send_live_message(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, PharosApiError> {
        let gate = self.submission_gate(session_id);
        let _guard = gate.lock().await;
        let id = session_id.to_owned();
        self.on_live(move |service| service.send_live_message(&id, request).map_err(map_session_error)).await
    }

    async fn send_source_bound_message(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, PharosApiError> {
        if request.request_id.as_ref().is_none_or(|id| id.is_empty() || id.len() > 128)
            || request.text.trim().is_empty() || request.text.len() > 65536 {
            return Err(PharosApiError::InvalidRequest { message:"invalid source-bound request".into() });
        }
        let gate = self.submission_gate(session_id);
        let _guard = gate.lock().await;
        let store = self.queue_store()?.clone();
        let id = session_id.to_owned();
        self.on_live(move |service| {
            let binding = super::codex_external_queue::binding(&store, &id).map_err(|r| unsupported_operation("send", r))?;
            super::codex_external_queue::verify_dormant_source(&binding).map_err(|r| unsupported_operation("send", r))?;
            service.send_source_bound_message(&id, request, &binding).map_err(map_session_error)
        }).await
    }
    async fn send_native_command(&self, session_id: &str, request: SendSessionMessageRequest) -> Result<CanonicalTurn, PharosApiError> {
        let gate = self.submission_gate(session_id);
        let _guard = gate.lock().await;
        let id = session_id.to_owned();
        self.on_live(move |service| service.send_native_command(&id, request).map_err(map_session_error)).await
    }

    async fn steer(
        &self,
        session_id: &str,
        request: SteerSessionRequest,
    ) -> Result<(), PharosApiError> {
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .steer(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    async fn hitl_capabilities(
        &self,
    ) -> Result<Vec<pharos_api::ProviderHitlCapabilities>, PharosApiError> {
        Ok(self
            .supported_agents
            .iter()
            .filter_map(|agent| pharos_api::hitl_capabilities_for(agent))
            .collect())
    }

    async fn resolve_approval(
        &self,
        session_id: &str,
        request: ResolveApprovalRequest,
    ) -> Result<(), PharosApiError> {
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .resolve_approval(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    async fn progress(&self, session_id: &str) -> Result<SessionProgress, PharosApiError> {
        if self.live.is_some() {
            let session_id = session_id.to_owned();
            return self
                .on_live(move |service| service.progress(&session_id).map_err(map_session_error))
                .await;
        }
        let Some(goals) = self.goals.as_ref() else {
            return Ok(SessionProgress {
                goal: None,
                todos: Vec::new(),
            });
        };
        let goals = goals.lock().map_err(|_| Self::lock_error())?;
        goals
            .progress(session_id)
            .map_err(|error| PharosApiError::OperationFailed {
                message: format!("goals store: {error}"),
            })
    }

    async fn list_projects(&self) -> Result<Vec<ProjectSummary>, PharosApiError> {
        // The daemon-owned project registry is not wired yet; report an empty
        // registry instead of inventing projects.
        Ok(Vec::new())
    }

    async fn inventory(&self) -> Result<HostInventorySnapshot, PharosApiError> {
        let sessions = self.list_sessions().await?;
        Ok(HostInventorySnapshot {
            sessions,
            status: HostInventoryStatus {
                supported_agents: self.supported_agents.clone(),
                unavailable_agents: self.unavailable_agents.clone(),
            },
        })
    }

    async fn list_sessions_filtered(
        &self,
        filter: ArchivedFilter,
    ) -> Result<Vec<SessionSummary>, PharosApiError> {
        if self.live.is_none() {
            return Ok(Vec::new());
        }
        self.on_live(move |service| {
            service
                .list_sessions_filtered(filter)
                .map_err(map_session_error)
        })
        .await
    }

    async fn create_session(
        &self,
        request: CreateSessionRequest,
    ) -> Result<SessionSummary, PharosApiError> {
        let has_target = request.target.is_some();
        let requested_provider = request.provider;
        let instance = request.provider_instance_id.clone();
        let model = request.model.clone();
        if instance.is_some()
            && requested_provider.is_some_and(|provider| {
                !matches!(provider, AdapterKind::Acp | AdapterKind::OpenCode)
            })
        {
            return Err(PharosApiError::InvalidRequest {
                message: "providerInstanceId requires provider acp or opencode".into(),
            });
        }
        let path = request.resolved_workspace_path()?;
        let worktree = match &request.target {
            Some(pharos_api::NewSessionTarget::Worktree { repo, path, base_branch, branch_name }) => {
                Some((repo.clone(), path.clone(), base_branch.clone(), branch_name.clone()))
            }
            _ => None,
        };
        if has_target && worktree.is_none() && !std::path::Path::new(&path).is_dir() {
            return Err(directory_unreadable_error(
                &path,
                "target directory does not exist or is not a directory",
            ));
        }
        let mode = request.resolved_mode();
        let started_mode = mode.clone().unwrap_or_else(|| "safe".to_owned());
        let summary = self
            .on_live(move |service| {
                if let Some((repo, target, base, branch)) = &worktree {
                    worktree::create(repo, target, base.as_deref(), branch.as_deref())?;
                }
                service
                    .start_session_with_options(
                        &path,
                        mode.as_deref(),
                        requested_provider,
                        instance.as_deref(),
                        model.as_deref(),
                    )
                    .map_err(|error| {
                        let error = map_session_error(error);
                        if worktree.is_some() {
                            PharosApiError::OperationFailed {
                                message: format!("session start failed; the newly created worktree remains at {path}: {error:?}"),
                            }
                        } else {
                            error
                        }
                    })
            })
            .await?;
        // Same side-map record as the inherent `start_session` path.
        self.modes
            .lock()
            .map_err(|_| Self::lock_error())?
            .insert(summary.session_id.clone(), started_mode);
        self.open_surface_session(&summary.session_id);
        let _ = self.drain_surface_ingest();
        Ok(summary)
    }

    async fn archive_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        if self.live.is_none() {
            return Err(PharosApiError::SessionNotFound {
                id: session_id.to_owned(),
            });
        }
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .archive_session(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    async fn restore_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        if self.live.is_none() {
            return Err(PharosApiError::SessionNotFound {
                id: session_id.to_owned(),
            });
        }
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .restore_session(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    async fn delete_session(
        &self,
        session_id: &str,
        request: SessionLifecycleRequest,
    ) -> Result<WireSessionLifecycleResponse, PharosApiError> {
        if self.live.is_none() {
            return Err(PharosApiError::SessionNotFound {
                id: session_id.to_owned(),
            });
        }
        let session_id = session_id.to_owned();
        self.on_live(move |service| {
            service
                .delete_session(&session_id, request)
                .map_err(map_session_error)
        })
        .await
    }

    async fn session_config(&self, session_id: &str) -> Result<SessionConfigView, PharosApiError> {
        match self.get_session(session_id).await {
            Ok(_) => self.session_mode_config(session_id).await,
            Err(error @ PharosApiError::SessionNotFound { .. }) => {
                let Ok(store) = self.queue_store() else {
                    return Err(error);
                };
                if store
                    .resolve_discovered_session(session_id)
                    .map_err(map_session_error)?
                    .is_none()
                {
                    return Err(error);
                }
                // Discovery supplies identity, not a fabricated current mode or
                // writable config. Report recovery capability without attaching.
                let mut view = SessionConfigView::unsupported(session_id);
                if self.live.is_some() {
                    let id = session_id.to_owned();
                    view.capabilities.revive = self
                        .on_live(move |service| {
                            service
                                .can_resume_discovered_session(&id)
                                .map_err(map_session_error)
                        })
                        .await?;
                }
                Ok(view)
            }
            Err(error) => Err(error),
        }
    }

    async fn update_session_config(
        &self,
        session_id: &str,
        patch: SessionConfigPatch,
    ) -> Result<SessionConfigView, PharosApiError> {
        let _ = self.get_session(session_id).await?;
        if let Err(message) = patch.validate() {
            return Err(PharosApiError::InvalidRequest { message });
        }
        if patch.model.is_some() || patch.reasoning_effort.is_some() {
            if patch.mode.is_some() {
                return Err(PharosApiError::InvalidRequest {
                    message: "update mode separately from model and reasoning effort".into(),
                });
            }
            let sid = session_id.to_owned();
            let model = patch.model;
            let effort = patch.reasoning_effort;
            self.on_live(move |service| {
                service
                    .set_session_input_config(&sid, model.as_deref(), effort.as_deref())
                    .map_err(|error| match error {
                        pharos_session::SessionError::UnsupportedOperation { message, .. } =>
                            unsupported_field(if model.is_some() { "model" } else { "reasoningEffort" }, message),
                        other => map_session_error(other),
                    })
            })
            .await?;
            return self.session_mode_config(session_id).await;
        }
        let Some(mode) = patch.mode.as_deref().map(str::trim) else {
            // `validate` rejects the empty patch above; keep the compiler honest.
            return Err(PharosApiError::InvalidRequest {
                message: "configuration patch must set at least one field".into(),
            });
        };
        let sid_mode = session_id.to_owned();
        if !self
            .on_live(move |service| Ok(service.supports_mode_update_for_session(&sid_mode)))
            .await?
        {
            return Err(unsupported_field(
                "mode",
                format!(
                    "the {} session adapter cannot change session mode mid-session",
                    self.agent_type
                ),
            ));
        }
        let applied = mode.to_owned();
        let target = session_id.to_owned();
        let requested = applied.clone();
        self.on_live(move |service| {
            service
                .set_session_mode(&target, &requested)
                .map_err(map_session_error)
        })
        .await?;
        // Only record after the adapter accepted the change: a failed write
        // must leave the reported mode untouched.
        self.modes
            .lock()
            .map_err(|_| Self::lock_error())?
            .insert(session_id.to_owned(), applied);
        self.session_mode_config(session_id).await
    }

    async fn stop_session(
        &self,
        session_id: &str,
    ) -> Result<SessionLifecycleResponse, PharosApiError> {
        let _ = self.get_session(session_id).await?;
        Err(unsupported_operation(
            "stop",
            format!(
                "the {} session adapter does not support stopping sessions",
                self.agent_type
            ),
        ))
    }

    async fn interrupt_request(&self, session_id: &str, request_id: &str, operation_id: &str) -> Result<serde_json::Value, PharosApiError> {
        let session = session_id.to_owned(); let request = request_id.to_owned(); let operation = operation_id.to_owned();
        self.on_live(move |service| {
            let receipt = service.durable_interrupt(&session, &request, &operation).map_err(map_session_error)?;
            interrupt_receipt_json(receipt)
        }).await
    }
    async fn interrupt_receipt(&self, session_id: &str, operation_id: &str) -> Result<serde_json::Value, PharosApiError> {
        let session=session_id.to_owned();let operation=operation_id.to_owned();
        self.on_live(move |service| {
            match service.durable_interrupt_receipt(&session,&operation).map_err(map_session_error)? {
                Some(r)=>interrupt_receipt_json(r),
                None=>serde_json::to_value(pharos_api::NodeInterruptReceipt {session_id:session,operation_id:operation,request_id:None,turn_id:None,state:pharos_api::NodeInterruptState::NotFound,terminal_status:None}).map_err(|_| PharosApiError::OperationFailed { message:"interrupt receipt encoding".into() }),
            }
        }).await
    }

    async fn request_receipt(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> Result<serde_json::Value, PharosApiError> {
        let session = session_id.to_owned();
        let request = request_id.to_owned();
        self.on_live(move |service| {
            let receipt = service.request_receipt(&session, &request).map_err(map_session_error)?;
            match receipt {
                Some((state, turn)) => Ok(serde_json::json!({"sessionId":session,"requestId":request,"state":state,"turn":turn})),
                None => Ok(serde_json::json!({"sessionId":session,"requestId":request,"state":"not_found","turn":null})),
            }
        }).await
    }

    async fn revive_session(
        &self,
        session_id: &str,
    ) -> Result<SessionLifecycleResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let target = session_id.to_owned();
        let summary = self
            .on_live(move |service| {
                service
                    .revive_existing_session(&target, None)
                    .map_err(map_session_error)
            })
            .await?;
        self.open_surface_session(&summary.session_id);
        let _ = self.drain_surface_ingest();
        Ok(SessionLifecycleResponse {
            ok: true,
            session_id: summary.session_id,
            status: "idle".to_string(),
        })
    }

    async fn send_message_with_attachments(
        &self,
        session_id: &str,
        _request: SendSessionMessageRequest,
        _attachment_ids: Vec<String>,
    ) -> Result<CanonicalTurn, PharosApiError> {
        let _ = self.get_session(session_id).await?;
        // No configured adapter can consume attachment bytes: report the
        // unsupported field instead of pretending the message was sent.
        Err(unsupported_field(
            "attachments",
            format!(
                "the {} session adapter cannot consume message attachments",
                self.agent_type
            ),
        ))
    }

    async fn resolve_approval_decision(
        &self,
        session_id: &str,
        approval_id: &str,
        decision: StoredDecision,
        _answers: Option<&[QuestionnaireAnswer]>,
    ) -> Result<(), PharosApiError> {
        if self.live.is_none() {
            return Err(no_adapter_error());
        }
        // A deferred provider interaction: map the human decision back into the
        // provider's native reply and write it on the real channel. No faked
        // delivery: a failed write fails this call (the router then reverts the
        // durable decision so the approval stays retryable).
        let pending = {
            let mut pending = self.native_pending.lock().map_err(|_| Self::lock_error())?;
            if pending
                .get(approval_id)
                .is_some_and(|entry| session_id.is_empty() || entry.native.session_id != session_id)
            {
                return Err(PharosApiError::Conflict {
                    message: "approval does not belong to the requested Session".into(),
                });
            }
            pending.remove(approval_id)
        };
        if let Some(pending) = pending {
            let PendingFamily::Approval { request } = &pending.family else {
                // Questions have their own endpoint and their own vocabulary.
                self.restore_native_pending(approval_id, pending)?;
                return Err(PharosApiError::InvalidRequest {
                    message: format!(
                        "{approval_id} is a question; use POST .../questions/{{requestId}}/resolve"
                    ),
                });
            };
            let reply = if matches!(
                pending.provider,
                QuestionProvider::CursorAcp | QuestionProvider::Acp | QuestionProvider::AgyAcp
            ) && pending.native.method == "session/request_permission"
            {
                match acp_permission_reply(&pending.native.payload, decision) {
                    Ok(reply) => reply,
                    Err(error) => {
                        self.restore_native_pending(approval_id, pending)?;
                        return Err(error);
                    }
                }
            } else {
                map_approval_outbound(
                    pending.provider,
                    request
                        .native
                        .native_id
                        .as_ref()
                        .or(Some(&pending.native.native_id)),
                    matches!(
                        decision,
                        StoredDecision::AllowedOnce
                            | StoredDecision::AllowedSession
                            | StoredDecision::AllowedAlways
                    ),
                    matches!(decision, StoredDecision::Cancelled),
                )
            };
            if let Err(error) = self.respond_native(pending.native.clone(), reply).await {
                // Keep it pending so a retry can still deliver.
                self.restore_native_pending(approval_id, pending)?;
                return Err(error);
            }
            if let Some(api_decision) = decision.to_api() {
                self.events.publish(ClientEvent::ApprovalResolved {
                    approval_id: approval_id.to_string(),
                    decision: api_decision,
                });
            }
            return Ok(());
        }
        match decision.to_api() {
            Some(decision) => {
                self.resolve_approval(
                    session_id,
                    ResolveApprovalRequest {
                        approval_id: approval_id.to_string(),
                        decision,
                    },
                )
                .await
            }
            None => Err(unsupported_operation(
                "cancel",
                format!(
                    "the {} session adapter cannot cancel in-flight turns",
                    self.agent_type
                ),
            )),
        }
    }

    async fn has_live_interaction(&self, interaction_id: &str) -> bool {
        if self.live.is_none() {
            return false;
        }
        let session_id = self.native_pending.lock().ok().and_then(|pending| {
            pending
                .get(interaction_id)
                .map(|entry| entry.native.session_id.clone())
        });
        let Some(session_id) = session_id else {
            return false;
        };
        self.live
            .as_ref()
            .is_some_and(|service| !service.is_adapter_disconnected(&session_id))
    }

    async fn question_external_url(
        &self,
        session_id: &str,
        request_id: &str,
        field_id: &str,
    ) -> Result<String, PharosApiError> {
        let pending = self.native_pending.lock().map_err(|_| Self::lock_error())?;
        let entry = pending
            .get(request_id)
            .ok_or_else(|| PharosApiError::Conflict {
                message: "question is no longer active".into(),
            })?;
        if entry.native.session_id != session_id
            || !matches!(entry.family, PendingFamily::Question { .. })
        {
            return Err(PharosApiError::Conflict {
                message: "question is no longer active".into(),
            });
        }
        let url = entry
            .native
            .payload
            .get("_pharosExternalUrls")
            .and_then(|urls| urls.get(field_id))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| PharosApiError::Conflict {
                message: "external question field not found".into(),
            })?
            .to_owned();
        drop(pending);
        if self
            .live
            .as_ref()
            .is_none_or(|service| service.is_adapter_disconnected(session_id))
        {
            return Err(PharosApiError::Conflict {
                message: "question is no longer active".into(),
            });
        }
        let parsed = reqwest::Url::parse(&url).map_err(|_| PharosApiError::InvalidRequest {
            message: "invalid external URL".into(),
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(PharosApiError::InvalidRequest {
                message: "external URL must use HTTP or HTTPS".into(),
            });
        }
        Ok(url)
    }

    async fn resolve_approval_with_native(
        &self,
        session_id: &str,
        approval_id: &str,
        native: &pharos_api::NativeRef,
        decision: StoredDecision,
        answers: Option<&[QuestionnaireAnswer]>,
    ) -> Result<(), PharosApiError> {
        // The in-process pending frame is always authoritative when present.
        if self
            .native_pending
            .lock()
            .map_err(|_| Self::lock_error())?
            .contains_key(approval_id)
        {
            return self
                .resolve_approval_decision(session_id, approval_id, decision, answers)
                .await;
        }
        if self.live.is_none() {
            return Err(no_adapter_error());
        }
        if native.provider == pharos_api::Provider::Legacy {
            return Err(PharosApiError::Conflict {
                message: format!(
                    "approval {approval_id} has no native correlation; a reply cannot be addressed"
                ),
            });
        }
        if native.transport == pharos_api::Transport::AcpStdio {
            return Err(PharosApiError::Conflict {
                message: format!(
                    "approval {approval_id} no longer has a live ACP request; reconnect and request approval again"
                ),
            });
        }
        let provider = QuestionProvider::from_adapter_label(&self.agent_type).ok_or_else(|| {
            PharosApiError::OperationFailed {
                message: format!("the {} session adapter has no HITL mapper", self.agent_type),
            }
        })?;
        let request = rebuild_native_request(session_id, native);
        let reply = map_approval_outbound(
            provider,
            (!request.native_id.is_null()).then_some(&request.native_id),
            matches!(
                decision,
                StoredDecision::AllowedOnce
                    | StoredDecision::AllowedSession
                    | StoredDecision::AllowedAlways
            ),
            matches!(decision, StoredDecision::Cancelled),
        );
        self.respond_native(request, reply).await?;
        if let Some(api_decision) = decision.to_api() {
            self.events.publish(ClientEvent::ApprovalResolved {
                approval_id: approval_id.to_string(),
                decision: api_decision,
            });
        }
        Ok(())
    }

    async fn resolve_approval_bound(
        &self,
        session_id: &str,
        approval_id: &str,
        native: &pharos_api::NativeRef,
        kind: &pharos_api::ApprovalKind,
        choices: Option<&[String]>,
        decision: StoredDecision,
        _answers: Option<&[QuestionnaireAnswer]>,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        self.dispatch_fenced_approval(session_id, approval_id, native, kind, choices, decision)
            .await
    }

    async fn resolve_question_with_native(
        &self,
        session_id: &str,
        request_id: &str,
        native: &pharos_api::NativeRef,
        questions: &[pharos_api::Question],
        response: &QuestionResponse,
    ) -> Result<(), PharosApiError> {
        if self
            .native_pending
            .lock()
            .map_err(|_| Self::lock_error())?
            .contains_key(request_id)
        {
            return self
                .resolve_question_answer(session_id, request_id, response)
                .await;
        }
        if self.live.is_none() {
            return Err(no_adapter_error());
        }
        if native.provider == pharos_api::Provider::Legacy {
            return Err(PharosApiError::Conflict {
                message: format!(
                    "question {request_id} has no native correlation; a reply cannot be addressed"
                ),
            });
        }
        let provider = QuestionProvider::from_adapter_label(&self.agent_type).ok_or_else(|| {
            PharosApiError::OperationFailed {
                message: format!("the {} session adapter has no HITL mapper", self.agent_type),
            }
        })?;
        let request = rebuild_native_request(session_id, native);
        let reply = map_outbound(
            provider,
            native,
            questions,
            &response.answers,
            response.outcome,
        );
        self.respond_native(request, reply).await?;
        self.events.publish(ClientEvent::QuestionResolved {
            request_id: request_id.to_string(),
            outcome: response.outcome,
            answers: Vec::new(),
            notes: response.notes.clone(),
        });
        Ok(())
    }

    async fn resolve_question_bound(
        &self,
        session_id: &str,
        request_id: &str,
        card: &super::question::QuestionView,
        response: &QuestionResponse,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        self.dispatch_fenced_question(session_id, request_id, card, response)
            .await
    }

    async fn resolve_question_answer(
        &self,
        session_id: &str,
        request_id: &str,
        response: &QuestionResponse,
    ) -> Result<(), PharosApiError> {
        if self.live.is_none() {
            return Err(no_adapter_error());
        }
        let pending = {
            let mut pending = self.native_pending.lock().map_err(|_| Self::lock_error())?;
            if pending
                .get(request_id)
                .is_some_and(|entry| session_id.is_empty() || entry.native.session_id != session_id)
            {
                return Err(PharosApiError::Conflict {
                    message: "question does not belong to the requested Session".into(),
                });
            }
            pending.remove(request_id)
        };
        let Some(pending) = pending else {
            // The durable record may survive a restart, but the provider request
            // is gone: never re-emit it. The record is marked unanswerable by the
            // question service; this call fails explicitly.
            return Err(PharosApiError::Conflict {
                message: format!(
                    "question {request_id} has no live provider request; retry is impossible"
                ),
            });
        };
        let PendingFamily::Question { request } = &pending.family else {
            self.restore_native_pending(request_id, pending)?;
            return Err(PharosApiError::InvalidRequest {
                message: format!("{request_id} is an approval; use POST .../approval"),
            });
        };
        let reply = map_outbound(
            pending.provider,
            &request.native,
            &request.questions,
            &response.answers,
            response.outcome,
        );
        if let Err(error) = self.respond_native(pending.native.clone(), reply).await {
            // Keep it pending so a retry can still deliver.
            self.restore_native_pending(request_id, pending)?;
            return Err(error);
        }
        self.events.publish(ClientEvent::QuestionResolved {
            request_id: request_id.to_string(),
            outcome: response.outcome,
            // The browser echo never carries a secret: the store only recorded a
            // redacted copy and this event is built from the caller's response.
            answers: Vec::new(),
            notes: response.notes.clone(),
        });
        Ok(())
    }

    async fn list_session_queue(
        &self,
        session_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let store = self.queue_store()?;
        let items = store
            .list_session_queue(session_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(queue_item_view)
            .collect();
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items,
        })
    }

    async fn enqueue_session_prompt(
        &self,
        session_id: &str,
        request: EnqueueSessionPromptRequest,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let store = self.queue_store()?;
        let _ = store
            .enqueue_session_prompt(session_id, &request.text)
            .map_err(map_session_error)?;
        let items = store
            .list_session_queue(session_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(queue_item_view)
            .collect();
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items,
        })
    }

    async fn update_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
        request: PatchSessionQueueItemRequest,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let store = self.queue_store()?;
        let updated = store
            .update_session_queue_item(
                session_id,
                item_id,
                request.text.as_deref(),
                request.action.as_deref(),
            )
            .map_err(map_session_error)?;
        let Some(records) = updated else {
            return Err(PharosApiError::SessionNotFound {
                id: item_id.to_owned(),
            });
        };
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items: records.into_iter().map(queue_item_view).collect(),
        })
    }

    async fn delete_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let store = self.queue_store()?;
        let deleted = store
            .delete_session_queue_item(session_id, item_id)
            .map_err(map_session_error)?;
        if !deleted {
            return Err(PharosApiError::SessionNotFound {
                id: item_id.to_owned(),
            });
        }
        let items = store
            .list_session_queue(session_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(queue_item_view)
            .collect();
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items,
        })
    }

    async fn drain_session_queue(
        &self,
        session_id: &str,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let gate = self.submission_gate(session_id);
        let _guard = gate.lock().await;
        let store = self.queue_store()?;
        if let Some(item) = store
            .claim_next_session_queue_item(session_id)
            .map_err(map_session_error)?
        {
            match self
                .send_message_unlocked(
                    session_id,
                    SendSessionMessageRequest {
                        text: item.text.clone(),
                        request_id: Some(item.request_id()),
                    },
                )
                .await
            {
                Ok(_) => {
                    if !store
                        .ack_session_queue_item(session_id, &item.item_id)
                        .map_err(map_session_error)?
                    {
                        return Err(PharosApiError::OperationFailed {
                            message: "queue item acknowledgement was not recorded".into(),
                        });
                    }
                }
                Err(err) => {
                    let pre_send = matches!(
                        err,
                        PharosApiError::SessionNotFound { .. }
                            | PharosApiError::InvalidRequest { .. }
                    );
                    if !store
                        .release_session_queue_item(session_id, &item.item_id, !pre_send)
                        .map_err(map_session_error)?
                    {
                        return Err(PharosApiError::OperationFailed {
                            message: "queue item failure state was not recorded".into(),
                        });
                    }
                    return Err(err);
                }
            }
        }
        let items = store
            .list_session_queue(session_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(queue_item_view)
            .collect();
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items,
        })
    }

    async fn reconcile_session_queue_item(
        &self,
        session_id: &str,
        item_id: &str,
        retry: bool,
    ) -> Result<SessionQueueListResponse, PharosApiError> {
        self.ensure_session_known_or_discovered(session_id).await?;
        let store = self.queue_store()?;
        if !store
            .reconcile_session_queue_item(session_id, item_id, retry)
            .map_err(map_session_error)?
        {
            return Err(PharosApiError::Conflict {
                message: "queue item is not awaiting reconciliation".into(),
            });
        }
        let items = store
            .list_session_queue(session_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(queue_item_view)
            .collect();
        Ok(SessionQueueListResponse {
            session_id: session_id.to_owned(),
            items,
        })
    }

    async fn record_provider_hook(
        &self,
        session_id: &str,
        request: ProviderHookRequest,
    ) -> Result<ProviderHookResponse, PharosApiError> {
        let status = parse_provider_hook_event(&request.event)?;
        let summary = if self.live.is_some() {
            let sid = session_id.to_owned();
            let provider = request.provider.clone();
            let note = request.note.clone();
            self.on_live(move |svc| {
                svc.record_provider_hook(&sid, provider.as_deref(), status, note.as_deref())
                    .map_err(map_session_error)
            })
            .await?
        } else {
            self.ensure_session_known_or_discovered(session_id).await?;
            let store = self.queue_store()?;
            let clean_note = request
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let now = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
            let summary = if let Some(meta) = store
                .get_session_metadata(session_id)
                .map_err(map_session_error)?
            {
                let agent_type = request
                    .provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or(meta.agent_type);
                SessionSummary {
                    session_id: session_id.to_owned(),
                    machine_id: if meta.host_id.trim().is_empty() {
                        machine_id()
                    } else {
                        meta.host_id
                    },
                    agent_type: agent_type.clone(),
                    workspace_path: meta.workspace_path,
                    title: if meta.title.trim().is_empty() {
                        format!("{agent_type} session")
                    } else {
                        meta.title
                    },
                    status,
                    latest_message_preview: clean_note,
                    updated_at: now,
                    avatar_seed: session_id.to_owned(),
                    archived: false,
                    archived_at: None,
                    inventory_stale: None,
                    connection_route: Some("local".into()),
                    provenance: None,
                    native_id: meta.native_id,
                    resume_command: None,
                    model: meta.model,
                    tokens_used: None,
                }
            } else {
                let discovered = store
                    .resolve_discovered_session(session_id)
                    .map_err(map_session_error)?
                    .ok_or_else(|| PharosApiError::SessionNotFound {
                        id: session_id.to_owned(),
                    })?;
                let agent_type = request
                    .provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or(discovered.agent);
                SessionSummary {
                    session_id: session_id.to_owned(),
                    machine_id: discovered.machine_id,
                    agent_type: agent_type.clone(),
                    workspace_path: discovered.cwd,
                    title: if discovered.title.trim().is_empty() {
                        format!("{agent_type} session")
                    } else {
                        discovered.title
                    },
                    status,
                    latest_message_preview: clean_note,
                    updated_at: now,
                    avatar_seed: session_id.to_owned(),
                    archived: false,
                    archived_at: None,
                    inventory_stale: None,
                    connection_route: Some("local".into()),
                    provenance: None,
                    native_id: Some(discovered.native_id),
                    resume_command: None,
                    model: discovered.model,
                    tokens_used: (discovered.tokens_used > 0).then_some(discovered.tokens_used),
                }
            };
            self.events.publish(ClientEvent::SessionUpdated {
                session: summary.clone(),
            });
            summary
        };
        Ok(ProviderHookResponse {
            session_id: session_id.to_owned(),
            provider: request
                .provider
                .or_else(|| Some(summary.agent_type.clone())),
            event: request.event,
            status,
            session: summary,
        })
    }
}

fn queue_item_view(record: pharos_session::SessionQueueRecord) -> SessionQueueItemView {
    SessionQueueItemView {
        item_id: record.item_id,
        session_id: record.session_id,
        text: record.text,
        position: record.position,
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
        state: record.state,
    }
}

/// Rebuild the adapter-facing native request from a durable [`pharos_api::NativeRef`].
///
/// The payload is the serialized ref (camelCase), so dsh can still read
/// `eventId`/`clientId`/`callId` and Codex/ACP get the JSON-RPC/ACP id. No
/// delivery is invented: this only runs when the provider request is believed
/// live and the dispatch still goes through the real adapter channel.
fn rebuild_native_request(
    session_id: &str,
    native: &pharos_api::NativeRef,
) -> NativeQuestionRequest {
    let native_id = native
        .native_id
        .clone()
        .or_else(|| native.event_id.clone().map(serde_json::Value::String))
        .or_else(|| native.call_id.clone().map(serde_json::Value::String))
        .unwrap_or(serde_json::Value::Null);
    NativeQuestionRequest {
        native_id,
        method: native.method.clone(),
        payload: serde_json::to_value(native).unwrap_or(serde_json::Value::Null),
        session_id: session_id.to_owned(),
    }
}

/// Bridge S2 events onto the S4 WS bus.
struct EventBusSink {
    bus: EventBus,
}

impl EventSink for EventBusSink {
    fn emit(&self, event: ClientEvent) {
        self.bus.publish(event);
    }
}

fn no_adapter_error() -> PharosApiError {
    PharosApiError::OperationFailed {
        message: NO_ADAPTER_MESSAGE.into(),
    }
}

/// ACP option IDs are agent-defined; never fabricate an ID from the decision.
fn acp_permission_reply(
    payload: &serde_json::Value,
    decision: StoredDecision,
) -> Result<serde_json::Value, PharosApiError> {
    use agent_client_protocol_schema::v1::{
        RequestPermissionOutcome, RequestPermissionResponse, SelectedPermissionOutcome,
    };
    if decision == StoredDecision::Cancelled {
        return serde_json::to_value(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ))
        .map_err(|error| PharosApiError::OperationFailed {
            message: format!("encode ACP permission reply: {error}"),
        });
    }
    let kind = match decision {
        StoredDecision::AllowedOnce => "allow_once",
        StoredDecision::AllowedAlways => "allow_always",
        StoredDecision::Rejected => "reject_once",
        StoredDecision::Skipped | StoredDecision::Cancelled | StoredDecision::AllowedSession => {
            return Err(PharosApiError::InvalidRequest {
                message: "unsupported ACP permission decision".into(),
            });
        }
    };
    let option = payload
        .get("options")
        .and_then(serde_json::Value::as_array)
        .and_then(|options| {
            options
                .iter()
                .find(|option| option.get("kind").and_then(serde_json::Value::as_str) == Some(kind))
        })
        .and_then(|option| option.get("optionId"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| PharosApiError::InvalidRequest {
            message: format!("ACP agent did not offer {kind}"),
        })?;
    serde_json::to_value(RequestPermissionResponse::new(
        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option.to_owned())),
    ))
    .map_err(|error| PharosApiError::OperationFailed {
        message: format!("encode ACP permission reply: {error}"),
    })
}

fn known_agent_names(supported: &[String]) -> Vec<String> {
    [
        AdapterKind::Codex,
        AdapterKind::Dsh,
        AdapterKind::Agy,
        AdapterKind::Cursor,
        AdapterKind::CursorAcp,
        AdapterKind::Acp,
        AdapterKind::Grokbot,
        AdapterKind::Claude,
        AdapterKind::OpenCode,
    ]
    .iter()
    .map(|kind| kind.as_str().to_string())
    .filter(|name| !supported.contains(name))
    .collect()
}

fn machine_id() -> String {
    std::env::var("PHAROS_MACHINE_ID")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "pharos-daemon-host".into())
}

/// Map the S2 service error surface onto the frozen HTTP contract errors.
/// Right-panel capability-matrix adapter kind for a configured agent label.
fn surface_adapter_for_agent(agent_type: &str) -> Option<SurfaceAdapterKind> {
    if agent_type.starts_with("opencode:") {
        return Some(SurfaceAdapterKind::OpenCode);
    }
    match agent_type {
        "codex" => Some(SurfaceAdapterKind::Codex),
        "dsh" => Some(SurfaceAdapterKind::Dsh),
        "cursor-acp" => Some(SurfaceAdapterKind::CursorAcp),
        "claude" => Some(SurfaceAdapterKind::Claude),
        "agy" => Some(SurfaceAdapterKind::Agy),
        "opencode" => Some(SurfaceAdapterKind::OpenCode),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use pharos_session::SessionError;
    use std::time::Duration;

    use pharos_agent_session::{
        AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
        StartedSession, StartedTurn, TurnOutcome, TurnStatus as AdapterTurnStatus,
    };
    use pharos_api::{
        AdapterManifest, QuestionAnswerDisposition, SendSessionMessageRequest, TurnStatus,
    };

    use super::*;

    #[test]
    fn opencode_http_interactions_record_the_real_transport() {
        let native = NativeQuestionRequest {
            native_id: serde_json::json!("q1"),
            method: "elicitation/create".into(),
            session_id: "s".into(),
            payload: serde_json::json!({"_pharosTransport":"opencode-http","mode":"form","requestedSchema":{"type":"object","properties":{"answer":{"type":"string"}}}}),
        };
        let (PendingFamily::Question { request }, _) =
            map_native_frame("opencode:one", &native).unwrap()
        else {
            panic!("question expected")
        };
        assert_eq!(request.native.provider, pharos_api::Provider::OpenCode);
        assert_eq!(request.native.transport, pharos_api::Transport::HttpSse);
    }

    #[test]
    fn external_url_is_not_embedded_in_durable_question() {
        let native = NativeQuestionRequest {
            native_id: serde_json::json!("q"),
            method: "elicitation/create".into(),
            session_id: "s".into(),
            payload: serde_json::json!({"_pharosTransport":"opencode-http","_pharosExternalUrls":{"auth":"https://example.test/?token=secret"},"mode":"form","requestedSchema":{"type":"object","properties":{"auth":{"type":"boolean","x-pharos-external":true,"const":true}}}}),
        };
        let (PendingFamily::Question { request }, _) =
            map_native_frame("opencode", &native).unwrap()
        else {
            panic!("question expected")
        };
        assert!(
            !serde_json::to_string(&request)
                .unwrap()
                .contains("example.test/?token=secret")
        );
        assert_eq!(request.questions[0].options.len(), 1);
    }

    #[test]
    fn acp_permission_uses_offered_ids_and_does_not_widen_decisions() {
        let payload = serde_json::json!({"options": [
            {"kind": "allow_once", "optionId": "provider-42"},
            {"kind": "reject_once", "optionId": "provider-deny"}
        ]});
        assert_eq!(
            acp_permission_reply(&payload, StoredDecision::AllowedOnce).unwrap(),
            serde_json::json!({"outcome": {"outcome": "selected", "optionId": "provider-42"}})
        );
        assert_eq!(
            acp_permission_reply(&payload, StoredDecision::Rejected).unwrap(),
            serde_json::json!({"outcome": {"outcome": "selected", "optionId": "provider-deny"}})
        );
        assert!(acp_permission_reply(&payload, StoredDecision::AllowedAlways).is_err());
        assert!(acp_permission_reply(&payload, StoredDecision::AllowedSession).is_err());
    }

    struct FakeAdapter;

    impl SessionAdapter for FakeAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Codex
        }

        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: "pharos.fake".into(),
                kind: AdapterKind::Codex,
                capabilities: vec!["session.list".into()],
            }
        }

        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "live-session-1".into(),
                vendor_thread_id: "vendor-thread-1".into(),
            })
        }

        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            Ok(StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-1".into(),
            })
        }

        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: Some("turn-1".into()),
                turn_status: Some(AdapterTurnStatus::Interrupted),
            })
        }

        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "PHAROS_FAKE_OK".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }

        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }

        fn close(&mut self) {}
    }

    fn goals(dir: &std::path::Path) -> GoalsStore {
        pharos_goals::open_goals_db(dir).unwrap()
    }

    #[tokio::test]
    async fn live_adapter_lists_history_sends_and_publishes() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let service = RealSessionService::with_live_adapter(
            Box::new(FakeAdapter),
            goals(dir.path()),
            events,
            "codex",
        );

        let summary = service
            .start_session("/tmp/pharos-ws", Some("yolo"))
            .unwrap();
        assert_eq!(summary.session_id, "live-session-1");
        assert_eq!(summary.agent_type, "codex");

        let sessions = service.list_sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            service
                .get_session("live-session-1")
                .await
                .unwrap()
                .session_id,
            "live-session-1"
        );
        assert!(
            service
                .list_history("live-session-1")
                .await
                .unwrap()
                .is_empty()
        );

        let turn = service
            .send_message(
                "live-session-1",
                SendSessionMessageRequest {
                    text: "hello".into(),
                    request_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(turn.status, TurnStatus::Completed);
        assert_eq!(turn.assistant_text, vec!["PHAROS_FAKE_OK".to_string()]);
        assert_eq!(
            service.list_history("live-session-1").await.unwrap().len(),
            1
        );

        let inventory = service.inventory().await.unwrap();
        assert_eq!(inventory.sessions.len(), 1);
        assert_eq!(inventory.status.supported_agents, vec!["codex".to_string()]);
        assert!(
            inventory
                .status
                .unavailable_agents
                .contains(&"dsh".to_string())
        );

        let mut saw_turn_completed = false;
        while let Ok(event) = subscriber.recv().await {
            if matches!(event, ClientEvent::TurnCompleted { .. }) {
                saw_turn_completed = true;
                break;
            }
        }
        assert!(saw_turn_completed, "turnCompleted must reach the WS bus");
    }

    /// Adapter that surfaces one Codex question frame mid-session and records
    /// the mapped reply, so the answer path can be asserted end-to-end without
    /// a live vendor process.
    struct QuestionAdapter {
        replies: Arc<Mutex<Vec<serde_json::Value>>>,
    }

    impl SessionAdapter for QuestionAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Codex
        }

        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: "pharos.fake-question".into(),
                kind: AdapterKind::Codex,
                capabilities: vec!["session.list".into()],
            }
        }

        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "live-session-1".into(),
                vendor_thread_id: "vendor-thread-1".into(),
            })
        }

        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            Ok(StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-1".into(),
            })
        }

        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            })
        }

        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "done".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }

        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }

        fn take_native_questions(&mut self) -> Vec<pharos_api::NativeQuestionRequest> {
            vec![pharos_api::NativeQuestionRequest {
                native_id: serde_json::json!("rpc-9"),
                method: "item/tool/requestUserInput".into(),
                payload: serde_json::json!({
                    "questions": [{
                        "id": "env",
                        "question": "Which env?",
                        "options": ["prod", "staging"]
                    }]
                }),
                session_id: "live-session-1".into(),
            }]
        }

        fn respond_native_question(
            &mut self,
            _request: &pharos_api::NativeQuestionRequest,
            reply: serde_json::Value,
        ) -> Result<(), AdapterError> {
            self.replies.lock().unwrap().push(reply);
            Ok(())
        }

        fn close(&mut self) {}
    }

    /// Adapter that advertises mid-session mode support and records every
    /// applied mode, so the live PATCH path is asserted end-to-end without a
    /// vendor process.
    struct ModeAdapter {
        set_modes: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl SessionAdapter for ModeAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Dsh
        }

        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: "pharos.fake-mode".into(),
                kind: AdapterKind::Dsh,
                capabilities: vec!["session.list".into()],
            }
        }

        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "live-session-1".into(),
                vendor_thread_id: "vendor-thread-1".into(),
            })
        }

        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            Ok(StartedTurn {
                session_id: session_id.to_owned(),
                turn_id: "turn-1".into(),
            })
        }

        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.to_owned(),
                turn_id: None,
                turn_status: None,
            })
        }

        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn_id.to_owned(),
                status: AdapterTurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "done".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }

        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }

        fn supports_mode_update(&self) -> bool {
            true
        }

        fn set_mode(&mut self, session_id: &str, mode: &str) -> Result<(), AdapterError> {
            self.set_modes
                .lock()
                .unwrap()
                .push((session_id.to_owned(), mode.to_owned()));
            Ok(())
        }

        fn close(&mut self) {}
    }

    #[tokio::test]
    async fn live_adapter_mode_config_is_supported_and_patchable() {
        use crate::services::session::SessionCapabilities;

        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let set_modes = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(ModeAdapter {
                set_modes: Arc::clone(&set_modes),
            }),
            goals(dir.path()),
            events,
            "dsh",
        );

        // create_session must record the requested mode on the side map.
        let summary = service
            .create_session(CreateSessionRequest {
                workspace_path: "/tmp/pharos-mode-ws".into(),
                mode: Some("yolo".into()),
                ..Default::default()
            })
            .await
            .expect("create");
        let session_id = summary.session_id;

        // Live, existing session: real mode control, current mode from start.
        let view = service.session_config(&session_id).await.expect("config");
        assert!(view.supported);
        assert_eq!(view.supported_fields, vec!["mode".to_string()]);
        assert_eq!(view.mode.as_deref(), Some("yolo"));
        assert!(view.model.is_none());
        assert!(view.models.is_empty());
        assert_eq!(view.modes, standard_modes());
        assert_eq!(view.capabilities, SessionCapabilities::default());
        assert!(!view.readonly);

        // PATCH mode applies on the adapter's real channel and is reflected.
        let view = service
            .update_session_config(
                &session_id,
                SessionConfigPatch {
                    model: None,
                    reasoning_effort: None,
                    mode: Some("safe".into()),
                },
            )
            .await
            .expect("patch mode");
        assert_eq!(
            set_modes.lock().unwrap().as_slice(),
            &[(session_id.clone(), "safe".to_string())]
        );
        assert_eq!(view.mode.as_deref(), Some("safe"));
        assert!(!view.readonly);
        assert_eq!(
            service
                .session_config(&session_id)
                .await
                .expect("config after patch")
                .mode
                .as_deref(),
            Some("safe")
        );

        // An invalid mode is rejected by validation before touching the adapter.
        let error = service
            .update_session_config(
                &session_id,
                SessionConfigPatch {
                    model: None,
                    reasoning_effort: None,
                    mode: Some("bogus".into()),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, PharosApiError::InvalidRequest { .. }));
        assert_eq!(set_modes.lock().unwrap().len(), 1);

        // The model still has no mid-session channel: honest unsupported field.
        let error = service
            .update_session_config(
                &session_id,
                SessionConfigPatch {
                    model: Some("gpt-5".into()),
                    reasoning_effort: None,
                    mode: None,
                },
            )
            .await
            .unwrap_err();
        match error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_FIELD_PREFIX),
                    "{message}"
                );
                assert!(message.contains("model"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }

        // Unknown session is still an honest 404, and an unconfigured service
        // keeps its honest 404 for config (no invented mode).
        assert!(matches!(
            service.session_config("missing").await.unwrap_err(),
            PharosApiError::SessionNotFound { .. }
        ));
        assert!(matches!(
            service
                .update_session_config(
                    "missing",
                    SessionConfigPatch {
                        model: None,
                        reasoning_effort: None,
                        mode: Some("safe".into()),
                    },
                )
                .await
                .unwrap_err(),
            PharosApiError::SessionNotFound { .. }
        ));
        let unconfigured = RealSessionService::unconfigured(goals(dir.path()), EventBus::new(8));
        assert!(matches!(
            unconfigured.session_config("missing").await.unwrap_err(),
            PharosApiError::SessionNotFound { .. }
        ));
    }

    /// ACP process request IDs restart at zero; durable permission identity must not.
    struct ReusedAcpPermissionAdapter(QuestionAdapter);
    impl SessionAdapter for ReusedAcpPermissionAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::CursorAcp
        }
        fn manifest(&self) -> AdapterManifest {
            self.0.manifest()
        }
        fn start_session(
            &mut self,
            r: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            self.0.start_session(r)
        }
        fn send_prompt(
            &mut self,
            s: &str,
            p: &str,
            m: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            self.0.send_prompt(s, p, m)
        }
        fn interrupt(&mut self, s: &str) -> Result<InterruptOutcome, AdapterError> {
            self.0.interrupt(s)
        }
        fn wait_turn(
            &mut self,
            s: &str,
            t: &str,
            d: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            self.0.wait_turn(s, t, d)
        }
        fn read_turns(&mut self, s: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            self.0.read_turns(s)
        }
        fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
            vec![NativeQuestionRequest {
                native_id: serde_json::json!(0),
                method: "session/request_permission".into(),
                session_id: "live-session-1".into(),
                payload: serde_json::json!({"sessionId":"live-session-1","toolCall":{"toolCallId":"owned-cli-read","title":"pharos thread recent","kind":"execute"},"options":[{"optionId":"allow-once","kind":"allow_once"},{"optionId":"reject-once","kind":"reject_once"}]}),
            }]
        }
        fn respond_native_question(
            &mut self,
            r: &NativeQuestionRequest,
            v: serde_json::Value,
        ) -> Result<(), AdapterError> {
            self.0
                .replies
                .lock()
                .unwrap()
                .push(serde_json::json!({"nativeId":r.native_id,"reply":v}));
            Ok(())
        }
        fn close(&mut self) {
            self.0.close()
        }
    }

    struct ReconnectingAcpPermissionAdapter {
        inner: ReusedAcpPermissionAdapter,
        generation: Arc<std::sync::atomic::AtomicUsize>,
        last_generation: usize,
        reply_gate: Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    }
    impl SessionAdapter for ReconnectingAcpPermissionAdapter {
        fn kind(&self) -> AdapterKind {
            self.inner.kind()
        }
        fn manifest(&self) -> AdapterManifest {
            self.inner.manifest()
        }
        fn start_session(
            &mut self,
            r: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            self.inner.start_session(r)
        }
        fn send_prompt(
            &mut self,
            s: &str,
            p: &str,
            m: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            self.inner.send_prompt(s, p, m)
        }
        fn interrupt(&mut self, s: &str) -> Result<InterruptOutcome, AdapterError> {
            self.inner.interrupt(s)
        }
        fn wait_turn(
            &mut self,
            s: &str,
            t: &str,
            d: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            self.inner.wait_turn(s, t, d)
        }
        fn read_turns(&mut self, s: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            self.inner.read_turns(s)
        }
        fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
            let mut frames = self.inner.take_native_questions();
            let generation = self.generation.load(std::sync::atomic::Ordering::SeqCst);
            for frame in &mut frames {
                frame.payload["_pharosAcpConnectionId"] =
                    serde_json::json!(format!("acp-connection:{generation}"));
            }
            if generation > 0 {
                // A batch captured just before reconnect may still contain an
                // old frame, even after retirement was drained by another poll.
                let mut buffered = frames[0].clone();
                buffered.payload["_pharosAcpConnectionId"] = serde_json::json!("acp-connection:0");
                frames.insert(0, buffered);
            }
            frames
        }
        fn take_withdrawn_native(&mut self) -> Vec<String> {
            let generation = self.generation.load(std::sync::atomic::Ordering::SeqCst);
            if generation == self.last_generation {
                return vec![];
            }
            let old = std::mem::replace(&mut self.last_generation, generation);
            vec![format!("acp-connection:{old}")]
        }
        fn respond_native_question(
            &mut self,
            r: &NativeQuestionRequest,
            v: serde_json::Value,
        ) -> Result<(), AdapterError> {
            if let Some((started, release)) = self.reply_gate.take() {
                started.notify_one();
                release.recv_timeout(Duration::from_secs(5)).unwrap();
                return Err(AdapterError::new("connection was replaced before reply"));
            }
            self.inner.respond_native_question(r, v)
        }
        fn close(&mut self) {
            self.inner.close()
        }
    }

    #[tokio::test]
    async fn native_approval_rejects_wrong_session_without_consuming_request() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(ReusedAcpPermissionAdapter(QuestionAdapter {
                replies: Arc::clone(&replies),
            })),
            goals(dir.path()),
            events,
            "cursor-acp",
        );
        service
            .start_session("/tmp/pharos-owned-approval-scope", Some("safe"))
            .unwrap();
        service.drain_native_questions().unwrap();
        let approval = loop {
            if let ClientEvent::ApprovalRequired { approval } = subscriber.recv().await.unwrap() {
                break approval;
            }
        };
        for wrong in ["", "other-session"] {
            assert!(
                service
                    .resolve_approval_decision(
                        wrong,
                        &approval.approval_id,
                        StoredDecision::AllowedOnce,
                        None
                    )
                    .await
                    .is_err(),
                "wrong Session answered a native approval"
            );
            assert!(
                service
                    .resolve_approval_with_native(
                        wrong,
                        &approval.approval_id,
                        &approval.native,
                        StoredDecision::AllowedOnce,
                        None
                    )
                    .await
                    .is_err()
            );
            assert!(replies.lock().unwrap().is_empty());
            assert!(
                service
                    .native_pending
                    .lock()
                    .unwrap()
                    .contains_key(&approval.approval_id)
            );
        }
        service
            .resolve_approval_decision(
                "live-session-1",
                &approval.approval_id,
                StoredDecision::AllowedOnce,
                None,
            )
            .await
            .unwrap();
        assert_eq!(replies.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn fenced_approval_rejects_same_id_changed_card_before_native_write() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(ReusedAcpPermissionAdapter(QuestionAdapter {
                replies: Arc::clone(&replies),
            })),
            goals(dir.path()),
            events,
            "cursor-acp",
        );
        service
            .start_session("/tmp/pharos-fenced-card", Some("safe"))
            .unwrap();
        service.drain_native_questions().unwrap();
        let card = loop {
            if let ClientEvent::ApprovalRequired { approval } = subscriber.recv().await.unwrap() {
                break approval;
            }
        };
        {
            let mut pending = service.native_pending.lock().unwrap();
            let entry = pending.get_mut(&card.approval_id).unwrap();
            let PendingFamily::Approval { request } = &mut entry.family else {
                panic!("wrong family")
            };
            request.available_choices = Some(vec!["rejected".into()]);
        }
        let result = service
            .resolve_approval_bound(
                "live-session-1",
                &card.approval_id,
                &card.native,
                &card.kind,
                card.available_choices.as_deref(),
                StoredDecision::AllowedOnce,
                None,
            )
            .await;
        assert!(matches!(result, Err(PharosApiError::Conflict { .. })));
        assert!(replies.lock().unwrap().is_empty());
        assert!(
            service
                .native_pending
                .lock()
                .unwrap()
                .contains_key(&card.approval_id)
        );
        service
            .native_pending
            .lock()
            .unwrap()
            .remove(&card.approval_id);
        assert!(
            service
                .resolve_approval_bound(
                    "live-session-1",
                    &card.approval_id,
                    &card.native,
                    &card.kind,
                    card.available_choices.as_deref(),
                    StoredDecision::AllowedOnce,
                    None
                )
                .await
                .is_err()
        );
        assert!(replies.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn native_question_rejects_wrong_session_without_consuming_request() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(QuestionAdapter {
                replies: Arc::clone(&replies),
            }),
            goals(dir.path()),
            events,
            "codex",
        );
        service
            .start_session("/tmp/pharos-owned-question-scope", Some("safe"))
            .unwrap();
        service.drain_native_questions().unwrap();
        let question = loop {
            if let ClientEvent::QuestionRequested { request } = subscriber.recv().await.unwrap() {
                break request;
            }
        };
        let response = QuestionResponse {
            request_id: question.request_id.clone(),
            outcome: pharos_hitl::QuestionAnswerDisposition::Cancelled,
            answers: Vec::new(),
            notes: None,
        };
        for wrong in ["", "other-session"] {
            assert!(
                service
                    .resolve_question_answer(wrong, &question.request_id, &response)
                    .await
                    .is_err(),
                "wrong Session answered a native question"
            );
            assert!(
                service
                    .resolve_question_with_native(
                        wrong,
                        &question.request_id,
                        &question.native,
                        &question.questions,
                        &response
                    )
                    .await
                    .is_err()
            );
            assert!(replies.lock().unwrap().is_empty());
            assert!(
                service
                    .native_pending
                    .lock()
                    .unwrap()
                    .contains_key(&question.request_id)
            );
        }
        service
            .resolve_question_answer("live-session-1", &question.request_id, &response)
            .await
            .unwrap();
        assert_eq!(replies.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn acp_reconnect_withdraws_unanswered_permission_and_announces_reused_rpc_id() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(32);
        let mut received = events.subscribe();
        let generation = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(ReconnectingAcpPermissionAdapter {
                inner: ReusedAcpPermissionAdapter(QuestionAdapter {
                    replies: Arc::clone(&replies),
                }),
                generation: Arc::clone(&generation),
                last_generation: 0,
                reply_gate: None,
            }),
            goals(dir.path()),
            events,
            "cursor-acp",
        );
        service
            .start_session("/tmp/pharos-owned-permission-reconnect", Some("safe"))
            .unwrap();
        assert_eq!(service.drain_native_questions().unwrap(), 1);
        let old = loop {
            if let ClientEvent::ApprovalRequired { approval } = received.recv().await.unwrap() {
                break approval;
            }
        };
        // Leave old permission unanswered while replacing only the native connection.
        generation.store(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            service.drain_native_questions().unwrap(),
            1,
            "new RPC0 was hidden by unanswered old RPC0"
        );
        let mut withdrawn = false;
        let mut new = None;
        while let Ok(Ok(event)) =
            tokio::time::timeout(Duration::from_millis(20), received.recv()).await
        {
            match event {
                ClientEvent::ApprovalWithdrawn { approval_id } => {
                    assert_eq!(approval_id, old.approval_id);
                    withdrawn = true;
                }
                ClientEvent::ApprovalRequired { approval } => new = Some(approval),
                _ => {}
            }
        }
        assert_eq!(
            service.drain_native_questions().unwrap(),
            0,
            "a delayed retired frame was reannounced on a later poll"
        );
        assert!(
            withdrawn,
            "old pending approval remains addressable after replacement"
        );
        let new = new.unwrap();
        assert_ne!(old.approval_id, new.approval_id);
        assert_eq!(new.native.native_id, Some(serde_json::json!(0)));
        assert!(
            !service
                .native_pending
                .lock()
                .unwrap()
                .contains_key(&old.approval_id)
        );
        assert!(
            service
                .resolve_approval_decision(
                    "live-session-1",
                    &old.approval_id,
                    pharos_hitl::StoredDecision::AllowedOnce,
                    None
                )
                .await
                .is_err()
        );
        assert!(
            replies.lock().unwrap().is_empty(),
            "old approval wrote to replacement connection"
        );
        service
            .resolve_approval_decision(
                "live-session-1",
                &new.approval_id,
                pharos_hitl::StoredDecision::AllowedOnce,
                None,
            )
            .await
            .unwrap();
        assert_eq!(replies.lock().unwrap().len(), 1);
        assert_eq!(replies.lock().unwrap()[0]["nativeId"], serde_json::json!(0));
    }

    #[tokio::test]
    async fn acp_failed_reply_cannot_restore_permission_after_connection_retirement() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(32);
        let mut received = events.subscribe();
        let generation = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replies = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, wait) = std::sync::mpsc::channel();
        let service = Arc::new(RealSessionService::with_live_adapter(
            Box::new(ReconnectingAcpPermissionAdapter {
                inner: ReusedAcpPermissionAdapter(QuestionAdapter {
                    replies: Arc::clone(&replies),
                }),
                generation: Arc::clone(&generation),
                last_generation: 0,
                reply_gate: Some((Arc::clone(&started), wait)),
            }),
            goals(dir.path()),
            events,
            "cursor-acp",
        ));
        service
            .start_session("/tmp/pharos-owned-retirement-race", Some("safe"))
            .unwrap();
        assert_eq!(service.drain_native_questions().unwrap(), 1);
        let old = loop {
            if let ClientEvent::ApprovalRequired { approval } = received.recv().await.unwrap() {
                break approval;
            }
        };
        let task = tokio::spawn({
            let service = Arc::clone(&service);
            let id = old.approval_id.clone();
            async move {
                service
                    .resolve_approval_decision(
                        "live-session-1",
                        &id,
                        pharos_hitl::StoredDecision::AllowedOnce,
                        None,
                    )
                    .await
            }
        });
        started.notified().await;
        // The response has removed old from native_pending and is blocked in
        // the adapter. Keep this current-thread runtime synchronous until the
        // retirement poll completes, so restoration must happen afterwards.
        assert!(
            !service
                .native_pending
                .lock()
                .unwrap()
                .contains_key(&old.approval_id)
        );
        generation.store(1, std::sync::atomic::Ordering::SeqCst);
        release.send(()).unwrap();
        service.drain_native_questions().unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(
            !service
                .native_pending
                .lock()
                .unwrap()
                .contains_key(&old.approval_id),
            "failed native reply restored an approval from a retired connection"
        );
        let mut old_withdrawn = false;
        let mut new = None;
        while let Ok(Ok(event)) =
            tokio::time::timeout(Duration::from_millis(20), received.recv()).await
        {
            match event {
                ClientEvent::ApprovalWithdrawn { approval_id }
                    if approval_id == old.approval_id =>
                {
                    old_withdrawn = true
                }
                ClientEvent::ApprovalRequired { approval } => new = Some(approval),
                _ => {}
            }
        }
        assert!(old_withdrawn, "in-flight old card was not withdrawn");
        let new = new.unwrap();
        assert_ne!(new.approval_id, old.approval_id);
        service
            .resolve_approval_decision(
                "live-session-1",
                &new.approval_id,
                pharos_hitl::StoredDecision::AllowedOnce,
                None,
            )
            .await
            .unwrap();
        assert_eq!(replies.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn acp_permission_reusing_rpc_id_after_backend_restart_stays_answerable() {
        use crate::services::{ApprovalService, FileApprovalService};
        let dir = tempfile::tempdir().unwrap();
        let approvals_path = dir.path().join("pending-approvals.json");
        let mut previous = None;
        for _generation in 0..2 {
            let events = EventBus::new(16);
            let mut received = events.subscribe();
            let replies = Arc::new(Mutex::new(Vec::new()));
            let service = RealSessionService::with_live_adapter(
                Box::new(ReusedAcpPermissionAdapter(QuestionAdapter {
                    replies: Arc::clone(&replies),
                })),
                goals(dir.path()),
                events,
                "cursor-acp",
            );
            service
                .start_session("/tmp/pharos-owned-permission-restart", Some("safe"))
                .unwrap();
            assert_eq!(service.drain_native_questions().unwrap(), 1);
            assert_eq!(
                service.drain_native_questions().unwrap(),
                0,
                "same live request must not duplicate"
            );
            let request = loop {
                if let ClientEvent::ApprovalRequired { approval } = received.recv().await.unwrap() {
                    break approval;
                }
            };
            let store = FileApprovalService::open(&approvals_path).unwrap();
            store.record(request.clone()).await.unwrap();
            let pending = store
                .list_pending(Some("live-session-1".into()))
                .await
                .unwrap();
            assert_eq!(
                pending.len(),
                1,
                "new ACP request was hidden behind the previous resolved approval"
            );
            assert_eq!(pending[0].native.native_id, Some(serde_json::json!(0)));
            if let Some(old) = previous {
                assert_ne!(
                    request.approval_id, old,
                    "durable ID must survive process-local RPC ID reuse"
                );
            }
            service
                .resolve_approval_decision(
                    "live-session-1",
                    &request.approval_id,
                    pharos_hitl::StoredDecision::AllowedOnce,
                    None,
                )
                .await
                .unwrap();
            store
                .resolve(
                    &request.approval_id,
                    pharos_api::ApprovalDecision::AllowedOnce,
                )
                .await
                .unwrap();
            assert_eq!(
                replies.lock().unwrap()[0]["nativeId"],
                serde_json::json!(0),
                "native reply still uses original typed RPC ID"
            );
            previous = Some(request.approval_id);
        }
    }

    #[tokio::test]
    async fn provider_question_is_announced_and_answered_on_the_real_channel() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(QuestionAdapter {
                replies: Arc::clone(&replies),
            }),
            goals(dir.path()),
            events,
            "codex",
        );
        service
            .start_session("/tmp/pharos-q", Some("safe"))
            .expect("start");

        let announced = service.drain_native_questions().expect("drain");
        assert_eq!(announced, 1);
        // start_session may publish SessionUpdated first; drain until the
        // question itself lands on the bus as `question.requested`.
        let question = loop {
            let event = subscriber.recv().await.expect("event");
            match event {
                ClientEvent::QuestionRequested { request } => break request,
                ClientEvent::SessionUpdated { .. } => continue,
                other => panic!("expected QuestionRequested, got {other:?}"),
            }
        };
        assert_ne!(question.request_id, "rpc-9");
        assert!(!question.request_id.is_empty());
        assert_eq!(question.native.native_id, Some(serde_json::json!("rpc-9")));
        assert_eq!(question.questions[0].prompt, "Which env?");
        assert_eq!(question.native.method, "item/tool/requestUserInput");

        service
            .resolve_question_answer(
                "live-session-1",
                &question.request_id,
                &QuestionResponse {
                    request_id: question.request_id.clone(),
                    outcome: QuestionAnswerDisposition::Answered,
                    answers: vec![QuestionnaireAnswer {
                        question_id: "env".into(),
                        selected: vec!["prod".into()],
                        text: None,
                    }],
                    notes: None,
                },
            )
            .await
            .expect("answer delivered");
        {
            let recorded = replies.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0]["id"], "rpc-9");
            assert_eq!(
                recorded[0]["result"]["answers"]["env"]["answers"][0],
                "prod"
            );
        }
        // A replayed answer has no pending frame left: it fails explicitly
        // instead of re-sending a duplicate native reply.
        let second = service
            .resolve_question_answer(
                "live-session-1",
                &question.request_id,
                &QuestionResponse {
                    request_id: question.request_id.clone(),
                    outcome: QuestionAnswerDisposition::Cancelled,
                    answers: Vec::new(),
                    notes: None,
                },
            )
            .await;
        assert!(second.is_err());
        assert_eq!(replies.lock().unwrap().len(), 1);
    }

    /// Restart-style retry: the durable `NativeRef` (not the in-process pending
    /// map) is enough to address the provider's real reply channel.
    #[tokio::test]
    async fn durable_native_ref_retries_question_reply_after_pending_map_loss() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let mut subscriber = events.subscribe();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let service = RealSessionService::with_live_adapter(
            Box::new(QuestionAdapter {
                replies: Arc::clone(&replies),
            }),
            goals(dir.path()),
            events,
            "codex",
        );
        service
            .start_session("/tmp/pharos-retry", Some("safe"))
            .expect("start");
        service.drain_native_questions().expect("drain");
        let question = loop {
            match subscriber.recv().await.expect("event") {
                ClientEvent::QuestionRequested { request } => break request,
                ClientEvent::SessionUpdated { .. } => continue,
                other => panic!("expected QuestionRequested, got {other:?}"),
            }
        };
        // Simulate a process restart: no in-process pending frame remains.
        service
            .native_pending
            .lock()
            .unwrap()
            .remove(&question.request_id);
        service
            .resolve_question_with_native(
                "live-session-1",
                &question.request_id,
                &question.native,
                &question.questions,
                &QuestionResponse {
                    request_id: question.request_id.clone(),
                    outcome: QuestionAnswerDisposition::Answered,
                    answers: vec![QuestionnaireAnswer {
                        question_id: "env".into(),
                        selected: vec!["prod".into()],
                        text: None,
                    }],
                    notes: None,
                },
            )
            .await
            .expect("native retry delivered");
        let recorded = replies.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0]["id"], "rpc-9");
        assert_eq!(
            recorded[0]["result"]["answers"]["env"]["answers"][0],
            "prod"
        );
    }

    #[tokio::test]
    async fn adopted_discovered_history_never_silently_becomes_empty_sql_history() {
        let dir=tempfile::tempdir().unwrap();
        let store=Arc::new(LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap());
        let id="discovered:codex:local:fixture";
        store.upsert_session_metadata(&pharos_session::SessionMetadataRecord {session_id:id.into(),host_id:"owner".into(),agent_type:"codex".into(),workspace_path:"/tmp".into(),native_id:Some("fixture".into()),mode:None,model:None,title:"fixture".into(),created_at_ms:1,updated_at_ms:1}).unwrap();
        let service=RealSessionService::unconfigured(goals(dir.path()),EventBus::new(8)).with_lifecycle_store(store);
        // Adoption metadata alone must never turn into an empty SQL page: the
        // requested source is gone, so the read fails instead of inventing one.
        let error=service.history_page(id,None,30).await.unwrap_err();
        assert!(matches!(error,PharosApiError::SessionNotFound{..} | PharosApiError::OperationFailed{..}), "unexpected: {error:?}");
    }

    #[tokio::test]
    async fn history_page_managed_cursor_is_bounded_and_session_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap());
        for id in ["one", "two"] {
            store.upsert_session_metadata(&pharos_session::SessionMetadataRecord {
                session_id:id.into(), host_id:"owner".into(), agent_type:"codex".into(), workspace_path:"/tmp".into(),
                native_id:None, mode:None, model:None, title:"fixture".into(), created_at_ms:1, updated_at_ms:1,
            }).unwrap();
        }
        for n in 1..=3 {
            store.append_session_turn(&CanonicalTurn { turn_id:format!("turn-{n}"),session_id:"one".into(),turn_number:n,
                status:pharos_api::TurnStatus::Completed,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![] }).unwrap();
        }
        let service = RealSessionService::unconfigured(goals(dir.path()), EventBus::new(8)).with_lifecycle_store(store);
        let page = service.history_page("one",None,2).await.unwrap();
        assert_eq!(page.turns.iter().map(|t| t.turn_number).collect::<Vec<_>>(), [2,3]);
        assert!(page.capabilities.read_history);
        assert!(!page.capabilities.send_message);
        let cursor = page.next_cursor.unwrap();
        assert!(matches!(service.history_page("two",Some(&cursor),2).await, Err(PharosApiError::InvalidRequest{..})));
        let older = service.history_page("one",Some(&cursor),2).await.unwrap();
        assert_eq!(older.turns[0].turn_number,1);
        assert!(older.next_cursor.is_none());
    }

    #[tokio::test]
    async fn discovered_history_reports_capability_without_claiming_connection_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap());
        store.upsert_discovered_session(&pharos_session::lifecycle_store::DiscoveredSessionRecord {
            agent: "codex".into(), machine_id: "local".into(), native_id: "fixture".into(),
            cwd: "/fixture".into(), title: "fixture".into(), model: None,
            updated_at: "2026-01-01T00:00:00Z".into(), source_path: "/fixture".into(),
            size: 0, mtime: 0, parse_offset: 0, tokens_used: 0,
            resume_command: None, resume_command_known: true,
        }).unwrap();
        let service = RealSessionService::unconfigured(goals(dir.path()), EventBus::new(8))
            .with_lifecycle_store(store);
        let error = service.list_history("discovered:codex:local:fixture").await.unwrap_err();
        match error {
            PharosApiError::OperationFailed { message } => {
                assert!(message.contains("native history is not imported"));
                assert!(message.contains("does not establish whether the agent is connected"));
            }
            other => panic!("expected explicit unsupported history, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn unconfigured_reports_not_found_and_explicit_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let service = RealSessionService::unconfigured(goals(dir.path()), EventBus::new(8));
        assert!(service.list_sessions().await.unwrap().is_empty());
        assert!(matches!(
            service.get_session("missing").await.unwrap_err(),
            PharosApiError::SessionNotFound { .. }
        ));
        assert!(matches!(
            service.list_history("missing").await.unwrap_err(),
            PharosApiError::SessionNotFound { .. }
        ));
        let send_error = service
            .send_message(
                "missing",
                SendSessionMessageRequest {
                    text: "hi".into(),
                    request_id: None,
                },
            )
            .await
            .unwrap_err();
        match send_error {
            PharosApiError::OperationFailed { message } => {
                assert!(message.contains("--session-adapter"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }
        let create_error = service
            .create_session(CreateSessionRequest {
                workspace_path: "/tmp/x".into(),
                mode: None,
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(matches!(
            create_error,
            PharosApiError::OperationFailed { .. }
        ));
        assert!(service.list_projects().await.unwrap().is_empty());
        let inventory = service.inventory().await.unwrap();
        assert!(inventory.status.supported_agents.is_empty());
        assert!(
            inventory
                .status
                .unavailable_agents
                .contains(&"codex".to_string())
        );
    }

    #[test]
    fn session_not_found_message_maps_to_contract_error() {
        let mapped = map_session_error(SessionError::Message("session not found: abc-123".into()));
        assert_eq!(
            mapped,
            PharosApiError::SessionNotFound {
                id: "abc-123".into()
            }
        );
        let mapped = map_session_error(SessionError::Adapter("boom".into()));
        assert!(matches!(mapped, PharosApiError::OperationFailed { .. }));
    }

    #[tokio::test]
    async fn http_routes_use_live_real_session_service() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let sessions = RealSessionService::with_live_adapter(
            Box::new(FakeAdapter),
            goals(dir.path()),
            events.clone(),
            "codex",
        );
        sessions
            .start_session("/tmp/pharos-live-ws", Some("yolo"))
            .unwrap();
        let state = crate::AppState::new(
            Arc::new(crate::services::SqliteChatStore::open_in_memory().expect("owned chat store")),
            Arc::new(sessions),
            events,
        );
        let app = crate::router::api_router(state);

        async fn json(
            app: &axum::Router,
            method: &str,
            uri: &str,
            body: &str,
        ) -> (StatusCode, serde_json::Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        let (status, list) = json(&app, "GET", "/api/v1/sessions", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["sessionId"], "live-session-1");
        assert_eq!(list[0]["agentType"], "codex");

        let (status, history) =
            json(&app, "GET", "/api/v1/sessions/live-session-1/history", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(history, serde_json::json!([]));

        let (status, turn) = json(
            &app,
            "POST",
            "/api/v1/sessions/live-session-1/messages",
            r#"{"text":"hello"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(turn["status"], "completed");
        assert_eq!(turn["assistantText"][0], "PHAROS_FAKE_OK");

        let (status, history) =
            json(&app, "GET", "/api/v1/sessions/live-session-1/history", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(history.as_array().unwrap().len(), 1);

        let (status, progress) =
            json(&app, "GET", "/api/v1/sessions/live-session-1/progress", "").await;
        assert_eq!(status, StatusCode::OK);
        assert!(progress["todos"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn unconfigured_config_and_lifecycle_are_honest_404() {
        let dir = tempfile::tempdir().unwrap();
        let service = RealSessionService::unconfigured(goals(dir.path()), EventBus::new(8));
        for error in [
            service.session_config("missing").await.unwrap_err(),
            service
                .update_session_config(
                    "missing",
                    SessionConfigPatch {
                        model: Some("gpt-5".into()),
                        reasoning_effort: None,
                        mode: None,
                    },
                )
                .await
                .unwrap_err(),
            service.stop_session("missing").await.unwrap_err(),
            service.revive_session("missing").await.unwrap_err(),
            service
                .send_message_with_attachments(
                    "missing",
                    SendSessionMessageRequest {
                        text: "x".into(),
                        request_id: None,
                    },
                    vec!["id".into()],
                )
                .await
                .unwrap_err(),
        ] {
            assert!(
                matches!(error, PharosApiError::SessionNotFound { .. }),
                "{error:?}"
            );
        }
        // No live adapter: extended approval decision is an explicit 502, and
        // `cancelled` is not silently turned into rejected.
        for decision in [StoredDecision::AllowedOnce, StoredDecision::Cancelled] {
            let error = service
                .resolve_approval_decision("missing", "a1", decision, None)
                .await
                .unwrap_err();
            match error {
                PharosApiError::OperationFailed { message } => {
                    assert!(message.contains("--session-adapter"), "{message}");
                }
                other => panic!("expected OperationFailed, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn live_adapter_reports_honest_unsupported_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let service = RealSessionService::with_live_adapter(
            Box::new(FakeAdapter),
            goals(dir.path()),
            events,
            "codex",
        );
        let summary = service
            .start_session("/tmp/pharos-ws", Some("yolo"))
            .unwrap();
        let session_id = summary.session_id;

        // Known live session: a real mode control from the recorded start mode.
        // The default adapter trait impl cannot change it mid-session, so the
        // view stays read-only; the model is omitted instead of invented.
        let view = service.session_config(&session_id).await.expect("config");
        assert!(view.supported);
        assert_eq!(view.supported_fields, vec!["mode".to_string()]);
        assert_eq!(view.mode.as_deref(), Some("yolo"));
        assert!(view.model.is_none());
        assert!(view.models.is_empty());
        assert_eq!(view.modes, standard_modes());
        assert!(view.readonly);

        let error = service
            .update_session_config(
                &session_id,
                SessionConfigPatch {
                    model: Some("gpt-5".into()),
                    reasoning_effort: None,
                    mode: None,
                },
            )
            .await
            .unwrap_err();
        match error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_FIELD_PREFIX),
                    "{message}"
                );
                assert!(message.contains("model"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }

        // The default trait impl cannot change mode mid-session: an explicit
        // unsupported field, never a fake save.
        let error = service
            .update_session_config(
                &session_id,
                SessionConfigPatch {
                    model: None,
                    reasoning_effort: None,
                    mode: Some("safe".into()),
                },
            )
            .await
            .unwrap_err();
        match error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_FIELD_PREFIX),
                    "{message}"
                );
                assert!(message.contains("mode"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }
        // A rejected mode PATCH must not change the reported mode.
        assert_eq!(
            service
                .session_config(&session_id)
                .await
                .expect("config after rejected patch")
                .mode
                .as_deref(),
            Some("yolo")
        );

        let stop_error = service.stop_session(&session_id).await.unwrap_err();
        match stop_error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_OPERATION_PREFIX),
                    "{message}"
                );
                assert!(message.contains("stop"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }
        let revive_error = service.revive_session(&session_id).await.unwrap_err();
        match revive_error {
            PharosApiError::OperationFailed { message } => {
                assert!(message.contains("revive"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }

        let attachments_error = service
            .send_message_with_attachments(
                &session_id,
                SendSessionMessageRequest {
                    text: "with attachment".into(),
                    request_id: None,
                },
                vec!["0123456789abcdef0123456789abcdef".into()],
            )
            .await
            .unwrap_err();
        match attachments_error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_FIELD_PREFIX),
                    "{message}"
                );
                assert!(message.contains("attachments"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }

        // The live adapter has no cancel capability: honest unsupported op.
        let cancel_error = service
            .resolve_approval_decision(&session_id, "a1", StoredDecision::Cancelled, None)
            .await
            .unwrap_err();
        match cancel_error {
            PharosApiError::OperationFailed { message } => {
                assert!(
                    message.starts_with(crate::services::UNSUPPORTED_OPERATION_PREFIX),
                    "{message}"
                );
                assert!(message.contains("cancel"), "{message}");
            }
            other => panic!("expected OperationFailed, got {other:?}"),
        }
    }

    /// Regression for the 2026-11-12 live E2E: `send_message` waited out
    /// the full turn on a `#[tokio::main]` worker and starved the I/O
    /// reactor (`/health` accepted TCP but never responded). On a
    /// current-thread runtime a blocked send would prevent this timer
    /// from firing until the turn finished.
    #[tokio::test(flavor = "current_thread")]
    async fn live_send_message_does_not_starve_the_runtime() {
        struct SlowAdapter;

        impl SessionAdapter for SlowAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Codex
            }

            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "pharos.slow".into(),
                    kind: AdapterKind::Codex,
                    capabilities: Vec::new(),
                }
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                Ok(StartedSession {
                    session_id: "slow-session-1".into(),
                    vendor_thread_id: "slow-vendor-1".into(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                _prompt: &str,
                _mode: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                Ok(StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "slow-turn-1".into(),
                })
            }

            fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
                Ok(InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: Some("slow-turn-1".into()),
                    turn_status: Some(AdapterTurnStatus::Interrupted),
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                std::thread::sleep(Duration::from_secs(2));
                Ok(TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: AdapterTurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: "SLOW_OK".into(),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn close(&mut self) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let service = RealSessionService::with_live_adapter(
            Box::new(SlowAdapter),
            goals(dir.path()),
            EventBus::new(16),
            "codex",
        );
        service
            .start_session("/tmp/pharos-ws", None)
            .expect("start");

        let send = service.send_message(
            "slow-session-1",
            SendSessionMessageRequest {
                text: "hello".into(),
                request_id: None,
            },
        );
        tokio::pin!(send);
        let health = tokio::time::timeout(Duration::from_millis(400), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            "ok"
        });
        tokio::select! {
            biased;
            result = health => {
                assert_eq!(
                    result.expect("runtime starved by blocking send_message"),
                    "ok"
                );
            }
            _ = &mut send => {
                panic!(
                    "slow send_message finished before the health probe; increase wait_turn sleep"
                );
            }
        }
        let turn = send.await.expect("slow turn");
        assert_eq!(turn.assistant_text, vec!["SLOW_OK".to_string()]);
    }

    #[test]
    fn drain_surface_ingest_opens_known_session_before_ingesting() {
        use pharos_api::SurfaceIngestItem;
        use pharos_protocol::session_surface::{ModelSection, SurfaceEvent, SurfaceSectionEvent};

        struct SurfaceRaceAdapter {
            pending: Vec<SurfaceIngestItem>,
        }

        impl SessionAdapter for SurfaceRaceAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Codex
            }

            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "pharos.race".into(),
                    kind: AdapterKind::Codex,
                    capabilities: Vec::new(),
                }
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                self.pending
                    .push(SurfaceIngestItem::Event(SurfaceEvent::new(
                        "race-session-1",
                        SurfaceSectionEvent::Model(ModelSection {
                            model: Some("gpt-5".into()),
                            ..Default::default()
                        }),
                    )));
                Ok(StartedSession {
                    session_id: "race-session-1".into(),
                    vendor_thread_id: "race-vendor-1".into(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                _prompt: &str,
                _mode: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                Ok(StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "race-turn-1".into(),
                })
            }

            fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
                Ok(InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: None,
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                Ok(TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: AdapterTurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: "RACE_OK".into(),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
                std::mem::take(&mut self.pending)
            }

            fn close(&mut self) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(SurfaceHub::new());
        let service = RealSessionService::with_live_adapter(
            Box::new(SurfaceRaceAdapter {
                pending: Vec::new(),
            }),
            goals(dir.path()),
            EventBus::new(16),
            "codex",
        )
        .attach_surface_hub(Arc::clone(&hub));

        // Simulate the race window where `AdapterSessionService::start_session`
        // has finished inside `spawn_blocking` before `RealSessionService`
        // calls `open_surface_session`.
        service
            .live
            .as_ref()
            .expect("live service")
            .start_session("/tmp/pharos-race-ws", None)
            .expect("start");
        assert!(hub.snapshot("race-session-1").unwrap().is_none());

        let drained = service.drain_surface_ingest().expect("drain");
        assert_eq!(drained, 1);
        let snapshot = hub
            .snapshot("race-session-1")
            .unwrap()
            .expect("surface snapshot should be opened and populated");
        assert_eq!(
            snapshot
                .sections
                .model
                .as_ref()
                .and_then(|model| model.model.as_deref()),
            Some("gpt-5")
        );
    }

    #[tokio::test]
    async fn hook_session_end_transitions_session_and_auto_wakes_on_send_message() {
        use std::sync::Mutex;

        use crate::services::{ProviderHookRequest, SessionService};
        use pharos_api::SessionActivityStatus;

        struct ResumableLiveAdapter {
            resumed: Arc<Mutex<Vec<String>>>,
        }

        impl SessionAdapter for ResumableLiveAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Claude
            }

            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "pharos.fake.resumable".into(),
                    kind: AdapterKind::Claude,
                    capabilities: vec!["session.resume".into()],
                }
            }

            fn supports_resume(&self) -> bool {
                true
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                Ok(StartedSession {
                    session_id: "live-wake-1".into(),
                    vendor_thread_id: "vendor-wake-orig-1".into(),
                })
            }

            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<StartedSession, AdapterError> {
                self.resumed
                    .lock()
                    .unwrap()
                    .push(vendor_session_id.to_owned());
                Ok(StartedSession {
                    session_id: "live-wake-runtime-2".into(),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                _prompt: &str,
                _mode: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                assert_eq!(session_id, "live-wake-runtime-2");
                Ok(StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "turn-wake-1".into(),
                })
            }

            fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
                Ok(InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: Some(AdapterTurnStatus::Interrupted),
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                Ok(TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: AdapterTurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: "WOKE_OK".into(),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn close(&mut self) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let resumed = Arc::new(Mutex::new(Vec::new()));
        let events = EventBus::new(16);
        let service = RealSessionService::with_live_adapter(
            Box::new(ResumableLiveAdapter {
                resumed: Arc::clone(&resumed),
            }),
            goals(dir.path()),
            events,
            "claude",
        );

        let created = service
            .start_session("/tmp/pharos-wake-ws", Some("safe"))
            .expect("start session");
        assert_eq!(created.session_id, "live-wake-1");

        let hook_resp = service
            .record_provider_hook(
                "live-wake-1",
                ProviderHookRequest {
                    provider: Some("claude".into()),
                    event: "SessionEnd".into(),
                    note: Some("idle exit".into()),
                },
            )
            .await
            .expect("stop hook");
        assert_eq!(hook_resp.status, SessionActivityStatus::Stopped);

        let turn = service
            .send_message(
                "live-wake-1",
                SendSessionMessageRequest {
                    text: "continue work".into(),
                    request_id: None,
                },
            )
            .await
            .expect("wake send_message");
        assert_eq!(turn.status, TurnStatus::Completed);
        assert_eq!(turn.assistant_text, vec!["WOKE_OK".to_string()]);
        assert_eq!(
            resumed.lock().unwrap().as_slice(),
            &["vendor-wake-orig-1".to_string()]
        );

        let recovered = service.get_session("live-wake-1").await.expect("session");
        assert_ne!(recovered.status, SessionActivityStatus::Stopped);
    }
}

fn interrupt_receipt_json(r: pharos_session::lifecycle_store::InterruptReceipt) -> Result<serde_json::Value, PharosApiError> {
    use pharos_session::lifecycle_store::{InterruptState,InterruptTerminal};
    use pharos_api::{NodeInterruptReceipt,NodeInterruptState,NodeInterruptTerminal};
    let (state, terminal_status) = match r.state {
        InterruptState::Pending => (NodeInterruptState::Pending,None), InterruptState::Unknown => (NodeInterruptState::Unknown,None),
        InterruptState::Dispatched => (NodeInterruptState::Dispatched,None),
        InterruptState::Terminal(t) => (NodeInterruptState::Terminal,Some(match t {InterruptTerminal::Cancelled=>NodeInterruptTerminal::Cancelled,InterruptTerminal::Completed=>NodeInterruptTerminal::Completed,InterruptTerminal::Failed=>NodeInterruptTerminal::Failed})),
    };
    let dto=NodeInterruptReceipt {session_id:r.session_id,operation_id:r.operation_id,request_id:Some(r.request_id),turn_id:r.turn_id,state,terminal_status};
    if !dto.validate() { return Err(PharosApiError::OperationFailed { message:"invalid interrupt receipt".into() }); }
    serde_json::to_value(dto).map_err(|_| PharosApiError::OperationFailed { message:"interrupt receipt encoding".into() })
}
