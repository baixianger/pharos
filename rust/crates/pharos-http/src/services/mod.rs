//! S1/S2 service traits consumed by HTTP handlers, plus the real
//! implementations used by the default `pharos-web` binary.
//!
//! - [`real`] — durable `pharos-chat` / `pharos-session` backed services
//!   (default binary wiring).
//! - [`fake`] — in-memory stand-ins, only used by tests or the explicit
//!   `--fake` flag; every type is named `Fake*` so they cannot be mistaken for
//!   production backends.

mod approval;
mod attachments;
mod bindings;
pub mod chat;
mod claude_adapter;
mod event_bus;
pub mod fake;
pub mod github;
mod member_settings;
pub mod multi_provider;
pub mod opencode_adapter;
pub mod opencode_http_adapter;
mod persist;
mod question;
mod real;
pub mod real_chat;
mod real_session;
pub mod remote_session;
mod session;
pub(crate) mod session_queue_worker;
pub mod thread_delivery;

pub use approval::{
    AnsweredQuestionView, ApprovalService, ExtendedResolveApprovalResponse, FileApprovalService,
    InMemoryApprovalService, PendingApprovalListResponse, PendingApprovalView,
    ResolveApprovalDecisionRequest, ResolveApprovalResponse,
};
pub use attachments::{
    ALLOWED_CONTENT_TYPES, ATTACHMENTS_DIR, ATTACHMENTS_INDEX_FILE, AttachmentMetadata,
    AttachmentService, FileAttachmentService, InMemoryAttachmentService, UploadedAttachment,
};
pub use bindings::{LEGACY_BINDINGS_FILE, LegacyBindingView, import_legacy_bindings};
pub use claude_adapter::ClaudeCliAdapter;
pub(crate) use claude_adapter::resolve_claude_executable;
pub use event_bus::{EventBus, EventSubscriber};
pub use fake::{FakeEventBus, FakeSessionService};
pub use member_settings::{
    AVATARS_DIR, FileMemberSettingsService, InMemoryMemberSettingsService, MAX_AVATAR_BYTES,
    MEMBER_SETTINGS_FILE, MemberAvatarView, MemberSettingsPatch, MemberSettingsService,
    MemberSettingsView, StoredAvatar,
};
pub use opencode_adapter::OpenCodeCliAdapter;
pub use persist::{StoreError, decode_base64, encode_base64};
pub use question::{
    FileQuestionService, InMemoryQuestionService, QuestionListResponse, QuestionService,
    QuestionView, ResolveQuestionRequest, ResolveQuestionResponse, SessionInteractionsResponse,
};
pub use real::{RealOptions, RealServiceError, SessionAdapterChoice, build_real_app_state};
pub use real_session::RealSessionService;
pub use remote_session::RemoteSessionMergedService;
pub use session::{
    ChannelKanbanBoardResponse, ChannelKanbanCardView, ConfigModeOption,
    CreateChannelKanbanCardRequest, CreateSessionRequest, DIRECTORY_UNREADABLE_PREFIX,
    EnqueueSessionPromptRequest, IDEMPOTENCY_CONFLICT_PREFIX, PatchSessionQueueItemRequest,
    ProviderHookRequest, ProviderHookResponse, SESSION_ACTIVE_PREFIX, SESSION_MODES,
    SessionActivePayload, SessionCapabilities, SessionConfigPatch, SessionConfigView,
    SessionLifecycleResponse, SessionQueueItemView, SessionQueueListResponse, SessionService,
    SuperAgentDispatchRequest, SuperAgentDispatchResponse, UNSUPPORTED_FIELD_PREFIX,
    UNSUPPORTED_OPERATION_PREFIX, UpdateChannelKanbanCardRequest, directory_unreadable_error,
    idempotency_conflict_error, parse_provider_hook_event, session_active_error, standard_modes,
    unsupported_field, unsupported_operation,
};

pub use pharos_chat::SqliteChatStore;
