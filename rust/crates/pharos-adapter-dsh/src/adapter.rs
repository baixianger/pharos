//! `DshSessionAdapter` — SessionAdapter + DeliveryWorker over isolated dsh web.

use crate::history::{ProgressDelta, TurnRecord, parse_turns, peek_open_turn, progress_delta};
use crate::host::DshHostConfig;
use crate::managed_host::ManagedDshHost;
use crate::mux::{DshEventMux, MuxEvent};
use crate::surface_ingest::{self, DshChanges, DshSurfaceFrames};
use crate::transport::DshHttpTransport;
use pharos_agent_session::{
    AdapterError, DeliveryDispatchResult, DeliveryJob, DeliveryWorker, InterruptOutcome,
    PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn, TurnOutcome,
    TurnStatus, format_delivery_prompt,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest, SessionProgress, SurfaceIngestItem};
use pharos_protocol::session_surface::{GitSection, ProjectTreeSection};
use pharos_protocol::{AdapterKind, DeliveryState};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Runtime driver capabilities the DSH plugin registers so the Host Runtime's
/// delivery liveness/reply inspection (`delivery.inspect-members`,
/// `delivery.inspect-dsh-bindings`) reports the DSH session as able to receive
/// and post the correlated reply.
pub const RUNTIME_DRIVER_CAPABILITIES: &[&str] = &["delivery.poll", "session-inbox-v1"];

/// Bound on the adapter's un-drained right-panel buffer. Oldest items are
/// dropped first so a consumer that never drains cannot grow memory forever.
const MAX_PENDING_SURFACE_ITEMS: usize = 4096;

/// Minimum gap between `session/list` projection refreshes (the provider poll
/// interval is ~350 ms; projections fold the same journal events).
const SURFACE_PROJECTION_INTERVAL: Duration = Duration::from_millis(900);

/// Minimum gap between host git/tree probes per session (each spawns `git`).
const SURFACE_PROBE_INTERVAL: Duration = Duration::from_secs(10);

/// Bound on the changed-file diffs fetched per `workspace/changes` event.
const MAX_SURFACE_CHANGE_DIFFS: usize = 32;

/// Cached vendor inputs for one session's right-panel maps.
///
/// These are the frames a single poll does *not* re-read every tick
/// (`session/list` projections, the changed-file summary, host probes); they are
/// repeated verbatim into every [`DshSurfaceFrames`] batch so the pure mapper
/// always sees one consistent snapshot.
#[derive(Default)]
struct SurfaceSessionCache {
    /// Workspace this session was created with (may differ from the adapter's
    /// connect workspace for multi-workspace Hosts).
    workspace: Option<String>,
    session_list_item: Option<Value>,
    changes: Option<DshChanges>,
    last_changes_seq: Option<i64>,
    tree: Option<ProjectTreeSection>,
    git: Option<GitSection>,
    last_probe: Option<Instant>,
}

/// `~/personal/pharos-msg-test` root used by live gates.
pub fn msg_test_root() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("personal").join("pharos-msg-test")
}

pub struct DshSessionAdapter {
    /// Managed Host process; `None` only in tests that speak to mock servers.
    host: Option<ManagedDshHost>,
    /// Configuration for restarting the same managed Host and its session store.
    host_config: Option<DshHostConfig>,
    transport: DshHttpTransport,
    /// Pharos session id → vendor dsh session id
    sessions: HashMap<String, String>,
    /// session id → active turn id (`turn_N`)
    active_turns: HashMap<String, String>,
    workspace_path: Option<String>,
    /// Native question/approval frames already surfaced to the web layer.
    seen_native: HashSet<String>,
    live_native: HashSet<String>,
    /// dsh Web Gateway `$events` stream `clientId`, when a transport could
    /// observe the opening `ready` frame. Never invented.
    event_client_id: Option<String>,
    /// Live Gateway mux WebSocket carrying the `$events` stream.
    event_mux: Option<DshEventMux>,
    /// Explicit reason the mux is unavailable or its generation ended; the
    /// cards stay retryable and replies keep failing explicitly.
    event_mux_error: Option<String>,
    /// Live waterfall frames observed on the mux, awaiting the web poller.
    pending_native: Vec<NativeQuestionRequest>,
    /// `eventId`s the Host withdrew (`$events` cancel); never answered.
    withdrawn_native: HashSet<String>,
    /// Withdrawn ids not yet reported to the web layer (so its card can be
    /// hidden). Draining this never re-enables answering.
    withdrawn_native_queue: Vec<String>,
    /// Merged todo/goal last seen for each Pharos session.
    pending_progress: HashMap<String, SessionProgress>,
    /// Sessions whose progress changed since the last `take_progress_updates`.
    dirty_progress: HashSet<String>,
    /// Right-panel ingestion items awaiting the shared provider poller.
    pending_surface: VecDeque<SurfaceIngestItem>,
    /// Digest of every surface item already queued (re-scans replay the same
    /// journal window; full-replace sections must not bump revisions needlessly).
    seen_surface_items: HashSet<u64>,
    /// Cached non-journal vendor inputs per Pharos session id.
    surface_cache: HashMap<String, SurfaceSessionCache>,
    /// `account/getBalance` value; account-scoped, fetched once per adapter.
    surface_balance: Option<Value>,
    surface_balance_attempted: bool,
    /// Last `session/list` projection refresh (throttled).
    last_surface_projection_scan: Option<Instant>,
}

fn dsh_permission_preset(mode: Option<&str>) -> &str {
    match mode {
        Some("yolo") | Some("danger-full-access") => "danger-full-access",
        Some("safe") | Some("ask") | Some("workspace-write") | None => "workspace-write",
        Some("read-only") => "read-only",
        Some(other) => other,
    }
}

impl DshSessionAdapter {
    /// Start an isolated `dsh web` Host under `dsh_home` with workspace `workspace`.
    ///
    /// After `/connect` succeeds the adapter opens the Gateway mux WebSocket
    /// with the *same* cookie and binds the `$events` ready-frame `clientId` for
    /// the Host lifetime. A mux failure is recorded (and surfaced on every
    /// answer attempt) instead of failing the whole Host or inventing an id.
    pub fn connect_isolated(dsh_home: &Path, workspace: &Path) -> Result<Self, AdapterError> {
        let host_config = DshHostConfig {
            dsh_home: dsh_home.to_path_buf(),
            workspace: workspace.to_path_buf(),
            ..DshHostConfig::default()
        };
        // Construct without starting a Host; the first session operation will
        // acquire or start the dedicated managed instance.
        let transport = DshHttpTransport::new(0, "")?;
        Ok(Self {
            host: None,
            host_config: Some(host_config),
            transport,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            workspace_path: Some(workspace.display().to_string()),
            seen_native: HashSet::new(),
            live_native: HashSet::new(),
            event_client_id: None,
            event_mux: None,
            event_mux_error: None,
            pending_native: Vec::new(),
            withdrawn_native: HashSet::new(),
            withdrawn_native_queue: Vec::new(),
            pending_progress: HashMap::new(),
            dirty_progress: HashSet::new(),
            pending_surface: VecDeque::new(),
            seen_surface_items: HashSet::new(),
            surface_cache: HashMap::new(),
            surface_balance: None,
            surface_balance_attempted: false,
            last_surface_projection_scan: None,
        })
    }

