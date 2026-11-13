//! Pure mapping from captured agy (Antigravity CLI) frames to right-panel ingest
//! items.
//!
//! Evidence base (REPORT §8.5):
//! - live ACP `initialize` result (`live/agy/acp-initialize-response.json`);
//! - ACP `session/update` frames — the ACP wire shape is evidenced by the live
//!   Cursor ACP capture; agy itself was not authenticated, so no live agy prompt
//!   turn exists (the mapper is ready for the authenticated transport);
//! - headless NDJSON (`init` / `step_update` / `result`, with `tool_info`,
//!   `subagent_info`, `usage`) and the statusLine JSON schema, both from the
//!   official docs snapshots under `evidence/docs/agy/**`.
//!
//! This module is IO-free: it consumes the JSON the transport already parsed and
//! emits [`pharos_api::SurfaceIngestItem`]s. Vendor field names live only here
//! (REPORT §9 layering). Every section event is a full replacement, so the mapper
//! keeps the accumulated section state for sections that arrive in several frames.
//!
//! Capability honesty: `todos` is **unverified** for agy (REPORT §3.1) and is
//! never emitted. Cost is only ever copied from a vendor `cost.total_usd`
//! field — tokens are never converted into dollars. `git` carries only what the
//! statusLine proves (`vcs.type` → `is_repo`); branch/porcelain are not captured
//! and stay `None`.

use std::collections::HashMap;

use pharos_api::{SurfaceArtifactBlob, SurfaceIngestItem};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, ChromeSection, CommandRun, ContextUsageSection, CostSection,
    GitSection, ModelSection, PlanEntry, PlanSection, ProjectTreeSection, QuotaWindow,
    StatusSection, SubagentTask, SubagentsSection, SurfaceEvent, SurfaceSectionEvent,
    TerminalSection,
};

/// Last N command runs kept in the section (older runs stay in the store log).
const MAX_RECENT_COMMANDS: usize = 64;
/// Last N artifact items kept in the section.
const MAX_ARTIFACTS: usize = 128;
/// Last N subagent tasks kept in the section.
const MAX_SUBAGENTS: usize = 64;
/// Characters of captured output kept in `CommandRun::output_preview`.
const MAX_OUTPUT_PREVIEW_CHARS: usize = 200;
/// Longest generated id; ids are path segments on the HTTP surface.
const MAX_ID_LEN: usize = 180;

/// Stable, URL-path-safe id from a vendor correlation id (deterministic replay).
fn stable_id(prefix: &str, raw: &str) -> String {
    let mut out = String::with_capacity(prefix.len() + raw.len().min(MAX_ID_LEN));
    out.push_str(prefix);
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
        if out.len() >= MAX_ID_LEN {
            break;
        }
    }
    if out.len() == prefix.len() {
        out.push_str("unknown");
    }
    out
}

/// Map a tool status onto the `CommandRun` wire vocabulary
/// (`pending | running | completed | failed`).
fn command_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("") {
        "running" | "ACTIVE" | "active" | "in_progress" | "inProgress" => "running".to_string(),
        "completed" | "complete" | "done" | "DONE" => "completed".to_string(),
        "failed" | "error" | "errored" | "cancelled" | "canceled" | "interrupted" => {
            "failed".to_string()
        }
        _ => "pending".to_string(),
    }
}

/// Map a tool status onto the `SubagentTask` wire vocabulary.
fn subagent_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("") {
        "running" | "ACTIVE" | "active" | "in_progress" | "inProgress" => "running".to_string(),
        "completed" | "complete" | "done" | "DONE" => "completed".to_string(),
        "failed" | "error" | "errored" => "failed".to_string(),
        "cancelled" | "canceled" | "interrupted" | "killed" => "cancelled".to_string(),
        _ => "pending".to_string(),
    }
}

/// Map an ACP plan entry status onto the union `PlanEntry` status vocabulary.
fn plan_entry_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("") {
        "in_progress" | "inProgress" | "active" | "running" => "inProgress".to_string(),
        "completed" | "complete" | "done" => "completed".to_string(),
        _ => "pending".to_string(),
    }
}

/// Map a statusLine `agent_state` onto `StatusSection::activity`.
fn activity_from_agent_state(raw: &str) -> &'static str {
    match raw {
        "idle" => "idle",
        "working" | "tool_use" | "reviewing" | "initializing" | "authenticating" => "working",
        "error" => "stopped",
        _ => "unknown",
    }
}

/// Map a headless `result.status` onto `StatusSection::activity`.
fn activity_from_run_status(raw: &str) -> &'static str {
    match raw.to_ascii_uppercase().as_str() {
        "SUCCESS" => "idle",
        "CANCELLED" | "CANCELED" | "INTERRUPTED" => "idle",
        "ERROR" | "FAILED" | "FAILURE" => "stopped",
        _ => "unknown",
    }
}

/// Map an ACP prompt `stopReason` onto `StatusSection::activity`.
fn activity_from_stop_reason(raw: &str) -> &'static str {
    match raw {
        "end_turn" | "stop" | "max_tokens" | "length" | "completed" | "cancelled"
        | "interrupted" | "cancel" => "idle",
        "error" | "failed" | "refusal" => "stopped",
        _ => "unknown",
    }
}

/// First `max_chars` characters of captured text (char-boundary safe).
fn preview_chars(bytes: &[u8], max_chars: usize) -> String {
    String::from_utf8_lossy(bytes).chars().take(max_chars).collect()
}

/// One mapped section payload wrapped as an ingest event.
fn section_event(session_id: &str, kind: SurfaceSectionEvent) -> SurfaceIngestItem {
    SurfaceIngestItem::Event(SurfaceEvent::new(session_id.to_string(), kind))
}

/// Captured path of a tool call (rawInput or first location).
fn tool_path(update: &serde_json::Value) -> Option<String> {
    if let Some(path) = update
        .pointer("/rawInput/path")
        .and_then(serde_json::Value::as_str)
        && !path.is_empty()
    {
        return Some(path.to_string());
    }
    update
        .pointer("/locations/0/path")
        .and_then(serde_json::Value::as_str)
        .filter(|path| !path.is_empty())
        .map(str::to_string)
}

/// A captured command from an ACP tool call (`kind: "execute"`).
fn tool_command(update: &serde_json::Value) -> Option<String> {
    update
        .pointer("/rawInput/command")
        .and_then(serde_json::Value::as_str)
        .filter(|command| !command.is_empty())
        .map(str::to_string)
}

/// A diff content block from an ACP tool update (`evidence/docs/acp/v1-schema.md`
/// §Diff: `newText` is the new file content, `oldText` the original content and
/// `null` for a new file).
struct CapturedDiff<'a> {
    path: Option<&'a str>,
    old_text: Option<&'a str>,
    new_text: Option<&'a str>,
}

