//! Event → right-panel section projection (`REPORT §9 Phase 1`).
//!
//! [`SurfaceProjection`] owns one session's union snapshot in memory: adapters
//! normalize vendor frames into [`pharos_protocol::session_surface::SurfaceEvent`]s
//! (Phase 3; tests feed them directly here), this module applies them to section
//! state, assigns revisions/provenance, and coalesces high-frequency updates.
//!
//! Semantics (contract in `pharos-protocol/src/session_surface.rs`):
//! - **Full replace**: every event replaces its whole section (todos/artifacts
//!   included); there is no list merging across events.
//! - **Capability honesty**: an event for a section whose declared capability is
//!   `unsupported`/`unverified` is rejected with
//!   [`SurfaceProjectionError::UnsupportedSection`] and the section never appears
//!   in a snapshot (REPORT §9 Phase 3 honesty gate, enforced already here).
//! - **Revisions**: the section revision increments on every applied content
//!   change; the surface revision increments once per persisted snapshot from
//!   which a client can refetch. High-frequency sections (`contextUsage`, `cost`,
//!   `terminal`) coalesce to **at most one surface update per turn-second**
//!   (REPORT §9 Phase 1); discrete sections always bump.
//! - **Provenance**: the projection (not the adapter) stamps
//!   `revision`/`updatedAt`/`source`, so vendor frames can never fake revisions.
//!
//! Persistence is [`crate::surface_store::SurfaceStore`]; this module is pure
//! in-memory logic with an injectable clock for deterministic tests.

use pharos_protocol::session_surface::{
    SESSION_SURFACE_CONTRACT_VERSION, SessionSurface, SurfaceAdapterKind, SurfaceCapability,
    SurfaceCapabilityEntry, SurfaceEvent, SurfaceSectionKind, SurfaceSections, surface_capability,
    surface_capability_entries,
};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Sections whose updates are high-frequency streaming data. They coalesce to at
/// most one surface-revision bump per `(turn, wall-clock second)`.
pub const HIGH_FREQUENCY_SECTIONS: [SurfaceSectionKind; 3] = [
    SurfaceSectionKind::ContextUsage,
    SurfaceSectionKind::Cost,
    SurfaceSectionKind::Terminal,
];

/// Maximum persisted updates for a high-frequency section per turn-second.
pub const MAX_UPDATES_PER_TURN_SECOND: u32 = 1;

/// Result of one applied event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceUpdate {
    /// Surface revision after this event (unchanged when `coalesced`).
    pub revision: u64,
    /// Section that changed.
    pub section: SurfaceSectionKind,
    /// Per-section revision after this event (always increments).
    pub section_revision: u64,
    /// `true` when the content changed but the surface revision was coalesced.
    pub coalesced: bool,
}

/// Projection failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SurfaceProjectionError {
    /// The event addressed a different session than this projection owns.
    #[error("session mismatch: projection is {expected}, event is {actual}")]
    SessionMismatch { expected: String, actual: String },
    /// The adapter cannot supply this section (capability honesty).
    #[error("adapter {adapter:?} cannot supply section {section:?} ({capability:?}): {reason}")]
    UnsupportedSection {
        adapter: SurfaceAdapterKind,
        section: SurfaceSectionKind,
        capability: SurfaceCapability,
        reason: String,
    },
    /// `occurredAt` was present but not an RFC3339 timestamp.
    #[error("invalid occurredAt RFC3339 timestamp: {value}")]
    InvalidTimestamp { value: String },
}

/// One session's in-memory union surface projection.
#[derive(Debug, Clone)]
pub struct SurfaceProjection {
    session_id: String,
    adapter: SurfaceAdapterKind,
    sections: SurfaceSections,
    capabilities: Vec<SurfaceCapabilityEntry>,
    revision: u64,
    generated_at: String,
    /// Last emitted `(turn, unix second)` for coalescing.
    last_emitted: Option<(u32, i64)>,
}

impl SurfaceProjection {
    /// New empty projection for `session_id` supplied by `adapter`.
    pub fn new(session_id: impl Into<String>, adapter: SurfaceAdapterKind) -> Self {
        let session_id = session_id.into();
        Self {
            session_id,
            adapter,
            sections: SurfaceSections::default(),
            capabilities: surface_capability_entries(adapter),
            revision: 0,
            generated_at: now_rfc3339(),
            last_emitted: None,
        }
    }

    /// Override the initial generation time (deterministic tests/replay clocks).
    pub fn with_generated_at(mut self, generated_at: impl Into<String>) -> Self {
        self.generated_at = generated_at.into();
        self
    }

