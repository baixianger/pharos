//! HTTP/WS integration gate for the Phase-2a right-panel surface routes.
//!
//! Every request goes through the real axum router (`pharos_http::api_router`)
//! over a **file-backed** `SurfaceStore` + `SurfaceHub` seeded in a temporary
//! data dir (open session, `apply_event`, `put_artifact_content`,
//! `append_terminal`, `append_command_output`). WebSocket behaviour is exercised
//! over a real loopback `axum::serve` + `tokio_tungstenite` client.
//!
//! Honesty coverage: unsupported/unverified sections are `404 sectionUnsupported`
//! with the frozen `{"error":{"code":…}}` envelope, unknown ids are explicit
//! 404s, malformed input is 400, and no endpoint fabricates a body.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use pharos_api::{SurfaceArtifactBlob, SurfaceEvent, SurfaceSectionEvent};
use pharos_http::services::{
    FakeSessionService, FakeThreadService, InMemoryApprovalService, InMemoryAttachmentService,
    InMemoryMemberSettingsService, InMemoryQuestionService, InMemoryThreadBindingService,
    decode_base64,
};
use pharos_http::{AppState, EventBus, api_router};
use pharos_protocol::session_surface::{
    ArtifactItem, ArtifactsSection, CommandRun, ImageItem, ImagesSection, PlanEntry, PlanSection,
    PreviewSection, ProjectTreeSection, StatusSection, SurfaceAdapterKind, SurfaceSectionKind,
    TerminalSection, TerminalSession,
};
use pharos_session::{SurfaceHub, SurfaceStore};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const TEST_SESSION: &str = "sess-surface";
const CODEX_SESSION: &str = "sess-codex";
const CURSOR_SESSION: &str = "sess-cursor";
const STREAM: &str = "stream-1";
const BIG_STREAM: &str = "stream-big";
const COMMAND: &str = "cmd-1";
const BINARY_COMMAND: &str = "cmd-bin";
const ARTIFACT: &str = "art-1";
const IMAGE: &str = "img-1";

const WS_TIMEOUT: Duration = Duration::from_secs(5);

/// `tokio-tungstenite` re-exports the wire types; aliases keep the generic
/// helpers below inside the rustfmt width limit.
type WsMessage = tokio_tungstenite::tungstenite::Message;
type WsError = tokio_tungstenite::tungstenite::Error;
/// Concrete client stream returned by `connect_async` (plain `ws://`, no TLS).
type WsClient = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

const TERMINAL_BYTES: &[u8] = b"hello terminal";
const COMMAND_BYTES: &[u8] = b"line one\nline two\n";
const ARTIFACT_BYTES: &[u8] = b"# notes\nbody\n";
const DIFF_TEXT: &str = "--- a/notes.md\n+++ b/notes.md\n@@ -1 +1 @@\n-old\n+new\n";
const IMAGE_BYTES: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

// ---------------------------------------------------------------------------
// Fixture: temp data dir + file-backed hub seeded through the hub API
// ---------------------------------------------------------------------------

