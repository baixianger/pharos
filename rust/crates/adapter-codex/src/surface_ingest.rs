//! Codex app-server → normalized right-panel surface ingestion (REPORT §8.1).
//!
//! **Pure mapping only.** Every input is a captured app-server JSON-RPC
//! notification/response value (the shapes in `live/codex/app-server-*.jsonl` and the
//! generated `evidence/schemas/codex-app-server/` bundle); every output is a
//! [`pharos_api::SurfaceIngestItem`]. There is no IO, no transport, no process spawn
//! and no live vendor binary in this module — the host probe crate owns host IO.
//!
//! Honesty rules (DESIGN §"Per-adapter mapper contract"):
//! - only sections whose [`pharos_protocol::session_surface::surface_capability`] is
//!   visible for [`SurfaceAdapterKind::Codex`] are ever emitted (no chrome/documents/
//!   preview, and never `todos` — Codex has plan steps, not a todo entity);
//! - ids are deterministic (`cmd-<vendor id>`, `codex-art-<digest>`, …) so repeated
//!   polls replace, never duplicate, surface state;
//! - cost is only the vendor's credits/quota: `totalUsd` is never synthesized from
//!   tokens;
//! - additions/deletions are only reported when a captured diff proves them.
//!

use pharos_api::{SurfaceArtifactBlob, SurfaceIngestItem, routes};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, CommandRun, ContextUsageSection, CostSection, GitSection,
    GoalSection, ImageItem, ImagesSection, McpSection, McpServer, ModelSection, PlanDocument,
    PlanEntry, PlanSection, ProjectTreeSection, QuotaWindow, StatusSection, SubagentTask,
    SubagentsSection, SurfaceEvent, SurfaceGoal, SurfaceSectionEvent, TerminalSection, TurnRef,
};
use pharos_surface_probe::sha256_hex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Command output preview cap (characters; command output is UTF-8 text).
const OUTPUT_PREVIEW_CHARS: usize = 200;

/// Largest artifact blob the mapper will hand to the session layer per file.
const MAX_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;

/// Stable id prefix for artifacts (URL-safe; the path itself is hashed because it
/// becomes a route segment in `GET …/surface/content/{artifactId}`).
const ARTIFACT_ID_PREFIX: &str = "codex-art-";

/// Stable id prefix for images (the bytes are stored under the image id so
/// `GET …/surface/images/{imageId}` can resolve them from the artifact manifest).
const IMAGE_ID_PREFIX: &str = "codex-img-";

// ---------------------------------------------------------------------------
// Public pure entry points
// ---------------------------------------------------------------------------

/// Map one captured app-server frame (notification or response) to ingest items.
pub fn ingest_codex_notification(session_id: &str, frame: &Value) -> Vec<SurfaceIngestItem> {
    CodexSurfaceAccumulator::new(session_id).ingest_frame(frame)
}

/// Map a batch of captured app-server frames, accumulating section state in order.
pub fn ingest_codex_frames(session_id: &str, frames: &[Value]) -> Vec<SurfaceIngestItem> {
    let mut accumulator = CodexSurfaceAccumulator::new(session_id);
    let mut items = Vec::new();
    for frame in frames {
        items.extend(accumulator.ingest_frame(frame));
    }
    items
}

/// Map a captured `thread/read` / `thread/resume` / `thread/start` `thread` value.
pub fn ingest_codex_thread(session_id: &str, thread: &Value) -> Vec<SurfaceIngestItem> {
    CodexSurfaceAccumulator::new(session_id).ingest_thread(thread)
}

/// Map a captured JSON-RPC **result** by the request method that produced it.
pub fn ingest_codex_response(
    session_id: &str,
    method: &str,
    result: &Value,
) -> Vec<SurfaceIngestItem> {
    CodexSurfaceAccumulator::new(session_id).ingest_response(method, result)
}

/// `surface:<section>` capability strings this adapter can actually supply.
pub fn codex_surface_manifest_capabilities() -> Vec<String> {
    pharos_api::surface_manifest_capabilities(pharos_api::SurfaceAdapterKind::Codex)
}

// ---------------------------------------------------------------------------
// Accumulator (state kept across app-server polls; still pure/no IO)
// ---------------------------------------------------------------------------

/// Per-session Codex surface state.
///
/// Full-replace projection semantics mean a section event must carry the whole
/// section, so the adapter accumulates vendor state here and re-emits the complete
/// section whenever a frame changes it.
#[derive(Debug)]
pub struct CodexSurfaceAccumulator {
    session_id: String,
    cwd: Option<String>,
    commands: Vec<CommandRun>,
    command_index: HashMap<String, usize>,
    emitted_command_output: HashSet<String>,
    streamed_terminal_output: HashSet<String>,
    live_output: HashMap<String, Vec<u8>>,
    artifacts: Vec<ArtifactState>,
    artifact_index: HashMap<String, usize>,
    emitted_artifact_versions: HashMap<String, u64>,
    images: Vec<ImageItem>,
    image_ids: HashSet<String>,
    pending_image_files: Vec<(String, String)>,
    model: Option<String>,
    model_provider: Option<String>,
    reasoning_effort: Option<String>,
    available_models: Vec<String>,
    plan: Option<PlanSection>,
    mcp_servers: Vec<McpServer>,
    mcp_index: HashMap<String, usize>,
    subagents: Vec<SubagentTask>,
    subagent_index: HashMap<String, usize>,
    status: Option<StatusSection>,
    turn_number: u32,
}

