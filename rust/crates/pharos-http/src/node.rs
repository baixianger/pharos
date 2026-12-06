//! Node-local composition. The caller supplies a previously resolved identity.
//!
//! This creates no collaboration store and provides no network authentication.
//! Hosts exposing its router must enforce authentication and authorization.
use std::{path::PathBuf, sync::Arc};

use crate::{
    hosts::HostRegistry,
    services::{
        EventBus, FileAttachmentService, NativeApprovalService, NativeQuestionService,
        SessionAdapterChoice, SessionService, build_node_sessions,
    },
    state::{NodeState, SessionDispatchLocks},
};
use pharos_session::{LifecycleStore, SurfaceHub, SurfaceStore};

#[derive(Debug, Clone)]
pub struct NodeOptions {
    /// Trusted private Node data root, separate from the legacy combined root.
    pub data_dir: PathBuf,
    pub identity: pharos_mesh::MeshNodeIdentity,
    pub session_adapter: SessionAdapterChoice,
}

/// Build real Node services without opening the legacy mesh or chat database.
/// This does not recover in-flight operations, acquire a machine lease, or
/// validate that the supplied identity is authorized for any remote connection.
pub fn build_node_state(options: NodeOptions) -> Result<NodeState, String> {
    let dir = &options.data_dir;
    let lifecycle = Arc::new(
        LifecycleStore::open_node_path(&dir.join("lifecycle.sqlite3"))
            .map_err(|e| format!("Node lifecycle: {e}"))?,
    );
    let goals = pharos_goals::GoalsStore::open_node_path(&dir.join("goals.sqlite3"))
        .map_err(|e| format!("Node goals: {e}"))?;
    let events = EventBus::new(256);
    let surfaces = Arc::new(SurfaceHub::with_store(
        SurfaceStore::open(dir).map_err(|e| format!("Node surfaces: {e}"))?,
    ));
    let real = build_node_sessions(
        &options.identity.device_id,
        dir,
        events.clone(),
        lifecycle.clone(),
        goals,
        surfaces.clone(),
        options.session_adapter,
    )
    .map_err(|e| format!("Node sessions: {e}"))?;
    real.enable_client_update_admission();
    let sessions: Arc<dyn SessionService> = real.clone();
    let hosts = Arc::new(
        HostRegistry::for_node(&options.identity, lifecycle)
            .and_then(|hosts| hosts.with_native_readers(dir))
            .map_err(|e| format!("Node host: {e:?}"))?,
    );
    Ok(NodeState {
        runtime_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        native_sessions: Some(real),
        sessions,
        events,
        approvals: Arc::new(
            NativeApprovalService::open(&dir.join("pending-approvals.json"))
                .map_err(|e| format!("Node approvals: {e}"))?,
        ),
        questions: Arc::new(
            NativeQuestionService::open(&dir.join("pending-questions.json"))
                .map_err(|e| format!("Node questions: {e}"))?,
        ),
        attachments: Arc::new(
            FileAttachmentService::open_in(dir).map_err(|e| format!("Node attachments: {e}"))?,
        ),
        surfaces,
        hosts,
        session_dispatch_locks: SessionDispatchLocks::default(),
        agent_status: crate::agent_status::AgentStatusGate::open(&dir.join("agent-status.sqlite3"))
            .map_err(|error| format!("Node agent status: {error}"))?,
    })
}