fn captured_diff(update: &serde_json::Value) -> Option<CapturedDiff<'_>> {
    let blocks = update.get("content")?.as_array()?;
    blocks.iter().find_map(|block| {
        if block.get("type").and_then(serde_json::Value::as_str) != Some("diff") {
            return None;
        }
        Some(CapturedDiff {
            path: block.get("path").and_then(serde_json::Value::as_str),
            old_text: block.get("oldText").and_then(serde_json::Value::as_str),
            new_text: block.get("newText").and_then(serde_json::Value::as_str),
        })
    })
}

/// True when the captured old side is the vendor's "file did not exist" marker.
fn is_new_file_marker(old_text: Option<&str>) -> bool {
    matches!(
        old_text.map(str::trim),
        Some("/dev/null") | Some("- /dev/null") | Some("-- /dev/null")
    )
}

fn artifact_change(diff: &CapturedDiff<'_>) -> String {
    if is_new_file_marker(diff.old_text) {
        "added".to_string()
    } else {
        "modified".to_string()
    }
}

/// Render the captured ACP `oldText`/`newText` pair as a whole-file unified diff.
///
/// ACP defines the pair as the old/new *file contents*, so a single hunk from
/// line 1 is the truthful rendering: no lines and no line numbers are invented.
/// Returns `None` when there is no captured new content to render.
fn render_unified_diff(path: &str, diff: &CapturedDiff<'_>) -> Option<String> {
    let new_text = diff.new_text?;
    let old_text = if is_new_file_marker(diff.old_text) {
        None
    } else {
        diff.old_text
    };
    let old_lines: Vec<&str> = old_text
        .filter(|text| !text.is_empty())
        .map(|text| text.lines().collect())
        .unwrap_or_default();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut rendered = String::new();
    if old_text.is_some() {
        rendered.push_str("--- ");
        rendered.push_str(path);
    } else {
        rendered.push_str("--- /dev/null");
    }
    rendered.push('\n');
    rendered.push_str("+++ ");
    rendered.push_str(path);
    rendered.push('\n');
    let old_start = if old_lines.is_empty() { 0 } else { 1 };
    let new_start = if new_lines.is_empty() { 0 } else { 1 };
    rendered.push_str(&format!(
        "@@ -{old_start},{} +{new_start},{} @@\n",
        old_lines.len(),
        new_lines.len()
    ));
    for line in &old_lines {
        rendered.push('-');
        rendered.push_str(line);
        rendered.push('\n');
    }
    for line in &new_lines {
        rendered.push('+');
        rendered.push_str(line);
        rendered.push('\n');
    }
    Some(rendered)
}

/// agy session mapper: pure, IO-free, full-replace section state.
#[derive(Debug, Clone)]
pub struct AgySurfaceMapper {
    session_id: String,
    cwd: Option<String>,
    title: Option<String>,
    terminal: TerminalSection,
    commands: Vec<CommandRun>,
    captured_outputs: HashMap<String, ()>,
    artifacts: ArtifactsSection,
    artifacts_by_call: HashMap<String, String>,
    model: ModelSection,
    status: StatusSection,
    project_tree: ProjectTreeSection,
    subagents: Vec<SubagentTask>,
}

