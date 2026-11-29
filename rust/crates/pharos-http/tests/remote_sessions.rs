//! HTTP acceptance for cross-host (remote) sessions mixed with local sessions.
//!
//! Composes the frozen [`pharos_http::router::api_router`] over
//! [`RemoteSessionMergedService`]: one local fake service plus fake
//! [`RemoteSessionSource`]s standing in for mesh peers (no iroh transport is
//! started here; the wire mapping is covered by `pharos-session` unit tests).
//!
//! Honesty assertions:
//! - unreachable remote hosts make the merged session list fail with
//!   `502 backendUnreachable`, never an empty `200`;
//! - remote sessions are prefixed `peer:<host>:<session>` end to end;
//! - unknown remote hosts are `404 sessionNotFound`;
//! - remote progress is an explicit `502 operationFailed`, never fabricated.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use pharos_api::{
    CanonicalTurn, PharosApiError, ResolveApprovalRequest, SendSessionMessageRequest,
    SessionActivityStatus, SessionSummary, SteerSessionRequest, TurnStatus,
};
use pharos_http::services::{
    EventBus, FakeSessionService, RemoteSessionMergedService, SessionService, SqliteChatStore,
};
use pharos_http::{AppState, api_router};
use pharos_session::remote::RemoteSessionSource;
use serde_json::{Value, json};
use tower::ServiceExt;

const REMOTE_HOST: &str = "host-b";
const REMOTE_SESSION: &str = "remote-sess-1";
const PREFIXED_REMOTE_SESSION: &str = "peer:host-b:remote-sess-1";

/// In-memory stand-in for one mesh peer. Deliberately stores and returns the
/// host's own **unprefixed** ids so the merged service proves it namespaces.
struct FakeRemoteHost {
    host: String,
    sessions: HashMap<String, SessionSummary>,
    history: HashMap<String, Vec<CanonicalTurn>>,
    list_error: Option<PharosApiError>,
    supports_control: bool,
}

impl FakeRemoteHost {
    fn new(host: &str) -> Self {
        let summary = SessionSummary {
            session_id: REMOTE_SESSION.into(),
            machine_id: host.into(),
            agent_type: "codex".into(),
            workspace_path: "/tmp/remote-ws".into(),
            title: "Remote Session".into(),
            status: SessionActivityStatus::Working,
            latest_message_preview: Some("remote preview".into()),
            updated_at: "2026-11-11T00:00:00Z".into(),
            avatar_seed: "remote-seed".into(),
            archived: false,
            archived_at: None,
            inventory_stale: None,
            connection_route: Some("mesh".into()),
            provenance: None,
            native_id: None,
            resume_command: None,
            model: None,
            tokens_used: None,
        };
        let mut sessions = HashMap::new();
        sessions.insert(REMOTE_SESSION.to_string(), summary);
        let mut history = HashMap::new();
        history.insert(
            REMOTE_SESSION.to_string(),
            vec![CanonicalTurn {
                turn_id: "remote-turn-1".into(),
                session_id: REMOTE_SESSION.into(),
                turn_number: 1,
                status: TurnStatus::Completed,
                created_at: "2026-11-11T00:00:00Z".into(),
                completed_at: Some("2026-11-11T00:00:01Z".into()),
                assistant_text: vec!["remote hello".into()],
                parts: Vec::new(),
            }],
        );
        Self {
            supports_control: false,
            host: host.into(),
            sessions,
            history,
            list_error: None,
        }
    }

    fn with_list_error(mut self, error: PharosApiError) -> Self {
        self.list_error = Some(error);
        self
    }

    fn session(&self, session_id: &str) -> Result<SessionSummary, PharosApiError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| PharosApiError::SessionNotFound {
                id: session_id.to_string(),
            })
    }
}

