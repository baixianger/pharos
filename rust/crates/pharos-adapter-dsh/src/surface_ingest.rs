//! dsh journal / `$events` frames -> right-panel [`SurfaceIngestItem`]s (Phase 2b).
//!
//! Pure mapping module: it takes raw vendor `serde_json::Value` frames that
//! [`crate::DshSessionAdapter`] already parses (the `session/page` journal record
//! batch, one `session/list` item with its projection values, the
//! `/api/changes.summary|.diff` side routes and `account/getBalance`) and returns
//! the normalized ingestion items. No IO, no clock, no panics on vendor input.
//!
//! Contract rules (DESIGN `### Per-adapter mapper contract`, REPORT §8.2):
//! - only sections whose dsh capability is visible are emitted (dsh is
//!   `supported` for all 17, but the gate is applied anyway);
//! - section payloads are **full replacements** — the projection never merges
//!   list data, so every event carries the complete section this batch proves;
//! - ids are deterministic (`cmd-<callId>`, `art-<turn>-<digest>`,
//!   `doc-<turn>-<digest>`, `img-<attachmentId>`) and stable across re-scans;
//! - cost is credits/quota only: `totalUsd` is never synthesized from tokens;
//! - terminal/job/artifact output bytes are the real captured text bytes,
//!   `outputPreview` is the first `MAX_OUTPUT_PREVIEW_CHARS` characters so it is
//!   UTF-8 safe, `outputBytes` the real byte length;
//! - missing data stays absent (no placeholder payloads).
//!
//! Frame families consumed (PROVENANCE in the parsers' doc comments):
//! `todo/write`, `goal/change`, `plan/mode`, `request/header`,
//! `request/context`, `assistant/message` usage, `session/title`,
//! `turn/start|step/start|turn/end`, `job/registered|job/settled`,
//! `tool/call`+`tool/result` (`bash`, `write`, `edit`, `present`),
//! `user/message`/`agent/inbox/spliced` image attachments, plus the
//! `session/list` projection values (`todos`, `goal`, `plan`, `tokenUsage`,
//! `contextPressure`, `contextBreakdown`, `title`, `modelSelection`,
//! `workingDirectory`, `subagentCatalog`, `subagentTiming`, `forgeWorktree`),
//! the `workspace/changes` + `changes.summary`/`changes.diff` changed-file
//! summary and `account/getBalance` wallets.

use std::collections::{BTreeMap, HashMap};

use pharos_api::{SurfaceArtifactBlob, SurfaceIngestItem};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, ChromeSection, CommandRun, ContextUsageSection, CostSection,
    DocumentItem, DocumentsSection, GitSection, GoalSection, ImageItem, ImagesSection, McpSection,
    McpServer, ModelSection, PlanSection, PreviewSection, ProjectTreeSection, StatusSection,
    SubagentTask, SubagentsSection, SurfaceAdapterKind, SurfaceEvent, SurfaceGoal,
    SurfaceSectionEvent, SurfaceSectionKind, SurfaceTab, SurfaceTodo, SurfaceTodoStatus,
    TerminalSection, TodosSection, TurnRef, UsageBreakdown, surface_capability,
};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// dsh is the capability source for every emitted section.
const ADAPTER: SurfaceAdapterKind = SurfaceAdapterKind::Dsh;

/// `CommandRun::output_preview` length cap (characters, not bytes).
const MAX_OUTPUT_PREVIEW_CHARS: usize = 200;
/// Bounded `TerminalSection::recent_commands` window (oldest first evicted).
const MAX_RECENT_COMMANDS: usize = 200;
/// Bounded artifact/image/document windows (full-replace sections stay small).
const MAX_ARTIFACTS: usize = 512;
const MAX_IMAGES: usize = 256;
const MAX_DOCUMENTS: usize = 64;
/// Bounded subagent catalog.
const MAX_SUBAGENTS: usize = 256;

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

/// Changed-file summary fetched from the dsh side routes for one
/// `workspace/changes` journal event (`summary` = `changes.summary` response,
/// `diffs[i]` = `changes.diff?…&index=i`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DshChanges {
    pub turn: u32,
    pub summary: Value,
    pub diffs: Vec<Value>,
}

/// Everything the adapter already collected for one dsh session in one poll.
///
/// Every field is optional vendor data: an absent field means the adapter could
/// not prove it and the matching section stays absent (full-replace sections are
/// only emitted when this batch proves their content).
#[derive(Debug, Clone, Default)]
pub struct DshSurfaceFrames {
    /// Session workspace the Host was started with (never invented).
    pub workspace: Option<String>,
    /// One `session/page` record batch (oldest->newest; `{type:"event",event:{…}}`).
    pub journal_records: Vec<Value>,
    /// One `session/list` item for this session (projection values included).
    pub session_list_item: Option<Value>,
    /// Changed-file summary for the latest observed `workspace/changes`.
    pub changes: Option<DshChanges>,
    /// `account/getBalance` `result.value` (`{status,value:[wallets],bonusWallets}`).
    pub account_balance: Option<Value>,
    /// Host-derived project tree probe (`pharos_surface_probe::project_tree_section`).
    pub tree: Option<ProjectTreeSection>,
    /// Host-derived git probe (`pharos_surface_probe::git_section`), already
    /// carrying `derivedFrom` so the UI can badge it.
    pub git: Option<GitSection>,
}

/// Stable section events for a freshly started dsh session: panel chrome, the
/// workspace project tree and a baseline session status. Emitted once per
/// session; later polls use [`ingest_dsh_surface`].
pub fn ingest_dsh_open(session_id: &str, frames: &DshSurfaceFrames) -> Vec<SurfaceIngestItem> {
    let mut facts = Facts::new(session_id);
    facts.project_tree = Some(
        frames
            .tree
            .clone()
            .unwrap_or_else(|| project_tree_from_workspace(frames.workspace.as_deref())),
    );
    facts.chrome = Some(dsh_chrome_section());
    facts.git = frames.git.clone();
    facts.status.touched = true;
    facts.status.cwd = frames.workspace.clone();
    facts.status.activity = Some("unknown".to_owned());
    facts.status.running = Some(false);
    retain_visible(facts.emit())
}

/// Map one poll's vendor frames for `session_id` into ingestion items.
pub fn ingest_dsh_surface(session_id: &str, frames: &DshSurfaceFrames) -> Vec<SurfaceIngestItem> {
    let mut facts = Facts::new(session_id);
    facts.workspace = frames.workspace.clone();
    for record in &frames.journal_records {
        collect_record(&mut facts, record);
    }
    if let Some(item) = frames.session_list_item.as_ref() {
        collect_session_list_item(&mut facts, item);
    }
    if let Some(changes) = frames.changes.as_ref() {
        collect_changes(&mut facts, changes);
    }
    if let Some(balance) = frames.account_balance.as_ref() {
        collect_account_balance(&mut facts, balance);
    }
    if let Some(tree) = frames.tree.as_ref() {
        facts.project_tree = Some(tree.clone());
    }
    if let Some(git) = frames.git.as_ref() {
        facts.git = Some(git.clone());
    }
    // A workspace with no probe still proves the cwd; the tree stays lazy.
    if facts.project_tree.is_none()
        && facts.workspace.is_some()
        && !frames.journal_records.is_empty()
    {
        facts.project_tree = Some(project_tree_from_workspace(facts.workspace.as_deref()));
    }
    retain_visible(facts.emit())
}

/// Map one `$events` forwarded frame (waterfall / journal-shaped `event` / `emit`).
///
/// `$events` frames only carry the changed section (typically `todo/write` /
/// `goal/change`); the session-level inputs (workspace, projections, probes) come
/// from the journal scan, so this path never emits a partial tree/status payload
/// that would fight the complete batch for the same section revision.
pub fn ingest_dsh_event_frame(session_id: &str, frame: &Value) -> Vec<SurfaceIngestItem> {
    let frames = DshSurfaceFrames {
        journal_records: vec![frame.clone()],
        ..DshSurfaceFrames::default()
    };
    ingest_dsh_surface(session_id, &frames)
}

/// `(eventSeq, turn)` of a `workspace/changes` journal record, when present.
///
/// The adapter uses this to fetch `changes.summary`/`changes.diff` once per
/// changed-file summary (the journal event itself only carries the turn number).
pub fn dsh_workspace_changes_marker(value: &Value) -> Option<(i64, u32)> {
    let node = normalize_event(value)?;
    if event_kind(node) != "workspace/changes" {
        return None;
    }
    let seq = event_seq(value)?;
    let turn = event_data(node)
        .get("turn")
        .and_then(Value::as_u64)
        .map(|turn| turn.min(u64::from(u32::MAX)) as u32)
        .unwrap_or(0);
    Some((seq, turn))
}

// ---------------------------------------------------------------------------
// Section builders (pure)
// ---------------------------------------------------------------------------

/// The shipped dsh `web` profile right-sidebar tab inventory (REPORT §2.2.1).
///
/// Research-verified vendor chrome, not a guess: guide/files/terminal/text/
/// plan/changes-review/subagentchat/scheduleTask. The browser tab is desktop-only
/// and is deliberately absent.
fn dsh_chrome_section() -> ChromeSection {
    let tabs = [
        ("guide", "Start"),
        ("files", "Files"),
        ("terminal", "Terminal"),
        ("text", "Preview"),
        ("plan", "Plan"),
        ("changes-review", "Review"),
        ("subagentchat", "Subagents"),
        ("scheduleTask", "Schedule"),
    ];
    ChromeSection {
        surface: "tabs".to_owned(),
        presentations: vec![
            "normal".to_owned(),
            "split".to_owned(),
            "fullscreen".to_owned(),
        ],
        tabs: tabs
            .into_iter()
            .map(|(kind, title)| SurfaceTab {
                kind: kind.to_owned(),
                title: title.to_owned(),
                address: None,
                builtin: true,
            })
            .collect(),
        active: None,
        ..ChromeSection::default()
    }
}

fn project_tree_from_workspace(workspace: Option<&str>) -> ProjectTreeSection {
    let mut tree = ProjectTreeSection::default();
    if let Some(workspace) = workspace.filter(|path| !path.is_empty()) {
        tree.roots = vec![workspace.to_owned()];
        tree.cwd = Some(workspace.to_owned());
    }
    tree
}

// ---------------------------------------------------------------------------
// Batch facts
// ---------------------------------------------------------------------------

