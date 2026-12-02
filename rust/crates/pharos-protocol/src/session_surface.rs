//! Union right-panel session-surface contract (REPORT §5) — Phase 0: types only.
//!
//! This module is **additive** to the frozen `CONTRACTS_VERSION = "0.1.0"` Phase 0
//! surface (`REPORT §5.1`): a new `sessionSurface` resource with its own
//! [`SESSION_SURFACE_CONTRACT_VERSION`]. It contains pure serde domain types, the
//! provider-agnostic section enum, the section payload union and the additive
//! [`SurfaceEvent`] domain event. There is no IO, no UI, no HTTP, no adapter and no
//! vendor field name in this module.
//!
//! Layer split (REPORT §9):
//! - `pharos-protocol` (here): domain types + capability manifests
//!   ([`crate::session_surface_capabilities`]).
//! - `pharos-session`: projection (`surface`) and the durable `SurfaceStore`
//!   (`surface_store`) — Phase 1.
//! - `pharos-http`: additive routes/WS — Phase 2 (not in this commit).
//!
//! Honesty rules encoded here (REPORT §5.1):
//! - a section is only part of a snapshot when its capability is `Supported` or
//!   `Derived`; the projection rejects events for unsupported/unverified sections;
//! - every section carries `revision`, `updatedAt`, `source` provenance;
//! - `unsupported`/`unverified` entries carry a mandatory `reason`;
//! - cost is never synthesized: `CostSection::totalUsd` is only ever populated from
//!   a vendor USD field.
//!
//! Contract deviations from REPORT §5.3 (both are name collisions with the section
//! meta `source`/`updatedAt` fields, resolved here and documented in
//! `PHASE-0-1-DONE.md`):
//! - [`ContextUsageSection::usage_source`] serializes as `usageSource` and
//!   [`CostSection::cost_source`] as `costSource` (the §5.3 field name `source` is
//!   already the section meta adapter source).
//! - [`StatusSection`] has no separate data `updatedAt`; the section meta
//!   `updatedAt` is the last projection time. [`PlanSection`] likewise has no
//!   duplicated data `source`.

use serde::{Deserialize, Serialize};

use crate::{AdapterKind, session_surface_capabilities};

/// Additive `sessionSurface` contract revision (REPORT §5.1).
///
/// Separate from [`crate::CONTRACTS_VERSION`], which stays frozen at `0.1.0`: an
/// additive resource is negotiated by this own version, exactly like
/// `host_session::QUERY_VERSION` / `ACTION_VERSION`.
pub const SESSION_SURFACE_CONTRACT_VERSION: u32 = 1;

/// Every right-panel section, in stable contract order.
///
/// This is a **union**: each adapter declares in its manifest which of these it
/// can supply (see [`crate::session_surface_capabilities`]); a provider snapshot
/// only contains sections whose capability is `Supported`/`Derived`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceSectionKind {
    /// Panel chrome: host-owned tabs / presentations (dsh has a native tab registry).
    Chrome,
    /// Attached terminal sessions + recent command runs / output.
    Terminal,
    /// Session cwd / workspace roots / lazy file tree (tree bytes are fetched lazily).
    ProjectTree,
    /// Git worktree, branch, ahead/behind, dirty/staged/untracked counts.
    Git,
    /// Files the agent created/changed + diffs (full-replace section).
    Artifacts,
    /// Generated images / screenshots / attachments.
    Images,
    /// Reports / plans / deliverables that are documents rather than files.
    Documents,
    /// Plan mode entries + optional plan document.
    Plan,
    /// Todo list (§5.3: full-replace semantics).
    Todos,
    /// Goal / objective.
    Goal,
    /// Context-window and token usage.
    ContextUsage,
    /// Cost / credits / quota (never synthesized from tokens).
    Cost,
    /// Model / mode.
    Model,
    /// MCP servers attached to the session.
    McpServers,
    /// Subagents / background tasks.
    Subagents,
    /// Document / browser / artifact preview.
    Preview,
    /// Session status: activity, attention, title, turn.
    SessionStatus,
}

/// Stable order matching `matrix/matrix.json` `features` (REPORT §3.1).
pub const MATRIX_FEATURE_KEYS: [&str; 17] = [
    "right_panel_chrome",
    "terminal",
    "cwd_project_tree",
    "git_worktree_branch_status",
    "artifacts_diffs",
    "images_screenshots",
    "reports_documents",
    "plan",
    "todos",
    "goal",
    "context_token_usage",
    "cost",
    "model",
    "mcp_servers",
    "subagents",
    "preview",
    "session_status",
];