#[async_trait]
impl RemoteSessionSource for FakeRemoteHost {
    async fn session_config(
        &self,
        session_id: &str,
    ) -> Result<pharos_protocol::session_config::SessionConfigView, PharosApiError> {
        if !self.supports_control {
            return Err(PharosApiError::OperationFailed {
                message: "unsupported operation `config`: fixture has no control contract".into(),
            });
        }
        self.session(session_id)?;
        let mut view = pharos_protocol::session_config::SessionConfigView::unsupported(session_id);
        view.capabilities.revive = true;
        view.capabilities.stop = true;
        Ok(view)
    }
    async fn stop_session(
        &self,
        session_id: &str,
    ) -> Result<pharos_protocol::session_config::SessionControlResponse, PharosApiError> {
        self.session_config(session_id).await?;
        Ok(pharos_protocol::session_config::SessionControlResponse {
            ok: true,
            session_id: session_id.into(),
            status: "stopped".into(),
        })
    }
    async fn revive_session(
        &self,
        session_id: &str,
    ) -> Result<pharos_protocol::session_config::SessionControlResponse, PharosApiError> {
        self.session_config(session_id).await?;
        Ok(pharos_protocol::session_config::SessionControlResponse {
            ok: true,
            session_id: session_id.into(),
            status: "idle".into(),
        })
    }
    fn host_device_id(&self) -> &str {
        &self.host
    }

    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, PharosApiError> {
        if let Some(error) = &self.list_error {
            return Err(error.clone());
        }
        Ok(self.sessions.values().cloned().collect())
    }

    async fn get_session(&self, session_id: &str) -> Result<SessionSummary, PharosApiError> {
        self.session(session_id)
    }

    async fn list_history(&self, session_id: &str) -> Result<Vec<CanonicalTurn>, PharosApiError> {
        self.session(session_id)?;
        Ok(self.history.get(session_id).cloned().unwrap_or_default())
    }

    async fn send_message(
        &self,
        session_id: &str,
        request: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError> {
        self.session(session_id)?;
        Ok(CanonicalTurn {
            turn_id: "remote-turn-2".into(),
            session_id: session_id.to_string(),
            turn_number: 2,
            status: TurnStatus::Completed,
            created_at: "2026-11-11T00:00:02Z".into(),
            completed_at: None,
            assistant_text: vec![format!("remote echo: {}", request.text)],
            parts: Vec::new(),
        })
    }

    async fn steer(
        &self,
        session_id: &str,
        _request: SteerSessionRequest,
    ) -> Result<(), PharosApiError> {
        self.session(session_id)?;
        Ok(())
    }

    async fn resolve_approval(
        &self,
        session_id: &str,
        _request: ResolveApprovalRequest,
    ) -> Result<(), PharosApiError> {
        self.session(session_id)?;
        Ok(())
    }
}

fn app_with(remotes: Vec<Arc<dyn RemoteSessionSource>>) -> Router {
    let events = EventBus::new(32);
    let threads = Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store"));
    let local: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
    let sessions = Arc::new(RemoteSessionMergedService::new(local, remotes).unwrap());
    api_router(AppState::new(threads, sessions, events))
}

fn app_with_remote(remote: FakeRemoteHost) -> Router {
    app_with(vec![Arc::new(remote)])
}

fn machine_app(remotes: Vec<Arc<dyn RemoteSessionSource>>, root: &std::path::Path) -> Router {
    let events = EventBus::new(32);
    let local: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
    let hosts = Arc::new(pharos_http::hosts::HostRegistry::with_local_host());
    hosts.set_discovery_root(root);
    let mut owner = hosts.get_host("local").unwrap();
    owner.hostname = Some("fake-host".into());
    hosts.upsert_host(owner.clone());
    for remote in &remotes {
        let mut peer = owner.clone();
        peer.host_id = remote.host_device_id().into();
        peer.is_this_host = false;
        peer.hostname = None;
        hosts.upsert_host(peer);
    }
    api_router(
        AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(RemoteSessionMergedService::new(local, remotes).unwrap()),
            events,
        )
        .with_hosts(hosts),
    )
}