/// One `tool/call` awaiting its `tool/result` inside the same record batch.
#[derive(Debug, Clone)]
struct PendingCall {
    name: String,
    arguments: Value,
    started_at: Option<String>,
    turn: Option<u32>,
}

/// Accumulates one poll's proven section content, then emits full-replace events.
#[derive(Debug, Default)]
struct Facts {
    session_id: String,
    workspace: Option<String>,
    /// Turn number for the projection's coalescing window (vendor data only).
    turn_hint: Option<u32>,
    chrome: Option<ChromeSection>,
    terminal: Option<TerminalSection>,
    project_tree: Option<ProjectTreeSection>,
    git: Option<GitSection>,
    artifacts: Option<ArtifactsSection>,
    images: Option<ImagesSection>,
    documents: Option<DocumentsSection>,
    plan: Option<PlanSection>,
    todos: Option<TodosSection>,
    goal: Option<GoalSection>,
    context: Option<ContextUsageSection>,
    cost: Option<CostSection>,
    model: Option<ModelSection>,
    mcp: Option<McpSection>,
    subagents: Option<SubagentsSection>,
    preview: Option<PreviewSection>,
    status: StatusFacts,
    command_outputs: Vec<(String, Vec<u8>)>,
    artifact_blobs: Vec<SurfaceArtifactBlob>,
    pending_calls: HashMap<String, PendingCall>,
}

/// Fields merged across journal + projection frames before materializing one
/// complete [`StatusSection`].
#[derive(Debug, Default)]
struct StatusFacts {
    touched: bool,
    activity: Option<String>,
    attention: Option<String>,
    title: Option<String>,
    cwd: Option<String>,
    running: Option<bool>,
    last_error: Option<String>,
    turn_number: Option<u32>,
    turn_step: Option<u32>,
    turn_status: Option<String>,
}

impl Facts {
    fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_owned(),
            ..Facts::default()
        }
    }

    fn emit(self) -> Vec<SurfaceIngestItem> {
        let session_id = self.session_id;
        let turn = self.turn_hint;
        let mut items: Vec<SurfaceIngestItem> = Vec::new();

        if let Some(section) = self.chrome {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Chrome(section),
            ));
        }
        if let Some(section) = self.terminal {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Terminal(section),
            ));
        }
        if let Some(section) = self.project_tree {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::ProjectTree(section),
            ));
        }
        if let Some(section) = self.git {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Git(section),
            ));
        }
        if let Some(section) = self.artifacts {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Artifacts(section),
            ));
        }
        if let Some(section) = self.images {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Images(section),
            ));
        }
        if let Some(section) = self.documents {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Documents(section),
            ));
        }
        if let Some(section) = self.plan {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Plan(section),
            ));
        }
        if let Some(section) = self.todos {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Todos(section),
            ));
        }
        if let Some(section) = self.goal {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Goal(section),
            ));
        }
        if let Some(section) = self.context {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::ContextUsage(section),
            ));
        }
        if let Some(section) = self.cost {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Cost(section),
            ));
        }
        if let Some(section) = self.model {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Model(section),
            ));
        }
        if let Some(section) = self.mcp {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::McpServers(section),
            ));
        }
        if let Some(section) = self.subagents {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Subagents(section),
            ));
        }
        if let Some(section) = self.preview {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::Preview(section),
            ));
        }
        if let Some(section) = self.status.materialize(self.workspace.as_deref()) {
            items.push(event_item(
                &session_id,
                turn,
                SurfaceSectionEvent::SessionStatus(section),
            ));
        }
        for (command_id, chunk) in self.command_outputs {
            items.push(SurfaceIngestItem::CommandOutput {
                session_id: session_id.clone(),
                command_id,
                chunk,
            });
        }
        for artifact in self.artifact_blobs {
            items.push(SurfaceIngestItem::Artifact {
                session_id: session_id.clone(),
                artifact,
            });
        }
        items
    }
}

fn event_item(session_id: &str, turn: Option<u32>, kind: SurfaceSectionEvent) -> SurfaceIngestItem {
    let event = match turn {
        Some(turn) => SurfaceEvent::new(session_id, kind).from_turn(turn),
        None => SurfaceEvent::new(session_id, kind),
    };
    SurfaceIngestItem::Event(event)
}

/// Drop events for sections the dsh capability table hides (all 17 are visible
/// today, but the honesty gate is enforced in code, not assumed).
fn retain_visible(items: Vec<SurfaceIngestItem>) -> Vec<SurfaceIngestItem> {
    items
        .into_iter()
        .filter(|item| match item {
            SurfaceIngestItem::Event(event) => {
                let kind: SurfaceSectionKind = event.kind.kind();
                surface_capability(ADAPTER, kind).is_visible()
            }
            SurfaceIngestItem::TerminalOutput { .. }
            | SurfaceIngestItem::CommandOutput { .. }
            | SurfaceIngestItem::Artifact { .. } => true,
        })
        .collect()
}

impl StatusFacts {
    fn materialize(&self, workspace: Option<&str>) -> Option<StatusSection> {
        if !self.touched && self.title.is_none() && self.cwd.is_none() && workspace.is_none() {
            return None;
        }
        let turn_status = self.turn_status.as_deref();
        let activity = if let Some(activity) = self.activity.as_deref() {
            activity.to_owned()
        } else if self.running == Some(true) || turn_status == Some("inProgress") {
            "working".to_owned()
        } else if self.running == Some(false) || turn_status.is_some() {
            "idle".to_owned()
        } else {
            "unknown".to_owned()
        };
        let turn = self.turn_number.map(|turn_number| TurnRef {
            turn_number,
            step: self.turn_step,
            status: turn_status
                .map(str::to_owned)
                .unwrap_or_else(|| "inProgress".to_owned()),
        });
        let running = self.running.unwrap_or(activity == "working");
        Some(StatusSection {
            activity,
            attention: self.attention.clone(),
            title: self.title.clone(),
            display_title: self.title.clone(),
            agent: Some(ADAPTER.as_str().to_owned()),
            cwd: self.cwd.clone().or_else(|| workspace.map(str::to_owned)),
            running,
            open_state: None,
            last_error: self.last_error.clone(),
            turn,
            ..StatusSection::default()
        })
    }
}

// ---------------------------------------------------------------------------
// Journal records
// ---------------------------------------------------------------------------

/// Normalize the three captured frame envelopes to the event object:
/// - `session/page` record: `{type:"event", event:{type,seq,time,data}}`;
/// - mux forwarded waterfall: `{type:"waterfall", event:"goal/change", …}`;
/// - bare journal event / mux `emit`: `{type:"todo/write", …}`.
///
/// Returns `None` for non-object junk so vendor input can never panic a caller.
fn normalize_event(value: &Value) -> Option<&Value> {
    if !value.is_object() {
        return None;
    }
    if value.get("type").and_then(Value::as_str) == Some("event") {
        return value.get("event").filter(|inner| inner.is_object());
    }
    Some(value)
}

/// Event type of a normalized event object.
fn event_kind(node: &Value) -> &str {
    match node.get("type").and_then(Value::as_str) {
        Some("waterfall") | Some("emit") => node
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        Some(other) => other,
        None => node
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    }
}

/// Payload of a normalized event object (`data` for journal records, `request`
/// for Cordis waterfalls, `payload` for forwarded items).
fn event_data(node: &Value) -> &Value {
    node.get("data")
        .or_else(|| node.get("request"))
        .or_else(|| node.get("payload"))
        .unwrap_or(node)
}

fn event_seq(value: &Value) -> Option<i64> {
    value
        .pointer("/event/seq")
        .or_else(|| value.get("seq"))
        .and_then(Value::as_i64)
}

fn event_time_ms(value: &Value) -> Option<u64> {
    value
        .pointer("/event/time")
        .or_else(|| value.get("time"))
        .and_then(Value::as_u64)
}

fn collect_record(facts: &mut Facts, record: &Value) {
    let Some(node) = normalize_event(record) else {
        return;
    };
    let kind = event_kind(node);
    if kind.is_empty() {
        return;
    }
    let data = event_data(node);
    if let Some(turn) = data.get("turn").and_then(Value::as_u64) {
        facts.turn_hint = Some(turn.min(u64::from(u32::MAX)) as u32);
    }
    let occurred_at = event_time_ms(record).and_then(epoch_ms_rfc3339);
    match kind {
        "todo/write" => collect_todos(facts, data),
        "goal/change" => collect_goal_change(facts, data),
        "plan/mode" => collect_plan_mode(facts, data),
        "request/header" => {
            let header = data.get("header").unwrap_or(data);
            collect_model_header(facts, header);
            collect_mcp_header(facts, header);
        }
        "request/context" => collect_request_context(facts, data),
        "assistant/message" => collect_assistant_message(facts, data),
        "session/title" => {
            if let Some(title) = data.get("title").and_then(Value::as_str) {
                facts.status.touched = true;
                facts.status.title = Some(title.to_owned());
            }
        }
        "session" => {
            if let Some(cwd) = data
                .get("cwd")
                .or_else(|| node.get("cwd"))
                .and_then(Value::as_str)
                .filter(|cwd| !cwd.is_empty())
            {
                facts.status.touched = true;
                facts.status.cwd = Some(cwd.to_owned());
            }
        }
        "turn/start" => {
            facts.status.touched = true;
            facts.status.turn_number = data
                .get("turn")
                .and_then(Value::as_u64)
                .map(|turn| turn.min(u64::from(u32::MAX)) as u32)
                .or(facts.status.turn_number);
            facts.status.turn_status = Some("inProgress".to_owned());
        }
        "step/start" => {
            facts.status.touched = true;
            facts.status.turn_step = data
                .get("step")
                .and_then(Value::as_u64)
                .map(|step| step.min(u64::from(u32::MAX)) as u32)
                .or(facts.status.turn_step);
            if let Some(turn) = data.get("turn").and_then(Value::as_u64) {
                facts.status.turn_number = Some(turn.min(u64::from(u32::MAX)) as u32);
            }
        }
        "turn/end" => {
            let reason = data
                .pointer("/reason/kind")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            facts.status.touched = true;
            if let Some(turn) = data.get("turn").and_then(Value::as_u64) {
                facts.status.turn_number = Some(turn.min(u64::from(u32::MAX)) as u32);
            }
            facts.status.turn_status = Some(turn_status_from_reason(reason).to_owned());
        }
        "job/registered" => collect_job_registered(facts, data),
        "job/settled" => collect_job_settled(facts, data),
        "tool/call" => collect_tool_call(facts, data, occurred_at),
        "tool/result" => collect_tool_result(facts, data, occurred_at),
        "user/message" => collect_message_images(facts, data),
        "agent/inbox/spliced" => {
            if let Some(inserted) = data.get("inserted").and_then(Value::as_array) {
                for message in inserted {
                    collect_message_images(facts, message);
                }
            }
        }
        _ => {}
    }
}