impl SurfaceSectionKind {
    /// All section kinds in stable contract order.
    pub const ALL: [SurfaceSectionKind; 17] = [
        Self::Chrome,
        Self::Terminal,
        Self::ProjectTree,
        Self::Git,
        Self::Artifacts,
        Self::Images,
        Self::Documents,
        Self::Plan,
        Self::Todos,
        Self::Goal,
        Self::ContextUsage,
        Self::Cost,
        Self::Model,
        Self::McpServers,
        Self::Subagents,
        Self::Preview,
        Self::SessionStatus,
    ];

    /// All section kinds in stable contract order.
    pub fn all() -> &'static [SurfaceSectionKind] {
        &Self::ALL
    }

    /// Wire (serde camelCase) string of this section kind.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Terminal => "terminal",
            Self::ProjectTree => "projectTree",
            Self::Git => "git",
            Self::Artifacts => "artifacts",
            Self::Images => "images",
            Self::Documents => "documents",
            Self::Plan => "plan",
            Self::Todos => "todos",
            Self::Goal => "goal",
            Self::ContextUsage => "contextUsage",
            Self::Cost => "cost",
            Self::Model => "model",
            Self::McpServers => "mcpServers",
            Self::Subagents => "subagents",
            Self::Preview => "preview",
            Self::SessionStatus => "sessionStatus",
        }
    }

    /// `matrix/matrix.json` feature key (REPORT §3.3) — snake_case, not the wire id.
    pub fn matrix_feature_key(self) -> &'static str {
        MATRIX_FEATURE_KEYS[self.index()]
    }

    /// Parse a `matrix/matrix.json` feature key.
    ///
    /// This is a **bijection** with [`Self::matrix_feature_key`]; unit-tested in
    /// `rust/crates/pharos-protocol/tests/surface_section_matrix.rs`.
    pub fn from_matrix_feature_key(key: &str) -> Option<Self> {
        MATRIX_FEATURE_KEYS
            .iter()
            .position(|candidate| *candidate == key)
            .map(|index| Self::ALL[index])
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .expect("SurfaceSectionKind::ALL lists every variant")
    }
}

/// Honesty flag for one section of one adapter kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceCapability {
    /// Native, structured vendor data.
    Supported,
    /// Host-derived data (e.g. a git probe in the session cwd); the UI must badge it.
    Derived,
    /// The vendor exposes nothing for this section: the section is hidden.
    Unsupported,
    /// The adapter has not verified this section yet: hidden until verified.
    Unverified,
}

impl SurfaceCapability {
    /// Visible sections are only `supported`/`derived`; hidden ones must never
    /// appear in a snapshot (REPORT §5.1 rule 4).
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Supported | Self::Derived)
    }

    /// Wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Derived => "derived",
            Self::Unsupported => "unsupported",
            Self::Unverified => "unverified",
        }
    }
}

/// One capability flag for one `(adapter, section)` pair (REPORT §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceCapabilityEntry {
    pub section: SurfaceSectionKind,
    pub capability: SurfaceCapability,
    /// Adapter kind id: `codex|dsh|cursor-acp|claude|agy|opencode|mcp`.
    pub source: String,
    /// Required for `derived`/`unsupported`/`unverified`; absent for `supported`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Provider kind for the right-panel section matrix (`matrix/matrix.json`).
///
/// Separate from [`AdapterKind`] because the research matrix distinguishes
/// `cursor-acp` (ACP transport) from Cursor argv, includes `opencode`, and treats
/// MCP as a client-side contributor. [`AdapterKind::surface_adapter`] maps the
/// runtime kinds that have a right-panel surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceAdapterKind {
    Codex,
    Dsh,
    CursorAcp,
    Claude,
    Agy,
    OpenCode,
    Mcp,
}

impl SurfaceAdapterKind {
    /// All matrix providers in stable order.
    pub const ALL: [SurfaceAdapterKind; 7] = [
        Self::Codex,
        Self::Dsh,
        Self::CursorAcp,
        Self::Claude,
        Self::Agy,
        Self::OpenCode,
        Self::Mcp,
    ];

    /// All matrix providers in stable order.
    pub fn all() -> &'static [SurfaceAdapterKind] {
        &Self::ALL
    }

    /// Wire/source id (`matrix/matrix.json` provider key).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::CursorAcp => "cursor-acp",
            Self::Claude => "claude",
            Self::Agy => "agy",
            Self::OpenCode => "opencode",
            Self::Mcp => "mcp",
        }
    }
}