struct Fixture {
    /// Keeps the temp data dir (store + project tree) alive for the whole test.
    _dir: TempDir,
    project: PathBuf,
    hub: Arc<SurfaceHub>,
    app: Router,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().expect("tempdir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("sub").join("nested")).expect("create project tree");
    std::fs::write(project.join("alpha.txt"), b"alpha").expect("alpha");
    std::fs::write(project.join("sub").join("beta.txt"), b"beta").expect("beta");
    std::fs::write(project.join("sub").join("nested").join("gamma.txt"), b"gamma")
        .expect("gamma");

    let store = SurfaceStore::open(dir.path()).expect("surface store");
    let hub = Arc::new(SurfaceHub::with_store(store));
    hub.open_session(TEST_SESSION, SurfaceAdapterKind::Dsh)
        .expect("open dsh session");
    hub.open_session(CODEX_SESSION, SurfaceAdapterKind::Codex)
        .expect("open codex session");
    hub.open_session(CURSOR_SESSION, SurfaceAdapterKind::CursorAcp)
        .expect("open cursor session");

    seed_sections(&hub, &project);
    seed_artifact_bytes(&hub, &project);
    seed_terminal(&hub);

    let state = app_state(hub.clone());
    let app = api_router(state);
    Fixture {
        _dir: dir,
        project,
        hub,
        app,
    }
}

fn app_state(hub: Arc<SurfaceHub>) -> AppState {
    let events = EventBus::new(64);
    let threads = Arc::new(FakeThreadService::new(events.clone()));
    let sessions = Arc::new(FakeSessionService::new(events.clone()));
    AppState::with_surfaces(
        threads,
        sessions,
        events,
        Arc::new(InMemoryApprovalService::new()),
        Arc::new(InMemoryQuestionService::new()),
        Arc::new(InMemoryThreadBindingService::new()),
        Arc::new(InMemoryMemberSettingsService::new()),
        Arc::new(InMemoryAttachmentService::new()),
        hub,
    )
}

fn seed_sections(hub: &SurfaceHub, project: &Path) {
    let project_path = project.display().to_string();
    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::Terminal(TerminalSection {
            sessions: vec![
                TerminalSession {
                    id: STREAM.to_string(),
                    state: "running".to_string(),
                    ..TerminalSession::default()
                },
                TerminalSession {
                    id: BIG_STREAM.to_string(),
                    state: "running".to_string(),
                    ..TerminalSession::default()
                },
            ],
            recent_commands: vec![
                CommandRun {
                    id: COMMAND.to_string(),
                    command: "printf 'line one\\nline two\\n'".to_string(),
                    status: "completed".to_string(),
                    output_preview: "line one".to_string(),
                    output_bytes: COMMAND_BYTES.len() as u64,
                    truncated: false,
                    ..CommandRun::default()
                },
                CommandRun {
                    id: BINARY_COMMAND.to_string(),
                    command: "printf '\\xff\\xfe'".to_string(),
                    status: "completed".to_string(),
                    output_preview: String::new(),
                    output_bytes: 2,
                    truncated: false,
                    ..CommandRun::default()
                },
            ],
            ..TerminalSection::default()
        }),
    ))
    .expect("terminal event");

    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::ProjectTree(ProjectTreeSection {
            roots: vec![project_path.clone()],
            cwd: Some(project_path),
            ..ProjectTreeSection::default()
        }),
    ))
    .expect("project tree event");

    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::Artifacts(ArtifactsSection {
            items: vec![ArtifactItem {
                id: ARTIFACT.to_string(),
                path: project.join("notes.md").display().to_string(),
                change: "modified".to_string(),
                has_diff: true,
                additions: Some(1),
                deletions: Some(1),
                ..ArtifactItem::default()
            }],
            total_additions: 1,
            total_deletions: 1,
            ..ArtifactsSection::default()
        }),
    ))
    .expect("artifacts event");

    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::Images(ImagesSection {
            items: vec![ImageItem {
                id: IMAGE.to_string(),
                mime: "image/png".to_string(),
                source: "generated".to_string(),
                content_url: format!(
                    "/api/v1/sessions/{TEST_SESSION}/surface/images/{IMAGE}"
                ),
                ..ImageItem::default()
            }],
            ..ImagesSection::default()
        }),
    ))
    .expect("images event");

    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::Plan(PlanSection {
            entries: vec![PlanEntry {
                step: "write HTTP routes".to_string(),
                status: "inProgress".to_string(),
                ..PlanEntry::default()
            }],
            active: true,
            pending: false,
            ..PlanSection::default()
        }),
    ))
    .expect("plan event");

    hub.apply_event(SurfaceEvent::new(
        TEST_SESSION,
        SurfaceSectionEvent::Preview(PreviewSection {
            kind: "document".to_string(),
            status: "available".to_string(),
            title: Some("plan.md".to_string()),
            path: Some(project.join("plan.md").display().to_string()),
            ..PreviewSection::default()
        }),
    ))
    .expect("preview event");
}