fn turn_status_from_reason(reason: &str) -> &'static str {
    match reason {
        "stop" | "finish" | "done" | "completed" => "completed",
        "interrupt" | "interrupted" | "cancel" | "cancelled" | "aborted" => "cancelled",
        "failed" | "error" => "failed",
        _ => "unknown",
    }
}

fn collect_todos(facts: &mut Facts, data: &Value) {
    let Some(items) = data.get("todos").and_then(Value::as_array) else {
        return;
    };
    let todos: Vec<SurfaceTodo> = items
        .iter()
        .filter_map(|item| {
            let text = item
                .get("content")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())?;
            Some(SurfaceTodo {
                text: text.to_owned(),
                status: todo_status(
                    item.get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending"),
                ),
                priority: item
                    .get("priority")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    facts.todos = Some(TodosSection {
        items: todos,
        full_replace: true,
        ..TodosSection::default()
    });
}

fn todo_status(raw: &str) -> SurfaceTodoStatus {
    match raw {
        "pending" => SurfaceTodoStatus::Pending,
        "inProgress" | "in_progress" => SurfaceTodoStatus::InProgress,
        "completed" => SurfaceTodoStatus::Completed,
        _ => SurfaceTodoStatus::Unknown,
    }
}

fn collect_goal_change(facts: &mut Facts, data: &Value) {
    let operation = data.get("operation").and_then(Value::as_str).unwrap_or("");
    if operation == "clear" {
        facts.goal = Some(GoalSection::default());
        return;
    }
    let goal = data
        .get("goal")
        .filter(|goal| goal.is_object())
        .unwrap_or(data);
    let Some(objective) = goal
        .get("objective")
        .and_then(Value::as_str)
        .filter(|objective| !objective.is_empty())
    else {
        return;
    };
    let status = goal
        .get("phase")
        .or_else(|| goal.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("active");
    facts.goal = Some(GoalSection {
        goal: Some(SurfaceGoal {
            objective: objective.to_owned(),
            status: status.to_owned(),
        }),
        phase: Some(status.to_owned()),
        rounds_started: data
            .get("roundsStarted")
            .or_else(|| goal.get("roundsStarted"))
            .and_then(Value::as_u64)
            .map(|rounds| rounds.min(u64::from(u32::MAX)) as u32),
        max_rounds: goal
            .get("maxGoalRounds")
            .or_else(|| goal.get("max_rounds"))
            .and_then(Value::as_u64)
            .map(|rounds| rounds.min(u64::from(u32::MAX)) as u32),
        blocked_reason: goal
            .get("blockedReason")
            .or_else(|| goal.get("blocked_reason"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        ..GoalSection::default()
    });
}

fn collect_plan_mode(facts: &mut Facts, data: &Value) {
    let active = data.get("active").and_then(Value::as_bool).unwrap_or(false);
    let pending = data
        .get("pending")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    facts.plan = Some(PlanSection {
        active,
        pending,
        ..PlanSection::default()
    });
}

fn collect_model_header(facts: &mut Facts, header: &Value) {
    let Some(config) = header.get("config").filter(|config| config.is_object()) else {
        return;
    };
    let model = config.get("model").and_then(Value::as_str);
    let provider = config.get("provider").and_then(Value::as_str);
    let reasoning_effort = config
        .get("reasoningEffort")
        .or_else(|| config.get("reasoning_effort"))
        .and_then(Value::as_str);
    if model.is_none() && provider.is_none() && reasoning_effort.is_none() {
        return;
    }
    let section = facts.model.get_or_insert_with(ModelSection::default);
    if let Some(model) = model {
        section.model = Some(model.to_owned());
    }
    if let Some(provider) = provider {
        section.provider = Some(provider.to_owned());
    }
    if let Some(effort) = reasoning_effort {
        section.reasoning_effort = Some(effort.to_owned());
    }
}

fn collect_mcp_header(facts: &mut Facts, header: &Value) {
    let mut servers: BTreeMap<String, McpServer> = BTreeMap::new();
    let config = header.get("config").unwrap_or(header);
    let configured = config
        .get("mcpServers")
        .or_else(|| config.get("mcp_servers"))
        .or_else(|| header.get("mcpServers"))
        .and_then(Value::as_array);
    if let Some(entries) = configured {
        for entry in entries {
            let Some(name) = entry
                .get("serverName")
                .or_else(|| entry.get("name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let transport = entry
                .get("transport")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if entry.get("url").is_some() {
                        "http".to_owned()
                    } else {
                        "stdio".to_owned()
                    }
                });
            servers.insert(
                name.to_owned(),
                McpServer {
                    name: name.to_owned(),
                    transport,
                    // A configured server has not been proven connected yet; the
                    // request header's tool list is what proves it below.
                    status: "pending".to_owned(),
                    tools: Vec::new(),
                    resources: Vec::new(),
                    prompts: Vec::new(),
                    ..McpServer::default()
                },
            );
        }
    }
    if let Some(tools) = header.get("tools").and_then(Value::as_array) {
        for tool in tools {
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(rest) = name.strip_prefix("mcp__") else {
                continue;
            };
            let Some((server_name, tool_name)) = rest.split_once("__") else {
                continue;
            };
            if tool_name.is_empty() {
                continue;
            }
            let server = servers
                .entry(server_name.to_owned())
                .or_insert_with(|| McpServer {
                    name: server_name.to_owned(),
                    transport: "stdio".to_owned(),
                    status: "pending".to_owned(),
                    tools: Vec::new(),
                    resources: Vec::new(),
                    prompts: Vec::new(),
                    ..McpServer::default()
                });
            server.tools.push(tool_name.to_owned());
            server.status = "connected".to_owned();
        }
    }
    if servers.is_empty() {
        return;
    }
    for server in servers.values_mut() {
        server.tools.sort();
        server.tools.dedup();
    }
    facts.mcp = Some(McpSection {
        servers: servers.into_values().collect(),
        ..McpSection::default()
    });
}

fn collect_request_context(facts: &mut Facts, data: &Value) {
    let model = data.get("model").and_then(Value::as_str);
    let provider = data.get("provider").and_then(Value::as_str);
    if model.is_some() || provider.is_some() {
        let section = facts.model.get_or_insert_with(ModelSection::default);
        if let Some(model) = model {
            section.model = Some(model.to_owned());
        }
        if let Some(provider) = provider {
            section.provider = Some(provider.to_owned());
        }
    }
    if let Some(context_window) = data.get("contextWindow").and_then(Value::as_u64) {
        let section = facts.context.get_or_insert_with(new_context_usage);
        section.context_window = Some(context_window);
    }
}

fn new_context_usage() -> ContextUsageSection {
    ContextUsageSection {
        usage_source: "vendor".to_owned(),
        ..ContextUsageSection::default()
    }
}

fn collect_assistant_message(facts: &mut Facts, data: &Value) {
    if let Some(source) = data
        .pointer("/message/source")
        .filter(|value| value.is_object())
    {
        let model = source.get("model").and_then(Value::as_str);
        let provider = source.get("provider").and_then(Value::as_str);
        if model.is_some() || provider.is_some() {
            let section = facts.model.get_or_insert_with(ModelSection::default);
            if let Some(model) = model {
                section.model = Some(model.to_owned());
            }
            if let Some(provider) = provider {
                section.provider = Some(provider.to_owned());
            }
        }
    }
    let Some(usage) = data.get("usage").filter(|usage| usage.is_object()) else {
        return;
    };
    let section = facts.context.get_or_insert_with(new_context_usage);
    merge_token_usage(section, usage);
}

/// Copy the captured `usage` fields (`inputTokens|outputTokens|cacheReadTokens|
/// cacheWriteTokens|reasoningTokens`) into a context-usage section.
fn merge_token_usage(section: &mut ContextUsageSection, usage: &Value) {
    if let Some(value) = usage.get("inputTokens").and_then(Value::as_u64) {
        section.input_tokens = Some(value);
    }
    if let Some(value) = usage.get("uncachedInputTokens").and_then(Value::as_u64) {
        section.input_tokens = Some(value);
    }
    if let Some(value) = usage.get("outputTokens").and_then(Value::as_u64) {
        section.output_tokens = Some(value);
    }
    if let Some(value) = usage.get("cacheReadTokens").and_then(Value::as_u64) {
        section.cache_read_tokens = Some(value);
    }
    if let Some(value) = usage.get("cacheWriteTokens").and_then(Value::as_u64) {
        section.cache_write_tokens = Some(value);
    }
    if let Some(value) = usage.get("reasoningTokens").and_then(Value::as_u64) {
        section.reasoning_tokens = Some(value);
    }
    section.usage_source = "vendor".to_owned();
}

fn collect_job_registered(facts: &mut Facts, data: &Value) {
    let call_id = data
        .pointer("/toolCall/callId")
        .and_then(Value::as_str)
        .filter(|call_id| !call_id.is_empty());
    let job_id = data.get("jobId").and_then(Value::as_str);
    let (Some(command_id), Some(job_id)) = (call_id.or(job_id), job_id) else {
        return;
    };
    let command = data
        .get("label")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .unwrap_or(job_id);
    let started_at = data
        .get("startedAt")
        .and_then(Value::as_u64)
        .and_then(epoch_ms_rfc3339);
    let run = CommandRun {
        id: format!("cmd-{command_id}"),
        command: command.to_owned(),
        cwd: facts.workspace.clone(),
        started_at,
        completed_at: None,
        exit_code: None,
        status: "running".to_owned(),
        output_preview: String::new(),
        output_bytes: 0,
        truncated: false,
        source: Some("job".to_owned()),
    };
    upsert_command(facts, run);
}

fn collect_job_settled(facts: &mut Facts, data: &Value) {
    let call_id = data
        .pointer("/toolCall/callId")
        .and_then(Value::as_str)
        .filter(|call_id| !call_id.is_empty());
    let job_id = data.get("jobId").and_then(Value::as_str);
    let Some(command_id) = call_id.or(job_id) else {
        return;
    };
    let status = data
        .get("status")
        .and_then(Value::as_str)
        .map(command_status_from_job)
        .unwrap_or("completed")
        .to_owned();
    let exit_code = data
        .get("exitCode")
        .and_then(Value::as_i64)
        .map(|code| code as i32)
        .or_else(|| {
            data.get("detail")
                .and_then(Value::as_str)
                .and_then(parse_exit_code)
        });
    let completed_at = data
        .get("finishedAt")
        .and_then(Value::as_u64)
        .and_then(epoch_ms_rfc3339);
    let run = CommandRun {
        id: format!("cmd-{command_id}"),
        command: String::new(),
        cwd: None,
        started_at: None,
        completed_at,
        exit_code,
        status,
        output_preview: String::new(),
        output_bytes: 0,
        truncated: false,
        source: None,
    };
    upsert_command(facts, run);
}

fn command_status_from_job(raw: &str) -> &'static str {
    match raw {
        "running" | "pending" => "running",
        "failed" | "cancelled" | "canceled" | "killed" => "failed",
        _ => "completed",
    }
}

fn parse_exit_code(detail: &str) -> Option<i32> {
    let tail = detail
        .split_once("exit code:")
        .map(|(_, tail)| tail.trim())
        .or_else(|| detail.strip_prefix("exit code:").map(str::trim))?;
    tail.split_whitespace().next()?.parse::<i32>().ok()
}

/// Insert or update a terminal `CommandRun` (id-keyed, oldest-first bounded).
///
/// `incoming` wins for every field it proves; this is how the job roster frames,
/// the tool call and the tool result of the same bash invocation combine.
fn upsert_command(facts: &mut Facts, incoming: CommandRun) {
    let section = facts.terminal.get_or_insert_with(TerminalSection::default);
    if let Some(existing) = section
        .recent_commands
        .iter_mut()
        .find(|command| command.id == incoming.id)
    {
        if !incoming.command.is_empty() {
            existing.command = incoming.command;
        }
        if incoming.cwd.is_some() {
            existing.cwd = incoming.cwd;
        }
        if incoming.started_at.is_some() {
            existing.started_at = incoming.started_at;
        }
        if incoming.completed_at.is_some() {
            existing.completed_at = incoming.completed_at;
        }
        if incoming.exit_code.is_some() {
            existing.exit_code = incoming.exit_code;
        }
        if !incoming.status.is_empty() {
            existing.status = incoming.status;
        }
        if incoming.output_bytes > 0 {
            existing.output_bytes = incoming.output_bytes;
        }
        if !incoming.output_preview.is_empty() {
            existing.output_preview = incoming.output_preview;
        }
        if incoming.truncated {
            existing.truncated = true;
        }
        if incoming.source.is_some() {
            existing.source = incoming.source;
        }
        return;
    }
    if section.recent_commands.len() >= MAX_RECENT_COMMANDS {
        section.recent_commands.remove(0);
        section.truncated = true;
    }
    section.recent_commands.push(incoming);
}

fn collect_tool_call(facts: &mut Facts, data: &Value, occurred_at: Option<String>) {
    let Some(call_id) = data.get("callId").and_then(Value::as_str) else {
        return;
    };
    let Some(name) = data.get("name").and_then(Value::as_str) else {
        return;
    };
    let arguments = data
        .get("arguments")
        .and_then(Value::as_str)
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);
    let turn = data
        .get("turn")
        .and_then(Value::as_u64)
        .map(|turn| turn.min(u64::from(u32::MAX)) as u32);
    facts.pending_calls.insert(
        call_id.to_owned(),
        PendingCall {
            name: name.to_owned(),
            arguments,
            started_at: occurred_at,
            turn,
        },
    );
}

fn collect_tool_result(facts: &mut Facts, data: &Value, occurred_at: Option<String>) {
    let Some(call_id) = data
        .pointer("/message/toolCallId")
        .or_else(|| data.pointer("/message/source/callId"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let Some(call) = facts.pending_calls.remove(call_id) else {
        return;
    };
    let is_error = data
        .pointer("/message/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let meta = data.get("meta").cloned().unwrap_or(Value::Null);
    match call.name.as_str() {
        "bash" => collect_bash_result(facts, call_id, &call, data, &meta, is_error, occurred_at),
        "write" => collect_write_artifact(facts, &call, &meta),
        "edit" => collect_edit_artifact(facts, &call, &meta, is_error),
        "present" => collect_present_documents(facts, &call),
        _ => {}
    }
}

fn collect_bash_result(
    facts: &mut Facts,
    call_id: &str,
    call: &PendingCall,
    data: &Value,
    meta: &Value,
    is_error: bool,
    occurred_at: Option<String>,
) {
    let output = tool_result_text(data);
    let output_bytes = output.len() as u64;
    let command = call
        .arguments
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            call.arguments
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let cwd = meta
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            call.arguments
                .get("workdir")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| facts.workspace.clone());
    let run = CommandRun {
        id: format!("cmd-{call_id}"),
        command,
        cwd,
        started_at: call.started_at.clone(),
        completed_at: occurred_at,
        exit_code: None,
        status: if is_error { "failed" } else { "completed" }.to_owned(),
        output_preview: output_preview(&output),
        output_bytes,
        truncated: false,
        source: Some("bash".to_owned()),
    };
    upsert_command(facts, run);
    if !output.is_empty() {
        facts
            .command_outputs
            .push((format!("cmd-{call_id}"), output.into_bytes()));
    }
}

fn collect_write_artifact(facts: &mut Facts, call: &PendingCall, meta: &Value) {
    let Some(path) = call.arguments.get("file_path").and_then(Value::as_str) else {
        return;
    };
    let content = call
        .arguments
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let operation = meta
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("update");
    let change = match operation {
        "create" | "add" | "added" => "added",
        _ => "modified",
    };
    let has_diff = meta
        .get("diffs")
        .and_then(Value::as_array)
        .is_some_and(|diffs| !diffs.is_empty());
    let artifact_id = artifact_id(call.turn, path);
    let item = ArtifactItem {
        id: artifact_id.clone(),
        path: path.to_owned(),
        display_path: Some(path.to_owned()),
        change: change.to_owned(),
        additions: None,
        deletions: None,
        binary: false,
        oversized: false,
        has_diff,
        content_url: Some(content_url(&facts.session_id, &artifact_id)),
    };
    upsert_artifact(facts, item);
    facts.artifact_blobs.push(SurfaceArtifactBlob {
        artifact_id,
        path: path.to_owned(),
        change: change.to_owned(),
        // The write tool arguments carried the full file content.
        content: Some(content.as_bytes().to_vec()),
        diff: None,
    });
}

fn collect_edit_artifact(facts: &mut Facts, call: &PendingCall, meta: &Value, is_error: bool) {
    if is_error {
        return;
    }
    let Some(path) = call.arguments.get("file_path").and_then(Value::as_str) else {
        return;
    };
    let has_diff = meta
        .get("diffs")
        .and_then(Value::as_array)
        .is_some_and(|diffs| !diffs.is_empty());
    let artifact_id = artifact_id(call.turn, path);
    let item = ArtifactItem {
        id: artifact_id,
        path: path.to_owned(),
        display_path: Some(path.to_owned()),
        change: "modified".to_owned(),
        additions: None,
        deletions: None,
        binary: false,
        oversized: false,
        has_diff,
        // dsh's edit result carries no full file bytes and the disk diff shape was
        // not captured, so there is no honest content/diff URL yet.
        content_url: None,
    };
    upsert_artifact(facts, item);
}

fn upsert_artifact(facts: &mut Facts, item: ArtifactItem) {
    let section = facts
        .artifacts
        .get_or_insert_with(ArtifactsSection::default);
    if let Some(existing) = section.items.iter_mut().find(|entry| entry.id == item.id) {
        *existing = item;
        return;
    }
    if section.items.len() >= MAX_ARTIFACTS {
        return;
    }
    section.items.push(item);
}

fn collect_present_documents(facts: &mut Facts, call: &PendingCall) {
    let Some(files) = call.arguments.get("files").and_then(Value::as_array) else {
        return;
    };
    for file in files.iter().take(MAX_DOCUMENTS) {
        let Some(path) = file
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let description = file
            .get("description")
            .and_then(Value::as_str)
            .filter(|description| !description.is_empty());
        let title = description
            .map(str::to_owned)
            .unwrap_or_else(|| file_name(path));
        let digest = digest(format!("{path}|{title}").as_bytes());
        let id = format!("doc-{}-{digest:016x}", call.turn.unwrap_or(0));
        let documents = facts
            .documents
            .get_or_insert_with(DocumentsSection::default);
        if documents.items.iter().any(|entry| entry.id == id) {
            continue;
        }
        if documents.items.len() >= MAX_DOCUMENTS {
            break;
        }
        documents.items.push(DocumentItem {
            id,
            title: title.clone(),
            kind: "file".to_owned(),
            path: Some(path.to_owned()),
            url: None,
            mime: None,
            content_url: None,
            created_at: None,
        });
        facts.preview = Some(PreviewSection {
            kind: "document".to_owned(),
            url: None,
            title: Some(title),
            path: Some(path.to_owned()),
            status: "available".to_owned(),
            ..PreviewSection::default()
        });
    }
}

fn collect_message_images(facts: &mut Facts, data: &Value) {
    let Some(content) = data.get("content").and_then(Value::as_array) else {
        return;
    };
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        let Some(attachment) = block
            .get("attachment")
            .filter(|attachment| attachment.is_object())
        else {
            continue;
        };
        let Some(attachment_id) = attachment
            .get("attachmentId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let id = format!("img-{}", sanitize_id(attachment_id));
        let section = facts.images.get_or_insert_with(ImagesSection::default);
        if section.items.iter().any(|item| item.id == id) {
            continue;
        }
        if section.items.len() >= MAX_IMAGES {
            break;
        }
        let mime = attachment
            .get("mediaType")
            .and_then(Value::as_str)
            .filter(|mime| !mime.is_empty())
            .unwrap_or("application/octet-stream");
        section.items.push(ImageItem {
            id: id.clone(),
            mime: mime.to_owned(),
            width: attachment
                .get("width")
                .and_then(Value::as_u64)
                .map(|width| width.min(u64::from(u32::MAX)) as u32),
            height: attachment
                .get("height")
                .and_then(Value::as_u64)
                .map(|height| height.min(u64::from(u32::MAX)) as u32),
            name: attachment
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned),
            source: "user-attachment".to_owned(),
            content_url: image_url(&facts.session_id, &id),
        });
    }
}

// ---------------------------------------------------------------------------
// `session/list` projection values
// ---------------------------------------------------------------------------

fn collect_session_list_item(facts: &mut Facts, item: &Value) {
    let values = item
        .get("projections")
        .and_then(|projections| projections.get("values"))
        .unwrap_or(&Value::Null);

    if let Some(title) = values.get("title").and_then(Value::as_str) {
        facts.status.touched = true;
        facts.status.title = Some(title.to_owned());
    }
    if let Some(running) = item.get("running").and_then(Value::as_bool) {
        facts.status.touched = true;
        facts.status.running = Some(running);
    }
    if let Some(cwd) = item
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| {
            values
                .get("workingDirectory")
                .and_then(Value::as_str)
                .filter(|cwd| !cwd.is_empty())
        })
    {
        facts.status.touched = true;
        facts.status.cwd = Some(cwd.to_owned());
    }
    if let Some(active) = values
        .pointer("/userQuestions/active")
        .and_then(Value::as_array)
        && !active.is_empty()
    {
        facts.status.touched = true;
        facts.status.attention = Some("waitingForInput".to_owned());
    }

    collect_projection_todos(facts, values);
    collect_projection_goal(facts, values);
    collect_projection_plan(facts, values);
    collect_projection_model(facts, values);
    collect_projection_context(facts, values);
    collect_projection_subagents(facts, values);
    collect_projection_workspace(facts, item, values);
}

fn collect_projection_todos(facts: &mut Facts, values: &Value) {
    let Some(items) = values.get("todos").and_then(Value::as_array) else {
        return;
    };
    let todos: Vec<SurfaceTodo> = items
        .iter()
        .filter_map(|item| {
            let text = item
                .get("content")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())?;
            Some(SurfaceTodo {
                text: text.to_owned(),
                status: todo_status(
                    item.get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending"),
                ),
                priority: None,
            })
        })
        .collect();
    facts.todos = Some(TodosSection {
        items: todos,
        full_replace: true,
        ..TodosSection::default()
    });
}

fn collect_projection_goal(facts: &mut Facts, values: &Value) {
    let Some(goal) = values.get("goal").filter(|goal| goal.is_object()) else {
        return;
    };
    // `GoalProjection { goal, roundsStarted, … }` wraps the snapshot; accept the
    // bare snapshot too (both shapes are documented in REPORT §2.5).
    let snapshot = goal
        .get("goal")
        .filter(|snapshot| snapshot.is_object())
        .unwrap_or(goal);
    let Some(objective) = snapshot
        .get("objective")
        .and_then(Value::as_str)
        .filter(|objective| !objective.is_empty())
    else {
        return;
    };
    let phase = snapshot
        .get("phase")
        .or_else(|| snapshot.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("active");
    facts.goal = Some(GoalSection {
        goal: Some(SurfaceGoal {
            objective: objective.to_owned(),
            status: phase.to_owned(),
        }),
        phase: Some(phase.to_owned()),
        rounds_started: goal
            .get("roundsStarted")
            .or_else(|| snapshot.get("roundsStarted"))
            .and_then(Value::as_u64)
            .map(|rounds| rounds.min(u64::from(u32::MAX)) as u32),
        max_rounds: snapshot
            .get("maxGoalRounds")
            .or_else(|| snapshot.get("max_rounds"))
            .and_then(Value::as_u64)
            .map(|rounds| rounds.min(u64::from(u32::MAX)) as u32),
        blocked_reason: snapshot
            .get("blockedReason")
            .or_else(|| snapshot.get("blocked_reason"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        ..GoalSection::default()
    });
}

fn collect_projection_plan(facts: &mut Facts, values: &Value) {
    let Some(plan) = values.get("plan").filter(|plan| plan.is_object()) else {
        return;
    };
    facts.plan = Some(PlanSection {
        active: plan.get("active").and_then(Value::as_bool).unwrap_or(false),
        pending: plan
            .get("pending")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..PlanSection::default()
    });
}

fn collect_projection_model(facts: &mut Facts, values: &Value) {
    if let Some(selection) = values
        .get("modelSelection")
        .filter(|value| value.is_object())
    {
        let chosen = selection
            .get("next")
            .filter(|next| next.is_object() && next.get("model").is_some())
            .or_else(|| selection.get("lastUsed"));
        if let Some(chosen) = chosen.filter(|chosen| chosen.is_object()) {
            let section = facts.model.get_or_insert_with(ModelSection::default);
            if let Some(model) = chosen.get("model").and_then(Value::as_str) {
                section.model = Some(model.to_owned());
            }
            if let Some(provider) = chosen.get("provider").and_then(Value::as_str) {
                section.provider = Some(provider.to_owned());
            }
            if let Some(effort) = chosen.get("reasoningEffort").and_then(Value::as_str) {
                section.reasoning_effort = Some(effort.to_owned());
            }
        }
    }
    if let Some(mode) = values
        .pointer("/permissions/currentValue")
        .and_then(Value::as_str)
        .filter(|mode| !mode.is_empty())
    {
        let section = facts.model.get_or_insert_with(ModelSection::default);
        section.mode = Some(mode.to_owned());
    }
}

fn collect_projection_context(facts: &mut Facts, values: &Value) {
    if let Some(usage) = values.get("tokenUsage").filter(|usage| usage.is_object()) {
        let section = facts.context.get_or_insert_with(new_context_usage);
        merge_token_usage(section, usage);
    }
    if let Some(pressure) = values
        .get("contextPressure")
        .filter(|pressure| pressure.is_object())
    {
        let section = facts.context.get_or_insert_with(new_context_usage);
        if let Some(window) = pressure.get("contextWindow").and_then(Value::as_u64) {
            section.context_window = Some(window);
        }
        if let Some(used) = pressure
            .get("projectedTokens")
            .or_else(|| pressure.get("pressureTokens"))
            .and_then(Value::as_u64)
        {
            section.used_tokens = Some(used);
        }
    }
    if let Some(breakdown) = values
        .get("contextBreakdown")
        .filter(|breakdown| breakdown.is_object())
    {
        let rows = [
            ("system", "systemTokens"),
            ("tools", "toolsTokens"),
            ("messages", "messageTokens"),
        ];
        let breakdown: Vec<UsageBreakdown> = rows
            .into_iter()
            .filter_map(|(label, key)| {
                let tokens = breakdown.get(key).and_then(Value::as_u64)?;
                Some(UsageBreakdown {
                    label: label.to_owned(),
                    tokens,
                })
            })
            .collect();
        if !breakdown.is_empty() {
            let section = facts.context.get_or_insert_with(new_context_usage);
            section.breakdown = breakdown;
        }
    }
}

fn collect_projection_subagents(facts: &mut Facts, values: &Value) {
    let Some(catalog) = values.get("subagentCatalog").and_then(Value::as_array) else {
        return;
    };
    if catalog.is_empty() {
        return;
    }
    let timing = values.get("subagentTiming").cloned().unwrap_or(Value::Null);
    // `subagentTiming` is aggregate (`settledMs`, optional `active`); the catalog
    // has no per-agent status, so the status is an honest aggregate derivation.
    let any_active = timing
        .get("active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let settled = timing.get("settledMs").and_then(Value::as_u64).unwrap_or(0);
    let status = if any_active {
        "running"
    } else if settled > 0 {
        "completed"
    } else {
        "pending"
    };
    let tasks: Vec<SubagentTask> = catalog
        .iter()
        .take(MAX_SUBAGENTS)
        .filter_map(|entry| {
            let id = entry
                .get("id")
                .or_else(|| entry.get("agentId"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())?;
            Some(SubagentTask {
                id: id.to_owned(),
                name: entry
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                role: None,
                status: status.to_owned(),
                started_at: entry
                    .get("createdAt")
                    .and_then(Value::as_u64)
                    .and_then(epoch_ms_rfc3339),
                completed_at: None,
                summary: None,
                parent_id: entry
                    .get("parentId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                child_session_id: entry
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                transcript_url: None,
            })
        })
        .collect();
    if !tasks.is_empty() {
        facts.subagents = Some(SubagentsSection {
            tasks,
            ..SubagentsSection::default()
        });
    }
}

fn collect_projection_workspace(facts: &mut Facts, item: &Value, values: &Value) {
    let cwd = values
        .get("workingDirectory")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| item.get("cwd").and_then(Value::as_str));
    let worktree = values
        .pointer("/forgeWorktree/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(str::to_owned);
    if cwd.is_none() && worktree.is_none() {
        return;
    }
    let tree = facts
        .project_tree
        .get_or_insert_with(ProjectTreeSection::default);
    if let Some(cwd) = cwd {
        tree.cwd = Some(cwd.to_owned());
        if tree.roots.is_empty() {
            tree.roots.push(cwd.to_owned());
        }
    }
    if let Some(worktree) = worktree {
        tree.worktree = Some(worktree);
    }
    // `forgeWorktree` is the optional dsh forge bundle's structured worktree
    // projection; only used when the host git probe proved nothing (the probe is
    // fresher and badged `derived`).
    if facts.git.is_none()
        && let Some(worktree) = values
            .get("forgeWorktree")
            .filter(|worktree| worktree.is_object())
    {
        let path = worktree
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if path.is_some() || worktree.get("branch").is_some() {
            facts.git = Some(GitSection {
                is_repo: true,
                worktree: path,
                branch: worktree
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                upstream: None,
                ahead: None,
                behind: None,
                status_porcelain: None,
                changed: 0,
                staged: 0,
                untracked: 0,
                // Vendor forge projection: not host-derived, so no badge.
                derived_from: None,
                ..GitSection::default()
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Changed files (`workspace/changes` + `changes.summary`/`changes.diff`)
// ---------------------------------------------------------------------------

fn collect_changes(facts: &mut Facts, changes: &DshChanges) {
    let summary = &changes.summary;
    let turn = summary
        .get("turn")
        .and_then(Value::as_u64)
        .map(|turn| turn.min(u64::from(u32::MAX)) as u32)
        .unwrap_or(changes.turn);
    facts.turn_hint = Some(turn);
    let files = summary
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut items: Vec<ArtifactItem> = Vec::new();
    let mut blobs: Vec<SurfaceArtifactBlob> = Vec::new();
    let capped = files.len() > MAX_ARTIFACTS;
    for (index, file) in files.iter().take(MAX_ARTIFACTS).enumerate() {
        let Some(path) = file.get("path").and_then(Value::as_str) else {
            continue;
        };
        let diff = changes.diffs.get(index);
        let unified = diff.and_then(|diff| unified_diff(path, diff));
        let binary = diff
            .and_then(|diff| diff.get("kind"))
            .and_then(Value::as_str)
            == Some("binary");
        let oversized = diff
            .and_then(|diff| diff.get("kind"))
            .and_then(Value::as_str)
            == Some("oversized");
        let additions = file
            .get("added")
            .or_else(|| file.get("additions"))
            .and_then(Value::as_u64)
            .map(|added| added.min(u64::from(u32::MAX)) as u32);
        let deletions = file
            .get("deleted")
            .or_else(|| file.get("deletions"))
            .and_then(Value::as_u64)
            .map(|deleted| deleted.min(u64::from(u32::MAX)) as u32);
        let artifact_id = format!("art-{turn}-{index}");
        let change = infer_change(additions, deletions, binary);
        let item = ArtifactItem {
            id: artifact_id.clone(),
            path: path.to_owned(),
            display_path: file
                .get("display")
                .and_then(Value::as_str)
                .map(str::to_owned),
            change: change.to_owned(),
            additions,
            deletions,
            binary,
            oversized,
            has_diff: unified.is_some(),
            content_url: Some(content_url(&facts.session_id, &artifact_id)),
        };
        blobs.push(SurfaceArtifactBlob {
            artifact_id,
            path: path.to_owned(),
            change: change.to_owned(),
            // The changed-file summary proves the diff, not the full file bytes:
            // `None` makes `?as=content` answer artifactNotFound instead of
            // fabricating an empty file, while `?as=diff` keeps working.
            content: None,
            diff: unified,
        });
        items.push(item);
    }
    if items.is_empty() {
        return;
    }
    facts.artifacts = Some(ArtifactsSection {
        items,
        total_additions: summary
            .get("added")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        total_deletions: summary
            .get("deleted")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        truncated: capped,
        ..ArtifactsSection::default()
    });
    facts.artifact_blobs.extend(blobs);
}

fn infer_change(additions: Option<u32>, deletions: Option<u32>, binary: bool) -> &'static str {
    if binary {
        return "modified";
    }
    match (additions.unwrap_or(0), deletions.unwrap_or(0)) {
        (0, 0) => "modified",
        (_, 0) => "added",
        (0, _) => "deleted",
        (_, _) => "modified",
    }
}

/// Render the captured typed hunks as unified diff text (`changes.diff` returns
/// hunks, not a unified string; the mapping is a faithful rendering, never new
/// additions/deletions).
fn unified_diff(path: &str, diff: &Value) -> Option<String> {
    if diff.get("kind").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let display = diff
        .get("display")
        .or_else(|| diff.get("path"))
        .and_then(Value::as_str)
        .unwrap_or(path);
    let hunks = diff.get("hunks")?.as_array()?;
    let mut out = String::new();
    out.push_str("--- a/");
    out.push_str(display);
    out.push('\n');
    out.push_str("+++ b/");
    out.push_str(display);
    out.push('\n');
    for hunk in hunks {
        let old_start = hunk.get("oldStart").and_then(Value::as_u64).unwrap_or(0);
        let old_lines = hunk.get("oldLines").and_then(Value::as_u64).unwrap_or(0);
        let new_start = hunk.get("newStart").and_then(Value::as_u64).unwrap_or(0);
        let new_lines = hunk.get("newLines").and_then(Value::as_u64).unwrap_or(0);
        out.push_str(&format!(
            "@@ -{old_start},{old_lines} +{new_start},{new_lines} @@\n"
        ));
        if let Some(lines) = hunk.get("lines").and_then(Value::as_array) {
            for line in lines {
                if let Some(line) = line.as_str() {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Account balance -> Cost (credits only, never synthesized USD)
// ---------------------------------------------------------------------------

fn collect_account_balance(facts: &mut Facts, balance: &Value) {
    let status = balance.get("status").and_then(Value::as_str);
    if status != Some("ready") {
        return;
    }
    let mut parts: Vec<String> = Vec::new();
    for wallet in balance
        .get("value")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(part) = wallet_label(wallet, "") {
            parts.push(part);
        }
    }
    for wallet in balance
        .get("bonusWallets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(part) = wallet_label(wallet, " (bonus)") {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        return;
    }
    facts.cost = Some(CostSection {
        // dsh only exposes an account wallet balance, never a per-session USD
        // cost: keep `totalUsd` absent instead of converting tokens or balances.
        total_usd: None,
        currency: None,
        estimated: None,
        credits_balance: Some(parts.join(" · ")),
        quota: Vec::new(),
        turn_costs: Vec::new(),
        cost_source: "vendor".to_owned(),
        ..CostSection::default()
    });
}

fn wallet_label(wallet: &Value, suffix: &str) -> Option<String> {
    let currency = wallet
        .get("currency")
        .and_then(Value::as_str)
        .filter(|currency| !currency.is_empty())?;
    let balance = match wallet.get("balance")? {
        Value::String(balance) => balance.clone(),
        Value::Number(balance) => balance.to_string(),
        _ => return None,
    };
    Some(format!("{currency} {balance}{suffix}"))
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn tool_result_text(data: &Value) -> String {
    let mut text = String::new();
    if let Some(content) = data.pointer("/message/content").and_then(Value::as_array) {
        for item in content {
            if item.get("type").and_then(Value::as_str) == Some("text")
                && let Some(part) = item.get("text").and_then(Value::as_str)
            {
                text.push_str(part);
            }
        }
    }
    text
}

fn output_preview(output: &str) -> String {
    output.chars().take(MAX_OUTPUT_PREVIEW_CHARS).collect()
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// Keep an opaque vendor id URL-path safe (`/api/v1/.../images/{id}`).
fn sanitize_id(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect()
}

/// FNV-1a 64-bit: dependency-free deterministic digest for artifact/document ids
/// and the adapter's payload dedupe keys.
pub(crate) fn digest(bytes: &[u8]) -> u64 {
    digest_parts(&[bytes])
}

/// [`digest`] over a sequence of byte slices (no intermediate allocation).
pub(crate) fn digest_parts(parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in *part {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn artifact_id(turn: Option<u32>, path: &str) -> String {
    format!("art-{}-{:016x}", turn.unwrap_or(0), digest(path.as_bytes()))
}

fn content_url(session_id: &str, artifact_id: &str) -> String {
    format!("/api/v1/sessions/{session_id}/surface/content/{artifact_id}")
}

fn image_url(session_id: &str, image_id: &str) -> String {
    format!("/api/v1/sessions/{session_id}/surface/images/{image_id}")
}

/// dsh journal times are epoch milliseconds; render RFC3339 for the contract.
fn epoch_ms_rfc3339(milliseconds: u64) -> Option<String> {
    let seconds = i64::try_from(milliseconds / 1000).ok()?;
    let nanoseconds = u32::try_from(milliseconds % 1000).ok()? * 1_000_000;
    let datetime = OffsetDateTime::from_unix_timestamp(seconds)
        .ok()?
        .replace_nanosecond(nanoseconds)
        .ok()?;
    datetime.format(&Rfc3339).ok()
}

// ---------------------------------------------------------------------------
// Tests (fixtures: `tests/fixtures/surface/`, provenance in its README)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn records(raw: &str) -> Vec<Value> {
        serde_json::from_str(raw).expect("fixture json array")
    }

    fn value(raw: &str) -> Value {
        serde_json::from_str(raw).expect("fixture json value")
    }

    fn frames(records: Vec<Value>) -> DshSurfaceFrames {
        DshSurfaceFrames {
            workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
            journal_records: records,
            ..DshSurfaceFrames::default()
        }
    }

    fn events(items: &[SurfaceIngestItem]) -> Vec<&SurfaceEvent> {
        items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Event(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    fn event_section(
        items: &[SurfaceIngestItem],
        kind: SurfaceSectionKind,
    ) -> Option<&SurfaceSectionEvent> {
        items.iter().find_map(|item| match item {
            SurfaceIngestItem::Event(event) if event.kind.kind() == kind => Some(&event.kind),
            _ => None,
        })
    }

    macro_rules! section_of {
        ($items:expr, $kind:expr, $variant:ident) => {
            event_section($items, $kind).and_then(|section| match section {
                SurfaceSectionEvent::$variant(inner) => Some(inner),
                _ => None,
            })
        };
    }

    fn command_output(items: &[SurfaceIngestItem]) -> Vec<(String, Vec<u8>)> {
        items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::CommandOutput {
                    command_id, chunk, ..
                } => Some((command_id.clone(), chunk.clone())),
                _ => None,
            })
            .collect()
    }

    fn artifact_blobs(items: &[SurfaceIngestItem]) -> Vec<SurfaceArtifactBlob> {
        items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Artifact { artifact, .. } => Some(artifact.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn open_emits_chrome_project_tree_and_status_baseline() {
        let frames = DshSurfaceFrames {
            workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
            ..DshSurfaceFrames::default()
        };
        let items = ingest_dsh_open("session-fixture", &frames);
        let chrome =
            section_of!(&items, SurfaceSectionKind::Chrome, Chrome).expect("chrome section");
        assert_eq!(chrome.surface, "tabs");
        assert_eq!(chrome.tabs.len(), 8);
        for kind in [
            "files",
            "terminal",
            "text",
            "plan",
            "changes-review",
            "subagentchat",
        ] {
            assert!(
                chrome.tabs.iter().any(|tab| tab.kind == kind),
                "missing dsh tab {kind}"
            );
        }
        let tree = section_of!(&items, SurfaceSectionKind::ProjectTree, ProjectTree)
            .expect("project tree section");
        assert_eq!(tree.cwd.as_deref(), Some("/tmp/dsh-fixture-ws"));
        assert_eq!(tree.roots, vec!["/tmp/dsh-fixture-ws"]);
        let status = section_of!(&items, SurfaceSectionKind::SessionStatus, SessionStatus)
            .expect("status section");
        assert_eq!(status.activity, "unknown");
        assert_eq!(status.cwd.as_deref(), Some("/tmp/dsh-fixture-ws"));
    }

    #[test]
    fn todo_write_is_a_full_list_replace_and_goal_change_maps_phase() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/journal_todos_goal.json"
            ))),
        );
        let todos = section_of!(&items, SurfaceSectionKind::Todos, Todos).expect("todos section");
        // The second todo/write replaces the first list entirely.
        assert_eq!(todos.items.len(), 1);
        assert_eq!(todos.items[0].text, "Done");
        assert_eq!(todos.items[0].status, SurfaceTodoStatus::Completed);
        assert!(todos.full_replace);

        let goal = section_of!(&items, SurfaceSectionKind::Goal, Goal).expect("goal section");
        assert_eq!(
            goal.goal.as_ref().map(|goal| goal.objective.as_str()),
            Some("Land the fixture mapper")
        );
        assert_eq!(goal.phase.as_deref(), Some("active"));
        assert_eq!(goal.max_rounds, Some(3));
        assert_eq!(goal.rounds_started, Some(1));
    }

    #[test]
    fn request_header_and_context_map_model_context_and_mcp() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/journal_model_context.json"
            ))),
        );
        let model = section_of!(&items, SurfaceSectionKind::Model, Model).expect("model section");
        assert_eq!(model.model.as_deref(), Some("fixture-model"));
        assert_eq!(model.provider.as_deref(), Some("fixture-provider"));

        let context = section_of!(&items, SurfaceSectionKind::ContextUsage, ContextUsage)
            .expect("context section");
        assert_eq!(context.context_window, Some(1_000_000));
        assert_eq!(context.input_tokens, Some(1024));
        assert_eq!(context.output_tokens, Some(64));
        assert_eq!(context.cache_read_tokens, Some(256));
        assert_eq!(context.usage_source, "vendor");

        let mcp =
            section_of!(&items, SurfaceSectionKind::McpServers, McpServers).expect("mcp section");
        assert_eq!(mcp.servers.len(), 1);
        assert_eq!(mcp.servers[0].name, "fixture-server");
        assert_eq!(mcp.servers[0].status, "connected");
        assert_eq!(mcp.servers[0].tools, vec!["ping"]);
    }

    #[test]
    fn terminal_jobs_and_bash_results_carry_real_output_bytes() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/journal_terminal.json"
            ))),
        );
        let terminal =
            section_of!(&items, SurfaceSectionKind::Terminal, Terminal).expect("terminal section");
        assert_eq!(terminal.recent_commands.len(), 2);
        let first = terminal
            .recent_commands
            .iter()
            .find(|command| command.id == "cmd-call_fixture_bash_1")
            .expect("stable command id");
        assert_eq!(first.command, "printf 'hello\n'");
        assert_eq!(first.status, "completed");
        assert_eq!(first.exit_code, Some(0));
        assert_eq!(first.output_preview, "hello\n");
        assert_eq!(first.output_bytes, 6);
        assert_eq!(first.source.as_deref(), Some("bash"));
        let second = terminal
            .recent_commands
            .iter()
            .find(|command| command.id == "cmd-call_fixture_bash_2")
            .expect("failed command");
        assert_eq!(second.status, "failed");

        let outputs = command_output(&items);
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].0, "cmd-call_fixture_bash_1");
        assert_eq!(outputs[0].1, b"hello\n".to_vec());
        assert_eq!(outputs[1].1, b"command failed\n".to_vec());
    }

    #[test]
    fn write_tool_result_artifact_carries_captured_content_bytes() {
        let frames = frames(records(include_str!(
            "../tests/fixtures/surface/journal_artifacts_write.json"
        )));
        let items = ingest_dsh_surface("session-fixture", &frames);
        let artifacts = section_of!(&items, SurfaceSectionKind::Artifacts, Artifacts)
            .expect("artifacts section");
        assert_eq!(artifacts.items.len(), 1);
        let item = &artifacts.items[0];
        assert_eq!(item.path, "/tmp/dsh-fixture-ws/report.md");
        assert_eq!(item.change, "added");
        assert!(!item.binary);
        assert!(!item.oversized);
        assert!(!item.has_diff);
        let expected_url = format!(
            "/api/v1/sessions/session-fixture/surface/content/{}",
            item.id
        );
        assert_eq!(item.content_url.as_deref(), Some(expected_url.as_str()));
        let blobs = artifact_blobs(&items);
        assert_eq!(blobs.len(), 1);
        assert_eq!(blobs[0].artifact_id, item.id);
        assert_eq!(blobs[0].change, "added");
        assert_eq!(
            blobs[0].content.as_deref(),
            Some(b"# Fixture report\n\nFake content.\n".as_slice())
        );
        assert!(blobs[0].diff.is_none());

        // Deterministic ids: a second identical poll yields the same items.
        assert_eq!(items, ingest_dsh_surface("session-fixture", &frames));
    }

    #[test]
    fn workspace_changes_and_diff_summary_fill_artifacts_and_blobs() {
        let frames = DshSurfaceFrames {
            workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
            changes: Some(DshChanges {
                turn: 1,
                summary: value(include_str!(
                    "../tests/fixtures/surface/changes_summary.json"
                )),
                diffs: records(include_str!("../tests/fixtures/surface/changes_diff.json")),
            }),
            ..DshSurfaceFrames::default()
        };
        let items = ingest_dsh_surface("session-fixture", &frames);
        let artifacts = section_of!(&items, SurfaceSectionKind::Artifacts, Artifacts)
            .expect("artifacts section");
        assert_eq!(artifacts.items.len(), 2);
        assert_eq!(artifacts.total_additions, 4);
        assert_eq!(artifacts.total_deletions, 1);
        assert_eq!(artifacts.items[0].path, "report.md");
        assert_eq!(artifacts.items[0].change, "added");
        assert_eq!(artifacts.items[0].additions, Some(3));
        assert!(artifacts.items[0].has_diff);
        assert_eq!(artifacts.items[1].path, "src/app.py");
        assert_eq!(artifacts.items[1].change, "modified");
        assert_eq!(artifacts.items[1].additions, Some(1));
        assert_eq!(artifacts.items[1].deletions, Some(1));

        let blobs = artifact_blobs(&items);
        assert_eq!(blobs.len(), 2);
        assert!(
            blobs[0].content.is_none(),
            "diff-only changes artifact must not fabricate empty file bytes"
        );
        let diff = blobs[0].diff.as_deref().expect("unified diff");
        assert!(diff.contains("--- a/report.md"));
        assert!(diff.contains("+++ b/report.md"));
        assert!(diff.contains("@@ -1,0 +1,3 @@"));
        assert!(diff.contains("+# Fixture report"));
        assert_eq!(blobs[0].artifact_id, artifacts.items[0].id);
    }

    #[test]
    fn plan_mode_event_maps_and_projection_overrides_pending() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/journal_plan.json"
            ))),
        );
        let plan = section_of!(&items, SurfaceSectionKind::Plan, Plan).expect("plan section");
        assert!(plan.active);
        assert!(!plan.pending);

        let mut frames = frames(Vec::new());
        frames.session_list_item = Some(value(include_str!(
            "../tests/fixtures/surface/session_list_item.json"
        )));
        let items = ingest_dsh_surface("session-fixture", &frames);
        let plan =
            section_of!(&items, SurfaceSectionKind::Plan, Plan).expect("projection plan section");
        assert!(plan.active);
        assert!(plan.pending);
    }

    #[test]
    fn session_list_projections_fill_context_model_status_todos_and_subagents() {
        let mut frames = frames(Vec::new());
        frames.session_list_item = Some(value(include_str!(
            "../tests/fixtures/surface/session_list_item.json"
        )));
        let items = ingest_dsh_surface("session-fixture", &frames);

        let context = section_of!(&items, SurfaceSectionKind::ContextUsage, ContextUsage)
            .expect("context section");
        assert_eq!(context.context_window, Some(1_000_000));
        assert_eq!(context.used_tokens, Some(5200));
        assert_eq!(context.input_tokens, Some(4096));
        assert_eq!(context.output_tokens, Some(512));
        assert_eq!(context.cache_read_tokens, Some(2048));
        assert_eq!(context.breakdown.len(), 3);

        let model = section_of!(&items, SurfaceSectionKind::Model, Model).expect("model section");
        assert_eq!(model.model.as_deref(), Some("fixture-model"));
        assert_eq!(model.mode.as_deref(), Some("workspace-write"));

        let status = section_of!(&items, SurfaceSectionKind::SessionStatus, SessionStatus)
            .expect("status section");
        assert_eq!(status.title.as_deref(), Some("Fixture session title"));
        assert_eq!(status.activity, "idle");
        assert!(!status.running);
        assert_eq!(status.cwd.as_deref(), Some("/tmp/dsh-fixture-ws"));

        let todos =
            section_of!(&items, SurfaceSectionKind::Todos, Todos).expect("projection todos");
        assert_eq!(todos.items.len(), 1);
        assert_eq!(todos.items[0].text, "Projection todo");

        let subagents = section_of!(&items, SurfaceSectionKind::Subagents, Subagents)
            .expect("subagents section");
        assert_eq!(subagents.tasks.len(), 1);
        assert_eq!(subagents.tasks[0].id, "sub-fixture-1");
        assert_eq!(subagents.tasks[0].name.as_deref(), Some("Fixture child"));
        assert_eq!(subagents.tasks[0].status, "completed");
        assert!(subagents.tasks[0].started_at.is_some());
    }

    #[test]
    fn cost_is_credits_only_and_never_synthesizes_usd() {
        let mut frames = frames(Vec::new());
        frames.account_balance = Some(value(include_str!(
            "../tests/fixtures/surface/account_balance.json"
        )));
        let items = ingest_dsh_surface("session-fixture", &frames);
        let cost = section_of!(&items, SurfaceSectionKind::Cost, Cost).expect("cost section");
        assert_eq!(cost.total_usd, None, "never synthesize USD");
        assert_eq!(cost.currency, None);
        assert_eq!(cost.estimated, None);
        assert!(cost.quota.is_empty());
        assert!(cost.turn_costs.is_empty());
        assert_eq!(cost.cost_source, "vendor");
        let credits = cost.credits_balance.as_deref().expect("credits");
        assert!(credits.contains("USD 12.3400000000"), "{credits}");
        assert!(credits.contains("CNY -0.0100000000"), "{credits}");
        assert!(credits.contains("(bonus)"), "{credits}");
    }

    #[test]
    fn mcp_config_entries_and_tool_names_map_to_servers() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/header_mcp.json"
            ))),
        );
        let mcp =
            section_of!(&items, SurfaceSectionKind::McpServers, McpServers).expect("mcp section");
        assert_eq!(mcp.servers.len(), 2);
        let stdio = mcp
            .servers
            .iter()
            .find(|server| server.name == "fixture-stdio")
            .expect("stdio server");
        assert_eq!(stdio.transport, "stdio");
        assert_eq!(stdio.status, "connected");
        assert_eq!(stdio.tools, vec!["echo", "ping"]);
        let http = mcp
            .servers
            .iter()
            .find(|server| server.name == "fixture-http")
            .expect("http server");
        assert_eq!(http.transport, "http");
        assert_eq!(http.status, "pending", "config alone proves no connection");
    }

    #[test]
    fn present_tool_maps_documents_and_document_preview() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/documents_present.json"
            ))),
        );
        let documents = section_of!(&items, SurfaceSectionKind::Documents, Documents)
            .expect("documents section");
        assert_eq!(documents.items.len(), 1);
        assert_eq!(documents.items[0].title, "Fixture deliverable");
        assert_eq!(documents.items[0].kind, "file");
        assert_eq!(documents.items[0].path.as_deref(), Some("report.md"));
        let preview =
            section_of!(&items, SurfaceSectionKind::Preview, Preview).expect("preview section");
        assert_eq!(preview.kind, "document");
        assert_eq!(preview.path.as_deref(), Some("report.md"));
        assert_eq!(preview.status, "available");
    }

    #[test]
    fn user_image_attachment_maps_image_metadata_and_url() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/images_attachment.json"
            ))),
        );
        let images =
            section_of!(&items, SurfaceSectionKind::Images, Images).expect("images section");
        assert_eq!(images.items.len(), 1);
        let image = &images.items[0];
        assert_eq!(image.id, "img-att-fixture-1");
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.width, Some(2));
        assert_eq!(image.height, Some(2));
        assert_eq!(image.name.as_deref(), Some("fixture.png"));
        assert_eq!(image.source, "user-attachment");
        assert_eq!(
            image.content_url,
            "/api/v1/sessions/session-fixture/surface/images/img-att-fixture-1"
        );
    }

    #[test]
    fn forge_worktree_projection_maps_git_and_project_tree_worktree() {
        let mut frames = DshSurfaceFrames {
            workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
            ..DshSurfaceFrames::default()
        };
        frames.session_list_item = Some(value(include_str!(
            "../tests/fixtures/surface/worktree_forge.json"
        )));
        let items = ingest_dsh_surface("session-fixture", &frames);
        let git = section_of!(&items, SurfaceSectionKind::Git, Git).expect("git section");
        assert!(git.is_repo);
        assert_eq!(git.worktree.as_deref(), Some("/tmp/dsh-fixture-wt"));
        assert_eq!(git.branch.as_deref(), Some("dsh-fixture1234"));
        assert_eq!(
            git.derived_from, None,
            "vendor forge data is not host-derived"
        );
        let tree = section_of!(&items, SurfaceSectionKind::ProjectTree, ProjectTree)
            .expect("project tree");
        assert_eq!(tree.cwd.as_deref(), Some("/tmp/dsh-fixture-wt"));
        assert_eq!(tree.worktree.as_deref(), Some("/tmp/dsh-fixture-wt"));
    }

    #[test]
    fn host_git_probe_section_is_emitted_verbatim_and_badged() {
        let git = GitSection {
            is_repo: true,
            worktree: Some("/tmp/dsh-fixture-ws".to_owned()),
            branch: Some("fixture-branch".to_owned()),
            changed: 2,
            untracked: 1,
            derived_from: Some("git status in /tmp/dsh-fixture-ws".to_owned()),
            ..GitSection::default()
        };
        let frames = DshSurfaceFrames {
            workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
            git: Some(git.clone()),
            ..DshSurfaceFrames::default()
        };
        let items = ingest_dsh_surface("session-fixture", &frames);
        let emitted = section_of!(&items, SurfaceSectionKind::Git, Git).expect("git section");
        assert_eq!(emitted, &git);
        assert_eq!(
            emitted.derived_from.as_deref(),
            Some("git status in /tmp/dsh-fixture-ws")
        );
    }

    #[test]
    fn journal_status_maps_title_turn_and_activity() {
        let items = ingest_dsh_surface(
            "session-fixture",
            &frames(records(include_str!(
                "../tests/fixtures/surface/journal_status.json"
            ))),
        );
        let status = section_of!(&items, SurfaceSectionKind::SessionStatus, SessionStatus)
            .expect("status section");
        assert_eq!(status.title.as_deref(), Some("Fixture session title"));
        assert_eq!(status.activity, "idle");
        let turn = status.turn.as_ref().expect("turn ref");
        assert_eq!(turn.turn_number, 2);
        assert_eq!(turn.step, Some(3));
        assert_eq!(turn.status, "completed");
    }

    #[test]
    fn emitted_sections_are_only_capability_visible_ones() {
        // A batch that touches many families at once.
        let mut all: Vec<Value> = Vec::new();
        for raw in [
            include_str!("../tests/fixtures/surface/journal_terminal.json"),
            include_str!("../tests/fixtures/surface/journal_todos_goal.json"),
            include_str!("../tests/fixtures/surface/journal_model_context.json"),
            include_str!("../tests/fixtures/surface/journal_status.json"),
            include_str!("../tests/fixtures/surface/journal_plan.json"),
            include_str!("../tests/fixtures/surface/journal_artifacts_write.json"),
            include_str!("../tests/fixtures/surface/documents_present.json"),
            include_str!("../tests/fixtures/surface/images_attachment.json"),
        ] {
            all.extend(records(raw));
        }
        let frames = frames(all);
        let items = ingest_dsh_surface("session-fixture", &frames);
        let kinds: Vec<SurfaceSectionKind> = events(&items)
            .iter()
            .map(|event| event.kind.kind())
            .collect();
        assert!(!kinds.is_empty());
        for kind in kinds {
            assert!(
                surface_capability(ADAPTER, kind).is_visible(),
                "{kind:?} must be visible for dsh"
            );
        }
        // dsh's matrix row is fully visible: every section is supported.
        for kind in SurfaceSectionKind::all() {
            assert!(
                surface_capability(ADAPTER, *kind).is_visible(),
                "{kind:?} is supported for dsh"
            );
        }
    }

    #[test]
    fn manifest_capabilities_advertise_exactly_the_visible_surface_sections() {
        let capabilities = pharos_api::surface_manifest_capabilities(ADAPTER);
        assert_eq!(capabilities.len(), SurfaceSectionKind::all().len());
        for kind in SurfaceSectionKind::all() {
            let entry = format!("surface:{}", kind.as_str());
            assert!(
                capabilities.iter().any(|capability| capability == &entry),
                "missing {entry}"
            );
        }
        for capability in &capabilities {
            assert!(capability.starts_with("surface:"));
        }
    }

    #[test]
    fn workspace_changes_marker_extracts_seq_and_turn() {
        let record = value(
            r#"{"type":"event","event":{"type":"workspace/changes","seq":78,"time":1700000000078,"data":{"turn":4}}}"#,
        );
        assert_eq!(dsh_workspace_changes_marker(&record), Some((78, 4)));
        let bare = value(r#"{"type":"workspace/changes","seq":9,"data":{"turn":1}}"#);
        assert_eq!(dsh_workspace_changes_marker(&bare), Some((9, 1)));
        let other = value(r#"{"type":"event","event":{"type":"turn/end","seq":80,"data":{}}}"#);
        assert_eq!(dsh_workspace_changes_marker(&other), None);
    }

    #[test]
    fn vendor_junk_never_panics_and_never_invents_sections() {
        let junk: Vec<Value> = vec![
            Value::Null,
            value("{}"),
            value("[]"),
            value(r#"{"type":"event"}"#),
            value(r#"{"type":"event","event":null}"#),
            value(r#"{"type":"event","event":{"type":""}}"#),
            value(
                r#"{"type":"event","event":{"type":"todo/write","data":{"todos":"not-an-array"}}}"#,
            ),
            value(r#"{"type":"event","event":{"type":"tool/result","data":{"message":{}}}}"#),
            value(
                r#"{"type":"event","event":{"type":"tool/call","data":{"callId":"c","name":"bash","arguments":"not json"}}}"#,
            ),
            value(r#"{"type":"event","event":{"type":"goal/change","data":{}}}"#),
            value(r#"{"type":"event","event":{"type":"assistant/message","data":{"usage":[]}}}"#),
            value(r#"{"type":"waterfall","event":"todo/write"}"#),
        ];
        for record in junk {
            let frames = DshSurfaceFrames {
                workspace: Some("/tmp/dsh-fixture-ws".to_owned()),
                journal_records: vec![record.clone()],
                session_list_item: Some(record.clone()),
                changes: Some(DshChanges {
                    turn: 0,
                    summary: record.clone(),
                    diffs: vec![record.clone()],
                }),
                account_balance: Some(record),
                ..DshSurfaceFrames::default()
            };
            let _ = ingest_dsh_surface("session-fixture", &frames);
        }
    }

    #[test]
    fn mux_event_frame_emits_only_the_changed_section() {
        // Captured `$events` forwarding shape for a journal-shaped event: only the
        // todo section must be emitted (no partial tree/status from this path).
        let frame = value(
            r#"{"type":"event","event":{"type":"todo/write","seq":20,"time":1700000000020,"data":{"todos":[{"content":"Mux todo","status":"pending"}]}}}"#,
        );
        let items = ingest_dsh_event_frame("session-fixture", &frame);
        let kinds: Vec<SurfaceSectionKind> = events(&items)
            .iter()
            .map(|event| event.kind.kind())
            .collect();
        assert_eq!(kinds, vec![SurfaceSectionKind::Todos]);
        let todos = section_of!(&items, SurfaceSectionKind::Todos, Todos).expect("todos section");
        assert_eq!(todos.items.len(), 1);
        assert_eq!(todos.items[0].text, "Mux todo");
    }

    #[test]
    fn ids_are_stable_across_replays() {
        let frames = frames(records(include_str!(
            "../tests/fixtures/surface/journal_terminal.json"
        )));
        let first = ingest_dsh_surface("session-fixture", &frames);
        let second = ingest_dsh_surface("session-fixture", &frames);
        assert_eq!(first, second);
        let ids: Vec<String> = command_output(&first)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            ids,
            vec![
                "cmd-call_fixture_bash_1".to_owned(),
                "cmd-call_fixture_bash_2".to_owned()
            ]
        );
    }
}