impl AdapterKind {
    /// Right-panel surface kind for a runtime adapter kind.
    ///
    /// `currency`: `AdapterKind::Cursor` is the argv transport, which has no
    /// right-panel protocol (the ACP transport is `SurfaceAdapterKind::CursorAcp`);
    /// `grokbot` is a human proxy, not a session driver. Both return `None` and
    /// must not be given a fabricated section manifest.
    pub fn surface_adapter(self) -> Option<SurfaceAdapterKind> {
        match self {
            Self::Codex => Some(SurfaceAdapterKind::Codex),
            Self::Dsh => Some(SurfaceAdapterKind::Dsh),
            Self::Agy => Some(SurfaceAdapterKind::Agy),
            Self::CursorAcp => Some(SurfaceAdapterKind::CursorAcp),
            Self::Claude => Some(SurfaceAdapterKind::Claude),
            Self::OpenCode => Some(SurfaceAdapterKind::OpenCode),
            Self::Cursor | Self::Grokbot | Self::Acp => None,
        }
    }
}

/// Additive extension of the adapter manifest: which sections an adapter kind can
/// supply, with the capability flag source of truth (REPORT §9 Phase 0 item 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceAdapterManifest {
    pub adapter: SurfaceAdapterKind,
    /// Display name for docs/UI (never used for routing).
    pub display: String,
    /// Transport description (`json-rpc-stdio|event-waterfall|acp-stdio|…`).
    pub transport: String,
    pub entries: Vec<SurfaceCapabilityEntry>,
}

/// Capability manifest for one adapter kind (see [`session_surface_capabilities`]).
pub fn surface_manifest(adapter: SurfaceAdapterKind) -> SurfaceAdapterManifest {
    session_surface_capabilities::surface_manifest(adapter)
}

/// Capability manifest for every adapter kind.
pub fn all_surface_manifests() -> Vec<SurfaceAdapterManifest> {
    session_surface_capabilities::all_surface_manifests()
}

/// Capability of one section for one adapter kind.
pub fn surface_capability(
    adapter: SurfaceAdapterKind,
    section: SurfaceSectionKind,
) -> SurfaceCapability {
    session_surface_capabilities::surface_capability(adapter, section)
}

/// Wire capability entry for one `(adapter, section)` pair.
pub fn surface_capability_entry(
    adapter: SurfaceAdapterKind,
    section: SurfaceSectionKind,
) -> SurfaceCapabilityEntry {
    session_surface_capabilities::surface_capability_entry(adapter, section)
}

/// All capability entries for one adapter, in stable section order.
pub fn surface_capability_entries(adapter: SurfaceAdapterKind) -> Vec<SurfaceCapabilityEntry> {
    session_surface_capabilities::surface_capability_entries(adapter)
}

// ---------------------------------------------------------------------------
// Snapshot
// ---------------------------------------------------------------------------

/// One session's right-panel snapshot: capability flags + small sections only.
///
/// Large payloads (file tree pages, file/diff/image bytes, terminal output,
/// command logs) are fetched lazily per section (REPORT §5.1 rule 2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSurface {
    /// [`SESSION_SURFACE_CONTRACT_VERSION`].
    pub schema_version: u32,
    pub session_id: String,
    /// Monotonic surface revision: the refetch token for races/reconnects.
    pub revision: u64,
    /// RFC3339 generation time.
    pub generated_at: String,
    /// [`SurfaceAdapterKind::as_str`].
    pub adapter_kind: String,
    pub capabilities: Vec<SurfaceCapabilityEntry>,
    /// Only `supported`/`derived` sections are present.
    pub sections: SurfaceSections,
}

impl SessionSurface {
    /// Parsed adapter kind, when the stored string is a known matrix provider.
    pub fn adapter(&self) -> Option<SurfaceAdapterKind> {
        session_surface_capabilities::surface_adapter_from_str(&self.adapter_kind)
    }

    /// True when this snapshot only contains visible (supported/derived) sections.
    ///
    /// Capability honesty gate reused by projection/store tests (REPORT §9
    /// Phase 3 "Capability honesty tests": every unsupported section must never
    /// appear in a snapshot).
    pub fn satisfies_capability_honesty(&self) -> bool {
        let Some(adapter) = self.adapter() else {
            return false;
        };
        self.sections.kinds().into_iter().all(|kind| {
            surface_capability(adapter, kind).is_visible()
                && self
                    .capabilities
                    .iter()
                    .any(|entry| entry.section == kind && entry.capability.is_visible())
        })
    }
}

