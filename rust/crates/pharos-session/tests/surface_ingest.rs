//! Phase 2 integration: adapter ingestion -> surface hub -> projection/store.
//!
//! This is the session-layer contract between the per-provider mappers
//! (`adapter-codex`, `pharos-adapter-dsh`, `pharos-adapter-cursor`,
//! `pharos-adapter-agy`) and the HTTP/WS surface: a batch of
//! [`pharos_api::SurfaceIngestItem`]s is applied, persisted, and served back with
//! capability honesty and restart-stable revisions (REPORT §9 Phase 2/3).
//!
//! The vendor-frame -> item mapping itself is unit-tested in each adapter crate
//! against committed research captures; this test pins the shared application
//! semantics (persist, capability rejection, reopened revisions, no USD
//! synthesis).

use pharos_api::{SurfaceArtifactBlob, SurfaceIngestItem};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, CommandRun, ContextUsageSection, CostSection, GitSection,
    PlanEntry, PlanSection, SurfaceAdapterKind, SurfaceEvent, SurfaceSectionEvent, SurfaceSections,
    TerminalSection, TodosSection,
};
use pharos_session::{SurfaceHub, SurfaceServiceError, SurfaceStore};
use tempfile::TempDir;

const SESSION: &str = "sess-ingest";

fn hub_with_store(dir: &TempDir) -> SurfaceHub {
    let store = SurfaceStore::open(dir.path()).expect("surface store");
    SurfaceHub::with_store(store)
}

fn plan_event(step: &str) -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Plan(PlanSection {
            entries: vec![PlanEntry {
                step: step.to_string(),
                status: "inProgress".to_string(),
                ..PlanEntry::default()
            }],
            active: true,
            ..PlanSection::default()
        }),
    )
    .from_turn(1)
}

fn terminal_event() -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Terminal(TerminalSection {
            recent_commands: vec![CommandRun {
                id: "cmd-1".to_string(),
                command: "cargo test".to_string(),
                cwd: Some("/workspace".to_string()),
                status: "completed".to_string(),
                output_preview: "ok".to_string(),
                output_bytes: 2,
                source: Some("tool".to_string()),
                ..CommandRun::default()
            }],
            ..TerminalSection::default()
        }),
    )
    .from_turn(1)
}

fn artifacts_event() -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Artifacts(ArtifactsSection {
            items: vec![ArtifactItem {
                id: "art-1".to_string(),
                path: "/workspace/notes.md".to_string(),
                change: "modified".to_string(),
                has_diff: true,
                ..ArtifactItem::default()
            }],
            total_additions: 1,
            total_deletions: 1,
            truncated: false,
            ..ArtifactsSection::default()
        }),
    )
    .from_turn(1)
}

fn git_event_derived() -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Git(GitSection {
            is_repo: true,
            branch: Some("rust/web-session-dshstyle".to_string()),
            changed: 1,
            derived_from: Some("git status in /workspace".to_string()),
            ..GitSection::default()
        }),
    )
    .from_turn(1)
}

fn context_event() -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::ContextUsage(ContextUsageSection {
            context_window: Some(200_000),
            used_tokens: Some(1_000),
            input_tokens: Some(900),
            output_tokens: Some(100),
            usage_source: "vendor".to_string(),
            ..ContextUsageSection::default()
        }),
    )
    .from_turn(1)
}

fn cost_credits_only_event() -> SurfaceEvent {
    SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Cost(CostSection {
            // Only vendor credits/quota: never a token->USD synthesis.
            credits_balance: Some("remaining 42".to_string()),
            cost_source: "vendor".to_string(),
            ..CostSection::default()
        }),
    )
    .from_turn(1)
}

fn sample_batch() -> Vec<SurfaceIngestItem> {
    vec![
        SurfaceIngestItem::Event(terminal_event()),
        SurfaceIngestItem::CommandOutput {
            session_id: SESSION.to_string(),
            command_id: "cmd-1".to_string(),
            chunk: b"ok".to_vec(),
        },
        SurfaceIngestItem::Event(artifacts_event()),
        SurfaceIngestItem::Artifact {
            session_id: SESSION.to_string(),
            artifact: SurfaceArtifactBlob {
                artifact_id: "art-1".to_string(),
                path: "/workspace/notes.md".to_string(),
                change: "modified".to_string(),
                content: Some(b"# notes\n".to_vec()),
                diff: Some("@@ -1 +1 @@\n-old\n+# notes\n".to_string()),
            },
        },
        SurfaceIngestItem::Event(git_event_derived()),
        SurfaceIngestItem::Event(plan_event("step 1")),
        SurfaceIngestItem::Event(context_event()),
        SurfaceIngestItem::Event(cost_credits_only_event()),
    ]
}

