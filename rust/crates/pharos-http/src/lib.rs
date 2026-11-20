//! RFC-007 Stream S4 — HTTP/WS API layer.
//!
//! Mounts `pharos-api` routes and DTOs. Handlers call S1 (Thread) / S2 (Session)
//! service traits. The default `pharos-web` binary wires the real durable
//! backends ([`services::build_real_app_state`]); the clearly named **fake**
//! services in [`services::fake`] remain for tests and the explicit `--fake`
//! flag. Pending-approval snapshots are durable via [`FileApprovalService`]
//! regardless of which backend mode is selected.

pub mod approvals;
pub mod channel_routes;
mod chat_openapi;
mod chat_operations;
pub mod error;
pub mod git_ops;
pub mod github_routes;
pub mod hosts;
mod machine_cpu;
pub mod machine_discovery;
pub mod machine_mesh;
pub mod machine_remote;
pub mod magpie;
pub mod magpie_sessions;
pub mod peer_chat;
pub mod questions;
pub mod router;
pub mod services;
mod session_mesh;
pub mod state;
pub mod surface;
pub mod web_routes;
pub mod ws;

pub use approvals::{APPROVALS_ROUTE, ApprovalsQuery, list_approvals};
pub use pharos_hitl::{migrate_legacy_questionnaire_approvals, migrate_legacy_questionnaire_files};
pub use router::{api_router, api_router_without_webhook, github_webhook_router};
pub use services::{
    ApprovalService, ConfigModeOption, CreateSessionRequest, EventBus, EventSubscriber,
    ExtendedResolveApprovalResponse, FakeEventBus, FakeSessionService, FileApprovalService,
    FileQuestionService, InMemoryApprovalService, InMemoryQuestionService,
    PendingApprovalListResponse, PendingApprovalView, QuestionListResponse, QuestionService,
    QuestionView, RealOptions, RealServiceError, RealSessionService,
    ResolveApprovalDecisionRequest, ResolveApprovalResponse, ResolveQuestionRequest,
    ResolveQuestionResponse, SessionAdapterChoice, SessionCapabilities, SessionConfigPatch,
    SessionConfigView, SessionInteractionsResponse, SessionLifecycleResponse, SessionService,
    build_real_app_state,
};
pub use state::AppState;

pub use pharos_chat::SqliteChatStore;