/// The union of present right-panel sections.
///
/// Every field is optional; `None` means the section is absent (unsupported,
/// unverified, or simply no data captured yet). `Some` always means "this section
/// has data with the capability declared in [`SessionSurface::capabilities`]".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceSections {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chrome: Option<ChromeSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_tree: Option<ProjectTreeSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<ArtifactsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<ImagesSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<DocumentsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos: Option<TodosSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<ContextUsageSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<CostSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<McpSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<SubagentsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<PreviewSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_status: Option<StatusSection>,
}

impl SurfaceSections {
    /// Present section kinds, in stable contract order.
    pub fn kinds(&self) -> Vec<SurfaceSectionKind> {
        let mut kinds = Vec::with_capacity(17);
        if self.chrome.is_some() {
            kinds.push(SurfaceSectionKind::Chrome);
        }
        if self.terminal.is_some() {
            kinds.push(SurfaceSectionKind::Terminal);
        }
        if self.project_tree.is_some() {
            kinds.push(SurfaceSectionKind::ProjectTree);
        }
        if self.git.is_some() {
            kinds.push(SurfaceSectionKind::Git);
        }
        if self.artifacts.is_some() {
            kinds.push(SurfaceSectionKind::Artifacts);
        }
        if self.images.is_some() {
            kinds.push(SurfaceSectionKind::Images);
        }
        if self.documents.is_some() {
            kinds.push(SurfaceSectionKind::Documents);
        }
        if self.plan.is_some() {
            kinds.push(SurfaceSectionKind::Plan);
        }
        if self.todos.is_some() {
            kinds.push(SurfaceSectionKind::Todos);
        }
        if self.goal.is_some() {
            kinds.push(SurfaceSectionKind::Goal);
        }
        if self.context_usage.is_some() {
            kinds.push(SurfaceSectionKind::ContextUsage);
        }
        if self.cost.is_some() {
            kinds.push(SurfaceSectionKind::Cost);
        }
        if self.model.is_some() {
            kinds.push(SurfaceSectionKind::Model);
        }
        if self.mcp_servers.is_some() {
            kinds.push(SurfaceSectionKind::McpServers);
        }
        if self.subagents.is_some() {
            kinds.push(SurfaceSectionKind::Subagents);
        }
        if self.preview.is_some() {
            kinds.push(SurfaceSectionKind::Preview);
        }
        if self.session_status.is_some() {
            kinds.push(SurfaceSectionKind::SessionStatus);
        }
        kinds
    }

    /// True when the given section is present.
    pub fn is_present(&self, kind: SurfaceSectionKind) -> bool {
        self.get(kind).is_some()
    }

    /// Borrow one present section.
    pub fn get(&self, kind: SurfaceSectionKind) -> Option<SurfaceSectionRef<'_>> {
        // Section variants have different types, so expose revisions/source only.
        match kind {
            SurfaceSectionKind::Chrome => self
                .chrome
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Terminal => self
                .terminal
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::ProjectTree => self
                .project_tree
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Git => self
                .git
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Artifacts => self
                .artifacts
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Images => self
                .images
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Documents => self
                .documents
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Plan => self
                .plan
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Todos => self
                .todos
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Goal => self
                .goal
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::ContextUsage => self
                .context_usage
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Cost => self
                .cost
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Model => self
                .model
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::McpServers => self
                .mcp_servers
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Subagents => self
                .subagents
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::Preview => self
                .preview
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
            SurfaceSectionKind::SessionStatus => self
                .session_status
                .as_ref()
                .map(|section| SurfaceSectionRef::new(section.revision, &section.source)),
        }
    }

    /// Revision of one present section.
    pub fn section_revision(&self, kind: SurfaceSectionKind) -> Option<u64> {
        self.get(kind).map(|section| section.revision)
    }
}

/// Borrowed provenance view of one present section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceSectionRef<'a> {
    pub revision: u64,
    pub source: &'a str,
}

impl<'a> SurfaceSectionRef<'a> {
    fn new(revision: u64, source: &'a str) -> Self {
        Self { revision, source }
    }
}

/// `skip_serializing_if` helper: section meta revisions start at 0 and are only
/// serialized once the projection assigned a real revision.
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

// ---------------------------------------------------------------------------
// Section payloads (REPORT §5.3; every struct carries revision/updatedAt/source)
// ---------------------------------------------------------------------------