    /// Rebuild a projection from a persisted snapshot, preserving the recorded
    /// revision/section state so a restart or WS reconnect never rolls the
    /// surface back (REPORT §5.6 durable store + §5.5 `{sinceRevision}` replay).
    ///
    /// Returns `None` when the stored snapshot is not contract-valid or is not
    /// capability-honest; the caller must never silently reset corrupt data.
    pub fn from_snapshot(surface: SessionSurface) -> Option<Self> {
        if surface.schema_version != SESSION_SURFACE_CONTRACT_VERSION {
            return None;
        }
        let adapter = surface.adapter()?;
        if !surface.satisfies_capability_honesty() {
            return None;
        }
        Some(Self {
            session_id: surface.session_id,
            adapter,
            sections: surface.sections,
            capabilities: surface.capabilities,
            revision: surface.revision,
            generated_at: surface.generated_at,
            last_emitted: None,
        })
    }

    /// Session this projection belongs to.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Adapter kind this projection was built for.
    pub fn adapter(&self) -> SurfaceAdapterKind {
        self.adapter
    }

    /// Current surface revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Current section state.
    pub fn sections(&self) -> &SurfaceSections {
        &self.sections
    }

    /// Capability flag for one section of this adapter.
    pub fn capability(&self, section: SurfaceSectionKind) -> SurfaceCapability {
        surface_capability(self.adapter, section)
    }

    /// Apply one event using the system clock.
    pub fn apply(&mut self, event: SurfaceEvent) -> Result<SurfaceUpdate, SurfaceProjectionError> {
        self.apply_at(event, OffsetDateTime::now_utc())
    }

    /// Apply one event at an explicit host time (tests/replay: deterministic).
    pub fn apply_at(
        &mut self,
        event: SurfaceEvent,
        at: OffsetDateTime,
    ) -> Result<SurfaceUpdate, SurfaceProjectionError> {
        if event.session_id != self.session_id {
            return Err(SurfaceProjectionError::SessionMismatch {
                expected: self.session_id.clone(),
                actual: event.session_id,
            });
        }

        let section = event.kind.kind();
        let capability = self.capability(section);
        if !capability.is_visible() {
            let reason = self
                .capabilities
                .iter()
                .find(|entry| entry.section == section)
                .and_then(|entry| entry.reason.clone())
                .unwrap_or_else(|| "not verified for this adapter".to_string());
            return Err(SurfaceProjectionError::UnsupportedSection {
                adapter: self.adapter,
                section,
                capability,
                reason,
            });
        }

        let updated_at = match event.occurred_at.as_deref() {
            Some(value) => parse_rfc3339(value)?,
            None => format_rfc3339(at),
        };
        let section_revision = self.sections.section_revision(section).unwrap_or(0) + 1;

        let mut payload = event.kind;
        payload.set_meta(section_revision, &updated_at, self.adapter.as_str());
        payload.insert_into(&mut self.sections);

        let coalesced = self.coalesce(event.turn, updated_at.as_str(), section);
        if !coalesced {
            self.revision += 1;
            // A persisted update timestamp is the refetch anchor.
            self.generated_at = updated_at;
        }

        Ok(SurfaceUpdate {
            revision: self.revision,
            section,
            section_revision,
            coalesced,
        })
    }

    /// Snapshot of the current state (capability flags always complete, sections
    /// visible only).
    pub fn snapshot(&self) -> SessionSurface {
        SessionSurface {
            schema_version: SESSION_SURFACE_CONTRACT_VERSION,
            session_id: self.session_id.clone(),
            revision: self.revision,
            generated_at: self.generated_at.clone(),
            adapter_kind: self.adapter.as_str().to_string(),
            capabilities: self.capabilities.clone(),
            sections: self.sections.clone(),
        }
    }

    /// Coalescing rule: high-frequency sections get at most one surface-revision
    /// bump per `(turn, wall-clock second)`; discrete sections always bump.
    fn coalesce(
        &mut self,
        turn: Option<u32>,
        updated_at: &str,
        section: SurfaceSectionKind,
    ) -> bool {
        // Without a turn number there is no turn-second window to coalesce within.
        let Some(turn) = turn else {
            self.last_emitted = None;
            return false;
        };
        let second = OffsetDateTime::parse(updated_at, &Rfc3339)
            .map(|time| time.unix_timestamp())
            .unwrap_or_default();
        let window = (turn, second);
        let already_emitted = self.last_emitted == Some(window);
        let high_frequency = HIGH_FREQUENCY_SECTIONS.contains(&section);
        if already_emitted && high_frequency {
            self.last_emitted = Some(window);
            return true;
        }
        self.last_emitted = Some(window);
        false
    }
}

