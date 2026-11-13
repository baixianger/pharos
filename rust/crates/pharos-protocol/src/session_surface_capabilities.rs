//! Provider × right-panel-section capability manifests.
//!
//! **Generated** from the verified 2026-11-13 research matrix (`matrix/matrix.json`,
//! REPORT §3; supervisor gaps in `SUPERVISOR-GAPS.md` were addressed in REPORT §10.2).
//! This table is the in-code source of truth for which right-panel sections each adapter
//! kind can supply. `docs/providers/SURFACE-CAPABILITIES.md` is rendered from it by
//! `rust/crates/pharos-protocol/tests/surface_capabilities_doc.rs` and fails on drift.
//!
//! Do not hand-edit the table: change the matrix evidence (research) and regenerate,
//! then re-bless the generated doc.

use crate::session_surface::{
    SurfaceAdapterKind, SurfaceAdapterManifest, SurfaceCapability, SurfaceCapabilityEntry,
    SurfaceSectionKind,
};

/// Display metadata for one provider transport.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceAdapterSpec {
    pub adapter: SurfaceAdapterKind,
    pub display: &'static str,
    pub transport: &'static str,
}

/// All providers covered by the 2026-11-13 right-panel matrix (stable order).
pub const SURFACE_ADAPTERS: &[SurfaceAdapterSpec] = &[
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::Codex,
        display: "Codex app-server",
        transport: "json-rpc-stdio",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::Dsh,
        display: "DeepSeek Harness (dsh)",
        transport: "event-waterfall",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::CursorAcp,
        display: "Cursor ACP",
        transport: "acp-stdio",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::Claude,
        display: "Claude Code",
        transport: "tool-callback",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::Agy,
        display: "Antigravity (agy)",
        transport: "acp-stdio",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::OpenCode,
        display: "OpenCode",
        transport: "http-sse",
    },
    SurfaceAdapterSpec {
        adapter: SurfaceAdapterKind::Mcp,
        display: "MCP",
        transport: "json-rpc",
    },
];

/// One adapter's section table: `(section, capability, reason)`; the reason is
/// `Some(..)` for `derived`/`unsupported`/`unverified` and `None` for `supported`.
pub type SurfaceAdapterSections =
    &'static [(SurfaceSectionKind, SurfaceCapability, Option<&'static str>)];

const CODEX_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: app-server is a headless JSON-RPC protocol; full method+notification enumeration has no native panel surface.",
        ),
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Git, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: deliverables are assistant text or files (fileChange); no first-class report/document entity.",
        ),
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Unverified,
        Some("no separate todo entity: only items+status model is the plan (TurnPlanStep)."),
    ),
    (SurfaceSectionKind::Goal, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: no web-preview server, browser tab, or file/document preview; Thread.preview is a chat-list snippet.",
        ),
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const DSH_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Git, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Goal, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const CURSOR_ACP_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: ACP models sessions, modes, models, config options and updates - no panel surface.",
        ),
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Git,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: no structured git state in ACP; only shell text from execute tool calls.",
        ),
    ),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: only message chunks, tool calls, plan, modes/commands/config; no document artifact entity.",
        ),
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Goal,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: no goal field in ACP session state, no goal update variant, no goal command; only plan.",
        ),
    ),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Unsupported,
        Some("structural absence: ACP has no preview primitive."),
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const CLAUDE_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: CLI/stream-json has no panel model; transcript is the only native surface.",
        ),
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Git, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Goal, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: no web preview server, browser tab, or file preview primitive; Artifact publishes documents but does not preview session content.",
        ),
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const AGY_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Git, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Unverified,
        Some(
            "Found plan/artifact checklists and /tasks background-task list, but not a user-visible todo list model.",
        ),
    ),
    (SurfaceSectionKind::Goal, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const OPENCODE_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Git, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Plan, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Goal, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Supported,
        None,
    ),
    (SurfaceSectionKind::Cost, SurfaceCapability::Supported, None),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Supported,
        None,
    ),
];

const MCP_SECTIONS: SurfaceAdapterSections = &[
    (
        SurfaceSectionKind::Chrome,
        SurfaceCapability::Unsupported,
        Some("structural absence: MCP is a capability RPC protocol, not a session UI."),
    ),
    (
        SurfaceSectionKind::Terminal,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence at protocol level (a specific server can expose a shell tool; protocol does not standardize command output/exit codes).",
        ),
    ),
    (
        SurfaceSectionKind::ProjectTree,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Git,
        SurfaceCapability::Unsupported,
        Some("structural absence at protocol level."),
    ),
    (
        SurfaceSectionKind::Artifacts,
        SurfaceCapability::Unsupported,
        Some(
            "structural absence: resources can transport file bytes but MCP has no file-change/diff concept.",
        ),
    ),
    (
        SurfaceSectionKind::Images,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Documents,
        SurfaceCapability::Unsupported,
        Some("structural absence at protocol level."),
    ),
    (
        SurfaceSectionKind::Plan,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::Todos,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::Goal,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::ContextUsage,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::Cost,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::Model,
        SurfaceCapability::Unsupported,
        Some("structural absence for session-side model state."),
    ),
    (
        SurfaceSectionKind::McpServers,
        SurfaceCapability::Supported,
        None,
    ),
    (
        SurfaceSectionKind::Subagents,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::Preview,
        SurfaceCapability::Unsupported,
        Some("structural absence."),
    ),
    (
        SurfaceSectionKind::SessionStatus,
        SurfaceCapability::Unsupported,
        Some("structural absence: MCP has connection lifecycle, not a session-status model."),
    ),
];