impl CodexSurfaceAccumulator {
    /// New accumulator for one Pharos session id (the id stamped on every item).
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            cwd: None,
            commands: Vec::new(),
            command_index: HashMap::new(),
            emitted_command_output: HashSet::new(),
            streamed_terminal_output: HashSet::new(),
            live_output: HashMap::new(),
            artifacts: Vec::new(),
            artifact_index: HashMap::new(),
            emitted_artifact_versions: HashMap::new(),
            images: Vec::new(),
            image_ids: HashSet::new(),
            pending_image_files: Vec::new(),
            model: None,
            model_provider: None,
            reasoning_effort: None,
            available_models: Vec::new(),
            plan: None,
            mcp_servers: Vec::new(),
            mcp_index: HashMap::new(),
            subagents: Vec::new(),
            subagent_index: HashMap::new(),
            status: None,
            turn_number: 0,
        }
    }

    /// Pharos session id stamped on emitted items.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Image `(image_id, absolute_path)` pairs discovered from `imageView` /
    /// `imageGeneration` items whose bytes the adapter may probe from the host.
    ///
    /// Draining is the adapter's job: the mapper itself never touches the filesystem.
    pub fn take_pending_image_files(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.pending_image_files)
    }

    /// Ingest one captured app-server frame (notification or result envelope).
    pub fn ingest_frame(&mut self, frame: &Value) -> Vec<SurfaceIngestItem> {
        let Some(method) = frame.get("method").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(params) = frame.get("params") else {
            // Every frame this adapter maps carries `params`; ignore the rest.
            return Vec::new();
        };
        match method {
            "thread/started" => match params.get("thread") {
                Some(thread) => self.ingest_thread(thread),
                None => Vec::new(),
            },
            "thread/status/changed" => match params.get("status") {
                Some(status) => self.ingest_thread_status(status),
                None => Vec::new(),
            },
            "turn/started" => self.mark_turn_started(),
            "turn/completed" => {
                let mut items = self.mark_turn_completed(params.get("turn"));
                if let Some(turn_items) = params
                    .get("turn")
                    .and_then(|turn| turn.get("items"))
                    .and_then(Value::as_array)
                {
                    for item in turn_items {
                        items.extend(self.ingest_item(item, true));
                    }
                }
                items
            }
            "turn/plan/updated" => self.ingest_turn_plan(params),
            "turn/diff/updated" => match params.get("diff").and_then(Value::as_str) {
                Some(diff) => self.ingest_turn_diff(diff),
                None => Vec::new(),
            },
            "thread/tokenUsage/updated" => match params.get("tokenUsage") {
                Some(token_usage) => self.ingest_token_usage(token_usage),
                None => Vec::new(),
            },
            "thread/goal/updated" => self.ingest_goal_value(params.get("goal")),
            "thread/goal/cleared" => self.ingest_goal_cleared(),
            "account/rateLimits/updated" => self.ingest_rate_limits(params),
            "mcpServer/startupStatus/updated" => self.ingest_mcp_status_notification(params),
            "item/started" | "item/updated" | "item/completed" => {
                let completed = method == "item/completed";
                match params.get("item") {
                    Some(item) => self.ingest_item(item, completed),
                    None => Vec::new(),
                }
            }
            "item/commandExecution/outputDelta" => self.ingest_command_output_delta(params),
            _ => Vec::new(),
        }
    }

    /// Ingest a captured JSON-RPC **result** by the request method that produced it.
    pub fn ingest_response(&mut self, method: &str, result: &Value) -> Vec<SurfaceIngestItem> {
        match method {
            "thread/start" | "thread/read" | "thread/resume" => match result.get("thread") {
                Some(thread) => self.ingest_thread(thread),
                None => self.ingest_thread(result),
            },
            "thread/goal/get" => self.ingest_goal_response(result),
            "mcpServerStatus/list" => self.ingest_mcp_list(result),
            "model/list" => self.ingest_model_list(result),
            "account/rateLimits/read" => self.ingest_rate_limits(result),
            _ => Vec::new(),
        }
    }

    // -- thread / git / project tree / model / status ----------------------

    /// Map the captured `thread` object (git info, cwd/roots, model, status, items).
    pub fn ingest_thread(&mut self, thread: &Value) -> Vec<SurfaceIngestItem> {
        let mut items = Vec::new();

        self.cwd = thread
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                thread
                    .pointer("/environments/0/cwd")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });

        let mut roots = workspace_roots(thread);
        if let Some(cwd) = self.cwd.clone() {
            if roots.is_empty() {
                roots.push(cwd.clone());
            }
            items.push(
                self.event(SurfaceSectionEvent::ProjectTree(ProjectTreeSection {
                    roots,
                    cwd: Some(cwd),
                    worktree: None,
                    entry_count: None,
                    ..ProjectTreeSection::default()
                })),
            );
        } else if !roots.is_empty() {
            items.push(
                self.event(SurfaceSectionEvent::ProjectTree(ProjectTreeSection {
                    roots,
                    worktree: None,
                    entry_count: None,
                    ..ProjectTreeSection::default()
                })),
            );
        }

        if let Some(git_info) = thread.get("gitInfo").filter(|value| !value.is_null())
            && let Some(section) = git_section_from_vendor(git_info)
        {
            items.push(self.event(SurfaceSectionEvent::Git(section)));
        }

        if let Some(model) = thread.get("model").and_then(Value::as_str) {
            self.model = Some(model.to_owned());
        }
        if let Some(provider) = thread.get("modelProvider").and_then(Value::as_str) {
            self.model_provider = Some(provider.to_owned());
        }
        if let Some(effort) = thread.get("reasoningEffort").and_then(Value::as_str) {
            self.reasoning_effort = Some(effort.to_owned());
        }
        items.extend(self.model_section_event());

        let title = thread
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let display_title = thread
            .get("preview")
            .and_then(Value::as_str)
            .filter(|preview| !preview.is_empty())
            .map(|preview| preview.chars().take(120).collect::<String>());
        items.extend(self.ingest_thread_status_value(thread.get("status"), title, display_title));

        if let Some(turns) = thread.get("turns").and_then(Value::as_array) {
            for turn in turns {
                if let Some(turn_items) = turn.get("items").and_then(Value::as_array) {
                    for item in turn_items {
                        items.extend(self.ingest_item(item, true));
                    }
                }
            }
        }

        items
    }

    // -- terminal / command execution --------------------------------------

    fn ingest_command_item(&mut self, item: &Value, completed: bool) -> Vec<SurfaceIngestItem> {
        let Some(vendor_id) = item.get("id").and_then(Value::as_str) else {
            return Vec::new();
        };
        let command_id = format!("cmd-{}", safe_id_segment(vendor_id));
        let aggregated = item.get("aggregatedOutput").and_then(Value::as_str);
        let output: Vec<u8> = match aggregated {
            Some(text) => text.as_bytes().to_vec(),
            None => self.live_output.get(vendor_id).cloned().unwrap_or_default(),
        };
        let run = CommandRun {
            id: command_id.clone(),
            command: item
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            cwd: item.get("cwd").and_then(Value::as_str).map(str::to_owned),
            started_at: item
                .get("startedAtMs")
                .and_then(Value::as_i64)
                .and_then(rfc3339_from_unix_millis),
            completed_at: item
                .get("completedAtMs")
                .and_then(Value::as_i64)
                .and_then(rfc3339_from_unix_millis),
            exit_code: item
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
            status: command_status(item.get("status").and_then(Value::as_str)).to_owned(),
            output_preview: preview_chars(&output),
            output_bytes: output.len() as u64,
            truncated: false,
            source: Some("tool".to_owned()),
        };

        match self.command_index.get(vendor_id).copied() {
            Some(index) => match self.commands.get_mut(index) {
                Some(slot) => *slot = run,
                None => return Vec::new(),
            },
            None => {
                self.command_index
                    .insert(vendor_id.to_owned(), self.commands.len());
                self.commands.push(run);
            }
        }

        let mut items = vec![self.terminal_event()];
        if completed && !output.is_empty() {
            if self.emitted_command_output.insert(vendor_id.to_owned()) {
                items.push(SurfaceIngestItem::CommandOutput {
                    session_id: self.session_id.clone(),
                    command_id,
                    chunk: output.clone(),
                });
            }
            // No `outputDelta` frames were observed for this command: seed the
            // retained terminal stream with the captured aggregated output.
            if self.streamed_terminal_output.insert(vendor_id.to_owned()) {
                items.push(SurfaceIngestItem::TerminalOutput {
                    session_id: self.session_id.clone(),
                    stream_id: format!("cmd-{}", safe_id_segment(vendor_id)),
                    chunk: output,
                });
            }
            self.live_output.remove(vendor_id);
        }
        items
    }

    fn ingest_command_output_delta(&mut self, params: &Value) -> Vec<SurfaceIngestItem> {
        let Some(vendor_id) = params.get("itemId").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(delta) = params.get("delta").and_then(Value::as_str) else {
            return Vec::new();
        };
        if delta.is_empty() {
            return Vec::new();
        }
        let stream_id = format!("cmd-{}", safe_id_segment(vendor_id));
        self.streamed_terminal_output.insert(vendor_id.to_owned());
        self.live_output
            .entry(vendor_id.to_owned())
            .or_default()
            .extend_from_slice(delta.as_bytes());
        vec![SurfaceIngestItem::TerminalOutput {
            session_id: self.session_id.clone(),
            stream_id,
            chunk: delta.as_bytes().to_vec(),
        }]
    }

    fn terminal_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::Terminal(TerminalSection {
            sessions: Vec::new(),
            recent_commands: self.commands.clone(),
            truncated: false,
            ..TerminalSection::default()
        }))
    }

    // -- artifacts / diffs -------------------------------------------------

    fn ingest_file_change_item(&mut self, item: &Value) -> Vec<SurfaceIngestItem> {
        let changes = value_array(item, "changes");
        for change in changes {
            let Some(path) = change.get("path").and_then(Value::as_str) else {
                continue;
            };
            let kind = change.get("kind");
            let change_kind = match kind
                .and_then(|kind| kind.get("type"))
                .and_then(Value::as_str)
            {
                Some("add") => "added",
                Some("delete") => "deleted",
                Some("update")
                    if kind
                        .and_then(|kind| kind.get("move_path"))
                        .and_then(Value::as_str)
                        .is_some() =>
                {
                    "renamed"
                }
                Some("update") => "modified",
                _ => "modified",
            };
            let diff_text = change
                .get("diff")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path = self.resolve_path(path);
            let state = self.artifact_state_mut(&path);
            state.change = change_kind.to_owned();
            // Captured Codex `fileChange` for an `add` carries the new file's full
            // content in `diff`; for update/delete it is the patch payload and is
            // kept as the diff (never mislabelled as file content).
            if change_kind == "added" && !diff_text.is_empty() && !state.content_known {
                let bytes = diff_text.as_bytes();
                if bytes.len() <= MAX_ARTIFACT_BYTES {
                    state.content = bytes.to_vec();
                    state.content_known = true;
                }
            } else if !diff_text.is_empty() && state.diff.is_none() {
                state.diff = Some(diff_text.to_owned());
            }
            state.version = state.version.saturating_add(1);
        }
        let mut items = vec![self.artifacts_event()];
        items.extend(self.pending_artifact_items());
        items
    }

    fn ingest_turn_diff(&mut self, diff: &str) -> Vec<SurfaceIngestItem> {
        for segment in split_unified_diff(diff) {
            let Some((path, change)) = segment_path_and_change(&segment) else {
                continue;
            };
            let (additions, deletions) = count_diff_lines(&segment);
            let binary = segment.contains("Binary files") || segment.contains("GIT binary patch");
            let path = self.resolve_path(&path);
            let id = artifact_id_for_path(&path);
            let state = self.artifact_state_mut(&path);
            state.id = id;
            state.change = change.to_owned();
            state.diff = Some(segment);
            state.additions = Some(additions);
            state.deletions = Some(deletions);
            state.binary = binary;
            state.version = state.version.saturating_add(1);
        }
        let mut items = vec![self.artifacts_event()];
        items.extend(self.pending_artifact_items());
        items
    }

    fn artifact_state_mut(&mut self, path: &str) -> &mut ArtifactState {
        if let Some(index) = self.artifact_index.get(path).copied() {
            return &mut self.artifacts[index];
        }
        let index = self.artifacts.len();
        self.artifact_index.insert(path.to_owned(), index);
        self.artifacts.push(ArtifactState {
            id: artifact_id_for_path(path),
            path: path.to_owned(),
            change: "modified".to_owned(),
            content: Vec::new(),
            content_known: false,
            diff: None,
            additions: None,
            deletions: None,
            binary: false,
            version: 1,
        });
        &mut self.artifacts[index]
    }

    fn artifacts_event(&self) -> SurfaceIngestItem {
        let mut items = Vec::with_capacity(self.artifacts.len());
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        for state in &self.artifacts {
            total_additions = total_additions.saturating_add(state.additions.unwrap_or(0) as u64);
            total_deletions = total_deletions.saturating_add(state.deletions.unwrap_or(0) as u64);
            items.push(ArtifactItem {
                id: state.id.clone(),
                path: state.path.clone(),
                display_path: self.display_path(&state.path),
                change: state.change.clone(),
                additions: state.additions,
                deletions: state.deletions,
                binary: state.binary,
                oversized: state.content.len() > MAX_ARTIFACT_BYTES,
                has_diff: state.diff.is_some(),
                content_url: Some(routes::session_surface_content(&self.session_id, &state.id)),
            });
        }
        self.event(SurfaceSectionEvent::Artifacts(ArtifactsSection {
            items,
            total_additions,
            total_deletions,
            truncated: false,
            ..ArtifactsSection::default()
        }))
    }

    fn pending_artifact_items(&mut self) -> Vec<SurfaceIngestItem> {
        let mut pending: Vec<(String, u64, SurfaceArtifactBlob)> = Vec::new();
        for state in &self.artifacts {
            if self.emitted_artifact_versions.get(&state.id).copied() == Some(state.version) {
                continue;
            }
            // Emit bytes only when the capture really carried them (add content) or
            // the capture carried a unified diff for the file. `content: None` tells
            // the store "diff-only, no file bytes" so `?as=content` answers
            // `artifactNotFound` instead of fabricating an empty file (REPORT §5.1).
            if !state.content_known && state.diff.is_none() {
                continue;
            }
            let content = if state.content_known && state.content.len() <= MAX_ARTIFACT_BYTES {
                Some(state.content.clone())
            } else {
                None
            };
            pending.push((
                state.id.clone(),
                state.version,
                SurfaceArtifactBlob {
                    artifact_id: state.id.clone(),
                    path: state.path.clone(),
                    change: state.change.clone(),
                    content,
                    diff: state.diff.clone(),
                },
            ));
        }
        let mut items = Vec::with_capacity(pending.len());
        for (id, version, artifact) in pending {
            self.emitted_artifact_versions.insert(id, version);
            items.push(SurfaceIngestItem::Artifact {
                session_id: self.session_id.clone(),
                artifact,
            });
        }
        items
    }

    fn display_path(&self, path: &str) -> Option<String> {
        let cwd = self.cwd.as_deref()?.trim_end_matches('/');
        let prefix = format!("{cwd}/");
        path.strip_prefix(&prefix).map(str::to_owned)
    }

    /// Resolve a vendor path against the session cwd.
    ///
    /// `fileChange` paths are absolute while the aggregated `turn/diff/updated` paths
    /// are repo-relative (git `a/… b/…`); both must address the same artifact id.
    fn resolve_path(&self, path: &str) -> String {
        if path.starts_with('/') {
            return path.to_owned();
        }
        match self.cwd.as_deref() {
            Some(cwd) => format!("{}/{path}", cwd.trim_end_matches('/')),
            None => path.to_owned(),
        }
    }

    // -- plan / goal -------------------------------------------------------

    fn ingest_turn_plan(&mut self, params: &Value) -> Vec<SurfaceIngestItem> {
        let explanation = params
            .get("explanation")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut entries = Vec::new();
        for step in value_array(params, "plan") {
            let Some(step_text) = step.get("step").and_then(Value::as_str) else {
                continue;
            };
            let index = entries.len();
            entries.push(PlanEntry {
                id: Some(format!("plan-{index}")),
                step: step_text.to_owned(),
                status: plan_step_status(step.get("status").and_then(Value::as_str)).to_owned(),
                explanation: explanation.clone(),
            });
        }
        if entries.is_empty() {
            return Vec::new();
        }
        let active = entries.iter().any(|entry| entry.status == "inProgress");
        let pending = entries.iter().any(|entry| entry.status == "pending");
        let document = self
            .plan
            .as_ref()
            .and_then(|section| section.document.clone());
        self.plan = Some(PlanSection {
            entries,
            active,
            pending,
            document,
            ..PlanSection::default()
        });
        vec![self.plan_event()]
    }

    fn ingest_plan_item(&mut self, item: &Value) -> Vec<SurfaceIngestItem> {
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            return Vec::new();
        };
        let (entries, title) = parse_plan_text(text);
        if entries.is_empty() && title.is_none() {
            return Vec::new();
        }
        let active = entries.iter().any(|entry| entry.status == "inProgress");
        let pending = entries.iter().any(|entry| entry.status == "pending");
        let document = title.map(|title| PlanDocument {
            title,
            path: None,
            content_url: None,
        });
        self.plan = Some(PlanSection {
            entries,
            active,
            pending,
            document,
            ..PlanSection::default()
        });
        vec![self.plan_event()]
    }

    fn plan_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::Plan(
            self.plan.clone().unwrap_or_default(),
        ))
    }

    fn ingest_goal_value(&mut self, goal: Option<&Value>) -> Vec<SurfaceIngestItem> {
        let Some(goal) = goal.filter(|goal| !goal.is_null()) else {
            return Vec::new();
        };
        let objective = goal
            .get("objective")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if objective.is_empty() {
            return Vec::new();
        }
        let status = goal
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let section = GoalSection {
            goal: Some(SurfaceGoal {
                objective: objective.to_owned(),
                status: status.to_owned(),
            }),
            ..GoalSection::default()
        };
        vec![self.event(SurfaceSectionEvent::Goal(section))]
    }

    fn ingest_goal_response(&mut self, result: &Value) -> Vec<SurfaceIngestItem> {
        match result.get("goal") {
            Some(goal) => self.ingest_goal_value(Some(goal)),
            // Bare `ThreadGoal` object (defensive; captured shape is `{goal: …}`).
            None => self.ingest_goal_value(Some(result)),
        }
    }

    fn ingest_goal_cleared(&mut self) -> Vec<SurfaceIngestItem> {
        // Vendor says the goal is gone: replace the section with an explicit empty
        // goal state (never keep a stale objective visible).
        vec![self.event(SurfaceSectionEvent::Goal(GoalSection::default()))]
    }

    // -- context / cost / model -------------------------------------------

    fn ingest_token_usage(&mut self, token_usage: &Value) -> Vec<SurfaceIngestItem> {
        // Context fill is last-turn occupancy, not lifetime spend:
        // `last.totalTokens / modelContextWindow`. Prefer `last`, fall back to
        // `total` only when the live/rollout frame omits `last`.
        let bucket = token_usage
            .get("last")
            .filter(|value| value.is_object())
            .or_else(|| token_usage.get("total").filter(|value| value.is_object()));
        let token = |key: &str| bucket.and_then(|value| value.get(key)).and_then(Value::as_u64);
        let section = ContextUsageSection {
            context_window: token_usage
                .get("modelContextWindow")
                .and_then(Value::as_u64)
                .filter(|window| *window > 0),
            used_tokens: token("totalTokens"),
            input_tokens: token("inputTokens"),
            output_tokens: token("outputTokens"),
            cached_input_tokens: token("cachedInputTokens"),
            cache_read_tokens: None,
            cache_write_tokens: token("cacheWriteInputTokens"),
            reasoning_tokens: token("reasoningOutputTokens"),
            breakdown: Vec::new(),
            usage_source: "vendor".to_owned(),
            ..ContextUsageSection::default()
        };
        if section.context_window.is_none() && section.used_tokens.is_none() {
            return Vec::new();
        }
        vec![self.event(SurfaceSectionEvent::ContextUsage(section))]
    }

    fn ingest_rate_limits(&mut self, value: &Value) -> Vec<SurfaceIngestItem> {
        // `account/rateLimits/updated` params are `{rateLimits: …}` while
        // `account/rateLimits/read` results are `{rateLimits: …, ordinaryUsageAllowed}`
        // — but accept the bare snapshot too (defensive against shape drift).
        let snapshot = match value.get("rateLimits") {
            Some(snapshot) => snapshot,
            None => value,
        };
        if !snapshot.is_object() {
            return Vec::new();
        }

        let credits = snapshot.get("credits");
        let credits_balance = credits
            .and_then(|credits| credits.get("balance"))
            .and_then(Value::as_str)
            .filter(|balance| !balance.is_empty())
            .map(str::to_owned);

        let mut quota = Vec::new();
        for label in ["primary", "secondary"] {
            let Some(window) = snapshot.get(label) else {
                continue;
            };
            let used_percent = window.get("usedPercent").and_then(Value::as_f64);
            let window_minutes = window
                .get("windowDurationMins")
                .and_then(Value::as_u64)
                .and_then(|minutes| u32::try_from(minutes).ok());
            let resets_at = window
                .get("resetsAt")
                .and_then(Value::as_i64)
                .and_then(rfc3339_from_unix_seconds);
            if used_percent.is_none() && window_minutes.is_none() && resets_at.is_none() {
                continue;
            }
            quota.push(QuotaWindow {
                label: label.to_owned(),
                used_percent,
                window_minutes,
                resets_at,
            });
        }
        if quota.is_empty() && credits_balance.is_none() {
            return Vec::new();
        }
        // Codex reports ChatGPT credits and rate windows, never session USD: the
        // `total_usd` field is deliberately left absent (no token→USD math ever).
        let section = CostSection {
            total_usd: None,
            currency: None,
            estimated: None,
            credits_balance,
            quota,
            turn_costs: Vec::new(),
            cost_source: "vendor".to_owned(),
            ..CostSection::default()
        };
        vec![self.event(SurfaceSectionEvent::Cost(section))]
    }

    fn ingest_model_list(&mut self, result: &Value) -> Vec<SurfaceIngestItem> {
        let mut models: Vec<String> = Vec::new();
        let entries = match result.get("data").and_then(Value::as_array) {
            Some(entries) => entries.as_slice(),
            None => match result.as_array() {
                Some(entries) => entries.as_slice(),
                None => &[],
            },
        };
        for entry in entries {
            let id = entry
                .get("model")
                .and_then(Value::as_str)
                .or_else(|| entry.get("id").and_then(Value::as_str));
            let Some(id) = id.filter(|id| !id.is_empty()) else {
                continue;
            };
            if !models.iter().any(|model| model == id) {
                models.push(id.to_owned());
            }
        }
        if models.is_empty() {
            return Vec::new();
        }
        self.available_models = models;
        self.model_section_event()
    }

    fn model_section_event(&self) -> Vec<SurfaceIngestItem> {
        if self.model.is_none()
            && self.model_provider.is_none()
            && self.reasoning_effort.is_none()
            && self.available_models.is_empty()
        {
            return Vec::new();
        }
        vec![self.event(SurfaceSectionEvent::Model(ModelSection {
            model: self.model.clone(),
            provider: self.model_provider.clone(),
            mode: None,
            reasoning_effort: self.reasoning_effort.clone(),
            available_models: self.available_models.clone(),
            available_modes: Vec::new(),
            ..ModelSection::default()
        }))]
    }

    // -- mcp / subagents ---------------------------------------------------

    fn ingest_mcp_status_notification(&mut self, params: &Value) -> Vec<SurfaceIngestItem> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Vec::new();
        };
        let status = mcp_startup_status(params.get("status").and_then(Value::as_str));
        let error = params
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.upsert_mcp_server(name, None, status, error);
        vec![self.mcp_event()]
    }

    fn ingest_mcp_list(&mut self, result: &Value) -> Vec<SurfaceIngestItem> {
        let entries = match result.get("data").and_then(Value::as_array) {
            Some(entries) => entries.as_slice(),
            None => match result.as_array() {
                Some(entries) => entries.as_slice(),
                None => &[],
            },
        };
        for entry in entries {
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                continue;
            };
            let server_info = entry.get("serverInfo");
            let server_name = server_info
                .and_then(|info| info.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let server_version = server_info
                .and_then(|info| info.get("version"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let transport = if entry
                .get("httpOrigin")
                .and_then(Value::as_str)
                .filter(|origin| !origin.is_empty())
                .is_some()
            {
                "http"
            } else {
                "stdio"
            };
            let status = match entry.get("runtimeStatus").and_then(Value::as_str) {
                Some(raw) => mcp_connection_status(raw),
                None => mcp_auth_status(entry.get("authStatus").and_then(Value::as_str)),
            };
            let mut tools = entry
                .get("tools")
                .and_then(Value::as_object)
                .map(|tools| tools.keys().cloned().collect::<Vec<String>>())
                .unwrap_or_default();
            // `tools` is a JSON object map: sort so section bytes are deterministic.
            tools.sort();
            let resources = value_array(entry, "resources")
                .iter()
                .filter_map(|resource| resource.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect::<Vec<String>>();
            let error = entry
                .get("toolsError")
                .and_then(Value::as_str)
                .map(str::to_owned);
            self.upsert_mcp_server_full(
                name,
                transport,
                status,
                server_name,
                server_version,
                tools,
                resources,
                error,
            );
        }
        if self.mcp_servers.is_empty() {
            return Vec::new();
        }
        vec![self.mcp_event()]
    }

    fn upsert_mcp_server(
        &mut self,
        name: &str,
        transport: Option<&str>,
        status: &str,
        error: Option<String>,
    ) {
        let transport = transport.unwrap_or("stdio").to_owned();
        self.upsert_mcp_server_full(
            name,
            &transport,
            status,
            None,
            None,
            Vec::new(),
            Vec::new(),
            error,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_mcp_server_full(
        &mut self,
        name: &str,
        transport: &str,
        status: &str,
        server_name: Option<String>,
        server_version: Option<String>,
        tools: Vec<String>,
        resources: Vec<String>,
        error: Option<String>,
    ) {
        if let Some(index) = self.mcp_index.get(name).copied() {
            if let Some(slot) = self.mcp_servers.get_mut(index) {
                slot.status = status.to_owned();
                slot.transport = transport.to_owned();
                if server_name.is_some() {
                    slot.server_name = server_name;
                }
                if server_version.is_some() {
                    slot.server_version = server_version;
                }
                if !tools.is_empty() {
                    slot.tools = tools;
                }
                if !resources.is_empty() {
                    slot.resources = resources;
                }
                if error.is_some() {
                    slot.error = error;
                }
            }
            return;
        }
        let index = self.mcp_servers.len();
        self.mcp_index.insert(name.to_owned(), index);
        self.mcp_servers.push(McpServer {
            name: name.to_owned(),
            transport: transport.to_owned(),
            status: status.to_owned(),
            server_name,
            server_version,
            tools,
            resources,
            prompts: Vec::new(),
            error,
        });
    }

    fn mcp_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::McpServers(McpSection {
            servers: self.mcp_servers.clone(),
            ..McpSection::default()
        }))
    }

    fn ingest_collab_agent_item(&mut self, item: &Value) -> Vec<SurfaceIngestItem> {
        let parent_id = item
            .get("senderThreadId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut changed = false;
        if let Some(states) = item.get("agentsStates").and_then(Value::as_object) {
            for (thread_id, state) in states {
                let status = collab_agent_status(state.get("status").and_then(Value::as_str));
                let summary = state
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.upsert_subagent(SubagentTask {
                    id: format!("sub-{}", safe_id_segment(thread_id)),
                    name: None,
                    role: None,
                    status: status.to_owned(),
                    started_at: None,
                    completed_at: None,
                    summary,
                    parent_id: parent_id.clone(),
                    child_session_id: Some(thread_id.clone()),
                    transcript_url: None,
                });
                changed = true;
            }
        }
        if !changed {
            return Vec::new();
        }
        vec![self.subagents_event()]
    }

    fn ingest_subagent_activity_item(&mut self, item: &Value) -> Vec<SurfaceIngestItem> {
        let Some(thread_id) = item.get("agentThreadId").and_then(Value::as_str) else {
            return Vec::new();
        };
        let status = match item.get("kind").and_then(Value::as_str) {
            Some("started") | Some("interacted") => "running",
            Some("interrupted") => "cancelled",
            Some("completed") => "completed",
            _ => "unknown",
        };
        let name = item
            .get("agentPath")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.upsert_subagent(SubagentTask {
            id: format!("sub-{}", safe_id_segment(thread_id)),
            name,
            role: None,
            status: status.to_owned(),
            started_at: None,
            completed_at: None,
            summary: None,
            parent_id: None,
            child_session_id: Some(thread_id.to_owned()),
            transcript_url: None,
        });
        vec![self.subagents_event()]
    }

    fn upsert_subagent(&mut self, task: SubagentTask) {
        if let Some(index) = self.subagent_index.get(&task.id).copied() {
            if let Some(slot) = self.subagents.get_mut(index) {
                if task.name.is_some() {
                    slot.name = task.name;
                }
                if task.summary.is_some() {
                    slot.summary = task.summary;
                }
                if task.parent_id.is_some() {
                    slot.parent_id = task.parent_id;
                }
                slot.status = task.status;
            }
            return;
        }
        self.subagent_index
            .insert(task.id.clone(), self.subagents.len());
        self.subagents.push(task);
    }

    fn subagents_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::Subagents(SubagentsSection {
            tasks: self.subagents.clone(),
            ..SubagentsSection::default()
        }))
    }

    // -- images / status ---------------------------------------------------

    fn ingest_image_item(&mut self, item: &Value) -> Vec<SurfaceIngestItem> {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        let (vendor_id, path, source) = match item_type {
            "imageView" => (
                item.get("id").and_then(Value::as_str).unwrap_or_default(),
                item.get("path").and_then(Value::as_str),
                "tool-result",
            ),
            "imageGeneration" => (
                item.get("id").and_then(Value::as_str).unwrap_or_default(),
                item.get("savedPath").and_then(Value::as_str),
                "generated",
            ),
            _ => return Vec::new(),
        };
        // Without a captured path/bytes we cannot serve the image; leave it out
        // rather than advertise an unresolvable image item.
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            return Vec::new();
        };
        let image_id = if vendor_id.is_empty() {
            image_id_for_path(path)
        } else {
            format!("{IMAGE_ID_PREFIX}{}", safe_id_segment(vendor_id))
        };
        if self.image_ids.insert(image_id.clone()) {
            self.pending_image_files
                .push((image_id.clone(), path.to_owned()));
            self.images.push(ImageItem {
                id: image_id.clone(),
                mime: mime_for_path(path),
                width: None,
                height: None,
                name: file_name_for_path(path),
                source: source.to_owned(),
                content_url: routes::session_surface_image(&self.session_id, &image_id),
            });
        }
        vec![self.images_event()]
    }

    fn images_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::Images(ImagesSection {
            items: self.images.clone(),
            ..ImagesSection::default()
        }))
    }

    fn ingest_item(&mut self, item: &Value, completed: bool) -> Vec<SurfaceIngestItem> {
        match item.get("type").and_then(Value::as_str) {
            Some("commandExecution") => self.ingest_command_item(item, completed),
            Some("fileChange") => self.ingest_file_change_item(item),
            Some("plan") => self.ingest_plan_item(item),
            Some("imageView") | Some("imageGeneration") => self.ingest_image_item(item),
            Some("collabAgentToolCall") => self.ingest_collab_agent_item(item),
            Some("subAgentActivity") => self.ingest_subagent_activity_item(item),
            _ => Vec::new(),
        }
    }

    fn ingest_thread_status(&mut self, status: &Value) -> Vec<SurfaceIngestItem> {
        self.ingest_thread_status_value(Some(status), None, None)
    }

    fn ingest_thread_status_value(
        &mut self,
        status: Option<&Value>,
        title: Option<String>,
        display_title: Option<String>,
    ) -> Vec<SurfaceIngestItem> {
        let cwd = self.cwd.clone();
        let section = self.status_section();
        if let Some(title) = title {
            section.title = Some(title);
        }
        if let Some(display_title) = display_title {
            section.display_title = Some(display_title);
        }
        if let Some(cwd) = cwd {
            section.cwd = Some(cwd);
        }
        if let Some(status) = status {
            let kind = status
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let (activity, running, attention) = thread_activity(status, kind);
            section.activity = activity;
            section.running = running;
            section.attention = attention;
        }
        vec![self.status_event()]
    }

    fn mark_turn_started(&mut self) -> Vec<SurfaceIngestItem> {
        let turn_number = self.turn_number.saturating_add(1);
        self.turn_number = turn_number;
        let section = self.status_section();
        section.activity = "working".to_owned();
        section.running = true;
        section.attention = None;
        section.turn = Some(TurnRef {
            turn_number,
            step: None,
            status: "inProgress".to_owned(),
        });
        vec![self.status_event()]
    }

    fn mark_turn_completed(&mut self, turn: Option<&Value>) -> Vec<SurfaceIngestItem> {
        let raw_status = turn
            .and_then(|turn| turn.get("status"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (activity, running) = if raw_status == "failed" {
            ("stopped", false)
        } else {
            ("idle", false)
        };
        let turn_number = self.turn_number.max(1);
        let section = self.status_section();
        section.activity = activity.to_owned();
        section.running = running;
        section.attention = None;
        section.turn = Some(TurnRef {
            turn_number,
            step: None,
            status: raw_status.to_owned(),
        });
        if raw_status == "failed" {
            section.last_error = Some("codex turn failed".to_owned());
        } else {
            section.last_error = None;
        }
        vec![self.status_event()]
    }

    fn status_section(&mut self) -> &mut StatusSection {
        self.status.get_or_insert_with(|| StatusSection {
            activity: "unknown".to_owned(),
            running: false,
            agent: Some("codex".to_owned()),
            ..StatusSection::default()
        })
    }

    fn status_event(&self) -> SurfaceIngestItem {
        self.event(SurfaceSectionEvent::SessionStatus(
            self.status.clone().unwrap_or_default(),
        ))
    }

    fn event(&self, kind: SurfaceSectionEvent) -> SurfaceIngestItem {
        let mut event = SurfaceEvent::new(self.session_id.clone(), kind);
        if self.turn_number > 0 {
            event = event.from_turn(self.turn_number);
        }
        SurfaceIngestItem::Event(event)
    }
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ArtifactState {
    id: String,
    path: String,
    change: String,
    content: Vec<u8>,
    content_known: bool,
    diff: Option<String>,
    additions: Option<u32>,
    deletions: Option<u32>,
    binary: bool,
    version: u64,
}

// ---------------------------------------------------------------------------
// Pure value helpers (no IO)
// ---------------------------------------------------------------------------

fn value_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn safe_id_segment(raw: &str) -> String {
    let mut segment = String::with_capacity(raw.len());
    for character in raw.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            segment.push(character);
        } else {
            segment.push('-');
        }
    }
    if segment.is_empty() {
        segment.push_str("unknown");
    }
    segment
}

