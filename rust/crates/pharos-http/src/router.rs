//! Axum router mounting `pharos-api::routes` over S1/S2 service traits.

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use pharos_api::{
    HealthResponse, PharosApiError, ReplyThreadMessageRequest, SendSessionMessageRequest,
    SendThreadMessageRequest, SessionActivityStatus, SteerSessionRequest, openapi_stub_json,
    routes,
};

use crate::approvals::{APPROVALS_ROUTE, list_approvals};
use crate::error::{ApiError, ApiResult};
use crate::git_ops;
use crate::questions::{
    QUESTIONS_ROUTE, dismiss_stale_question, list_questions, resolve_question, session_interactions,
};
use crate::services::{
    CreateSessionRequest, CreateThreadKanbanCardRequest, CreateThreadRequest,
    ExtendedResolveApprovalResponse, ProviderHookRequest, ResolveApprovalDecisionRequest,
    SuperAgentDispatchRequest, SuperAgentDispatchResponse, UpdateThreadKanbanCardRequest,
};
use crate::state::AppState;
use crate::surface;
use crate::thread_routes;
use crate::web_routes;
use crate::ws::events_ws_handler;

/// Build the HTTP/WS API router without the unauthenticated GitHub webhook route
/// so `pharos-web` can mount Bearer auth only on this router while keeping
/// `/api/v1/github/webhooks` gated by mandatory HMAC-SHA256 verification.
pub fn api_router_without_webhook(state: AppState) -> Router {
    if tokio::runtime::Handle::try_current().is_ok() {
        crate::services::session_queue_worker::spawn(state.clone());
    }
    if state.thread_store.is_some() && tokio::runtime::Handle::try_current().is_ok() {
        crate::services::thread_delivery::spawn_event_driven_wake_replay(state.clone());
    }
    Router::new()
        .route(routes::HEALTH, get(health))
        .route(routes::OPENAPI, get(openapi))
        .route(routes::EVENTS_WS, get(events_ws_handler))
        .route(APPROVALS_ROUTE, get(list_approvals))
        .route(QUESTIONS_ROUTE, get(list_questions))
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/resolve",
            post(resolve_question),
        )
        .route(
            "/api/v1/sessions/{id}/questions/{requestId}/dismiss",
            post(dismiss_stale_question),
        )
        .route(
            "/api/v1/sessions/{id}/interactions",
            get(session_interactions),
        )
        .route("/api/v1/sessions", get(list_sessions).post(create_session))
        .route("/api/v1/agent-instances", get(list_agent_instances))
        .route(
            "/api/v1/sessions/{id}",
            get(get_session).delete(web_routes::delete_session_route),
        )
        .route("/api/v1/sessions/{id}/history", get(session_history))
        .route(
            "/api/v1/sessions/{id}/messages",
            post(web_routes::send_session_message),
        )
        .route("/api/v1/sessions/{id}/steer", post(steer_session))
        .route("/api/v1/sessions/{id}/approval", post(resolve_approval))
        .route("/api/v1/sessions/{id}/progress", get(session_progress))
        .route("/api/v1/threads", get(list_threads).post(create_thread))
        .route("/api/v1/threads/{id}", get(get_thread))
        .route(
            "/api/v1/threads/{id}/messages",
            get(list_thread_messages).post(send_thread_message),
        )
        .route("/api/v1/threads/{id}/reply", post(reply_thread))
        .route("/api/v1/projects", get(list_projects))
        .route("/api/v1/inventory/sessions", get(inventory))
        // --- web-endpoints additions (kept in one block for merge friendliness)
        .route(
            "/api/v1/threads/{id}/members",
            get(web_routes::thread_members),
        )
        .route(
            "/api/v1/threads/{id}/bindings",
            get(web_routes::list_thread_bindings),
        )
        .route(
            "/api/v1/threads/{id}/bindings/{member}",
            get(web_routes::get_thread_binding)
                .put(web_routes::put_thread_binding)
                .delete(web_routes::delete_thread_binding),
        )
        .route(
            "/api/v1/threads/{id}/kanban",
            get(list_thread_kanban).post(create_thread_kanban_card),
        )
        .route(
            "/api/v1/threads/{id}/kanban/{cardId}",
            patch(update_thread_kanban_card).delete(delete_thread_kanban_card),
        )
        .route(
            "/api/v1/threads/{id}/superagent/dispatch",
            post(dispatch_thread_superagent),
        )
        .route(
            "/api/v1/threads/{id}/superagent",
            get(thread_routes::get_thread_superagent_config)
                .put(thread_routes::put_thread_superagent_config),
        )
        .route(
            "/api/v1/threads/{id}/members/{memberId}/messages",
            get(thread_routes::read_thread_messages_for_member),
        )
        .route(
            "/api/v1/threads/{id}/members/{memberId}/ack",
            post(thread_routes::ack_thread_messages_for_member),
        )
        .route(
            "/api/v1/threads/{id}/members/{memberId}/join",
            post(thread_routes::join_thread_member),
        )
        .route(
            "/api/v1/threads/{id}/deliveries",
            get(thread_routes::list_thread_deliveries),
        )
        .route(
            "/api/v1/threads/{id}/deliveries/{messageId}/{memberId}/reconcile",
            post(thread_routes::reconcile_thread_delivery),
        )
        .route(
            "/api/v1/threads/{id}/join-prompt",
            get(thread_routes::get_thread_join_prompt),
        )
        .route(
            "/api/v1/threads/{id}/members/{memberId}/token",
            post(thread_routes::issue_existing_member_token),
        )
        .route(
            "/api/v1/threads/{id}/members/{memberId}/revoke",
            post(thread_routes::revoke_member_tokens),
        )
        .route(
            "/api/v1/threads/{id}/github/repos",
            get(thread_routes::list_thread_github_repos)
                .post(thread_routes::bind_thread_github_repo),
        )
        .route(
            "/api/v1/threads/{id}/github/repos/{host}/{repoId}",
            delete(thread_routes::unbind_thread_github_repo),
        )
        .route(
            "/api/v1/github/webhooks/recover",
            post(thread_routes::recover_github_webhooks),
        )
        .route(
            "/api/v1/sessions/{id}/hooks",
            post(post_session_provider_hook),
        )
        .route(
            "/api/v1/sessions/{id}/config",
            get(web_routes::get_session_config).patch(web_routes::patch_session_config),
        )
        .route("/api/v1/sessions/{id}/stop", post(web_routes::stop_session))
        .route(
            "/api/v1/sessions/{id}/revive",
            post(web_routes::revive_session),
        )
        .route(
            "/api/v1/sessions/{id}/archive",
            post(web_routes::archive_session),
        )
        .route(
            "/api/v1/sessions/{id}/restore",
            post(web_routes::restore_session),
        )
        .route(
            "/api/v1/sessions/{id}/queue",
            get(web_routes::list_session_queue).post(web_routes::enqueue_session_prompt),
        )
        .route(
            "/api/v1/sessions/{id}/queue/drain",
            post(web_routes::drain_session_queue),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}",
            patch(web_routes::update_session_queue_item)
                .delete(web_routes::delete_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/queue/{itemId}/reconcile",
            post(web_routes::reconcile_session_queue_item),
        )
        .route(
            "/api/v1/sessions/{id}/git",
            get(git_ops::get_session_git_status),
        )
        .route(
            "/api/v1/sessions/{id}/git/commit",
            post(git_ops::commit_session_git),
        )
        .route(
            "/api/v1/sessions/{id}/git/push",
            post(git_ops::push_session_git),
        )
        .route(
            "/api/v1/sessions/{id}/git/pr",
            post(git_ops::create_session_pr),
        )
        .route(
            "/api/v1/sessions/{id}/worktree",
            delete(git_ops::delete_session_worktree),
        )
        .route(
            "/api/v1/sessions/{id}/attachments",
            get(web_routes::list_session_attachments).post(web_routes::upload_session_attachment),
        )
        .route("/api/v1/attachments/{id}", get(web_routes::get_attachment))
        .route(
            "/api/v1/attachments/{id}/content",
            get(web_routes::get_attachment_content),
        )
        .route(
            "/api/v1/members/{id}",
            get(web_routes::get_member).patch(web_routes::patch_member),
        )
        .route(
            "/api/v1/members/{id}/avatar",
            get(web_routes::get_member_avatar)
                .put(web_routes::put_member_avatar)
                .delete(web_routes::delete_member_avatar),
        )
        // --- right-panel session-surface routes (REPORT §5.5, Phase 2a)
        .route("/api/v1/sessions/{id}/surface", get(surface::get_surface))
        .route(
            "/api/v1/sessions/{id}/surface/{section}",
            get(surface::get_surface_section),
        )
        .route(
            "/api/v1/sessions/{id}/surface/tree",
            get(surface::get_surface_tree),
        )
        .route(
            "/api/v1/sessions/{id}/surface/content/{artifactId}",
            get(surface::get_surface_content),
        )
        .route(
            "/api/v1/sessions/{id}/surface/images/{imageId}",
            get(surface::get_surface_image),
        )
        .route(
            "/api/v1/sessions/{id}/surface/commands/{commandId}/output",
            get(surface::get_surface_command_output),
        )
        .route(
            "/api/v1/sessions/{id}/surface/stream",
            get(surface::surface_stream_ws),
        )
        .route(
            "/api/v1/sessions/{id}/surface/preview/open",
            post(surface::open_surface_preview),
        )
        .route(
            "/api/v1/sessions/{id}/terminal/{streamId}",
            get(surface::terminal_ws),
        )
        .route("/api/v1/hosts", get(crate::hosts::list_hosts))
        .route("/api/v1/hosts/{hostId}", get(crate::hosts::get_host))
        .route(
            "/api/v1/hosts/{hostId}/agents",
            get(crate::hosts::list_host_agents),
        )
        .route("/api/v1/hosts/{hostId}/fs", get(crate::hosts::list_host_fs))
        .route(
            "/api/v1/hosts/{hostId}/fs/mkdir",
            post(crate::hosts::mkdir_host_fs),
        )
        .route(
            "/api/v1/hosts/{hostId}/worktrees",
            get(crate::hosts::list_host_worktrees),
        )
        .route(
            "/api/v1/machines/{hostId}/usage",
            get(crate::hosts::get_machine_usage),
        )
        .route(
            "/api/v1/machines/{hostId}/sessions",
            get(crate::hosts::list_machine_sessions),
        )
        // Base64 JSON uploads need headroom over the 2 MiB axum default; the
        // handlers enforce the real decoded limits (10 MiB attachment / 512 KiB
        // avatar) and answer 400, not the extractor's opaque 413.
        .layer(axum::extract::DefaultBodyLimit::max(
            web_routes::MAX_ENCODED_BODY_BYTES,
        ))
        .with_state(state)
}

/// Standalone GitHub webhook router authenticated by `X-Hub-Signature-256`
/// HMAC-SHA256 rather than Pharos API Bearer tokens.
pub fn github_webhook_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/github/webhooks",
            post(thread_routes::receive_github_webhook),
        )
        .layer(axum::extract::DefaultBodyLimit::max(
            web_routes::MAX_ENCODED_BODY_BYTES,
        ))
        .with_state(state)
}

/// Build the complete HTTP/WS API router (no static Web UI — that lives in `pharos-web`).
pub fn api_router(state: AppState) -> Router {
    api_router_without_webhook(state.clone()).merge(github_webhook_router(state))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse::ok_meshd())
}

async fn openapi() -> Json<serde_json::Value> {
    let mut doc = openapi_stub_json();
    // Additive: the frozen Phase-0 stub lacks the S2 approval snapshot route.
    if let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) {
        paths.insert(
            APPROVALS_ROUTE.to_string(),
            serde_json::json!({
                "get": {
                    "operationId": "listPendingApprovals",
                    "description": "Durable current pending HITL approvals (page load / WS reconnect snapshot)",
                    "parameters": [
                        {
                            "name": "state",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string", "enum": ["pending"] }
                        },
                        {
                            "name": "sessionId",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string" }
                        }
                    ],
                    "responses": { "200": { "description": "PendingApprovalListResponse" } }
                }
            }),
        );
    }
    // Additive: web-endpoints routes (thread bindings, session config,
    // lifecycle, attachments, member settings). The frozen stub above is not
    // modified.
    if let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) {
        for (path, spec) in web_endpoint_openapi_paths() {
            paths.insert(path, spec);
        }
    }
    // Additive: routes the router has always served but the frozen Phase-0
    // stub omits. Operations are merged into existing path objects so the
    // methods the stub already documents (e.g. `GET /api/v1/sessions`,
    // `GET /api/v1/threads`) stay intact instead of being replaced.
    for (path, method, spec) in router_served_openapi_operations() {
        merge_openapi_operation(&mut doc, path, method, spec);
    }
    Json(doc)
}

