//! Serde snapshot fixtures, one per right-panel section (REPORT §9 Phase 0 item 3).
//!
//! Every value below is obviously fake (`fake-…`, `2026-01-02T03:04:05Z`): these
//! snapshots pin the camelCase wire shape of the union contract, not real data.
//! Intentional re-bless after a contract change:
//!
//! ```text
//! PHAROS_BLESS_SESSION_SURFACE=1 cargo test -p pharos-protocol --test session_surface_serde
//! ```

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::PathBuf;

use pharos_protocol::session_surface::*;

const FAKE_AT: &str = "2026-01-02T03:04:05Z";

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/session_surface")
}

fn meta() -> (u64, String, String) {
    (7, FAKE_AT.to_string(), "fake-adapter".to_string())
}

fn chrome() -> ChromeSection {
    let (revision, updated_at, source) = meta();
    ChromeSection {
        revision,
        updated_at,
        source,
        surface: "tabs".into(),
        presentations: vec!["normal".into(), "fullscreen".into()],
        tabs: vec![
            SurfaceTab {
                kind: "files".into(),
                title: "Fake files".into(),
                address: Some("fake://workspace".into()),
                builtin: true,
            },
            SurfaceTab {
                kind: "plugin:fake".into(),
                title: "Fake plugin".into(),
                address: None,
                builtin: false,
            },
        ],
        active: Some("files".into()),
    }
}

fn terminal() -> TerminalSection {
    let (revision, updated_at, source) = meta();
    TerminalSection {
        revision,
        updated_at,
        source,
        sessions: vec![TerminalSession {
            id: "fake-term-1".into(),
            title: Some("Fake terminal".into()),
            cwd: Some("/fake/work".into()),
            shell: Some("/bin/fake-sh".into()),
            cols: Some(120),
            rows: Some(36),
            state: "running".into(),
            exit_code: None,
        }],
        recent_commands: vec![CommandRun {
            id: "fake-cmd-1".into(),
            command: "fake-command --flag".into(),
            cwd: Some("/fake/work".into()),
            started_at: Some(FAKE_AT.into()),
            completed_at: Some(FAKE_AT.into()),
            exit_code: Some(0),
            status: "completed".into(),
            output_preview: "fake output preview".into(),
            output_bytes: 19,
            truncated: false,
            source: Some("tool".into()),
        }],
        truncated: false,
    }
}

fn project_tree() -> ProjectTreeSection {
    let (revision, updated_at, source) = meta();
    ProjectTreeSection {
        revision,
        updated_at,
        source,
        roots: vec!["/fake/work".into()],
        cwd: Some("/fake/work".into()),
        worktree: Some("/fake/work/worktree".into()),
        entry_count: Some(3),
    }
}

fn git() -> GitSection {
    let (revision, updated_at, source) = meta();
    GitSection {
        revision,
        updated_at,
        source,
        is_repo: true,
        worktree: Some("/fake/work".into()),
        branch: Some("fake-branch".into()),
        upstream: Some("origin/fake-branch".into()),
        ahead: Some(2),
        behind: Some(1),
        status_porcelain: Some(" M fake.txt\n?? fake-new.txt\n".into()),
        changed: 1,
        staged: 0,
        untracked: 1,
        derived_from: Some("fake git status in cwd".into()),
    }
}

fn artifacts() -> ArtifactsSection {
    let (revision, updated_at, source) = meta();
    ArtifactsSection {
        revision,
        updated_at,
        source,
        items: vec![
            ArtifactItem {
                id: "fake-art-1".into(),
                path: "/fake/work/fake.txt".into(),
                display_path: Some("fake.txt".into()),
                change: "modified".into(),
                additions: Some(3),
                deletions: Some(1),
                binary: false,
                oversized: false,
                has_diff: true,
                content_url: Some("/fake/content/fake-art-1".into()),
            },
            ArtifactItem {
                id: "fake-art-2".into(),
                path: "/fake/work/fake.png".into(),
                display_path: None,
                change: "added".into(),
                additions: None,
                deletions: None,
                binary: true,
                oversized: true,
                has_diff: false,
                content_url: None,
            },
        ],
        total_additions: 3,
        total_deletions: 1,
        truncated: false,
    }
}