/// Construct the existing owner-control bridge over this Node's actual
/// Session service and lifecycle store. Transport and authorization are owned
/// by the caller; constructing this handler opens no listener.
pub fn node_session_owner_handler(
    state: &NodeState,
) -> Result<Arc<dyn pharos_mesh::HostSessionHandler>, String> {
    tokio::runtime::Handle::try_current()
        .map_err(|_| "Node owner handler requires Tokio".to_string())?;
    let owner = state
        .hosts
        .get_host(crate::hosts::LOCAL_HOST_ID)
        .map_err(|e| format!("Node owner: {e:?}"))?;
    Ok(Arc::new(crate::session_mesh::SessionOwnerHandler::new(
        owner,
        state.sessions.clone(),
        state.hosts.lifecycle().clone(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use pharos_agent_session::{
        AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
        StartedSession, StartedTurn, TurnOutcome, TurnStatus,
    };
    use pharos_api::AdapterManifest;
    use pharos_protocol::AdapterKind;
    use std::time::Duration;
    use tower::ServiceExt;

    // This adapter is a deterministic provider fixture; no external provider runs.
    struct FixtureAdapter {
        replies: Arc<std::sync::atomic::AtomicUsize>,
        sends: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl SessionAdapter for FixtureAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Codex
        }
        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: "fixture".into(),
                kind: AdapterKind::Codex,
                capabilities: vec!["session.list".into()],
            }
        }
        fn start_session(
            &mut self,
            _: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: "fixture-session".into(),
                vendor_thread_id: "fixture-native".into(),
            })
        }
        fn send_prompt(
            &mut self,
            session_id: &str,
            _: &str,
            _: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            self.sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(StartedTurn {
                session_id: session_id.into(),
                turn_id: "fixture-turn".into(),
            })
        }
        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.into(),
                turn_id: Some("fixture-turn".into()),
                turn_status: Some(TurnStatus::Interrupted),
            })
        }
        fn wait_turn(
            &mut self,
            _: &str,
            turn_id: &str,
            _: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn_id.into(),
                status: TurnStatus::Completed,
                raw_status: "completed".into(),
                assistant_text: "fixture response".into(),
                vendor_error: None,
                parts: Vec::new(),
            })
        }
        fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(vec![])
        }
        fn respond_native_question(
            &mut self,
            _: &pharos_api::NativeQuestionRequest,
            _: serde_json::Value,
        ) -> Result<(), AdapterError> {
            self.replies
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn close(&mut self) {}
    }
    fn identity() -> pharos_mesh::MeshNodeIdentity {
        pharos_mesh::MeshNodeIdentity {
            device_id: "fixture-owner".into(),
            display_name: "Fixture".into(),
            trust_group_id: "fixture".into(),
            membership_epoch: 1,
            signing_public_key_b64: "fixture".into(),
            roles: vec!["workbench".into()],
        }
    }
    async fn request(
        app: &axum::Router,
        method: &str,
        path: &str,
        body: &str,
    ) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())))
    }

    #[tokio::test]
    async fn native_queue_options_and_receipts_fail_closed_for_unavailable_source() {
        let dir=tempfile::tempdir().unwrap();
        let state=build_node_state(NodeOptions {data_dir:dir.path().into(),identity:identity(),session_adapter:SessionAdapterChoice::None}).unwrap();
        let ledger=pharos_session::LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap();
        ledger.upsert_discovered_session(&pharos_session::lifecycle_store::DiscoveredSessionRecord {
            agent:"codex".into(),machine_id:"local".into(),native_id:"9d071b3f-d4ef-4db4-b00d-764bfb500ccc".into(),cwd:"/missing".into(),title:"fixture".into(),model:None,updated_at:"2026-01-01T00:00:00Z".into(),source_path:"/missing".into(),size:0,mtime:0,parse_offset:0,tokens_used:0,resume_command:None,resume_command_known:false,
        }).unwrap();
        let app=crate::node_router(state);
        let id="discovered:codex:local:9d071b3f-d4ef-4db4-b00d-764bfb500ccc";
        let (status,body)=request(&app,"GET",&format!("/api/v1/sessions/{id}/delivery-options"),"").await;
        assert_eq!(status,StatusCode::OK);assert_eq!(body["mode"],"readOnly");
        let (status,_)=request(&app,"GET",&format!("/api/v1/sessions/{id}/queue/native/requests/unknown"),"").await;
        assert_eq!(status,StatusCode::NOT_FOUND);
        let (status,_)=request(&app,"POST",&format!("/api/v1/sessions/{id}/queue/native"),r#"{"text":"hello","requestId":"r"}"#).await;
        assert_eq!(status,StatusCode::BAD_GATEWAY);
        assert!(ledger.native_queue_receipt(id,"r").unwrap().is_none());
        let (status,_)=request(&app,"POST",&format!("/api/v1/sessions/{id}/messages/live"),r#"{"text":"hello","requestId":"r","resumeSourceBound":true}"#).await;
        assert!(matches!(status, StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE));
        assert!(ledger.session_request(id,"r").unwrap().is_none());
        let (status,_)=request(&app,"POST",&format!("/api/v1/sessions/{id}/messages/live"),r#"{"text":"hello","resumeSourceBound":true}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn node_history_page_returns_bounded_managed_turns() {
        let dir = tempfile::tempdir().unwrap();
        let state = build_node_state(NodeOptions {data_dir:dir.path().into(), identity:identity(), session_adapter:SessionAdapterChoice::None}).unwrap();
        let ledger = pharos_session::LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap();
        ledger.upsert_session_metadata(&pharos_session::SessionMetadataRecord {session_id:"s".into(),host_id:"fixture-owner".into(),agent_type:"codex".into(),workspace_path:"/tmp".into(),native_id:None,mode:None,model:None,title:"fixture".into(),created_at_ms:1,updated_at_ms:1}).unwrap();
        for n in 1..=2 {
            ledger.append_session_turn(&pharos_api::CanonicalTurn {turn_id:format!("t{n}"),session_id:"s".into(),turn_number:n,status:pharos_api::TurnStatus::Completed,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![]}).unwrap();
        }
        let app = crate::node_router(state);
        let (status, body) = request(&app,"GET","/api/v1/sessions/s/history-page?limit=1","").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["turns"].as_array().unwrap().len(),1);
        assert_eq!(body["turns"][0]["turnNumber"],2);
        assert!(body["nextCursor"].is_string());
        assert_eq!(body["capabilities"]["sendMessage"],false);
        let (status, _) = request(&app,"POST","/api/v1/sessions/s/messages/live",r#"{"text":"hello","attachmentIds":["ignored"]}"#).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, _) = request(&app,"POST","/api/v1/sessions/s/messages/live",r#"{"text":"hello"}"#).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn node_update_status_requires_enabled_session_service() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = build_node_state(NodeOptions {data_dir:dir.path().into(), identity:identity(), session_adapter:SessionAdapterChoice::None}).unwrap();
        let enabled = state.native_sessions.clone();
        let goals = pharos_goals::GoalsStore::open_node_path(&dir.path().join("goals-disabled.sqlite3")).unwrap();
        state.native_sessions = Some(Arc::new(crate::services::RealSessionService::unconfigured(goals, state.events.clone())));
        let app = crate::node_router(state.clone());
        let (status, body) = request(&app, "GET", "/api/v1/node/update-status", "").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "clientUpdateUnsupported");
        state.native_sessions = enabled;
        let app = crate::node_router(state.clone());
        let (status, body) = request(&app, "GET", "/api/v1/node/update-status", "").await;
        #[cfg(unix)] {
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["blockers"], 0);
            let ledger = pharos_session::LifecycleStore::open_node_path(&dir.path().join("lifecycle.sqlite3")).unwrap();
            ledger.admit_session_request("old-session", "unknown-request", "fixture").unwrap();
            let (status, body) = request(&app, "GET", "/api/v1/node/update-status", "").await;
            assert_eq!(status, StatusCode::OK);
            assert!(body["blockers"].as_u64().unwrap() > 0);
        }
        #[cfg(not(unix))] assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let goals = pharos_goals::GoalsStore::open_node_path(&dir.path().join("goals-test.sqlite3")).unwrap();
        let real = Arc::new(crate::services::RealSessionService::with_live_adapter_on_host(
            "fixture-owner", Box::new(FixtureAdapter {replies:Arc::new(std::sync::atomic::AtomicUsize::new(0)), sends:Arc::new(std::sync::atomic::AtomicUsize::new(0))}),
            goals, state.events.clone(), "codex"));
        real.enable_client_update_admission();
        state.sessions = real.clone();
        state.native_sessions = Some(real);
        state.approvals.record(pharos_api::ApprovalRequest {
            approval_id:"fixture-approval".into(), session_id:"fixture-session".into(), native:Default::default(),
            kind:pharos_api::ApprovalKind::ToolPermission {tool_name:"fixture".into(), params:serde_json::json!({}), explanation:None},
            available_choices:None,
        }).await.unwrap();
        let app = crate::node_router(state);
        let (status, body) = request(&app, "GET", "/api/v1/node/update-status", "").await;
        #[cfg(unix)] {
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["protocol"], "host-activity-v1");
            assert_eq!(body["processId"], std::process::id());
            assert_eq!(body["hostId"], "fixture-owner");
            assert_eq!(body["blockers"], 1);
            assert!(body.get("approvals").is_none());
        }
        #[cfg(not(unix))] assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
