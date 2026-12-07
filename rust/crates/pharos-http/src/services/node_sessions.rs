//! Session/provider composition with explicitly supplied Node dependencies.
//! This does not construct a Node runtime or open a chat/mesh store.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pharos_goals::GoalsStore;
use pharos_session::{LifecycleStore, SurfaceHub};

use super::{EventBus, RealSessionService};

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

fn connect_generic_acp() -> Result<pharos_adapter_acp::AcpSessionAdapter, String> {
    let executable = std::env::var_os("PHAROS_ACP_COMMAND")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "PHAROS_ACP_COMMAND is required for the ACP adapter".to_owned())?;
    let args: Vec<String> = match std::env::var("PHAROS_ACP_ARGS") {
        Ok(value) => serde_json::from_str(&value)
            .map_err(|_| "PHAROS_ACP_ARGS must be a JSON array of strings".to_owned())?,
        Err(std::env::VarError::NotPresent) => Vec::new(),
        Err(_) => return Err("PHAROS_ACP_ARGS is not valid UTF-8".into()),
    };
    pharos_adapter_acp::AcpSessionAdapter::connect_generic(&PathBuf::from(executable), args)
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

/// A configured provider failed to initialize.
#[derive(Debug, thiserror::Error)]
pub enum NodeSessionError {
    #[error("owner device ID must be nonempty and contain no control characters")]
    InvalidOwner,
    #[error("session adapter: {0}")]
    Adapter(String),
}

// An explicit home is an independent Codex identity and session store. Never
// silently copy credentials or fall back to the user's home on authentication failure.
fn connect_node_codex(data_dir: &Path) -> Result<
    pharos_codex_adapter::CodexSessionAdapter,
    pharos_codex_adapter::AdapterError,
> {
    match std::env::var_os("PHAROS_CODEX_HOME") {
        Some(home) => {
            pharos_codex_adapter::CodexSessionAdapter::connect_stdio_isolated(Path::new(&home))
        }
        None => pharos_codex_adapter::CodexSessionAdapter::connect_stdio()
            .map(|adapter| adapter.guard_legacy_home(data_dir.join("codex-home"))),
    }
}