fn images() -> ImagesSection {
    let (revision, updated_at, source) = meta();
    ImagesSection {
        revision,
        updated_at,
        source,
        items: vec![ImageItem {
            id: "fake-img-1".into(),
            mime: "image/fake".into(),
            width: Some(640),
            height: Some(480),
            name: Some("fake-screenshot.png".into()),
            source: "screenshot".into(),
            content_url: "/fake/images/fake-img-1".into(),
        }],
    }
}

fn documents() -> DocumentsSection {
    let (revision, updated_at, source) = meta();
    DocumentsSection {
        revision,
        updated_at,
        source,
        items: vec![DocumentItem {
            id: "fake-doc-1".into(),
            title: "Fake report".into(),
            kind: "report".into(),
            path: Some("/fake/work/report.md".into()),
            url: Some("https://fake.invalid/report".into()),
            mime: Some("text/markdown".into()),
            content_url: Some("/fake/content/fake-doc-1".into()),
            created_at: Some(FAKE_AT.into()),
        }],
    }
}

fn plan() -> PlanSection {
    let (revision, updated_at, source) = meta();
    PlanSection {
        revision,
        updated_at,
        source,
        entries: vec![
            PlanEntry {
                id: Some("fake-step-1".into()),
                step: "Fake first step".into(),
                status: "completed".into(),
                explanation: Some("fake explanation".into()),
            },
            PlanEntry {
                id: None,
                step: "Fake second step".into(),
                status: "inProgress".into(),
                explanation: None,
            },
        ],
        active: true,
        pending: false,
        document: Some(PlanDocument {
            title: "Fake plan".into(),
            path: Some("/fake/work/plan.md".into()),
            content_url: Some("/fake/content/fake-plan".into()),
        }),
    }
}

fn todos() -> TodosSection {
    let (revision, updated_at, source) = meta();
    TodosSection {
        revision,
        updated_at,
        source,
        items: vec![
            SurfaceTodo {
                text: "Fake todo one".into(),
                status: SurfaceTodoStatus::InProgress,
                priority: Some("high".into()),
            },
            SurfaceTodo {
                text: "Fake todo two".into(),
                status: SurfaceTodoStatus::Pending,
                priority: None,
            },
        ],
        full_replace: true,
    }
}

fn goal() -> GoalSection {
    let (revision, updated_at, source) = meta();
    GoalSection {
        revision,
        updated_at,
        source,
        goal: Some(SurfaceGoal {
            objective: "Fake objective".into(),
            status: "in_progress".into(),
        }),
        phase: Some("fake-phase".into()),
        rounds_started: Some(1),
        max_rounds: Some(3),
        blocked_reason: Some("fake blocked reason".into()),
    }
}

fn context_usage() -> ContextUsageSection {
    let (revision, updated_at, source) = meta();
    ContextUsageSection {
        revision,
        updated_at,
        source,
        context_window: Some(200_000),
        used_tokens: Some(12_345),
        input_tokens: Some(9_000),
        output_tokens: Some(345),
        cached_input_tokens: Some(3_000),
        cache_read_tokens: Some(2_000),
        cache_write_tokens: Some(1_000),
        reasoning_tokens: Some(42),
        breakdown: vec![
            UsageBreakdown {
                label: "system".into(),
                tokens: 100,
            },
            UsageBreakdown {
                label: "messages".into(),
                tokens: 200,
            },
        ],
        usage_source: "vendor".into(),
    }
}