/// Panel chrome. dsh contributes real tabs; others get host-owned chrome with no
/// provider tabs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// `"tabs" | "docked" | "host"`.
    pub surface: String,
    #[serde(default)]
    pub presentations: Vec<String>,
    #[serde(default)]
    pub tabs: Vec<SurfaceTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
}

/// One right-panel tab registered by the provider chrome.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceTab {
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub builtin: bool,
}

/// Terminal / command output. dsh = PTY sessions + jobs, codex =
/// `commandExecution` items, cursor = `execute` tool calls.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub sessions: Vec<TerminalSession>,
    #[serde(default)]
    pub recent_commands: Vec<CommandRun>,
    /// Storage cap/eviction marker (REPORT §5.6); never silently truncate.
    #[serde(default)]
    pub truncated: bool,
}

/// One attached terminal session (PTY).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSession {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    /// `running | exited | failed`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// One captured command run (preview only; full output is a lazy store read).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRun {
    pub id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// `pending | running | completed | failed`.
    pub status: String,
    pub output_preview: String,
    pub output_bytes: u64,
    pub truncated: bool,
    /// `bash | job | tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Project dir / cwd / file tree. Tree bytes are lazy (`SurfaceStore`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTreeSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_count: Option<u64>,
}

/// Git state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub is_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_porcelain: Option<String>,
    pub changed: u32,
    pub staged: u32,
    pub untracked: u32,
    /// Only set for host-probed git (the section is then `derived` + badged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
}

/// Artifacts (files the agent created/changed) + diff summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactsSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub items: Vec<ArtifactItem>,
    pub total_additions: u64,
    pub total_deletions: u64,
    /// Storage cap/eviction marker (REPORT §5.6).
    #[serde(default)]
    pub truncated: bool,
}

/// One artifact file with diff summary (diff body is lazy).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactItem {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_path: Option<String>,
    /// `added | modified | deleted | renamed | untracked`.
    pub change: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
    pub binary: bool,
    pub oversized: bool,
    pub has_diff: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_url: Option<String>,
}

/// Generated images / screenshots / attachments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagesSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub items: Vec<ImageItem>,
}

/// One image item (bytes are fetched lazily via `contentUrl`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageItem {
    pub id: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `user-attachment | tool-result | screenshot | generated`.
    pub source: String,
    pub content_url: String,
}

/// Reports / documents / deliverables.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentsSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub items: Vec<DocumentItem>,
}

/// One document/deliverable item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentItem {
    pub id: String,
    pub title: String,
    /// `report | plan | walkthrough | diagram | recording | artifact | file`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

/// Plan / plan-mode section.
///
/// Note: REPORT §5.3 lists a `source` data field here; it is not duplicated because
/// the section meta `source` already records the adapter origin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub entries: Vec<PlanEntry>,
    pub active: bool,
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<PlanDocument>,
}

/// One plan step (vendor plan status).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub step: String,
    /// `pending | inProgress | completed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
}

/// Optional plan document attached to the plan section (lazy content).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDocument {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_url: Option<String>,
}

/// Todo list. REPORT §5.3: full-replace semantics; `fullReplace` records that the
/// producer replaces the whole list rather than merging.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodosSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub items: Vec<SurfaceTodo>,
    pub full_replace: bool,
}

/// Todo item shape identical to the composer-band `pharos_api::SessionTodo`
/// wire shape (`text`/`status`/`priority`); `pharos-api` converts both ways.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceTodo {
    pub text: String,
    pub status: SurfaceTodoStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

/// Todo status, wire-compatible with `pharos_api::TodoStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceTodoStatus {
    Pending,
    InProgress,
    Completed,
    Unknown,
}

/// Goal section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<SurfaceGoal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds_started: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// Goal shape identical to the composer-band `pharos_api::SessionGoal` wire shape.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceGoal {
    pub objective: String,
    pub status: String,
}

/// Display-only window fill from used/limit. Returns `None` (unknown) when either
/// side is missing or the window is zero — never invents a default window.
pub fn context_fill_percent(used_tokens: Option<u64>, context_window: Option<u64>) -> Option<u8> {
    match (used_tokens, context_window) {
        (Some(used), Some(window)) if window > 0 => {
            let capped = used.min(window);
            Some((((capped as u128) * 100) / (window as u128)).min(100) as u8)
        }
        _ => None,
    }
}

/// Context / token usage. `usageSource` is `"vendor" | "derived"`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsageSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default)]
    pub breakdown: Vec<UsageBreakdown>,
    #[serde(rename = "usageSource")]
    pub usage_source: String,
}

