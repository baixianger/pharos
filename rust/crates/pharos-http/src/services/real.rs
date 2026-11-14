//! Compose the real S1/S2 backends into the S4 [`AppState`].
//!
//! Used by the `pharos-web` binary by default; `--fake` keeps the in-memory
//! fakes for explicit offline demos and tests.
//!
//! Data layout under the Host data dir (PHASE0 conventions):
//!
//! ```text
//! <data-dir>/
//!   mesh/replica.sqlite3    # rooms / memberships / messages (pharos-thread)
//!   mesh/goals.sqlite3      # session_goals / session_todos (pharos-goals)
//!   thread-bindings.json    # durable Thread <-> session bindings
//!   member-settings.json    # durable member settings
//!   avatars/<sha256>.<ext>  # raw avatar bytes
//!   attachments/index.json  # durable attachment metadata
//!   attachments/<id>        # raw attachment bytes
//! ```
//!
//! The web-endpoint stores are file-backed here: `--fake` mode still persists
//! them through `pharos_web::persistent_app_state` (only S1/S2 are fake).

use std::path::PathBuf;
use std::sync::Arc;

use pharos_session::{SurfaceHub, SurfaceStore};

use crate::services::{
    AttachmentService, EventBus, FileAttachmentService, FileMemberSettingsService,
    FileThreadBindingService, InMemoryApprovalService, InMemoryQuestionService,
    MemberSettingsService, RealSessionService, RealThreadService, SessionService, StoreError,
    THREAD_BINDINGS_FILE, ThreadBindingService, ThreadService,
};
use crate::state::AppState;

/// Which vendor adapter the real Session service should use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionAdapterChoice {
    /// Do not spawn a vendor process: session reads are empty and live actions
    /// return an explicit `operationFailed` error.
    #[default]
    None,
    /// Live Codex App Server sessions (`codex` CLI on PATH).
    Codex,
    /// Live dsh web sessions (managed `dsh web` Host; `dsh` CLI on PATH).
    Dsh,
    /// Cursor **ACP** (`agent acp`): real permissions, questions, plan review.
    CursorAcp,
    /// Cursor **argv** (`agent --print`): no request/reply channel; HITL false.
    Cursor,
    /// Claude Code CLI control protocol (`canUseTool`); missing CLI is an error.
    Claude,
    /// Antigravity ACP (`agy acp --stdio`): permission approvals only.
    Agy,
    /// OpenCode CLI (`opencode run --format json`).
    OpenCode,
}

impl SessionAdapterChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::CursorAcp => "cursor-acp",
            Self::Cursor => "cursor",
            Self::Claude => "claude",
            Self::Agy => "agy",
            Self::OpenCode => "opencode",
        }
    }

    /// Parse a CLI/env value.
    ///
    /// `cursor` is the argv adapter (no HITL); `cursor-acp`/`cursor_acp` is the
    /// bidirectional ACP transport. `claude`, `agy`, and `opencode` are wired too.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Ok(Self::None),
            "codex" => Ok(Self::Codex),
            "dsh" => Ok(Self::Dsh),
            "cursor-acp" | "cursor_acp" => Ok(Self::CursorAcp),
            "cursor" | "cursor-argv" => Ok(Self::Cursor),
            "claude" | "claude-code" => Ok(Self::Claude),
            "agy" | "antigravity" => Ok(Self::Agy),
            "opencode" => Ok(Self::OpenCode),
            other => Err(format!(
                "unsupported session adapter {other:?} \
                 (expected none|codex|dsh|cursor-acp|cursor|claude|agy|opencode)"
            )),
        }
    }
}

/// Options for [`build_real_app_state`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealOptions {
    /// Host data dir root (created if missing).
    pub data_dir: PathBuf,
    /// Live vendor adapter for Sessions (default: none).
    pub session_adapter: SessionAdapterChoice,
}