impl AgySurfaceMapper {
    /// New mapper for one Pharos session id.
    pub fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            cwd: None,
            title: None,
            terminal: TerminalSection::default(),
            commands: Vec::new(),
            captured_outputs: HashMap::new(),
            artifacts: ArtifactsSection::default(),
            artifacts_by_call: HashMap::new(),
            model: ModelSection::default(),
            status: StatusSection {
                activity: "unknown".to_string(),
                agent: Some("agy".to_string()),
                ..StatusSection::default()
            },
            project_tree: ProjectTreeSection::default(),
            subagents: Vec::new(),
        }
    }

    /// Session id this mapper belongs to.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Record the workspace cwd (from the `session/new` request or headless init).
    pub fn set_cwd(&mut self, cwd: Option<&str>) {
        if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
            self.cwd = Some(cwd.to_string());
        }
    }

    /// Map the ACP `initialize` result to host-owned panel chrome.
    ///
    /// ACP advertises no panel/tab model (REPORT §8.5: the App side panel is the
    /// design reference, not a wire surface), so this is an honest host-owned
    /// chrome section with no invented provider tabs.
    pub fn ingest_initialize_response(
        &mut self,
        _result: &serde_json::Value,
    ) -> Vec<SurfaceIngestItem> {
        let chrome = ChromeSection {
            surface: "host".to_string(),
            presentations: Vec::new(),
            tabs: Vec::new(),
            active: None,
            ..ChromeSection::default()
        };
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::Chrome(chrome),
        )]
    }

    /// Map an ACP `session/new` result (models/modes/configOptions) plus the
    /// workspace root we asked the agent to use.
    pub fn ingest_session_new(
        &mut self,
        result: &serde_json::Value,
        cwd: Option<&str>,
    ) -> Vec<SurfaceIngestItem> {
        self.set_cwd(cwd);
        let mut items = Vec::new();
        if let Some(cwd) = self.cwd.clone() {
            self.project_tree = ProjectTreeSection {
                roots: vec![cwd.clone()],
                cwd: Some(cwd),
                ..ProjectTreeSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::ProjectTree(self.project_tree.clone()),
            ));
        }
        if self.apply_model_result(result) {
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Model(self.model.clone()),
            ));
        }
        items
    }

    /// Map one ACP `session/update` payload.
    pub fn ingest_update(&mut self, update: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let mut items = Vec::new();
        let Some(kind) = update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str)
        else {
            return items;
        };
        match kind {
            "session_info_update" => self.on_session_info(update, &mut items),
            "tool_call" => self.on_tool_call(update, &mut items),
            "tool_call_update" => self.on_tool_call_update(update, &mut items),
            "plan" => self.on_plan(update, &mut items),
            "usage_update" => self.on_acp_usage(update, &mut items),
            "current_mode_update" => self.on_mode(update, &mut items),
            "config_option_update" => {
                if let Some(options) = update.get("configOptions")
                    && self.apply_config_options(options)
                {
                    items.push(section_event(
                        &self.session_id,
                        SurfaceSectionEvent::Model(self.model.clone()),
                    ));
                }
            }
            _ => {}
        }
        items
    }

    /// Map one headless NDJSON event (`init` / `step_update` / `result`).
    pub fn ingest_headless_event(&mut self, event: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let mut items = Vec::new();
        let Some(kind) = event.get("event").and_then(serde_json::Value::as_str) else {
            return items;
        };
        match kind {
            "init" => {
                let Some(init) = event.get("init") else {
                    return items;
                };
                if let Some(cwd) = init.get("cwd").and_then(serde_json::Value::as_str) {
                    self.set_cwd(Some(cwd));
                    if let Some(cwd) = self.cwd.clone() {
                        self.project_tree = ProjectTreeSection {
                            roots: vec![cwd.clone()],
                            cwd: Some(cwd),
                            ..ProjectTreeSection::default()
                        };
                        items.push(section_event(
                            &self.session_id,
                            SurfaceSectionEvent::ProjectTree(self.project_tree.clone()),
                        ));
                    }
                }
                if let Some(model) = init.get("model").and_then(serde_json::Value::as_str)
                    && !model.is_empty()
                {
                    self.model.model = Some(model.to_string());
                    items.push(section_event(
                        &self.session_id,
                        SurfaceSectionEvent::Model(self.model.clone()),
                    ));
                }
            }
            "step_update" => {
                let Some(step) = event.get("step_update") else {
                    return items;
                };
                self.on_headless_step(step, &mut items);
            }
            "result" => {
                let Some(result) = event.get("result") else {
                    return items;
                };
                self.on_headless_result(result, &mut items);
            }
            _ => {}
        }
        items
    }

    /// Map one statusLine JSON payload (official schema; only available if Pharos
    /// can read an interactive agy session's statusLine stdin feed).
    pub fn ingest_statusline(&mut self, payload: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let mut items = Vec::new();

        // cwd / workspace roots.
        let mut roots: Vec<String> = Vec::new();
        if let Some(cwd) = payload.get("cwd").and_then(serde_json::Value::as_str)
            && !cwd.is_empty()
        {
            self.cwd = Some(cwd.to_string());
            roots.push(cwd.to_string());
        }
        if let Some(workspace) = payload.get("workspace") {
            for key in ["current_dir", "project_dir"] {
                if let Some(dir) = workspace.get(key).and_then(serde_json::Value::as_str)
                    && !dir.is_empty()
                    && roots.iter().all(|root| root.as_str() != dir)
                {
                    roots.push(dir.to_string());
                }
            }
        }
        if !roots.is_empty() {
            self.project_tree = ProjectTreeSection {
                roots: roots.clone(),
                cwd: self.cwd.clone(),
                ..ProjectTreeSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::ProjectTree(self.project_tree.clone()),
            ));
        }

        // model {id, display_name, effort}.
        if let Some(model) = payload.get("model").filter(|model| model.is_object()) {
            let display = model
                .get("display_name")
                .and_then(serde_json::Value::as_str)
                .or_else(|| model.get("id").and_then(serde_json::Value::as_str));
            if let Some(display) = display.filter(|display| !display.is_empty()) {
                self.model.model = Some(display.to_string());
            }
            if let Some(effort) = model
                .get("effort")
                .and_then(serde_json::Value::as_str)
                .filter(|effort| !effort.is_empty())
            {
                self.model.reasoning_effort = Some(effort.to_string());
            }
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Model(self.model.clone()),
            ));
        }

        // context_window.
        if let Some(window) = payload
            .get("context_window")
            .filter(|window| window.is_object())
        {
            let usage = ContextUsageSection {
                context_window: window
                    .get("context_window_size")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|size| *size > 0),
                input_tokens: window
                    .get("total_input_tokens")
                    .and_then(serde_json::Value::as_u64),
                output_tokens: window
                    .get("total_output_tokens")
                    .and_then(serde_json::Value::as_u64),
                cache_read_tokens: window
                    .pointer("/current_usage/cache_read_input_tokens")
                    .and_then(serde_json::Value::as_u64),
                cache_write_tokens: window
                    .pointer("/current_usage/cache_creation_input_tokens")
                    .and_then(serde_json::Value::as_u64),
                usage_source: "vendor".to_string(),
                ..ContextUsageSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::ContextUsage(usage),
            ));
        }

        // cost {total_usd, subagent_usd, estimated} + quota map.
        let cost_usd = payload
            .pointer("/cost/total_usd")
            .and_then(serde_json::Value::as_f64);
        let quota = payload
            .get("quota")
            .and_then(serde_json::Value::as_object)
            .map(|buckets| {
                buckets
                    .iter()
                    .map(|(label, bucket)| QuotaWindow {
                        label: label.clone(),
                        used_percent: bucket
                            .get("remaining_fraction")
                            .and_then(serde_json::Value::as_f64)
                            .map(|remaining| (1.0 - remaining) * 100.0),
                        window_minutes: None,
                        resets_at: bucket
                            .get("reset_time")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                    })
                    .collect::<Vec<QuotaWindow>>()
            })
            .unwrap_or_default();
        if cost_usd.is_some() || !quota.is_empty() {
            let cost = CostSection {
                total_usd: cost_usd,
                currency: cost_usd.map(|_| "USD".to_string()),
                estimated: payload
                    .pointer("/cost/estimated")
                    .and_then(serde_json::Value::as_bool),
                quota,
                cost_source: "vendor".to_string(),
                ..CostSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Cost(cost),
            ));
        }

        // vcs {type} — only the repository kind is captured (no branch name).
        if payload
            .pointer("/vcs/type")
            .and_then(serde_json::Value::as_str)
            .filter(|kind| !kind.is_empty())
            .is_some()
        {
            let git = GitSection {
                is_repo: true,
                ..GitSection::default()
            };
            items.push(section_event(&self.session_id, SurfaceSectionEvent::Git(git)));
        }

        // subagents [{name, role, status}].
        if let Some(tasks) = payload
            .get("subagents")
            .and_then(serde_json::Value::as_array)
        {
            let mut touched = false;
            for (index, task) in tasks.iter().enumerate() {
                let name = task
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .filter(|name| !name.is_empty());
                let Some(name) = name else {
                    continue;
                };
                let id = stable_id(
                    "sub-agy-statusline-",
                    &format!("{index}-{name}"),
                );
                let entry = SubagentTask {
                    id: id.clone(),
                    name: Some(name.to_string()),
                    role: task
                        .get("role")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    status: subagent_status(
                        task.get("status").and_then(serde_json::Value::as_str),
                    ),
                    started_at: None,
                    completed_at: None,
                    summary: None,
                    parent_id: None,
                    child_session_id: None,
                    transcript_url: None,
                };
                self.upsert_subagent(entry);
                touched = true;
            }
            if touched {
                items.push(section_event(
                    &self.session_id,
                    SurfaceSectionEvent::Subagents(self.subagents_section()),
                ));
            }
        }

        // session status.
        let mut status = self.status.clone();
        status.agent = Some("agy".to_string());
        status.cwd = self.cwd.clone();
        if let Some(title) = payload
            .get("conversation_title")
            .and_then(serde_json::Value::as_str)
            .filter(|title| !title.is_empty())
        {
            self.title = Some(title.to_string());
            status.title = Some(title.to_string());
            status.display_title = Some(title.to_string());
        }
        if let Some(agent_state) = payload.get("agent_state").and_then(serde_json::Value::as_str)
        {
            status.activity = activity_from_agent_state(agent_state).to_string();
        }
        if payload
            .get("tool_confirmation_pending")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            status.activity = "needsHuman".to_string();
            status.attention = Some("waitingForApproval".to_string());
        } else if payload
            .get("pending_input_count")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            > 0
        {
            status.activity = "needsHuman".to_string();
            status.attention = Some("waitingForInput".to_string());
        }
        status.running = matches!(status.activity.as_str(), "working" | "needsHuman");
        self.status = status.clone();
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(status),
        ));

        items
    }

    /// Status update when a prompt is sent (the turn is now in flight).
    pub fn ingest_turn_started(&mut self) -> Vec<SurfaceIngestItem> {
        self.status.activity = "working".to_string();
        self.status.running = true;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("agy".to_string());
        self.status.title = self.title.clone();
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        )]
    }

    /// Map an ACP prompt/turn outcome onto the session status.
    pub fn ingest_turn_outcome(
        &mut self,
        raw_status: &str,
        vendor_error: Option<&str>,
    ) -> Vec<SurfaceIngestItem> {
        self.status.activity = activity_from_stop_reason(raw_status).to_string();
        self.status.running = false;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("agy".to_string());
        self.status.title = self.title.clone();
        if let Some(error) = vendor_error.filter(|error| !error.is_empty()) {
            self.status.last_error = Some(error.to_string());
        }
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        )]
    }

    /// Map any ACP JSON-RPC message the transport parsed (also accepts capture
    /// rows with a `frame` wrapper, used by replay helpers).
    pub fn ingest_frame(&mut self, frame: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let frame = frame
            .get("frame")
            .filter(|value| value.is_object())
            .unwrap_or(frame);
        if let Some(method) = frame.get("method").and_then(serde_json::Value::as_str) {
            if method != "session/update" {
                return Vec::new();
            }
            if let Some(session_id) = frame
                .pointer("/params/sessionId")
                .and_then(serde_json::Value::as_str)
                && session_id != self.session_id.as_str()
            {
                return Vec::new();
            }
            let update = frame
                .pointer("/params/update")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            return self.ingest_update(&update);
        }
        let Some(result) = frame.get("result") else {
            return Vec::new();
        };
        if result.get("agentCapabilities").is_some() {
            return self.ingest_initialize_response(result);
        }
        if result.get("sessionId").is_some() {
            return self.ingest_session_new(result, None);
        }
        if result.get("stopReason").is_some() {
            let stop_reason = result
                .get("stopReason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            return self.ingest_turn_outcome(stop_reason, None);
        }
        if (result.get("models").is_some() || result.get("modes").is_some())
            && self.apply_model_result(result)
        {
            return vec![section_event(
                &self.session_id,
                SurfaceSectionEvent::Model(self.model.clone()),
            )];
        }
        Vec::new()
    }

    // -- ACP handlers ------------------------------------------------------

    fn on_session_info(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        if let Some(title) = update
            .get("title")
            .and_then(serde_json::Value::as_str)
            .filter(|title| !title.is_empty())
        {
            self.title = Some(title.to_string());
            self.status.title = Some(title.to_string());
        }
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("agy".to_string());
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        ));
    }

    fn on_tool_call(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let Some(tool_call_id) = update
            .get("toolCallId")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let kind = update
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        match kind {
            "execute" => {
                let Some(command) = tool_command(update) else {
                    return;
                };
                let id = stable_id("cmd-", tool_call_id);
                let status = command_status(
                    update
                        .get("status")
                        .and_then(serde_json::Value::as_str),
                );
                let cwd = update
                    .pointer("/rawInput/workingDirectory")
                    .and_then(serde_json::Value::as_str)
                    .filter(|cwd| !cwd.is_empty())
                    .map(str::to_string)
                    .or_else(|| self.cwd.clone());
                self.upsert_command(id, command, cwd, status);
                items.push(section_event(
                    &self.session_id,
                    SurfaceSectionEvent::Terminal(self.terminal_section()),
                ));
            }
            "edit" => {
                let Some(path) = tool_path(update) else {
                    return;
                };
                let id = stable_id("art-", &path);
                self.artifacts_by_call
                    .insert(tool_call_id.to_string(), id.clone());
                self.upsert_artifact(id, path, "modified".to_string(), false);
                items.push(section_event(
                    &self.session_id,
                    SurfaceSectionEvent::Artifacts(self.artifacts.clone()),
                ));
            }
            _ => {}
        }
    }

    fn on_tool_call_update(
        &mut self,
        update: &serde_json::Value,
        items: &mut Vec<SurfaceIngestItem>,
    ) {
        let tool_call_id = update
            .get("toolCallId")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let status = command_status(
            update
                .get("status")
                .and_then(serde_json::Value::as_str),
        );
        let mut terminal_touched = false;
        if let Some(raw_output) = update.get("rawOutput") {
            let command_id = tool_call_id
                .as_deref()
                .map(|id| stable_id("cmd-", id));
            if let Some(command_id) = command_id
                && let Some(index) = self
                    .commands
                    .iter()
                    .position(|command| command.id == command_id)
            {
                let exit_code = raw_output
                    .get("exitCode")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok());
                let stdout = raw_output
                    .get("stdout")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let stderr = raw_output
                    .get("stderr")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let mut combined = Vec::with_capacity(stdout.len() + stderr.len());
                combined.extend_from_slice(stdout.as_bytes());
                combined.extend_from_slice(stderr.as_bytes());
                let first_capture = !self.captured_outputs.contains_key(&command_id);
                if first_capture && !combined.is_empty() {
                    self.captured_outputs.insert(command_id.clone(), ());
                    if let Some(command) = self.commands.get_mut(index) {
                        command.output_bytes = combined.len() as u64;
                        command.output_preview =
                            preview_chars(&combined, MAX_OUTPUT_PREVIEW_CHARS);
                    }
                    items.push(SurfaceIngestItem::CommandOutput {
                        session_id: self.session_id.clone(),
                        command_id: command_id.clone(),
                        chunk: combined,
                    });
                }
                if let Some(command) = self.commands.get_mut(index) {
                    command.exit_code = exit_code;
                    command.status = status;
                }
                terminal_touched = true;
            }
        }

        let mut artifacts_touched = false;
        if let Some(diff) = captured_diff(update) {
            let artifact_id = tool_call_id
                .as_deref()
                .and_then(|id| self.artifacts_by_call.get(id).cloned())
                .or_else(|| diff.path.map(|path| stable_id("art-", path)));
            if let Some(artifact_id) = artifact_id {
                let path = diff
                    .path
                    .map(str::to_string)
                    .or_else(|| {
                        self.artifacts
                            .items
                            .iter()
                            .find(|item| item.id == artifact_id)
                            .map(|item| item.path.clone())
                    })
                    .unwrap_or_default();
                if !path.is_empty() {
                    let change = artifact_change(&diff);
                    // File bytes were not captured: `content: None` keeps the
                    // `?as=content` route honest while the rendered diff serves
                    // `?as=diff`.
                    if let Some(diff_text) = render_unified_diff(&path, &diff) {
                        items.push(SurfaceIngestItem::Artifact {
                            session_id: self.session_id.clone(),
                            artifact: SurfaceArtifactBlob {
                                artifact_id: artifact_id.clone(),
                                path: path.clone(),
                                change: change.clone(),
                                content: None,
                                diff: Some(diff_text),
                            },
                        });
                    }
                    self.upsert_artifact(artifact_id, path, change, true);
                    artifacts_touched = true;
                }
            }
        }

        if terminal_touched {
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Terminal(self.terminal_section()),
            ));
        }
        if artifacts_touched {
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Artifacts(self.artifacts.clone()),
            ));
        }
    }

    fn on_plan(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let Some(entries) = update.get("entries").and_then(serde_json::Value::as_array) else {
            return;
        };
        let plan_entries: Vec<PlanEntry> = entries
            .iter()
            .filter_map(|entry| {
                let step = entry
                    .get("content")
                    .and_then(serde_json::Value::as_str)
                    .filter(|step| !step.is_empty())?;
                Some(PlanEntry {
                    id: entry
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    step: step.to_string(),
                    status: plan_entry_status(
                        entry.get("status").and_then(serde_json::Value::as_str),
                    ),
                    explanation: entry
                        .get("explanation")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect();
        if plan_entries.is_empty() {
            return;
        }
        let plan = PlanSection {
            entries: plan_entries,
            active: true,
            pending: false,
            document: None,
            ..PlanSection::default()
        };
        items.push(section_event(&self.session_id, SurfaceSectionEvent::Plan(plan)));
    }

    fn on_acp_usage(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let used = update.get("used").and_then(serde_json::Value::as_u64);
        let size = update.get("size").and_then(serde_json::Value::as_u64);
        if used.is_none() && size.is_none() {
            return;
        }
        let usage = ContextUsageSection {
            context_window: size,
            used_tokens: used,
            usage_source: "vendor".to_string(),
            ..ContextUsageSection::default()
        };
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::ContextUsage(usage),
        ));
        // No agy-specific ACP cost frame is captured; cost is only mapped from the
        // statusLine `cost` object (vendor USD), never from tokens.
    }

    fn on_mode(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let Some(mode) = update
            .get("currentModeId")
            .and_then(serde_json::Value::as_str)
            .filter(|mode| !mode.is_empty())
        else {
            return;
        };
        self.model.mode = Some(mode.to_string());
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::Model(self.model.clone()),
        ));
    }

    fn on_headless_step(&mut self, step: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let conversation_id = step
            .get("conversation_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let step_index = step
            .get("step_index")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(-1);
        let state = step.get("state").and_then(serde_json::Value::as_str);
        let step_key = format!("{conversation_id}-{step_index}");

        if let Some(usage) = step.get("usage").filter(|usage| usage.is_object()) {
            let context = ContextUsageSection {
                input_tokens: usage
                    .get("input_tokens")
                    .and_then(serde_json::Value::as_u64),
                output_tokens: usage
                    .get("output_tokens")
                    .and_then(serde_json::Value::as_u64),
                reasoning_tokens: usage
                    .get("thinking_tokens")
                    .and_then(serde_json::Value::as_u64),
                cache_read_tokens: usage
                    .get("cache_read_tokens")
                    .and_then(serde_json::Value::as_u64),
                used_tokens: usage
                    .get("total_tokens")
                    .and_then(serde_json::Value::as_u64),
                usage_source: "vendor".to_string(),
                ..ContextUsageSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::ContextUsage(context),
            ));
        }

        if let Some(tool_info) = step.get("tool_info").filter(|info| info.is_object()) {
            let name = tool_info
                .get("name")
                .and_then(serde_json::Value::as_str)
                .or_else(|| step.get("tool_name").and_then(serde_json::Value::as_str))
                .unwrap_or("");
            if name == "run_command" {
                let parameters = tool_info.get("parameters");
                let command = parameters
                    .and_then(|params| {
                        params
                            .get("CommandLine")
                            .or_else(|| params.get("commandLine"))
                            .or_else(|| params.get("command"))
                    })
                    .and_then(serde_json::Value::as_str)
                    .filter(|command| !command.is_empty())
                    .map(str::to_string);
                if let Some(command) = command {
                    let output = tool_info
                        .get("output")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let failure = tool_info
                        .get("error")
                        .and_then(serde_json::Value::as_object);
                    let status = if failure.is_some() {
                        "failed".to_string()
                    } else {
                        command_status(state)
                    };
                    let id = stable_id("cmd-agy-", &step_key);
                    let output_bytes = output.len() as u64;
                    self.upsert_command(id.clone(), command, self.cwd.clone(), status);
                    if let Some(command) = self.commands.iter_mut().find(|c| c.id == id) {
                        command.output_bytes = output_bytes;
                        command.output_preview =
                            preview_chars(output.as_bytes(), MAX_OUTPUT_PREVIEW_CHARS);
                    }
                    if !output.is_empty() && !self.captured_outputs.contains_key(&id) {
                        self.captured_outputs.insert(id.clone(), ());
                        items.push(SurfaceIngestItem::CommandOutput {
                            session_id: self.session_id.clone(),
                            command_id: id.clone(),
                            chunk: output.as_bytes().to_vec(),
                        });
                    }
                    items.push(section_event(
                        &self.session_id,
                        SurfaceSectionEvent::Terminal(self.terminal_section()),
                    ));
                }
            }
        }

        if let Some(subagents) = step
            .get("subagent_info")
            .and_then(|info| info.get("subagents"))
            .and_then(serde_json::Value::as_array)
        {
                let mut touched = false;
                for (index, subagent) in subagents.iter().enumerate() {
                    let type_name = subagent
                        .get("type_name")
                        .and_then(serde_json::Value::as_str)
                        .filter(|name| !name.is_empty());
                    let conversation = subagent
                        .get("conversation_id")
                        .and_then(serde_json::Value::as_str)
                        .filter(|id| !id.is_empty());
                    let key = conversation
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{step_key}-{index}"));
                    let task = SubagentTask {
                        id: stable_id("sub-agy-", &key),
                        name: type_name.map(str::to_string),
                        role: subagent
                            .get("role")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                        status: subagent_status(state),
                        started_at: None,
                        completed_at: None,
                        summary: None,
                        parent_id: None,
                        child_session_id: conversation.map(str::to_string),
                        transcript_url: subagent
                            .get("log_uri")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                    };
                    self.upsert_subagent(task);
                    touched = true;
                }
                if touched {
                    items.push(section_event(
                        &self.session_id,
                        SurfaceSectionEvent::Subagents(self.subagents_section()),
                    ));
                }
        }
    }

    fn on_headless_result(
        &mut self,
        result: &serde_json::Value,
        items: &mut Vec<SurfaceIngestItem>,
    ) {
        if let Some(usage) = result.get("usage").filter(|usage| usage.is_object()) {
            let context = ContextUsageSection {
                input_tokens: usage
                    .get("input_tokens")
                    .and_then(serde_json::Value::as_u64),
                output_tokens: usage
                    .get("output_tokens")
                    .and_then(serde_json::Value::as_u64),
                reasoning_tokens: usage
                    .get("thinking_tokens")
                    .and_then(serde_json::Value::as_u64),
                cache_read_tokens: usage
                    .get("cache_read_tokens")
                    .and_then(serde_json::Value::as_u64),
                used_tokens: usage
                    .get("total_tokens")
                    .and_then(serde_json::Value::as_u64),
                usage_source: "vendor".to_string(),
                ..ContextUsageSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::ContextUsage(context),
            ));
        }
        let status = result
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        self.status.activity = activity_from_run_status(status).to_string();
        self.status.running = false;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("agy".to_string());
        self.status.title = self.title.clone();
        if let Some(error) = result
            .get("error")
            .and_then(serde_json::Value::as_str)
            .filter(|error| !error.is_empty())
        {
            self.status.last_error = Some(error.to_string());
        }
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        ));
    }

    // -- state helpers -----------------------------------------------------

    fn apply_model_result(&mut self, result: &serde_json::Value) -> bool {
        let mut touched = false;
        if let Some(models) = result.get("models") {
            if let Some(current) = models
                .get("currentModelId")
                .and_then(serde_json::Value::as_str)
                .filter(|model| !model.is_empty())
            {
                self.model.model = Some(current.to_string());
                touched = true;
            }
            if let Some(available) = models
                .get("availableModels")
                .and_then(serde_json::Value::as_array)
            {
                self.model.available_models = available
                    .iter()
                    .filter_map(|model| {
                        model
                            .get("modelId")
                            .or_else(|| model.get("name"))
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                touched = true;
            }
        }
        if let Some(modes) = result.get("modes") {
            if let Some(current) = modes
                .get("currentModeId")
                .and_then(serde_json::Value::as_str)
                .filter(|mode| !mode.is_empty())
            {
                self.model.mode = Some(current.to_string());
                touched = true;
            }
            if let Some(available) = modes
                .get("availableModes")
                .and_then(serde_json::Value::as_array)
            {
                self.model.available_modes = available
                    .iter()
                    .filter_map(|mode| {
                        mode.get("id")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                touched = true;
            }
        }
        if let Some(options) = result.get("configOptions")
            && self.apply_config_options(options)
        {
            touched = true;
        }
        touched
    }

    fn apply_config_options(&mut self, options: &serde_json::Value) -> bool {
        let Some(list) = options.as_array() else {
            return false;
        };
        let mut touched = false;
        for option in list {
            let id = option
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let current = option
                .get("currentValue")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty());
            let values: Vec<String> = option
                .get("options")
                .and_then(serde_json::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| {
                            value
                                .get("value")
                                .or_else(|| value.get("id"))
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            match id {
                "model" => {
                    if let Some(current) = current {
                        self.model.model = Some(current.to_string());
                        touched = true;
                    }
                    if !values.is_empty() {
                        self.model.available_models = values;
                        touched = true;
                    }
                }
                "mode" => {
                    if let Some(current) = current {
                        self.model.mode = Some(current.to_string());
                        touched = true;
                    }
                    if !values.is_empty() {
                        self.model.available_modes = values;
                        touched = true;
                    }
                }
                _ => {}
            }
        }
        touched
    }

    fn upsert_command(
        &mut self,
        id: String,
        command: String,
        cwd: Option<String>,
        status: String,
    ) {
        if let Some(existing) = self.commands.iter_mut().find(|item| item.id == id) {
            existing.command = command;
            existing.cwd = cwd;
            existing.status = status;
            return;
        }
        let run = CommandRun {
            id,
            command,
            cwd,
            status,
            source: Some("tool".to_string()),
            ..CommandRun::default()
        };
        if self.commands.len() >= MAX_RECENT_COMMANDS {
            self.commands.remove(0);
            self.terminal.truncated = true;
        }
        self.commands.push(run);
    }

    fn upsert_artifact(&mut self, id: String, path: String, change: String, has_diff: bool) {
        if let Some(existing) = self
            .artifacts
            .items
            .iter_mut()
            .find(|item| item.id == id)
        {
            existing.change = change;
            existing.has_diff |= has_diff;
            return;
        }
        let item = ArtifactItem {
            id,
            path,
            display_path: None,
            change,
            additions: None,
            deletions: None,
            binary: false,
            oversized: false,
            has_diff,
            content_url: None,
        };
        if self.artifacts.items.len() >= MAX_ARTIFACTS {
            self.artifacts.items.remove(0);
            self.artifacts.truncated = true;
        }
        self.artifacts.items.push(item);
    }

    fn upsert_subagent(&mut self, task: SubagentTask) {
        if let Some(existing) = self
            .subagents
            .iter_mut()
            .find(|existing| existing.id == task.id)
        {
            *existing = task;
            return;
        }
        if self.subagents.len() >= MAX_SUBAGENTS {
            self.subagents.remove(0);
        }
        self.subagents.push(task);
    }

    fn terminal_section(&self) -> TerminalSection {
        TerminalSection {
            sessions: Vec::new(),
            recent_commands: self.commands.clone(),
            truncated: self.terminal.truncated,
            ..TerminalSection::default()
        }
    }

    fn subagents_section(&self) -> SubagentsSection {
        SubagentsSection {
            tasks: self.subagents.clone(),
            ..SubagentsSection::default()
        }
    }
}

/// Replay helper: map a captured ACP frame sequence for one agy session.
pub fn ingest_agy_acp_events(
    session_id: &str,
    cwd: Option<&str>,
    frames: &[serde_json::Value],
) -> Vec<SurfaceIngestItem> {
    let mut mapper = AgySurfaceMapper::new(session_id);
    let mut items = Vec::new();
    for frame in frames {
        let inner = frame
            .get("frame")
            .filter(|value| value.is_object())
            .unwrap_or(frame);
        let Some(result) = inner.get("result") else {
            items.extend(mapper.ingest_frame(inner));
            continue;
        };
        if result.get("sessionId").is_some() {
            items.extend(mapper.ingest_session_new(result, cwd));
        } else {
            items.extend(mapper.ingest_frame(inner));
        }
    }
    items
}

/// Replay helper: map a headless NDJSON event sequence for one agy session.
pub fn ingest_agy_headless_events(
    session_id: &str,
    events: &[serde_json::Value],
) -> Vec<SurfaceIngestItem> {
    let mut mapper = AgySurfaceMapper::new(session_id);
    let mut items = Vec::new();
    for event in events {
        items.extend(mapper.ingest_headless_event(event));
    }
    items
}

/// Replay helper: map a statusLine JSON payload for one agy session.
pub fn ingest_agy_statusline(
    session_id: &str,
    payload: &serde_json::Value,
) -> Vec<SurfaceIngestItem> {
    let mut mapper = AgySurfaceMapper::new(session_id);
    mapper.ingest_statusline(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::session_surface::{
        SurfaceAdapterKind, SurfaceSectionKind, surface_capability,
    };

    fn parse_jsonl(text: &str) -> Vec<serde_json::Value> {
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn acp_frames() -> Vec<serde_json::Value> {
        parse_jsonl(include_str!(
            "../tests/fixtures/surface/agy-acp-session-updates.jsonl"
        ))
    }

    fn headless_events() -> Vec<serde_json::Value> {
        parse_jsonl(include_str!(
            "../tests/fixtures/surface/agy-headless-stream.jsonl"
        ))
    }

    fn statusline() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/surface/agy-statusline.json"
        ))
        .expect("statusline fixture")
    }

    fn initialize_response() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/surface/agy-acp-initialize-response.json"
        ))
        .expect("initialize fixture")
    }

    fn kinds(items: &[SurfaceIngestItem]) -> Vec<SurfaceSectionKind> {
        items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Event(event) => Some(event.kind.kind()),
                _ => None,
            })
            .collect()
    }

    fn last_section<'a>(
        items: &'a [SurfaceIngestItem],
        kind: SurfaceSectionKind,
    ) -> Option<&'a SurfaceSectionEvent> {
        items.iter().rev().find_map(|item| match item {
            SurfaceIngestItem::Event(event) if event.kind.kind() == kind => Some(&event.kind),
            _ => None,
        })
    }

    fn last_terminal(items: &[SurfaceIngestItem]) -> TerminalSection {
        match last_section(items, SurfaceSectionKind::Terminal) {
            Some(SurfaceSectionEvent::Terminal(section)) => section.clone(),
            _ => panic!("no terminal section emitted"),
        }
    }

    #[test]
    fn headless_run_command_maps_terminal_with_real_output_bytes() {
        let items = ingest_agy_headless_events("sess-agy-fake", &headless_events());
        let terminal = last_terminal(&items);
        assert_eq!(terminal.recent_commands.len(), 1);
        let command = &terminal.recent_commands[0];
        assert_eq!(command.command, "echo hello_headless_demo");
        assert_eq!(command.status, "completed");
        assert_eq!(command.id, "cmd-agy-conv-fake-1-4");
        assert_eq!(command.output_bytes, "hello_headless_demo\r\n".len() as u64);
        assert!(!command.output_preview.is_empty());

        let chunks: Vec<&Vec<u8>> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::CommandOutput { chunk, .. } => Some(chunk),
                _ => None,
            })
            .collect();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].as_slice(), b"hello_headless_demo\r\n");
    }

    #[test]
    fn acp_execute_plan_and_usage_map() {
        let items = ingest_agy_acp_events("sess-agy-fake", Some("/home/user/project"), &acp_frames());
        let terminal = last_terminal(&items);
        assert_eq!(terminal.recent_commands.len(), 1);
        assert_eq!(terminal.recent_commands[0].command, "git status && pwd");
        assert_eq!(terminal.recent_commands[0].exit_code, Some(0));

        match last_section(&items, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(artifacts)) => {
                assert_eq!(artifacts.items.len(), 1);
                assert_eq!(artifacts.items[0].path, "/home/user/project/src/lib.rs");
                assert_eq!(artifacts.items[0].change, "modified");
                assert!(artifacts.items[0].has_diff);
                assert_eq!(artifacts.items[0].content_url, None);
            }
            _ => panic!("no artifacts section emitted"),
        }
        // Diff-only artifact: the lazy `?as=diff` route gets the rendered
        // oldText/newText pair; the `?as=content` route stays honest
        // (`content: None`, never fabricated bytes).
        let blobs: Vec<&SurfaceArtifactBlob> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Artifact { artifact, .. } => Some(artifact),
                _ => None,
            })
            .collect();
        assert_eq!(blobs.len(), 1);
        let blob = blobs[0];
        assert!(blob.content.is_none());
        let diff = blob.diff.as_deref().expect("rendered diff");
        assert!(diff.starts_with("--- /home/user/project/src/lib.rs\n"));
        assert!(diff.contains("-fn main() {}"));
        assert!(diff.contains("+fn main() { println!(\"hi\"); }"));
        match last_section(&items, SurfaceSectionKind::Plan) {
            Some(SurfaceSectionEvent::Plan(plan)) => {
                assert_eq!(plan.entries.len(), 3);
                assert_eq!(plan.entries[0].status, "completed");
                assert_eq!(plan.entries[1].status, "inProgress");
                assert_eq!(plan.entries[2].status, "pending");
            }
            _ => panic!("no plan section emitted"),
        }

        match last_section(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(usage)) => {
                assert_eq!(usage.used_tokens, Some(1200));
                assert_eq!(usage.context_window, Some(1_000_000));
                assert_eq!(usage.usage_source, "vendor");
            }
            _ => panic!("no context usage emitted"),
        }
    }

    #[test]
    fn statusline_maps_model_context_cost_git_and_status() {
        let items = ingest_agy_statusline("sess-agy-fake", &statusline());
        match last_section(&items, SurfaceSectionKind::Model) {
            Some(SurfaceSectionEvent::Model(model)) => {
                assert_eq!(model.model.as_deref(), Some("Gemini 4 Argon (Medium)"));
                assert_eq!(model.reasoning_effort.as_deref(), Some("medium"));
            }
            _ => panic!("no model emitted"),
        }
        match last_section(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(usage)) => {
                assert_eq!(usage.context_window, Some(1_048_576));
                assert_eq!(usage.input_tokens, Some(88_244));
                assert_eq!(usage.output_tokens, Some(61_074));
                assert_eq!(usage.cache_read_tokens, Some(20_857));
            }
            _ => panic!("no context usage emitted"),
        }
        match last_section(&items, SurfaceSectionKind::Cost) {
            Some(SurfaceSectionEvent::Cost(cost)) => {
                assert_eq!(cost.total_usd, Some(0.4213));
                assert_eq!(cost.currency.as_deref(), Some("USD"));
                assert_eq!(cost.estimated, Some(false));
                assert_eq!(cost.quota.len(), 1);
                assert_eq!(cost.quota[0].label, "gemini-weekly");
                assert!(cost.quota[0].used_percent.is_some());
            }
            _ => panic!("no cost emitted"),
        }
        match last_section(&items, SurfaceSectionKind::Git) {
            Some(SurfaceSectionEvent::Git(git)) => {
                assert!(git.is_repo);
                assert_eq!(git.branch, None);
                assert_eq!(git.derived_from, None);
            }
            _ => panic!("no git emitted"),
        }
        let status = match last_section(&items, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(status)) => status.clone(),
            _ => panic!("no status emitted"),
        };
        assert_eq!(status.activity, "idle");
        assert_eq!(
            status.title.as_deref(),
            Some("Fake status line conversation")
        );
        assert!(!status.running);
        assert_eq!(status.agent.as_deref(), Some("agy"));
        // subagents from the statusLine array.
        match last_section(&items, SurfaceSectionKind::Subagents) {
            Some(SurfaceSectionEvent::Subagents(section)) => {
                assert_eq!(section.tasks.len(), 2);
                let statuses: Vec<&str> = section
                    .tasks
                    .iter()
                    .map(|task| task.status.as_str())
                    .collect();
                assert!(statuses.contains(&"completed"));
                assert!(statuses.contains(&"running"));
            }
            _ => panic!("no subagents emitted"),
        }
        // project tree comes from cwd/workspace.
        match last_section(&items, SurfaceSectionKind::ProjectTree) {
            Some(SurfaceSectionEvent::ProjectTree(tree)) => {
                assert_eq!(tree.cwd.as_deref(), Some("/home/user/project"));
            }
            _ => panic!("no project tree emitted"),
        }
    }

    #[test]
    fn headless_result_and_subagent_info_map() {
        let items = ingest_agy_headless_events("sess-agy-fake", &headless_events());
        match last_section(&items, SurfaceSectionKind::Subagents) {
            Some(SurfaceSectionEvent::Subagents(section)) => {
                assert_eq!(section.tasks.len(), 1);
                let task = &section.tasks[0];
                assert_eq!(task.id, "sub-agy-conv-fake-child-1");
                assert_eq!(task.name.as_deref(), Some("research"));
                assert_eq!(task.role.as_deref(), Some("researcher"));
                assert_eq!(task.status, "running");
                assert_eq!(
                    task.transcript_url.as_deref(),
                    Some("file:///tmp/fake-subagent.log")
                );
            }
            _ => panic!("no subagents emitted"),
        }
        let status = match last_section(&items, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(status)) => status.clone(),
            _ => panic!("no status emitted"),
        };
        assert_eq!(status.activity, "idle");
        assert!(!status.running);
        match last_section(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(usage)) => {
                assert_eq!(usage.used_tokens, Some(11_007));
                assert_eq!(usage.reasoning_tokens, Some(551));
            }
            _ => panic!("no context usage emitted"),
        }
    }

    #[test]
    fn initialize_capabilities_maps_host_chrome_without_invented_tabs() {
        let items = ingest_agy_acp_events(
            "sess-agy-fake",
            None,
            &[initialize_response()],
        );
        match last_section(&items, SurfaceSectionKind::Chrome) {
            Some(SurfaceSectionEvent::Chrome(chrome)) => {
                assert_eq!(chrome.surface, "host");
                assert!(chrome.tabs.is_empty());
                assert!(chrome.presentations.is_empty());
                assert_eq!(chrome.active, None);
            }
            _ => panic!("no chrome emitted"),
        }
    }

    #[test]
    fn turn_started_marks_status_working() {
        let mut mapper = AgySurfaceMapper::new("sess-agy-fake");
        mapper.set_cwd(Some("/home/user/project"));
        let items = mapper.ingest_turn_started();
        match last_section(&items, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(status)) => {
                assert_eq!(status.activity, "working");
                assert!(status.running);
                assert_eq!(status.cwd.as_deref(), Some("/home/user/project"));
            }
            _ => panic!("no status emitted"),
        }
    }

    #[test]
    fn todos_are_never_emitted_and_unsupported_sections_stay_hidden() {
        let mut all = Vec::new();
        all.extend(ingest_agy_acp_events(
            "sess-agy-fake",
            Some("/home/user/project"),
            &acp_frames(),
        ));
        all.extend(ingest_agy_headless_events("sess-agy-fake", &headless_events()));
        all.extend(ingest_agy_statusline("sess-agy-fake", &statusline()));
        all.extend(ingest_agy_acp_events(
            "sess-agy-fake",
            None,
            &[initialize_response()],
        ));
        for kind in kinds(&all) {
            assert!(
                surface_capability(SurfaceAdapterKind::Agy, kind).is_visible(),
                "{kind:?} is not visible for agy but was emitted"
            );
        }
        // agy/todos is unverified (REPORT §3.1): it must never appear.
        assert!(!kinds(&all).contains(&SurfaceSectionKind::Todos));
        // Artifact content bytes are never invented: ACP captures are diff-only.
        assert!(all.iter().all(|item| match item {
            SurfaceIngestItem::Artifact { artifact, .. } => artifact.content.is_none(),
            _ => true,
        }));
        // Every visible agy section must be reachable from at least one captured
        // or documented feed family; assert the mapped set.
        for expected in [
            SurfaceSectionKind::Chrome,
            SurfaceSectionKind::Terminal,
            SurfaceSectionKind::ProjectTree,
            SurfaceSectionKind::Git,
            SurfaceSectionKind::Artifacts,
            SurfaceSectionKind::Plan,
            SurfaceSectionKind::ContextUsage,
            SurfaceSectionKind::Cost,
            SurfaceSectionKind::Model,
            SurfaceSectionKind::Subagents,
            SurfaceSectionKind::SessionStatus,
        ] {
            assert!(
                kinds(&all).contains(&expected),
                "{expected:?} was not mapped from the agy fixtures"
            );
        }
    }

    #[test]
    fn statusline_never_synthesizes_usd_from_tokens() {
        let mut without_cost = statusline();
        if let Some(object) = without_cost.as_object_mut() {
            object.remove("cost");
            object.remove("quota");
        }
        let items = ingest_agy_statusline("sess-agy-fake", &without_cost);
        assert!(last_section(&items, SurfaceSectionKind::Cost).is_none());
        // Context tokens are still surfaced, but never turned into money.
        assert!(last_section(&items, SurfaceSectionKind::ContextUsage).is_some());

        // A cost object without a vendor total_usd is not turned into one.
        let mut no_total = statusline();
        if let Some(cost) = no_total.get_mut("cost").and_then(|cost| cost.as_object_mut()) {
            cost.remove("total_usd");
        }
        let items = ingest_agy_statusline("sess-agy-fake", &no_total);
        if let Some(SurfaceSectionEvent::Cost(cost)) =
            last_section(&items, SurfaceSectionKind::Cost)
        {
            // Quota is still vendor data, but total_usd stays absent.
            assert_eq!(cost.total_usd, None);
        }
    }

    #[test]
    fn malformed_frames_do_not_panic() {
        let mut mapper = AgySurfaceMapper::new("sess-agy-fake");
        for value in [
            serde_json::json!(null),
            serde_json::json!("garbage"),
            serde_json::json!([]),
            serde_json::json!({}),
            serde_json::json!({"method": "session/update", "params": {"update": 3}}),
            serde_json::json!({"event": "step_update", "step_update": {"tool_info": "nope"}}),
            serde_json::json!({"event": "result", "result": {"usage": 7, "status": 9}}),
            serde_json::json!({"result": {"sessionId": 1}}),
            serde_json::json!({"event": "what"}),
        ] {
            let _ = mapper.ingest_frame(&value);
            let _ = mapper.ingest_headless_event(&value);
            let _ = mapper.ingest_statusline(&value);
        }
    }

    #[test]
    fn headless_replay_ids_are_stable_and_path_safe() {
        let first = ingest_agy_headless_events("sess-agy-fake", &headless_events());
        let second = ingest_agy_headless_events("sess-agy-fake", &headless_events());
        let ids = |items: &[SurfaceIngestItem]| -> Vec<String> {
            items
                .iter()
                .filter_map(|item| match item {
                    SurfaceIngestItem::CommandOutput { command_id, .. } => {
                        Some(command_id.clone())
                    }
                    SurfaceIngestItem::Event(event) => match &event.kind {
                        SurfaceSectionEvent::Subagents(section) => {
                            section.tasks.first().map(|task| task.id.clone())
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        };
        assert_eq!(ids(&first), ids(&second));
        for id in ids(&first) {
            assert!(
                id.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')),
                "id {id} is not an URL path-safe segment"
            );
        }
    }
}