/// One context-usage breakdown row (dsh system/tools/messages, claude per-model).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdown {
    pub label: String,
    pub tokens: u64,
}

/// Cost / credits / quota. `totalUsd` is only ever set from a vendor USD field;
/// tokens are never converted into dollars (REPORT §5.1 rule 4).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits_balance: Option<String>,
    #[serde(default)]
    pub quota: Vec<QuotaWindow>,
    #[serde(default)]
    pub turn_costs: Vec<TurnCost>,
    #[serde(rename = "costSource")]
    pub cost_source: String,
}

/// One provider quota window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

/// One per-turn cost row.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCost {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// Model / mode.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub available_models: Vec<String>,
    #[serde(default)]
    pub available_modes: Vec<String>,
}

/// MCP servers section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub servers: Vec<McpServer>,
}

/// One MCP server (shape mirrors MCP initialize + tools/resources/prompts).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    pub name: String,
    /// `stdio | sse | http`.
    pub transport: String,
    /// `connected | pending | failed | disabled | needsAuth`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Subagents / background agents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentsSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub tasks: Vec<SubagentTask>,
}

/// One subagent/background task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTask {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// `pending | running | completed | failed | cancelled | killed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_url: Option<String>,
}

/// Preview (document/browser/artifact).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// `document | browser | artifact`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// `available | starting | stopped`.
    pub status: String,
}

/// Session status: activity/attention/title/turn.
///
/// Note: REPORT §5.3 lists a data `updatedAt` here; it is not duplicated because
/// the section meta `updatedAt` is the projection time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSection {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// `idle | working | needsHuman | stopped | unknown`.
    pub activity: String,
    /// `waitingForApproval | waitingForInput`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnRef>,
}

/// Reference to the current/updated turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRef {
    pub turn_number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    pub status: String,
}

// ---------------------------------------------------------------------------
// Domain events (REPORT §5.4 shape; Phase 1 input — adapters are not wired yet)
// ---------------------------------------------------------------------------

/// Additive domain event fed to the `pharos-session` surface projection.
///
/// Adapters normalize vendor frames into these events (Phase 3); tests feed them
/// directly (Phase 1). Every [`SurfaceSectionEvent`] variant is a **full
/// replacement** for its section — the projection never merges list data across
/// events (REPORT §9 Phase 1 "full-replace semantics for todos/artifacts").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceEvent {
    /// Session this event belongs to; the projection rejects foreign ids.
    pub session_id: String,
    /// Turn number when the vendor frame carries one (used for update coalescing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    /// RFC3339 vendor/host time of the change; the projection falls back to its
    /// clock when absent (replay fixtures omit it and use a deterministic clock).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<String>,
    pub kind: SurfaceSectionEvent,
}

impl SurfaceEvent {
    /// Build an event for `session_id` with no turn/timestamp context.
    pub fn new(session_id: impl Into<String>, kind: SurfaceSectionEvent) -> Self {
        Self {
            session_id: session_id.into(),
            turn: None,
            occurred_at: None,
            kind,
        }
    }

    /// Attach the turn number.
    pub fn from_turn(mut self, turn: u32) -> Self {
        self.turn = Some(turn);
        self
    }

    /// Attach the vendor/host RFC3339 occurrence time.
    pub fn occurred_at(mut self, occurred_at: impl Into<String>) -> Self {
        self.occurred_at = Some(occurred_at.into());
        self
    }
}

/// One section snapshot carried by a [`SurfaceEvent`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "section", content = "payload", rename_all = "camelCase")]
pub enum SurfaceSectionEvent {
    Chrome(ChromeSection),
    Terminal(TerminalSection),
    ProjectTree(ProjectTreeSection),
    Git(GitSection),
    Artifacts(ArtifactsSection),
    Images(ImagesSection),
    Documents(DocumentsSection),
    Plan(PlanSection),
    Todos(TodosSection),
    Goal(GoalSection),
    ContextUsage(ContextUsageSection),
    Cost(CostSection),
    Model(ModelSection),
    McpServers(McpSection),
    Subagents(SubagentsSection),
    Preview(PreviewSection),
    SessionStatus(StatusSection),
}