fn artifact_id_for_path(path: &str) -> String {
    let digest = sha256_hex(path.as_bytes());
    let prefix = digest.get(..16).unwrap_or(digest.as_str());
    format!("{ARTIFACT_ID_PREFIX}{prefix}")
}

fn image_id_for_path(path: &str) -> String {
    let digest = sha256_hex(path.as_bytes());
    let prefix = digest.get(..16).unwrap_or(digest.as_str());
    format!("{IMAGE_ID_PREFIX}{prefix}")
}

fn file_name_for_path(path: &str) -> Option<String> {
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn mime_for_path(path: &str) -> String {
    let extension = path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
    .to_owned()
}

fn preview_chars(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .take(OUTPUT_PREVIEW_CHARS)
        .collect()
}

fn rfc3339_from_unix_seconds(seconds: i64) -> Option<String> {
    let timestamp = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    timestamp
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn rfc3339_from_unix_millis(millis: i64) -> Option<String> {
    let nanos = i128::from(millis).checked_mul(1_000_000)?;
    let timestamp = time::OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()?;
    timestamp
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn command_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some("inProgress") | Some("running") => "running",
        Some("completed") => "completed",
        Some("failed") | Some("declined") => "failed",
        _ => "pending",
    }
}

fn plan_step_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some("inProgress") => "inProgress",
        Some("completed") => "completed",
        _ => "pending",
    }
}

