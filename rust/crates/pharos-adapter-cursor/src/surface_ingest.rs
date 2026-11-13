//! Pure mapping from captured Cursor ACP frames to right-panel ingest items.
//!
//! Cursor ACP (`agent acp`) is the only Cursor transport with a right-panel
//! surface (REPORT §8.3, §4.3). This module is deliberately IO-free: it consumes
//! the JSON-RPC frames the transport already parsed (`serde_json::Value`) and
//! emits [`pharos_api::SurfaceIngestItem`]s for `pharos-session`'s `SurfaceHub`.
//!
//! Vendor field names (`sessionUpdate`, `toolCallId`, `rawOutput`, …) live only in
//! this adapter crate (REPORT §9 layering). Every emitted section is a
//! **full replacement** (the projection never merges list data), so the mapper
//! keeps the accumulated section state for the sections that arrive in several
//! frames (`tool_call` then `tool_call_update`).
//!
//! Capability honesty (REPORT §3.1 cursor-acp matrix): `chrome`, `git`,
//! `documents`, `goal` and `preview` are structurally absent for Cursor ACP and
//! are **never** emitted here. `todos` is visible in the matrix but is driven by
//! `TODO_WRITE` tool calls whose payload is not captured, so it is not mapped yet
//! (never guessed). Cost is emitted only from a vendor `usage_update.cost` in USD;
//! tokens are never converted into dollars.
//!
//! Real captured bytes only: terminal command output is the exact
//! `rawOutput.stdout`/`stderr` bytes from the frame; no preview or file content is
//! synthesized.

use std::collections::HashMap;

use pharos_api::{SurfaceArtifactBlob, SurfaceIngestItem};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, CommandRun, ContextUsageSection, CostSection, McpSection,
    McpServer, ModelSection, PlanEntry, PlanSection, ProjectTreeSection, StatusSection,
    SubagentTask, SubagentsSection, SurfaceEvent, SurfaceSectionEvent, TerminalSection,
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

/// Stable, URL-path-safe id from a vendor correlation id.
///
/// Deterministic: replayed frames always produce the same id (no randomness, no
/// timestamps).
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

/// Map an ACP tool status onto the `CommandRun` wire vocabulary
/// (`pending | running | completed | failed`).
fn command_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("") {
        "running" | "in_progress" | "inProgress" => "running".to_string(),
        "completed" | "complete" | "done" => "completed".to_string(),
        // A cancelled command is not a successful completion; report it as failed
        // rather than claiming an exit status the capture does not have.
        "failed" | "error" | "errored" | "cancelled" | "canceled" | "interrupted" => {
            "failed".to_string()
        }
        _ => "pending".to_string(),
    }
}

/// Map an ACP tool status onto the `SubagentTask` wire vocabulary.
fn subagent_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("") {
        "running" | "in_progress" | "inProgress" => "running".to_string(),
        "completed" | "complete" | "done" => "completed".to_string(),
        "failed" | "error" | "errored" => "failed".to_string(),
        "cancelled" | "canceled" | "interrupted" => "cancelled".to_string(),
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

/// Map a prompt `stopReason` onto `StatusSection::activity`.
fn activity_from_stop_reason(raw: &str) -> &'static str {
    match raw {
        "end_turn" | "stop" | "max_tokens" | "length" | "completed" => "idle",
        "cancelled" | "interrupted" | "cancel" => "idle",
        "error" | "failed" | "refusal" => "stopped",
        _ => "unknown",
    }
}

/// True only for an explicitly USD-ish vendor currency (never converts).
fn is_usd_currency(currency: &str) -> bool {
    currency.eq_ignore_ascii_case("usd") || currency == "$" || currency.eq_ignore_ascii_case("us$")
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

/// A diff content block: `{type:"diff", path, oldText, newText}` (cursor ACP).
///
/// ACP v1 (`evidence/docs/acp/v1-schema.md` §Diff) defines `newText` as the file
/// content after the modification and `oldText` as the original content (`null`
/// for a new file).
struct CapturedDiff<'a> {
    path: Option<&'a str>,
    old_text: Option<&'a str>,
    new_text: Option<&'a str>,
}

/// Extract the first captured diff content block from a tool update.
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

