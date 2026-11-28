//! Disposable synthetic owner and counting provider for the ephemeral joint test.
//! Never pass real credentials, cards or Sessions to this executable.
use async_trait::async_trait;
use axum::{Json, extract::State, routing::get};
use pharos_api::{
    ApprovalKind, ApprovalRequest, CanonicalTurn, HostInventorySnapshot, NativeRef, PharosApiError,
    ProjectSummary, Provider, Question, QuestionIntent, QuestionOption, QuestionRequest,
    ResolveApprovalRequest, SendSessionMessageRequest, SessionProgress, SessionSummary,
    SteerSessionRequest, Transport,
};
use pharos_hitl::{NativeDelivery, StoredDecision};
use pharos_http::{
    NodeOptions, SessionService,
    node_hitl_grants::{HitlBinding, LocalHitlGrants},
    services::{FakeSessionService, QuestionView, SessionAdapterChoice},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct CountingProvider {
    inner: Arc<FakeSessionService>,
    effects: Arc<AtomicUsize>,
    gate: PathBuf,
}
struct EffectDropProbe { gate: PathBuf, completed: bool }
impl Drop for EffectDropProbe {
    fn drop(&mut self) {
        let name = if self.completed { "effect-returned" } else { "effect-cancelled" };
        let _ = std::fs::write(self.gate.join(name), b"synthetic");
    }
}
impl CountingProvider {
    async fn effect(&self) -> Result<NativeDelivery, PharosApiError> {
        let mut probe = EffectDropProbe { gate: self.gate.clone(), completed: false };
        self.effects.fetch_add(1, Ordering::SeqCst);
        std::fs::write(self.gate.join("effect-entered"), b"synthetic").map_err(|_| {
            PharosApiError::OperationFailed {
                message: "fixture gate failed".into(),
            }
        })?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        while !self.gate.join("effect-release").exists() {
            if tokio::time::Instant::now() >= deadline {
                return Err(PharosApiError::OperationFailed {
                    message: "fixture gate timed out".into(),
                });
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        probe.completed = true;
        Ok(NativeDelivery::SentUnconfirmed)
    }
}
#[async_trait]
impl SessionService for CountingProvider {
    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, PharosApiError> {
        self.inner.list_sessions().await
    }
    async fn get_session(&self, id: &str) -> Result<SessionSummary, PharosApiError> {
        self.inner.get_session(id).await
    }
    async fn list_history(&self, id: &str) -> Result<Vec<CanonicalTurn>, PharosApiError> {
        self.inner.list_history(id).await
    }
    async fn send_message(
        &self,
        id: &str,
        req: SendSessionMessageRequest,
    ) -> Result<CanonicalTurn, PharosApiError> {
        self.inner.send_message(id, req).await
    }
    async fn steer(&self, id: &str, req: SteerSessionRequest) -> Result<(), PharosApiError> {
        self.inner.steer(id, req).await
    }
    async fn resolve_approval(
        &self,
        id: &str,
        req: ResolveApprovalRequest,
    ) -> Result<(), PharosApiError> {
        self.inner.resolve_approval(id, req).await
    }
    async fn progress(&self, id: &str) -> Result<SessionProgress, PharosApiError> {
        self.inner.progress(id).await
    }
    async fn list_projects(&self) -> Result<Vec<ProjectSummary>, PharosApiError> {
        self.inner.list_projects().await
    }
    async fn inventory(&self) -> Result<HostInventorySnapshot, PharosApiError> {
        self.inner.inventory().await
    }
    async fn resolve_approval_bound(
        &self,
        _: &str,
        _: &str,
        _: &NativeRef,
        _: &ApprovalKind,
        _: Option<&[String]>,
        _: StoredDecision,
        _: Option<&[pharos_api::QuestionnaireAnswer]>,
    ) -> Result<NativeDelivery, PharosApiError> {
        self.effect().await
    }
    async fn resolve_question_bound(
        &self,
        _: &str,
        _: &str,
        _: &QuestionView,
        _: &pharos_api::QuestionResponse,
    ) -> Result<NativeDelivery, PharosApiError> {
        self.effect().await
    }
}

async fn count(State(effects): State<Arc<AtomicUsize>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"effects":effects.load(Ordering::SeqCst)}))
}
async fn auth(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .is_some_and(|v| v == "Bearer synthetic-owner-token")
    {
        next.run(req).await
    } else {
        axum::http::StatusCode::UNAUTHORIZED.into_response()
    }
}
use axum::response::IntoResponse;
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("fixture root required")?);
    let grant_path = PathBuf::from(args.next().ok_or("fixture grant required")?);
    let node_id = args.next().ok_or("fixture node ID required")?;
    if args.next().is_some() || !root.is_absolute() || !grant_path.is_absolute() {
        return Err("invalid fixture arguments".into());
    }
    std::fs::create_dir_all(root.join("discovery"))?;
    let identity = serde_json::from_value(
        serde_json::json!({"deviceId":node_id,"displayName":"Synthetic fixture","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]}),
    )?;
    let mut state = pharos_http::build_node_state(NodeOptions {
        data_dir: root.clone(),
        identity,
        session_adapter: SessionAdapterChoice::None,
    })?;
    state.hosts.set_discovery_root(root.join("discovery"));
    let fake = Arc::new(FakeSessionService::new(state.events.clone()));
    fake.set_status("fake-session-1", pharos_api::SessionActivityStatus::Working)
        .await
        .map_err(|_| "cannot seed fixture session")?;
    let effects = Arc::new(AtomicUsize::new(0));
    state.sessions = Arc::new(CountingProvider {
        inner: fake,
        effects: effects.clone(),
        gate: root.clone(),
    });
    let option = |id: &str, secret: bool| QuestionOption {
        id: id.into(),
        question: "Synthetic prompt".into(),
        header: None,
        detail: None,
        options: vec![],
        option_details: None,
        is_multi_select: false,
        allows_free_text: Some(true),
        is_secret: Some(secret),
    };
    state
        .approvals
        .record(ApprovalRequest {
            approval_id: "fixture-secret-approval".into(),
            session_id: "fake-session-1".into(),
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "approval/request"),
            kind: ApprovalKind::StructuredQuestionnaire {
                intent: "fixture".into(),
                questions: vec![option("secret", true), option("other", false)],
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
        })
        .await
        .map_err(|_| "cannot create approval")?;
    let mut secret = Question::new("secret", "Synthetic secret");
    secret.secret = true;
    secret.allow_free_text = true;
    let mut other = Question::new("other", "Synthetic other");
    other.allow_free_text = true;
    state
        .questions
        .record(QuestionRequest {
            request_id: "fixture-secret-question".into(),
            session_id: "fake-session-1".into(),
            scope: None,
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "question/request"),
            intent: QuestionIntent::Generic,
            title: None,
            questions: vec![secret.clone(), other.clone()],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        })
        .await
        .map_err(|_| "cannot create question")?;
    state
        .questions
        .record(QuestionRequest {
            request_id: "fixture-second-secret-question".into(),
            session_id: "fake-session-1".into(),
            scope: None,
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "question/request"),
            intent: QuestionIntent::Generic,
            title: None,
            questions: vec![secret, other],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        })
        .await
        .map_err(|_| "cannot create second question")?;
    let grant: serde_json::Value = serde_json::from_slice(&std::fs::read(&grant_path)?)?;
    let field = |key: &str| -> Result<String, Box<dyn std::error::Error>> {
        Ok(grant[key].as_str().ok_or("invalid grant")?.to_owned())
    };
    let binding = HitlBinding {
        grant_id: field("grantId")?,
        revision: grant["revision"].as_u64().ok_or("invalid revision")?,
        tenant: field("tenant")?,
        channel: field("channel")?,
        node_id: field("nodeId")?,
        session_ref: field("sessionRef")?,
        owner_principal: field("ownerPrincipal")?,
    };
    let refs = LocalHitlGrants::new(&grant_path, node_id.clone())?
        .references(&state, &binding)
        .await?;
    let router = pharos_http::node_hitl_grants::owner_bridge(state, grant_path, node_id)?
        .route("/__fixture/effects", get(count).with_state(effects))
        .layer(axum::middleware::from_fn(auth));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!(
        "{}",
        serde_json::json!({"base":format!("http://{}/",listener.local_addr()?),"cards":refs})
    );
    axum::serve(listener, router).await?;
    Ok(())
}