impl SurfaceSectionEvent {
    /// Section kind carried by this event.
    pub fn kind(&self) -> SurfaceSectionKind {
        match self {
            Self::Chrome(_) => SurfaceSectionKind::Chrome,
            Self::Terminal(_) => SurfaceSectionKind::Terminal,
            Self::ProjectTree(_) => SurfaceSectionKind::ProjectTree,
            Self::Git(_) => SurfaceSectionKind::Git,
            Self::Artifacts(_) => SurfaceSectionKind::Artifacts,
            Self::Images(_) => SurfaceSectionKind::Images,
            Self::Documents(_) => SurfaceSectionKind::Documents,
            Self::Plan(_) => SurfaceSectionKind::Plan,
            Self::Todos(_) => SurfaceSectionKind::Todos,
            Self::Goal(_) => SurfaceSectionKind::Goal,
            Self::ContextUsage(_) => SurfaceSectionKind::ContextUsage,
            Self::Cost(_) => SurfaceSectionKind::Cost,
            Self::Model(_) => SurfaceSectionKind::Model,
            Self::McpServers(_) => SurfaceSectionKind::McpServers,
            Self::Subagents(_) => SurfaceSectionKind::Subagents,
            Self::Preview(_) => SurfaceSectionKind::Preview,
            Self::SessionStatus(_) => SurfaceSectionKind::SessionStatus,
        }
    }