    /// Reconnect only after the managed child is known to have exited. The
    /// existing home is reused so native session IDs still refer to the same
    /// persistent DSH session store.
    fn restart_exited_host(&mut self) -> Result<(), AdapterError> {
        self.drain_event_mux();
        let ids: Vec<String> = self.live_native.drain().collect();
        for id in ids {
            self.withdraw_native(&id);
        }
        let Some(config) = self.host_config.clone() else {
            return Err(AdapterError::new("DSH Host restart is not configured"));
        };
        let host = ManagedDshHost::start(config)?;
        let port = host.port();
        let mut transport = DshHttpTransport::new(port, host.token())?;
        let (event_mux, event_mux_error) = open_event_mux(&mut transport, port);
        self.event_mux = event_mux;
        self.event_client_id = None;
        self.event_mux_error = event_mux_error;
        self.transport = transport;
        self.host = Some(host);
        self.active_turns.clear();
        Ok(())
    }

    /// Bind the `$events` stream generation id from a captured `ready` frame.
    /// Returns true when the frame carried one.
    pub fn observe_event_frame(&mut self, frame: &Value) -> bool {
        match crate::history::ready_client_id(frame) {
            Some(client_id) => {
                self.bind_event_client_id(client_id);
                true
            }
            None => false,
        }
    }

    /// Explicit binding for transports that learn the id out-of-band (e.g. the
    /// WebSocket `$events` ready frame). Never call with an invented id.
    pub fn bind_event_client_id(&mut self, client_id: impl Into<String>) {
        self.event_client_id = Some(client_id.into());
        self.event_mux_error = None;
    }

    /// Explicit reason the live `$events` mux is unavailable or ended, if any.
    /// Cards stay retryable while this is set.
    pub fn event_mux_error(&self) -> Option<&str> {
        self.event_mux_error.as_deref()
    }

    /// Test-only constructor: speak to loopback mock Host servers instead of
    /// spawning `dsh web`. The mux uses the cookie the mock `/connect` returns,
    /// exactly like the product path.
    #[cfg(test)]
    fn connect_mock(http_port: u16, token: &str, mux_port: u16) -> Result<Self, AdapterError> {
        let mut transport = DshHttpTransport::new(http_port, token)?;
        let (event_mux, event_mux_error) = open_event_mux(&mut transport, mux_port);
        Ok(Self {
            host: None,
            host_config: None,
            transport,
            sessions: HashMap::new(),
            active_turns: HashMap::new(),
            workspace_path: None,
            seen_native: HashSet::new(),
            live_native: HashSet::new(),
            event_client_id: None,
            event_mux,
            event_mux_error,
            pending_native: Vec::new(),
            withdrawn_native: HashSet::new(),
            withdrawn_native_queue: Vec::new(),
            pending_progress: HashMap::new(),
            dirty_progress: HashSet::new(),
            pending_surface: VecDeque::new(),
            seen_surface_items: HashSet::new(),
            surface_cache: HashMap::new(),
            surface_balance: None,
            surface_balance_attempted: false,
            last_surface_projection_scan: None,
        })
    }

    /// Drain the mux without blocking: bind a ready generation, queue live
    /// waterfall frames, withdraw cancelled interactions, and clear the binding
    /// on error/end/close.
    fn drain_event_mux(&mut self) {
        let Some(mux) = self.event_mux.as_ref() else {
            return;
        };
        let events = mux.try_events();
        let mut socket_gone = false;
        let mut generation_lost = false;
        for event in events {
            match event {
                MuxEvent::Ready { client_id } => self.bind_event_client_id(client_id),
                MuxEvent::Waterfall { value } => {
                    if let Some(frame) = self.native_frame_from_waterfall(value.clone()) {
                        let key = format!("{}|{}", frame.session_id, frame.native_id);
                        if self.seen_native.insert(key) {
                            if let Some(id) = frame.native_id.as_str() {
                                self.live_native.insert(id.to_owned());
                            }
                            self.pending_native.push(frame);
                        }
                    }
                    if let Some(delta) = progress_delta(&value)
                        && let Some(session_id) = self.progress_session_id(&value)
                    {
                        self.merge_progress(&session_id, delta);
                    }
                    // Right-panel sections also ride the `$events` waterfall
                    // (`todo/write`, `goal/change`, …). The same frame mapper as
                    // the journal path is used; the item digests keep the live
                    // and journal copies from double-emitting.
                    if let Some(session_id) = self.progress_session_id(&value) {
                        let items = surface_ingest::ingest_dsh_event_frame(&session_id, &value);
                        self.queue_surface_items(items);
                    }
                }
                MuxEvent::Cancel { event_id } => self.withdraw_native(&event_id),
                MuxEvent::StreamError { message } => {
                    generation_lost = true;
                    self.event_client_id = None;
                    self.event_mux_error = Some(format!("dsh $events mux error: {message}"));
                }
                MuxEvent::StreamEnd => {
                    generation_lost = true;
                    self.event_client_id = None;
                    self.event_mux_error = Some(
                        "dsh $events stream ended; a new Host event-stream generation is required"
                            .into(),
                    );
                }
                MuxEvent::Closed { message } => {
                    generation_lost = true;
                    self.event_client_id = None;
                    self.event_mux_error = Some(format!("dsh $events mux closed: {message}"));
                    socket_gone = true;
                }
            }
        }
        if generation_lost {
            let ids: Vec<String> = self.live_native.drain().collect();
            for id in ids {
                self.withdraw_native(&id);
            }
        }
        if socket_gone {
            // Dropping the mux closes the socket / joins the reader thread.
            self.event_mux = None;
        }
    }