impl RealOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            session_adapter: SessionAdapterChoice::None,
        }
    }

    pub fn with_session_adapter(mut self, adapter: SessionAdapterChoice) -> Self {
        self.session_adapter = adapter;
        self
    }
}

/// Failure to open the real backends.
#[derive(Debug, thiserror::Error)]
pub enum RealServiceError {
    #[error("data dir: {0}")]
    DataDir(String),
    #[error("thread store: {0}")]
    Thread(#[from] pharos_thread::ThreadError),
    #[error("goals store: {0}")]
    Goals(#[from] pharos_goals::GoalsError),
    #[error("session adapter: {0}")]
    Adapter(String),
    #[error("web endpoint store: {0}")]
    Store(#[from] StoreError),
}

/// Open the durable S1/S2 stores under `options.data_dir` and wire them into
/// [`AppState`]. Fake services are never used here.
pub fn build_real_app_state(options: RealOptions) -> Result<AppState, RealServiceError> {
    let data_dir = options.data_dir;
    let mesh_dir = data_dir.join(pharos_store_schema::paths::MESH_DIR);
    std::fs::create_dir_all(&mesh_dir).map_err(|error| {
        RealServiceError::DataDir(format!("create {}: {error}", mesh_dir.display()))
    })?;

    let events = EventBus::new(256);

    // Durable right-panel surface store under the same Host data dir. Opening a
    // corrupt/unwritable store is a hard startup error, never a silent in-memory
    // fallback (missing store files are simply empty, the store creates on write).
    let surface_store = SurfaceStore::open(&data_dir)
        .map_err(|error| RealServiceError::DataDir(format!("open surface store: {error}")))?;
    let surfaces = Arc::new(SurfaceHub::with_store(surface_store));

    let thread_db = mesh_dir.join(pharos_store_schema::paths::REPLICA_DB);
    let store = pharos_thread::SqliteThreadStore::open(&thread_db)?;
    let threads: Arc<dyn ThreadService> =
        Arc::new(RealThreadService::new(Arc::new(store), events.clone()));

    let goals = pharos_goals::open_goals_db(&mesh_dir)?;
    let real_sessions: RealSessionService = match options.session_adapter {
        SessionAdapterChoice::None => RealSessionService::unconfigured(goals, events.clone()),
        SessionAdapterChoice::Codex => {
            // Isolated HITL home: auth is seeded, the user's ~/.codex/config.toml
            // is never copied (it may pin a high-reasoning model that cannot
            // finish inside the live-suite window, or approval_policy=never).
            let home = std::env::var_os("PHAROS_CODEX_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| data_dir.join("codex-home"));
            let adapter = pharos_codex_adapter::CodexSessionAdapter::connect_stdio_isolated(&home)
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(Box::new(adapter), goals, events.clone(), "codex")
        }
        SessionAdapterChoice::Dsh => {
            // Isolated managed `dsh web` Host. Vendor absence is a hard startup
            // error, never a fake "connected" state.
            let home = std::env::var_os("PHAROS_DSH_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    let base = std::env::var_os("HOME")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| std::path::PathBuf::from("."));
                    base.join(".dsh")
                });
            let workspace = std::env::var_os("PHAROS_DSH_WORKSPACE")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
                });
            let adapter =
                pharos_adapter_dsh::DshSessionAdapter::connect_isolated(&home, &workspace)
                    .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(Box::new(adapter), goals, events.clone(), "dsh")
        }
        SessionAdapterChoice::CursorAcp => {
            // Bidirectional `agent acp`; vendor absence is a hard startup error.
            let adapter = pharos_adapter_cursor::CursorAcpSessionAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(
                Box::new(adapter),
                goals,
                events.clone(),
                "cursor-acp",
            )
        }
        SessionAdapterChoice::Cursor => {
            // argv-only `agent --print`: capabilities are all false, so the UI
            // never shows a HITL card this transport cannot answer.
            let adapter = pharos_adapter_cursor::CursorSessionAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(
                Box::new(adapter),
                goals,
                events.clone(),
                "cursor",
            )
        }
        SessionAdapterChoice::Claude => {
            // Missing `claude` CLI is an explicit startup error, never a fake
            // session (the mini currently has no Claude CLI installed).
            let adapter = crate::services::ClaudeCliAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(
                Box::new(adapter),
                goals,
                events.clone(),
                "claude",
            )
        }
        SessionAdapterChoice::Agy => {
            // agy mirrors the S5a trait: forward it through the local shim.
            let adapter = pharos_adapter_agy::AgySessionAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(
                Box::new(crate::services::AgyAdapterShim(adapter)),
                goals,
                events.clone(),
                "agy",
            )
        }
        SessionAdapterChoice::OpenCode => {
            let adapter = crate::services::OpenCodeCliAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter(
                Box::new(adapter),
                goals,
                events.clone(),
                "opencode",
            )
        }
    };
    // Attach the right-panel hub so 2b adapter ingestion reaches the same
    // durable store the HTTP/WS routes read from.
    let lifecycle = Arc::new(
        pharos_session::LifecycleStore::open_under_data_dir(&data_dir)
            .map_err(|error| RealServiceError::DataDir(format!("open lifecycle store: {error}")))?,
    );
    let real_sessions = Arc::new(
        real_sessions
            .with_lifecycle_store(lifecycle.clone())
            .attach_surface_hub(surfaces.clone()),
    );
    // Background poller: provider questions/permission prompts become
    // `ApprovalRequired` events (persisted by the approval tap) and answers are
    // routed back to the live adapter's real channel; it also drains surface
    // ingest frames into the hub.
    let _question_poller = real_sessions.spawn_native_question_poller();
    let sessions: Arc<dyn SessionService> = real_sessions;

    // File-backed web-endpoint stores under the same Host data dir. Opening a
    // corrupt store is a hard error (never a silent reset).
    let bindings: Arc<dyn ThreadBindingService> = Arc::new(FileThreadBindingService::open(
        data_dir.join(THREAD_BINDINGS_FILE),
    )?);
    let members: Arc<dyn MemberSettingsService> =
        Arc::new(FileMemberSettingsService::open_in(&data_dir)?);
    let attachments: Arc<dyn AttachmentService> =
        Arc::new(FileAttachmentService::open_in(&data_dir)?);

    let hosts =
        Arc::new(crate::hosts::HostRegistry::with_local_host().with_lifecycle_store(lifecycle));
    Ok(AppState::with_surfaces(
        threads,
        sessions,
        events,
        // `pharos-web`'s real_app_state replaces this with the durable file
        // approval store; the HTTP crate itself stays data-dir agnostic here.
        Arc::new(InMemoryApprovalService::new()),
        Arc::new(InMemoryQuestionService::new()),
        bindings,
        members,
        attachments,
        surfaces,
    )
    .with_hosts(hosts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_adapter_choice_parses() {
        assert_eq!(
            SessionAdapterChoice::parse("none").unwrap(),
            SessionAdapterChoice::None
        );
        assert_eq!(
            SessionAdapterChoice::parse(" Codex ").unwrap(),
            SessionAdapterChoice::Codex
        );
        assert_eq!(
            SessionAdapterChoice::parse("dsh").unwrap(),
            SessionAdapterChoice::Dsh
        );
        assert_eq!(SessionAdapterChoice::Dsh.as_str(), "dsh");
        assert_eq!(
            SessionAdapterChoice::parse("").unwrap(),
            SessionAdapterChoice::None
        );
        for (raw, expected) in [
            ("cursor-acp", SessionAdapterChoice::CursorAcp),
            ("cursor_acp", SessionAdapterChoice::CursorAcp),
            ("cursor", SessionAdapterChoice::Cursor),
            ("claude", SessionAdapterChoice::Claude),
            ("claude-code", SessionAdapterChoice::Claude),
            ("agy", SessionAdapterChoice::Agy),
            ("antigravity", SessionAdapterChoice::Agy),
            ("opencode", SessionAdapterChoice::OpenCode),
        ] {
            assert_eq!(SessionAdapterChoice::parse(raw).unwrap(), expected);
        }
        assert_eq!(SessionAdapterChoice::CursorAcp.as_str(), "cursor-acp");
        assert_eq!(SessionAdapterChoice::Claude.as_str(), "claude");
        assert_eq!(SessionAdapterChoice::Agy.as_str(), "agy");
        assert_eq!(SessionAdapterChoice::OpenCode.as_str(), "opencode");
        assert!(SessionAdapterChoice::parse("unknown-backend").is_err());
        assert_eq!(SessionAdapterChoice::default(), SessionAdapterChoice::None);
        assert_eq!(SessionAdapterChoice::Codex.as_str(), "codex");
    }

    #[test]
    fn build_real_state_persists_threads_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let options = RealOptions::new(dir.path());
        let state = build_real_app_state(options.clone()).unwrap();
        assert!(dir.path().join("mesh/replica.sqlite3").is_file());
        assert!(dir.path().join("mesh/goals.sqlite3").is_file());
        drop(state);

        // Rebuilding from the same data dir opens the same durable files.
        let reopened = build_real_app_state(options).unwrap();
        drop(reopened);
    }

    #[tokio::test]
    async fn build_real_state_wires_file_backed_web_stores() {
        use crate::services::{MemberSettingsPatch, ThreadBinding, UploadedAttachment};

        let dir = tempfile::tempdir().unwrap();
        let options = RealOptions::new(dir.path());
        {
            let state = build_real_app_state(options.clone()).unwrap();
            state
                .bindings
                .upsert(ThreadBinding::new("thread-1", "human", "session-1", None))
                .await
                .expect("bind");
            state
                .members
                .patch(
                    "human",
                    MemberSettingsPatch {
                        display_name: Some("Pai".into()),
                        avatar_shape: Some("circle".into()),
                        ..MemberSettingsPatch::default()
                    },
                )
                .await
                .expect("member patch");
            state
                .attachments
                .create(
                    "session-1",
                    UploadedAttachment {
                        filename: "notes.txt".into(),
                        content_type: "text/plain".into(),
                        bytes: b"hello".to_vec(),
                    },
                )
                .await
                .expect("attachment");
        }
        // The stores materialize their files under the data dir on first write.
        assert!(dir.path().join("thread-bindings.json").is_file());
        assert!(dir.path().join("member-settings.json").is_file());
        assert!(dir.path().join("attachments").join("index.json").is_file());

        let reopened = build_real_app_state(options).unwrap();
        assert!(
            reopened
                .bindings
                .get("thread-1", "human")
                .await
                .expect("get binding")
                .is_some()
        );
        assert_eq!(
            reopened
                .members
                .get("human")
                .await
                .expect("get member")
                .display_name,
            Some("Pai".to_string())
        );
        assert_eq!(
            reopened
                .attachments
                .list_for_session("session-1")
                .await
                .expect("list attachments")
                .len(),
            1
        );
    }

    #[test]
    fn corrupt_web_store_fails_build_real_app_state() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("thread-bindings.json"), b"{ not json")
            .expect("write corrupt");
        let error = match build_real_app_state(RealOptions::new(dir.path())) {
            Ok(_) => panic!("corrupt web store must be a hard error"),
            Err(error) => error,
        };
        assert!(
            matches!(error, RealServiceError::Store(_)),
            "corrupt web store must be a hard error, got {error:?}"
        );
        assert_eq!(
            std::fs::read(dir.path().join("thread-bindings.json")).expect("read"),
            b"{ not json".to_vec(),
            "corrupt bytes must be preserved"
        );
    }
}