/// Compose Session services from caller-owned durable dependencies.
///
/// The caller owns identity resolution, storage setup, and any collaboration
/// migration. Legacy lifecycle stores include collaboration tables; callers may
/// instead supply the explicitly initialized Node-local stores. This constructor
/// itself does not establish a Node runtime or migrate existing data.
pub fn build_node_sessions(
    owner_device_id: &str,
    data_dir: &Path,
    events: EventBus,
    lifecycle: Arc<LifecycleStore>,
    goals: GoalsStore,
    surfaces: Arc<SurfaceHub>,
    adapter_choice: SessionAdapterChoice,
) -> Result<Arc<RealSessionService>, NodeSessionError> {
    if owner_device_id.trim().is_empty() || owner_device_id.chars().any(char::is_control) {
        return Err(NodeSessionError::InvalidOwner);
    }
    let real_sessions: RealSessionService = match adapter_choice {
        SessionAdapterChoice::None => RealSessionService::unconfigured(goals, events.clone()),
        SessionAdapterChoice::Codex => {
            let adapter = connect_node_codex(data_dir)
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            let adapters: std::collections::HashMap<String, Box<dyn pharos_agent_session::SessionAdapter>> =
                std::collections::HashMap::from([("codex".into(), Box::new(adapter) as Box<dyn pharos_agent_session::SessionAdapter>)]);
            let adapter = crate::services::multi_provider::MultiProviderAdapter::new(adapters, "codex")
                .with_lifecycle_store(lifecycle.clone());
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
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
                    .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "dsh",
            )
        }
        SessionAdapterChoice::CursorAcp => {
            // Bidirectional `agent acp`; vendor absence is a hard startup error.
            let adapter = pharos_adapter_cursor::CursorAcpSessionAdapter::connect()
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "cursor-acp",
            )
        }
        SessionAdapterChoice::Acp => {
            let adapter = connect_generic_acp().map_err(NodeSessionError::Adapter)?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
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
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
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
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "claude",
            )
        }
        SessionAdapterChoice::Agy => {
            // agy mirrors the S5a trait: forward it through the local shim.
            let adapter = pharos_adapter_agy::AgySessionAdapter::connect()
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "agy",
            )
        }
        SessionAdapterChoice::OpenCode => {
            let adapter = pharos_adapter_opencode::OpenCodeHttpAdapter::connect(&data_dir)
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
                Box::new(adapter),
                goals,
                events.clone(),
                "opencode",
            )
        }
        SessionAdapterChoice::OpenCodeAcp => {
            let executable = pharos_adapter_opencode::resolve_opencode_executable()
                .map_err(NodeSessionError::Adapter)?;
            // The shared engine keeps OpenCode's narrow workspace-mismatch
            // mapping behind the OpenCode kind; no Cursor type is involved.
            let adapter = pharos_adapter_acp::AcpSessionAdapter::connect_generic_for(
                &executable,
                vec!["acp".into()],
                pharos_protocol::AdapterKind::OpenCode,
            )
            .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
            RealSessionService::with_live_adapter_on_host(
                owner_device_id,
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
            if let Ok(a) = connect_node_codex(data_dir) {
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
                let adapter = connect_generic_acp().map_err(NodeSessionError::Adapter)?;
                adapters.insert("acp".into(), Box::new(adapter));
            }
            for config in configured_acp_instances().map_err(NodeSessionError::Adapter)? {
                let adapter =
                    pharos_adapter_acp::AcpSessionAdapter::connect_generic(
                        &config.command,
                        config.args,
                    )
                    .map_err(|error| {
                        NodeSessionError::Adapter(format!("ACP instance {}: {error}", config.id))
                    })?;
                adapters.insert(format!("acp:{}", config.id), Box::new(adapter));
            }
            if let Ok(a) = crate::services::ClaudeCliAdapter::connect() {
                adapters.insert("claude".into(), Box::new(a));
            }
            if let Ok(a) = pharos_adapter_opencode::OpenCodeHttpAdapter::connect(&data_dir) {
                adapters.insert("opencode".into(), Box::new(a));
            }
            for id in configured_opencode_instances().map_err(NodeSessionError::Adapter)? {
                let adapter = pharos_adapter_opencode::OpenCodeHttpAdapter::connect_instance(
                    &data_dir, &id,
                )
                .map_err(|error| NodeSessionError::Adapter(error.to_string()))?;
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
                    owner_device_id,
                    Box::new(router),
                    goals,
                    events.clone(),
                    "auto",
                )
                .with_supported_agents(supported)
            }
        }
    };
    Ok(Arc::new(
        real_sessions
            .with_lifecycle_store(lifecycle)
            .attach_surface_hub(surfaces),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{CreateChannelKanbanCardRequest, CreateSessionRequest, SessionService};
    use pharos_session::{SessionMetadataRecord, SurfaceStore};

    fn metadata() -> SessionMetadataRecord {
        SessionMetadataRecord {
            session_id: "durable-session".into(),
            host_id: "owner-1".into(),
            agent_type: "codex".into(),
            workspace_path: "/workspace".into(),
            native_id: None,
            mode: None,
            model: None,
            title: "Example".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[tokio::test]
    async fn standalone_none_uses_supplied_durable_stores_without_mesh() {
        let dir = tempfile::tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        lifecycle.upsert_session_metadata(&metadata()).unwrap();
        lifecycle
            .enqueue_session_prompt("durable-session", "saved prompt")
            .unwrap();
        let goals = pharos_goals::open_goals_db(&dir.path().join("goals")).unwrap();
        let surfaces = Arc::new(SurfaceHub::with_store(
            SurfaceStore::open(dir.path()).unwrap(),
        ));
        let service = build_node_sessions(
            "owner-1",
            dir.path(),
            EventBus::new(8),
            lifecycle.clone(),
            goals,
            surfaces,
            SessionAdapterChoice::None,
        )
        .unwrap();
        let items = service
            .list_session_queue("durable-session")
            .await
            .unwrap()
            .items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "saved prompt");
        let error = service
            .create_session(CreateSessionRequest {
                workspace_path: "/workspace".into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, pharos_api::PharosApiError::OperationFailed { message } if message.contains("--session-adapter"))
        );
        assert!(!dir.path().join("mesh/replica.sqlite3").exists());
        assert!(!dir.path().join("mesh/node-identity.json").exists());
        let entries: Vec<_> = std::fs::read_dir(dir.path().join("mesh"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        println!("mesh entries: {entries:?}");
        let db =
            rusqlite::Connection::open(LifecycleStore::default_path_under(dir.path())).unwrap();
        let mut query = db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let tables: Vec<String> = query
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        println!("lifecycle tables: {tables:?}");
        assert!(tables.iter().any(|name| name == "channel_kanban_cards"));
        drop(query);
        drop(db);
        drop(service);
        drop(lifecycle);
        let reopened = LifecycleStore::open_under_data_dir(dir.path()).unwrap();
        assert_eq!(
            reopened.list_session_queue("durable-session").unwrap()[0].text,
            "saved prompt"
        );
    }

    #[tokio::test]
    async fn node_local_stores_work_with_session_constructor() {
        let dir = tempfile::tempdir().unwrap();
        let lifecycle_path = dir.path().join("node/lifecycle.sqlite3");
        let goals_path = dir.path().join("node/goals.sqlite3");
        let lifecycle = Arc::new(LifecycleStore::open_node_path(&lifecycle_path).unwrap());
        lifecycle.upsert_session_metadata(&metadata()).unwrap();
        lifecycle
            .enqueue_session_prompt("durable-session", "node prompt")
            .unwrap();
        let goals = pharos_goals::GoalsStore::open_node_path(&goals_path).unwrap();
        goals
            .set_goal("durable-session", "node goal", "active")
            .unwrap();
        let surfaces = Arc::new(SurfaceHub::with_store(
            SurfaceStore::open(dir.path()).unwrap(),
        ));
        let service = build_node_sessions(
            "owner-1",
            dir.path(),
            EventBus::new(8),
            lifecycle,
            goals,
            surfaces,
            SessionAdapterChoice::None,
        )
        .unwrap();
        assert_eq!(
            service
                .list_session_queue("durable-session")
                .await
                .unwrap()
                .items[0]
                .text,
            "node prompt"
        );
        drop(service);
        assert_eq!(
            pharos_goals::GoalsStore::open_node_path(&goals_path)
                .unwrap()
                .progress("durable-session")
                .unwrap()
                .goal
                .unwrap()
                .objective,
            "node goal"
        );
        assert!(!dir.path().join("mesh/replica.sqlite3").exists());
        assert!(!dir.path().join("mesh/node-identity.json").exists());
    }

    #[tokio::test]
    async fn combined_shares_session_and_kanban_durable_store() {
        let dir = tempfile::tempdir().unwrap();
        let state =
            crate::services::build_real_app_state(crate::services::RealOptions::new(dir.path()))
                .unwrap();
        let native: Arc<dyn SessionService> = state.native_sessions.as_ref().unwrap().clone();
        assert!(Arc::ptr_eq(&state.sessions, &native));
        let lifecycle = LifecycleStore::open_under_data_dir(dir.path()).unwrap();
        lifecycle.upsert_session_metadata(&metadata()).unwrap();
        lifecycle
            .enqueue_session_prompt("durable-session", "combined prompt")
            .unwrap();
        let card = state
            .channel_kanban()
            .unwrap()
            .create_channel_kanban_card(
                "channel-1",
                CreateChannelKanbanCardRequest {
                    title: "Work".into(),
                    status: None,
                    assignee_member_id: None,
                    session_id: Some("durable-session".into()),
                    blocker_reason: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(card.session_id.as_deref(), Some("durable-session"));
        assert_eq!(
            state
                .sessions
                .list_session_queue("durable-session")
                .await
                .unwrap()
                .items[0]
                .text,
            "combined prompt"
        );
        assert_eq!(
            lifecycle
                .list_channel_kanban_cards("channel-1")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn invalid_owner_is_rejected_before_provider_start() {
        for owner in ["", "  ", "node\nother"] {
            let dir = tempfile::tempdir().unwrap();
            let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
            let goals = pharos_goals::open_goals_db(&dir.path().join("goals")).unwrap();
            let surfaces = Arc::new(SurfaceHub::with_store(
                SurfaceStore::open(dir.path()).unwrap(),
            ));
            assert!(matches!(
                build_node_sessions(
                    owner,
                    dir.path(),
                    EventBus::new(8),
                    lifecycle,
                    goals,
                    surfaces,
                    SessionAdapterChoice::None
                ),
                Err(NodeSessionError::InvalidOwner)
            ));
        }
    }

    #[test]
    fn invalid_live_acp_configuration_fails_build() {
        const CHILD: &str = "PHAROS_NODE_COMPOSITION_ACP_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "services::node_sessions::tests::invalid_live_acp_configuration_fails_build",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env_remove("PHAROS_ACP_COMMAND")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "child failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let goals = pharos_goals::open_goals_db(&dir.path().join("goals")).unwrap();
        let surfaces = Arc::new(SurfaceHub::with_store(
            SurfaceStore::open(dir.path()).unwrap(),
        ));
        let result = build_node_sessions(
            "owner-1",
            dir.path(),
            EventBus::new(8),
            lifecycle,
            goals,
            surfaces,
            SessionAdapterChoice::Acp,
        );
        assert!(
            matches!(result, Err(NodeSessionError::Adapter(message)) if message.contains("PHAROS_ACP_COMMAND is required"))
        );
    }
}