fn cost() -> CostSection {
    let (revision, updated_at, source) = meta();
    CostSection {
        revision,
        updated_at,
        source,
        total_usd: Some(0.0123),
        currency: Some("USD".into()),
        estimated: Some(false),
        credits_balance: Some("fake-123.45".into()),
        quota: vec![QuotaWindow {
            label: "primary".into(),
            used_percent: Some(12.5),
            window_minutes: Some(300),
            resets_at: Some(FAKE_AT.into()),
        }],
        turn_costs: vec![TurnCost {
            turn_id: "fake-turn-1".into(),
            usd: Some(0.001),
            tokens: Some(1_234),
        }],
        cost_source: "vendor".into(),
    }
}

fn model() -> ModelSection {
    let (revision, updated_at, source) = meta();
    ModelSection {
        revision,
        updated_at,
        source,
        model: Some("fake-model-1".into()),
        provider: Some("fake-provider".into()),
        mode: Some("agent".into()),
        reasoning_effort: Some("high".into()),
        available_models: vec!["fake-model-1".into(), "fake-model-2".into()],
        available_modes: vec!["agent".into(), "plan".into()],
    }
}

fn mcp_servers() -> McpSection {
    let (revision, updated_at, source) = meta();
    McpSection {
        revision,
        updated_at,
        source,
        servers: vec![McpServer {
            name: "fake-mcp".into(),
            transport: "stdio".into(),
            status: "connected".into(),
            server_name: Some("fake-server".into()),
            server_version: Some("0.0.0-fake".into()),
            tools: vec!["fake_tool".into()],
            resources: vec!["fake://resource".into()],
            prompts: vec!["fake_prompt".into()],
            error: None,
        }],
    }
}

fn subagents() -> SubagentsSection {
    let (revision, updated_at, source) = meta();
    SubagentsSection {
        revision,
        updated_at,
        source,
        tasks: vec![SubagentTask {
            id: "fake-subagent-1".into(),
            name: Some("Fake subagent".into()),
            role: Some("tester".into()),
            status: "completed".into(),
            started_at: Some(FAKE_AT.into()),
            completed_at: Some(FAKE_AT.into()),
            summary: Some("fake summary".into()),
            parent_id: Some("fake-parent".into()),
            child_session_id: Some("fake-child-session".into()),
            transcript_url: Some("/fake/transcripts/fake-subagent-1".into()),
        }],
    }
}

fn preview() -> PreviewSection {
    let (revision, updated_at, source) = meta();
    PreviewSection {
        revision,
        updated_at,
        source,
        kind: "document".into(),
        url: Some("https://fake.invalid/preview".into()),
        title: Some("Fake preview".into()),
        path: Some("/fake/work/preview.md".into()),
        status: "available".into(),
    }
}

fn session_status() -> StatusSection {
    let (revision, updated_at, source) = meta();
    StatusSection {
        revision,
        updated_at,
        source,
        activity: "needsHuman".into(),
        attention: Some("waitingForApproval".into()),
        title: Some("Fake session".into()),
        display_title: Some("Fake display title".into()),
        agent: Some("fake-adapter".into()),
        host: Some("fake-host".into()),
        cwd: Some("/fake/work".into()),
        running: false,
        open_state: Some("open".into()),
        last_error: Some("fake error".into()),
        turn: Some(TurnRef {
            turn_number: 3,
            step: Some(2),
            status: "needsHuman".into(),
        }),
    }
}