fn seed_artifact_bytes(hub: &SurfaceHub, project: &Path) {
    hub.put_artifact_content(
        TEST_SESSION,
        SurfaceArtifactBlob {
            artifact_id: ARTIFACT.to_string(),
            path: project.join("notes.md").display().to_string(),
            change: "modified".to_string(),
            content: Some(ARTIFACT_BYTES.to_vec()),
            diff: Some(DIFF_TEXT.to_string()),
        },
    )
    .expect("artifact content");

    // Images resolve bytes through the artifact manifest keyed by the image id.
    hub.put_artifact_content(
        TEST_SESSION,
        SurfaceArtifactBlob {
            artifact_id: IMAGE.to_string(),
            path: project.join("shot.png").display().to_string(),
            change: "added".to_string(),
            content: Some(IMAGE_BYTES.to_vec()),
            diff: None,
        },
    )
    .expect("image content");
}

fn seed_terminal(hub: &SurfaceHub) {
    hub.append_terminal(TEST_SESSION, STREAM, TERMINAL_BYTES)
        .expect("terminal bytes");
    hub.append_terminal(TEST_SESSION, BIG_STREAM, &big_terminal_bytes())
        .expect("big terminal bytes");
    hub.append_command_output(TEST_SESSION, COMMAND, COMMAND_BYTES)
        .expect("command output");
    hub.append_command_output(TEST_SESSION, BINARY_COMMAND, &[0xff, 0xfe])
        .expect("binary command output");
}

fn big_terminal_bytes() -> Vec<u8> {
    (0..20_000u32)
        .map(|index| b'a' + (index % 26) as u8)
        .collect()
}

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(request).await.expect("router call")
}