/// Current UTC time formatted as RFC3339 (`2026-11-13T00:00:00Z`).
pub fn now_rfc3339() -> String {
    format_rfc3339(OffsetDateTime::now_utc())
}

fn format_rfc3339(time: OffsetDateTime) -> String {
    time.format(&Rfc3339)
        // Formatting a valid UTC instant cannot fail; never panic in a projection
        // path when it somehow does.
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn parse_rfc3339(value: &str) -> Result<String, SurfaceProjectionError> {
    OffsetDateTime::parse(value, &Rfc3339)
        .map(format_rfc3339)
        .map_err(|_| SurfaceProjectionError::InvalidTimestamp {
            value: value.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::session_surface::{
        ArtifactItem, ArtifactsSection, ContextUsageSection, ModelSection, PlanEntry, PlanSection,
        SurfaceSectionEvent, SurfaceTodo, SurfaceTodoStatus, TodosSection,
    };

    fn at(offset_seconds: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000 + offset_seconds).expect("timestamp")
    }

    fn context_usage(tokens: u64) -> SurfaceEvent {
        SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::ContextUsage(ContextUsageSection {
                used_tokens: Some(tokens),
                usage_source: "vendor".into(),
                ..ContextUsageSection::default()
            }),
        )
        .from_turn(1)
    }

    fn plan_event(step: &str) -> SurfaceEvent {
        SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::Plan(PlanSection {
                entries: vec![PlanEntry {
                    step: step.into(),
                    status: "inProgress".into(),
                    ..Default::default()
                }],
                active: true,
                ..PlanSection::default()
            }),
        )
        .from_turn(1)
    }

    #[test]
    fn rejects_foreign_session() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Dsh);
        let event = SurfaceEvent::new("other", SurfaceSectionEvent::Model(ModelSection::default()));
        let error = projection.apply_at(event, at(0)).expect_err("mismatch");
        assert!(matches!(
            error,
            SurfaceProjectionError::SessionMismatch { .. }
        ));
    }

    #[test]
    fn rejects_unsupported_section_and_never_stores_it() {
        // codex `todos` is `unverified` in the verified matrix.
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Codex);
        let event = SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::Todos(TodosSection {
                items: vec![SurfaceTodo {
                    text: "must not appear".into(),
                    status: SurfaceTodoStatus::Pending,
                    priority: None,
                }],
                full_replace: true,
                ..TodosSection::default()
            }),
        );
        let error = projection
            .apply_at(event, at(0))
            .expect_err("unverified section");
        match error {
            SurfaceProjectionError::UnsupportedSection {
                capability,
                section,
                ..
            } => {
                assert_eq!(section, SurfaceSectionKind::Todos);
                assert_eq!(capability, SurfaceCapability::Unverified);
            }
            other => panic!("unexpected error {other:?}"),
        }
        assert!(projection.sections().todos.is_none());
        assert_eq!(projection.revision(), 0);
        let snapshot = projection.snapshot();
        assert!(snapshot.satisfies_capability_honesty());
        assert!(snapshot.sections.todos.is_none());
    }

    #[test]
    fn stamps_provenance_and_increments_revisions() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Dsh)
            .with_generated_at("2026-11-13T00:00:00Z");
        let event = plan_event("step 1");
        let update = projection.apply_at(event, at(0)).expect("apply");
        assert!(!update.coalesced);
        assert_eq!(update.revision, 1);
        assert_eq!(update.section_revision, 1);
        let plan = projection.sections().plan.as_ref().expect("plan present");
        assert_eq!(plan.revision, 1);
        assert_eq!(plan.source, "dsh");
        assert_eq!(plan.updated_at, format_rfc3339(at(0)));
        assert_eq!(projection.snapshot().generated_at, format_rfc3339(at(0)));
        // Second change to the same section bumps both revisions.
        let update = projection
            .apply_at(plan_event("step 2"), at(1))
            .expect("apply");
        assert_eq!(update.revision, 2);
        assert_eq!(update.section_revision, 2);
    }

    #[test]
    fn occurred_at_overrides_the_clock() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Dsh);
        let event = plan_event("step 1").occurred_at("2026-01-02T03:04:05Z");
        projection.apply_at(event, at(0)).expect("apply");
        assert_eq!(
            projection
                .sections()
                .plan
                .as_ref()
                .expect("plan")
                .updated_at,
            "2026-01-02T03:04:05Z"
        );
        let bad = plan_event("step 2").occurred_at("not-a-timestamp");
        let error = projection.apply_at(bad, at(0)).expect_err("bad timestamp");
        assert!(matches!(
            error,
            SurfaceProjectionError::InvalidTimestamp { .. }
        ));
    }

    #[test]
    fn high_frequency_updates_coalesce_to_one_per_turn_second() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Dsh);
        // Five context updates inside turn 1, second 0 → a single surface bump.
        let mut updates = Vec::new();
        for step in 0..5 {
            updates.push(
                projection
                    .apply_at(context_usage(step * 100), at(0))
                    .expect("apply"),
            );
        }
        assert_eq!(projection.revision(), 1);
        assert!(!updates[0].coalesced);
        assert!(updates[1..].iter().all(|update| update.coalesced));
        assert_eq!(updates[4].section_revision, 5);
        assert_eq!(
            projection
                .sections()
                .context_usage
                .as_ref()
                .expect("context")
                .used_tokens,
            Some(400)
        );

        // A discrete plan update in the same turn-second still bumps.
        projection
            .apply_at(plan_event("step 1"), at(0))
            .expect("apply");
        assert_eq!(projection.revision(), 2);

        // Next second: high-frequency updates bump again.
        projection
            .apply_at(context_usage(999), at(1))
            .expect("apply");
        assert_eq!(projection.revision(), 3);
    }

    #[test]
    fn todos_and_artifacts_are_full_replace() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Dsh);
        let first = SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::Todos(TodosSection {
                items: vec![
                    SurfaceTodo {
                        text: "one".into(),
                        status: SurfaceTodoStatus::Pending,
                        priority: None,
                    },
                    SurfaceTodo {
                        text: "two".into(),
                        status: SurfaceTodoStatus::InProgress,
                        priority: None,
                    },
                ],
                full_replace: true,
                ..TodosSection::default()
            }),
        );
        projection.apply_at(first, at(0)).expect("apply");
        let second = SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::Todos(TodosSection {
                items: vec![SurfaceTodo {
                    text: "only".into(),
                    status: SurfaceTodoStatus::Completed,
                    priority: None,
                }],
                full_replace: true,
                ..TodosSection::default()
            }),
        );
        projection.apply_at(second, at(1)).expect("apply");
        let todos = projection.sections().todos.as_ref().expect("todos");
        assert_eq!(todos.items.len(), 1);
        assert_eq!(todos.items[0].text, "only");
        assert_eq!(todos.revision, 2);

        let artifacts = |path: &str| {
            SurfaceEvent::new(
                "sess-proj",
                SurfaceSectionEvent::Artifacts(ArtifactsSection {
                    items: vec![ArtifactItem {
                        id: "art-1".into(),
                        path: path.into(),
                        change: "modified".into(),
                        has_diff: true,
                        ..ArtifactItem::default()
                    }],
                    total_additions: 1,
                    ..ArtifactsSection::default()
                }),
            )
        };
        projection.apply_at(artifacts("/a"), at(2)).expect("apply");
        projection.apply_at(artifacts("/b"), at(3)).expect("apply");
        let section = projection.sections().artifacts.as_ref().expect("artifacts");
        assert_eq!(section.items.len(), 1);
        assert_eq!(section.items[0].path, "/b");
        assert_eq!(section.total_additions, 1);
    }

    #[test]
    fn snapshot_capabilities_are_complete_and_honest() {
        let projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::CursorAcp);
        let snapshot = projection.snapshot();
        assert_eq!(snapshot.schema_version, SESSION_SURFACE_CONTRACT_VERSION);
        assert_eq!(snapshot.adapter_kind, "cursor-acp");
        assert_eq!(snapshot.capabilities.len(), SurfaceSectionKind::all().len());
        assert_eq!(snapshot.sections.kinds(), Vec::new());
        assert!(snapshot.satisfies_capability_honesty());
    }

    #[test]
    fn mcp_surface_only_accepts_its_three_sections() {
        let mut projection = SurfaceProjection::new("sess-proj", SurfaceAdapterKind::Mcp);
        // Project tree is supported by MCP; cost is not.
        let tree = SurfaceEvent::new(
            "sess-proj",
            SurfaceSectionEvent::ProjectTree(Default::default()),
        );
        projection
            .apply_at(tree, at(0))
            .expect("project tree is supported");
        let cost = SurfaceEvent::new("sess-proj", SurfaceSectionEvent::Cost(Default::default()));
        assert!(projection.apply_at(cost, at(1)).is_err());
        assert_eq!(
            projection.sections().kinds(),
            vec![SurfaceSectionKind::ProjectTree]
        );
    }
}
