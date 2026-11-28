//! Human-proxy HITL for RFC-007 stream S2.
//!
//! Honest states (unit gate):
//! - webhook HTTP 2xx → [`HitlState::Injected`]
//! - resolve `allowedOnce` / `denied` → terminal decision
//! - 45 minutes without resolve → [`HitlState::Failed`]
//!
//! Live Codex approvals use a **deferred** stdio client (does not auto-accept).
//! Web sessions default to `approvalPolicy=on-request` (only explicit `yolo`
//! suppresses frames) so the web approval/question cards receive real requests.

mod approval_store;
mod approval_v2;
mod channel;
mod codex_hitl;
mod decision;
mod error;
mod native_fence;
mod pending;
mod provider_questions;
mod question_store;
mod question_v2;
mod webhook;

pub use approval_store::{
    APPROVAL_STORE_VERSION, ApprovalRegistry, ApprovalStoreError, PendingApprovalStore,
    PruneReport, RESOLVED_RETENTION_SECS, RecordOutcome, ResolveOutcome, StoredApproval,
    StoredApprovalState, SystemWallClock, WallClock,
};
pub use approval_v2::{ApprovalV2, Entry as NativeApprovalEntry, migrate_approval_v1};
pub use channel::{
    HitlRequest, default_human_requests_dir, msg_test_root, publish_hitl_request, request_markdown,
    write_done_md, write_hitl_request,
};
pub use codex_hitl::{CodexHitlClient, PendingCodexApproval, prepare_hitl_codex_home};
pub use decision::{QuestionnaireAnswer, StoredDecision, validate_decision};
pub use error::HitlError;
pub use native_fence::{Delivery as NativeDelivery, FenceError as NativeFenceError, NativeFence};
pub use pending::{
    HITL_TIMEOUT_SECS, HitlBridge, HitlDecision, HitlPending, HitlState, InstantClock, SystemClock,
};
pub use question_store::{
    PendingQuestionStore, QUESTION_RESOLVED_RETENTION_SECS, QUESTION_STORE_VERSION,
    QuestionPruneReport, QuestionRecordOutcome, QuestionRegistry, QuestionResolveOutcome,
    QuestionStoreError, StoredQuestion, StoredQuestionState,
    migrate_legacy_questionnaire_approvals, migrate_legacy_questionnaire_files,
    question_request_from_legacy, validate_question_response,
};
pub use question_v2::{QuestionV2, Entry as NativeQuestionEntry, migrate_question_v1};
pub use webhook::{
    NotifyResult, WebhookConfig, default_webhook_env_path, load_webhook_config, notify_hitl_request,
};

pub use pharos_api::{
    NativeQuestionRequest, NativeRef, Provider, Question, QuestionAnswerDisposition,
    QuestionInputKind, QuestionIntent, QuestionRequest, QuestionResponse,
    SECRET_ANSWER_PLACEHOLDER, Transport, redact_question_answers, redact_questionnaire_answers,
};
pub use provider_questions::{
    MappedQuestion, QuestionProvider, cursor_argv_lacks_native_questions, find_client_id,
    is_simple_form, map_approval_inbound, map_approval_outbound, map_inbound, map_inbound_auto,
    map_outbound, map_question_inbound, native_ref_for, normalize_frame, question_kinds,
};