    /// Turn one forwarded mux waterfall into the native frame the web layer
    /// maps, attaching the bound generation `clientId` (never invented).
    fn native_frame_from_waterfall(&self, value: Value) -> Option<NativeQuestionRequest> {
        let session_id = value
            .get("agentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut value = value;
        if let Some(client_id) = &self.event_client_id
            && let Value::Object(map) = &mut value
        {
            map.insert("clientId".into(), Value::String(client_id.clone()));
        }
        let item = json!({ "type": "item", "value": value });
        crate::history::native_question_frames(&[item], &session_id)
            .into_iter()
            .next()
    }

    /// Withdraw one interaction: drop it if not surfaced yet and refuse to
    /// answer it later. No decision is synthesized.
    fn withdraw_native(&mut self, event_id: &str) {
        self.live_native.remove(event_id);
        if self.withdrawn_native.insert(event_id.to_owned()) {
            self.withdrawn_native_queue.push(event_id.to_owned());
        }
        self.pending_native.retain(|frame| {
            frame.payload.get("eventId").and_then(Value::as_str) != Some(event_id)
                && frame.native_id.as_str() != Some(event_id)
        });
    }

    fn progress_session_id(&self, value: &Value) -> Option<String> {
        let agent_id = value
            .get("agentId")
            .or_else(|| value.pointer("/event/agentId"))
            .or_else(|| value.pointer("/data/sessionId"))
            .or_else(|| value.pointer("/event/data/sessionId"))
            .and_then(Value::as_str);
        if let Some(id) = agent_id {
            if self.sessions.contains_key(id) {
                return Some(id.to_owned());
            }
            for (pharos, vendor) in &self.sessions {
                if vendor == id {
                    return Some(pharos.clone());
                }
            }
        }
        if self.sessions.len() == 1 {
            return self.sessions.keys().next().cloned();
        }
        None
    }

    fn merge_progress(&mut self, session_id: &str, delta: ProgressDelta) {
        let entry = self
            .pending_progress
            .entry(session_id.to_owned())
            .or_insert_with(|| SessionProgress {
                goal: None,
                todos: Vec::new(),
            });
        let changed = match delta {
            ProgressDelta::Todos(todos) => {
                if entry.todos == todos {
                    false
                } else {
                    entry.todos = todos;
                    true
                }
            }
            ProgressDelta::Goal(goal) => {
                if entry.goal.as_ref() == Some(&goal) {
                    false
                } else {
                    entry.goal = Some(goal);
                    true
                }
            }
        };
        if changed {
            self.dirty_progress.insert(session_id.to_owned());
        }
    }

    fn scan_journal_progress(&mut self) {
        self.refresh_surface_projections();
        self.refresh_surface_balance();
        let sessions: Vec<(String, String)> = self
            .sessions
            .iter()
            .map(|(pharos, vendor)| (pharos.clone(), vendor.clone()))
            .collect();
        for (pharos_id, vendor) in sessions {
            let Ok(page) = self.transport.session_page(&vendor, None) else {
                continue;
            };
            let records = page
                .get("records")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for record in &records {
                if let Some(delta) = progress_delta(record) {
                    self.merge_progress(&pharos_id, delta);
                }
            }
            // Reuse the same record batch for the right-panel sections (no
            // second journal parse of unrelated data).
            self.scan_surface_session(&pharos_id, &vendor, &records);
        }
    }

    // -----------------------------------------------------------------------
    // Right-panel surface ingestion (Phase 2b)
    // -----------------------------------------------------------------------

    /// Refresh `session/list` projection values (throttled) for the tracked
    /// sessions. Read-only; failures leave the cached values untouched.
    fn refresh_surface_projections(&mut self) {
        let now = Instant::now();
        if self
            .last_surface_projection_scan
            .is_some_and(|at| now.duration_since(at) < SURFACE_PROJECTION_INTERVAL)
        {
            return;
        }
        self.last_surface_projection_scan = Some(now);
        let vendor_ids: Vec<String> = self.sessions.values().cloned().collect();
        if vendor_ids.is_empty() {
            return;
        }
        let Ok(value) = self.transport.session_list() else {
            return;
        };
        let Some(items) = value.get("items").and_then(Value::as_array) else {
            return;
        };
        for item in items {
            let Some(id) = item.get("sessionId").and_then(Value::as_str) else {
                continue;
            };
            if !vendor_ids.iter().any(|vendor| vendor.as_str() == id) {
                continue;
            }
            self.surface_cache
                .entry(id.to_owned())
                .or_default()
                .session_list_item = Some(item.clone());
        }
    }

    /// Fetch the account credit wallets once per adapter lifetime (best effort:
    /// dsh exposes no per-session USD cost, so absence just leaves `cost` out).
    fn refresh_surface_balance(&mut self) {
        if self.surface_balance_attempted {
            return;
        }
        self.surface_balance_attempted = true;
        if let Ok(value) = self.transport.account_balance() {
            self.surface_balance = Some(value);
        }
    }

    /// Refresh the host git/tree probes for a session cwd (throttled; each git
    /// probe spawns a process, so this is not on the 350 ms poll path).
    fn refresh_surface_probe(&mut self, session_id: &str, workspace: &str, force: bool) {
        let due = force
            || self
                .surface_cache
                .get(session_id)
                .and_then(|cache| cache.last_probe)
                .is_none_or(|at| at.elapsed() >= SURFACE_PROBE_INTERVAL);
        if !due {
            return;
        }
        let root = Path::new(workspace);
        let tree = pharos_surface_probe::project_tree_section(root);
        let git = pharos_surface_probe::git_section(root);
        let cache = self.surface_cache.entry(session_id.to_owned()).or_default();
        cache.workspace = Some(workspace.to_owned());
        cache.tree = Some(tree);
        cache.git = git;
        cache.last_probe = Some(Instant::now());
    }

    /// Map one journal record batch for one session, fetching the changed-file
    /// summary/diffs for a newly observed `workspace/changes` sequence.
    fn scan_surface_session(&mut self, session_id: &str, vendor_session: &str, records: &[Value]) {
        if let Some((seq, turn)) = records
            .iter()
            .rev()
            .find_map(surface_ingest::dsh_workspace_changes_marker)
        {
            let fetch = self
                .surface_cache
                .get(session_id)
                .and_then(|cache| cache.last_changes_seq)
                .is_none_or(|last| seq > last);
            if fetch && let Ok(summary) = self.transport.changes_summary(vendor_session, seq) {
                let file_count = summary
                    .get("files")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                let mut diffs: Vec<Value> = Vec::new();
                for index in 0..file_count.min(MAX_SURFACE_CHANGE_DIFFS) {
                    if let Ok(diff) = self.transport.changes_diff(vendor_session, seq, index) {
                        diffs.push(diff);
                    }
                }
                let cache = self.surface_cache.entry(session_id.to_owned()).or_default();
                cache.changes = Some(DshChanges {
                    turn,
                    summary,
                    diffs,
                });
                cache.last_changes_seq = Some(seq);
            }
        }
        let workspace = self
            .surface_cache
            .get(session_id)
            .and_then(|cache| cache.workspace.clone())
            .or_else(|| self.workspace_path.clone());
        if let Some(workspace) = workspace.clone() {
            self.refresh_surface_probe(session_id, &workspace, false);
        }
        let frames = {
            let cache = self.surface_cache.get(session_id);
            DshSurfaceFrames {
                workspace: workspace.clone(),
                journal_records: records.to_vec(),
                session_list_item: cache.and_then(|cache| cache.session_list_item.clone()),
                changes: cache.and_then(|cache| cache.changes.clone()),
                account_balance: self.surface_balance.clone(),
                tree: cache.and_then(|cache| cache.tree.clone()),
                git: cache.and_then(|cache| cache.git.clone()),
            }
        };
        let items = surface_ingest::ingest_dsh_surface(session_id, &frames);
        self.queue_surface_items(items);
    }

    /// Queue surface items, de-duplicated by content digest (the journal window
    /// is re-scanned every poll and `$events` may repeat the same todo/goal).
    fn queue_surface_items(&mut self, items: Vec<SurfaceIngestItem>) {
        for item in items {
            let digest = surface_item_digest(&item);
            if !self.seen_surface_items.insert(digest) {
                continue;
            }
            if self.pending_surface.len() >= MAX_PENDING_SURFACE_ITEMS {
                self.pending_surface.pop_front();
            }
            self.pending_surface.push_back(item);
        }
    }

    fn vendor_session(&self, session_id: &str) -> Result<String, AdapterError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| AdapterError::new(format!("unknown session: {session_id}")))
    }

    fn apply_mode(&mut self, vendor_session: &str, mode: Option<&str>) -> Result<(), AdapterError> {
        // dsh 0.2.2-rc.1 presets: read-only | workspace-write | danger-full-access
        let mode_owned = mode.map(str::to_ascii_lowercase);
        let preset = dsh_permission_preset(mode_owned.as_deref());
        let response = self
            .transport
            .execute_command(vendor_session, &format!("/permission {preset}"))?;
        let kind = response
            .pointer("/result/kind")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if kind == "error" {
            return Err(AdapterError::new(
                "DSH rejected the requested permission mode",
            ));
        }
        Ok(())
    }

    fn read_turn_records(&mut self, vendor_session: &str) -> Result<Vec<TurnRecord>, AdapterError> {
        let records = self.transport.session_history(vendor_session)?;
        Ok(parse_turns(&records))
    }

    fn max_turn_number(&mut self, vendor_session: &str) -> Result<u32, AdapterError> {
        Ok(self
            .read_turn_records(vendor_session)?
            .into_iter()
            .map(|t| t.number)
            .max()
            .unwrap_or(0))
    }

    fn find_turn(
        &mut self,
        vendor_session: &str,
        turn_id: &str,
    ) -> Result<Option<TurnRecord>, AdapterError> {
        Ok(self
            .read_turn_records(vendor_session)?
            .into_iter()
            .find(|t| t.turn_id() == turn_id))
    }

    fn interrupt_with_timeout(&mut self, session_id: &str, timeout: Duration) -> Result<InterruptOutcome, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let active = self.active_turns.get(session_id).cloned();
        let Some(turn_id) = active.clone() else {
            return Ok(InterruptOutcome { session_id: session_id.to_owned(), turn_id: None, turn_status: None });
        };
        let cancel = self.transport.cancel_session(&vendor)?;
        if cancel.get("accepted").and_then(|v| v.as_bool()) == Some(false) {
            return Err(AdapterError::new("provider rejected cancellation"));
        }
        let deadline = Instant::now() + timeout;
        let turn_status = loop {
            if let Some(turn) = self.find_turn(&vendor, &turn_id)? && turn.status.is_terminal() {
                self.active_turns.remove(session_id);
                break Some(turn.status);
            }
            if Instant::now() >= deadline { break None; }
            thread::sleep(Duration::from_millis(150));
        };
        Ok(InterruptOutcome { session_id: session_id.to_owned(), turn_id: active, turn_status })
    }

    fn attach_vendor_session(
        &mut self,
        vendor: String,
        workspace: String,
        mode: Option<&str>,
    ) -> Result<StartedSession, AdapterError> {
        self.apply_mode(&vendor, mode)?;
        // Pharos session id == vendor session id for Host binder parity.
        self.sessions.insert(vendor.clone(), vendor.clone());
        // Right-panel bootstrap: host git/tree probes + panel chrome + cwd
        // status. Everything is real captured/host-observed data; sections the
        // mapper has not proven stay absent.
        self.refresh_surface_probe(&vendor, &workspace, true);
        let frames = {
            let cache = self.surface_cache.get(&vendor);
            DshSurfaceFrames {
                workspace: Some(workspace),
                tree: cache.and_then(|cache| cache.tree.clone()),
                git: cache.and_then(|cache| cache.git.clone()),
                ..DshSurfaceFrames::default()
            }
        };
        self.queue_surface_items(surface_ingest::ingest_dsh_open(&vendor, &frames));
        Ok(StartedSession {
            session_id: vendor.clone(),
            vendor_thread_id: vendor,
        })
    }

    fn resolve_workspace(&self, request: &StartSessionRequest) -> String {
        if request.workspace_path.is_empty() {
            self.workspace_path
                .clone()
                .unwrap_or_else(|| request.workspace_path.clone())
        } else {
            request.workspace_path.clone()
        }
    }
}