fn thread_activity(status: &Value, kind: &str) -> (String, bool, Option<String>) {
    match kind {
        "idle" => ("idle".to_owned(), false, None),
        "active" => {
            let flags = value_array(status, "activeFlags");
            let waiting_approval = flags
                .iter()
                .any(|flag| flag.as_str() == Some("waitingOnApproval"));
            let waiting_input = flags
                .iter()
                .any(|flag| flag.as_str() == Some("waitingOnUserInput"));
            if waiting_approval {
                (
                    "needsHuman".to_owned(),
                    true,
                    Some("waitingForApproval".to_owned()),
                )
            } else if waiting_input {
                (
                    "needsHuman".to_owned(),
                    true,
                    Some("waitingForInput".to_owned()),
                )
            } else {
                ("working".to_owned(), true, None)
            }
        }
        "systemError" => ("stopped".to_owned(), false, None),
        _ => ("unknown".to_owned(), false, None),
    }
}

fn mcp_startup_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some("starting") => "pending",
        Some("ready") => "connected",
        Some("failed") | Some("cancelled") => "failed",
        _ => "pending",
    }
}

fn mcp_connection_status(raw: &str) -> &'static str {
    match raw {
        "connected" => "connected",
        "starting" | "notStarted" => "pending",
        "authenticationRequired" => "needsAuth",
        "failed" | "cancelled" => "failed",
        "disabled" => "disabled",
        _ => "pending",
    }
}