/// Raw section table for one adapter kind.
fn adapter_sections(adapter: SurfaceAdapterKind) -> SurfaceAdapterSections {
    match adapter {
        SurfaceAdapterKind::Codex => CODEX_SECTIONS,
        SurfaceAdapterKind::Dsh => DSH_SECTIONS,
        SurfaceAdapterKind::CursorAcp => CURSOR_ACP_SECTIONS,
        SurfaceAdapterKind::Claude => CLAUDE_SECTIONS,
        SurfaceAdapterKind::Agy => AGY_SECTIONS,
        SurfaceAdapterKind::OpenCode => OPENCODE_SECTIONS,
        SurfaceAdapterKind::Mcp => MCP_SECTIONS,
    }
}

/// Capability of one section for one adapter kind.
pub fn surface_capability(
    adapter: SurfaceAdapterKind,
    section: SurfaceSectionKind,
) -> SurfaceCapability {
    adapter_sections(adapter)
        .iter()
        .find(|(kind, _, _)| *kind == section)
        .map(|(_, capability, _)| *capability)
        // A section missing from the table is not verified for this adapter.
        .unwrap_or(SurfaceCapability::Unverified)
}

/// Wire capability entry for one `(adapter, section)` pair.
pub fn surface_capability_entry(
    adapter: SurfaceAdapterKind,
    section: SurfaceSectionKind,
) -> SurfaceCapabilityEntry {
    let (_, capability, reason) = adapter_sections(adapter)
        .iter()
        .find(|(kind, _, _)| *kind == section)
        .expect("surface capability table covers every section kind");
    SurfaceCapabilityEntry {
        section,
        capability: *capability,
        source: adapter.as_str().to_string(),
        reason: reason.map(str::to_string),
    }
}

/// All capability entries for one adapter, in stable section order.
pub fn surface_capability_entries(adapter: SurfaceAdapterKind) -> Vec<SurfaceCapabilityEntry> {
    adapter_sections(adapter)
        .iter()
        .map(|(section, capability, reason)| SurfaceCapabilityEntry {
            section: *section,
            capability: *capability,
            source: adapter.as_str().to_string(),
            reason: reason.map(str::to_string),
        })
        .collect()
}

/// Adapter spec (display/transport) for one adapter kind.
fn adapter_spec(adapter: SurfaceAdapterKind) -> &'static SurfaceAdapterSpec {
    SURFACE_ADAPTERS
        .iter()
        .find(|spec| spec.adapter == adapter)
        .expect("every SurfaceAdapterKind has a spec")
}

/// Full manifest (adapter + transport + per-section capability entries) for one adapter.
pub fn surface_manifest(adapter: SurfaceAdapterKind) -> SurfaceAdapterManifest {
    let spec = adapter_spec(adapter);
    SurfaceAdapterManifest {
        adapter,
        display: spec.display.to_string(),
        transport: spec.transport.to_string(),
        entries: surface_capability_entries(adapter),
    }
}

/// Manifests for every adapter kind, in stable order.
pub fn all_surface_manifests() -> Vec<SurfaceAdapterManifest> {
    SURFACE_ADAPTERS
        .iter()
        .map(|spec| surface_manifest(spec.adapter))
        .collect()
}

/// Parse an adapter id string (`codex`, `dsh`, `cursor-acp`, …).
pub fn surface_adapter_from_str(value: &str) -> Option<SurfaceAdapterKind> {
    SURFACE_ADAPTERS
        .iter()
        .map(|spec| spec.adapter)
        .find(|adapter| adapter.as_str() == value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adapter_has_every_section_once() {
        for &adapter in SurfaceAdapterKind::all() {
            let entries = surface_capability_entries(adapter);
            assert_eq!(entries.len(), SurfaceSectionKind::all().len());
            for &kind in SurfaceSectionKind::all() {
                assert_eq!(
                    entries.iter().filter(|entry| entry.section == kind).count(),
                    1,
                    "{adapter:?} / {kind:?} must appear exactly once"
                );
            }
        }
    }

    #[test]
    fn reasons_are_present_exactly_when_not_supported() {
        for &adapter in SurfaceAdapterKind::all() {
            for entry in surface_capability_entries(adapter) {
                match entry.capability {
                    SurfaceCapability::Supported => assert!(
                        entry.reason.is_none(),
                        "{adapter:?} / {:?} is supported and must not carry a reason",
                        entry.section
                    ),
                    SurfaceCapability::Derived
                    | SurfaceCapability::Unsupported
                    | SurfaceCapability::Unverified => assert!(
                        entry
                            .reason
                            .as_deref()
                            .is_some_and(|reason| !reason.is_empty()),
                        "{adapter:?} / {:?} needs a reason",
                        entry.section
                    ),
                }
            }
        }
    }

    #[test]
    fn manifest_roundtrips_adapter_ids() {
        for manifest in all_surface_manifests() {
            assert_eq!(
                surface_adapter_from_str(manifest.adapter.as_str()),
                Some(manifest.adapter)
            );
            assert!(
                manifest
                    .entries
                    .iter()
                    .all(|entry| entry.source == manifest.adapter.as_str())
            );
        }
        assert!(surface_adapter_from_str("not-an-adapter").is_none());
    }
}