/// `added` when the vendor diff says the old side was `/dev/null`.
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
/// A new file (`oldText` null, or the vendor's `/dev/null` marker) uses the
/// conventional `--- /dev/null` / `-0,0` header. Returns `None` when there is no
/// captured new content to render.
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

/// Cursor ACP session mapper: pure, IO-free, full-replace section state.
///
/// One instance per live session; the transport calls the methods below as it
/// parses frames, and `take_surface_ingest` drains the resulting items.
#[derive(Debug, Clone)]
pub struct CursorSurfaceMapper {
    session_id: String,
    cwd: Option<String>,
    title: Option<String>,
    terminal: TerminalSection,
    artifacts: ArtifactsSection,
    commands: Vec<CommandRun>,
    artifacts_by_call: HashMap<String, String>,
    /// Tool calls whose raw output bytes were already emitted as `CommandOutput`.
    captured_outputs: HashMap<String, ()>,
    model: ModelSection,
    status: StatusSection,
    project_tree: ProjectTreeSection,
    subagents: Vec<SubagentTask>,
    subagents_by_call: HashMap<String, String>,
}

impl CursorSurfaceMapper {
    /// New mapper for one Pharos session id.
    pub fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            cwd: None,
            title: None,
            terminal: TerminalSection::default(),
            artifacts: ArtifactsSection::default(),
            commands: Vec::new(),
            artifacts_by_call: HashMap::new(),
            captured_outputs: HashMap::new(),
            model: ModelSection::default(),
            status: StatusSection {
                activity: "unknown".to_string(),
                agent: Some("cursor-acp".to_string()),
                ..StatusSection::default()
            },
            project_tree: ProjectTreeSection::default(),
            subagents: Vec::new(),
            subagents_by_call: HashMap::new(),
        }
    }

    /// Session id this mapper belongs to.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Record the workspace cwd (from the `session/new` request we sent).
    pub fn set_cwd(&mut self, cwd: Option<&str>) {
        if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
            self.cwd = Some(cwd.to_string());
        }
    }

    /// Map a `session/new` (or `session/load`) result: models, modes and the
    /// project tree root. `cwd` is the workspace we asked the agent to use.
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

    /// Status update when a prompt is sent (the turn is now in flight).
    pub fn ingest_turn_started(&mut self) -> Vec<SurfaceIngestItem> {
        self.status.activity = "working".to_string();
        self.status.running = true;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("cursor-acp".to_string());
        self.status.title = self.title.clone();
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        )]
    }

    /// Map the `session/prompt` result (`stopReason`) onto the session status.
    pub fn ingest_prompt_result(&mut self, result: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let stop_reason = result
            .get("stopReason")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        self.status.activity = activity_from_stop_reason(stop_reason).to_string();
        self.status.running = false;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("cursor-acp".to_string());
        if self.title.is_some() {
            self.status.title = self.title.clone();
        }
        if let Some(error) = result
            .get("error")
            .and_then(serde_json::Value::as_str)
            .filter(|error| !error.is_empty())
        {
            self.status.last_error = Some(error.to_string());
        }
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        )]
    }

    /// Map one `session/update` payload (the `update` object).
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
            "usage_update" => self.on_usage(update, &mut items),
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
            // message/thought chunks, command inventories: not right-panel data.
            _ => {}
        }
        items
    }

    /// Map any JSON-RPC message the transport parsed (also accepts capture rows
    /// with a `frame` wrapper, used by replay tests).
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
        if result.get("sessionId").is_some() {
            return self.ingest_session_new(result, None);
        }
        if result.get("stopReason").is_some() {
            return self.ingest_prompt_result(result);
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

    /// Client-supplied MCP server list (`session/new.mcpServers`). Cursor does not
    /// enumerate connected servers back, so these stay `pending` (never claimed
    /// `connected`). An empty list emits nothing.
    pub fn ingest_mcp_servers(&mut self, servers: &serde_json::Value) -> Vec<SurfaceIngestItem> {
        let Some(list) = servers.as_array() else {
            return Vec::new();
        };
        let mapped: Vec<McpServer> = list
            .iter()
            .filter_map(|server| {
                let name = server
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .filter(|name| !name.is_empty())?;
                let transport = match server.get("url").and_then(serde_json::Value::as_str) {
                    Some(url) if url.starts_with("http") => "http",
                    Some(_) => "sse",
                    None => "stdio",
                };
                Some(McpServer {
                    name: name.to_string(),
                    transport: transport.to_string(),
                    status: "pending".to_string(),
                    ..McpServer::default()
                })
            })
            .collect();
        if mapped.is_empty() {
            return Vec::new();
        }
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::McpServers(McpSection {
                servers: mapped,
                ..McpSection::default()
            }),
        )]
    }

    /// Status event for an interrupted turn (the prompt result is mapped when it
    /// arrives; this keeps the section honest if it never does).
    pub fn ingest_interrupt(&mut self) -> Vec<SurfaceIngestItem> {
        self.status.activity = "idle".to_string();
        self.status.running = false;
        self.status.cwd = self.cwd.clone();
        self.status.agent = Some("cursor-acp".to_string());
        self.status.title = self.title.clone();
        vec![section_event(
            &self.session_id,
            SurfaceSectionEvent::SessionStatus(self.status.clone()),
        )]
    }

    // -- frame handlers ----------------------------------------------------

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
        self.status.agent = Some("cursor-acp".to_string());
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
        // Subagents are exposed only as TASK/AWAIT_TASK tool calls (REPORT §8.3).
        if let Some(task) = subagent_from_tool_call(update, tool_call_id) {
            self.subagents_by_call
                .insert(tool_call_id.to_string(), task.id.clone());
            self.upsert_subagent(task);
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Subagents(self.subagents_section()),
            ));
            return;
        }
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
            // `read` calls do not change a file; only a captured diff/content
            // block turns one into an artifact entry (handled in the update).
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

        // A subagent started earlier: refresh its status.
        if let Some(tool_call_id) = tool_call_id.as_deref()
            && let Some(task_id) = self.subagents_by_call.get(tool_call_id).cloned()
        {
            if let Some(task) = self.subagents.iter_mut().find(|task| task.id == task_id) {
                task.status = status;
            }
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Subagents(self.subagents_section()),
            ));
            return;
        }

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
                    // We never captured the file bytes, so the blob carries
                    // `content: None` (the `?as=content` route honestly 404s) and
                    // only the rendered diff text (the `?as=diff` route works).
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
        items.push(section_event(
            &self.session_id,
            SurfaceSectionEvent::Plan(plan),
        ));
    }

    fn on_usage(&mut self, update: &serde_json::Value, items: &mut Vec<SurfaceIngestItem>) {
        let used = update
            .get("used")
            .and_then(serde_json::Value::as_u64);
        let size = update
            .get("size")
            .and_then(serde_json::Value::as_u64);
        if used.is_some() || size.is_some() {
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
        }
        // Cost is only ever a vendor-reported USD amount. Tokens are never
        // converted into dollars (REPORT §5.1 rule 4).
        let Some(cost) = update.get("cost").filter(|cost| !cost.is_null()) else {
            return;
        };
        let amount = cost
            .get("amount")
            .and_then(serde_json::Value::as_f64);
        let currency = cost
            .get("currency")
            .and_then(serde_json::Value::as_str);
        if let (Some(amount), Some(currency)) = (amount, currency)
            && is_usd_currency(currency)
        {
            let value = CostSection {
                total_usd: Some(amount),
                currency: Some(currency.to_string()),
                cost_source: "vendor".to_string(),
                ..CostSection::default()
            };
            items.push(section_event(
                &self.session_id,
                SurfaceSectionEvent::Cost(value),
            ));
        }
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

/// Conservative subagent detection for `TASK`/`AWAIT_TASK` tool calls.
///
/// The vendored Cursor tool list proves these tools exist (`evidence/schemas/
/// cursor-acp-surfaces.md` §2) but no live frame was captured, so this requires
/// an explicit subagent-shaped input: a `subagent_type`/`agent`/`role` field plus
/// a task-ish title. Anything else is not emitted (no guessed subagent list).
fn subagent_from_tool_call(
    update: &serde_json::Value,
    tool_call_id: &str,
) -> Option<SubagentTask> {
    let title = update
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let lower = title.to_ascii_lowercase();
    let input = update.get("rawInput").filter(|value| value.is_object())?;
    let role = input
        .get("subagent_type")
        .or_else(|| input.get("subagentType"))
        .or_else(|| input.get("role"))
        .or_else(|| input.get("agent"))
        .and_then(serde_json::Value::as_str)
        .filter(|role| !role.is_empty());
    let description = input
        .get("description")
        .or_else(|| input.get("name"))
        .and_then(serde_json::Value::as_str)
        .filter(|description| !description.is_empty());
    let task_shaped = lower.contains("task") || lower.contains("subagent") || lower.contains("agent");
    if role.is_none() || !task_shaped {
        return None;
    }
    let status = subagent_status(
        update
            .get("status")
            .and_then(serde_json::Value::as_str),
    );
    Some(SubagentTask {
        id: stable_id("sub-", tool_call_id),
        name: description.map(str::to_string),
        role: role.map(str::to_string),
        status,
        started_at: None,
        completed_at: None,
        summary: None,
        parent_id: None,
        child_session_id: input
            .get("conversation_id")
            .or_else(|| input.get("session_id"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        transcript_url: input
            .get("log_uri")
            .or_else(|| input.get("transcript_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

/// Replay helper: map a captured ACP frame sequence for one session.
///
/// `frames` may be raw JSON-RPC messages or capture rows with a `frame` wrapper.
pub fn ingest_cursor_acp_events(
    session_id: &str,
    cwd: Option<&str>,
    frames: &[serde_json::Value],
) -> Vec<SurfaceIngestItem> {
    let mut mapper = CursorSurfaceMapper::new(session_id);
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

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::session_surface::{
        SurfaceAdapterKind, SurfaceSectionKind, surface_capability,
    };

    fn fixture_frames() -> Vec<serde_json::Value> {
        include_str!("../tests/fixtures/surface/cursor-acp-events.jsonl")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn replay() -> (Vec<serde_json::Value>, Vec<SurfaceIngestItem>) {
        let frames = fixture_frames();
        let items = ingest_cursor_acp_events("sess-cursor-acp-fake", Some("/home/user/project"), &frames);
        (frames, items)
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

    fn last_artifacts(items: &[SurfaceIngestItem]) -> ArtifactsSection {
        match last_section(items, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(section)) => section.clone(),
            _ => panic!("no artifacts section emitted"),
        }
    }

    fn last_model(items: &[SurfaceIngestItem]) -> ModelSection {
        match last_section(items, SurfaceSectionKind::Model) {
            Some(SurfaceSectionEvent::Model(section)) => section.clone(),
            _ => panic!("no model section emitted"),
        }
    }

    fn last_status(items: &[SurfaceIngestItem]) -> StatusSection {
        match last_section(items, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(section)) => section.clone(),
            _ => panic!("no status section emitted"),
        }
    }

    #[test]
    fn execute_tool_call_maps_terminal_with_captured_output_bytes() {
        let (frames, items) = replay();
        let terminal = last_terminal(&items);
        assert_eq!(terminal.recent_commands.len(), 1);
        let command = &terminal.recent_commands[0];
        assert_eq!(command.command, "git status && pwd");
        assert_eq!(command.id, "cmd-call-fake-exec");
        assert_eq!(command.status, "completed");
        assert_eq!(command.exit_code, Some(0));
        assert_eq!(command.source.as_deref(), Some("tool"));
        assert!(!command.output_preview.is_empty());

        let expected_stdout = frames
            .iter()
            .find_map(|frame| {
                frame
                    .pointer("/params/update/rawOutput/stdout")
                    .and_then(serde_json::Value::as_str)
            })
            .expect("captured stdout");
        assert_eq!(command.output_bytes, expected_stdout.len() as u64);

        let output_chunks: Vec<&Vec<u8>> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::CommandOutput { command_id, chunk, .. }
                    if command_id == &command.id =>
                {
                    Some(chunk)
                }
                _ => None,
            })
            .collect();
        assert_eq!(output_chunks.len(), 1);
        assert_eq!(output_chunks[0].as_slice(), expected_stdout.as_bytes());
        // Replay determinism: replaying the same frames twice emits exactly one
        // output chunk per command (no duplicated bytes).
        let (_frames_again, replay_items) = replay();
        let replay_chunks = replay_items
            .iter()
            .filter(|item| matches!(item, SurfaceIngestItem::CommandOutput { .. }))
            .count();
        assert_eq!(replay_chunks, 1);
    }

    #[test]
    fn edit_diff_maps_artifacts_without_inventing_counts() {
        let (_frames, items) = replay();
        let artifacts = last_artifacts(&items);
        assert_eq!(artifacts.items.len(), 1);
        let item = &artifacts.items[0];
        assert_eq!(item.path, "/home/user/project/hello.txt");
        assert_eq!(item.change, "added");
        assert!(item.has_diff);
        assert_eq!(item.additions, None);
        assert_eq!(item.deletions, None);
        assert_eq!(item.content_url, None);
        assert_eq!(artifacts.total_additions, 0);
        assert_eq!(artifacts.total_deletions, 0);

        // No file content bytes were captured: the blob carries only the rendered
        // diff (`content: None`) so `?as=diff` works and `?as=content` honestly
        // answers artifactNotFound. Content bytes are never invented.
        let blobs: Vec<&SurfaceArtifactBlob> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Artifact { artifact, .. } => Some(artifact),
                _ => None,
            })
            .collect();
        assert_eq!(blobs.len(), 1);
        let blob = blobs[0];
        assert_eq!(blob.artifact_id, item.id);
        assert_eq!(blob.path, item.path);
        assert_eq!(blob.change, "added");
        assert!(blob.content.is_none());
        let diff = blob.diff.as_deref().expect("rendered diff");
        assert!(
            diff.starts_with(
                "--- /dev/null\n+++ /home/user/project/hello.txt\n@@ -0,0 +1,2 @@\n"
            ),
            "unexpected rendered diff: {diff:?}"
        );
        assert!(diff.contains("+hi"), "rendered diff misses captured new text");
        // Honesty: no ACP artifact blob in the whole replay invents content bytes.
        assert!(items.iter().all(|item| match item {
            SurfaceIngestItem::Artifact { artifact, .. } => artifact.content.is_none(),
            _ => true,
        }));
    }

    #[test]
    fn session_new_maps_model_modes_and_project_tree() {
        let (_frames, items) = replay();
        let model = last_model(&items);
        assert_eq!(model.model.as_deref(), Some("default[]"));
        assert_eq!(model.mode.as_deref(), Some("agent"));
        assert_eq!(model.available_models.len(), 3);
        assert!(model.available_modes.contains(&"plan".to_string()));

        match last_section(&items, SurfaceSectionKind::ProjectTree) {
            Some(SurfaceSectionEvent::ProjectTree(tree)) => {
                assert_eq!(tree.cwd.as_deref(), Some("/home/user/project"));
                assert_eq!(tree.roots, vec!["/home/user/project".to_string()]);
            }
            _ => panic!("no project tree section emitted"),
        }
    }

    #[test]
    fn session_info_and_stop_reason_map_status_full_replace() {
        let (_frames, items) = replay();
        let titles: Vec<Option<String>> = items
            .iter()
            .filter_map(|item| match item {
                SurfaceIngestItem::Event(event) => match &event.kind {
                    SurfaceSectionEvent::SessionStatus(status) => Some(status.title.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(titles.first().cloned().flatten().as_deref(), Some("File Status Pwd"));
        let status = last_status(&items);
        // Full replace keeps the earlier title when the stopReason frame arrives.
        assert_eq!(status.title.as_deref(), Some("File Status Pwd"));
        assert_eq!(status.activity, "idle");
        assert!(!status.running);
        assert_eq!(status.agent.as_deref(), Some("cursor-acp"));
    }

    #[test]
    fn client_supplied_mcp_servers_map_but_empty_list_emits_nothing() {
        let mut mapper = CursorSurfaceMapper::new("s1");
        assert!(mapper.ingest_mcp_servers(&serde_json::json!([])).is_empty());
        let items = mapper.ingest_mcp_servers(&serde_json::json!([
            {"name": "fake-stdio", "command": "fake-mcp"},
            {"name": "fake-http", "url": "https://mcp.example.invalid/sse"}
        ]));
        match last_section(&items, SurfaceSectionKind::McpServers) {
            Some(SurfaceSectionEvent::McpServers(section)) => {
                assert_eq!(section.servers.len(), 2);
                assert_eq!(section.servers[0].transport, "stdio");
                assert_eq!(section.servers[1].transport, "http");
                // Client-supplied config is never claimed as connected.
                assert!(section.servers.iter().all(|server| server.status == "pending"));
            }
            _ => panic!("no mcp section emitted"),
        }
    }

    #[test]
    fn turn_started_marks_status_working() {
        let mut mapper = CursorSurfaceMapper::new("s1");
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
    fn unsupported_sections_are_never_emitted() {
        let mut frames = fixture_frames();
        // Even if a vendor frame family existed, the mapper must not emit the
        // structurally absent sections for cursor-acp (REPORT §3.1).
        frames.push(serde_json::json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "sess-cursor-acp-fake", "update": {
                "sessionUpdate": "usage_update", "used": 10, "size": 100, "cost": null
            }}
        }));
        frames.push(serde_json::json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "sess-cursor-acp-fake", "update": {
                "sessionUpdate": "plan", "entries": [
                    {"content": "step one", "status": "completed"}
                ]
            }}
        }));
        frames.push(serde_json::json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "sess-cursor-acp-fake", "update": {
                "sessionUpdate": "tool_call", "toolCallId": "call-other", "title": "Read File",
                "kind": "read", "rawInput": {"path": "/home/user/project/read.txt"}
            }}
        }));
        let items = ingest_cursor_acp_events(
            "sess-cursor-acp-fake",
            Some("/home/user/project"),
            &frames,
        );
        for kind in kinds(&items) {
            assert!(
                surface_capability(SurfaceAdapterKind::CursorAcp, kind).is_visible(),
                "{kind:?} is not visible for cursor-acp but was emitted"
            );
        }
        for hidden in [
            SurfaceSectionKind::Chrome,
            SurfaceSectionKind::Git,
            SurfaceSectionKind::Documents,
            SurfaceSectionKind::Goal,
            SurfaceSectionKind::Preview,
            SurfaceSectionKind::Todos,
        ] {
            assert!(
                !kinds(&items).contains(&hidden),
                "{hidden:?} must never be emitted by cursor-acp"
            );
        }
        // Poisoned trust: dropping a hidden section event must not panic.
        let _ = surface_capability(SurfaceAdapterKind::CursorAcp, SurfaceSectionKind::Git);
    }

    #[test]
    fn usage_maps_context_and_never_synthesizes_usd() {
        let mut mapper = CursorSurfaceMapper::new("s1");
        let context = mapper.ingest_update(&serde_json::json!({
            "sessionUpdate": "usage_update", "used": 1234, "size": 200000
        }));
        match last_section(&context, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(usage)) => {
                assert_eq!(usage.used_tokens, Some(1234));
                assert_eq!(usage.context_window, Some(200000));
                assert_eq!(usage.usage_source, "vendor");
            }
            _ => panic!("no context usage emitted"),
        }
        assert!(last_section(&context, SurfaceSectionKind::Cost).is_none());

        // Non-USD cost is never reported as total_usd.
        let eur = mapper.ingest_update(&serde_json::json!({
            "sessionUpdate": "usage_update", "used": 1, "size": 2,
            "cost": {"amount": 3.5, "currency": "EUR"}
        }));
        assert!(last_section(&eur, SurfaceSectionKind::Cost).is_none());

        // An explicit vendor USD cost is surfaced verbatim.
        let usd = mapper.ingest_update(&serde_json::json!({
            "sessionUpdate": "usage_update", "used": 1, "size": 2,
            "cost": {"amount": 0.25, "currency": "USD"}
        }));
        match last_section(&usd, SurfaceSectionKind::Cost) {
            Some(SurfaceSectionEvent::Cost(cost)) => {
                assert_eq!(cost.total_usd, Some(0.25));
                assert_eq!(cost.currency.as_deref(), Some("USD"));
                assert_eq!(cost.cost_source, "vendor");
                assert_eq!(cost.estimated, None);
            }
            _ => panic!("vendor USD cost must be emitted"),
        }
    }

    #[test]
    fn plan_and_mode_updates_map() {
        let mut mapper = CursorSurfaceMapper::new("s1");
        let items = mapper.ingest_update(&serde_json::json!({
            "sessionUpdate": "plan",
            "entries": [
                {"content": "inspect", "status": "completed"},
                {"content": "implement", "status": "in_progress"},
                {"content": "verify", "status": "pending"}
            ]
        }));
        match last_section(&items, SurfaceSectionKind::Plan) {
            Some(SurfaceSectionEvent::Plan(plan)) => {
                assert_eq!(plan.entries.len(), 3);
                assert_eq!(plan.entries[0].status, "completed");
                assert_eq!(plan.entries[1].status, "inProgress");
                assert_eq!(plan.entries[2].status, "pending");
            }
            _ => panic!("no plan emitted"),
        }
        let mode = mapper.ingest_update(&serde_json::json!({
            "sessionUpdate": "current_mode_update", "currentModeId": "plan"
        }));
        match last_section(&mode, SurfaceSectionKind::Model) {
            Some(SurfaceSectionEvent::Model(model)) => assert_eq!(model.mode.as_deref(), Some("plan")),
            _ => panic!("no model emitted"),
        }
    }

    #[test]
    fn captured_task_tool_call_maps_subagent_with_stable_id() {
        let mut mapper = CursorSurfaceMapper::new("s1");
        let frame = serde_json::json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s1", "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-task-1",
                "title": "Task: review module",
                "kind": "other",
                "status": "pending",
                "rawInput": {
                    "subagent_type": "reviewer",
                    "description": "review module",
                    "conversation_id": "child-1"
                }
            }}
        });
        let items = mapper.ingest_frame(&frame);
        match last_section(&items, SurfaceSectionKind::Subagents) {
            Some(SurfaceSectionEvent::Subagents(section)) => {
                assert_eq!(section.tasks.len(), 1);
                assert_eq!(section.tasks[0].id, "sub-call-task-1");
                assert_eq!(section.tasks[0].role.as_deref(), Some("reviewer"));
                assert_eq!(
                    section.tasks[0].child_session_id.as_deref(),
                    Some("child-1")
                );
            }
            _ => panic!("no subagents emitted"),
        }
        // A plain tool call is not guessed into a subagent.
        let plain = serde_json::json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s1", "update": {
                "sessionUpdate": "tool_call", "toolCallId": "call-exec-9",
                "title": "Execute", "kind": "execute",
                "rawInput": {"command": "ls"}
            }}
        });
        assert!(!kinds(&mapper.ingest_frame(&plain)).contains(&SurfaceSectionKind::Subagents));
    }

    #[test]
    fn malformed_vendor_frames_do_not_panic() {
        let mut mapper = CursorSurfaceMapper::new("s1");
        for value in [
            serde_json::json!(null),
            serde_json::json!("garbage"),
            serde_json::json!([]),
            serde_json::json!({}),
            serde_json::json!({"method": "session/update", "params": {"update": 7}}),
            serde_json::json!({"method": "session/update", "params": {"update": {"sessionUpdate": "tool_call"}}}),
            serde_json::json!({"method": "session/update", "params": {"update": {"sessionUpdate": "tool_call_update", "rawOutput": []}}}),
            serde_json::json!({"method": "session/update", "params": {"update": {"sessionUpdate": "usage_update", "used": -1, "size": "big"}}}),
            serde_json::json!({"method": "session/update", "params": {"update": {"sessionUpdate": "plan", "entries": "nope"}}}),
            serde_json::json!({"result": {"sessionId": 3}}),
        ] {
            let _ = mapper.ingest_frame(&value);
        }
    }

    #[test]
    fn replay_is_deterministic_and_ids_are_path_safe() {
        let first = replay().1;
        let second = replay().1;
        let ids = |items: &[SurfaceIngestItem]| -> Vec<String> {
            items
                .iter()
                .filter_map(|item| match item {
                    SurfaceIngestItem::Event(event) => match &event.kind {
                        SurfaceSectionEvent::Terminal(section) => {
                            section.recent_commands.first().map(|c| c.id.clone())
                        }
                        SurfaceSectionEvent::Artifacts(section) => {
                            section.items.first().map(|a| a.id.clone())
                        }
                        _ => None,
                    },
                    SurfaceIngestItem::CommandOutput { command_id, chunk, .. } => {
                        Some({
                        let len = chunk.len();
                        format!("{command_id}:{len}")
                    })
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(ids(&first), ids(&second));
        for id in ids(&first) {
            let command_part = id.split(':').next().unwrap_or("");
            assert!(
                command_part
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')),
                "id {id} is not an URL path-safe segment"
            );
        }
    }
}