impl SessionAdapter for DshSessionAdapter {
    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        self.host_config.is_some() && !self.host.as_mut().is_some_and(ManagedDshHost::is_running)
    }
    fn kind(&self) -> AdapterKind {
        AdapterKind::Dsh
    }

    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.dsh".into(),
            kind: AdapterKind::Dsh,
            capabilities: RUNTIME_DRIVER_CAPABILITIES
                .iter()
                .map(|capability| (*capability).to_owned())
                .chain(
                    [
                        "session.list",
                        "message.send",
                        "session.observe",
                    ]
                    .map(str::to_owned),
                )
                // Right-panel sections this adapter can ingest (REPORT §8);
                // only capability-visible sections are advertised.
                .chain(pharos_api::surface_manifest_capabilities(
                    pharos_api::SurfaceAdapterKind::Dsh,
                ))
                .collect(),
        }
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        if self.host_config.is_some() && !self.host.as_mut().is_some_and(ManagedDshHost::is_running)
        {
            self.restart_exited_host()?;
        }
        let workspace = self.resolve_workspace(&request);
        let vendor = self.transport.create_session(&workspace)?;
        self.attach_vendor_session(vendor, workspace, request.mode.as_deref())
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        let vendor = vendor_session_id.trim().to_owned();
        if vendor.is_empty() {
            return Err(AdapterError::new(
                "dsh resume_session received empty vendor_session_id",
            ));
        }
        if self.host_config.is_some() && !self.host.as_mut().is_some_and(ManagedDshHost::is_running)
        {
            self.restart_exited_host()?;
        }
        let workspace = self.resolve_workspace(&request);
        // Best-effort unarchive in case the persisted session was previously archived.
        let _ = self.transport.unarchive_session(&vendor);
        self.attach_vendor_session(vendor, workspace, request.mode.as_deref())
    }

    /// A managed dsh Host can change the permission preset of an existing
    /// session through the `/permission` command.
    fn supports_mode_update(&self) -> bool {
        true
    }

    fn supports_resume(&self) -> bool {
        true
    }

    fn set_mode(&mut self, session_id: &str, mode: &str) -> Result<(), AdapterError> {
        // Reuse the start-session path so safe/yolo map onto the same dsh
        // permission presets in one place.
        let vendor = self.vendor_session(session_id)?;
        self.apply_mode(&vendor, Some(mode))
    }

    fn lifecycle_capabilities(
        &self,
    ) -> pharos_protocol::session_lifecycle::SessionLifecycleCapabilities {
        pharos_protocol::session_lifecycle::lifecycle_capabilities_for(AdapterKind::Dsh)
    }

    fn set_archived(
        &mut self,
        session_id: &str,
        archived: bool,
        stop_activity: bool,
    ) -> Result<(), AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        if archived {
            let _ = self.transport.archive_session(&vendor, stop_activity)?;
        } else {
            let _ = self.transport.unarchive_session(&vendor)?;
        }
        Ok(())
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        // Check before any request is sent. This is the only failure here for
        // which the Session layer may safely revive and retry the prompt.
        if self.host.as_mut().is_some_and(|host| !host.is_running()) {
            return Err(AdapterError::new("DSH Host is not running").with_pre_send(true));
        }
        if mode == PromptMode::Steer {
            let turn_id = self.active_turns.get(session_id).cloned().ok_or_else(|| {
                AdapterError::new("cannot steer: DSH session has no active turn")
                    .with_pre_send(true)
            })?;
            // Steer is an input to the existing turn, not a request to start a
            // new one. Waiting for a new turn/start would report a timeout even
            // when the Host already accepted and delivered the input.
            self.transport.send_prompt(&vendor, prompt, mode)?;
            return Ok(StartedTurn {
                session_id: session_id.to_owned(),
                turn_id,
            });
        }
        let before = match self.max_turn_number(&vendor) {
            Ok(before) => before,
            Err(error) => {
                // The child can exit between the initial liveness check and
                // session/page. No prompt has been dispatched at this point.
                if self.host.as_mut().is_some_and(|host| !host.is_running()) {
                    return Err(AdapterError::new("DSH Host exited before prompt dispatch")
                        .with_pre_send(true));
                }
                return Err(error);
            }
        };
        self.transport.send_prompt(&vendor, prompt, mode)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let turn_id = loop {
            let turns = self.read_turn_records(&vendor)?;
            if let Some(turn) = turns.into_iter().find(|t| t.number > before) {
                break turn.turn_id();
            }
            if Instant::now() > deadline {
                return Err(AdapterError::new(
                    "dsh prompt accepted but turn/start not observed",
                ));
            }
            thread::sleep(Duration::from_millis(150));
        };
        self.active_turns
            .insert(session_id.to_owned(), turn_id.clone());
        Ok(StartedTurn {
            session_id: session_id.to_owned(),
            turn_id,
        })
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        self.interrupt_with_timeout(session_id, Duration::from_secs(45))
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active_turns.get(session_id).cloned()
    }
    // Gateway session/cancel has no provider-enforced turn identifier.
    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool { false }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        let deadline = Instant::now() + timeout;
        loop {
            // Keep the generation binding and pending HITL frames fresh while a
            // turn is being awaited.
            self.drain_event_mux();
            if let Some(turn) = self.find_turn(&vendor, turn_id)?
                && turn.status.is_terminal()
            {
                if self.active_turns.get(session_id).map(String::as_str) == Some(turn_id) {
                    self.active_turns.remove(session_id);
                }
                return Ok(turn.into_outcome());
            }
            if Instant::now() > deadline {
                return Err(AdapterError::new(format!(
                    "wait_turn timed out for {turn_id}"
                )));
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let vendor = self.vendor_session(session_id)?;
        Ok(self
            .read_turn_records(&vendor)?
            .into_iter()
            .map(TurnRecord::into_outcome)
            .collect())
    }

    /// Honest parse-so-far view of the open turn from the journal poll.
    ///
    /// dsh journals every `step/start`, `assistant/message`, `tool/call` and
    /// `tool/result` before the turn closes, so the transcript prefix is real
    /// provider data, never a guess. `None` when no turn is open.
    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        let vendor = self.vendor_session(session_id).ok()?;
        let records = self.transport.session_history(&vendor).ok()?;
        peek_open_turn(&records)
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        // Live `$events` waterfall frames are authoritative for HITL: they carry
        // the real eventId/agentId and the ready-frame clientId is attached.
        self.drain_event_mux();
        let mut frames = std::mem::take(&mut self.pending_native);
        // Cold path: the journal occasionally carries the same interaction
        // records; `seen_native` keeps it from duplicating a live frame.
        let sessions: Vec<(String, String)> = self
            .sessions
            .iter()
            .map(|(pharos_id, vendor)| (pharos_id.clone(), vendor.clone()))
            .collect();
        for (pharos_id, vendor) in sessions {
            let Ok(page) = self.transport.session_page(&vendor, None) else {
                continue;
            };
            let records = page
                .get("records")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for frame in crate::history::native_question_frames(&records, &pharos_id) {
                let key = format!("{}|{}", frame.session_id, frame.native_id);
                if self.seen_native.insert(key) {
                    frames.push(frame);
                }
            }
        }
        frames
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<(), AdapterError> {
        let event_id = request
            .payload
            .get("eventId")
            .cloned()
            .or_else(|| Some(request.native_id.clone()))
            .filter(|id| !id.is_null());
        if let Some(event_id) = event_id.as_ref().and_then(Value::as_str)
            && self.withdrawn_native.contains(event_id)
        {
            return Err(AdapterError::new(format!(
                "dsh question reply unavailable: the Host withdrew {event_id} on the `$events` \
                 stream (`cancel`); refusing to invent a decision"
            )));
        }
        let client_id = request
            .payload
            .get("clientId")
            .cloned()
            .or_else(|| self.event_client_id.clone().map(Value::String));
        let (Some(event_id), Some(client_id)) = (event_id, client_id) else {
            let mux_detail = self
                .event_mux_error
                .as_deref()
                .map(|error| format!("; {error}"))
                .unwrap_or_default();
            return Err(AdapterError::new(format!(
                "dsh question reply unavailable: the Host did not expose eventId/clientId \
                 correlation for this request (the authoritative clientId is the `$events` \
                 ready frame); refusing to fake delivery{mux_detail}"
            )));
        };
        let body = dsh_event_result_body(&event_id, &client_id, &reply)?;
        self.transport.rpc_acknowledged("$events/result", body)?;
        if let Some(id) = event_id.as_str() {
            self.live_native.remove(id);
        }
        Ok(())
    }

    fn respond_native_question_delivery(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<pharos_agent_session::NativeReplyDelivery, AdapterError> {
        self.respond_native_question(request, reply)?;
        Ok(pharos_agent_session::NativeReplyDelivery::Acknowledged)
    }

    fn take_withdrawn_native(&mut self) -> Vec<String> {
        self.drain_event_mux();
        std::mem::take(&mut self.withdrawn_native_queue)
    }

    fn take_progress_updates(&mut self) -> Vec<(String, SessionProgress)> {
        self.drain_event_mux();
        self.scan_journal_progress();
        let dirty = std::mem::take(&mut self.dirty_progress);
        dirty
            .into_iter()
            .filter_map(|id| {
                self.pending_progress
                    .get(&id)
                    .cloned()
                    .map(|progress| (id, progress))
            })
            .collect()
    }

    /// Drain the right-panel ingestion buffer for the shared provider poller.
    ///
    /// Mux waterfall frames are drained here as well (they feed HITL *and* the
    /// surface; both are buffered, so call order never loses an item), and the
    /// throttled `session/list` projection refresh runs even when no journal page
    /// was fetched yet. Journal-driven sections are queued by
    /// [`Self::scan_journal_progress`], which the same poller calls.
    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        self.drain_event_mux();
        if !self.sessions.is_empty() {
            self.refresh_surface_projections();
            self.refresh_surface_balance();
        }
        self.pending_surface.drain(..).collect()
    }

    fn close(&mut self) {
        self.sessions.clear();
        self.active_turns.clear();
        self.seen_native.clear();
        self.live_native.clear();
        self.pending_native.clear();
        self.withdrawn_native.clear();
        self.withdrawn_native_queue.clear();
        self.pending_progress.clear();
        self.dirty_progress.clear();
        self.pending_surface.clear();
        self.seen_surface_items.clear();
        self.surface_cache.clear();
        self.surface_balance = None;
        self.surface_balance_attempted = false;
        self.last_surface_projection_scan = None;
        self.event_client_id = None;
        // Dropping the mux closes the socket and joins the reader thread.
        self.event_mux = None;
        // The shared direct-child supervisor owns provider shutdown.
        self.host = None;
    }
}