async fn get_full(
    app: &Router,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method("GET").uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = send(app, builder.body(Body::empty()).expect("request")).await;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn get_json(app: &Router, uri: &str) -> (StatusCode, Value) {
    let (status, _headers, bytes) = get_full(app, uri, &[]).await;
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

async fn post_json(app: &Router, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = match body {
        Some(body) => Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => Request::builder()
            .method("POST")
            .uri(uri)
            .body(Body::empty())
            .expect("request"),
    };
    let response = send(app, request).await;
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

fn header(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

fn surface_uri(suffix: &str) -> String {
    format!("/api/v1/sessions/{TEST_SESSION}/surface{suffix}")
}

// ---------------------------------------------------------------------------
// 1. Snapshot shape + ETag / If-None-Match 304 + section filter
// ---------------------------------------------------------------------------

#[tokio::test]
async fn snapshot_shape_etag_304_and_section_filter() {
    let fixture = fixture();
    let app = &fixture.app;
    let uri = surface_uri("");

    let (status, headers, bytes) = get_full(app, &uri, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_slice(&bytes).expect("snapshot json");
    assert_eq!(body["schemaVersion"], 1);
    assert_eq!(body["sessionId"], TEST_SESSION);
    assert_eq!(body["adapterKind"], "dsh");
    // The capability list is complete for the adapter (all 17 matrix sections).
    assert_eq!(
        body["capabilities"].as_array().expect("capabilities").len(),
        17
    );
    assert!(body["sections"]["terminal"].is_object());
    assert!(body["sections"]["plan"].is_object());
    assert!(body["sections"]["projectTree"].is_object());

    let revision = body["revision"].as_u64().expect("revision");
    assert!(revision >= 1, "seeded events must advance the revision");
    let etag = header(&headers, "etag");
    assert_eq!(etag, format!("\"surface-{revision}\""));

    // Quoted ETag -> 304 with an empty body.
    let (status, headers, bytes) = get_full(app, &uri, &[("if-none-match", etag.as_str())]).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty(), "304 must have an empty body");
    assert_eq!(header(&headers, "etag"), etag);

    // Bare revision string -> 304 as well.
    let bare_revision = revision.to_string();
    let (status, _headers, bytes) =
        get_full(app, &uri, &[("if-none-match", bare_revision.as_str())]).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty());

    // Stale ETag -> full 200.
    let (status, _headers, bytes) =
        get_full(app, &uri, &[("if-none-match", "\"surface-1\"")]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!bytes.is_empty());

    // The 304 wins regardless of the section filter (the client already has it).
    let (status, _headers, bytes) = get_full(
        app,
        &format!("{uri}?sections=terminal"),
        &[("if-none-match", etag.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty());

    // `?sections=` filters payloads only; capabilities stay complete.
    let (status, _headers, bytes) =
        get_full(app, &format!("{uri}?sections=terminal"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    let filtered: Value = serde_json::from_slice(&bytes).expect("filtered json");
    assert!(filtered["sections"]["terminal"].is_object());
    assert!(filtered["sections"].get("plan").is_none());
    assert!(filtered["sections"].get("projectTree").is_none());
    assert_eq!(
        filtered["capabilities"]
            .as_array()
            .expect("capabilities")
            .len(),
        17
    );

    // Unknown filter name -> 400 invalidRequest.
    let (status, body) = get_json(app, &format!("{uri}?sections=bogus")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");
    assert_eq!(body["contractsVersion"], "0.1.0");

    // Unknown session -> 404 surfaceNotFound, never a fabricated empty surface.
    let (status, body) = get_json(
        app,
        "/api/v1/sessions/ghost/surface",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "surfaceNotFound");
    assert_eq!(body["contractsVersion"], "0.1.0");
}

// ---------------------------------------------------------------------------
// 2. Section payloads + capability honesty
// ---------------------------------------------------------------------------

#[tokio::test]
async fn section_payloads_and_capability_honesty() {
    let fixture = fixture();
    let app = &fixture.app;

    let (status, body) = get_json(app, &surface_uri("/terminal")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sessions"][0]["id"], STREAM);
    assert_eq!(body["recentCommands"][0]["id"], COMMAND);

    let (status, body) = get_json(app, &surface_uri("/plan")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["entries"][0]["step"], "write HTTP routes");
    assert!(body["revision"].as_u64().unwrap_or(0) >= 1);

    // Unknown wire name -> 404 sectionUnsupported listing the valid names.
    let (status, body) = get_json(app, &surface_uri("/bogus")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "sectionUnsupported");
    let message = body["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("projectTree") && message.contains("expected one of"),
        "unknown section message must list wire names, got {message:?}"
    );

    // Visible but not captured yet -> surfaceNotFound (not an empty fake body).
    let (status, body) = get_json(app, &surface_uri("/git")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "surfaceNotFound");

    // Codex `todos` is unverified in the verified matrix -> hidden.
    let (status, body) = get_json(
        app,
        &format!("/api/v1/sessions/{CODEX_SESSION}/surface/todos"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "sectionUnsupported");
    assert_eq!(body["contractsVersion"], "0.1.0");

    // Cursor ACP `git` is structurally unsupported -> hidden.
    let (status, body) = get_json(
        app,
        &format!("/api/v1/sessions/{CURSOR_SESSION}/surface/git"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "sectionUnsupported");
}

// ---------------------------------------------------------------------------
// 3. Lazy project tree: entries, ordering, depth, escape, truncation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tree_page_entries_depth_escape_and_truncation() {
    let fixture = fixture();
    let app = &fixture.app;
    let canonical_project = std::fs::canonicalize(&fixture.project).expect("canonical project");
    let query = format!(
        "?path={}",
        canonical_project.display()
    );

    let (status, body) = get_json(app, &surface_uri(&format!("/tree{query}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["path"], canonical_project.display().to_string());
    let entries = body["entries"].as_array().expect("entries");
    // Depth defaults to 1 and directories sort before files.
    assert_eq!(entries.len(), 2, "default depth lists one level: {body}");
    assert_eq!(entries[0]["name"], "sub");
    assert_eq!(entries[0]["kind"], "dir");
    assert_eq!(entries[1]["name"], "alpha.txt");
    assert_eq!(entries[1]["kind"], "file");
    assert_eq!(entries[1]["size"], 5);
    assert!(
        entries[0]["path"]
            .as_str()
            .expect("absolute path")
            .starts_with(&canonical_project.display().to_string()),
        "entry paths are canonical absolute paths so the client can drill down"
    );

    // Depth 2 includes one nested level (nested dir + beta.txt).
    let (status, body) = get_json(
        app,
        &surface_uri(&format!("/tree{query}&depth=2")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let entries = body["entries"].as_array().expect("entries");
    let names: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert_eq!(names, vec!["sub", "nested", "beta.txt", "alpha.txt"]);

    // Depth 0 clamps up to the default (1).
    let (status, body) = get_json(
        app,
        &surface_uri(&format!("/tree{query}&depth=0")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["entries"].as_array().expect("entries").len(), 2);

    // Path escape outside the workspace roots -> 400 invalidRequest.
    let (status, body) = get_json(app, &surface_uri("/tree?path=/etc")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");

    // Relative path -> 400 invalidRequest (tree paths must be absolute).
    let (status, body) = get_json(app, &surface_uri("/tree?path=relative")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");

    // Malformed depth -> 400 invalidRequest (frozen envelope, not an extractor 400).
    let (status, body) = get_json(app, &surface_uri("/tree?depth=abc")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");

    // Entry cap: 2001 files -> 2000 entries and `truncated: true`, honestly flagged.
    let big = fixture.project.join("big");
    std::fs::create_dir_all(&big).expect("big dir");
    for index in 0..2_001 {
        std::fs::write(big.join(format!("f{index:04}.txt")), b"x").expect("big file");
    }
    let big_query = format!("?path={}", big.display());
    let (status, body) = get_json(app, &surface_uri(&format!("/tree{big_query}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["entries"].as_array().expect("entries").len(), 2_000);
    assert_eq!(body["truncated"], true);
}

// ---------------------------------------------------------------------------
// 4. Artifact content / diff / headers / 413
// ---------------------------------------------------------------------------

#[tokio::test]
async fn content_content_diff_headers_and_errors() {
    let fixture = fixture();
    let app = &fixture.app;
    let uri = surface_uri(&format!("/content/{ARTIFACT}"));

    let (status, headers, bytes) = get_full(app, &uri, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, ARTIFACT_BYTES);
    assert_eq!(
        header(&headers, "content-type"),
        "text/markdown; charset=utf-8"
    );
    let disposition = header(&headers, "content-disposition");
    assert!(
        disposition.starts_with("inline; filename=\"") && disposition.contains("notes.md"),
        "unexpected Content-Disposition {disposition:?}"
    );

    let (status, headers, bytes) = get_full(app, &format!("{uri}?as=diff"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, DIFF_TEXT.as_bytes());
    assert_eq!(header(&headers, "content-type"), "text/x-diff");

    // Missing artifact -> 404 artifactNotFound.
    let (status, body) = get_json(app, &surface_uri("/content/missing")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "artifactNotFound");

    // Invalid `as=` -> 400 invalidRequest.
    let (status, body) = get_json(app, &format!("{uri}?as=bogus")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");

    // Content above the inline cap -> 413 contentTooLarge (never a truncated 200).
    let big_artifact = "art-big";
    fixture
        .hub
        .apply_event(SurfaceEvent::new(
            TEST_SESSION,
            SurfaceSectionEvent::Artifacts(ArtifactsSection {
                items: vec![ArtifactItem {
                    id: big_artifact.to_string(),
                    path: fixture.project.join("huge.bin").display().to_string(),
                    change: "added".to_string(),
                    ..ArtifactItem::default()
                }],
                ..ArtifactsSection::default()
            }),
        ))
        .expect("big artifact section");
    fixture
        .hub
        .put_artifact_content(
            TEST_SESSION,
            SurfaceArtifactBlob {
                artifact_id: big_artifact.to_string(),
                path: fixture.project.join("huge.bin").display().to_string(),
                change: "added".to_string(),
                content: Some(vec![b'x'; 8 * 1024 * 1024 + 1]),
                diff: None,
            },
        )
        .expect("big artifact content");
    let (status, body) = get_json(
        app,
        &surface_uri(&format!("/content/{big_artifact}")),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "contentTooLarge");
}

// ---------------------------------------------------------------------------
// 5. Images
// ---------------------------------------------------------------------------

#[tokio::test]
async fn image_bytes_and_mime_and_unknown_id() {
    let fixture = fixture();
    let app = &fixture.app;

    let (status, headers, bytes) =
        get_full(app, &surface_uri(&format!("/images/{IMAGE}")), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, IMAGE_BYTES);
    assert_eq!(header(&headers, "content-type"), "image/png");

    let (status, body) = get_json(app, &surface_uri("/images/missing")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "artifactNotFound");
}

// ---------------------------------------------------------------------------
// 6. Command output paging
// ---------------------------------------------------------------------------

#[tokio::test]
async fn command_output_paging_offsets_and_lossy() {
    let fixture = fixture();
    let app = &fixture.app;
    let uri = surface_uri(&format!("/commands/{COMMAND}/output"));

    let (status, body) = get_json(app, &uri).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["commandId"], COMMAND);
    assert_eq!(body["offset"], 0);
    assert_eq!(body["limit"], 16 * 1024);
    assert_eq!(body["totalBytes"], COMMAND_BYTES.len() as u64);
    assert_eq!(body["returnedBytes"], COMMAND_BYTES.len() as u64);
    assert_eq!(body["hasMore"], false);
    assert_eq!(body["truncated"], false);
    assert_eq!(body["lossy"], false);
    assert_eq!(body["content"], "line one\nline two\n");
    assert!(body.get("nextOffset").is_none_or(Value::is_null));

    let (status, body) = get_json(app, &format!("{uri}?offset=0&limit=5")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["returnedBytes"], 5);
    assert_eq!(body["content"], "line ");
    assert_eq!(body["hasMore"], true);
    assert_eq!(body["nextOffset"], 5);

    let (status, body) = get_json(app, &format!("{uri}?offset=5&limit=5")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["offset"], 5);
    assert_eq!(body["content"], "one\nl");
    assert_eq!(body["hasMore"], true);
    assert_eq!(body["nextOffset"], 10);

    // Non-UTF-8 retained bytes are returned lossily, never as a fake 200 text.
    let (status, body) = get_json(
        app,
        &surface_uri(&format!("/commands/{BINARY_COMMAND}/output")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["lossy"], true);
    assert_eq!(body["returnedBytes"], 2);
    assert!(body["content"].as_str().expect("content").contains('\u{fffd}'));

    // Malformed page params -> 400 invalidRequest (frozen envelope).
    let (status, body) = get_json(app, &format!("{uri}?offset=abc")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalidRequest");

    // Unknown command -> surfaceNotFound.
    let (status, body) = get_json(
        app,
        &surface_uri("/commands/missing/output"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "surfaceNotFound");
}

// ---------------------------------------------------------------------------
// 7. Preview open
// ---------------------------------------------------------------------------

#[tokio::test]
async fn preview_open_supported_and_honest_unsupported() {
    let fixture = fixture();
    let app = &fixture.app;

    let (status, body) = post_json(app, &surface_uri("/preview/open"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["kind"], "document");
    assert_eq!(body["status"], "available");
    assert_eq!(body["title"], "plan.md");

    let (status, body) = post_json(
        app,
        &surface_uri("/preview/open"),
        Some(json!({"path": "plan.md"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["kind"], "document");

    // Codex and Cursor ACP have no preview primitive -> 404 previewUnsupported.
    for session in [CODEX_SESSION, CURSOR_SESSION] {
        let (status, body) = post_json(
            app,
            &format!("/api/v1/sessions/{session}/surface/preview/open"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "session {session}");
        assert_eq!(body["error"]["code"], "previewUnsupported");
    }
}

// ---------------------------------------------------------------------------
// OpenAPI documents all nine surface paths (frozen stub, no duplicate insert)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn openapi_documents_every_surface_route() {
    let fixture = fixture();
    let (status, doc) = get_json(&fixture.app, "/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    for (path, method) in [
        ("/api/v1/sessions/{sessionId}/surface", "get"),
        ("/api/v1/sessions/{sessionId}/surface/{section}", "get"),
        ("/api/v1/sessions/{sessionId}/surface/tree", "get"),
        (
            "/api/v1/sessions/{sessionId}/surface/content/{artifactId}",
            "get",
        ),
        (
            "/api/v1/sessions/{sessionId}/surface/images/{imageId}",
            "get",
        ),
        (
            "/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output",
            "get",
        ),
        ("/api/v1/sessions/{sessionId}/surface/stream", "get"),
        ("/api/v1/sessions/{sessionId}/terminal/{streamId}", "get"),
        ("/api/v1/sessions/{sessionId}/surface/preview/open", "post"),
    ] {
        assert!(
            doc["paths"]
                .get(path)
                .and_then(|operations| operations.get(method))
                .is_some(),
            "/openapi.json is missing {method} {path}"
        );
    }
}

// ---------------------------------------------------------------------------
// 8. WS surface stream: sinceRevision replay + deltas + honest 404 frame
// ---------------------------------------------------------------------------

async fn serve(app: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            eprintln!("surface test server stopped: {error}");
        }
    });
    (addr, handle)
}

async fn next_json<S>(socket: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<WsMessage, WsError>> + Unpin,
{
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let deadline = tokio::time::Instant::now() + WS_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let message = tokio::time::timeout(remaining, socket.next())
            .await
            .expect("timed out waiting for a WS frame")
            .expect("WS stream ended")
            .expect("WS frame error");
        match message {
            Message::Text(text) => {
                return serde_json::from_str(&text.to_string()).expect("WS frame is JSON");
            }
            Message::Close(_) => panic!("unexpected WS close while waiting for a JSON frame"),
            _ => {}
        }
    }
}

async fn connect(addr: SocketAddr, path: &str) -> WsClient {
    let url = format!("ws://{addr}{path}");
    let (socket, _response) =
        tokio::time::timeout(WS_TIMEOUT, tokio_tungstenite::connect_async(&url))
            .await
            .expect("ws connect timeout")
            .expect("ws connect");
    socket
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn surface_ws_ready_snapshot_replay_and_deltas() {
    let fixture = fixture();
    let (addr, server) = serve(fixture.app.clone()).await;

    // sinceRevision=0 -> Ready + full Snapshot replay.
    let mut ws = connect(
        addr,
        &format!("/api/v1/sessions/{TEST_SESSION}/surface/stream?sinceRevision=0"),
    )
    .await;
    let ready = next_json(&mut ws).await;
    assert_eq!(ready["eventType"], "session.surface.ready");
    assert_eq!(ready["sessionId"], TEST_SESSION);
    let revision = ready["revision"].as_u64().expect("ready revision");
    assert!(revision >= 1);

    let snapshot = next_json(&mut ws).await;
    assert_eq!(snapshot["eventType"], "session.surface.snapshot");
    assert_eq!(snapshot["surface"]["sessionId"], TEST_SESSION);
    assert_eq!(snapshot["surface"]["revision"], revision);
    assert!(snapshot["surface"]["sections"]["terminal"].is_object());

    // A section update is pumped as `session.surface.updated`.
    fixture
        .hub
        .apply_event(SurfaceEvent::new(
            TEST_SESSION,
            SurfaceSectionEvent::SessionStatus(StatusSection {
                activity: "working".to_string(),
                running: true,
                ..StatusSection::default()
            }),
        ))
        .expect("session status event");
    let updated = next_json(&mut ws).await;
    assert_eq!(updated["eventType"], "session.surface.updated");
    assert_eq!(updated["sessionId"], TEST_SESSION);
    assert_eq!(updated["revision"], revision + 1);
    assert_eq!(updated["sections"][0], "sessionStatus");

    // sinceRevision == current revision -> no Snapshot replay, deltas only.
    let mut caught_up = connect(
        addr,
        &format!(
            "/api/v1/sessions/{TEST_SESSION}/surface/stream?sinceRevision={}",
            revision + 1
        ),
    )
    .await;
    let ready = next_json(&mut caught_up).await;
    assert_eq!(ready["eventType"], "session.surface.ready");
    assert_eq!(ready["revision"], revision + 1);
    fixture
        .hub
        .apply_event(SurfaceEvent::new(
            TEST_SESSION,
            SurfaceSectionEvent::SessionStatus(StatusSection {
                activity: "idle".to_string(),
                running: false,
                ..StatusSection::default()
            }),
        ))
        .expect("second session status event");
    let next = next_json(&mut caught_up).await;
    assert_eq!(
        next["eventType"], "session.surface.updated",
        "a caught-up client must not receive a redundant snapshot"
    );

    // Unknown session -> honest error frame, then close.
    let mut missing = connect(addr, "/api/v1/sessions/ghost/surface/stream").await;
    let error = next_json(&mut missing).await;
    assert_eq!(error["eventType"], "session.surface.error");
    assert_eq!(error["code"], "surfaceNotFound");

    server.abort();
}

// ---------------------------------------------------------------------------
// 9. WS terminal: attach + replayed bytes + live output + controlUnsupported
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_ws_attach_replay_live_and_control_unsupported() {
    let fixture = fixture();
    let (addr, server) = serve(fixture.app.clone()).await;

    let mut ws = connect(
        addr,
        &format!("/api/v1/sessions/{TEST_SESSION}/terminal/{STREAM}"),
    )
    .await;
    let attached = next_json(&mut ws).await;
    assert_eq!(attached["eventType"], "terminal.attached");
    assert_eq!(attached["sessionId"], TEST_SESSION);
    assert_eq!(attached["streamId"], STREAM);
    assert_eq!(attached["windowStart"], 0);
    assert_eq!(attached["totalBytes"], TERMINAL_BYTES.len() as u64);
    assert_eq!(attached["truncated"], false);

    let replayed = next_json(&mut ws).await;
    assert_eq!(replayed["eventType"], "terminal.output");
    assert_eq!(replayed["offset"], 0);
    assert_eq!(decode_chunk(&replayed), TERMINAL_BYTES);

    // Live appended bytes are pumped with their absolute logical offset.
    fixture
        .hub
        .append_terminal(TEST_SESSION, STREAM, b"live")
        .expect("live terminal bytes");
    let live = next_json(&mut ws).await;
    assert_eq!(live["eventType"], "terminal.output");
    assert_eq!(live["offset"], TERMINAL_BYTES.len() as u64);
    assert_eq!(decode_chunk(&live), b"live".as_slice());

    // There is no PTY control channel: input/resize are explicitly refused and
    // the connection stays open (no fake acceptance, no echo).
    {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        ws.send(Message::text(r#"{"action":"input","data":"ls\r"}"#.to_string()))
            .await
            .expect("send input");
    }
    let control = next_json(&mut ws).await;
    assert_eq!(control["eventType"], "terminal.controlUnsupported");
    assert_eq!(control["sessionId"], TEST_SESSION);
    assert_eq!(control["streamId"], STREAM);
    assert_eq!(control["action"], "input");
    assert!(
        control["message"]
            .as_str()
            .expect("message")
            .contains("not forwarded"),
        "controlUnsupported must explain the missing channel, got {control}"
    );

    {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        ws.send(Message::text(r#"{"action":"resize","cols":80,"rows":24}"#.to_string()))
            .await
            .expect("send resize");
    }
    let control = next_json(&mut ws).await;
    assert_eq!(control["eventType"], "terminal.controlUnsupported");
    assert_eq!(control["action"], "resize");

    // Unknown stream -> honest error frame.
    let mut missing = connect(
        addr,
        &format!("/api/v1/sessions/{TEST_SESSION}/terminal/no-such-stream"),
    )
    .await;
    let error = next_json(&mut missing).await;
    assert_eq!(error["eventType"], "terminal.error");
    assert_eq!(error["code"], "surfaceNotFound");

    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_ws_replays_retained_bytes_in_16k_chunks() {
    let fixture = fixture();
    let expected = big_terminal_bytes();
    let (addr, server) = serve(fixture.app.clone()).await;

    let mut ws = connect(
        addr,
        &format!("/api/v1/sessions/{TEST_SESSION}/terminal/{BIG_STREAM}"),
    )
    .await;
    let attached = next_json(&mut ws).await;
    assert_eq!(attached["eventType"], "terminal.attached");
    assert_eq!(attached["totalBytes"], expected.len() as u64);

    let first = next_json(&mut ws).await;
    assert_eq!(first["eventType"], "terminal.output");
    assert_eq!(first["offset"], 0);
    let mut replayed = decode_chunk(&first);
    assert_eq!(replayed.len(), 16 * 1024);

    let second = next_json(&mut ws).await;
    assert_eq!(second["eventType"], "terminal.output");
    assert_eq!(second["offset"], 16 * 1024);
    replayed.extend(decode_chunk(&second));
    assert_eq!(replayed, expected);

    server.abort();
}

fn decode_chunk(frame: &Value) -> Vec<u8> {
    let raw = frame["chunkBase64"].as_str().expect("chunkBase64 string");
    decode_base64(raw).expect("valid base64 chunk")
}

#[test]
fn section_kinds_used_by_tests_are_stable() {
    // Guard the wire names asserted above against contract drift.
    assert_eq!(SurfaceSectionKind::ProjectTree.as_str(), "projectTree");
    assert_eq!(SurfaceSectionKind::SessionStatus.as_str(), "sessionStatus");
}
