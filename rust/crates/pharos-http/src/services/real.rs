//! Compose the real S1/S2 backends into the S4 [`AppState`].
//!
//! Used by the `pharos-web` binary by default; `--fake` keeps the in-memory
//! fakes for explicit offline demos and tests.
//!
//! Data layout under the Host data dir (PHASE0 conventions):
//!
//! ```text
//! <data-dir>/
//!   mesh/replica.sqlite3    # rooms / memberships / messages (pharos-chat)
//!   mesh/goals.sqlite3      # session_goals / session_todos (pharos-goals)
//!   thread-bindings.json    # preserved legacy bindings, imported once to SQLite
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
    InMemoryApprovalService, InMemoryQuestionService, LEGACY_BINDINGS_FILE, MemberSettingsService,
    RealSessionService, SessionService, StoreError, import_legacy_bindings,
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
    /// Configured ACP v1 executable and argument vector.
    Acp,
    /// Cursor **argv** (`agent --print`): no request/reply channel; HITL false.
    Cursor,
    /// Claude Code CLI control protocol (`canUseTool`); missing CLI is an error.
    Claude,
    /// Antigravity ACP (`agy acp --stdio`): permission approvals only.
    Agy,
    /// OpenCode CLI using its managed HTTP server.
    OpenCode,
    /// Optional OpenCode interactive ACP transport.
    OpenCodeAcp,
    /// Probe and connect every available local provider simultaneously,
    /// routing each session by its durable `agent_type` metadata.
    Auto,
}

impl SessionAdapterChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::CursorAcp => "cursor-acp",
            Self::Acp => "acp",
            Self::Cursor => "cursor",
            Self::Claude => "claude",
            Self::Agy => "agy",
            Self::OpenCode => "opencode",
            Self::OpenCodeAcp => "opencode-acp",
            Self::Auto => "auto",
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
            "acp" => Ok(Self::Acp),
            "cursor" | "cursor-argv" => Ok(Self::Cursor),
            "claude" | "claude-code" => Ok(Self::Claude),
            "agy" | "antigravity" => Ok(Self::Agy),
            "opencode" | "opencode-http" => Ok(Self::OpenCode),
            "opencode-acp" => Ok(Self::OpenCodeAcp),
            "auto" | "all" => Ok(Self::Auto),
            other => Err(format!(
                "unsupported session adapter {other:?} \
                 (expected none|auto|codex|dsh|cursor-acp|acp|cursor|claude|agy|opencode|opencode-acp)"
            )),
        }
    }
}

fn connect_generic_acp() -> Result<pharos_adapter_cursor::CursorAcpSessionAdapter, String> {
    let executable = std::env::var_os("PHAROS_ACP_COMMAND")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "PHAROS_ACP_COMMAND is required for the ACP adapter".to_owned())?;
    let args: Vec<String> = match std::env::var("PHAROS_ACP_ARGS") {
        Ok(value) => serde_json::from_str(&value)
            .map_err(|_| "PHAROS_ACP_ARGS must be a JSON array of strings".to_owned())?,
        Err(std::env::VarError::NotPresent) => Vec::new(),
        Err(_) => return Err("PHAROS_ACP_ARGS is not valid UTF-8".into()),
    };
    pharos_adapter_cursor::CursorAcpSessionAdapter::connect_generic(
        &PathBuf::from(executable),
        args,
    )
    .map_err(|error| error.to_string())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AcpInstanceConfig {
    id: String,
    command: PathBuf,
    #[serde(default)]
    args: Vec<String>,
}

fn configured_acp_instances() -> Result<Vec<AcpInstanceConfig>, String> {
    let raw = match std::env::var("PHAROS_ACP_INSTANCES") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(Vec::new()),
        Err(_) => return Err("PHAROS_ACP_INSTANCES is not valid UTF-8".into()),
    };
    let configs: Vec<AcpInstanceConfig> = serde_json::from_str(&raw).map_err(|_| {
        "PHAROS_ACP_INSTANCES must be a JSON array of {id, command, args}".to_owned()
    })?;
    let mut seen = std::collections::HashSet::new();
    for config in &configs {
        if config.id.is_empty()
            || config.id.len() > 64
            || !config
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
            || !seen.insert(&config.id)
            || config.command.as_os_str().is_empty()
        {
            return Err("ACP instance IDs must be unique lowercase letters, digits, '-' or '_' (max 64), with a nonempty command".into());
        }
    }
    Ok(configs)
}

