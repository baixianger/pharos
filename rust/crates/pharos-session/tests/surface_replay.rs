//! Replay snapshots from the 2026-11-13 research captures (REPORT §9 Phase 1 item 3).
//!
//! Input: the committed `tests/fixtures/surface/*.events.jsonl` fixtures. They are
//! **normalized** `SurfaceEvent`s produced from the research live captures
//! (`live/codex/app-server-events-2.jsonl`, `live/cursor-acp/acp-events.jsonl`,
//! `live/dsh-web/sessions/*.jsonl`, `live/agent-presence/claude-init-stream.jsonl`);
//! `tests/fixtures/surface/README.md` records the per-line provenance and the
//! sections that were honestly *absent*. Adapters are not wired in Phase 1 — the
//! replay feeds the protocol event type directly, as the STEER requires.
//!
//! Honesty rules enforced here (REPORT §5.1 rule 4 / §9 Phase 3 acceptance idea):
//! - every event is for a section the adapter capability manifest marks visible;
//! - the projected snapshot contains only visible sections (never invented ones);
//! - a capture without evidence for a section leaves it absent (no placeholder);
//! - cost is never synthesized from tokens (`cost.totalUsd` only from a vendor field).
//!
//! Determinism: fixtures omit `occurredAt`; the replay injects a fixed host clock
//! (`2027-01-15T08:00:00Z` + 1s per event) so expected snapshots are stable.
//!
//! Intentional re-bless after a contract/fixture change:
//!
//! ```text
//! PHAROS_BLESS_SURFACE_REPLAY=1 cargo test -p pharos-session --test surface_replay
//! ```

use std::env;
use std::fs;
use std::path::PathBuf;

use pharos_protocol::session_surface::{
    SessionSurface, SurfaceAdapterKind, SurfaceEvent, SurfaceSectionKind, surface_capability,
};
use pharos_session::surface::SurfaceProjection;
use pharos_session::surface_store::SurfaceStore;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Fixed replay clock base (deterministic expected snapshots).
const REPLAY_BASE_UNIX: i64 = 1_800_000_000;

struct ReplayFixture {
    name: &'static str,
    adapter: SurfaceAdapterKind,
}

const FIXTURES: &[ReplayFixture] = &[
    ReplayFixture {
        name: "claude-init",
        adapter: SurfaceAdapterKind::Claude,
    },
    ReplayFixture {
        name: "codex-app-server-2",
        adapter: SurfaceAdapterKind::Codex,
    },
    ReplayFixture {
        name: "cursor-acp",
        adapter: SurfaceAdapterKind::CursorAcp,
    },
    ReplayFixture {
        name: "dsh-02949117",
        adapter: SurfaceAdapterKind::Dsh,
    },
    ReplayFixture {
        name: "dsh-fd9a461c",
        adapter: SurfaceAdapterKind::Dsh,
    },
];

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/surface")
}

fn events_path(name: &str) -> PathBuf {
    fixtures_dir().join(format!("{name}.events.jsonl"))
}

fn expected_path(name: &str) -> PathBuf {
    fixtures_dir().join(format!("{name}.expected.json"))
}

fn load_events(name: &str) -> Vec<SurfaceEvent> {
    let path = events_path(name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read fixture {}: {error}", path.display()));
    let events: Vec<SurfaceEvent> = raw
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!(
                    "fixture {} has an invalid SurfaceEvent line: {error}",
                    path.display()
                )
            })
        })
        .collect();
    assert!(!events.is_empty(), "fixture {} is empty", path.display());
    let session_id = &events[0].session_id;
    assert!(
        events.iter().all(|event| &event.session_id == session_id),
        "fixture {} mixes sessions",
        path.display()
    );
    events
}