/// Content digest of one surface item: re-scans of the same journal window and
/// duplicated journal/`$events` copies of one change must not queue twice.
fn surface_item_digest(item: &SurfaceIngestItem) -> u64 {
    match item {
        SurfaceIngestItem::Event(event) => surface_ingest::digest_parts(&[
            event.session_id.as_bytes(),
            b"\0event\0",
            format!("{:?}", event.kind).as_bytes(),
        ]),
        SurfaceIngestItem::TerminalOutput {
            session_id,
            stream_id,
            chunk,
        } => surface_ingest::digest_parts(&[
            session_id.as_bytes(),
            b"\0terminal\0",
            stream_id.as_bytes(),
            b"\0",
            chunk,
        ]),
        SurfaceIngestItem::CommandOutput {
            session_id,
            command_id,
            chunk,
        } => surface_ingest::digest_parts(&[
            session_id.as_bytes(),
            b"\0command\0",
            command_id.as_bytes(),
            b"\0",
            chunk,
        ]),
        SurfaceIngestItem::Artifact {
            session_id,
            artifact,
        } => {
            // `content: None` (diff-only) and `Some(empty)` are different storage
            // outcomes, so the dedupe key includes an explicit presence marker.
            let present: &[u8] = if artifact.content.is_some() {
                b"1"
            } else {
                b"0"
            };
            let content: &[u8] = artifact.content.as_deref().unwrap_or_default();
            surface_ingest::digest_parts(&[
                session_id.as_bytes(),
                b"\0artifact\0",
                artifact.artifact_id.as_bytes(),
                b"\0",
                artifact.path.as_bytes(),
                b"\0",
                artifact.change.as_bytes(),
                b"\0",
                present,
                b"\0",
                content,
                b"\0",
                artifact.diff.as_deref().unwrap_or_default().as_bytes(),
            ])
        }
    }
}