#[tokio::test]
async fn owner_scoped_machine_reads_never_contact_an_unrelated_offline_peer() {
    let root = tempfile::tempdir().unwrap();
    let app = machine_app(
        vec![
            Arc::new(FakeRemoteHost::new("good")),
            Arc::new(FakeRemoteHost::new("offline").with_list_error(
                PharosApiError::BackendUnreachable {
                    backend: "offline".into(),
                    reason: "offline fixture".into(),
                },
            )),
        ],
        root.path(),
    );
    for owner in ["local", "good"] {
        let (status, body) = get(&app, &format!("/api/v1/machines/{owner}/sessions")).await;
        assert_eq!(status, StatusCode::OK, "{owner}: {body}");
        let rows = body["sessions"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["machineId"], owner);
    }
    let (status, body) = get(&app, "/api/v1/machines/offline/sessions").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["backend"], "offline");
    let (status, _) = get(&app, "/api/v1/sessions").await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "all-host inventory still reports its failed peer"
    );
}

#[tokio::test]
async fn owner_scoped_machine_read_assigns_the_selected_source_as_owner() {
    let root = tempfile::tempdir().unwrap();
    let mut remote = FakeRemoteHost::new("good");
    remote.sessions.get_mut(REMOTE_SESSION).unwrap().machine_id = "local".into();
    let app = machine_app(vec![Arc::new(remote)], root.path());
    let (status, body) = get(&app, "/api/v1/machines/good/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["machineId"], "good");
    assert_eq!(rows[0]["sessionId"], "peer:good:remote-sess-1");
}

#[tokio::test]
async fn owner_scoped_machine_read_rejects_another_peers_session_namespace() {
    let root = tempfile::tempdir().unwrap();
    let mut remote = FakeRemoteHost::new("good");
    remote.sessions.get_mut(REMOTE_SESSION).unwrap().session_id = "peer:other:secret".into();
    let app = machine_app(vec![Arc::new(remote)], root.path());
    let (status, body) = get(&app, "/api/v1/machines/good/sessions").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["backend"], "good");
    assert!(body.get("sessions").is_none());
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

async fn post_json(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn sessions_list_merges_local_and_prefixed_remote_sessions() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(&app, "/api/v1/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let list = body.as_array().expect("session list");
    let ids: Vec<&str> = list
        .iter()
        .map(|session| session["sessionId"].as_str().expect("sessionId"))
        .collect();
    assert!(
        ids.contains(&"fake-session-1"),
        "local session missing: {ids:?}"
    );
    assert!(
        ids.contains(&PREFIXED_REMOTE_SESSION),
        "remote session must be peer:-prefixed: {ids:?}"
    );

    let remote = list
        .iter()
        .find(|session| session["sessionId"] == PREFIXED_REMOTE_SESSION)
        .expect("remote entry");
    assert_eq!(remote["machineId"], REMOTE_HOST);
    assert_eq!(remote["connectionRoute"], "mesh");
    assert_eq!(remote["agentType"], "codex");
}

#[tokio::test]
async fn remote_history_returns_prefixed_remote_turns() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(
        &app,
        &format!("/api/v1/sessions/{PREFIXED_REMOTE_SESSION}/history"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let turns = body.as_array().expect("history array");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["turnId"], "remote-turn-1");
    assert_eq!(turns[0]["sessionId"], PREFIXED_REMOTE_SESSION);
    assert_eq!(turns[0]["status"], "completed");
    assert_eq!(turns[0]["assistantText"][0], "remote hello");
}

#[tokio::test]
async fn post_message_to_remote_session_returns_turn() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, turn) = post_json(
        &app,
        &format!("/api/v1/sessions/{PREFIXED_REMOTE_SESSION}/messages"),
        json!({ "text": "hello remote" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(turn["turnId"], "remote-turn-2");
    assert_eq!(turn["sessionId"], PREFIXED_REMOTE_SESSION);
    assert_eq!(turn["status"], "completed");
    assert_eq!(turn["assistantText"][0], "remote echo: hello remote");
}

#[tokio::test]
async fn remote_get_session_works_through_prefixed_id() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(&app, &format!("/api/v1/sessions/{PREFIXED_REMOTE_SESSION}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sessionId"], PREFIXED_REMOTE_SESSION);
    assert_eq!(body["title"], "Remote Session");
}

#[tokio::test]
async fn unreachable_remote_fails_list_with_backend_unreachable() {
    let remote =
        FakeRemoteHost::new(REMOTE_HOST).with_list_error(PharosApiError::BackendUnreachable {
            backend: REMOTE_HOST.into(),
            reason: "peer offline".into(),
        });
    let app = app_with_remote(remote);
    let (status, body) = get(&app, "/api/v1/sessions").await;
    // An unreachable host must fail loudly, not silently vanish from the list.
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "backendUnreachable");
    assert_eq!(body["error"]["backend"], REMOTE_HOST);
    assert_eq!(body["error"]["reason"], "peer offline");
    assert_eq!(body["contractsVersion"], pharos_api::CONTRACTS_VERSION);
}

#[tokio::test]
async fn unreachable_remote_fails_inventory_too() {
    let remote =
        FakeRemoteHost::new(REMOTE_HOST).with_list_error(PharosApiError::BackendUnreachable {
            backend: REMOTE_HOST.into(),
            reason: "peer offline".into(),
        });
    let app = app_with_remote(remote);
    let (status, body) = get(&app, "/api/v1/inventory/sessions").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "backendUnreachable");
}