/// OpenAPI operations served by [`api_router`] but absent from the frozen stub.
fn router_served_openapi_operations() -> Vec<(&'static str, &'static str, serde_json::Value)> {
    vec![
        (
            "/api/v1/sessions",
            "post",
            serde_json::json!({
                "operationId": "createSession",
                "responses": {
                    "200": {"description": "SessionSummary"},
                    "400": {"description": "invalidRequest"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}",
            "get",
            serde_json::json!({
                "operationId": "getSession",
                "responses": {
                    "200": {"description": "SessionSummary"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}",
            "delete",
            serde_json::json!({
                "operationId": "deleteSession",
                "responses": {
                    "200": {"description": "SessionLifecycleResponse"},
                    "400": {"description": "invalidRequest"},
                    "404": {"description": "sessionNotFound"},
                    "409": {"description": "sessionActive | idempotencyConflict"},
                    "502": {"description": "unsupportedOperation"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/history",
            "get",
            serde_json::json!({
                "operationId": "sessionHistory",
                "responses": {
                    "200": {"description": "CanonicalTurn[]"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/steer",
            "post",
            serde_json::json!({
                "operationId": "steerSession",
                "responses": {
                    "200": {"description": "ok"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/threads",
            "post",
            serde_json::json!({
                "operationId": "createThread",
                "responses": {
                    "200": {"description": "ThreadSummary"},
                    "400": {"description": "invalidRequest"}
                }
            }),
        ),
        (
            "/api/v1/threads/{threadId}",
            "get",
            serde_json::json!({
                "operationId": "getThread",
                "responses": {
                    "200": {"description": "ThreadSummary"},
                    "404": {"description": "threadNotFound"}
                }
            }),
        ),
        (
            "/api/v1/inventory/sessions",
            "get",
            serde_json::json!({
                "operationId": "sessionInventory",
                "responses": {
                    "200": {"description": "Session inventory snapshot"}
                }
            }),
        ),
        (
            "/api/v1/questions",
            "get",
            serde_json::json!({
                "operationId": "listPendingQuestions",
                "description": "Durable pending questions (separate family from approvals)",
                "parameters": [
                    {"name": "state", "in": "query", "required": false, "schema": {"type": "string", "enum": ["pending", "resolved"]}},
                    {"name": "sessionId", "in": "query", "required": false, "schema": {"type": "string"}}
                ],
                "responses": {"200": {"description": "QuestionListResponse"}}
            }),
        ),
        (
            "/api/v1/agent-instances",
            "get",
            serde_json::json!({"operationId":"listAgentInstances", "responses":{"200":{"description":"Configured local ACP instances"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/questions/{requestId}/dismiss",
            "post",
            serde_json::json!({"operationId":"dismissStaleQuestion", "responses":{"200":{"description":"Stale question dismissed without sending an answer"},"409":{"description":"Question is still active"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/questions/{requestId}/resolve",
            "post",
            serde_json::json!({
                "operationId": "resolveQuestion",
                "responses": {
                    "200": {"description": "ResolveQuestionResponse"},
                    "400": {"description": "invalidRequest"},
                    "409": {"description": "conflict (already resolved / expired / not answerable)"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/interactions",
            "get",
            serde_json::json!({
                "operationId": "sessionInteractions",
                "description": "Hydration for page load / reconnect: {approvals, questions}",
                "responses": {
                    "200": {"description": "SessionInteractionsResponse"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/threads/{id}/superagent",
            "get",
            serde_json::json!({
                "operationId": "getThreadSuperAgentConfig",
                "responses": {"200": {"description": "ThreadSuperAgentConfig"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/superagent",
            "put",
            serde_json::json!({
                "operationId": "putThreadSuperAgentConfig",
                "responses": {"200": {"description": "ThreadSuperAgentConfig"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/members/{memberId}/messages",
            "get",
            serde_json::json!({
                "operationId": "readThreadMessagesForMember",
                "responses": {"200": {"description": "ThreadReadPayload"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/members/{memberId}/ack",
            "post",
            serde_json::json!({
                "operationId": "ackThreadMessagesForMember",
                "responses": {"200": {"description": "AckResult"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/members/{memberId}/join",
            "post",
            serde_json::json!({
                "operationId": "joinThreadMember",
                "responses": {"200": {"description": "JoinResult"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/deliveries",
            "get",
            serde_json::json!({
                "operationId": "listThreadDeliveries",
                "responses": {"200": {"description": "WakeDeliveryRecord[]"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/deliveries/{messageId}/{memberId}/reconcile",
            "post",
            serde_json::json!({
                "operationId": "reconcileThreadDelivery",
                "responses": {"200": {"description": "ReconcileResult"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/join-prompt",
            "get",
            serde_json::json!({
                "operationId": "getThreadJoinPrompt",
                "responses": {"200": {"description": "JoinPrompt"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/github/repos",
            "get",
            serde_json::json!({
                "operationId": "listThreadGitHubRepos",
                "responses": {"200": {"description": "ThreadGitHubRepoRecord[]"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/github/repos",
            "post",
            serde_json::json!({
                "operationId": "bindThreadGitHubRepo",
                "responses": {"200": {"description": "ThreadGitHubRepoRecord"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/github/repos/{host}/{repoId}",
            "delete",
            serde_json::json!({
                "operationId": "unbindThreadGitHubRepo",
                "responses": {"200": {"description": "UnbindResult"}}
            }),
        ),
        (
            "/api/v1/sessions/{id}/queue/drain",
            "post",
            serde_json::json!({
                "operationId": "drainSessionQueue",
                "responses": {"200": {"description": "SessionQueueListResponse"}}
            }),
        ),
        (
            "/api/v1/github/webhooks",
            "post",
            serde_json::json!({
                "operationId": "receiveGitHubWebhook",
                "responses": {"200": {"description": "WebhookAck"}}
            }),
        ),
        (
            "/api/v1/github/webhooks/recover",
            "post",
            serde_json::json!({
                "operationId": "recoverGitHubWebhooks",
                "responses": {"200": {"description": "WebhookRecovery"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/members/{memberId}/token",
            "post",
            serde_json::json!({
                "operationId": "issueMemberToken",
                "responses": {"200": {"description": "MemberToken"}}
            }),
        ),
        (
            "/api/v1/threads/{id}/members/{memberId}/revoke",
            "post",
            serde_json::json!({
                "operationId": "revokeMemberTokens",
                "responses": {"200": {"description": "RevokeResponse"}}
            }),
        ),
    ]
}

/// Merge one operation into a path object, creating the path when absent.
fn merge_openapi_operation(
    doc: &mut serde_json::Value,
    path: &str,
    method: &str,
    spec: serde_json::Value,
) {
    let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) else {
        return;
    };
    let entry = paths
        .entry(path.to_string())
        .or_insert_with(|| serde_json::json!({}));
    if let Some(entry) = entry.as_object_mut() {
        entry.insert(method.to_string(), spec);
    }
}

/// OpenAPI path specs for the routes added by the web-endpoints stream.
fn web_endpoint_openapi_paths() -> serde_json::Map<String, serde_json::Value> {
    let mut paths = serde_json::Map::new();
    let mut insert = |path: &str, value: serde_json::Value| {
        paths.insert(path.to_string(), value);
    };
    insert(
        "/api/v1/threads/{threadId}/members",
        serde_json::json!({
            "get": {"operationId": "listThreadMembers", "responses": {"200": {"description": "Thread member views (replica members + bound sessions + settings)"}}}
        }),
    );
    insert(
        "/api/v1/threads/{threadId}/bindings",
        serde_json::json!({
            "get": {"operationId": "listThreadSessionBindings", "responses": {"200": {"description": "{bindings: ThreadBinding[]}"}}}
        }),
    );
    insert(
        "/api/v1/threads/{threadId}/bindings/{member}",
        serde_json::json!({
            "get": {"operationId": "getThreadSessionBinding", "responses": {"200": {"description": "ThreadBinding"}, "404": {"description": "threadBindingNotFound"}}},
            "put": {"operationId": "putThreadSessionBinding", "responses": {"200": {"description": "ThreadBinding"}, "400": {"description": "invalidRequest"}, "404": {"description": "threadNotFound | sessionNotFound"}}},
            "delete": {"operationId": "deleteThreadSessionBinding", "responses": {"200": {"description": "{ok, threadId, member, removed}"}, "404": {"description": "threadBindingNotFound"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/config",
        serde_json::json!({
            "get": {"operationId": "getSessionConfig", "responses": {"200": {"description": "SessionConfigView"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "patch": {"operationId": "patchSessionConfig", "responses": {"200": {"description": "SessionConfigView"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedField"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/stop",
        serde_json::json!({
            "post": {"operationId": "stopSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/revive",
        serde_json::json!({
            "post": {"operationId": "reviveSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/archive",
        serde_json::json!({
            "post": {"operationId": "archiveSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "sessionActive | idempotencyConflict"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/restore",
        serde_json::json!({
            "post": {"operationId": "restoreSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "idempotencyConflict"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/queue",
        serde_json::json!({
            "get": {"operationId": "listSessionQueue", "responses": {"200": {"description": "SessionQueueListResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "post": {"operationId": "enqueueSessionPrompt", "responses": {"200": {"description": "SessionQueueListResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/queue/{itemId}",
        serde_json::json!({
            "patch": {"operationId": "updateSessionQueueItem", "responses": {"200": {"description": "SessionQueueListResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "delete": {"operationId": "deleteSessionQueueItem", "responses": {"200": {"description": "SessionQueueListResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/hooks",
        serde_json::json!({
            "post": {"operationId": "recordSessionProviderHook", "responses": {"200": {"description": "ProviderHookResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/threads/{threadId}/kanban",
        serde_json::json!({
            "get": {"operationId": "listThreadKanbanCards", "responses": {"200": {"description": "ThreadKanbanBoardResponse"}, "404": {"description": "threadNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "post": {"operationId": "createThreadKanbanCard", "responses": {"200": {"description": "ThreadKanbanCardView"}, "400": {"description": "invalidRequest"}, "404": {"description": "threadNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/threads/{threadId}/kanban/{cardId}",
        serde_json::json!({
            "patch": {"operationId": "updateThreadKanbanCard", "responses": {"200": {"description": "ThreadKanbanCardView"}, "400": {"description": "invalidRequest"}, "404": {"description": "threadNotFound | sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "delete": {"operationId": "deleteThreadKanbanCard", "responses": {"200": {"description": "ThreadKanbanBoardResponse"}, "404": {"description": "threadNotFound | sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/threads/{threadId}/superagent/dispatch",
        serde_json::json!({
            "post": {"operationId": "dispatchThreadSuperAgent", "responses": {"200": {"description": "SuperAgentDispatchResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "threadNotFound"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git",
        serde_json::json!({
            "get": {"operationId": "getSessionGitStatus", "responses": {"200": {"description": "SessionGitStatusResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/commit",
        serde_json::json!({
            "post": {"operationId": "commitSessionGit", "responses": {"200": {"description": "SessionGitCommitResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/push",
        serde_json::json!({
            "post": {"operationId": "pushSessionGit", "responses": {"200": {"description": "SessionGitPushResponse"}, "400": {"description": "invalidRequest | noRemote"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/pr",
        serde_json::json!({
            "post": {"operationId": "createSessionPr", "responses": {"200": {"description": "SessionGitPrResponse"}, "400": {"description": "invalidRequest | noRemote"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/worktree",
        serde_json::json!({
            "delete": {"operationId": "deleteSessionWorktree", "responses": {"200": {"description": "SessionWorktreeDeleteResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "worktreeDirty"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/hosts",
        serde_json::json!({
            "get": {"operationId": "listHosts", "responses": {"200": {"description": "HostDescriptor[]"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}",
        serde_json::json!({
            "get": {"operationId": "getHost", "responses": {"200": {"description": "HostDescriptor"}, "404": {"description": "hostNotFound"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/agents",
        serde_json::json!({
            "get": {"operationId": "listHostAgents", "responses": {"200": {"description": "AgentPresence[]"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/fs",
        serde_json::json!({
            "get": {"operationId": "listHostFs", "responses": {"200": {"description": "DirectoryListing"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/fs/mkdir",
        serde_json::json!({
            "post": {"operationId": "mkdirHostFs", "responses": {"200": {"description": "DirectoryEntry"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "409": {"description": "directoryExists"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/worktrees",
        serde_json::json!({
            "get": {"operationId": "listHostWorktrees", "responses": {"200": {"description": "GitWorktree[]"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/machines/{hostId}/usage",
        serde_json::json!({
            "get": {"operationId": "getMachineUsage", "responses": {"200": {"description": "MachineUsageSnapshot"}, "404": {"description": "hostNotFound"}}}
        }),
    );
    insert(
        "/api/v1/machines/{hostId}/sessions",
        serde_json::json!({
            "get": {"operationId": "listMachineSessions", "responses": {"200": {"description": "MachineSessionsResponse"}, "404": {"description": "hostNotFound"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/attachments",
        serde_json::json!({
            "get": {"operationId": "listSessionAttachments", "responses": {"200": {"description": "{attachments: AttachmentMetadata[]}"}, "404": {"description": "sessionNotFound"}}},
            "post": {"operationId": "uploadSessionAttachment", "responses": {"200": {"description": "AttachmentMetadata"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}}}
        }),
    );
    insert(
        "/api/v1/attachments/{attachmentId}",
        serde_json::json!({
            "get": {"operationId": "getAttachment", "responses": {"200": {"description": "AttachmentMetadata"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    insert(
        "/api/v1/attachments/{attachmentId}/content",
        serde_json::json!({
            "get": {"operationId": "getAttachmentContent", "responses": {"200": {"description": "raw bytes"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    insert(
        "/api/v1/members/{memberId}",
        serde_json::json!({
            "get": {"operationId": "getMemberSettings", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}},
            "patch": {"operationId": "patchMemberSettings", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}}
        }),
    );
    insert(
        "/api/v1/members/{memberId}/avatar",
        serde_json::json!({
            "get": {"operationId": "getMemberAvatar", "responses": {"200": {"description": "raw image bytes"}, "404": {"description": "attachmentNotFound"}}},
            "put": {"operationId": "putMemberAvatar", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}},
            "delete": {"operationId": "deleteMemberAvatar", "responses": {"200": {"description": "{ok, memberId}"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    paths
}

#[derive(Debug, Default, serde::Deserialize)]
struct SessionsListQuery {
    #[serde(default)]
    archived: Option<String>,
}

async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<SessionsListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let filter = match query.archived.as_deref().map(str::trim) {
        None | Some("") | Some("false") => pharos_session::ArchivedFilter::HideArchived,
        Some("true") | Some("only") => pharos_session::ArchivedFilter::ArchivedOnly,
        Some("all") => pharos_session::ArchivedFilter::IncludeArchived,
        Some(other) => {
            return Err(ApiError::invalid_request(format!(
                "invalid archived filter `{other}`; expected false, true, only, or all"
            )));
        }
    };
    let sessions = state.sessions.list_sessions_filtered(filter).await?;
    Ok(Json(serde_json::to_value(sessions).expect("serialize")))
}

async fn create_session(
    State(state): State<AppState>,
    Json(body): Json<CreateSessionRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let session = state.sessions.create_session(body).await?;
    Ok(Json(serde_json::to_value(session).expect("serialize")))
}

async fn list_agent_instances(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let inventory = state.sessions.inventory().await?;
    let instances: Vec<_> = inventory
        .status
        .supported_agents
        .iter()
        .filter_map(|agent| agent.strip_prefix("acp:"))
        .map(|id| serde_json::json!({"id": id, "provider": "acp"}))
        .collect();
    Ok(Json(serde_json::json!({"instances": instances})))
}

async fn get_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let session = state.sessions.get_session(&id).await?;
    Ok(Json(serde_json::to_value(session).expect("serialize")))
}

async fn session_history(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let history = state.sessions.list_history(&id).await?;
    Ok(Json(serde_json::to_value(history).expect("serialize")))
}

async fn steer_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SteerSessionRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    state.sessions.steer(&id, body).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn resolve_approval(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ResolveApprovalDecisionRequest>,
) -> ApiResult<Json<ExtendedResolveApprovalResponse>> {
    // The durable snapshot is authoritative: an unknown approval id is not
    // silently "resolved", it is reported as not found.
    let Some(approval) = state.approvals.get(&body.approval_id).await? else {
        return Err(PharosApiError::ApprovalNotFound {
            id: body.approval_id,
        }
        .into());
    };
    if approval.session_id != id {
        return Err(PharosApiError::InvalidRequest {
            message: format!(
                "approval {} belongs to session {}, not {id}",
                body.approval_id, approval.session_id
            ),
        }
        .into());
    }
    if approval.state == "expired" {
        return Err(PharosApiError::Conflict {
            message: format!("approval {} expired", body.approval_id),
        }
        .into());
    }
    let approval_id = body.approval_id.clone();
    // An ACP request belongs to the connection that emitted it. After a
    // process restart that request cannot receive a decision. An explicit
    // rejection/cancellation can dismiss the stale card, but an approval must
    // never be fabricated or sent to a new connection with a recycled ID.
    if approval.state == "pending"
        && approval.native.transport == pharos_api::Transport::AcpStdio
        && matches!(
            body.decision,
            pharos_hitl::StoredDecision::Rejected | pharos_hitl::StoredDecision::Cancelled
        )
        && !state.sessions.has_live_interaction(&approval_id).await
        && state
            .sessions
            .get_session(&id)
            .await
            .is_ok_and(|session| session.status == pharos_api::SessionActivityStatus::Stopped)
    {
        state.approvals.withdraw(&approval_id).await?;
        state
            .events
            .publish(pharos_api::ClientEvent::ApprovalWithdrawn {
                approval_id: approval_id.clone(),
            });
        let queue_state = state.clone();
        let queue_session_id = id.clone();
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_if_ready(&queue_state, &queue_session_id)
                .await;
        });
        return Ok(Json(ExtendedResolveApprovalResponse {
            ok: true,
            approval_id,
            state: "withdrawn".into(),
            decision: body.decision,
            questionnaire_answers: None,
            already_resolved: false,
        }));
    }
    let response = state
        .approvals
        .resolve_with(
            &approval_id,
            body.decision,
            body.questionnaire_answers.clone(),
        )
        .await?;
    if !response.already_resolved {
        // Keep the existing session/adapter decision path; the durable store
        // already recorded the decision so replays are exact no-ops. If the
        // dispatch fails, undo the durable decision: a failed dispatch must not
        // consume the approval silently (retry must be possible).
        if let Err(error) = state
            .sessions
            .resolve_approval_with_native(
                &id,
                &approval_id,
                &approval.native,
                body.decision,
                body.questionnaire_answers.as_deref(),
            )
            .await
        {
            if let Err(revert_error) = state.approvals.revert_decision(&approval_id).await {
                tracing::error!(
                    approval_id = %approval_id,
                    ?revert_error,
                    "failed to revert approval decision after session dispatch error"
                );
            }
            return Err(ApiError::from_capability_error(error));
        }
        crate::services::thread_delivery::replay_pending_wakes_for_session(
            &state,
            &id,
            Some(&approval_id),
        )
        .await;
        let queue_state = state.clone();
        let queue_session_id = id.clone();
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_if_ready(&queue_state, &queue_session_id)
                .await;
        });
    }
    Ok(Json(response))
}

async fn session_progress(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let progress = state.sessions.progress(&id).await?;
    Ok(Json(serde_json::to_value(progress).expect("serialize")))
}

async fn enrich_thread_summary(
    state: &AppState,
    mut summary: pharos_api::ThreadSummary,
) -> pharos_api::ThreadSummary {
    let bindings = state
        .bindings
        .list(&summary.thread_id)
        .await
        .unwrap_or_default();
    summary.member_ids = crate::services::normalize_thread_member_ids(
        summary
            .member_ids
            .into_iter()
            .chain(bindings.into_iter().map(|binding| binding.member)),
    );
    summary
}

async fn list_threads(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let raw = state.threads.list_threads().await?;
    let mut threads = Vec::with_capacity(raw.len());
    for summary in raw {
        threads.push(enrich_thread_summary(&state, summary).await);
    }
    Ok(Json(serde_json::to_value(threads).expect("serialize")))
}

async fn create_thread(
    State(state): State<AppState>,
    Json(body): Json<CreateThreadRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let thread = enrich_thread_summary(&state, state.threads.create_thread(body).await?).await;
    Ok(Json(serde_json::to_value(thread).expect("serialize")))
}

async fn get_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let thread = enrich_thread_summary(&state, state.threads.get_thread(&id).await?).await;
    Ok(Json(serde_json::to_value(thread).expect("serialize")))
}

async fn list_thread_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let messages = state.threads.list_messages(&id).await?;
    Ok(Json(serde_json::to_value(messages).expect("serialize")))
}

async fn send_thread_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SendThreadMessageRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(store) = state.thread_store.as_ref() {
        // Ensure any bindings stored in `state.bindings` are mirrored in SQLite
        // before the atomic message + delivery transaction runs.
        if let Ok(existing) = store.list_bindings(&id)
            && existing.is_empty()
            && let Ok(legacy_bindings) = state.bindings.list(&id).await
        {
            for b in legacy_bindings {
                let (host_id, _) =
                    crate::services::thread_delivery::split_session_host(&b.session_id);
                let _ = store.upsert_binding(
                    &id,
                    &b.member,
                    host_id,
                    b.agent_type.as_deref().unwrap_or(""),
                    &b.session_id,
                );
            }
        }
        let sender = pharos_thread::SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        };
        let res = store
            .send_message_with_deliveries(
                &id,
                &sender,
                body,
                None,
                true,
                pharos_thread::DEFAULT_MAX_AUTO_HOPS,
            )
            .map_err(|err| {
                let api_err = match err {
                    pharos_thread::ThreadError::NotFound(tid) => {
                        PharosApiError::ThreadNotFound { id: tid }
                    }
                    pharos_thread::ThreadError::InvalidRequest(message) => {
                        PharosApiError::InvalidRequest { message }
                    }
                    other => PharosApiError::OperationFailed {
                        message: other.to_string(),
                    },
                };
                ApiError::from(api_err)
            })?;
        let mut message = res.message;
        message.timestamp = crate::services::real_thread::normalize_timestamp(&message.timestamp);
        state
            .events
            .publish(pharos_api::ClientEvent::ThreadMessageReceived {
                thread_message: message.clone(),
            });
        let sa_cfg = store.get_superagent_config(&id).ok();
        for del in res.deliveries {
            let is_sa = sa_cfg
                .as_ref()
                .and_then(|c| c.member_id.as_deref())
                .is_some_and(|m| m == del.member_id);
            let state_clone = state.clone();
            tokio::spawn(async move {
                let _ = crate::services::thread_delivery::deliver_single_wake(
                    &state_clone,
                    &del,
                    is_sa,
                )
                .await;
            });
        }
        return Ok(Json(serde_json::to_value(message).expect("serialize")));
    }

    let message = state.threads.send_message(&id, body).await?;
    let bindings = state.bindings.list(&id).await.unwrap_or_default();
    let targets: Vec<_> = if !message.target_member_ids.is_empty() {
        bindings
            .into_iter()
            .filter(|b| {
                b.member != "human"
                    && message
                        .target_member_ids
                        .iter()
                        .any(|target| target == &b.member)
            })
            .collect()
    } else {
        let non_human: Vec<_> = bindings
            .into_iter()
            .filter(|b| b.member != "human")
            .collect();
        if non_human.len() == 1 {
            non_human
        } else {
            Vec::new()
        }
    };

    for binding in targets {
        // A new prompt must not bypass an outstanding human decision. The
        // Thread message is already stored; delivery remains unverified.
        let approvals = state
            .approvals
            .list_pending(Some(binding.session_id.clone()))
            .await;
        let questions = state
            .questions
            .list_pending(Some(binding.session_id.clone()))
            .await;
        let status = state.sessions.get_session(&binding.session_id).await;
        if !matches!(approvals, Ok(items) if items.is_empty())
            || !matches!(questions, Ok(items) if items.is_empty())
            || !matches!(&status, Ok(session) if session.status != pharos_api::SessionActivityStatus::NeedsHuman)
                && !matches!(&status, Err(PharosApiError::SessionNotFound { .. }))
        {
            continue;
        }
        if let Ok(turn) = state
            .sessions
            .send_message(
                &binding.session_id,
                SendSessionMessageRequest {
                    text: message.text.clone(),
                    request_id: None,
                },
            )
            .await
        {
            let Some(reply_text) = thread_reply_text(&turn.assistant_text) else {
                continue;
            };
            let _ = state
                .threads
                .reply(
                    &id,
                    ReplyThreadMessageRequest {
                        as_member: binding.member,
                        text: reply_text,
                        message_id: Some(message.id.clone()),
                        target_member_ids: Vec::new(),
                        idempotency_key: None,
                    },
                )
                .await;
        }
    }

    Ok(Json(serde_json::to_value(message).expect("serialize")))
}

fn thread_reply_text(lines: &[String]) -> Option<String> {
    let result = lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!result.is_empty()).then_some(result)
}

fn join_turn_assistant_text(lines: &[String]) -> String {
    let joined = lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if joined.is_empty() {
        "completed".to_owned()
    } else {
        joined
    }
}

async fn post_session_provider_hook(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ProviderHookRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let response = state
        .sessions
        .record_provider_hook(&id, body)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(response).expect("serialize")))
}

async fn list_thread_kanban(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let _ = state.threads.get_thread(&id).await?;
    let board = state
        .sessions
        .list_thread_kanban_cards(&id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(board).expect("serialize")))
}

async fn create_thread_kanban_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<CreateThreadKanbanCardRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let _ = state.threads.get_thread(&id).await?;
    let card = state
        .sessions
        .create_thread_kanban_card(&id, body)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(card).expect("serialize")))
}

async fn update_thread_kanban_card(
    State(state): State<AppState>,
    Path((id, card_id)): Path<(String, String)>,
    Json(body): Json<UpdateThreadKanbanCardRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let _ = state.threads.get_thread(&id).await?;
    let card = state
        .sessions
        .update_thread_kanban_card(&id, &card_id, body)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(card).expect("serialize")))
}

async fn delete_thread_kanban_card(
    State(state): State<AppState>,
    Path((id, card_id)): Path<(String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let _ = state.threads.get_thread(&id).await?;
    let board = state
        .sessions
        .delete_thread_kanban_card(&id, &card_id)
        .await
        .map_err(ApiError::from_capability_error)?;
    Ok(Json(serde_json::to_value(board).expect("serialize")))
}

async fn dispatch_thread_superagent(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SuperAgentDispatchRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let thread = state.threads.get_thread(&id).await?;
    let objective = body.objective.trim().to_owned();
    if objective.is_empty() {
        return Err(ApiError::from(PharosApiError::InvalidRequest {
            message: "objective must not be empty".into(),
        }));
    }
    let max_rounds = body.max_rounds.unwrap_or(1);
    if !(1..=5).contains(&max_rounds) {
        return Err(ApiError::from(PharosApiError::InvalidRequest {
            message: "maxRounds must be between 1 and 5".into(),
        }));
    }

    let mut task_titles: Vec<String> = body
        .tasks
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    if task_titles.is_empty() {
        task_titles = objective
            .split([';', '\n'])
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .collect();
    }
    if task_titles.is_empty() {
        task_titles.push(objective.clone());
    }

    let bindings = state.bindings.list(&id).await.unwrap_or_default();
    let agent_bindings: Vec<_> = bindings
        .into_iter()
        .filter(|b| b.member != "human")
        .collect();
    let target_member_ids: Vec<String> = agent_bindings
        .iter()
        .map(|b| b.member.clone())
        .filter(|m| thread.member_ids.iter().any(|tm| tm == m))
        .collect();

    let objective_msg = state
        .threads
        .send_message(
            &id,
            SendThreadMessageRequest {
                text: objective.clone(),
                reply_to_message_id: None,
                target_member_ids,
                idempotency_key: None,
            },
        )
        .await?;

    let mut created_cards = Vec::with_capacity(task_titles.len());
    for (idx, title) in task_titles.into_iter().enumerate() {
        let assigned = if agent_bindings.is_empty() {
            None
        } else {
            Some(&agent_bindings[idx % agent_bindings.len()])
        };
        let card = state
            .sessions
            .create_thread_kanban_card(
                &id,
                CreateThreadKanbanCardRequest {
                    title,
                    status: Some("backlog".into()),
                    assignee_member_id: assigned.map(|b| b.member.clone()),
                    session_id: assigned.map(|b| b.session_id.clone()),
                    blocker_reason: None,
                },
            )
            .await
            .map_err(ApiError::from_capability_error)?;
        created_cards.push(card);
    }

    let mut rounds_executed: u32 = 0;
    let mut dispatched_count: usize = 0;
    let mut completed_count: usize = 0;
    let mut blocked_count: usize = 0;
    let mut backlog_count: usize = 0;
    let mut final_cards = Vec::with_capacity(created_cards.len());

    for card in created_cards {
        let Some(session_id) = card.session_id.clone() else {
            backlog_count += 1;
            final_cards.push(card);
            continue;
        };
        if rounds_executed >= max_rounds {
            backlog_count += 1;
            final_cards.push(card);
            continue;
        }
        rounds_executed += 1;

        let pre_status = state
            .sessions
            .get_session(&session_id)
            .await
            .ok()
            .map(|s| s.status);
        if pre_status == Some(SessionActivityStatus::NeedsHuman) {
            let updated = state
                .sessions
                .update_thread_kanban_card(
                    &id,
                    &card.card_id,
                    UpdateThreadKanbanCardRequest {
                        status: Some("blocked".into()),
                        blocker_reason: Some("Session requires human input".into()),
                        ..Default::default()
                    },
                )
                .await
                .map_err(ApiError::from_capability_error)?;
            blocked_count += 1;
            final_cards.push(updated);
            continue;
        }

        let in_prog = state
            .sessions
            .update_thread_kanban_card(
                &id,
                &card.card_id,
                UpdateThreadKanbanCardRequest {
                    status: Some("in_progress".into()),
                    ..Default::default()
                },
            )
            .await
            .map_err(ApiError::from_capability_error)?;
        dispatched_count += 1;

        if let Some(store) = state.thread_store.as_ref() {
            let Some(assignee) = in_prog.assignee_member_id.clone() else {
                let updated = state
                    .sessions
                    .update_thread_kanban_card(
                        &id,
                        &in_prog.card_id,
                        UpdateThreadKanbanCardRequest {
                            status: Some("blocked".into()),
                            blocker_reason: Some(
                                "SuperAgent card has no assignee_member_id".into(),
                            ),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(ApiError::from_capability_error)?;
                blocked_count += 1;
                final_cards.push(updated);
                continue;
            };
            match store.reply_message_with_deliveries(
                &id,
                ReplyThreadMessageRequest {
                    as_member: "superagent".into(),
                    text: format!("[Task {}] {}", in_prog.card_id, in_prog.title),
                    message_id: Some(objective_msg.id.clone()),
                    target_member_ids: vec![assignee],
                    idempotency_key: None,
                },
                pharos_thread::DEFAULT_MAX_AUTO_HOPS,
            ) {
                Ok(outcome) => {
                    let mut dispatched_msg = outcome.message.clone();
                    dispatched_msg.timestamp = crate::services::real_thread::normalize_timestamp(
                        &dispatched_msg.timestamp,
                    );
                    state
                        .events
                        .publish(pharos_api::ClientEvent::ThreadMessageReceived {
                            thread_message: dispatched_msg,
                        });
                    let empty_deliveries = outcome.deliveries.is_empty();
                    let exhausted = outcome.exhausted_reason.clone();
                    let sa_cfg = store.get_superagent_config(&id).ok();
                    for del in outcome.deliveries {
                        let is_sa = sa_cfg
                            .as_ref()
                            .and_then(|c| c.member_id.as_deref())
                            .is_some_and(|m| m == del.member_id);
                        let state_clone = state.clone();
                        tokio::spawn(async move {
                            let _ = crate::services::thread_delivery::deliver_single_wake(
                                &state_clone,
                                &del,
                                is_sa,
                            )
                            .await;
                        });
                    }
                    let card_out = if empty_deliveries {
                        blocked_count += 1;
                        state
                            .sessions
                            .update_thread_kanban_card(
                                &id,
                                &in_prog.card_id,
                                UpdateThreadKanbanCardRequest {
                                    status: Some("blocked".into()),
                                    blocker_reason: exhausted.or_else(|| {
                                        Some("no_bound_target_session_delivery".into())
                                    }),
                                    ..Default::default()
                                },
                            )
                            .await
                            .unwrap_or(in_prog)
                    } else {
                        // Do NOT increment `completed_count` on async dispatch:
                        // only an observable execution result counts as completed.
                        in_prog
                    };
                    final_cards.push(card_out);
                }
                Err(error) => {
                    let updated = state
                        .sessions
                        .update_thread_kanban_card(
                            &id,
                            &in_prog.card_id,
                            UpdateThreadKanbanCardRequest {
                                status: Some("blocked".into()),
                                blocker_reason: Some(error.to_string()),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(ApiError::from_capability_error)?;
                    blocked_count += 1;
                    final_cards.push(updated);
                }
            }
            continue;
        }

        match state
            .sessions
            .send_message(
                &session_id,
                SendSessionMessageRequest {
                    text: in_prog.title.clone(),
                    request_id: None,
                },
            )
            .await
        {
            Ok(turn) => {
                let post_status = state
                    .sessions
                    .get_session(&session_id)
                    .await
                    .ok()
                    .map(|s| s.status);
                if post_status == Some(SessionActivityStatus::NeedsHuman) {
                    let updated = state
                        .sessions
                        .update_thread_kanban_card(
                            &id,
                            &in_prog.card_id,
                            UpdateThreadKanbanCardRequest {
                                status: Some("blocked".into()),
                                blocker_reason: Some("Session requires human input".into()),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(ApiError::from_capability_error)?;
                    blocked_count += 1;
                    final_cards.push(updated);
                } else {
                    let reply_text = join_turn_assistant_text(&turn.assistant_text);
                    if let Some(assignee) = in_prog.assignee_member_id.as_deref() {
                        let _ = state
                            .threads
                            .reply(
                                &id,
                                ReplyThreadMessageRequest {
                                    as_member: assignee.to_owned(),
                                    text: format!("[{}] {reply_text}", in_prog.title),
                                    message_id: Some(objective_msg.id.clone()),
                                    target_member_ids: Vec::new(),
                                    idempotency_key: None,
                                },
                            )
                            .await;
                    }
                    let updated = state
                        .sessions
                        .update_thread_kanban_card(
                            &id,
                            &in_prog.card_id,
                            UpdateThreadKanbanCardRequest {
                                status: Some("done".into()),
                                blocker_reason: Some(String::new()),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(ApiError::from_capability_error)?;
                    completed_count += 1;
                    final_cards.push(updated);
                }
            }
            Err(error) => {
                let updated = state
                    .sessions
                    .update_thread_kanban_card(
                        &id,
                        &in_prog.card_id,
                        UpdateThreadKanbanCardRequest {
                            status: Some("blocked".into()),
                            blocker_reason: Some(format!("{error:?}")),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(ApiError::from_capability_error)?;
                blocked_count += 1;
                final_cards.push(updated);
            }
        }
    }

    let summary_text = format!(
        "SuperAgent summary ({rounds_executed}/{max_rounds} rounds): dispatched={dispatched_count}, completed={completed_count}, blocked={blocked_count}, backlog={backlog_count}"
    );
    let summary_message_id = if let Some(store) = state.thread_store.as_ref() {
        let outcome = store
            .reply_message_with_deliveries(
                &id,
                ReplyThreadMessageRequest {
                    as_member: "superagent".into(),
                    text: summary_text,
                    message_id: Some(objective_msg.id),
                    target_member_ids: Vec::new(),
                    idempotency_key: None,
                },
                pharos_thread::DEFAULT_MAX_AUTO_HOPS,
            )
            .map_err(|err| {
                ApiError::from(PharosApiError::OperationFailed {
                    message: err.to_string(),
                })
            })?;
        let mut msg = outcome.message.clone();
        msg.timestamp = crate::services::real_thread::normalize_timestamp(&msg.timestamp);
        state
            .events
            .publish(pharos_api::ClientEvent::ThreadMessageReceived {
                thread_message: msg.clone(),
            });
        msg.id
    } else {
        state
            .threads
            .reply(
                &id,
                ReplyThreadMessageRequest {
                    as_member: "superagent".into(),
                    text: summary_text,
                    message_id: Some(objective_msg.id),
                    target_member_ids: Vec::new(),
                    idempotency_key: None,
                },
            )
            .await?
            .reply_id
    };

    let payload = SuperAgentDispatchResponse {
        thread_id: id,
        objective,
        max_rounds,
        rounds_executed,
        summary_message_id,
        cards: final_cards,
    };
    Ok(Json(serde_json::to_value(payload).expect("serialize")))
}

async fn reply_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ReplyThreadMessageRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(store) = state.thread_store.as_ref() {
        let as_member = body.as_member.trim().to_string();
        if as_member == "human" {
            crate::thread_routes::require_admin_caller(&headers)?;
        } else {
            let token = headers
                .get("x-pharos-member-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let valid = !token.is_empty()
                && store
                    .verify_member_token(&id, &as_member, token)
                    .unwrap_or(false);
            if !valid {
                return Err(ApiError::Web {
                    status: axum::http::StatusCode::FORBIDDEN,
                    code: "forbiddenMemberToken",
                    message: format!(
                        "valid X-Pharos-Member-Token required for member `{as_member}`"
                    ),
                    field: Some("asMember".to_string()),
                });
            }
        }
        let outcome = store
            .reply_message_with_deliveries(&id, body, pharos_thread::DEFAULT_MAX_AUTO_HOPS)
            .map_err(|err| {
                let api_err = match err {
                    pharos_thread::ThreadError::NotFound(tid) => {
                        PharosApiError::ThreadNotFound { id: tid }
                    }
                    pharos_thread::ThreadError::InvalidRequest(message) => {
                        PharosApiError::InvalidRequest { message }
                    }
                    other => PharosApiError::OperationFailed {
                        message: other.to_string(),
                    },
                };
                ApiError::from(api_err)
            })?;
        let mut msg = outcome.message.clone();
        msg.timestamp = crate::services::real_thread::normalize_timestamp(&msg.timestamp);
        state
            .events
            .publish(pharos_api::ClientEvent::ThreadMessageReceived {
                thread_message: msg.clone(),
            });
        let sa_cfg = store.get_superagent_config(&id).ok();
        for del in outcome.deliveries {
            let is_sa = sa_cfg
                .as_ref()
                .and_then(|c| c.member_id.as_deref())
                .is_some_and(|m| m == del.member_id);
            let state_clone = state.clone();
            tokio::spawn(async move {
                let _ = crate::services::thread_delivery::deliver_single_wake(
                    &state_clone,
                    &del,
                    is_sa,
                )
                .await;
            });
        }
        let reply = pharos_api::ReplyThreadMessageResponse {
            ok: true,
            thread: id,
            as_member,
            reply_id: msg.id,
            reply_to: msg.reply_to.map(|r| r.message_id).unwrap_or_default(),
        };
        return Ok(Json(serde_json::to_value(reply).expect("serialize")));
    }

    let response = state.threads.reply(&id, body).await?;
    Ok(Json(serde_json::to_value(response).expect("serialize")))
}

async fn list_projects(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let projects = state.sessions.list_projects().await?;
    Ok(Json(serde_json::to_value(projects).expect("serialize")))
}

async fn inventory(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let snap = state.sessions.inventory().await?;
    Ok(Json(serde_json::to_value(snap).expect("serialize")))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use pharos_api::{
        ApprovalDecision, ApprovalKind, ApprovalRequest, ClientEvent, NativeRef, Provider,
        Question, QuestionAnswerDisposition, QuestionRequest, Transport,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::*;
    use crate::services::{
        EventBus, FakeSessionService, FakeThreadService, FileApprovalService, SessionService,
    };

    #[test]
    fn empty_assistant_output_cannot_become_a_thread_reply() {
        assert_eq!(thread_reply_text(&[]), None);
        assert_eq!(thread_reply_text(&["  ".into(), "\n".into()]), None);
        assert_eq!(
            thread_reply_text(&[" hello ".into(), "world".into()]),
            Some("hello\nworld".into())
        );
    }

    fn fake_state(approvals: Arc<dyn crate::services::ApprovalService>) -> AppState {
        let events = EventBus::new(32);
        let threads = Arc::new(FakeThreadService::new(events.clone()));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        AppState::with_approvals(threads, sessions, events, approvals)
    }

    fn test_app() -> Router {
        let events = EventBus::new(32);
        let threads = Arc::new(FakeThreadService::new(events.clone()));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        api_router(AppState::new(threads, sessions, events))
    }

    fn approval(approval_id: &str, session_id: &str) -> ApprovalRequest {
        ApprovalRequest {
            approval_id: approval_id.into(),
            session_id: session_id.into(),
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "approval/request"),
            kind: ApprovalKind::ToolPermission {
                tool_name: "shell".into(),
                params: json!({ "command": "printf PHAROS_HITL_OK" }),
                explanation: None,
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
        }
    }

    fn file_service(dir: &TempDir) -> Arc<dyn crate::services::ApprovalService> {
        Arc::new(
            FileApprovalService::open(dir.path().join("pending-approvals.json"))
                .expect("open approval store"),
        )
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        (status, body_json(response).await)
    }

    async fn post(
        app: &Router,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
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
    async fn health_ok() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["ok"], true);
        assert_eq!(json["contractsVersion"], "0.1.0");
        assert_eq!(json["service"], "pharos-meshd");
    }

    #[tokio::test]
    async fn openapi_stub_served() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["openapi"], "3.0.3");
        assert_eq!(json["info"]["version"], "0.1.0");
        assert!(json["paths"].get("/health").is_some());
        assert!(json["paths"].get(APPROVALS_ROUTE).is_some());
    }

    /// `/openapi.json` must document every route `api_router` serves. This list
    /// is written out by hand on purpose: it is the independent check that a
    /// newly mounted route was not forgotten in the stub.
    #[tokio::test]
    async fn openapi_lists_every_router_served_route() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        let expected: &[(&str, &str)] = &[
            ("/health", "get"),
            ("/api/v1/events", "get"),
            ("/api/v1/approvals", "get"),
            ("/api/v1/questions", "get"),
            (
                "/api/v1/sessions/{sessionId}/questions/{requestId}/resolve",
                "post",
            ),
            ("/api/v1/sessions/{sessionId}/interactions", "get"),
            ("/api/v1/sessions", "get"),
            ("/api/v1/sessions", "post"),
            ("/api/v1/sessions/{sessionId}", "get"),
            ("/api/v1/sessions/{sessionId}/history", "get"),
            ("/api/v1/sessions/{sessionId}/messages", "post"),
            ("/api/v1/sessions/{sessionId}/steer", "post"),
            ("/api/v1/sessions/{sessionId}/approval", "post"),
            ("/api/v1/sessions/{sessionId}/progress", "get"),
            ("/api/v1/sessions/{sessionId}/config", "get"),
            ("/api/v1/sessions/{sessionId}/config", "patch"),
            ("/api/v1/sessions/{sessionId}", "delete"),
            ("/api/v1/sessions/{sessionId}/stop", "post"),
            ("/api/v1/sessions/{sessionId}/revive", "post"),
            ("/api/v1/sessions/{sessionId}/archive", "post"),
            ("/api/v1/sessions/{sessionId}/restore", "post"),
            ("/api/v1/sessions/{sessionId}/queue", "get"),
            ("/api/v1/sessions/{sessionId}/queue", "post"),
            ("/api/v1/sessions/{sessionId}/queue/{itemId}", "patch"),
            ("/api/v1/sessions/{sessionId}/queue/{itemId}", "delete"),
            ("/api/v1/sessions/{sessionId}/hooks", "post"),
            ("/api/v1/sessions/{sessionId}/git", "get"),
            ("/api/v1/sessions/{sessionId}/git/commit", "post"),
            ("/api/v1/sessions/{sessionId}/git/push", "post"),
            ("/api/v1/sessions/{sessionId}/git/pr", "post"),
            ("/api/v1/sessions/{sessionId}/worktree", "delete"),
            ("/api/v1/sessions/{sessionId}/attachments", "get"),
            ("/api/v1/sessions/{sessionId}/attachments", "post"),
            ("/api/v1/attachments/{attachmentId}", "get"),
            ("/api/v1/attachments/{attachmentId}/content", "get"),
            ("/api/v1/threads", "get"),
            ("/api/v1/threads", "post"),
            ("/api/v1/threads/{threadId}", "get"),
            ("/api/v1/threads/{threadId}/messages", "get"),
            ("/api/v1/threads/{threadId}/messages", "post"),
            ("/api/v1/threads/{threadId}/reply", "post"),
            ("/api/v1/threads/{threadId}/members", "get"),
            ("/api/v1/threads/{threadId}/bindings", "get"),
            ("/api/v1/threads/{threadId}/bindings/{member}", "get"),
            ("/api/v1/threads/{threadId}/bindings/{member}", "put"),
            ("/api/v1/threads/{threadId}/bindings/{member}", "delete"),
            ("/api/v1/threads/{threadId}/kanban", "get"),
            ("/api/v1/threads/{threadId}/kanban", "post"),
            ("/api/v1/threads/{threadId}/kanban/{cardId}", "patch"),
            ("/api/v1/threads/{threadId}/kanban/{cardId}", "delete"),
            ("/api/v1/threads/{threadId}/superagent/dispatch", "post"),
            ("/api/v1/members/{memberId}", "get"),
            ("/api/v1/members/{memberId}", "patch"),
            ("/api/v1/members/{memberId}/avatar", "get"),
            ("/api/v1/members/{memberId}/avatar", "put"),
            ("/api/v1/members/{memberId}/avatar", "delete"),
            ("/api/v1/projects", "get"),
            ("/api/v1/inventory/sessions", "get"),
            // Right-panel session-surface routes: the frozen Phase-0 stub
            // already documents all nine, so they must stay documented.
            ("/api/v1/sessions/{sessionId}/surface", "get"),
            ("/api/v1/sessions/{sessionId}/surface/{section}", "get"),
            ("/api/v1/sessions/{sessionId}/surface/tree", "get"),
            (
                "/api/v1/sessions/{sessionId}/surface/content/{artifactId}",
                "get",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/images/{imageId}",
                "get",
            ),
            (
                "/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output",
                "get",
            ),
            ("/api/v1/sessions/{sessionId}/surface/stream", "get"),
            ("/api/v1/sessions/{sessionId}/terminal/{streamId}", "get"),
            ("/api/v1/sessions/{sessionId}/surface/preview/open", "post"),
            ("/api/v1/hosts", "get"),
            ("/api/v1/hosts/{hostId}", "get"),
            ("/api/v1/hosts/{hostId}/agents", "get"),
            ("/api/v1/hosts/{hostId}/fs", "get"),
            ("/api/v1/hosts/{hostId}/fs/mkdir", "post"),
            ("/api/v1/hosts/{hostId}/worktrees", "get"),
            ("/api/v1/machines/{hostId}/usage", "get"),
            ("/api/v1/machines/{hostId}/sessions", "get"),
        ];
        for (path, method) in expected {
            let documented = json["paths"]
                .get(*path)
                .and_then(|operations| operations.get(*method))
                .is_some();
            assert!(
                documented,
                "/openapi.json is missing {method} {path}; add it to router_served_openapi_operations()"
            );
        }
    }

    #[tokio::test]
    async fn fake_threads_list() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/threads")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert!(
            json.as_array()
                .unwrap()
                .iter()
                .any(|t| t["threadId"] == "fake-thread-1")
        );
    }

    #[tokio::test]
    async fn fake_thread_not_found() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/threads/missing")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "threadNotFound");
        assert_eq!(json["contractsVersion"], "0.1.0");
    }

    #[tokio::test]
    async fn session_lifecycle_archive_filter_restore_delete_and_conflicts() {
        let events = EventBus::new(32);
        let threads = Arc::new(FakeThreadService::new(events.clone()));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let app = api_router(AppState::new(threads, sessions.clone(), events));

        let (bad_status, bad_body) = get(&app, "/api/v1/sessions?archived=bogus").await;
        assert_eq!(bad_status, StatusCode::BAD_REQUEST);
        assert_eq!(bad_body["error"]["code"], "invalidRequest");

        let (blank_status, blank_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "   " }),
        )
        .await;
        assert_eq!(blank_status, StatusCode::BAD_REQUEST);
        assert_eq!(blank_body["error"]["code"], "invalidRequest");

        // Archive idle session.
        let (arc_status, arc_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1" }),
        )
        .await;
        assert_eq!(arc_status, StatusCode::OK);
        assert_eq!(arc_body["applied"], true);
        assert_eq!(arc_body["archived"], true);

        // Idempotent replay with same key & options.
        let (replay_status, replay_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1" }),
        )
        .await;
        assert_eq!(replay_status, StatusCode::OK);
        assert_eq!(replay_body["applied"], false);

        // Same key with mismatched payload triggers 409 idempotencyConflict.
        let (conflict_status, conflict_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-1", "stopActivity": true }),
        )
        .await;
        assert_eq!(conflict_status, StatusCode::CONFLICT);
        assert_eq!(conflict_body["error"]["code"], "idempotencyConflict");

        // ?archived filter checks
        let (_, active_list) = get(&app, "/api/v1/sessions").await;
        assert!(
            active_list
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["sessionId"] != "fake-session-1")
        );
        let (_, only_archived) = get(&app, "/api/v1/sessions?archived=true").await;
        assert!(
            only_archived
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["sessionId"] == "fake-session-1")
        );
        let (_, all_list) = get(&app, "/api/v1/sessions?archived=all").await;
        assert!(
            all_list
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["sessionId"] == "fake-session-1")
        );

        // Restore session.
        let (rest_status, rest_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/restore",
            serde_json::json!({ "idempotencyKey": "rest-1" }),
        )
        .await;
        assert_eq!(rest_status, StatusCode::OK);
        assert_eq!(rest_body["applied"], true);
        assert_eq!(rest_body["archived"], false);

        // Mark session working -> archive refuses with 409 sessionActive unless stopActivity: true.
        sessions
            .set_status("fake-session-1", pharos_api::SessionActivityStatus::Working)
            .await
            .unwrap();
        let (active_err_status, active_err_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-while-working" }),
        )
        .await;
        assert_eq!(active_err_status, StatusCode::CONFLICT);
        assert_eq!(active_err_body["error"]["code"], "sessionActive");

        let (force_status, force_body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-force", "stopActivity": true }),
        )
        .await;
        assert_eq!(force_status, StatusCode::OK);
        assert_eq!(force_body["archived"], true);

        // Delete requires matching confirmSessionId.
        let missing_confirm = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/v1/sessions/fake-session-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_confirm.status(), StatusCode::BAD_REQUEST);

        let del_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/v1/sessions/fake-session-1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "idempotencyKey": "del-1",
                            "confirmSessionId": "fake-session-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_ok.status(), StatusCode::OK);
        let del_json = body_json(del_ok).await;
        assert_eq!(del_json["applied"], true);

        // Deleted session becomes 404 everywhere.
        let (get_after_del, err_after_del) = get(&app, "/api/v1/sessions/fake-session-1").await;
        assert_eq!(get_after_del, StatusCode::NOT_FOUND);
        assert_eq!(err_after_del["error"]["code"], "sessionNotFound");

        let (arch_after_del, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/archive",
            serde_json::json!({ "idempotencyKey": "arch-after-del" }),
        )
        .await;
        assert_eq!(arch_after_del, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn hosts_agents_fs_mkdir_worktrees_and_new_session_intent() {
        let events = EventBus::new(32);
        let threads = Arc::new(FakeThreadService::new(events.clone()));
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.upsert_host(pharos_api::HostDescriptor {
            host_id: "remote-down".into(),
            display_name: "Remote Offline".into(),
            hostname: Some("remote.internal".into()),
            platform: Some("linux".into()),
            arch: Some("x86_64".into()),
            roles: vec!["worker".into()],
            agents: Vec::new(),
            reachable: false,
            last_seen_at: None,
            is_this_host: false,
        });
        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (hosts_status, hosts_body) = get(&app, "/api/v1/hosts").await;
        assert_eq!(hosts_status, StatusCode::OK);
        assert!(
            hosts_body["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["hostId"] == "local" && h["isThisHost"] == true)
        );

        let (local_status, local_body) = get(&app, "/api/v1/hosts/local").await;
        assert_eq!(local_status, StatusCode::OK);
        assert_eq!(local_body["hostId"], "local");

        let (missing_status, missing_body) = get(&app, "/api/v1/hosts/missing/agents").await;
        assert_eq!(missing_status, StatusCode::NOT_FOUND);
        assert_eq!(missing_body["error"]["code"], "hostNotFound");

        let (down_status, down_body) = get(&app, "/api/v1/hosts/remote-down/agents").await;
        assert_eq!(down_status, StatusCode::BAD_GATEWAY);
        assert_eq!(down_body["error"]["code"], "hostUnreachable");

        let temp = tempfile::tempdir().unwrap();
        let parent_str = temp.path().to_str().unwrap();

        let (fs_status, fs_body) =
            get(&app, &format!("/api/v1/hosts/local/fs?path={}", parent_str)).await;
        assert_eq!(fs_status, StatusCode::OK);
        assert_eq!(fs_body["path"], parent_str);

        let (trav_status, trav_body) = get(&app, "/api/v1/hosts/local/fs?path=/tmp/../etc").await;
        assert_eq!(trav_status, StatusCode::BAD_REQUEST);
        assert_eq!(trav_body["error"]["code"], "invalidRequest");

        let (unreadable_status, unreadable_body) = get(
            &app,
            "/api/v1/hosts/local/fs?path=/tmp/pharos-definitely-missing-dir-999999",
        )
        .await;
        assert_eq!(unreadable_status, StatusCode::BAD_REQUEST);
        assert_eq!(unreadable_body["error"]["code"], "directoryUnreadable");

        let (mkdir_status, mkdir_body) = post(
            &app,
            "/api/v1/hosts/local/fs/mkdir",
            serde_json::json!({ "parentPath": parent_str, "name": "new-repo" }),
        )
        .await;
        assert_eq!(mkdir_status, StatusCode::OK);
        let created_path = temp.path().join("new-repo");
        assert_eq!(mkdir_body["entry"]["path"], created_path.to_str().unwrap());

        let (dup_mkdir_status, dup_mkdir_body) = post(
            &app,
            "/api/v1/hosts/local/fs/mkdir",
            serde_json::json!({ "parentPath": parent_str, "name": "new-repo" }),
        )
        .await;
        assert_eq!(dup_mkdir_status, StatusCode::CONFLICT);
        assert_eq!(dup_mkdir_body["error"]["code"], "directoryExists");

        let init_status = std::process::Command::new("git")
            .args(["init", created_path.to_str().unwrap()])
            .status()
            .unwrap();
        assert!(init_status.success());

        let (wt_status, wt_body) = get(
            &app,
            &format!(
                "/api/v1/hosts/local/worktrees?repoPath={}",
                created_path.to_str().unwrap()
            ),
        )
        .await;
        assert_eq!(wt_status, StatusCode::OK);
        assert!(wt_body["worktrees"].as_array().is_some());

        let (create_status, create_body) = post(
            &app,
            "/api/v1/sessions",
            serde_json::json!({
                "hostId": "local",
                "provider": "codex",
                "permissionPreset": "safe",
                "target": {
                    "kind": "directory",
                    "path": created_path.to_str().unwrap()
                }
            }),
        )
        .await;
        assert!(
            create_status.is_success(),
            "unexpected status {create_status}: {create_body}"
        );
        assert_eq!(create_body["workspacePath"], created_path.to_str().unwrap());
    }

    #[tokio::test]
    async fn snapshot_lists_pending_and_filters_by_session() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "session-1"))
            .await
            .expect("record a1");
        state
            .approvals
            .record(approval("a2", "session-2"))
            .await
            .expect("record a2");
        let app = api_router(state);

        let (status, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["approvals"].as_array().expect("array").len(), 2);
        assert_eq!(json["approvals"][0]["state"], "pending");
        assert_eq!(json["approvals"][0]["availableChoices"][0], "allowedOnce");

        let (status, json) = get(&app, "/api/v1/approvals?sessionId=session-2").await;
        assert_eq!(status, StatusCode::OK);
        let list = json["approvals"].as_array().expect("array");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["approvalId"], "a2");
    }

    #[tokio::test]
    async fn snapshot_rejects_unsupported_state() {
        let dir = TempDir::new().expect("tempdir");
        let app = api_router(fake_state(file_service(&dir)));
        let (status, json) = get(&app, "/api/v1/approvals?state=expired").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "invalidRequest");
    }

    #[tokio::test]
    async fn resolved_snapshot_shows_answers_but_never_a_secret() {
        use pharos_api::QuestionOption;
        use pharos_hitl::{QuestionnaireAnswer, StoredDecision};

        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(ApprovalRequest {
                approval_id: "q1".into(),
                session_id: "session-1".into(),
                native: Default::default(),
                kind: ApprovalKind::StructuredQuestionnaire {
                    intent: "form".into(),
                    questions: vec![
                        QuestionOption {
                            id: "format".into(),
                            question: "Config format".into(),
                            options: vec!["json".into(), "toml".into()],
                            ..Default::default()
                        },
                        QuestionOption {
                            id: "token".into(),
                            question: "API token".into(),
                            options: Vec::new(),
                            allows_free_text: Some(true),
                            is_secret: Some(true),
                            ..Default::default()
                        },
                    ],
                },
                available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
            })
            .await
            .expect("record");
        state
            .approvals
            .resolve_with(
                "q1",
                StoredDecision::AllowedOnce,
                Some(vec![
                    QuestionnaireAnswer {
                        question_id: "format".into(),
                        selected: vec!["json".into()],
                        text: None,
                    },
                    QuestionnaireAnswer {
                        question_id: "token".into(),
                        selected: Vec::new(),
                        text: Some("dummy-secret-value".into()),
                    },
                ]),
            )
            .await
            .expect("resolve");
        let app = api_router(state);

        let (status, json) =
            get(&app, "/api/v1/approvals?state=resolved&sessionId=session-1").await;
        assert_eq!(status, StatusCode::OK);
        let items = json["approvals"].as_array().expect("array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["approvalId"], "q1");
        assert_eq!(items[0]["decision"], "allowedOnce");
        assert_eq!(items[0]["state"], "resolved");
        let answers = items[0]["answers"].as_array().expect("answers");
        assert_eq!(answers[0]["selected"][0], "json");
        assert_eq!(answers[1]["secretProvided"], true);
        // The secret value must never appear anywhere in the snapshot JSON.
        assert!(!json.to_string().contains("dummy-secret-value"));
        assert!(answers[1].get("text").is_none());
    }

    #[tokio::test]
    async fn approval_tap_persists_event_into_snapshot() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        let events = state.events.clone();
        let _tap = state.spawn_approval_tap();
        events.publish(ClientEvent::ApprovalRequired {
            approval: approval("a1", "session-1"),
        });
        // Let the tap task drain the broadcast event.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let app = api_router(state);
        let (status, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["approvals"].as_array().expect("array").len(), 1);
        assert_eq!(json["approvals"][0]["approvalId"], "a1");
    }

    #[tokio::test]
    async fn resolve_persists_idempotently_and_removes_from_snapshot() {
        let dir = TempDir::new().expect("tempdir");
        let store_path = dir.path().join("pending-approvals.json");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .expect("record");
        state
            .approvals
            .record(approval("a2", "fake-session-1"))
            .await
            .expect("record");
        let app = api_router(state);

        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "a1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["ok"], true);
        assert_eq!(json["alreadyResolved"], false);
        assert_eq!(json["state"], "resolved");
        assert_eq!(json["decision"], "allowedOnce");

        // Second decision (different value) is an explicit no-op.
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "a1", "decision": "rejected" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["alreadyResolved"], true);
        assert_eq!(json["decision"], "allowedOnce");

        // a1 gone from the snapshot, a2 still pending.
        let (_, json) = get(&app, "/api/v1/approvals?state=pending").await;
        let list = json["approvals"].as_array().expect("array");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["approvalId"], "a2");

        // "Restart": a fresh AppState on the same file still knows a1 was resolved.
        let restarted = fake_state(Arc::new(
            FileApprovalService::open(&store_path).expect("reopen"),
        ));
        assert_eq!(
            restarted
                .approvals
                .get("a1")
                .await
                .expect("get")
                .map(|a| a.state),
            Some("resolved".to_string())
        );
        assert!(
            restarted
                .approvals
                .resolve("a1", ApprovalDecision::Rejected)
                .await
                .expect("replay")
                .already_resolved
        );
    }

    #[tokio::test]
    async fn resolve_unknown_approval_is_not_found() {
        let dir = TempDir::new().expect("tempdir");
        let app = api_router(fake_state(file_service(&dir)));
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "missing", "decision": "rejected" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "approvalNotFound");
    }

    #[tokio::test]
    async fn resolve_session_mismatch_is_invalid_request() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "session-1"))
            .await
            .expect("record");
        let app = api_router(state);
        let (status, json) = post(
            &app,
            "/api/v1/sessions/session-2/approval",
            json!({ "approvalId": "a1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], "invalidRequest");
    }

    #[tokio::test]
    async fn resolve_expired_approval_is_conflict() {
        use std::sync::Mutex;

        use pharos_hitl::{PendingApprovalStore, WallClock};
        use time::OffsetDateTime;
        use time::format_description::well_known::Rfc3339;

        #[derive(Debug, Clone)]
        struct TestClock(Arc<Mutex<OffsetDateTime>>);
        impl WallClock for TestClock {
            fn now(&self) -> OffsetDateTime {
                *self.0.lock().expect("clock")
            }
        }

        let dir = TempDir::new().expect("tempdir");
        let clock = TestClock(Arc::new(Mutex::new(
            OffsetDateTime::parse("2026-11-11T10:00:00Z", &Rfc3339).expect("time"),
        )));
        let store = PendingApprovalStore::open_with(
            dir.path().join("pending-approvals.json"),
            clock.clone(),
            time::Duration::seconds(pharos_hitl::HITL_TIMEOUT_SECS as i64),
        )
        .expect("store");
        let state = fake_state(Arc::new(FileApprovalService::from_store(store)));
        state
            .approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .expect("record");
        *clock.0.lock().expect("clock") +=
            time::Duration::seconds(pharos_hitl::HITL_TIMEOUT_SECS as i64 + 1);
        let app = api_router(state);
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/approval",
            json!({ "approvalId": "a1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json["error"]["code"], "conflict");
    }
    #[tokio::test]
    async fn failed_session_dispatch_leaves_approval_retryable() {
        let dir = TempDir::new().expect("tempdir");
        let store_path = dir.path().join("pending-approvals.json");
        let state = fake_state(file_service(&dir));
        // The durable store knows the session (an adapter announced it), but the
        // fake session dispatcher does not: the resolve must fail downstream.
        state
            .approvals
            .record(approval("orphan-1", "ghost-session"))
            .await
            .expect("record");
        let app = api_router(state);

        let (status, json) = post(
            &app,
            "/api/v1/sessions/ghost-session/approval",
            json!({ "approvalId": "orphan-1", "decision": "allowedOnce" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "sessionNotFound");

        // The failed dispatch must not consume the decision: still pending ...
        let (_, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(
            json["approvals"].as_array().expect("array").len(),
            1,
            "failed dispatch must leave the approval retryable"
        );
        // ... and durable across a restart, so a retry can still take effect.
        let restarted = fake_state(Arc::new(
            FileApprovalService::open(&store_path).expect("reopen"),
        ));
        let pending = restarted
            .approvals
            .list_pending(None)
            .await
            .expect("list pending");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].state, "pending");
        let retry = restarted
            .approvals
            .resolve("orphan-1", ApprovalDecision::AllowedOnce)
            .await
            .expect("retry resolve");
        assert!(
            !retry.already_resolved,
            "a decision consumed by a failed dispatch would make the retry a no-op"
        );
    }

    #[tokio::test]
    async fn create_thread_route_creates_and_lists() {
        let app = test_app();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/threads")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"threadId":"route-thread","memberIds":["human","grokbot"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["threadId"], "route-thread");
        assert_eq!(json["memberIds"][0], "human");

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/threads")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json = body_json(response).await;
        assert!(
            json.as_array()
                .unwrap()
                .iter()
                .any(|t| t["threadId"] == "route-thread")
        );
    }

    #[tokio::test]
    async fn create_session_route_starts_fake_session() {
        let app = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"workspacePath":"/tmp/pharos-fake-ws","mode":null}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert!(
            json["sessionId"]
                .as_str()
                .unwrap()
                .starts_with("fake-session-")
        );
        assert_eq!(json["workspacePath"], "/tmp/pharos-fake-ws");
    }
    fn question_request(request_id: &str, session_id: &str) -> QuestionRequest {
        QuestionRequest {
            request_id: request_id.into(),
            session_id: session_id.into(),
            native: NativeRef::new(
                Provider::Dsh,
                Transport::EventWaterfall,
                "user-questions/request",
            ),
            intent: pharos_api::QuestionIntent::Generic,
            title: None,
            questions: vec![Question {
                options: vec![pharos_api::QuestionOptionDetail {
                    id: "prod".into(),
                    label: "prod".into(),
                    description: None,
                }],
                ..Question::new("env", "Which env?")
            }],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        }
    }

    #[tokio::test]
    async fn stale_question_requires_explicit_dismissal_and_never_answers_provider() {
        struct DisconnectedSessions(Arc<dyn SessionService>);
        #[async_trait::async_trait]
        impl SessionService for DisconnectedSessions {
            async fn list_sessions(
                &self,
            ) -> Result<Vec<pharos_api::SessionSummary>, PharosApiError> {
                self.0.list_sessions().await
            }
            async fn get_session(
                &self,
                id: &str,
            ) -> Result<pharos_api::SessionSummary, PharosApiError> {
                self.0.get_session(id).await
            }
            async fn list_history(
                &self,
                id: &str,
            ) -> Result<Vec<pharos_api::CanonicalTurn>, PharosApiError> {
                self.0.list_history(id).await
            }
            async fn send_message(
                &self,
                id: &str,
                request: pharos_api::SendSessionMessageRequest,
            ) -> Result<pharos_api::CanonicalTurn, PharosApiError> {
                self.0.send_message(id, request).await
            }
            async fn steer(
                &self,
                id: &str,
                request: pharos_api::SteerSessionRequest,
            ) -> Result<(), PharosApiError> {
                self.0.steer(id, request).await
            }
            async fn resolve_approval(
                &self,
                id: &str,
                request: pharos_api::ResolveApprovalRequest,
            ) -> Result<(), PharosApiError> {
                self.0.resolve_approval(id, request).await
            }
            async fn progress(
                &self,
                id: &str,
            ) -> Result<pharos_api::SessionProgress, PharosApiError> {
                self.0.progress(id).await
            }
            async fn list_projects(
                &self,
            ) -> Result<Vec<pharos_api::ProjectSummary>, PharosApiError> {
                self.0.list_projects().await
            }
            async fn inventory(&self) -> Result<pharos_api::HostInventorySnapshot, PharosApiError> {
                self.0.inventory().await
            }
            async fn has_live_interaction(&self, _: &str) -> bool {
                false
            }
        }
        let dir = TempDir::new().expect("tempdir");
        let mut state = fake_state(file_service(&dir));
        let underlying = state.sessions.clone();
        state.sessions = Arc::new(DisconnectedSessions(state.sessions.clone()));
        state
            .questions
            .record(question_request("stale-q", "fake-session-1"))
            .await
            .unwrap();
        state
            .questions
            .record(question_request("active-q", "fake-session-1"))
            .await
            .unwrap();
        let app = api_router(state.clone());
        let (wrong, _) = post(
            &app,
            "/api/v1/sessions/fake-session-2/questions/stale-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(wrong, StatusCode::BAD_REQUEST);
        let (active, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/active-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(active, StatusCode::CONFLICT);
        underlying.stop_session("fake-session-1").await.unwrap();
        let (_, snapshot) = get(&app, "/api/v1/sessions/fake-session-1/interactions").await;
        assert_eq!(snapshot["questions"][0]["answerable"], false);
        let (dismissed, _) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/active-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(dismissed, StatusCode::OK);
        let (status, body) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/stale-q/dismiss",
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["state"], "withdrawn");
        assert!(
            state
                .questions
                .list_pending(Some("fake-session-1".into()))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn both_families_can_be_pending_and_question_resolve_is_separate() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .approvals
            .record(approval("a1", "fake-session-1"))
            .await
            .expect("record approval");
        state
            .questions
            .record(question_request("q1", "fake-session-1"))
            .await
            .expect("record question");
        let app = api_router(state.clone());

        let (status, json) = get(&app, "/api/v1/sessions/fake-session-1/interactions").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["approvals"].as_array().expect("approvals").len(), 1);
        assert_eq!(json["questions"].as_array().expect("questions").len(), 1);
        assert_eq!(json["questions"][0]["requestId"], "q1");
        assert_eq!(json["questions"][0]["answerable"], true);
        // Durable native correlation is exposed to the UI, not kept in-process.
        assert_eq!(json["questions"][0]["native"]["provider"], "dsh");
        assert_eq!(
            json["questions"][0]["native"]["transport"],
            "event-waterfall"
        );
        assert_eq!(json["approvals"][0]["native"]["method"], "approval/request");
        assert_eq!(json["approvals"][0]["native"]["provider"], "dsh");

        // A question answer never goes through the approval decision enum. The
        // fake session service has no provider channel, so the dispatch fails
        // and the answer is reverted; the approval family stays untouched.
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            json!({
                "outcome": "accepted",
                "answers": [{"questionId": "env", "selected": ["prod"]}],
                "clientRequestId": "00000000-0000-4000-8000-000000000001"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "got {json}");
        let (_, json) = get(&app, "/api/v1/approvals?state=pending").await;
        assert_eq!(json["approvals"].as_array().expect("approvals").len(), 1);

        // First-wins: an already-recorded answer is an explicit 409 replay.
        state
            .questions
            .resolve("q1", QuestionAnswerDisposition::Skipped, None, None)
            .await
            .expect("resolve directly");
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            json!({"outcome": "cancelled"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json["error"]["code"], "alreadyResolved");
    }

    #[tokio::test]
    async fn question_dispatch_failure_reverts_and_stays_answerable() {
        let dir = TempDir::new().expect("tempdir");
        let state = fake_state(file_service(&dir));
        state
            .questions
            .record(question_request("q1", "fake-session-1"))
            .await
            .expect("record question");
        let app = api_router(state);
        // The fake session service has no provider question channel: the
        // dispatch is an explicit unsupported error.
        let (status, json) = post(
            &app,
            "/api/v1/sessions/fake-session-1/questions/q1/resolve",
            json!({"outcome": "accepted", "answers": [{"questionId": "env", "selected": ["prod"]}]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(json["error"]["code"], "unsupportedOperation");

        // Failed dispatch must not consume the question; a retry can still run.
        let (_, json) = get(&app, "/api/v1/questions?state=pending").await;
        let questions = json["questions"].as_array().expect("questions");
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0]["state"], "pending");
        assert_eq!(questions[0]["answerable"], true);
    }

    #[tokio::test]
    async fn threads_create_direct_and_group_seed_human_and_merge_bound_members() {
        let app = test_app();

        let (status, dm) = post(
            &app,
            "/api/v1/threads",
            json!({"threadId": "dm-codex", "memberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got {dm}");
        assert_eq!(dm["memberIds"], json!(["human", "codex@mini"]));

        let (status, group) = post(
            &app,
            "/api/v1/threads",
            json!({
                "threadId": "group-team",
                "memberIds": ["human", "codex@mini", "claude@air", "human"]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got {group}");
        assert_eq!(
            group["memberIds"],
            json!(["human", "codex@mini", "claude@air"])
        );

        let put_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/threads/dm-codex/bindings/reviewer@air")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"sessionId": "fake-session-1"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_response.status(), StatusCode::OK);

        let (status, refreshed) = get(&app, "/api/v1/threads/dm-codex").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            refreshed["memberIds"],
            json!(["human", "codex@mini", "reviewer@air"])
        );

        let (status, members_json) = get(&app, "/api/v1/threads/dm-codex/members").await;
        assert_eq!(status, StatusCode::OK);
        let member_ids: Vec<&str> = members_json["members"]
            .as_array()
            .expect("members array")
            .iter()
            .filter_map(|m| m["memberId"].as_str())
            .collect();
        assert_eq!(member_ids, vec!["human", "codex@mini", "reviewer@air"]);
    }

    #[tokio::test]
    async fn machine_sessions_and_usage_endpoints() {
        use crate::services::{SessionService, ThreadService};
        use pharos_api::AdapterKind;

        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join(".codex/sessions/2026/11");
        std::fs::create_dir_all(&codex_dir).unwrap();
        // Discovered session matching the live session we will create ("both")
        std::fs::write(
            codex_dir.join("rollout-live.jsonl"),
            concat!(
                r#"{"session_id":"fake-session-2","cwd":"/tmp/codex-live","title":"Live & Discovered","total_tokens":42000}"#,
                "\n",
                r#"{"api_key":"secret-should-never-leak"}"#,
                "\n"
            ),
        )
        .unwrap();
        // Discovered-only session
        std::fs::write(
            codex_dir.join("rollout-only.jsonl"),
            r#"{"session_id":"codex-hist-9","cwd":"/tmp/codex-hist","title":"Past Codex Work","total_tokens":8000}"#,
        )
        .unwrap();

        let events = EventBus::new(16);
        let threads: Arc<dyn ThreadService> = Arc::new(FakeThreadService::new(events.clone()));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        // Create a live codex session on host "local" whose session_id matches "fake-session-2"
        sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/codex-live".into(),
                }),
                workspace_path: "/tmp/codex-live".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();

        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.set_discovery_root(dir.path());
        hosts.set_agent_override(
            "local",
            vec![
                pharos_api::AgentPresence {
                    provider: "codex".into(),
                    installed: true,
                    version: None,
                    logged_in: true,
                    auth_method: Some("local-credentials".into()),
                    capabilities: vec![],
                    probe: "stat:codex".into(),
                    detail: None,
                },
                pharos_api::AgentPresence {
                    provider: "claude".into(),
                    installed: true,
                    version: None,
                    logged_in: false,
                    auth_method: None,
                    capabilities: vec![],
                    probe: "stat:claude".into(),
                    detail: None,
                },
            ],
        );

        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (sess_status, sess_body) = get(&app, "/api/v1/machines/local/sessions").await;
        assert_eq!(sess_status, StatusCode::OK, "got {sess_body}");
        assert_eq!(sess_body["machineId"], "local");
        assert_eq!(sess_body["inventoryStale"], false);
        let listed = sess_body["sessions"].as_array().unwrap();
        assert!(listed.iter().any(|s| {
            s["sessionId"] == "fake-session-2"
                && s["provenance"] == "both"
                && s["resumeCommand"] == "codex resume fake-session-2"
        }));
        assert!(listed.iter().any(|s| {
            s["nativeId"] == "codex-hist-9"
                && s["provenance"] == "discovered"
                && s["resumeCommand"] == "codex resume codex-hist-9"
        }));

        let (usage_status, usage_body) = get(&app, "/api/v1/machines/local/usage").await;
        assert_eq!(usage_status, StatusCode::OK, "got {usage_body}");
        let raw_usage = serde_json::to_string(&usage_body).unwrap();
        assert!(!raw_usage.contains("secret-should-never-leak"));
        let providers = usage_body["providers"].as_array().unwrap();
        let codex = providers.iter().find(|p| p["id"] == "codex").unwrap();
        assert_eq!(codex["status"], "connected");
        assert_eq!(codex["sessionCount"], 2);
        assert_eq!(codex["tokensUsed"], 50000);
        assert!(
            codex["windows"].as_array().unwrap().is_empty(),
            "session counts do not establish quota windows"
        );
        let claude = providers.iter().find(|p| p["id"] == "claude").unwrap();
        assert_eq!(claude["status"], "not_logged_in");

        let (missing_status, missing_body) = get(&app, "/api/v1/machines/missing/usage").await;
        assert_eq!(missing_status, StatusCode::NOT_FOUND);
        assert_eq!(missing_body["error"]["code"], "hostNotFound");
    }

    #[tokio::test]
    async fn session_queue_and_git_routes_roundtrip() {
        use crate::services::{SessionService, ThreadService};

        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "# Init\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);
        std::fs::write(repo.join("README.md"), "# Updated\n").unwrap();

        let events = EventBus::new(16);
        let threads: Arc<dyn ThreadService> = Arc::new(FakeThreadService::new(events.clone()));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        let created = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: repo.display().to_string(),
                }),
                workspace_path: repo.display().to_string(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let app = api_router(AppState::new(threads, sessions, events));

        let queue_url = format!("/api/v1/sessions/{}/queue", created.session_id);
        let (st, first) = post(
            &app,
            &queue_url,
            serde_json::json!({"text": "first prompt"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "got {first}");
        let (_st2, second) = post(
            &app,
            &queue_url,
            serde_json::json!({"text": "second prompt"}),
        )
        .await;
        let second_id = second["items"][1]["itemId"].as_str().unwrap().to_owned();

        // Reorder second prompt up via PATCH.
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("{queue_url}/{second_id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"action": "moveUp"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);

        let (_gst, listed) = get(&app, &queue_url).await;
        let items = listed["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["text"], "second prompt");
        assert_eq!(items[1]["text"], "first prompt");

        // Inspect & commit dirty change via git endpoints.
        let git_url = format!("/api/v1/sessions/{}/git", created.session_id);
        let (git_st, git_body) = get(&app, &git_url).await;
        assert_eq!(git_st, StatusCode::OK, "got {git_body}");
        assert_eq!(git_body["isGitRepo"], true);
        assert_eq!(git_body["dirty"], true);

        let (commit_st, commit_body) = post(
            &app,
            &format!("{git_url}/commit"),
            serde_json::json!({"message": "update readme", "stageAll": true}),
        )
        .await;
        assert_eq!(commit_st, StatusCode::OK, "got {commit_body}");
        assert_eq!(commit_body["ok"], true);
        assert!(commit_body["commitSha"].as_str().is_some());
    }

    #[tokio::test]
    async fn machine_usage_hardware_metrics_and_explicit_refresh() {
        let dir = TempDir::new().unwrap();
        let events = EventBus::new(16);
        let threads: Arc<dyn crate::services::ThreadService> =
            Arc::new(FakeThreadService::new(events.clone()));
        let sessions: Arc<dyn crate::services::SessionService> =
            Arc::new(FakeSessionService::new(events.clone()));
        let hosts = Arc::new(crate::hosts::HostRegistry::with_local_host());
        hosts.set_discovery_root(dir.path());
        hosts.set_agent_override("local", Vec::new());
        let app = api_router(AppState::new(threads, sessions, events).with_hosts(hosts));

        let (st, usage) = get(&app, "/api/v1/machines/local/usage").await;
        assert_eq!(st, StatusCode::OK, "got {usage}");
        let metrics = usage["systemMetrics"].as_object().expect("systemMetrics");
        assert!(metrics.get("sampledAt").and_then(|v| v.as_str()).is_some());

        let (rst, refreshed) = get(&app, "/api/v1/machines/local/usage?refresh=1").await;
        assert_eq!(rst, StatusCode::OK, "got {refreshed}");
        let fresh = refreshed["systemMetrics"]
            .as_object()
            .expect("refreshed systemMetrics");
        assert!(fresh.get("sampledAt").and_then(|v| v.as_str()).is_some());
        if let Some(cpu) = fresh.get("cpuPercent").and_then(|v| v.as_f64()) {
            assert!((0.0..=100.0).contains(&cpu), "cpu out of bounds: {cpu}");
        }
        if let Some(mem_total) = fresh.get("memoryTotalBytes").and_then(|v| v.as_u64()) {
            assert!(mem_total > 0);
        }
        if let Some(disk_total) = fresh.get("diskTotalBytes").and_then(|v| v.as_u64()) {
            assert!(disk_total > 0);
        }
    }

    #[tokio::test]
    async fn provider_hooks_thread_wake_kanban_and_superagent_roundtrip() {
        use crate::services::{SessionService, ThreadService};

        let events = EventBus::new(32);
        let threads: Arc<dyn ThreadService> = Arc::new(FakeThreadService::new(events.clone()));
        let sessions: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(events.clone()));
        let s1 = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/ws-one".into(),
                }),
                workspace_path: "/tmp/ws-one".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let s2 = sessions
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(pharos_protocol::AdapterKind::Claude),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: "/tmp/ws-two".into(),
                }),
                workspace_path: "/tmp/ws-two".into(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        let state = AppState::new(threads, Arc::clone(&sessions), events);
        let approvals = Arc::clone(&state.approvals);
        let app = api_router(state);

        // 1. Provider hooks: stop / needs_human / working + validation errors.
        let (st, stop_hook) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s1.session_id),
            json!({"provider": "codex", "event": "stop", "note": "session exited"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "got {stop_hook}");
        assert_eq!(stop_hook["status"], "stopped");
        assert_eq!(stop_hook["session"]["status"], "stopped");

        let (bad_st, bad_body) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s1.session_id),
            json!({"event": "not_a_real_hook"}),
        )
        .await;
        assert_eq!(bad_st, StatusCode::BAD_REQUEST, "got {bad_body}");
        assert_eq!(bad_body["error"]["code"], "invalidRequest");

        let (miss_st, miss_body) = post(
            &app,
            "/api/v1/sessions/unknown-session/hooks",
            json!({"event": "working"}),
        )
        .await;
        assert_eq!(miss_st, StatusCode::NOT_FOUND, "got {miss_body}");
        assert_eq!(miss_body["error"]["code"], "sessionNotFound");

        // 2. Create Thread, bind both sessions, and wake stopped s1 via targeted Thread message.
        let (t_st, _) = post(
            &app,
            "/api/v1/threads",
            json!({"threadId": "t-g7", "memberIds": ["human", "codex@mini", "claude@air"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::OK);

        for (member, sid) in [
            ("codex@mini", &s1.session_id),
            ("claude@air", &s2.session_id),
        ] {
            let bind_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/api/v1/threads/t-g7/bindings/{member}"))
                        .header("content-type", "application/json")
                        .body(Body::from(json!({"sessionId": sid}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bind_resp.status(), StatusCode::OK);
        }

        approvals
            .record(approval("group-approval", &s2.session_id))
            .await
            .unwrap();
        let (pending_status, pending_message) = post(
            &app,
            "/api/v1/threads/t-g7/messages",
            json!({"text": "keep for pending approval", "targetMemberIds": ["claude@air"]}),
        )
        .await;
        assert_eq!(pending_status, StatusCode::OK);
        assert!(
            sessions
                .list_history(&s2.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        let (_, pending_history) = get(&app, "/api/v1/threads/t-g7/messages").await;
        assert!(
            pending_history
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == pending_message["id"])
        );
        approvals
            .resolve("group-approval", ApprovalDecision::AllowedOnce)
            .await
            .unwrap();

        let (hook_status, _) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s2.session_id),
            json!({"event": "needs_human"}),
        )
        .await;
        assert_eq!(hook_status, StatusCode::OK);
        let (blocked_status, blocked_message) = post(
            &app,
            "/api/v1/threads/t-g7/messages",
            json!({"text": "keep while awaiting approval", "targetMemberIds": ["claude@air"]}),
        )
        .await;
        assert_eq!(blocked_status, StatusCode::OK);
        assert!(
            sessions
                .list_history(&s2.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        let (_, retained) = get(&app, "/api/v1/threads/t-g7/messages").await;
        assert!(
            retained
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == blocked_message["id"])
        );

        let (msg_st, msg_body) = post(
            &app,
            "/api/v1/threads/t-g7/messages",
            json!({"text": "wake and inspect", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK, "got {msg_body}");
        let woke_s1 = sessions.get_session(&s1.session_id).await.unwrap();
        assert_eq!(woke_s1.status, pharos_api::SessionActivityStatus::Working);
        let (_, listed_msgs) = get(&app, "/api/v1/threads/t-g7/messages").await;
        let msg_arr = listed_msgs.as_array().unwrap();
        assert!(msg_arr.iter().any(|m| {
            m["senderId"] == "codex@mini"
                && m["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("wake and inspect"))
        }));

        // 3. Human Kanban CRUD roundtrip.
        let (k_st, created_card) = post(
            &app,
            "/api/v1/threads/t-g7/kanban",
            json!({"title": "Audit hooks", "assigneeMemberId": "codex@mini"}),
        )
        .await;
        assert_eq!(k_st, StatusCode::OK, "got {created_card}");
        let card_id = created_card["cardId"].as_str().unwrap().to_owned();
        assert_eq!(created_card["status"], "backlog");

        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/threads/t-g7/kanban/{card_id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"status": "review"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);
        let patched_card = body_json(patch_resp).await;
        assert_eq!(patched_card["status"], "review");

        let (board_st, board) = get(&app, "/api/v1/threads/t-g7/kanban").await;
        assert_eq!(board_st, StatusCode::OK);
        assert_eq!(board["cards"].as_array().unwrap().len(), 1);

        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/threads/t-g7/kanban/{card_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        let after_del = body_json(del_resp).await;
        assert!(after_del["cards"].as_array().unwrap().is_empty());

        // 4. SuperAgent bounded dispatch + NeedsHuman blocker propagation.
        let (nh_st, _) = post(
            &app,
            &format!("/api/v1/sessions/{}/hooks", s2.session_id),
            json!({"provider": "claude", "event": "needs_human", "note": "awaiting approval"}),
        )
        .await;
        assert_eq!(nh_st, StatusCode::OK);

        for invalid_rounds in [0, 6] {
            let (err_st, _) = post(
                &app,
                "/api/v1/threads/t-g7/superagent/dispatch",
                json!({"objective": "ship", "maxRounds": invalid_rounds}),
            )
            .await;
            assert_eq!(err_st, StatusCode::BAD_REQUEST);
        }

        let (sa_st, sa_body) = post(
            &app,
            "/api/v1/threads/t-g7/superagent/dispatch",
            json!({
                "objective": "Ship G7 workflow",
                "maxRounds": 3,
                "tasks": ["Implement hook", "Approve migration"]
            }),
        )
        .await;
        assert_eq!(sa_st, StatusCode::OK, "got {sa_body}");
        assert_eq!(sa_body["roundsExecuted"], 2);
        let cards = sa_body["cards"].as_array().unwrap();
        assert_eq!(cards.len(), 2);
        let done_card = cards
            .iter()
            .find(|c| c["assigneeMemberId"] == "codex@mini")
            .expect("codex@mini card");
        let blocked_card = cards
            .iter()
            .find(|c| c["assigneeMemberId"] == "claude@air")
            .expect("claude@air card");
        assert_eq!(done_card["status"], "done");
        assert_eq!(blocked_card["status"], "blocked");
        assert_eq!(
            blocked_card["blockerReason"],
            "Session requires human input"
        );

        let (_, final_msgs) = get(&app, "/api/v1/threads/t-g7/messages").await;
        assert!(final_msgs.as_array().unwrap().iter().any(|m| {
            m["senderId"] == "superagent"
                && m["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("SuperAgent summary"))
        }));
    }

    #[tokio::test]
    async fn real_services_provider_hooks_thread_cold_wake_kanban_and_superagent_roundtrip() {
        use crate::services::{
            FileThreadBindingService, RealSessionService, RealThreadService, SessionService,
            THREAD_BINDINGS_FILE, ThreadBindingService,
        };
        use pharos_api::AdapterManifest;
        use pharos_codex_adapter::{
            AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
            StartedSession, StartedTurn, TurnOutcome, TurnStatus,
        };
        use pharos_protocol::AdapterKind;
        use std::sync::Mutex;
        use std::time::Duration;

        #[derive(Default)]
        struct WakeTracker {
            started: usize,
            resumed: Vec<String>,
        }

        struct RouterResumableAdapter {
            tracker: Arc<Mutex<WakeTracker>>,
            last_prompt: Option<String>,
            resumed_native: Option<String>,
        }

        impl SessionAdapter for RouterResumableAdapter {
            fn kind(&self) -> AdapterKind {
                AdapterKind::Codex
            }

            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: "pharos.codex.test".into(),
                    kind: AdapterKind::Codex,
                    capabilities: vec!["session.list".into(), "message.send".into()],
                }
            }

            fn start_session(
                &mut self,
                _request: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                self.tracker.lock().unwrap().started += 1;
                Ok(StartedSession {
                    session_id: "vendor-native-1".into(),
                    vendor_thread_id: "vendor-native-1".into(),
                })
            }

            fn supports_resume(&self) -> bool {
                true
            }

            fn resume_session(
                &mut self,
                _request: StartSessionRequest,
                vendor_session_id: &str,
            ) -> Result<StartedSession, AdapterError> {
                self.tracker
                    .lock()
                    .unwrap()
                    .resumed
                    .push(vendor_session_id.to_owned());
                self.resumed_native = Some(vendor_session_id.to_owned());
                Ok(StartedSession {
                    session_id: vendor_session_id.to_owned(),
                    vendor_thread_id: vendor_session_id.to_owned(),
                })
            }

            fn send_prompt(
                &mut self,
                session_id: &str,
                prompt: &str,
                _mode: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                self.last_prompt = Some(prompt.to_owned());
                Ok(StartedTurn {
                    session_id: session_id.to_owned(),
                    turn_id: "turn-wake-1".into(),
                })
            }

            fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
                Ok(InterruptOutcome {
                    session_id: session_id.to_owned(),
                    turn_id: None,
                    turn_status: Some(TurnStatus::Interrupted),
                })
            }

            fn wait_turn(
                &mut self,
                _session_id: &str,
                turn_id: &str,
                _timeout: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                let prefix = self.resumed_native.as_deref().unwrap_or("live");
                let prompt = self.last_prompt.as_deref().unwrap_or("");
                Ok(TurnOutcome {
                    turn_id: turn_id.to_owned(),
                    status: TurnStatus::Completed,
                    raw_status: "completed".into(),
                    assistant_text: format!("resumed({prefix}): {prompt}"),
                    vendor_error: None,
                    parts: Vec::new(),
                })
            }

            fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }

            fn close(&mut self) {}
        }

        let dir = tempfile::TempDir::new().unwrap();
        let events = EventBus::new(32);
        let thread_store = Arc::new(
            pharos_thread::SqliteThreadStore::open(&dir.path().join("mesh/replica.sqlite3"))
                .unwrap(),
        );
        let threads: Arc<dyn crate::services::ThreadService> =
            Arc::new(RealThreadService::new(thread_store, events.clone()));
        let lifecycle =
            Arc::new(pharos_session::LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let bindings: Arc<dyn ThreadBindingService> = Arc::new(
            FileThreadBindingService::open(dir.path().join(THREAD_BINDINGS_FILE)).unwrap(),
        );

        let tracker = Arc::new(Mutex::new(WakeTracker::default()));

        // Phase A: start a live session and persist its metadata + stop hook into SQLite.
        let goals1 =
            pharos_goals::GoalsStore::open_path(&dir.path().join("mesh/goals.sqlite3")).unwrap();
        let sessions1: Arc<dyn SessionService> = Arc::new(
            RealSessionService::with_live_adapter(
                Box::new(RouterResumableAdapter {
                    tracker: Arc::clone(&tracker),
                    last_prompt: None,
                    resumed_native: None,
                }),
                goals1,
                events.clone(),
                "codex",
            )
            .with_lifecycle_store(Arc::clone(&lifecycle)),
        );
        let created = sessions1
            .create_session(CreateSessionRequest {
                provider_instance_id: None,
                host_id: Some("local".into()),
                provider: Some(AdapterKind::Codex),
                agent_preset: None,
                permission_preset: None,
                target: Some(pharos_api::NewSessionTarget::Directory {
                    path: dir.path().display().to_string(),
                }),
                workspace_path: dir.path().display().to_string(),
                mode: None,
                model: None,
            })
            .await
            .unwrap();
        assert_eq!(created.native_id.as_deref(), Some("vendor-native-1"));

        let mut state1 =
            AppState::new(Arc::clone(&threads), Arc::clone(&sessions1), events.clone());
        state1.bindings = Arc::clone(&bindings);
        let app1 = api_router(state1);
        let (hook_st, hook_body) = post(
            &app1,
            &format!("/api/v1/sessions/{}/hooks", created.session_id),
            json!({"provider": "codex", "event": "stop", "note": "exited cleanly"}),
        )
        .await;
        assert_eq!(hook_st, StatusCode::OK, "got {hook_body}");
        assert_eq!(hook_body["status"], "stopped");

        let (t_st, _) = post(
            &app1,
            "/api/v1/threads",
            json!({"threadId": "t-g7-real", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::OK);

        let bind_resp = app1
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/threads/t-g7-real/bindings/codex@mini")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"sessionId": created.session_id}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bind_resp.status(), StatusCode::OK);

        // Phase B: recreate RealSessionService with empty in-memory live map (genuine cold session)
        // over the same SQLite LifecycleStore + SqliteThreadStore + FileThreadBindingService.
        let goals2 =
            pharos_goals::GoalsStore::open_path(&dir.path().join("mesh/goals.sqlite3")).unwrap();
        let sessions2: Arc<dyn SessionService> = Arc::new(
            RealSessionService::with_live_adapter(
                Box::new(RouterResumableAdapter {
                    tracker: Arc::clone(&tracker),
                    last_prompt: None,
                    resumed_native: None,
                }),
                goals2,
                events.clone(),
                "codex",
            )
            .with_lifecycle_store(Arc::clone(&lifecycle)),
        );
        let mut state2 = AppState::new(Arc::clone(&threads), Arc::clone(&sessions2), events);
        state2.bindings = Arc::clone(&bindings);
        let app2 = api_router(state2);

        // Sending a targeted thread message must cold-wake via `resume_session("vendor-native-1")`
        // and persist the assistant reply in SQLite `replica.sqlite3`.
        let (msg_st, msg_body) = post(
            &app2,
            "/api/v1/threads/t-g7-real/messages",
            json!({"text": "wake and inspect", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK, "got {msg_body}");

        {
            let guard = tracker.lock().unwrap();
            assert_eq!(guard.started, 1, "start_session must only run in Phase A");
            assert_eq!(guard.resumed, vec!["vendor-native-1"]);
        }

        let (_, listed_msgs) = get(&app2, "/api/v1/threads/t-g7-real/messages").await;
        let msg_arr = listed_msgs.as_array().unwrap();
        assert!(
            msg_arr.iter().any(|m| {
                m["senderId"] == "codex@mini"
                    && m["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("resumed(vendor-native-1): wake and inspect"))
            }),
            "expected cold-woken assistant reply in SQLite messages, got {listed_msgs}"
        );

        // SuperAgent dispatch persists Kanban cards + summary in SQLite.
        let (sa_st, sa_body) = post(
            &app2,
            "/api/v1/threads/t-g7-real/superagent/dispatch",
            json!({"objective": "Verify SQLite G7", "maxRounds": 2, "tasks": ["Check cold wake"]}),
        )
        .await;
        assert_eq!(sa_st, StatusCode::OK, "got {sa_body}");
        assert_eq!(sa_body["roundsExecuted"], 1);
        let (board_st, board) = get(&app2, "/api/v1/threads/t-g7-real/kanban").await;
        assert_eq!(board_st, StatusCode::OK);
        assert_eq!(board["cards"].as_array().unwrap().len(), 1);
        assert_eq!(board["cards"][0]["status"], "done");
    }

    #[tokio::test]
    async fn phase_a_b_transactional_wake_read_ack_approval_replay_and_github_webhook() {
        use crate::services::SessionService;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            pharos_thread::SqliteThreadStore::open(&dir.path().join("mesh/replica.sqlite3"))
                .unwrap(),
        );
        let events = EventBus::new(32);
        let threads: Arc<dyn crate::services::ThreadService> = Arc::new(
            crate::services::RealThreadService::new(Arc::clone(&store), events.clone()),
        );
        let sessions = Arc::new(FakeSessionService::new(events.clone()));
        let s1 = SessionService::create_session(
            sessions.as_ref(),
            serde_json::from_value(json!({"provider": "codex", "workspacePath": "/tmp"})).unwrap(),
        )
        .await
        .unwrap();
        let state = AppState::new(
            threads,
            Arc::clone(&sessions) as Arc<dyn crate::services::SessionService>,
            events,
        )
        .with_thread_store(Arc::clone(&store));
        let approvals = Arc::clone(&state.approvals);
        let app = api_router(state);

        // 1. Create thread, bind member, configure SuperAgent, and test join-prompt + external join.
        let (t_st, _) = post(
            &app,
            "/api/v1/threads",
            json!({"threadId": "t-ab", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(t_st, StatusCode::OK);
        let bind_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/threads/t-ab/bindings/codex@mini")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"sessionId": s1.session_id}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bind_resp.status(), StatusCode::OK);

        let (sa_st, sa_cfg) = (
            app.clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri("/api/v1/threads/t-ab/superagent")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "mode": "builtin",
                                "memberId": "codex@mini",
                                "sessionId": s1.session_id,
                                "hostId": "local"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            get(&app, "/api/v1/threads/t-ab/superagent").await.1,
        );
        assert_eq!(sa_st, StatusCode::OK);
        assert_eq!(sa_cfg["mode"], "builtin");

        let (jp_st, jp) = get(&app, "/api/v1/threads/t-ab/join-prompt?memberId=ext-bot").await;
        assert_eq!(jp_st, StatusCode::OK);
        assert!(
            jp["prompt"]
                .as_str()
                .unwrap()
                .contains("/members/ext-bot/join")
        );
        let (join_st, join_body) = post(
            &app,
            "/api/v1/threads/t-ab/members/ext-bot/join",
            json!({"nick": "ExtBot"}),
        )
        .await;
        assert_eq!(join_st, StatusCode::OK);
        assert!(
            join_body["memberToken"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );
        assert!(
            !jp["prompt"]
                .as_str()
                .unwrap()
                .contains(join_body["memberToken"].as_str().unwrap())
        );

        // External /join cannot hijack an already-bound member.
        let (hijack_st, _) = post(
            &app,
            "/api/v1/threads/t-ab/members/codex@mini/join",
            json!({"nick": "Evil"}),
        )
        .await;
        assert_eq!(hijack_st, StatusCode::CONFLICT);

        let (tok_st, tok_body) = post(
            &app,
            "/api/v1/threads/t-ab/members/codex@mini/token",
            json!({}),
        )
        .await;
        assert_eq!(tok_st, StatusCode::OK);
        let codex_token = tok_body["memberToken"].as_str().unwrap().to_string();

        // 2. Pending approval blocks delivery and projects a correlated Kanban card.
        approvals
            .record(approval("appr-ab-1", &s1.session_id))
            .await
            .unwrap();
        let (msg_st, msg_body) = post(
            &app,
            "/api/v1/threads/t-ab/messages",
            json!({"text": "secret body must not be in wake", "targetMemberIds": ["codex@mini"]}),
        )
        .await;
        assert_eq!(msg_st, StatusCode::OK);
        let msg_id = msg_body["id"].as_str().unwrap().to_string();
        assert!(
            sessions
                .list_history(&s1.session_id)
                .await
                .unwrap()
                .is_empty()
        );

        let mut board = serde_json::Value::Null;
        for _ in 0..25 {
            let (board_st, b) = get(&app, "/api/v1/threads/t-ab/kanban").await;
            assert_eq!(board_st, StatusCode::OK);
            if b["cards"].as_array().is_some_and(|cards| {
                cards.iter().any(|c| {
                    c["status"] == "blocked"
                        && c["blockerReason"]
                            .as_str()
                            .is_some_and(|r| r.contains("[approval:appr-ab-1]"))
                })
            }) {
                board = b;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(board["cards"].as_array().is_some_and(|cards| {
            cards.iter().any(|c| {
                c["status"] == "blocked"
                    && c["blockerReason"]
                        .as_str()
                        .is_some_and(|r| r.contains("[approval:appr-ab-1]"))
            })
        }));

        // 3. Resolving approval triggers event-driven replay with origin-tagged direct body (no token leak!).
        let (res_st, _) = post(
            &app,
            &format!("/api/v1/sessions/{}/approval", s1.session_id),
            json!({"approvalId": "appr-ab-1", "decision": "allowedOnce"}),
        )
        .await;
        assert_eq!(res_st, StatusCode::OK);
        let mut hist = Vec::new();
        for _ in 0..25 {
            hist = sessions.list_history(&s1.session_id).await.unwrap();
            if !hist.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            !hist.is_empty(),
            "expected direct thread delivery after approval resolution"
        );
        let sent_wake = serde_json::to_string(&hist).unwrap();
        assert!(sent_wake.contains("[Pharos Thread Message]"));
        assert!(sent_wake.contains(&msg_id));
        assert!(sent_wake.contains("secret body must not be in wake"));
        assert!(!sent_wake.contains(&codex_token));

        // 4. Agent reads unread messages (403 without token), acks, and replies -> delivery becomes consumed.
        let (forbid_st, _) = get(&app, "/api/v1/threads/t-ab/members/codex@mini/messages").await;
        assert_eq!(forbid_st, StatusCode::FORBIDDEN);

        let read_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/threads/t-ab/members/codex@mini/messages")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read_res.status(), StatusCode::OK);
        let read_bytes = read_res.into_body().collect().await.unwrap().to_bytes();
        let read_payload: serde_json::Value = serde_json::from_slice(&read_bytes).unwrap();
        assert!(
            read_payload["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == msg_id && m["text"] == "secret body must not be in wake")
        );
        let ack_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/threads/t-ab/members/codex@mini/ack")
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(json!({"upToMessageId": msg_id}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ack_res.status(), StatusCode::OK);
        let ack_bytes = ack_res.into_body().collect().await.unwrap().to_bytes();
        let ack_body: serde_json::Value = serde_json::from_slice(&ack_bytes).unwrap();
        assert_eq!(ack_body["consumed"], 1);
        let (del_st, deliveries) =
            get(&app, "/api/v1/threads/t-ab/deliveries?state=consumed").await;
        assert_eq!(del_st, StatusCode::OK);
        assert_eq!(deliveries.as_array().unwrap().len(), 1);

        // Agent reply goes through transactional delivery + hop inheritance.
        let reply_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/threads/t-ab/reply")
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(
                        json!({"asMember": "codex@mini", "text": "done", "messageId": msg_id})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reply_res.status(), StatusCode::OK);

        // 5. GitHub repo binding + signed webhook + deduplication + failure escalation.
        let (gh_bind_st, _) = post(
            &app,
            "/api/v1/threads/t-ab/github/repos",
            json!({
                "githubHost": "github.com",
                "repoId": "998877",
                "fullName": "pai/pharos",
                "allowedEvents": ["pull_request", "check_run"]
            }),
        )
        .await;
        assert_eq!(gh_bind_st, StatusCode::OK);

        unsafe {
            std::env::set_var("PHAROS_GITHUB_WEBHOOK_SECRET", "test-webhook-secret");
        }
        let payload = serde_json::to_vec(&json!({
            "action": "completed",
            "repository": {"id": 998877, "full_name": "pai/pharos", "html_url": "https://github.com/pai/pharos"},
            "check_run": {"name": "ci", "conclusion": "failure"}
        }))
        .unwrap();
        let mac = crate::services::github::hmac_sha256(b"test-webhook-secret", &payload);
        let sig = format!(
            "sha256={}",
            mac.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let wh_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/github/webhooks")
                    .header("x-github-event", "check_run")
                    .header("x-github-delivery", "gh-deliv-1")
                    .header("x-hub-signature-256", sig.clone())
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_resp.status(), StatusCode::OK);
        let wh_bytes = wh_resp.into_body().collect().await.unwrap().to_bytes();
        let wh_json: serde_json::Value = serde_json::from_slice(&wh_bytes).unwrap();
        assert_eq!(wh_json["duplicate"], false);
        assert_eq!(wh_json["routedThreads"], json!(["t-ab"]));

        // Duplicate delivery ID is deduplicated without re-routing.
        let dup_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/github/webhooks")
                    .header("x-github-event", "check_run")
                    .header("x-github-delivery", "gh-deliv-1")
                    .header("x-hub-signature-256", sig)
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), StatusCode::OK);
        let dup_bytes = dup_resp.into_body().collect().await.unwrap().to_bytes();
        let dup_json: serde_json::Value = serde_json::from_slice(&dup_bytes).unwrap();
        assert_eq!(dup_json["duplicate"], true);
    }

    #[tokio::test]
    async fn p1_auth_separation_and_multi_provider_ambiguity_guards() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            pharos_thread::SqliteThreadStore::open(&dir.path().join("threads.db")).unwrap(),
        );
        let events = crate::EventBus::new(64);
        let threads = std::sync::Arc::new(crate::services::RealThreadService::new(
            std::sync::Arc::clone(&store),
            events.clone(),
        ));
        let sessions = std::sync::Arc::new(FakeSessionService::new(events.clone()));
        let state = AppState::new(
            threads,
            sessions as std::sync::Arc<dyn crate::services::SessionService>,
            events,
        )
        .with_thread_store(store.clone())
        .with_data_dir(dir.path().to_path_buf());
        let app = api_router(state.clone());

        let (st_t, _) = post(
            &app,
            "/api/v1/threads",
            json!({"threadId": "t-p1", "memberIds": ["human", "codex@mini"]}),
        )
        .await;
        assert_eq!(st_t, StatusCode::OK);
        let (st_j, j_body) = post(
            &app,
            "/api/v1/threads/t-p1/members/codex@mini/token",
            json!({}),
        )
        .await;
        assert_eq!(st_j, StatusCode::OK);
        let codex_token = j_body["memberToken"].as_str().unwrap().to_string();

        // Member token cannot mint another member's token (403).
        let mint_attempt = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/threads/t-p1/members/other/token")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mint_attempt.status(), StatusCode::FORBIDDEN);

        // Member token cannot impersonate human on reply (403).
        let human_spoof = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/threads/t-p1/reply")
                    .header("content-type", "application/json")
                    .header("x-pharos-member-token", &codex_token)
                    .body(Body::from(
                        json!({"asMember": "human", "text": "spoofed"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(human_spoof.status(), StatusCode::FORBIDDEN);

        // MultiProviderAdapter rejects duplicate native_id across providers/hosts.
        let lifecycle = std::sync::Arc::new(
            pharos_session::LifecycleStore::open_under_data_dir(dir.path()).unwrap(),
        );
        lifecycle
            .upsert_session_metadata(&pharos_session::SessionMetadataRecord {
                session_id: "s-codex-1".into(),
                host_id: "local".into(),
                agent_type: "codex".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("dup-native-1".into()),
                mode: None,
                model: None,
                title: String::new(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        lifecycle
            .upsert_session_metadata(&pharos_session::SessionMetadataRecord {
                session_id: "s-agy-1".into(),
                host_id: "mini".into(),
                agent_type: "agy".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("dup-native-1".into()),
                mode: None,
                model: None,
                title: String::new(),
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .unwrap();
        let dup_matches = lifecycle
            .list_session_metadata_by_native_id("dup-native-1")
            .unwrap();
        assert_eq!(dup_matches.len(), 2);
    }
}