/// Open the Gateway mux with the `/connect` cookie (same Peer generation) and
/// record an explicit reason when it is unavailable.
pub(crate) fn open_event_mux(
    transport: &mut DshHttpTransport,
    port: u16,
) -> (Option<DshEventMux>, Option<String>) {
    match transport.ensure_cookie() {
        Ok(cookie) => match DshEventMux::connect(port, &cookie) {
            Ok(mux) => (Some(mux), None),
            Err(error) => (None, Some(format!("dsh $events mux unavailable: {error}"))),
        },
        Err(error) => (None, Some(format!("dsh $events mux unavailable: {error}"))),
    }
}

/// Build the real dsh Web Gateway `$events/result` body (REPORT §4.7.5):
///
/// ```text
/// {clientId, eventId, outcome:{kind:"result", value:{answers:[...]}}}
/// {clientId, eventId, outcome:{kind:"rejected", error:{name, code}}}
/// ```
///
/// The answer batch is the mapper's `{answers:[{id,selected,custom?}]}` (free
/// text is the `custom` field); an approval reply carries its decision
/// (`"allowed-once"|"rejected"|"cancelled"`) as the waterfall return
/// value on the same channel. A `{cancelled:true}` body becomes a rejected
/// outcome with the dsh `UserQuestionError` code, never a fake result.
pub fn dsh_event_result_body(
    event_id: &Value,
    client_id: &Value,
    reply: &Value,
) -> Result<Value, AdapterError> {
    let value = reply
        .get("result")
        .cloned()
        .unwrap_or_else(|| reply.clone());
    if value.get("error").is_some() {
        return Err(AdapterError::new(format!(
            "dsh mapper returned an unsupported reply: {value}"
        )));
    }
    let outcome = if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
        json!({
            "kind": "rejected",
            "error": {
                "name": "UserQuestionError",
                "code": "ASK_CANCELLED",
                "message": "the user dismissed the question",
            }
        })
    } else {
        json!({ "kind": "result", "value": value })
    };
    Ok(json!({
        "clientId": client_id,
        "eventId": event_id,
        "outcome": outcome,
    }))
}

impl DeliveryWorker for DshSessionAdapter {
    fn dispatch(&mut self, job: DeliveryJob) -> Result<DeliveryDispatchResult, AdapterError> {
        if !self.sessions.contains_key(&job.session_id) {
            self.sessions
                .insert(job.session_id.clone(), job.session_id.clone());
        }
        let prompt = format_delivery_prompt(&job.payload, &job.session_id);
        let started = match self.send_prompt(&job.session_id, &prompt, PromptMode::Queue) {
            Ok(started) => started,
            Err(error) => {
                return Ok(DeliveryDispatchResult::failed(
                    job.delivery_id,
                    format!("DSH turn/start failed before dispatch: {error}"),
                ));
            }
        };
        let outcome =
            match self.wait_turn(&job.session_id, &started.turn_id, Duration::from_secs(180)) {
                Ok(outcome) => outcome,
                Err(error) => {
                    return Ok(DeliveryDispatchResult::failed_turn(
                        job.delivery_id,
                        started.turn_id,
                        format!("DSH wait_turn failed: {error}"),
                    ));
                }
            };
        let detail = outcome.failure_detail();
        match outcome.status {
            TurnStatus::Completed => {
                if outcome.assistant_text.trim().is_empty() {
                    Ok(DeliveryDispatchResult::failed_turn(
                        job.delivery_id,
                        outcome.turn_id,
                        format!("DSH turn completed without assistant text; {detail}"),
                    ))
                } else {
                    Ok(DeliveryDispatchResult {
                        delivery_id: job.delivery_id,
                        state: DeliveryState::Completed,
                        detail: format!("DSH turn {} completed", outcome.turn_id),
                        assistant_text: Some(outcome.assistant_text),
                        turn_id: Some(outcome.turn_id),
                    })
                }
            }
            TurnStatus::Interrupted => Ok(DeliveryDispatchResult::interrupted(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn interrupted; {detail}"),
            )),
            TurnStatus::Failed => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn failed; {detail}"),
            )),
            other => Ok(DeliveryDispatchResult::failed_turn(
                job.delivery_id,
                outcome.turn_id,
                format!("DSH turn ended in non-success status {other:?}; {detail}"),
            )),
        }
    }
}