#[tokio::test]
async fn inventory_merges_remote_sessions_with_local_status() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(&app, "/api/v1/inventory/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = body["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .map(|session| session["sessionId"].as_str().expect("sessionId"))
        .collect();
    assert!(ids.contains(&"fake-session-1"), "{ids:?}");
    assert!(ids.contains(&PREFIXED_REMOTE_SESSION), "{ids:?}");
    // Inventory status stays local: remote hosts report their own agents.
    assert_eq!(body["status"]["supportedAgents"][0], "fake");
}

#[tokio::test]
async fn unknown_remote_host_is_not_found() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(&app, "/api/v1/sessions/peer:nope:s1").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "sessionNotFound");
    assert_eq!(body["error"]["id"], "peer:nope:s1");

    let (status, body) = get(&app, "/api/v1/sessions/peer:nope:s1/history").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "sessionNotFound");
}

#[tokio::test]
async fn remote_progress_is_explicitly_unavailable() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(
        &app,
        &format!("/api/v1/sessions/{PREFIXED_REMOTE_SESSION}/progress"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "operationFailed");
    assert_eq!(
        body["error"]["message"],
        "remote session progress is not available"
    );
}

#[tokio::test]
async fn local_sessions_still_route_locally_when_remotes_are_configured() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, body) = get(&app, "/api/v1/sessions/fake-session-1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sessionId"], "fake-session-1");
    assert_eq!(body["machineId"], "fake-host");

    let (status, body) = get(&app, "/api/v1/sessions/fake-session-1/progress").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["todos"].as_array().is_some());
}