// Insert inside pharos-http::node::tests; no production hook or DispatchPermit access.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_process_claim_crash_reconciles_without_redispatch() {
    use std::{fs::{self,OpenOptions}, io::Write, path::{Path,PathBuf}, process::{Child,Command,Stdio}, sync::atomic::{AtomicBool,Ordering}, time::Instant};
    struct OwnedChild(Option<Child>);
    impl Drop for OwnedChild { fn drop(&mut self) { if let Some(mut c)=self.0.take() { let _=c.kill(); let _=c.wait(); } } }
    fn mark(path:&Path, contents:&[u8]) {
        let mut f=OpenOptions::new().write(true).create_new(true).open(path).unwrap();
        f.write_all(contents).unwrap(); f.sync_all().unwrap();
    }
    // Counter is an append-only, fsync'd oracle independent of lifecycle.sqlite3.
    fn effect(path:&Path) {
        let mut f=OpenOptions::new().create(true).append(true).open(path).unwrap();
        f.write_all(b"effect\n").unwrap(); f.sync_all().unwrap();
    }
    struct StopGuard(Arc<AtomicBool>);
    impl Drop for StopGuard { fn drop(&mut self) { self.0.store(true, Ordering::SeqCst); } }
    struct CrashAdapter { root:PathBuf, mode:String, turn:String, stop:Arc<AtomicBool>, deadline:Instant }
    impl SessionAdapter for CrashAdapter {
        fn kind(&self)->AdapterKind { AdapterKind::Codex }
        fn manifest(&self)->AdapterManifest { AdapterManifest{id:"crash-fixture".into(),kind:AdapterKind::Codex,capabilities:vec![]} }
        fn start_session(&mut self,_:StartSessionRequest)->Result<StartedSession,AdapterError>{Ok(StartedSession{session_id:"s".into(),vendor_thread_id:"s".into()})}
        fn send_prompt(&mut self,s:&str,_:&str,_:PromptMode)->Result<StartedTurn,AdapterError>{Ok(StartedTurn{session_id:s.into(),turn_id:self.turn.clone()})}
        fn active_turn_id(&self,_:&str)->Option<String>{Some(self.turn.clone())}
        fn supports_correlated_interrupt(&self,_:&str)->bool{true}
        fn interrupt(&mut self,s:&str)->Result<InterruptOutcome,AdapterError>{
            if self.mode != "before-effect" { effect(&self.root.join("effects")); }
            mark(&self.root.join("entered"),b"entered");
            // The child is killed at this barrier before ACK; bounded on failure.
            let deadline=Instant::now()+Duration::from_secs(15);
            while Instant::now()<deadline { std::thread::sleep(Duration::from_millis(10)); }
            Err(AdapterError::new(format!("fixture barrier expired for {s}")))
        }
        fn wait_turn(&mut self,_:&str,_:&str,_:Duration)->Result<TurnOutcome,AdapterError>{
            std::thread::sleep(Duration::from_millis(5));
            if self.stop.load(Ordering::SeqCst) || Instant::now() >= self.deadline {return Err(AdapterError::new("fixture stopped"));}
            Err(AdapterError::new("wait_turn timed out"))
        }
        fn read_turns(&mut self,_:&str)->Result<Vec<TurnOutcome>,AdapterError>{Ok(vec![])}
        fn close(&mut self){}
    }
    fn fixture(root:&Path, mode:&str, turn:&str)->(axum::Router,Arc<LifecycleStore>,Arc<AtomicBool>){
        let mut state=build_node_state(NodeOptions{data_dir:root.into(),identity:identity(),session_adapter:SessionAdapterChoice::None}).unwrap();
        let ledger=Arc::new(LifecycleStore::open_node_path(&root.join("lifecycle.sqlite3")).unwrap());
        let goals=pharos_goals::GoalsStore::open_node_path(&root.join("goals.sqlite3")).unwrap();
        let stop=Arc::new(AtomicBool::new(false));
        let real=Arc::new(crate::services::RealSessionService::with_live_adapter_on_host("fixture-owner",Box::new(CrashAdapter{root:root.into(),mode:mode.into(),turn:turn.into(),stop:stop.clone(),deadline:Instant::now()+Duration::from_secs(30)}),goals,state.events.clone(),"fixture").with_lifecycle_store(ledger.clone()));
        state.sessions=real.clone(); state.native_sessions=Some(real);
        (crate::node_router(state),ledger,stop)
    }
    async fn call(app:&axum::Router,method:&str,path:&str,body:&str)->(StatusCode,serde_json::Value){
        tokio::time::timeout(Duration::from_secs(5),request(app,method,path,body)).await.expect("fixture HTTP timeout")
    }
    async fn await_running(app:&axum::Router,id:&str){
        let path=format!("/api/v1/sessions/s/requests/{id}");
        let deadline=Instant::now()+Duration::from_secs(8);
        loop { let (_,v)=call(app,"GET",&path,"").await; if v["state"]=="running" {return;} assert!(Instant::now()<deadline,"running barrier timeout");tokio::time::sleep(Duration::from_millis(10)).await; }
    }
    if let Some(root)=std::env::var_os("PHAROS_R03_CRASH_CHILD_ROOT") {
        let root=PathBuf::from(root);let mode=std::env::var("PHAROS_R03_CRASH_CHILD_MODE").unwrap();
        assert!(matches!(mode.as_str(), "before-effect" | "after-effect"), "invalid child mode");
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        unsafe extern "C" { fn geteuid() -> u32; }
        let metadata=fs::symlink_metadata(&root).unwrap();
        let absolute = root.is_absolute();
        let directory = metadata.is_dir();
        let not_symlink = !metadata.file_type().is_symlink();
        let same_owner = metadata.uid() == unsafe { geteuid() };
        let private_mode = metadata.permissions().mode() & 0o077 == 0;
        let empty = fs::read_dir(&root).unwrap().next().is_none();
        assert!(absolute && directory && not_symlink && same_owner && private_mode && empty,
            "child root guard: absolute={absolute} dir={directory} not_symlink={not_symlink} same_owner={same_owner} private_mode={private_mode} empty={empty}");
        let (app,_ledger,_stop)=fixture(&root,&mode,"turn-a");
        assert_eq!(call(&app,"POST","/api/v1/sessions",r#"{"workspacePath":"/tmp"}"#).await.0,StatusCode::OK);
        let send_app=app.clone(); let _send=tokio::spawn(async move {call(&send_app,"POST","/api/v1/sessions/s/messages",r#"{"text":"synthetic","requestId":"request-a"}"#).await});
        await_running(&app,"request-a").await;
        let _=call(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"request-a","interruptOperationId":"stop-a"}"#).await;
        panic!("child survived cancellation barrier");
    }
    for mode in ["before-effect","after-effect"] {
        let root=tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let child=Command::new(std::env::current_exe().unwrap()).args(["--exact","node::tests::owner_process_claim_crash_reconciles_without_redispatch","--nocapture"])
            .env("PHAROS_R03_CRASH_CHILD_ROOT",root.path()).env("PHAROS_R03_CRASH_CHILD_MODE",mode)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn().unwrap();
        let mut child=OwnedChild(Some(child));let deadline=Instant::now()+Duration::from_secs(12);
        while !root.path().join("entered").exists(){assert!(child.0.as_mut().unwrap().try_wait().unwrap().is_none(),"fixture child exited before barrier");assert!(Instant::now()<deadline,"child barrier timeout");tokio::time::sleep(Duration::from_millis(10)).await;}
        let db=rusqlite::Connection::open_with_flags(root.path().join("lifecycle.sqlite3"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let state:String=db.query_row("SELECT state FROM session_interrupt_operations WHERE operation_id = ?1",["stop-a"],|row|row.get(0)).unwrap();
        assert_eq!(state,"dispatching");drop(db);
        let owned=child.0.as_mut().unwrap();owned.kill().unwrap();let status=owned.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(),Some(9));child.0.take();
        let expected=if mode=="after-effect"{1}else{0};
        let count=||match fs::read_to_string(root.path().join("effects")){Ok(s)=>s.lines().count(),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>0,Err(_)=>panic!("counter read failed")};
        assert_eq!(count(),expected);
        let (app,ledger,stop)=fixture(root.path(),"recovery","turn-b");
        let stop_guard=StopGuard(stop.clone());
        assert_eq!(call(&app,"POST","/api/v1/sessions",r#"{"workspacePath":"/tmp"}"#).await.0,StatusCode::OK);
        let send_app=app.clone();let send=tokio::spawn(async move{request(&send_app,"POST","/api/v1/sessions/s/messages",r#"{"text":"next","requestId":"request-b"}"#).await});
        await_running(&app,"request-b").await;
        let (status,get)=call(&app,"GET","/api/v1/sessions/s/interrupt-operations/stop-a","").await;
        assert_eq!(status,StatusCode::OK);assert_eq!(get["state"],"unknown");
        let (status,replay)=call(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"request-a","interruptOperationId":"stop-a"}"#).await;
        assert_eq!(status,StatusCode::OK);assert_eq!(replay["state"],"unknown");
        let (status,_)=call(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"request-b","interruptOperationId":"stop-a"}"#).await;
        assert_eq!(status,StatusCode::CONFLICT);assert_eq!(count(),expected);
        // Synthetic reconciliation control; this is not an observed provider terminal.
        let turn=pharos_api::CanonicalTurn{turn_id:"turn-a".into(),session_id:"s".into(),turn_number:1,status:pharos_api::TurnStatus::Completed,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![]};
        ledger.update_session_request("s","request-a","terminal",Some(&turn)).unwrap();
        let (status,terminal)=call(&app,"GET","/api/v1/sessions/s/interrupt-operations/stop-a","").await;
        assert_eq!(status,StatusCode::OK);assert_eq!(terminal["state"],"terminal");assert_eq!(terminal["terminalStatus"],"completed");assert_eq!(count(),expected);
        drop(stop_guard);
        let (status,_) = tokio::time::timeout(Duration::from_secs(5),send).await
            .expect("send cleanup timeout").expect("send task panicked");
        assert!(!status.is_success(), "fixture stopped send unexpectedly succeeded");
    }
}

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_http_fences_cancel_and_recovers_canonical_request_receipt() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        struct BlockingAdapter {
            cancelled: Arc<AtomicBool>,
            nonterminal: Arc<AtomicBool>,
            sends: Arc<AtomicUsize>,
        }
        impl SessionAdapter for BlockingAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Dsh
            }
            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "blocking".into(),
                    kind: AdapterKind::Dsh,
                    capabilities: vec![],
                }
            }
            fn start_session(
                &mut self,
                _: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                Ok(StartedSession {
                    session_id: "s".into(),
                    vendor_thread_id: "s".into(),
                })
            }
            fn send_prompt(
                &mut self,
                sid: &str,
                _: &str,
                _: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                self.sends.fetch_add(1, Ordering::SeqCst);
                Ok(StartedTurn {
                    session_id: sid.into(),
                    turn_id: "turn-1".into(),
                })
            }
            fn active_turn_id(&self, _: &str) -> Option<String> {
                Some("turn-1".into())
            }
            fn supports_correlated_interrupt(&self, _: &str) -> bool {
                true
            }
            fn interrupt(&mut self, sid: &str) -> Result<InterruptOutcome, AdapterError> {
                self.cancelled.store(true, Ordering::SeqCst);
                Ok(InterruptOutcome {
                    session_id: sid.into(),
                    turn_id: Some("turn-1".into()),
                    turn_status: Some(TurnStatus::Interrupted),
                })
            }
            fn wait_turn(
                &mut self,
                _: &str,
                turn: &str,
                _: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                if self.nonterminal.load(Ordering::SeqCst) {
                    return Ok(TurnOutcome {
                        turn_id: turn.into(),
                        status: TurnStatus::InProgress,
                        raw_status: "in_progress".into(),
                        assistant_text: String::new(),
                        vendor_error: None,
                        parts: vec![],
                    });
                }
                if !self.cancelled.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                    return Err(AdapterError::new("wait_turn timed out"));
                }
                Ok(TurnOutcome {
                    turn_id: turn.into(),
                    status: TurnStatus::Interrupted,
                    raw_status: "cancelled".into(),
                    assistant_text: String::new(),
                    vendor_error: None,
                    parts: vec![],
                })
            }
            fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(vec![])
            }
            fn close(&mut self) {}
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut state = build_node_state(NodeOptions {
            data_dir: tmp.path().into(),
            identity: identity(),
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        let lifecycle = Arc::new(
            LifecycleStore::open_node_path(&tmp.path().join("lifecycle.sqlite3")).unwrap(),
        );
        let goals =
            pharos_goals::GoalsStore::open_node_path(&tmp.path().join("goals.sqlite3")).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let nonterminal = Arc::new(AtomicBool::new(false));
        let sends = Arc::new(AtomicUsize::new(0));
        let real = Arc::new(
            crate::services::RealSessionService::with_live_adapter_on_host(
                "fixture-owner",
                Box::new(BlockingAdapter {
                    cancelled: cancelled.clone(),
                    nonterminal: nonterminal.clone(),
                    sends: sends.clone(),
                }),
                goals,
                state.events.clone(),
                "dsh",
            )
            .with_lifecycle_store(lifecycle),
        );
        state.sessions = real.clone();
        state.native_sessions = Some(real);
        let app = crate::node_router(state);
        assert_eq!(
            request(
                &app,
                "POST",
                "/api/v1/sessions",
                r#"{"workspacePath":"/tmp"}"#
            )
            .await
            .0,
            StatusCode::OK
        );
        let send_app = app.clone();
        let send = tokio::spawn(async move {
            request(
                &send_app,
                "POST",
                "/api/v1/sessions/s/messages",
                r#"{"text":"hello","requestId":"req-1"}"#,
            )
            .await
        });
        let mut running = false;
        for _ in 0..100 {
            let (_, receipt) = request(&app, "GET", "/api/v1/sessions/s/requests/req-1", "").await;
            if receipt["state"] == "running" {
                running = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(running);
        let (status, _) = request(
            &app,
            "POST",
            "/api/v1/sessions/s/interrupt-request",
            r#"{"requestId":"other","interruptOperationId":"wrong-op"}"#,
        )
        .await;
        assert!(!status.is_success());
        assert!(!cancelled.load(Ordering::SeqCst));
        let (status, result) = request(
            &app,
            "POST",
            "/api/v1/sessions/s/interrupt-request",
            r#"{"requestId":"req-1","interruptOperationId":"stop-1"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["turnId"], "turn-1");
        let typed:pharos_api::NodeInterruptReceipt=serde_json::from_value(result.clone()).unwrap();
        assert!(typed.validate());
        assert!(matches!(typed.state,pharos_api::NodeInterruptState::Dispatched | pharos_api::NodeInterruptState::Terminal));

        let (status, turn) = send.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{turn}");
        assert_eq!(turn["status"], "cancelled");
        let (status, receipt) = request(&app, "GET", "/api/v1/sessions/s/requests/req-1", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["state"], "terminal");
        assert_eq!(receipt["turn"]["turnId"], "turn-1");
        let (status, stop_receipt)=request(&app,"GET","/api/v1/sessions/s/interrupt-operations/stop-1","").await;
        assert_eq!(status,StatusCode::OK);
        let typed:pharos_api::NodeInterruptReceipt=serde_json::from_value(stop_receipt).unwrap();
        assert!(typed.validate());assert_eq!(typed.state,pharos_api::NodeInterruptState::Terminal);
        assert_eq!(typed.terminal_status,Some(pharos_api::NodeInterruptTerminal::Cancelled));
        let (status, _) = request(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"req-1"}"#).await;
        assert!(!status.is_success());

        let (status, _) = request(
            &app,
            "POST",
            "/api/v1/sessions/s/messages",
            r#"{"text":"hello","requestId":"req-1"}"#,
        )
        .await;
        assert!(!status.is_success());
        assert_eq!(sends.load(Ordering::SeqCst), 1);
        nonterminal.store(true, Ordering::SeqCst);
        let (status, turn) = request(
            &app,
            "POST",
            "/api/v1/sessions/s/messages",
            r#"{"text":"second","requestId":"req-2"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{turn}");
        assert_eq!(turn["status"], "in_progress");
        assert!(turn["completedAt"].is_null());
        let (_, receipt) = request(&app, "GET", "/api/v1/sessions/s/requests/req-2", "").await;
        assert_eq!(receipt["state"], "uncertain");
        let (status, _) = request(
            &app,
            "POST",
            "/api/v1/sessions/s/messages",
            r#"{"text":"second","requestId":"req-2"}"#,
        )
        .await;
        assert!(!status.is_success());
        assert_eq!(sends.load(Ordering::SeqCst), 2);
    }
    #[tokio::test]
    async fn interrupt_wire_actual_router_receipts_for_contract_validation() {
        let tmp=tempfile::tempdir().unwrap();
        let mut state=build_node_state(NodeOptions {data_dir:tmp.path().into(),identity:identity(),session_adapter:SessionAdapterChoice::None}).unwrap();
        let lifecycle=Arc::new(LifecycleStore::open_node_path(&tmp.path().join("lifecycle.sqlite3")).unwrap());
        let goals=pharos_goals::GoalsStore::open_node_path(&tmp.path().join("goals.sqlite3")).unwrap();
        let real=Arc::new(crate::services::RealSessionService::with_live_adapter_on_host("fixture-owner",Box::new(FixtureAdapter {replies:Arc::new(std::sync::atomic::AtomicUsize::new(0)),sends:Arc::new(std::sync::atomic::AtomicUsize::new(0))}),goals,state.events.clone(),"codex").with_lifecycle_store(lifecycle.clone()));
        state.sessions=real;let app=crate::node_router(state);let mut cases=Vec::new();
        let (status,body)=request(&app,"GET","/api/v1/sessions/s/interrupt-operations/missing","").await;assert_eq!(status,StatusCode::OK);cases.push(serde_json::json!({"method":"get","status":200,"body":body}));
        lifecycle.admit_session_request("s","pending-request","fingerprint").unwrap();
        let (status,body)=request(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"pending-request","interruptOperationId":"pending-op"}"#).await;assert_eq!(status,StatusCode::OK);assert_eq!(body["state"],"pending");cases.push(serde_json::json!({"method":"post","status":200,"body":body}));
        for (op,status) in [("unknown-op",None),("dispatched-op",None),("cancelled-op",Some(pharos_api::TurnStatus::Cancelled)),("completed-op",Some(pharos_api::TurnStatus::Completed)),("failed-op",Some(pharos_api::TurnStatus::Failed))] {
            let request_id=format!("request-{op}"); lifecycle.admit_session_request("s",&request_id,"fingerprint").unwrap();lifecycle.admit_interrupt(op,"s",&request_id).unwrap();let permit=lifecycle.claim_interrupt(op,"s",&request_id,"turn").unwrap();
            if op=="unknown-op" {drop(permit);} else {permit.dispatched().unwrap();}
            if let Some(status)=status {let turn=pharos_api::CanonicalTurn {turn_id:"turn".into(),session_id:"s".into(),turn_number:1,status,created_at:"2026-01-01T00:00:00Z".into(),completed_at:None,assistant_text:vec![],parts:vec![]};lifecycle.update_session_request("s",&request_id,"terminal",Some(&turn)).unwrap();}
            let (status,body)=request(&app,"GET",&format!("/api/v1/sessions/s/interrupt-operations/{op}"),"").await;assert_eq!(status,StatusCode::OK);
            let dto:pharos_api::NodeInterruptReceipt=serde_json::from_value(body.clone()).unwrap();assert!(dto.validate());cases.push(serde_json::json!({"method":"get","status":200,"body":body}));
        }
        let (same_status,_)=request(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"same","interruptOperationId":"same"}"#).await;assert_eq!(same_status,StatusCode::BAD_REQUEST);
        let invalid=serde_json::json!({"requestId":"é".repeat(65),"interruptOperationId":"op"}).to_string();
        let (status,body)=request(&app,"POST","/api/v1/sessions/s/interrupt-request",&invalid).await;assert_eq!(status,StatusCode::BAD_REQUEST);cases.push(serde_json::json!({"method":"post","status":400,"body":body}));
        let (status,body)=request(&app,"POST","/api/v1/sessions/s/interrupt-request",r#"{"requestId":"r"}"#).await;assert_eq!(status,StatusCode::UNPROCESSABLE_ENTITY);cases.push(serde_json::json!({"method":"post","status":422,"body":body}));
        if let Some(path)=std::env::var_os("PHAROS_R03_WIRE_EVIDENCE_DIR") {
            let path=std::path::PathBuf::from(path);std::fs::write(path.join("node-openapi.json"),serde_json::to_vec(&pharos_api::openapi_json()).unwrap()).unwrap();std::fs::write(path.join("interrupt-wire.json"),serde_json::to_vec(&cases).unwrap()).unwrap();
        }
    }

    #[tokio::test]
    async fn node_http_uses_real_service_and_local_stores() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::env::var_os("PHAROS_NODE_EVIDENCE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| tmp.path().join("node"));
        let mut state = build_node_state(NodeOptions {
            data_dir: root.clone(),
            identity: identity(),
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        let lifecycle =
            Arc::new(LifecycleStore::open_node_path(&root.join("lifecycle.sqlite3")).unwrap());
        let goals = pharos_goals::GoalsStore::open_node_path(&root.join("goals.sqlite3")).unwrap();
        let replies = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let real = Arc::new(
            crate::services::RealSessionService::with_live_adapter_on_host(
                "fixture-owner",
                Box::new(FixtureAdapter {
                    replies: replies.clone(),
                    sends: sends.clone(),
                }),
                goals,
                state.events.clone(),
                "codex",
            )
            .with_lifecycle_store(lifecycle),
        );
        state.sessions = real.clone();
        state.native_sessions = Some(real);
        let app = crate::node_router(state.clone());
        let runtime = crate::NodeRuntime::start(&state).unwrap();
        assert!(crate::NodeRuntime::start(&state).is_err());
        let (status, created) = request(
            &app,
            "POST",
            "/api/v1/sessions",
            r#"{"workspacePath":"/tmp"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["sessionId"], "fixture-session");
        let (status, read) = request(&app, "GET", "/api/v1/sessions/fixture-session", "").await;
        assert_eq!(status, StatusCode::OK, "{read}");
        let (status, sent) = request(
            &app,
            "POST",
            "/api/v1/sessions/fixture-session/messages",
            r#"{"text":"fixture prompt"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let (status, hitl) = request(
            &app,
            "GET",
            "/api/v1/sessions/fixture-session/interactions",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{hitl}");
        // A second runtime must not recover a claim owned by another process.
        let lifecycle = state.hosts.lifecycle();
        let item = lifecycle
            .enqueue_session_prompt("fixture-session", "do not replay")
            .unwrap();
        lifecycle
            .claim_next_session_queue_item("fixture-session")
            .unwrap()
            .unwrap();
        state
            .events
            .publish(pharos_api::ClientEvent::ApprovalRequired {
                approval: pharos_api::ApprovalRequest {
                    approval_id: "fixture-approval".into(),
                    session_id: "fixture-session".into(),
                    native: pharos_api::NativeRef::new(
                        pharos_api::Provider::Dsh,
                        pharos_api::Transport::EventWaterfall,
                        "approval/request",
                    ),
                    kind: pharos_api::ApprovalKind::ToolPermission {
                        tool_name: "shell".into(),
                        params: serde_json::json!({"command":"fixture"}),
                        explanation: None,
                    },
                    available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
                },
            });
        // Shutdown joins producers before draining the approval event tap.
        runtime.shutdown().await;
        // Drop the router clone and swap out exclusive ledger Arcs so a
        // same-dir reopen can verify durability.
        drop(app);
        state.approvals = Arc::new(crate::services::InMemoryApprovalService::new());
        state.questions = Arc::new(crate::services::InMemoryQuestionService::new());
        let reopened = build_node_state(NodeOptions {
            data_dir: root.clone(),
            identity: identity(),
            session_adapter: SessionAdapterChoice::None,
        })
        .unwrap();
        let reopened_app = crate::node_router(reopened.clone());
        let (status, pending) =
            request(&reopened_app, "GET", "/api/v1/approvals?state=pending", "").await;
        assert_eq!(status, StatusCode::OK, "{pending}");
        assert_eq!(pending["approvals"][0]["approvalId"], "fixture-approval");
        assert!(
            pending["approvals"][0]["revision"].as_u64().is_some(),
            "reopened ledger must expose a native fence revision"
        );
        // Fenced resolve+dispatch is covered by approvals_api / web persistence.
        // This fixture publishes ApprovalRequired without a live pending native
        // frame, so HTTP resolve cannot address a provider channel here.
        drop(reopened_app);
        drop(reopened);
        let app = crate::node_router(state.clone());
        let (status, unsupported) =
            request(&app, "POST", "/api/v1/sessions/fixture-session/stop", "{}").await;
        assert!(
            !status.is_success(),
            "fixture does not implement stop: {unsupported}"
        );
        let runtime = crate::NodeRuntime::start(&state).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let queue = state
            .hosts
            .lifecycle()
            .list_session_queue("fixture-session")
            .unwrap();
        assert_eq!(queue[0].item_id, item.item_id);
        assert_eq!(queue[0].state, "in_flight");
        assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 1);
        runtime.shutdown().await;
        assert!(!root.join("mesh/replica.sqlite3").exists());
        for db in ["lifecycle.sqlite3", "goals.sqlite3"] {
            let conn = rusqlite::Connection::open(root.join(db)).unwrap();
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master WHERE type='table'")
                .unwrap();
            let names = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            println!("{db} tables: {names:?}");
            assert!(
                !names
                    .iter()
                    .any(|n| ["channel", "thread", "message", "kanban"]
                        .iter()
                        .any(|word| n.contains(word))),
                "{names:?}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_http_dropped_response_and_reopen_replays_once_and_rejects_changed_body() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct CountingAdapter {
            sends: Arc<AtomicUsize>,
        }
        impl SessionAdapter for CountingAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Dsh
            }
            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "counting".into(),
                    kind: AdapterKind::Dsh,
                    capabilities: vec![],
                }
            }
            fn start_session(
                &mut self,
                _: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                Ok(StartedSession {
                    session_id: "s-lost-ack".into(),
                    vendor_thread_id: "s-lost-ack".into(),
                })
            }
            fn send_prompt(
                &mut self,
                sid: &str,
                _: &str,
                _: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                let n = self.sends.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(StartedTurn {
                    session_id: sid.into(),
                    turn_id: format!("turn-lost-ack-{n}"),
                })
            }
            fn interrupt(&mut self, _: &str) -> Result<InterruptOutcome, AdapterError> {
                Err(AdapterError::new("unsupported"))
            }
            fn wait_turn(
                &mut self,
                _: &str,
                turn: &str,
                _: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                Ok(TurnOutcome {
                    turn_id: turn.into(),
                    status: TurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: "committed once".into(),
                    vendor_error: None,
                    parts: vec![],
                })
            }
            fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(vec![])
            }
            fn close(&mut self) {}
        }

        let tmp = tempfile::tempdir().unwrap();
        let sends = Arc::new(AtomicUsize::new(0));
        let build_owner = |sends: Arc<AtomicUsize>| {
            let mut state = build_node_state(NodeOptions {
                data_dir: tmp.path().into(),
                identity: identity(),
                session_adapter: SessionAdapterChoice::None,
            })
            .unwrap();
            let lifecycle = Arc::new(
                LifecycleStore::open_node_path(&tmp.path().join("lifecycle.sqlite3")).unwrap(),
            );
            let goals =
                pharos_goals::GoalsStore::open_node_path(&tmp.path().join("goals.sqlite3"))
                    .unwrap();
            let real = Arc::new(
                crate::services::RealSessionService::with_live_adapter_on_host(
                    "fixture-owner",
                    Box::new(CountingAdapter { sends }),
                    goals,
                    state.events.clone(),
                    "dsh",
                )
                .with_lifecycle_store(lifecycle),
            );
            state.sessions = real.clone();
            state.native_sessions = Some(real);
            crate::node_router(state)
        };

        // Phase 1: start real TCP owner server and create session.
        let app1 = build_owner(sends.clone());
        let (st, _) = request(
            &app1,
            "POST",
            "/api/v1/sessions",
            r#"{"workspacePath":"/tmp"}"#,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let owner_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let owner_addr = owner_listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let owner_server = tokio::spawn(async move {
            axum::serve(owner_listener, app1)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });

        // Proxy forwards the POST to owner, waits until owner writes HTTP response bytes
        // (proving commit completed), then drops the client connection without returning the ACK.
        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let proxy_task = tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            let mut upstream = tokio::net::TcpStream::connect(owner_addr).await.unwrap();
            let mut req_buf = vec![0u8; 4096];
            let n = client.read(&mut req_buf).await.unwrap();
            upstream.write_all(&req_buf[..n]).await.unwrap();
            let mut resp_buf = vec![0u8; 4096];
            let m = upstream.read(&mut resp_buf).await.unwrap();
            assert!(m > 0, "owner must commit and write response before drop");
            // Drop client socket without relaying response bytes (true lost ACK).
            drop(client);
            drop(upstream);
        });

        let mut caller = tokio::net::TcpStream::connect(proxy_addr).await.unwrap();
        let body = r#"{"text":"deliver once","requestId":"req-lost-1"}"#;
        let raw_req = format!(
            "POST /api/v1/sessions/s-lost-ack/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        caller.write_all(raw_req.as_bytes()).await.unwrap();
        let mut received = Vec::new();
        let _ = caller.read_to_end(&mut received).await;
        assert!(
            received.is_empty(),
            "caller must observe dropped response (lost ACK)"
        );
        proxy_task.await.unwrap();
        assert_eq!(sends.load(Ordering::SeqCst), 1);

        // Shut down phase-1 owner completely.
        let _ = shutdown_tx.send(());
        owner_server.await.unwrap();

        // Phase 2: reopen durable stores and owner router from scratch.
        let app2 = build_owner(sends.clone());
        // Replay exact same requestId + body -> strict single-admission refuses re-execution
        // and directs caller to inspect the canonical receipt; no second provider send.
        let (st, replayed) = request(
            &app2,
            "POST",
            "/api/v1/sessions/s-lost-ack/messages",
            body,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT, "expected 409 single-admission: {replayed}");
        assert!(
            replayed["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("request already admitted; inspect its receipt"),
            "unexpected same-body replay error: {replayed}"
        );
        assert_eq!(sends.load(Ordering::SeqCst), 1);

        // Canonical receipt reflects terminal committed turn across restart.
        let (st, receipt) =
            request(&app2, "GET", "/api/v1/sessions/s-lost-ack/requests/req-lost-1", "").await;
        assert_eq!(st, StatusCode::OK, "{receipt}");
        assert_eq!(receipt["state"], "terminal");
        assert_eq!(receipt["turn"]["turnId"], "turn-lost-ack-1");

        // Same requestId with changed body -> conflict (fingerprint mismatch), still single provider effect.
        let (st, conflict) = request(
            &app2,
            "POST",
            "/api/v1/sessions/s-lost-ack/messages",
            r#"{"text":"tampered body","requestId":"req-lost-1"}"#,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT, "expected 409 conflict: {conflict}");
        assert!(
            !conflict["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("request already admitted; inspect its receipt"),
            "changed body must fail fingerprint check, not same-body replay: {conflict}"
        );
        assert_eq!(sends.load(Ordering::SeqCst), 1);
    }
}
