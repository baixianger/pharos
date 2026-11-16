//! RFC-007 Stream S4 — HTTP/WS API layer.
//!
//! Mounts `pharos-api` routes and DTOs. Handlers call S1 (Thread) / S2 (Session)
//! service traits. The default `pharos-web` binary wires the real durable
//! backends ([`services::build_real_app_state`]); the clearly named **fake**
//! services in [`services::fake`] remain for tests and the explicit `--fake`
//! flag. Pending-approval snapshots are durable via [`FileApprovalService`]
//! regardless of which backend mode is selected.

pub mod approvals;
pub mod error;
pub mod git_ops;
pub mod hosts;
pub mod machine_discovery;
pub mod questions;
pub mod router;
pub mod services;
pub mod state;
pub mod surface;
pub mod thread_routes;
pub mod web_routes;
pub mod ws;

pub use approvals::{APPROVALS_ROUTE, ApprovalsQuery, list_approvals};
pub use pharos_hitl::{migrate_legacy_questionnaire_approvals, migrate_legacy_questionnaire_files};
pub use router::{api_router, api_router_without_webhook, github_webhook_router};
pub use services::{
    ApprovalService, ConfigModeOption, CreateSessionRequest, CreateThreadRequest, EventBus,
    EventSubscriber, ExtendedResolveApprovalResponse, FakeEventBus, FakeSessionService,
    FakeThreadService, FileApprovalService, FileQuestionService, InMemoryApprovalService,
    InMemoryQuestionService, PendingApprovalListResponse, PendingApprovalView,
    QuestionListResponse, QuestionService, QuestionView, RealOptions, RealServiceError,
    RealSessionService, RealThreadService, ResolveApprovalDecisionRequest, ResolveApprovalResponse,
    ResolveQuestionRequest, ResolveQuestionResponse, SessionAdapterChoice, SessionCapabilities,
    SessionConfigPatch, SessionConfigView, SessionInteractionsResponse, SessionLifecycleResponse,
    SessionService, ThreadService, build_real_app_state,
};
pub use state::AppState;