impl Drop for DshSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_and_safe_modes_never_select_full_access() {
        assert_eq!(super::dsh_permission_preset(None), "workspace-write");
        assert_eq!(
            super::dsh_permission_preset(Some("safe")),
            "workspace-write"
        );
        assert_eq!(
            super::dsh_permission_preset(Some("yolo")),
            "danger-full-access"
        );
    }
    use super::*;
    use pharos_api::{SurfaceEvent, SurfaceIngestItem};
    use pharos_protocol::DeliveryState;
    use pharos_protocol::session_surface::{SurfaceSectionEvent, SurfaceSectionKind, TodosSection};

    #[test]
    fn interrupt_dispatch_helper_never_completed() {
        let result = DeliveryDispatchResult::interrupted("d1", "turn_2", "aborted");
        assert_ne!(result.state, DeliveryState::Completed);
        assert_eq!(result.state, DeliveryState::Failed);
    }

    #[test]
    fn cancellation_racing_completed_turn_preserves_provider_result_for_sender() {
        let page = r#"{"result":{"ok":true,"value":{"records":[{"type":"event","event":{"type":"turn/start","data":{"turn":1}}},{"type":"event","event":{"type":"assistant/message","data":{"message":{"content":[{"type":"text","text":"done"}]}}}},{"type":"event","event":{"type":"turn/end","data":{"turn":1,"reason":{"kind":"stop"}}}}]}}}"#;
        let (http_port, http_rx, _http_handle) = crate::test_support::mock_http_host_with_page(Some(page));
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port).unwrap();
        adapter.sessions.insert("s".into(), "s".into());
        adapter.active_turns.insert("s".into(), "turn_1".into());
        let outcome = adapter.interrupt("s").unwrap();
        assert_eq!(outcome.turn_id.as_deref(), Some("turn_1"));
        assert_eq!(outcome.turn_status, Some(TurnStatus::Completed));
        let sender = adapter.wait_turn("s", "turn_1", Duration::from_secs(1)).unwrap();
        assert_eq!(sender.status, TurnStatus::Completed);
        assert_eq!(sender.assistant_text, "done");
        assert!(recv_within(&http_rx, "cancel").contains("/api/session/cancel"));
    }

    #[test]
    fn dsh_cancel_wire_is_session_scoped_and_capability_is_disabled() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port).unwrap();
        assert!(!adapter.supports_correlated_interrupt("fixture-session"));
        assert!(!adapter.manifest().capabilities.contains(&"turn.interrupt".to_owned()));
        adapter.transport.cancel_session("fixture-session")
            .unwrap_or_else(|_| panic!("fixture cancellation RPC failed"));
        let captured = http_rx.recv_timeout(Duration::from_secs(2))
            .unwrap_or_else(|_| panic!("fixture cancellation not observed"));
        let (path, body) = captured.split_once(' ').unwrap_or_else(|| panic!("invalid fixture request"));
        assert!(path == "/api/session/cancel", "unexpected request path");
        let value: Value = serde_json::from_str(body).unwrap_or_else(|_| panic!("invalid fixture JSON"));
        assert!(value["method"] == "session/cancel", "unexpected RPC method");
        assert!(value["payload"]["args"] == json!({"request":{"sessionId":"fixture-session"}}), "unexpected cancel request shape");
        assert!(http_rx.try_recv().is_err(), "unexpected extra request");
    }

    #[test]
    fn cancellation_without_active_turn_does_not_contact_provider() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port).unwrap();
        adapter.sessions.insert("s".into(), "s".into());
        assert_eq!(adapter.interrupt("s").unwrap().turn_id, None);
        assert!(http_rx.try_recv().is_err());
    }

    #[test]
    fn cancellation_ack_without_terminal_stays_unknown_and_keeps_turn_active() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port).unwrap();
        adapter.sessions.insert("s".into(), "s".into());
        adapter.active_turns.insert("s".into(), "turn_1".into());
        let outcome = adapter.interrupt_with_timeout("s", Duration::ZERO).unwrap();
        assert_eq!(outcome.turn_id.as_deref(), Some("turn_1"));
        assert_eq!(outcome.turn_status, None);
        assert_eq!(adapter.active_turns.get("s").map(String::as_str), Some("turn_1"));
        assert!(recv_within(&http_rx, "cancel").contains("/api/session/cancel"));
    }

    #[test]
    fn event_result_body_matches_the_real_gateway_for_questions_and_approvals() {
        // Question answer: value is the {answers:[{id,selected,custom?}]} batch.
        let answered =
            json!({"id": "e1", "result": {"answers": [{"id": "env", "selected": ["prod"]}]}});
        let body =
            dsh_event_result_body(&json!("e1"), &json!("client-7"), &answered).expect("body");
        assert_eq!(body["clientId"], "client-7");
        assert_eq!(body["eventId"], "e1");
        assert_eq!(body["outcome"]["kind"], "result");
        assert_eq!(body["outcome"]["value"]["answers"][0]["id"], "env");
        assert_eq!(
            body["outcome"]["value"]["answers"][0]["selected"][0],
            "prod"
        );

        // Dismissed question: rejected envelope with the dsh error vocabulary.
        let dismissed = json!({"cancelled": true});
        let body =
            dsh_event_result_body(&json!("e2"), &json!("client-7"), &dismissed).expect("body");
        assert_eq!(body["outcome"]["kind"], "rejected");
        assert_eq!(body["outcome"]["error"]["name"], "UserQuestionError");
        assert_eq!(body["outcome"]["error"]["code"], "ASK_CANCELLED");

        // Approval on the same channel carries the same correlation and the
        // decision as the waterfall result value.
        let approved = json!("allowed-once");
        let body =
            dsh_event_result_body(&json!("e3"), &json!("client-7"), &approved).expect("body");
        assert_eq!(body["outcome"]["kind"], "result");
        assert_eq!(body["outcome"]["value"], "allowed-once");
    }

    #[test]
    fn msg_test_root_ends_with_pharos_msg_test() {
        let root = msg_test_root();
        assert!(root.ends_with("pharos-msg-test"));
    }

    #[test]
    fn runtime_contract_capabilities_cover_poll_and_correlated_reply() {
        assert!(RUNTIME_DRIVER_CAPABILITIES.contains(&"delivery.poll"));
        assert!(RUNTIME_DRIVER_CAPABILITIES.contains(&"session-inbox-v1"));
    }

    #[test]
    fn manifest_advertises_every_visible_dsh_surface_section() {
        let (http_port, _http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let capabilities = adapter.manifest().capabilities;
        // The runtime capabilities stay additive; every dsh matrix section is
        // advertised as `surface:<wire-id>`.
        for section in pharos_protocol::session_surface::SurfaceSectionKind::all() {
            let expected = format!("surface:{}", section.as_str());
            assert!(
                capabilities
                    .iter()
                    .any(|capability| capability == &expected),
                "missing {expected}"
            );
        }
        assert!(capabilities.contains(&"delivery.poll".to_owned()));
        assert!(capabilities.len() > SurfaceSectionKind::all().len());
    }

    #[test]
    fn surface_buffer_drains_once_and_deduplicates_identical_sections() {
        let (http_port, _http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let event = SurfaceEvent::new(
            "surface-fixture",
            SurfaceSectionEvent::Todos(TodosSection {
                full_replace: true,
                ..TodosSection::default()
            }),
        );
        let item = SurfaceIngestItem::Event(event);
        adapter.queue_surface_items(vec![item.clone(), item.clone()]);
        adapter.queue_surface_items(vec![item.clone()]);
        let drained = adapter.take_surface_ingest();
        assert_eq!(drained.len(), 1, "identical sections are de-duplicated");
        assert_eq!(drained[0], item);
        assert!(adapter.take_surface_ingest().is_empty());
    }

    #[test]
    fn failure_results_never_fabricate_completion_or_assistant_text() {
        // Thin honesty contract: without an observed successful turn the adapter
        // reports Failed (never Completed) and no assistant text to relay.
        let results = [
            DeliveryDispatchResult::failed("d1", "dispatch unavailable"),
            DeliveryDispatchResult::failed_turn("d1", "turn_1", "turn failed"),
            DeliveryDispatchResult::interrupted("d1", "turn_2", "aborted"),
        ];
        for result in results {
            assert_ne!(result.state, DeliveryState::Completed);
            assert_eq!(result.state, DeliveryState::Failed);
            assert_eq!(result.assistant_text, None);
        }
    }

    use crate::REMOTE_STREAM_MUX_PATH;
    use crate::test_support::{
        AGENT_ID, MockMuxScript, PEER_COOKIE, READY_CLIENT_ID, WATERFALL_EVENT_ID, mock_http_host,
        mock_mux_host, recv_within,
    };

    /// Poll the adapter the way the web poller does until a live `$events`
    /// waterfall frame is surfaced.
    fn wait_for_native_frames(adapter: &mut DshSessionAdapter) -> Vec<NativeQuestionRequest> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let frames = adapter.take_native_questions();
            if !frames.is_empty() {
                return frames;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for a live $events waterfall frame"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn adapter_binds_the_ready_client_id_and_posts_it_with_the_waterfall_event_id() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");

        // The mux upgrade carried the same /connect cookie, and its open frame
        // is the exact captured `$events` shape.
        let handshake = recv_within(&mux_rx, "mux handshake");
        assert_eq!(handshake["path"], REMOTE_STREAM_MUX_PATH);
        assert_eq!(handshake["cookie"], PEER_COOKIE);
        let opened = recv_within(&mux_rx, "mux open frame");
        let open = &opened["open"];
        assert_eq!(open["type"], "open");
        assert_eq!(open["endpoint"], "$events");
        assert_eq!(open["payload"]["args"], json!({}));
        let stream_id = open["streamId"].as_str().expect("streamId");
        assert!(
            uuid::Uuid::parse_str(stream_id).is_ok(),
            "streamId is a uuid"
        );

        // The ready frame binds the generation id and the waterfall frame keeps
        // its real eventId/agentId; the bound clientId is attached, not invented.
        let frames = wait_for_native_frames(&mut adapter);
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(frame.session_id, AGENT_ID);
        assert_eq!(frame.payload["eventId"], WATERFALL_EVENT_ID);
        assert_eq!(frame.payload["clientId"], READY_CLIENT_ID);
        assert_eq!(frame.payload["questions"][0]["id"], "config_format");

        // The answer still goes over HTTP `$events/result`, carrying that same
        // generation clientId + the waterfall eventId.
        let delivery = adapter
            .respond_native_question_delivery(
                frame,
                json!({"result": {"answers": [
                    {"id": "config_format", "selected": ["json (Recommended)"]}
                ]}}),
            )
            .expect("answer posted on the real $events/result channel");
        assert_eq!(delivery, pharos_agent_session::NativeReplyDelivery::Acknowledged);
        let captured = recv_within(&http_rx, "$events/result HTTP capture");
        assert!(
            captured.starts_with("/api/$events/result "),
            "unexpected HTTP capture: {captured}"
        );
        let body: Value = serde_json::from_str(captured.split_once(' ').expect("path + body").1)
            .expect("$events/result body json");
        assert_eq!(body["method"], "$events/result");
        let args = &body["payload"]["args"];
        assert_eq!(args["clientId"], READY_CLIENT_ID);
        assert_eq!(args["eventId"], WATERFALL_EVENT_ID);
        assert_eq!(args["outcome"]["kind"], "result");
        assert_eq!(
            args["outcome"]["value"]["answers"][0]["id"],
            "config_format"
        );
    }

    #[test]
    fn adapter_refuses_uncorrelated_and_malformed_native_ack() {
        for response in [r#"{}"#, r#"{"type":"server-response","rpcId":"wrong","result":{"ok":true}}"#, "__DROP_ACK__"] {
            let (http_port, _http_rx, _http_handle) = crate::test_support::mock_http_host_with_reply(None, Some(response));
            let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript { ready: true, waterfall: true, require_cookie: true, ..MockMuxScript::default() });
            let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port).expect("mock host");
            let frames = wait_for_native_frames(&mut adapter);
            assert!(adapter.respond_native_question_delivery(&frames[0], json!({"result":{"answers":[]}})).is_err());
        }
    }

    #[test]
    fn adapter_without_a_ready_frame_refuses_explicitly_and_never_invents_a_client_id() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: false,
            waterfall: true,
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");

        let frames = wait_for_native_frames(&mut adapter);
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert!(
            frame.payload.get("clientId").is_none(),
            "without a ready frame there is no authoritative clientId"
        );
        let error = adapter
            .respond_native_question(frame, json!({"result": {"answers": []}}))
            .expect_err("a reply without the ready-frame clientId must fail");
        assert!(error.message.contains("clientId"), "{}", error.message);
        assert!(
            error.message.contains("refusing to fake delivery"),
            "{}",
            error.message
        );
        assert!(
            http_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "no $events/result may be posted without a real clientId"
        );
    }

    #[test]
    fn mux_stream_error_clears_the_generation_and_is_surfaced_explicitly() {
        let (http_port, _http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            stream_error: true,
            cancel_event_id: None,
            require_cookie: true,
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = adapter.take_native_questions();
            if let Some(error) = adapter.event_mux_error() {
                assert!(error.contains("event stream lost"), "{error}");
                break;
            }
            assert!(Instant::now() < deadline, "mux error was not surfaced");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            adapter
                .take_withdrawn_native()
                .contains(&WATERFALL_EVENT_ID.to_owned())
        );
    }

    #[test]
    fn mux_cancel_withdraws_the_pending_interaction_without_a_decision() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: true,
            cancel_event_id: Some(WATERFALL_EVENT_ID),
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        let _handshake = recv_within(&mux_rx, "mux handshake");
        let _opened = recv_within(&mux_rx, "mux open frame");

        // The Host asked, then withdrew: the id is reported for card withdrawal
        // (if the poller happened to surface the frame first the web layer hides
        // it; the frame is never answerable after the cancel).
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut surfaced = Vec::new();
        let withdrawn = loop {
            surfaced.extend(adapter.take_native_questions());
            let withdrawn = adapter.take_withdrawn_native();
            if !withdrawn.is_empty() {
                break withdrawn;
            }
            assert!(
                Instant::now() < deadline,
                "the mux cancel was not reported for withdrawal"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(withdrawn, vec![WATERFALL_EVENT_ID.to_owned()]);
        assert!(surfaced.len() <= 1);
        for frame in &surfaced {
            assert_eq!(frame.payload["eventId"], WATERFALL_EVENT_ID);
        }

        // A late answer is refused explicitly; no result is posted and no
        // decision is invented.
        let frame = NativeQuestionRequest {
            native_id: json!(WATERFALL_EVENT_ID),
            method: "user-questions/request".into(),
            payload: json!({
                "eventId": WATERFALL_EVENT_ID,
                "clientId": READY_CLIENT_ID,
                "questions": [],
            }),
            session_id: AGENT_ID.into(),
        };
        let error = adapter
            .respond_native_question(&frame, json!({"result": {"answers": []}}))
            .expect_err("a withdrawn interaction must not be answered");
        assert!(error.message.contains("withdrew"), "{}", error.message);
        assert!(
            http_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "no $events/result may be posted for a withdrawn interaction"
        );
    }

    #[test]
    fn resume_session_reattaches_without_create_session() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript {
            ready: true,
            waterfall: false,
            require_cookie: true,
            ..MockMuxScript::default()
        });
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        assert!(adapter.supports_resume());

        let workspace = std::env::temp_dir().display().to_string();
        let resumed = adapter
            .resume_session(
                StartSessionRequest {
                    workspace_path: workspace,
                    model: None,
                    mode: Some("yolo".into()),
                },
                "dsh-existing-99",
            )
            .expect("resume_session should reattach");
        assert_eq!(resumed.session_id, "dsh-existing-99");
        assert_eq!(resumed.vendor_thread_id, "dsh-existing-99");

        let mut captured = Vec::new();
        while let Ok(item) = http_rx.recv_timeout(Duration::from_millis(200)) {
            captured.push(item);
        }
        assert!(
            captured
                .iter()
                .any(|item| item.contains("unarchive") && item.contains("dsh-existing-99")),
            "expected unarchive call for dsh-existing-99, got {captured:?}"
        );
        assert!(
            !captured.iter().any(|item| item.contains("thread/create")),
            "resume_session must never create a brand-new thread: {captured:?}"
        );
    }

    #[test]
    fn steer_targets_the_existing_turn_without_waiting_for_a_new_one() {
        let (http_port, http_rx, _http_handle) = mock_http_host();
        let (mux_port, _mux_rx, _mux_handle) = mock_mux_host(MockMuxScript::default());
        let mut adapter = DshSessionAdapter::connect_mock(http_port, "fixture-token", mux_port)
            .expect("adapter over mock Host");
        adapter
            .sessions
            .insert("local-session".into(), "native-session".into());

        let error = adapter
            .send_prompt("local-session", "too early", PromptMode::Steer)
            .expect_err("must not send a steer without an active turn");
        assert!(error.is_pre_send());
        assert!(http_rx.recv_timeout(Duration::from_millis(50)).is_err());

        adapter
            .active_turns
            .insert("local-session".into(), "turn_7".into());
        let started = adapter
            .send_prompt("local-session", "change direction", PromptMode::Steer)
            .expect("steer should be accepted into the existing turn");
        assert_eq!(started.turn_id, "turn_7");
        let request = recv_within(&http_rx, "session/prompt request");
        assert!(request.contains("/api/session/prompt"), "{request}");
        assert!(request.contains("\"mode\":\"steer\""), "{request}");
        assert!(http_rx.recv_timeout(Duration::from_millis(50)).is_err());
    }
}