#[tokio::test]
async fn paired_composition_preserves_local_controls_and_refuses_remote_fallback() {
    let app = app_with_remote(FakeRemoteHost::new(REMOTE_HOST));
    let (status, config) = get(&app, "/api/v1/sessions/fake-session-1/config").await;
    assert_eq!(status, StatusCode::OK, "{config}");
    assert_eq!(config["sessionId"], "fake-session-1");
    for (action, expected) in [("stop", "stopped"), ("revive", "idle")] {
        let (status, response) = post_json(
            &app,
            &format!("/api/v1/sessions/fake-session-1/{action}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["status"], expected);
        assert_eq!(response["sessionId"], "fake-session-1");
    }
    // Same local ID exists, but the requested peer owns a different namespace.
    // No remote config/control contract exists yet, so it must not touch local.
    let remote = format!("/api/v1/sessions/peer:{REMOTE_HOST}:fake-session-1");
    let (status, config) = get(&app, &format!("{remote}/config")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(config["error"]["code"], "unsupportedOperation");
    for action in ["stop", "revive"] {
        let (status, response) = post_json(&app, &format!("{remote}/{action}"), json!({})).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(response["error"]["code"], "unsupportedOperation");
    }
    let (_, local) = get(&app, "/api/v1/sessions/fake-session-1").await;
    assert_eq!(local["status"], "idle");
}

#[tokio::test]
async fn remote_typed_config_and_controls_preserve_the_owning_session_identity() {
    let mut source = FakeRemoteHost::new(REMOTE_HOST);
    source.supports_control = true;
    let app = app_with_remote(source);
    let (_, before_local) = get(&app, "/api/v1/sessions/fake-session-1").await;
    let path = format!("/api/v1/sessions/{PREFIXED_REMOTE_SESSION}");
    let (status, view) = get(&app, &format!("{path}/config")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "remote typed config must reach the owning source: {view}"
    );
    assert_eq!(view["sessionId"], PREFIXED_REMOTE_SESSION);
    assert_eq!(view["capabilities"]["revive"], true);
    for (action, expected) in [("stop", "stopped"), ("revive", "idle")] {
        let (status, result) = post_json(&app, &format!("{path}/{action}"), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["sessionId"], PREFIXED_REMOTE_SESSION);
        assert_eq!(result["status"], expected);
    }
    let (_, local) = get(&app, "/api/v1/sessions/fake-session-1").await;
    assert_eq!(local, before_local);
}

#[tokio::test]
async fn two_remote_hosts_are_both_listed_with_their_own_prefix() {
    let app = app_with(vec![
        Arc::new(FakeRemoteHost::new("host-b")),
        Arc::new(FakeRemoteHost::new("host-c")),
    ]);
    let (status, body) = get(&app, "/api/v1/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = body
        .as_array()
        .expect("sessions")
        .iter()
        .map(|session| session["sessionId"].as_str().expect("sessionId"))
        .collect();
    assert!(ids.contains(&"peer:host-b:remote-sess-1"), "{ids:?}");
    assert!(ids.contains(&"peer:host-c:remote-sess-1"), "{ids:?}");
}

#[tokio::test]
async fn session_enrollment_associates_host_qualified_projects_additively() {
    use pharos_chat::ChatService;
    let root = tempfile::tempdir().unwrap();
    let mut state =
        pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let local = Arc::new(FakeSessionService::new(state.events.clone()));
    let local_summary = local.list_sessions().await.unwrap()[0].clone();
    let mut remote = FakeRemoteHost::new(REMOTE_HOST);
    remote
        .sessions
        .get_mut(REMOTE_SESSION)
        .unwrap()
        .workspace_path = local_summary.workspace_path.clone();
    state.sessions =
        Arc::new(RemoteSessionMergedService::new(local.clone(), vec![Arc::new(remote)]).unwrap());
    let fixture_db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    fixture_db
        .execute(
            "INSERT INTO projects VALUES('manual-project','Manual repository','',?1)",
            [r#"{"repositoryUrl":"https://github.com/pai/manual"}"#],
        )
        .unwrap();
    let channel = store
        .create_channel(
            "Resources",
            &["manual-project".into()],
            &["child-agent".into()],
            "resources",
        )
        .unwrap();
    let app = api_router(state);
    let prefix = format!("/api/v1/channels/{}", channel.channel_id);
    let (status, _) = post_json(
        &app,
        &format!("{prefix}/members/local-agent/join"),
        json!({"sessionId":local_summary.session_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let local_ids = store.get_channel(&channel.channel_id).unwrap().project_ids;
    assert_eq!(local_ids.len(), 2);
    assert!(local_ids.contains(&"manual-project".into()));
    let (status, thread) = post_json(
        &app,
        &format!("{prefix}/threads"),
        json!({"title":"Child resources","idempotencyKey":"child"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let thread_id = thread["threadId"].as_str().unwrap();
    let child_prefix = format!("{prefix}/threads/{thread_id}");
    let (status, joined) = post_json(
        &app,
        &format!("{child_prefix}/members/child-agent/join"),
        json!({"sessionId":PREFIXED_REMOTE_SESSION}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(joined["projectAssociation"], "linked");
    let child_scope = pharos_api::ConversationRef::thread(&channel.channel_id, thread_id);
    let child_links = store.get_thread(&child_scope).unwrap().project_ids;
    assert_eq!(child_links.len(), 3);
    assert!(child_links.contains(&"manual-project".into()));
    assert_eq!(
        store.get_channel(&channel.channel_id).unwrap().project_ids,
        local_ids
    );
    let (status, _) = post_json(
        &app,
        &format!("{prefix}/members/remote-agent/join"),
        json!({"sessionId":PREFIXED_REMOTE_SESSION}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let all = store.get_channel(&channel.channel_id).unwrap().project_ids;
    assert_eq!(all.len(), 3);
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    let locations:Vec<(String,String,String)>=db.prepare("SELECT host_device_id,project_id,checkout_path FROM project_checkouts ORDER BY host_device_id").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<Result<_,_>>().unwrap();
    assert_eq!(locations.len(), 2);
    assert_eq!(locations[0].2, locations[1].2);
    assert_ne!(locations[0].0, locations[1].0);
    assert_ne!(locations[0].1, locations[1].1);
    let retry = post_json(
        &app,
        &format!("{prefix}/members/remote-agent/join"),
        json!({"sessionId":PREFIXED_REMOTE_SESSION}),
    )
    .await;
    assert_eq!(retry.0, StatusCode::CONFLICT);
    assert_eq!(
        db.query_row("SELECT count(*) FROM project_checkouts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        post_json(
            &app,
            &format!("{prefix}/members/remote-agent/leave"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        store.get_channel(&channel.channel_id).unwrap().project_ids,
        all
    );
    assert_eq!(
        post_json(
            &app,
            &format!("{child_prefix}/members/child-agent/leave"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        store.get_thread(&child_scope).unwrap().project_ids,
        child_links
    );
    let (_, projects) = get(&app, "/api/v1/projects").await;
    let projects = projects.as_array().unwrap();
    assert_eq!(projects.len(), 3);
    assert!(
        projects
            .iter()
            .any(|p| p["locations"][0]["hostId"] == REMOTE_HOST)
    );
}

#[tokio::test]
async fn enrollment_without_authoritative_workspace_does_not_guess_a_project() {
    use pharos_chat::ChatService;
    let root = tempfile::tempdir().unwrap();
    let mut state =
        pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path())).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let local = Arc::new(FakeSessionService::new(state.events.clone()));
    let mut remote = FakeRemoteHost::new(REMOTE_HOST);
    remote
        .sessions
        .get_mut(REMOTE_SESSION)
        .unwrap()
        .workspace_path
        .clear();
    state.sessions =
        Arc::new(RemoteSessionMergedService::new(local, vec![Arc::new(remote)]).unwrap());
    let channel = store
        .create_channel("Unknown workspace", &[], &[], "c")
        .unwrap();
    let app = api_router(state);
    let prefix = format!("/api/v1/channels/{}", channel.channel_id);
    for (member, body) in [
        ("unbound", json!({})),
        ("no-cwd", json!({"sessionId":PREFIXED_REMOTE_SESSION})),
    ] {
        let (status, joined) =
            post_json(&app, &format!("{prefix}/members/{member}/join"), body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(joined["projectAssociation"], "unknown");
        assert!(joined["associatedProjectId"].is_null());
    }
    assert!(
        store
            .get_channel(&channel.channel_id)
            .unwrap()
            .project_ids
            .is_empty()
    );
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(root.path())).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM project_checkouts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let (status, _) = post_json(
        &app,
        &format!("{prefix}/members/missing/join"),
        json!({"sessionId":"peer:host-b:missing"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        !store
            .get_channel(&channel.channel_id)
            .unwrap()
            .member_ids
            .contains(&"missing".into())
    );
}