fn replay(fixture: &ReplayFixture) -> SessionSurface {
    let events = load_events(fixture.name);
    let mut projection = SurfaceProjection::new(events[0].session_id.clone(), fixture.adapter);
    for (index, event) in events.iter().enumerate() {
        let at = OffsetDateTime::from_unix_timestamp(REPLAY_BASE_UNIX + index as i64)
            .expect("replay clock");
        projection
            .apply_at(event.clone(), at)
            .unwrap_or_else(|error| panic!("{} event {index}: {error}", fixture.name));
    }
    let snapshot = projection.snapshot();

    // The snapshot must survive the durable store unchanged (Phase 1 store path).
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = SurfaceStore::open(data_dir.path()).expect("store");
    store.write_snapshot(&snapshot).expect("persist snapshot");
    let reloaded = store
        .read_snapshot(&snapshot.session_id)
        .expect("read snapshot")
        .expect("snapshot present");
    assert_eq!(
        reloaded.sections.kinds(),
        snapshot.sections.kinds(),
        "{}: store roundtrip changed section presence",
        fixture.name
    );
    snapshot
}

#[test]
fn replay_snapshots_match_committed_expectations() {
    let bless = env::var("PHAROS_BLESS_SURFACE_REPLAY").is_ok_and(|value| value == "1");
    for fixture in FIXTURES {
        let snapshot = replay(fixture);
        let actual = serde_json::to_value(&snapshot).expect("serialize snapshot");
        let path = expected_path(fixture.name);
        if bless {
            let mut bytes = serde_json::to_vec_pretty(&actual).expect("pretty");
            bytes.push(b'\n');
            fs::write(&path, bytes).expect("bless expected snapshot");
            continue;
        }
        let raw = fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "read {}: {error}; bless with PHAROS_BLESS_SURFACE_REPLAY=1",
                path.display()
            )
        });
        let expected: serde_json::Value = serde_json::from_str(&raw).expect("expected JSON");
        assert_eq!(
            actual,
            expected,
            "replay snapshot drifted: {}",
            path.display()
        );
    }
}

#[test]
fn replay_snapshots_only_contain_visible_sections() {
    for fixture in FIXTURES {
        let snapshot = replay(fixture);
        assert_eq!(snapshot.adapter_kind, fixture.adapter.as_str());
        assert!(
            snapshot.satisfies_capability_honesty(),
            "{}: snapshot contains a section the adapter cannot supply",
            fixture.name
        );
        assert_eq!(
            snapshot.capabilities.len(),
            SurfaceSectionKind::all().len(),
            "{}: capability flags must be complete",
            fixture.name
        );
        for kind in snapshot.sections.kinds() {
            assert!(
                surface_capability(fixture.adapter, kind).is_visible(),
                "{}: {kind:?} is hidden for this adapter but present in the snapshot",
                fixture.name
            );
        }
    }
}

#[test]
fn fixture_events_never_emit_a_section_the_adapter_cannot_supply() {
    for fixture in FIXTURES {
        for event in load_events(fixture.name) {
            let kind = event.kind.kind();
            assert!(
                surface_capability(fixture.adapter, kind).is_visible(),
                "{}: fixture emits hidden section {kind:?}",
                fixture.name
            );
        }
    }
}

#[test]
fn fixture_payloads_omit_projection_owned_meta() {
    for fixture in FIXTURES {
        let raw = fs::read_to_string(events_path(fixture.name)).expect("fixture");
        for line in raw.lines().filter(|line| !line.trim().is_empty()) {
            let value: serde_json::Value = serde_json::from_str(line).expect("event JSON");
            let payload = value["kind"]["payload"]
                .as_object()
                .unwrap_or_else(|| panic!("{}: section payload is not an object", fixture.name));
            for meta_key in ["revision", "updatedAt", "source"] {
                assert!(
                    !payload.contains_key(meta_key),
                    "{}: fixture payload carries projection-owned meta field {meta_key}",
                    fixture.name
                );
            }
        }
    }
}

#[test]
fn replay_clock_is_recorded_in_the_snapshot() {
    for fixture in FIXTURES {
        let events = load_events(fixture.name);
        let snapshot = replay(fixture);
        let expected_generated_at =
            OffsetDateTime::from_unix_timestamp(REPLAY_BASE_UNIX + events.len() as i64 - 1)
                .expect("clock")
                .format(&Rfc3339)
                .expect("format");
        assert_eq!(snapshot.generated_at, expected_generated_at);
    }
}