fn mcp_auth_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some("notLoggedIn") => "needsAuth",
        Some("unsupported") | Some("unknown") | None => "pending",
        Some(_) => "connected",
    }
}

fn collab_agent_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some("pendingInit") => "pending",
        Some("running") => "running",
        Some("interrupted") | Some("shutdown") => "cancelled",
        Some("completed") => "completed",
        Some("errored") | Some("notFound") => "failed",
        _ => "unknown",
    }
}

fn workspace_roots(thread: &Value) -> Vec<String> {
    let roots = thread
        .get("runtimeWorkspaceRoots")
        .and_then(Value::as_array)
        .or_else(|| {
            thread
                .pointer("/environments/0/runtimeWorkspaceRoots")
                .and_then(Value::as_array)
        });
    roots
        .map(|roots| {
            roots
                .iter()
                .filter_map(Value::as_str)
                .filter(|root| !root.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Normalized git section from the captured `Thread.gitInfo {sha, branch, originUrl}`.
///
/// Only branch/upstream are provable from this vendor object; changed/staged/untracked
/// stay `0` and `derivedFrom` stays absent. Full status counts come from the
/// host probe (`pharos_surface_probe::git_section`) instead.
fn git_section_from_vendor(git_info: &Value) -> Option<GitSection> {
    let branch = git_info
        .get("branch")
        .and_then(Value::as_str)
        .filter(|branch| !branch.is_empty() && !branch.starts_with('('))
        .map(str::to_owned);
    let upstream = git_info
        .get("originUrl")
        .and_then(Value::as_str)
        .filter(|origin| !origin.is_empty())
        .map(str::to_owned);
    if branch.is_none() && upstream.is_none() {
        return None;
    }
    Some(GitSection {
        is_repo: true,
        branch,
        upstream,
        ..GitSection::default()
    })
}

/// Split an aggregated `turn/diff/updated` unified diff into per-file segments.
fn split_unified_diff(diff: &str) -> Vec<String> {
    let mut segments: Vec<String> = Vec::new();
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            segments.push(String::new());
        }
        if let Some(segment) = segments.last_mut() {
            segment.push_str(line);
            segment.push('\n');
        }
    }
    segments
}

/// `(path, change)` from one `diff --git a/<old> b/<new>` segment.
fn segment_path_and_change(segment: &str) -> Option<(String, &'static str)> {
    let header = segment.lines().next()?.strip_prefix("diff --git ")?;
    let path = header.rsplit_once(" b/").map(|(_, new_path)| new_path)?;
    if path.is_empty() {
        return None;
    }
    let change = if segment.contains("new file mode") {
        "added"
    } else if segment.contains("deleted file mode") {
        "deleted"
    } else if segment.contains("rename from ") && segment.contains("rename to ") {
        "renamed"
    } else {
        "modified"
    };
    Some((path.to_owned(), change))
}

/// `(additions, deletions)` counted from a unified diff segment.
fn count_diff_lines(segment: &str) -> (u32, u32) {
    let mut additions = 0u32;
    let mut deletions = 0u32;
    let mut in_header = true;
    for line in segment.lines() {
        if in_header {
            // Skip the `diff --git`, mode, index, `---` and `+++` lines.
            if line.starts_with("@@") {
                in_header = false;
            }
            continue;
        }
        if line.starts_with('+') {
            additions = additions.saturating_add(1);
        } else if line.starts_with('-') {
            deletions = deletions.saturating_add(1);
        }
    }
    (additions, deletions)
}

/// Parse the experimental Codex `plan` item text into explicit checkbox steps.
///
/// Only vendor-emitted markers (`- [ ]`, `- [x]`, `- [>]`) become entries with a
/// status; free-form prose lines never get an invented status (they become the
/// plan document title instead).
fn parse_plan_text(text: &str) -> (Vec<PlanEntry>, Option<String>) {
    let mut entries: Vec<PlanEntry> = Vec::new();
    let mut title: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if title.is_none() {
            let candidate = trimmed.trim_start_matches('#').trim();
            if !candidate.is_empty() {
                title = Some(candidate.chars().take(120).collect());
            }
        }
        let (status, step) = if let Some(rest) = trimmed.strip_prefix("- [ ]") {
            ("pending", rest)
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x]")
            .or_else(|| trimmed.strip_prefix("- [X]"))
        {
            ("completed", rest)
        } else if let Some(rest) = trimmed.strip_prefix("- [>]") {
            ("inProgress", rest)
        } else {
            continue;
        };
        let step = step.trim();
        if step.is_empty() {
            continue;
        }
        let index = entries.len();
        entries.push(PlanEntry {
            id: Some(format!("plan-{index}")),
            step: step.to_owned(),
            status: status.to_owned(),
            explanation: None,
        });
    }
    (entries, title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::session_surface::{
        SurfaceAdapterKind, SurfaceSectionKind, surface_capability,
    };
    use serde_json::{Value, json};

    const SESSION: &str = "sess-codex-surface";

    macro_rules! fixture {
        ($name:literal) => {
            serde_json::from_str::<Value>(include_str!(concat!(
                "../tests/fixtures/surface/",
                $name
            )))
            .expect("surface fixture is valid JSON")
        };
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

    fn section_event(
        items: &[SurfaceIngestItem],
        kind: SurfaceSectionKind,
    ) -> Option<SurfaceSectionEvent> {
        events(items)
            .into_iter()
            .rev()
            .find(|event| event.kind.kind() == kind)
            .map(|event| event.kind.clone())
    }

    fn terminal(items: &[SurfaceIngestItem]) -> TerminalSection {
        match section_event(items, SurfaceSectionKind::Terminal) {
            Some(SurfaceSectionEvent::Terminal(section)) => section,
            _ => panic!("expected a terminal section"),
        }
    }

    fn all_fixture_frames() -> Vec<Value> {
        vec![
            fixture!("thread-read.json"),
            fixture!("frame-command-execution-started.json"),
            fixture!("frame-command-execution-completed.json"),
            fixture!("frame-command-execution-git-status.json"),
            fixture!("frame-command-output-delta.json"),
            fixture!("frame-token-usage-updated.json"),
            fixture!("frame-rate-limits-updated.json"),
            fixture!("frame-thread-status-idle.json"),
            fixture!("frame-thread-status-active-approval.json"),
            fixture!("frame-turn-started.json"),
            fixture!("frame-turn-completed.json"),
            fixture!("frame-file-change-completed.json"),
            fixture!("frame-turn-diff-updated.json"),
            fixture!("frame-turn-plan-updated.json"),
            fixture!("frame-plan-item-completed.json"),
            fixture!("frame-mcp-server-starting.json"),
            fixture!("frame-mcp-server-ready.json"),
            fixture!("frame-goal-updated.json"),
            fixture!("frame-goal-cleared.json"),
            fixture!("frame-image-view.json"),
            fixture!("frame-collab-agent-tool-call.json"),
            fixture!("frame-subagent-activity.json"),
        ]
    }

    #[test]
    fn maps_command_execution_to_terminal_and_command_output() {
        let items = ingest_codex_frames(
            SESSION,
            &[
                fixture!("frame-command-execution-started.json"),
                fixture!("frame-command-execution-git-status.json"),
            ],
        );
        let section = terminal(&items);
        assert_eq!(section.recent_commands.len(), 2);
        let run = &section.recent_commands[1];
        assert_eq!(run.id, "cmd-exec-3b39f799-0d42-403b-9a73-a56db5bfadbb");
        assert_eq!(run.status, "completed");
        assert_eq!(run.exit_code, Some(0));
        assert_eq!(run.cwd.as_deref(), Some("/repo"));
        assert_eq!(run.source.as_deref(), Some("tool"));
        assert!(!run.output_preview.is_empty());

        let mut command_output = None;
        let mut terminal_output = None;
        for item in &items {
            match item {
                SurfaceIngestItem::CommandOutput {
                    command_id, chunk, ..
                } => command_output = Some((command_id.clone(), chunk.clone())),
                SurfaceIngestItem::TerminalOutput {
                    stream_id, chunk, ..
                } => terminal_output = Some((stream_id.clone(), chunk.clone())),
                _ => {}
            }
        }
        let (command_id, chunk) = command_output.expect("completed command output bytes");
        assert_eq!(command_id, run.id);
        assert_eq!(run.output_bytes, chunk.len() as u64);
        assert!(String::from_utf8_lossy(&chunk).contains("On branch master"));
        let (stream_id, _) = terminal_output.expect("retained terminal stream bytes");
        assert_eq!(stream_id, run.id);
    }

    #[test]
    fn maps_aggregated_command_output_and_streaming_delta() {
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        let delta_items = accumulator.ingest_frame(&fixture!("frame-command-output-delta.json"));
        assert!(matches!(
            delta_items.as_slice(),
            [SurfaceIngestItem::TerminalOutput { .. }]
        ));

        let completed_items =
            accumulator.ingest_frame(&fixture!("frame-command-execution-git-status.json"));
        let section = terminal(&completed_items);
        assert_eq!(section.recent_commands.len(), 1);
        let run = &section.recent_commands[0];
        assert!(run.output_preview.contains("On branch master"));
        assert!(run.output_bytes > 0);

        let command_output = completed_items
            .iter()
            .find_map(|item| match item {
                SurfaceIngestItem::CommandOutput { chunk, .. } => Some(chunk.clone()),
                _ => None,
            })
            .expect("command output bytes");
        assert!(String::from_utf8_lossy(&command_output).contains("On branch master"));
        // Deltas were already streamed; the completion must not duplicate them.
        assert!(
            !completed_items
                .iter()
                .any(|item| matches!(item, SurfaceIngestItem::TerminalOutput { .. }))
        );
    }

    #[test]
    fn maps_thread_to_project_tree_git_model_and_status() {
        let thread = fixture!("thread-read.json");
        let items = ingest_codex_thread(SESSION, &thread);

        let tree = match section_event(&items, SurfaceSectionKind::ProjectTree) {
            Some(SurfaceSectionEvent::ProjectTree(section)) => section,
            _ => panic!("expected a project tree section"),
        };
        assert_eq!(tree.cwd.as_deref(), Some("/repo"));
        assert_eq!(tree.roots, vec!["/repo".to_owned()]);

        let git = match section_event(&items, SurfaceSectionKind::Git) {
            Some(SurfaceSectionEvent::Git(section)) => section,
            _ => panic!("expected a git section"),
        };
        assert!(git.is_repo);
        assert_eq!(git.branch.as_deref(), Some("master"));
        // Vendor `gitInfo` cannot prove dirty/staged counts: no probe badge, no counts.
        assert_eq!(git.derived_from, None);
        assert_eq!(git.changed, 0);

        let model = match section_event(&items, SurfaceSectionKind::Model) {
            Some(SurfaceSectionEvent::Model(section)) => section,
            _ => panic!("expected a model section"),
        };
        assert_eq!(model.model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(model.provider.as_deref(), Some("openai"));

        let status = match section_event(&items, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(section)) => section,
            _ => panic!("expected a status section"),
        };
        assert_eq!(status.activity, "idle");
        assert_eq!(status.cwd.as_deref(), Some("/repo"));
        assert_eq!(status.agent.as_deref(), Some("codex"));
        assert!(status.display_title.is_some());

        // Thread turns carry command items too: terminal history survives a
        // notification-lossy poll.
        assert_eq!(terminal(&items).recent_commands.len(), 1);
    }

    #[test]
    fn maps_file_change_and_turn_diff_to_artifacts() {
        // One accumulator for the whole replay: `thread-read.json` is a JSON-RPC
        // result body (it proves the cwd), the rest are notification frames; the
        // accumulator state is what resolves `turn/diff`'s relative paths.
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        let mut items = accumulator.ingest_thread(&fixture!("thread-read.json"));
        items.extend(accumulator.ingest_frame(&fixture!("frame-file-change-completed.json")));
        items.extend(accumulator.ingest_frame(&fixture!("frame-turn-diff-updated.json")));
        let artifacts = match section_event(&items, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(section)) => section,
            _ => panic!("expected an artifacts section"),
        };
        assert_eq!(artifacts.items.len(), 1);
        let item = &artifacts.items[0];
        assert_eq!(item.path, "/repo/notes.md");
        assert_eq!(item.display_path.as_deref(), Some("notes.md"));
        assert_eq!(item.change, "added");
        assert!(item.has_diff);
        assert_eq!(item.additions, Some(1));
        assert_eq!(item.deletions, Some(0));
        assert_eq!(artifacts.total_additions, 1);
        assert!(item.id.starts_with("codex-art-"));

        let blob = items
            .iter()
            .rev()
            .find_map(|item| match item {
                SurfaceIngestItem::Artifact { artifact, .. } => Some(artifact.clone()),
                _ => None,
            })
            .expect("artifact bytes");
        assert_eq!(blob.artifact_id, item.id);
        assert_eq!(blob.path, "/repo/notes.md");
        assert_eq!(blob.change, "added");
        assert_eq!(blob.content.as_deref(), Some(&b"hello\n"[..]));
        assert!(
            blob.diff
                .as_deref()
                .unwrap_or_default()
                .contains("diff --git a/notes.md b/notes.md")
        );
    }

    #[test]
    fn diff_only_artifact_has_no_fabricated_content() {
        // `turn/diff/updated` carries a unified diff but no file bytes: the blob must
        // pass `content: None` so `?as=content` answers artifactNotFound instead of
        // serving a fake empty file.
        let items = ingest_codex_frames(
            SESSION,
            &[
                fixture!("thread-read.json"),
                fixture!("frame-turn-diff-updated.json"),
            ],
        );
        let artifacts = match section_event(&items, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(section)) => section,
            _ => panic!("expected an artifacts section"),
        };
        assert!(artifacts.items[0].has_diff);
        let blob = items
            .iter()
            .rev()
            .find_map(|item| match item {
                SurfaceIngestItem::Artifact { artifact, .. } => Some(artifact.clone()),
                _ => None,
            })
            .expect("diff-only artifact item");
        assert_eq!(
            blob.content, None,
            "diff-only capture must not fake file bytes"
        );
        assert!(
            blob.diff
                .as_deref()
                .unwrap_or_default()
                .contains("diff --git a/notes.md b/notes.md")
        );
    }

    #[test]
    fn maps_plan_and_never_emits_todos() {
        let items = ingest_codex_frames(
            SESSION,
            &[
                fixture!("frame-turn-plan-updated.json"),
                fixture!("frame-plan-item-completed.json"),
            ],
        );
        let plan = match section_event(&items, SurfaceSectionKind::Plan) {
            Some(SurfaceSectionEvent::Plan(section)) => section,
            _ => panic!("expected a plan section"),
        };
        assert_eq!(plan.entries.len(), 3);
        assert_eq!(plan.entries[0].status, "completed");
        assert_eq!(plan.entries[1].status, "inProgress");
        assert_eq!(plan.entries[2].status, "pending");
        assert!(plan.active);
        assert!(plan.pending);
        assert_eq!(
            plan.document
                .as_ref()
                .map(|document| document.title.as_str()),
            Some("Plan")
        );
        assert!(section_event(&items, SurfaceSectionKind::Todos).is_none());
    }

    #[test]
    fn maps_token_usage_to_context_usage() {
        let items = ingest_codex_notification(SESSION, &fixture!("frame-token-usage-updated.json"));
        let context = match section_event(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(section)) => section,
            _ => panic!("expected a context-usage section"),
        };
        assert_eq!(context.context_window, Some(475_000));
        assert_eq!(context.used_tokens, Some(14_978));
        assert_eq!(context.input_tokens, Some(14_904));
        assert_eq!(context.output_tokens, Some(74));
        assert_eq!(context.cached_input_tokens, Some(12_288));
        assert_eq!(context.cache_write_tokens, Some(0));
        assert_eq!(context.reasoning_tokens, Some(0));
        assert_eq!(context.usage_source, "vendor");
    }

    #[test]
    fn context_usage_prefers_last_total_tokens_over_lifetime_total() {
        // Multi-turn capture shape: lifetime `total` is roughly 2× `last`.
        // Context fill must use last / modelContextWindow, never lifetime spend.
        let frame = json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "tokenUsage": {
                    "total": {
                        "totalTokens": 30135,
                        "inputTokens": 30032,
                        "cachedInputTokens": 27136,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": 103,
                        "reasoningOutputTokens": 0
                    },
                    "last": {
                        "totalTokens": 15126,
                        "inputTokens": 15121,
                        "cachedInputTokens": 14848,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": 5,
                        "reasoningOutputTokens": 0
                    },
                    "modelContextWindow": 475000
                }
            }
        });
        let items = ingest_codex_notification(SESSION, &frame);
        let context = match section_event(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(section)) => section,
            _ => panic!("expected a context-usage section"),
        };
        assert_eq!(context.used_tokens, Some(15_126));
        assert_eq!(context.context_window, Some(475_000));
        assert_eq!(context.input_tokens, Some(15_121));
        assert_ne!(
            context.used_tokens,
            Some(30_135),
            "lifetime total.totalTokens must not drive context fill"
        );
        assert_eq!(
            pharos_protocol::session_surface::context_fill_percent(
                context.used_tokens,
                context.context_window
            ),
            Some(3)
        );
    }

    #[test]
    fn context_usage_falls_back_to_total_when_last_is_absent() {
        let frame = json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "tokenUsage": {
                    "total": { "totalTokens": 14978, "inputTokens": 14904, "outputTokens": 74 },
                    "modelContextWindow": 475000
                }
            }
        });
        let items = ingest_codex_notification(SESSION, &frame);
        let context = match section_event(&items, SurfaceSectionKind::ContextUsage) {
            Some(SurfaceSectionEvent::ContextUsage(section)) => section,
            _ => panic!("expected a context-usage section"),
        };
        assert_eq!(context.used_tokens, Some(14_978));
        assert_eq!(context.context_window, Some(475_000));
    }

    #[test]
    fn cost_is_vendor_quota_only_and_never_synthesizes_usd() {
        for value in [
            fixture!("frame-rate-limits-updated.json")["params"].clone(),
            fixture!("response-rate-limits-read.json"),
        ] {
            let items = ingest_codex_response(SESSION, "account/rateLimits/read", &value);
            let cost = match section_event(&items, SurfaceSectionKind::Cost) {
                Some(SurfaceSectionEvent::Cost(section)) => section,
                _ => panic!("expected a cost section"),
            };
            assert_eq!(cost.total_usd, None, "no token->USD math");
            assert_eq!(cost.currency, None);
            assert_eq!(cost.credits_balance.as_deref(), Some("7098.3540785000"));
            assert_eq!(cost.quota.len(), 2);
            assert_eq!(cost.quota[0].label, "primary");
            assert_eq!(cost.quota[0].window_minutes, Some(300));
            assert!(cost.quota[0].resets_at.is_some());
            assert_eq!(cost.quota[1].window_minutes, Some(10_080));
            assert_eq!(cost.cost_source, "vendor");
        }
        // The notification path is `params` (no `rateLimits` wrapper handling needed).
        let items = ingest_codex_notification(SESSION, &fixture!("frame-rate-limits-updated.json"));
        assert!(section_event(&items, SurfaceSectionKind::Cost).is_some());
    }

    #[test]
    fn maps_model_list_to_available_models() {
        let items =
            ingest_codex_response(SESSION, "model/list", &fixture!("response-model-list.json"));
        let model = match section_event(&items, SurfaceSectionKind::Model) {
            Some(SurfaceSectionEvent::Model(section)) => section,
            _ => panic!("expected a model section"),
        };
        assert_eq!(
            model.available_models,
            vec!["gpt-6.1-sol".to_owned(), "gpt-6-astra".to_owned()]
        );
        assert_eq!(model.model, None);
    }

    #[test]
    fn maps_mcp_list_and_startup_status() {
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        let starting = accumulator.ingest_frame(&fixture!("frame-mcp-server-starting.json"));
        let starting = match section_event(&starting, SurfaceSectionKind::McpServers) {
            Some(SurfaceSectionEvent::McpServers(section)) => section,
            _ => panic!("expected an mcp section"),
        };
        assert_eq!(starting.servers.len(), 1);
        assert_eq!(starting.servers[0].status, "pending");

        let list = accumulator.ingest_response(
            "mcpServerStatus/list",
            &fixture!("response-mcp-server-status-list.json"),
        );
        let list = match section_event(&list, SurfaceSectionKind::McpServers) {
            Some(SurfaceSectionEvent::McpServers(section)) => section,
            _ => panic!("expected an mcp section"),
        };
        let server = &list.servers[0];
        assert_eq!(server.name, "codex_apps");
        assert_eq!(server.transport, "http");
        assert_eq!(server.status, "connected");
        assert_eq!(server.server_name.as_deref(), Some("plugin-runtime"));
        assert_eq!(server.server_version.as_deref(), Some("0.1.0"));
        assert_eq!(
            server.tools,
            vec![
                "github.create_blob".to_owned(),
                "linear.list_milestones".to_owned()
            ]
        );
        assert_eq!(server.resources, vec!["plugin_connector_1p".to_owned()]);

        let ready = accumulator.ingest_frame(&fixture!("frame-mcp-server-ready.json"));
        let ready = match section_event(&ready, SurfaceSectionKind::McpServers) {
            Some(SurfaceSectionEvent::McpServers(section)) => section,
            _ => panic!("expected an mcp section"),
        };
        assert_eq!(ready.servers[0].status, "connected");
    }

    #[test]
    fn maps_subagent_activity() {
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        accumulator.ingest_frame(&fixture!("frame-collab-agent-tool-call.json"));
        let items = accumulator.ingest_frame(&fixture!("frame-subagent-activity.json"));
        let subagents = match section_event(&items, SurfaceSectionKind::Subagents) {
            Some(SurfaceSectionEvent::Subagents(section)) => section,
            _ => panic!("expected a subagents section"),
        };
        assert_eq!(subagents.tasks.len(), 1);
        let task = &subagents.tasks[0];
        assert_eq!(task.id, "sub-01a1d212-aaaa-7000-8000-000000000004");
        assert_eq!(task.status, "completed");
        assert_eq!(task.name.as_deref(), Some("reviewer"));
        assert_eq!(task.summary.as_deref(), Some("Reviewing notes.md"));
        assert_eq!(
            task.parent_id.as_deref(),
            Some("01a1d211-d984-7653-8b02-f0a1699dfe07")
        );
        assert_eq!(
            task.child_session_id.as_deref(),
            Some("01a1d212-aaaa-7000-8000-000000000004")
        );
    }

    #[test]
    fn maps_images_and_exposes_probe_paths() {
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        let items = accumulator.ingest_frame(&fixture!("frame-image-view.json"));
        let images = match section_event(&items, SurfaceSectionKind::Images) {
            Some(SurfaceSectionEvent::Images(section)) => section,
            _ => panic!("expected an images section"),
        };
        assert_eq!(images.items.len(), 1);
        let image = &images.items[0];
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.source, "tool-result");
        assert_eq!(image.name.as_deref(), Some("screenshot.png"));
        assert!(image.content_url.contains("/surface/images/"));

        let pending = accumulator.take_pending_image_files();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, image.id);
        assert_eq!(
            pending[0].1,
            "/repo/.codex/generated/screenshot.png".to_owned()
        );
        assert!(accumulator.take_pending_image_files().is_empty());
    }

    #[test]
    fn maps_status_activity_and_turn_lifecycle() {
        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        accumulator.ingest_thread(&fixture!("thread-read.json"));

        let waiting =
            accumulator.ingest_frame(&fixture!("frame-thread-status-active-approval.json"));
        let waiting = match section_event(&waiting, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(section)) => section,
            _ => panic!("expected a status section"),
        };
        assert_eq!(waiting.activity, "needsHuman");
        assert!(waiting.running);
        assert_eq!(waiting.attention.as_deref(), Some("waitingForApproval"));

        let started = accumulator.ingest_frame(&fixture!("frame-turn-started.json"));
        let started = match section_event(&started, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(section)) => section,
            _ => panic!("expected a status section"),
        };
        assert_eq!(started.activity, "working");
        assert_eq!(
            started
                .turn
                .as_ref()
                .map(|turn| (turn.turn_number, turn.status.as_str())),
            Some((1, "inProgress"))
        );

        let completed = accumulator.ingest_frame(&fixture!("frame-turn-completed.json"));
        let completed = match section_event(&completed, SurfaceSectionKind::SessionStatus) {
            Some(SurfaceSectionEvent::SessionStatus(section)) => section,
            _ => panic!("expected a status section"),
        };
        assert_eq!(completed.activity, "idle");
        assert_eq!(
            completed.turn.as_ref().map(|turn| turn.status.as_str()),
            Some("completed")
        );
        assert_eq!(completed.last_error, None);
    }

    #[test]
    fn maps_goal_update_and_clear() {
        let updated = ingest_codex_notification(SESSION, &fixture!("frame-goal-updated.json"));
        let goal = match section_event(&updated, SurfaceSectionKind::Goal) {
            Some(SurfaceSectionEvent::Goal(section)) => section,
            _ => panic!("expected a goal section"),
        };
        let goal = goal.goal.expect("goal payload");
        assert_eq!(goal.objective, "Ship the right-panel ingestion");
        assert_eq!(goal.status, "active");

        // A null `thread/goal/get` means "no goal": not an empty section event.
        let none = ingest_codex_response(
            SESSION,
            "thread/goal/get",
            &fixture!("response-thread-goal-get-null.json"),
        );
        assert!(section_event(&none, SurfaceSectionKind::Goal).is_none());

        let cleared = ingest_codex_notification(SESSION, &fixture!("frame-goal-cleared.json"));
        let cleared = match section_event(&cleared, SurfaceSectionKind::Goal) {
            Some(SurfaceSectionEvent::Goal(section)) => section,
            _ => panic!("expected a goal section"),
        };
        assert!(cleared.goal.is_none());
    }

    #[test]
    fn ids_are_stable_across_reingest() {
        let frame = fixture!("frame-file-change-completed.json");
        let first = ingest_codex_notification(SESSION, &frame);
        let second = ingest_codex_notification(SESSION, &frame);
        let first_id = match section_event(&first, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(section)) => section.items[0].id.clone(),
            _ => panic!("expected an artifacts section"),
        };
        let second_id = match section_event(&second, SurfaceSectionKind::Artifacts) {
            Some(SurfaceSectionEvent::Artifacts(section)) => section.items[0].id.clone(),
            _ => panic!("expected an artifacts section"),
        };
        assert_eq!(first_id, second_id);
        assert!(first_id.starts_with("codex-art-"));

        let mut accumulator = CodexSurfaceAccumulator::new(SESSION);
        accumulator.ingest_frame(&fixture!("frame-command-execution-started.json"));
        let repeated = accumulator.ingest_frame(&fixture!("frame-command-execution-started.json"));
        let section = terminal(&repeated);
        assert_eq!(section.recent_commands.len(), 1);
        assert_eq!(
            section.recent_commands[0].id,
            "cmd-exec-c28dbf61-ff78-4d1a-b876-0475248a00ae"
        );
    }

    #[test]
    fn never_emits_a_hidden_or_unverified_codex_section() {
        let mut items = ingest_codex_frames(SESSION, &all_fixture_frames());
        items.extend(ingest_codex_response(
            SESSION,
            "mcpServerStatus/list",
            &fixture!("response-mcp-server-status-list.json"),
        ));
        items.extend(ingest_codex_response(
            SESSION,
            "model/list",
            &fixture!("response-model-list.json"),
        ));
        items.extend(ingest_codex_response(
            SESSION,
            "thread/goal/get",
            &fixture!("response-thread-goal-get-null.json"),
        ));
        items.extend(ingest_codex_response(
            SESSION,
            "account/rateLimits/read",
            &fixture!("response-rate-limits-read.json"),
        ));

        for event in events(&items) {
            let kind = event.kind.kind();
            assert!(
                surface_capability(SurfaceAdapterKind::Codex, kind).is_visible(),
                "hidden codex section emitted: {kind:?}"
            );
        }
        for hidden in [
            SurfaceSectionKind::Chrome,
            SurfaceSectionKind::Documents,
            SurfaceSectionKind::Todos,
            SurfaceSectionKind::Preview,
        ] {
            assert!(
                section_event(&items, hidden).is_none(),
                "hidden codex section present: {hidden:?}"
            );
        }
    }

    #[test]
    fn unknown_or_malformed_frames_are_ignored_without_panicking() {
        let frames = [
            json!({}),
            json!(null),
            json!([]),
            json!({"method": "unknown/method", "params": {}}),
            json!({"method": "item/completed", "params": {}}),
            json!({"method": "item/completed", "params": {"item": {"type": "commandExecution"}}}),
            json!({"method": "item/completed", "params": {"item": {"type": "fileChange", "changes": [{}]}}}),
            json!({"method": "turn/diff/updated", "params": {"diff": ""}}),
            json!({"method": "thread/tokenUsage/updated", "params": {"tokenUsage": {}}}),
            json!({"method": "account/rateLimits/updated", "params": {"rateLimits": null}}),
            json!({"method": "mcpServer/startupStatus/updated", "params": {}}),
            json!({"method": "item/commandExecution/outputDelta", "params": {}}),
        ];
        for frame in &frames {
            let _ = ingest_codex_notification(SESSION, frame);
            let _ = ingest_codex_response(SESSION, "unknown/response", frame);
        }
    }

    #[test]
    fn manifest_capabilities_match_the_codex_matrix() {
        let capabilities = codex_surface_manifest_capabilities();
        assert!(capabilities.contains(&"surface:terminal".to_owned()));
        assert!(capabilities.contains(&"surface:projectTree".to_owned()));
        assert!(capabilities.contains(&"surface:git".to_owned()));
        assert!(capabilities.contains(&"surface:artifacts".to_owned()));
        for hidden in [
            "surface:todos",
            "surface:chrome",
            "surface:documents",
            "surface:preview",
        ] {
            assert!(!capabilities.contains(&hidden.to_owned()), "{hidden}");
        }
    }
}