#[test]
fn ingestion_projects_persists_and_reopens_with_capability_honesty() {
    let dir = TempDir::new().expect("tempdir");
    let hub = hub_with_store(&dir);
    hub.open_session(SESSION, SurfaceAdapterKind::Codex)
        .expect("open session");
    let results = hub.ingest(sample_batch());
    assert_eq!(results.len(), 8, "every item is accounted for");
    let rejected: Vec<_> = results.iter().filter(|result| result.is_err()).collect();
    assert!(rejected.is_empty(), "sample batch must apply cleanly");

    let snapshot = hub.snapshot(SESSION).expect("snapshot").expect("present");
    assert!(snapshot.satisfies_capability_honesty());
    assert_eq!(snapshot.adapter_kind, "codex");
    assert!(snapshot.sections.terminal.is_some());
    assert!(snapshot.sections.artifacts.is_some());
    assert!(snapshot.sections.plan.is_some());
    assert!(snapshot.sections.context_usage.is_some());
    // Derived git is badged, never presented as vendor data.
    let git = snapshot.sections.git.as_ref().expect("git");
    assert_eq!(
        git.derived_from.as_deref(),
        Some("git status in /workspace")
    );
    // Cost is never synthesized from tokens.
    let cost = snapshot.sections.cost.as_ref().expect("cost");
    assert!(cost.total_usd.is_none());
    assert_eq!(cost.credits_balance.as_deref(), Some("remaining 42"));
    let revision = snapshot.revision;
    assert!(revision > 0);

    // Bytes went to the durable store and are served back.
    let content = hub.content(SESSION, "art-1", false).expect("content");
    assert_eq!(content.bytes, b"# notes\n");
    let diff = hub.content(SESSION, "art-1", true).expect("diff");
    assert!(String::from_utf8_lossy(&diff.bytes).contains("+# notes"));
    let page = hub
        .command_output(SESSION, "cmd-1", Some(0), Some(1))
        .expect("command page");
    assert_eq!(page.content, "o");
    assert!(page.has_more);

    // Retention: a reopened hub restores the stored snapshot and keeps revisions
    // monotonic instead of rolling back to zero.
    drop(hub);
    let reopened = hub_with_store(&dir);
    let stored = reopened
        .snapshot(SESSION)
        .expect("reopen snapshot")
        .expect("stored surface");
    assert_eq!(stored.revision, revision);
    assert!(stored.sections.plan.is_some());
    reopened
        .open_session(SESSION, SurfaceAdapterKind::Codex)
        .expect("restore projection");
    let update = reopened
        .apply_event(plan_event("step 2"))
        .expect("continue projection");
    assert!(
        update.revision > revision,
        "revisions must continue after reopen, got {} from {}",
        update.revision,
        revision
    );
}

#[test]
fn unsupported_section_items_are_rejected_and_never_appear() {
    let dir = TempDir::new().expect("tempdir");
    let hub = hub_with_store(&dir);
    // Codex `todos` is `unverified` in the verified research matrix.
    hub.open_session(SESSION, SurfaceAdapterKind::Codex)
        .expect("open session");
    let results = hub.ingest(vec![SurfaceIngestItem::Event(SurfaceEvent::new(
        SESSION,
        SurfaceSectionEvent::Todos(TodosSection {
            items: Vec::new(),
            full_replace: true,
            ..TodosSection::default()
        }),
    ))]);
    assert_eq!(results.len(), 1);
    match &results[0] {
        Err(SurfaceServiceError::Projection(
            pharos_session::SurfaceProjectionError::UnsupportedSection { capability, .. },
        )) => {
            assert_eq!(
                *capability,
                pharos_protocol::session_surface::SurfaceCapability::Unverified
            );
        }
        other => panic!("expected UnsupportedSection rejection, got {other:?}"),
    }
    let snapshot = hub.snapshot(SESSION).expect("snapshot").expect("present");
    assert!(snapshot.sections.todos.is_none());
    assert!(snapshot.satisfies_capability_honesty());
    assert!(snapshot.sections.kinds().is_empty());
}

#[test]
fn section_reads_are_honest_about_hidden_sections() {
    let dir = TempDir::new().expect("tempdir");
    let hub = hub_with_store(&dir);
    hub.open_session(SESSION, SurfaceAdapterKind::CursorAcp)
        .expect("open session");
    // Cursor ACP has no git section in the verified matrix.
    let error = hub
        .section(
            SESSION,
            pharos_protocol::session_surface::SurfaceSectionKind::Git,
        )
        .expect_err("git is unsupported for cursor-acp");
    match error {
        SurfaceServiceError::SectionUnsupported { capability, .. } => {
            assert_eq!(capability, "unsupported")
        }
        other => panic!("expected SectionUnsupported, got {other:?}"),
    }
    // Visible but not yet captured -> explicit not-found, never a fake body.
    let error = hub
        .section(
            SESSION,
            pharos_protocol::session_surface::SurfaceSectionKind::Plan,
        )
        .expect_err("no plan captured yet");
    assert!(matches!(error, SurfaceServiceError::NotFound { .. }));
    let empty: SurfaceSections = SurfaceSections::default();
    assert!(empty.kinds().is_empty());
}
