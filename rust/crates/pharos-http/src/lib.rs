//! RFC-007 Stream S4 — HTTP/WS API layer.
//!
//! Mounts `pharos-api` routes and DTOs. Handlers call S1 (Thread) / S2 (Session)
//! service traits. The `pharos serve` daemon wires the real durable
//! backends ([`services::build_real_app_state`]); the clearly named **fake**
//! services in [`services::fake`] remain for tests. Pending-approval snapshots are durable via [`FileApprovalService`]
//! regardless of which backend mode is selected.

pub mod agent_status;
pub mod approvals;
pub mod channel_routes;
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
pub mod node;
pub mod node_hitl_grants;
pub mod node_directory_mapping;
pub mod node_routes;
pub mod node_lan_authority;
pub mod node_lan;
pub mod peer_chat;
pub mod project_discovery;
pub mod questions;
pub mod router;
pub mod runtime;
pub use pharos_server_http::server_identity;
pub use pharos_server_http::tenant_projects;
pub mod services;
pub mod session_events;
mod session_mesh;
pub mod state;
pub mod surface;
pub mod web_routes;
pub mod ws;

pub use approvals::{APPROVALS_ROUTE, ApprovalsQuery, list_approvals};
pub use node::{NodeOptions, build_node_state, node_session_owner_handler};
pub use pharos_hitl::{migrate_legacy_questionnaire_approvals, migrate_legacy_questionnaire_files};
pub use router::{api_router, api_router_without_webhook, github_webhook_router, node_router};
pub use runtime::NodeRuntime;
pub use services::{
    ApprovalService, ConfigModeOption, CreateSessionRequest, EventBus, EventSubscriber,
    ExtendedResolveApprovalResponse, FakeEventBus, FakeSessionService, FileApprovalService,
    FileQuestionService, InMemoryApprovalService, InMemoryQuestionService, NativeApprovalService,
    NativeQuestionService, PendingApprovalListResponse, PendingApprovalView, QuestionListResponse,
    QuestionService, QuestionView, RealOptions, RealServiceError, RealSessionService,
    ResolveApprovalDecisionRequest, ResolveApprovalResponse, ResolveQuestionRequest,
    ResolveQuestionResponse, SessionAdapterChoice, SessionCapabilities, SessionConfigPatch,
    SessionConfigView, SessionInteractionsResponse, SessionLifecycleResponse, SessionService,
    build_real_app_state,
};
pub use state::{AppState, NodeState};

pub use pharos_chat::SqliteChatStore;

pub use pharos_hitl::{migrate_approval_v1, migrate_question_v1};