    /// Stamp the projection-owned provenance fields.
    ///
    /// Adapters send payload data only; revision/updatedAt/source are assigned by
    /// `pharos-session` so vendor code can never fake revisions.
    pub fn set_meta(&mut self, revision: u64, updated_at: &str, source: &str) {
        let (revision_slot, updated_at_slot, source_slot) = match self {
            Self::Chrome(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Terminal(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::ProjectTree(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Git(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Artifacts(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Images(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Documents(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Plan(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Todos(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Goal(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::ContextUsage(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Cost(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Model(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::McpServers(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Subagents(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::Preview(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
            Self::SessionStatus(section) => (
                &mut section.revision,
                &mut section.updated_at,
                &mut section.source,
            ),
        };
        *revision_slot = revision;
        *updated_at_slot = updated_at.to_string();
        *source_slot = source.to_string();
    }

    /// Store this section snapshot in a [`SurfaceSections`] container.
    pub fn insert_into(self, sections: &mut SurfaceSections) {
        match self {
            Self::Chrome(section) => sections.chrome = Some(section),
            Self::Terminal(section) => sections.terminal = Some(section),
            Self::ProjectTree(section) => sections.project_tree = Some(section),
            Self::Git(section) => sections.git = Some(section),
            Self::Artifacts(section) => sections.artifacts = Some(section),
            Self::Images(section) => sections.images = Some(section),
            Self::Documents(section) => sections.documents = Some(section),
            Self::Plan(section) => sections.plan = Some(section),
            Self::Todos(section) => sections.todos = Some(section),
            Self::Goal(section) => sections.goal = Some(section),
            Self::ContextUsage(section) => sections.context_usage = Some(section),
            Self::Cost(section) => sections.cost = Some(section),
            Self::Model(section) => sections.model = Some(section),
            Self::McpServers(section) => sections.mcp_servers = Some(section),
            Self::Subagents(section) => sections.subagents = Some(section),
            Self::Preview(section) => sections.preview = Some(section),
            Self::SessionStatus(section) => sections.session_status = Some(section),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_version_is_additive_one() {
        // Chat contracts changed; the independent Session surface remains v1.
        assert_eq!(crate::CONTRACTS_VERSION, "0.5.0");
        assert_eq!(SESSION_SURFACE_CONTRACT_VERSION, 1);
    }

    #[test]
    fn section_kind_wire_ids_are_unique() {
        let mut wire: Vec<&str> = SurfaceSectionKind::all()
            .iter()
            .map(|k| k.as_str())
            .collect();
        wire.sort_unstable();
        wire.dedup();
        assert_eq!(wire.len(), SurfaceSectionKind::all().len());
    }

    #[test]
    fn section_kinds_and_matrix_keys_are_a_bijection() {
        assert_eq!(SurfaceSectionKind::all().len(), MATRIX_FEATURE_KEYS.len());
        for kind in SurfaceSectionKind::all() {
            let key = kind.matrix_feature_key();
            assert_eq!(
                SurfaceSectionKind::from_matrix_feature_key(key),
                Some(*kind)
            );
        }
        let mut keys: Vec<&str> = MATRIX_FEATURE_KEYS.to_vec();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), MATRIX_FEATURE_KEYS.len());
    }

    #[test]
    fn capability_visibility_matches_honesty_rule() {
        assert!(SurfaceCapability::Supported.is_visible());
        assert!(SurfaceCapability::Derived.is_visible());
        assert!(!SurfaceCapability::Unsupported.is_visible());
        assert!(!SurfaceCapability::Unverified.is_visible());
    }

    #[test]
    fn adapter_kind_surface_mapping_is_honest() {
        assert_eq!(
            AdapterKind::Codex.surface_adapter(),
            Some(SurfaceAdapterKind::Codex)
        );
        assert_eq!(
            AdapterKind::Dsh.surface_adapter(),
            Some(SurfaceAdapterKind::Dsh)
        );
        assert_eq!(
            AdapterKind::Claude.surface_adapter(),
            Some(SurfaceAdapterKind::Claude)
        );
        // Cursor argv has no right-panel protocol; grokbot is a human proxy.
        assert_eq!(AdapterKind::Cursor.surface_adapter(), None);
        assert_eq!(AdapterKind::Grokbot.surface_adapter(), None);
    }

    #[test]
    fn event_payload_omits_projection_owned_meta_and_roundtrips() {
        let event = SurfaceEvent::new(
            "sess-1",
            SurfaceSectionEvent::Todos(TodosSection {
                items: vec![SurfaceTodo {
                    text: "fake todo".into(),
                    status: SurfaceTodoStatus::InProgress,
                    priority: None,
                }],
                full_replace: true,
                ..TodosSection::default()
            }),
        )
        .from_turn(3)
        .occurred_at("2026-01-02T03:04:05Z");
        let value = serde_json::to_value(&event).expect("serialize");
        assert_eq!(value["kind"]["section"], "todos");
        assert!(value["kind"]["payload"].get("revision").is_none());
        assert!(value["kind"]["payload"].get("updatedAt").is_none());
        assert!(value["kind"]["payload"].get("source").is_none());
        assert_eq!(value["kind"]["payload"]["fullReplace"], true);
        assert_eq!(value["kind"]["payload"]["items"][0]["status"], "inProgress");

        let decoded: SurfaceEvent = serde_json::from_value(value).expect("deserialize");
        assert_eq!(decoded, event);
    }

    #[test]
    fn snapshot_roundtrips_with_visible_sections_only() {
        let surface = SessionSurface {
            schema_version: SESSION_SURFACE_CONTRACT_VERSION,
            session_id: "sess-fake-1".into(),
            revision: 7,
            generated_at: "2026-01-02T03:04:05Z".into(),
            adapter_kind: "dsh".into(),
            capabilities: surface_capability_entries(SurfaceAdapterKind::Dsh),
            sections: SurfaceSections {
                model: Some(ModelSection {
                    revision: 2,
                    updated_at: "2026-01-02T03:04:05Z".into(),
                    source: "dsh".into(),
                    model: Some("fake-model".into()),
                    ..ModelSection::default()
                }),
                ..SurfaceSections::default()
            },
        };
        assert!(surface.satisfies_capability_honesty());
        let value = serde_json::to_value(&surface).expect("serialize");
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["sections"]["model"]["revision"], 2);
        assert_eq!(
            value["sections"]["model"]["updatedAt"],
            "2026-01-02T03:04:05Z"
        );
        assert!(value["sections"].get("todos").is_none());
        let decoded: SessionSurface = serde_json::from_value(value).expect("deserialize");
        assert_eq!(decoded, surface);
    }

    #[test]
    fn context_fill_percent_unknown_when_incomplete() {
        assert_eq!(context_fill_percent(Some(50), Some(200)), Some(25));
        assert_eq!(context_fill_percent(Some(250), Some(200)), Some(100));
        assert_eq!(context_fill_percent(None, Some(200)), None);
        assert_eq!(context_fill_percent(Some(50), None), None);
        assert_eq!(context_fill_percent(Some(50), Some(0)), None);
    }

    #[test]
    fn snapshot_honesty_rejects_invisible_section() {
        let mut sections = SurfaceSections::default();
        // codex `todos` is unverified in the matrix: it must never be present.
        SurfaceSectionEvent::Todos(TodosSection {
            full_replace: true,
            ..TodosSection::default()
        })
        .insert_into(&mut sections);
        let surface = SessionSurface {
            schema_version: SESSION_SURFACE_CONTRACT_VERSION,
            session_id: "sess-fake-2".into(),
            revision: 1,
            generated_at: "2026-01-02T03:04:05Z".into(),
            adapter_kind: "codex".into(),
            capabilities: surface_capability_entries(SurfaceAdapterKind::Codex),
            sections,
        };
        assert!(!surface.satisfies_capability_honesty());
    }
}