fn configured_opencode_instances() -> Result<Vec<String>, String> {
    let raw = match std::env::var("PHAROS_OPENCODE_INSTANCES") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(Vec::new()),
        Err(_) => return Err("PHAROS_OPENCODE_INSTANCES is not valid UTF-8".into()),
    };
    let ids: Vec<String> = serde_json::from_str(&raw)
        .map_err(|_| "PHAROS_OPENCODE_INSTANCES must be a JSON array of instance IDs".to_owned())?;
    let mut seen = std::collections::HashSet::new();
    for id in &ids {
        if id.is_empty()
            || id.len() > 64
            || id == "default"
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
            || !seen.insert(id)
        {
            return Err("OpenCode instance IDs must be unique lowercase letters, digits, '-' or '_' (max 64), excluding default".into());
        }
    }
    Ok(ids)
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
    Thread(#[from] pharos_chat::ChatError),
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
    let hosts = crate::hosts::HostRegistry::open(&mesh_dir)
        .map_err(|error| RealServiceError::DataDir(format!("{error:?}")))?;
    let local_device_id = hosts
        .get_host(crate::hosts::LOCAL_HOST_ID)
        .map_err(|error| RealServiceError::DataDir(format!("{error:?}")))?
        .host_id;

    let events = EventBus::new(256);

    // Durable right-panel surface store under the same Host data dir. Opening a
    // corrupt/unwritable store is a hard startup error, never a silent in-memory
    // fallback (missing store files are simply empty, the store creates on write).
    let surface_store = SurfaceStore::open(&data_dir)
        .map_err(|error| RealServiceError::DataDir(format!("open surface store: {error}")))?;
    let surfaces = Arc::new(SurfaceHub::with_store(surface_store));

    let thread_db = mesh_dir.join(pharos_store_schema::paths::REPLICA_DB);
    let store = Arc::new(pharos_chat::SqliteChatStore::open(&thread_db)?);
    import_legacy_bindings(&store, &data_dir.join(LEGACY_BINDINGS_FILE))?;
    let _ = store.recover_in_flight_on_startup()?;
    let threads = store.clone();

    let goals = pharos_goals::open_goals_db(&mesh_dir)?;
    let lifecycle = Arc::new(
        pharos_session::LifecycleStore::open_under_data_dir(&data_dir)
            .map_err(|error| RealServiceError::DataDir(format!("open lifecycle store: {error}")))?,
    );
    lifecycle
        .migrate_channel_kanban_ids(&store.legacy_channel_map()?)
        .map_err(|error| {
            RealServiceError::DataDir(format!("migrate Channel Kanban identities: {error}"))
        })?;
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
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "codex",
            )
        }
        SessionAdapterChoice::Dsh => {
            // Isolated managed `dsh web` Host. Vendor absence is a hard startup
            // error, never a fake "connected" state.
            let home = std::env::var_os("PHAROS_DSH_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| data_dir.join("dsh-home"));
            let workspace = std::env::var_os("PHAROS_DSH_WORKSPACE")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
                });
            let adapter =
                pharos_adapter_dsh::DshSessionAdapter::connect_isolated(&home, &workspace)
                    .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "dsh",
            )
        }
        SessionAdapterChoice::CursorAcp => {
            // Bidirectional `agent acp`; vendor absence is a hard startup error.
            let adapter = pharos_adapter_cursor::CursorAcpSessionAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "cursor-acp",
            )
        }
        SessionAdapterChoice::Acp => {
            let adapter = connect_generic_acp().map_err(RealServiceError::Adapter)?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "acp",
            )
        }
        SessionAdapterChoice::Cursor => {
            // argv-only `agent --print`: capabilities are all false, so the UI
            // never shows a HITL card this transport cannot answer.
            let adapter = pharos_adapter_cursor::CursorSessionAdapter::connect()
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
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
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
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
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "agy",
            )
        }
        SessionAdapterChoice::OpenCode => {
            let adapter = super::opencode_http_adapter::OpenCodeHttpAdapter::connect(&data_dir)
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "opencode",
            )
        }
        SessionAdapterChoice::OpenCodeAcp => {
            let executable = super::opencode_adapter::resolve_opencode_executable()
                .map_err(RealServiceError::Adapter)?;
            let adapter = pharos_adapter_cursor::CursorAcpSessionAdapter::connect_generic_for(
                &executable,
                vec!["acp".into()],
                pharos_protocol::AdapterKind::OpenCode,
            )
            .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                &local_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "opencode",
            )
        }
        SessionAdapterChoice::Auto => {
            let mut adapters: std::collections::HashMap<
                String,
                Box<dyn pharos_agent_session::SessionAdapter>,
            > = std::collections::HashMap::new();
            let codex_home = std::env::var_os("PHAROS_CODEX_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| data_dir.join("codex-home"));
            if let Ok(a) =
                pharos_codex_adapter::CodexSessionAdapter::connect_stdio_isolated(&codex_home)
            {
                adapters.insert("codex".into(), Box::new(a));
            }
            if let Ok(a) = pharos_adapter_agy::AgySessionAdapter::connect() {
                adapters.insert("agy".into(), Box::new(a));
            }
            let dsh_home = std::env::var_os("PHAROS_DSH_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("dsh-home"));
            let dsh_workspace = std::env::var_os("PHAROS_DSH_WORKSPACE")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            if let Ok(a) =
                pharos_adapter_dsh::DshSessionAdapter::connect_isolated(&dsh_home, &dsh_workspace)
            {
                adapters.insert("dsh".into(), Box::new(a));
            }
            if let Ok(a) = pharos_adapter_cursor::CursorAcpSessionAdapter::connect() {
                adapters.insert("cursor-acp".into(), Box::new(a));
            }
            if std::env::var_os("PHAROS_ACP_COMMAND").is_some() {
                let adapter = connect_generic_acp().map_err(RealServiceError::Adapter)?;
                adapters.insert("acp".into(), Box::new(adapter));
            }
            for config in configured_acp_instances().map_err(RealServiceError::Adapter)? {
                let adapter = pharos_adapter_cursor::CursorAcpSessionAdapter::connect_generic(
                    &config.command,
                    config.args,
                )
                .map_err(|error| {
                    RealServiceError::Adapter(format!("ACP instance {}: {error}", config.id))
                })?;
                adapters.insert(format!("acp:{}", config.id), Box::new(adapter));
            }
            if let Ok(a) = crate::services::ClaudeCliAdapter::connect() {
                adapters.insert("claude".into(), Box::new(a));
            }
            if let Ok(a) = super::opencode_http_adapter::OpenCodeHttpAdapter::connect(&data_dir) {
                adapters.insert("opencode".into(), Box::new(a));
            }
            for id in configured_opencode_instances().map_err(RealServiceError::Adapter)? {
                let adapter = super::opencode_http_adapter::OpenCodeHttpAdapter::connect_instance(
                    &data_dir, &id,
                )
                .map_err(|error| RealServiceError::Adapter(error.to_string()))?;
                adapters.insert(format!("opencode:{id}"), Box::new(adapter));
            }
            if adapters.is_empty() {
                RealSessionService::unconfigured(goals, events.clone())
            } else {
                let default_provider = adapters
                    .keys()
                    .filter(|key| !key.starts_with("acp:"))
                    .min()
                    .cloned()
                    .or_else(|| adapters.keys().min().cloned())
                    .unwrap_or_else(|| "codex".into());
                let router = crate::services::multi_provider::MultiProviderAdapter::new(
                    adapters,
                    default_provider.clone(),
                )
                .with_lifecycle_store(lifecycle.clone());
                let supported = router.registered_providers();
                RealSessionService::with_live_adapter_on_host(
                    &local_device_id,
                    Box::new(router),
                    goals,
                    events.clone(),
                    "auto",
                )
                .with_supported_agents(supported)
            }
        }
    };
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
    let members: Arc<dyn MemberSettingsService> =
        Arc::new(FileMemberSettingsService::open_in(&data_dir)?);
    let attachments: Arc<dyn AttachmentService> =
        Arc::new(FileAttachmentService::open_in(&data_dir)?);

    let hosts = Arc::new(hosts.with_lifecycle_store(lifecycle));
    Ok(AppState::with_surfaces(
        threads,
        sessions,
        events,
        // `pharos-web`'s real_app_state replaces this with the durable file
        // approval store; the HTTP crate itself stays data-dir agnostic here.
        Arc::new(InMemoryApprovalService::new()),
        Arc::new(InMemoryQuestionService::new()),
        members,
        attachments,
        surfaces,
    )
    .with_hosts(hosts)
    .with_chat_store(store)
    .with_data_dir(data_dir))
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
        use crate::services::{MemberSettingsPatch, UploadedAttachment};

        let dir = tempfile::tempdir().unwrap();
        let options = RealOptions::new(dir.path());
        let channel_id;
        {
            let state = build_real_app_state(options.clone()).unwrap();
            let channel = pharos_chat::ChatService::create_channel(
                state.chat_store.as_ref().expect("chat store").as_ref(),
                "thread-1",
                &[],
                &["agent-1".into()],
                "fixture-channel",
            )
            .expect("Channel");
            channel_id = channel.channel_id;
            state
                .chat_store
                .as_ref()
                .unwrap()
                .bind_chat_member(
                    &pharos_chat::ConversationRef::channel(&channel_id),
                    "agent-1",
                    &pharos_chat::MemberSessionTarget {
                        host_id: "local".into(),
                        provider: "simulated".into(),
                        session_id: "session-1".into(),
                    },
                )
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
        assert!(dir.path().join("mesh/replica.sqlite3").is_file());
        assert!(dir.path().join("member-settings.json").is_file());
        assert!(dir.path().join("attachments").join("index.json").is_file());

        let reopened = build_real_app_state(options).unwrap();
        assert!(
            reopened
                .chat_store
                .as_ref()
                .unwrap()
                .chat_binding(
                    &pharos_chat::ConversationRef::channel(&channel_id),
                    "agent-1"
                )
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
