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
    SessionAdapterChoice, SessionService, StoreError, import_legacy_bindings,
};
use crate::state::AppState;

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
    let real_sessions = super::node_sessions::build_node_sessions(
        &local_device_id,
        &data_dir,
        events.clone(),
        lifecycle.clone(),
        goals,
        surfaces.clone(),
        options.session_adapter,
    )
    .map_err(|error| match error {
        super::node_sessions::NodeSessionError::InvalidOwner => {
            RealServiceError::DataDir("invalid owner device ID".into())
        }
        super::node_sessions::NodeSessionError::Adapter(message) => {
            RealServiceError::Adapter(message)
        }
    })?;
    let sessions: Arc<dyn SessionService> = real_sessions.clone();

    // File-backed web-endpoint stores under the same Host data dir. Opening a
    // corrupt store is a hard error (never a silent reset).
    let members: Arc<dyn MemberSettingsService> =
        Arc::new(FileMemberSettingsService::open_in(&data_dir)?);
    let attachments: Arc<dyn AttachmentService> =
        Arc::new(FileAttachmentService::open_in(&data_dir)?);

    let kanban = Arc::new(super::LifecycleChannelKanbanService::new(lifecycle.clone()));
    let hosts = Arc::new(hosts.with_lifecycle_store(lifecycle));
    let agent_status =
        crate::agent_status::AgentStatusGate::open(&data_dir.join("agent-status.sqlite3"))
            .map_err(|error| {
                RealServiceError::DataDir(format!("open agent status outbox: {error}"))
            })?;
    let mut state = AppState::with_surfaces(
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
    .with_channel_kanban(kanban)
    .with_chat_store(store)
    .with_data_dir(data_dir);
    state.native_sessions = Some(real_sessions);
    state.agent_status = agent_status;
    Ok(state)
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