/// Every section kind exactly once, with a name matching its fixture file.
fn section_events() -> Vec<(&'static str, SurfaceSectionEvent)> {
    vec![
        ("chrome", SurfaceSectionEvent::Chrome(chrome())),
        ("terminal", SurfaceSectionEvent::Terminal(terminal())),
        (
            "project_tree",
            SurfaceSectionEvent::ProjectTree(project_tree()),
        ),
        ("git", SurfaceSectionEvent::Git(git())),
        ("artifacts", SurfaceSectionEvent::Artifacts(artifacts())),
        ("images", SurfaceSectionEvent::Images(images())),
        ("documents", SurfaceSectionEvent::Documents(documents())),
        ("plan", SurfaceSectionEvent::Plan(plan())),
        ("todos", SurfaceSectionEvent::Todos(todos())),
        ("goal", SurfaceSectionEvent::Goal(goal())),
        (
            "context_usage",
            SurfaceSectionEvent::ContextUsage(context_usage()),
        ),
        ("cost", SurfaceSectionEvent::Cost(cost())),
        ("model", SurfaceSectionEvent::Model(model())),
        (
            "mcp_servers",
            SurfaceSectionEvent::McpServers(mcp_servers()),
        ),
        ("subagents", SurfaceSectionEvent::Subagents(subagents())),
        ("preview", SurfaceSectionEvent::Preview(preview())),
        (
            "session_status",
            SurfaceSectionEvent::SessionStatus(session_status()),
        ),
    ]
}

#[test]
fn every_section_kind_has_exactly_one_fixture() {
    let names: BTreeSet<&str> = section_events().iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), SurfaceSectionKind::all().len());
    let kinds: BTreeSet<SurfaceSectionKind> = section_events()
        .iter()
        .map(|(_, event)| event.kind())
        .collect();
    let expected: BTreeSet<SurfaceSectionKind> =
        SurfaceSectionKind::all().iter().copied().collect();
    assert_eq!(kinds, expected);
}

#[test]
fn serde_snapshots_match_fixtures() {
    let dir = fixtures_dir();
    let bless = env::var("PHAROS_BLESS_SESSION_SURFACE").is_ok_and(|value| value == "1");
    if bless {
        fs::create_dir_all(&dir).expect("create fixture dir");
    }
    for (name, event) in section_events() {
        let actual = serde_json::to_value(&event).expect("serialize section event");
        assert_ne!(
            actual,
            serde_json::Value::Null,
            "{name} must not serialize to null"
        );
        let path = dir.join(format!("{name}.json"));
        if bless {
            let mut bytes = serde_json::to_vec_pretty(&actual).expect("pretty");
            bytes.push(b'\n');
            fs::write(&path, bytes).expect("bless fixture");
            continue;
        }
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let expected: serde_json::Value =
            serde_json::from_str(&raw).expect("fixture is valid JSON");
        assert_eq!(
            actual,
            expected,
            "serde snapshot drifted: {}",
            path.display()
        );
    }
}

#[test]
fn fixtures_are_valid_camel_case_and_roundtrip() {
    for (name, _) in section_events() {
        let path = fixtures_dir().join(format!("{name}.json"));
        let raw = fs::read_to_string(&path).expect("fixture exists (run the bless command first)");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("fixture JSON");
        assert_no_null(&value, name);
        assert!(
            value.get("section").is_some() && value.get("payload").is_some(),
            "{name}: fixture must be an adjacent-section event"
        );
        let decoded: SurfaceSectionEvent =
            serde_json::from_value(value.clone()).expect("deserialize fixture");
        let reencoded = serde_json::to_value(&decoded).expect("re-serialize");
        assert_eq!(
            value, reencoded,
            "{name}: serde roundtrip changed the fixture"
        );
        let payload = value["payload"].as_object().expect("payload object");
        for meta_key in ["revision", "updatedAt", "source"] {
            assert!(
                payload.contains_key(meta_key),
                "{name}: section meta {meta_key} must be serialized"
            );
        }
    }
}

fn assert_no_null(value: &serde_json::Value, name: &str) {
    match value {
        serde_json::Value::Null => panic!("{name}: contract never serializes null"),
        serde_json::Value::Array(items) => {
            for item in items {
                assert_no_null(item, name);
            }
        }
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                assert!(!key.is_empty(), "{name}: empty JSON key");
                assert_no_null(item, name);
            }
        }
        _ => {}
    }
}
