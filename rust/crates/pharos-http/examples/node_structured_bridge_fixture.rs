//! Synthetic-only owner Node for the cross-component HITL HTTP fixture.
//! All paths, credentials and card contents must be disposable test inputs.
use async_trait::async_trait;
use pharos_api::{
    CanonicalTurn, HostInventorySnapshot, PharosApiError, ProjectSummary, ResolveApprovalRequest,
    SendSessionMessageRequest, SessionProgress, SessionSummary, SteerSessionRequest,
};
use pharos_http::node_hitl_grants::{HitlBinding, LocalHitlGrants};
use pharos_http::services::SessionService;
use serde_json::json;
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

// Synthetic transport at the real Node core's provider boundary. It does not
// parse or validate the card or answer. A 0600 append-only effect log is read by
// the harness; the provider ACK is synthetic, never real-provider evidence.
struct SyntheticTransport {
    effects: Mutex<std::fs::File>,
    inner: Arc<pharos_http::services::FakeSessionService>,
}
#[async_trait]
impl SessionService for SyntheticTransport {
    async fn resolve_approval_bound(
        &self,
        session: &str,
        approval: &str,
        _native: &pharos_api::NativeRef,
        _kind: &pharos_api::ApprovalKind,
        _choices: Option<&[String]>,
        decision: pharos_hitl::StoredDecision,
        answers: Option<&[pharos_api::QuestionnaireAnswer]>,
    ) -> Result<pharos_hitl::NativeDelivery, PharosApiError> {
        let mut out = self
            .effects
            .lock()
            .map_err(|_| PharosApiError::OperationFailed {
                message: "fixture sink unavailable".into(),
            })?;
        let row = json!({"sessionId":session,"approvalId":approval,"decision":decision,"answers":answers});
        writeln!(out, "{}", row)
            .and_then(|_| out.sync_all())
            .map_err(|_| PharosApiError::OperationFailed {
                message: "fixture sink unavailable".into(),
            })?;
        Ok(pharos_hitl::NativeDelivery::Acknowledged)
    }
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
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // This process owns only the disposable fixture tree.
    unsafe {
        libc::umask(0o077);
    }
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("fixture root required")?);
    let grant_path = PathBuf::from(args.next().ok_or("fixture grant required")?);
    let node_id = args.next().ok_or("fixture node ID required")?;
    let effects_path = PathBuf::from(args.next().ok_or("effect log required")?);
    if args.next().is_some()
        || !root.is_absolute()
        || !grant_path.is_absolute()
        || !effects_path.is_absolute()
    {
        return Err("invalid fixture arguments".into());
    }
    std::fs::create_dir_all(root.join("discovery"))?;
    let identity = serde_json::from_value(
        json!({"deviceId":node_id,"displayName":"Synthetic fixture","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]}),
    )?;
    let mut state = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: root.clone(),
        identity,
        session_adapter: pharos_http::SessionAdapterChoice::None,
    })?;
    let effects = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(effects_path)?;
    state.hosts.set_discovery_root(root.join("discovery"));
    let fake = Arc::new(pharos_http::services::FakeSessionService::new(
        state.events.clone(),
    ));
    fake.set_status("fake-session-1", pharos_api::SessionActivityStatus::Working)
        .await
        .map_err(|_| "cannot seed fixture session")?;
    state.sessions = Arc::new(SyntheticTransport {
        effects: Mutex::new(effects),
        inner: fake,
    });
    // Record actual typed NativeApprovalService entries.  No test card bypasses
    // LocalHitlGrants::inspect, and no synthetic text is a real credential.
    for (label, secret) in [
        ("none", None),
        ("false", Some(false)),
        ("true", Some(true)),
        ("local", Some(false)),
        ("server", Some(false)),
    ] {
        let mut question = json!({"id":"q","question":format!("Synthetic choice {label}"),"options":["Yes","No"],"isMultiSelect":false,"allowsFreeText":label == "true"});
        if let Some(flag) = secret {
            question["isSecret"] = json!(flag);
        }
        let kind: pharos_api::ApprovalKind = serde_json::from_value(
            json!({"type":"structuredQuestionnaire","intent":"question","questions":[question]}),
        )?;
        state
            .approvals
            .record(pharos_api::ApprovalRequest {
                approval_id: format!("fixture-structured-{label}"),
                session_id: "fake-session-1".into(),
                native: pharos_api::NativeRef::new(
                    pharos_api::Provider::Dsh,
                    pharos_api::Transport::EventWaterfall,
                    "approval/request",
                ),
                kind,
                available_choices: Some(vec![
                    "allowedOnce".into(),
                    "rejected".into(),
                    "skipped".into(),
                ]),
            })
            .await
            .map_err(|_| "cannot create synthetic approval")?;
    }
    // The test supplies only synthetic owner/scope values in the private grant.
    let grant: serde_json::Value = serde_json::from_slice(&std::fs::read(&grant_path)?)?;
    let get = |key: &str| -> Result<String, Box<dyn std::error::Error>> {
        Ok(grant[key]
            .as_str()
            .ok_or("invalid fixture grant")?
            .to_owned())
    };
    let binding = HitlBinding {
        grant_id: get("grantId")?,
        revision: grant["revision"].as_u64().ok_or("invalid revision")?,
        tenant: get("tenant")?,
        channel: get("channel")?,
        node_id: get("nodeId")?,
        session_ref: get("sessionRef")?,
        owner_principal: get("ownerPrincipal")?,
    };
    let refs = LocalHitlGrants::new(&grant_path, node_id.clone())?
        .references(&state, &binding)
        .await?;
    // This fixture-only bearer guard is not evidence about pharos-daemon middleware.
    let router = pharos_http::node_hitl_grants::owner_bridge(state, grant_path, node_id)?.layer(
        axum::middleware::from_fn(
            |req: axum::extract::Request, next: axum::middleware::Next| async move {
                if req
                    .headers()
                    .get(axum::http::header::AUTHORIZATION)
                    .and_then(|h| h.to_str().ok())
                    != Some("Bearer synthetic-owner-token")
                {
                    return axum::response::IntoResponse::into_response(
                        axum::http::StatusCode::UNAUTHORIZED,
                    );
                }
                next.run(req).await
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!(
        "{}",
        json!({"base":format!("http://{}/",listener.local_addr()?),"cards":refs})
    );
    axum::serve(listener, router).await?;
    Ok(())
}