#[test]
fn replayed_codex_surface_never_synthesizes_usd_or_invents_sections() {
    let snapshot = replay(&FIXTURES[1]);
    let cost = snapshot
        .sections
        .cost
        .as_ref()
        .expect("codex cost captured");
    assert_eq!(cost.total_usd, None, "codex has no vendor USD field");
    assert_eq!(cost.cost_source, "vendor");
    assert!(cost.credits_balance.is_some());
    assert_eq!(cost.quota.len(), 2, "primary + secondary rate windows");
    assert!(cost.quota.iter().all(|window| window.resets_at.is_some()));
    // Structural absences in the capture must stay absent (never invented).
    assert!(
        snapshot.sections.todos.is_none(),
        "codex todos are unverified"
    );
    assert!(
        snapshot.sections.git.is_none(),
        "gitInfo was null in the capture"
    );
    assert!(snapshot.sections.chrome.is_none());
    assert!(snapshot.sections.documents.is_none());
    assert!(snapshot.sections.preview.is_none());
    assert!(
        !snapshot
            .sections
            .mcp_servers
            .as_ref()
            .expect("mcp")
            .servers
            .is_empty()
    );
    let context = snapshot.sections.context_usage.as_ref().expect("context");
    assert_eq!(context.context_window, Some(475_000));
    assert_eq!(context.used_tokens, Some(30_135));
}

#[test]
fn replayed_dsh_surface_uses_full_replace_todos_and_plan_mode() {
    let snapshot = replay(&FIXTURES[4]);
    let todos = snapshot
        .sections
        .todos
        .as_ref()
        .expect("dsh todos captured");
    assert!(todos.full_replace);
    assert_eq!(todos.items.len(), 3);
    assert!(todos.items.iter().all(|todo| !todo.text.is_empty()));
    let plan = snapshot
        .sections
        .plan
        .as_ref()
        .expect("dsh plan mode captured");
    assert!(plan.active);
    assert!(
        plan.entries.is_empty(),
        "only plan mode was captured, not plan steps"
    );
    assert!(
        snapshot.sections.goal.is_none(),
        "no goal frame was captured"
    );
    assert!(snapshot.sections.subagents.is_none());
}

#[test]
fn replayed_cursor_surface_has_the_real_edit_and_execute_commands() {
    let snapshot = replay(&FIXTURES[2]);
    let artifacts = snapshot.sections.artifacts.as_ref().expect("cursor edit");
    assert_eq!(artifacts.items.len(), 1);
    assert!(artifacts.items[0].path.ends_with("hello.txt"));
    assert_eq!(artifacts.items[0].change, "added");
    assert_eq!(artifacts.total_additions, 1);
    let terminal = snapshot.sections.terminal.as_ref().expect("cursor execute");
    assert_eq!(terminal.recent_commands.len(), 1);
    assert_eq!(terminal.recent_commands[0].command, "git status && pwd");
    assert_eq!(terminal.recent_commands[0].exit_code, Some(0));
    // No usage_update frame was captured → no context/cost section is invented.
    assert!(snapshot.sections.context_usage.is_none());
    assert!(snapshot.sections.cost.is_none());
    let status = snapshot.sections.session_status.as_ref().expect("status");
    assert_eq!(status.title.as_deref(), Some("File Status Pwd"));
}

#[test]
fn replayed_claude_surface_is_honest_about_the_failed_login() {
    let snapshot = replay(&FIXTURES[0]);
    let model = snapshot.sections.model.as_ref().expect("claude init model");
    assert_eq!(model.model.as_deref(), Some("claude-opus-5-5"));
    let status = snapshot.sections.session_status.as_ref().expect("status");
    assert_eq!(status.activity, "unknown");
    assert_eq!(status.last_error.as_deref(), Some("authentication_failed"));
    let cost = snapshot.sections.cost.as_ref().expect("claude result cost");
    assert_eq!(cost.total_usd, Some(0.0));
    assert!(snapshot.sections.terminal.is_none());
    assert!(snapshot.sections.artifacts.is_none());
    assert!(snapshot.sections.plan.is_none());
}
