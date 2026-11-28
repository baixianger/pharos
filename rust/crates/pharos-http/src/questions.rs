//! Question-family HTTP routes (REPORT §4.6).
//!
//! Questions are a separate domain from approvals: their own resolve endpoint,
//! outcome vocabulary and durable store, so an approval and a question can be
//! pending at the same time. Hydration is one call per session
//! (`GET .../interactions`) plus the additive `GET /api/v1/questions`.

use axum::Json;
use axum::extract::{Path, Query, State};
use pharos_api::{ClientEvent, PharosApiError, QuestionResponse};
use serde::Deserialize;

use crate::error::{ApiError, ApiResult};
use crate::services::{
    QuestionListResponse, ResolveQuestionRequest, ResolveQuestionResponse,
    SessionInteractionsResponse,
};
use crate::state::{AppState, NodeState};

/// Pending question snapshot route.
pub const QUESTIONS_ROUTE: &str = "/api/v1/questions";

/// Query string for the question snapshot endpoint.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionsQuery {
    /// `pending` (default) or `resolved`.
    pub state: Option<String>,
    pub session_id: Option<String>,
}

fn capabilities(
    capabilities: Vec<pharos_api::ProviderHitlCapabilities>,
) -> Option<Vec<pharos_api::ProviderHitlCapabilities>> {
    (!capabilities.is_empty()).then_some(capabilities)
}

/// Hydration must not present a dead provider request as answerable. When the
/// session service no longer holds the live interaction, the durable record is
/// marked `answerable: false` and the read model reflects it; nothing is
/// re-emitted to the provider.
async fn mark_dead_questions(
    state: &NodeState,
    mut questions: Vec<crate::services::QuestionView>,
) -> Vec<crate::services::QuestionView> {
    for question in &mut questions {
        if question.answerable
            && !state
                .sessions
                .has_live_interaction(&question.request_id)
                .await
            && (question.scope.is_some()
                || state
                    .sessions
                    .get_session(&question.session_id)
                    .await
                    .is_ok_and(|session| {
                        matches!(
                            session.status,
                            pharos_api::SessionActivityStatus::Stopped
                                | pharos_api::SessionActivityStatus::Unknown
                        )
                    }))
        {
            if let Err(error) = state
                .questions
                .mark_unanswerable(&question.request_id)
                .await
            {
                tracing::warn!(
                    request_id = %question.request_id,
                    ?error,
                    "failed to mark dead question unanswerable"
                );
            }
            question.answerable = false;
        }
    }
    questions
}

/// Serve the durable question snapshot.
pub async fn list_questions(
    State(state): State<NodeState>,
    Query(query): Query<QuestionsQuery>,
) -> ApiResult<Json<QuestionListResponse>> {
    let want_resolved = match query.state.as_deref() {
        None | Some("pending") => false,
        Some("resolved") => true,
        Some(other) => {
            return Err(PharosApiError::InvalidRequest {
                message: format!(
                    "unsupported questions state {other:?} (expected pending|resolved)"
                ),
            }
            .into());
        }
    };
    let session_id = query.session_id.filter(|value| !value.trim().is_empty());
    let questions = if want_resolved {
        state.questions.list_resolved(session_id).await?
    } else {
        let pending = state.questions.list_pending(session_id).await?;
        mark_dead_questions(&state, pending).await
    };
    let caps = state.sessions.hitl_capabilities().await.unwrap_or_default();
    Ok(Json(QuestionListResponse {
        questions,
        capabilities: capabilities(caps),
    }))
}

/// Hydration for reload/reconnect: both families, ordered by creation time.
pub async fn session_interactions(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<SessionInteractionsResponse>> {
    // Unknown sessions are an honest 404 rather than an invented empty page.
    let _ = state.sessions.get_session(&id).await?;
    let approvals = state.approvals.list_pending(Some(id.clone())).await?;
    let questions =
        mark_dead_questions(&state, state.questions.list_pending(Some(id)).await?).await;
    let caps = state.sessions.hitl_capabilities().await.unwrap_or_default();
    Ok(Json(SessionInteractionsResponse {
        approvals,
        questions,
        capabilities: capabilities(caps),
    }))
}

/// A dead provider request cannot be answered. Only an explicit dismissal can
/// remove it and unblock follow-ups; this never sends a response to an Agent.
pub async fn dismiss_stale_question(
    State(state): State<NodeState>,
    Path((id, request_id)): Path<(String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let question =
        state
            .questions
            .get(&request_id)
            .await?
            .ok_or_else(|| PharosApiError::InvalidRequest {
                message: format!("question {request_id} not found"),
            })?;
    if question.session_id != id {
        return Err(PharosApiError::InvalidRequest {
            message: "question belongs to another session".into(),
        }
        .into());
    }
    if question.state != "pending" || state.sessions.has_live_interaction(&request_id).await {
        return Err(PharosApiError::Conflict {
            message: "question is not stale".into(),
        }
        .into());
    }
    let session = state.sessions.get_session(&id).await?;
    if !matches!(
        session.status,
        pharos_api::SessionActivityStatus::Stopped | pharos_api::SessionActivityStatus::Unknown
    ) {
        return Err(PharosApiError::Conflict {
            message: "session is still active; question cannot be dismissed".into(),
        }
        .into());
    }
    state.questions.withdraw(&request_id).await?;
    state
        .events
        .publish(pharos_api::ClientEvent::QuestionExpired {
            request_id: request_id.clone(),
            reason: "stale request dismissed without an answer".into(),
        });
    let queue_state = state.clone();
    tokio::spawn(async move {
        crate::services::session_queue_worker::drain_node_if_ready(&queue_state, &id).await;
    });
    Ok(Json(
        serde_json::json!({"ok": true, "requestId": request_id, "state": "withdrawn"}),
    ))
}

/// Resolve one question idempotently: first answer wins, the provider reply is
/// sent on the real channel, and a failed dispatch reverts the durable answer so
/// the card stays retryable (REPORT §4.6).
pub async fn resolve_question(
    State(state): State<AppState>,
    Path((id, request_id)): Path<(String, String)>,
    Json(body): Json<ResolveQuestionRequest>,
) -> ApiResult<Json<ResolveQuestionResponse>> {
    let (response, session_scope) = resolve_question_core(
        &state.node_state(),
        id.clone(),
        request_id.clone(),
        body,
        None,
    )
    .await?;
    if session_scope
        && !response.0.already_resolved
        && response.0.delivery_state == Some(pharos_hitl::NativeDelivery::Acknowledged)
    {
        crate::services::thread_delivery::replay_pending_wakes_for_session(
            &state,
            &id,
            Some(&request_id),
        )
        .await;
        let node = state.node_state();
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_node_if_ready(&node, &id).await;
        });
    }
    Ok(response)
}

pub async fn node_resolve_question(
    State(state): State<NodeState>,
    Path((id, request_id)): Path<(String, String)>,
    Json(body): Json<ResolveQuestionRequest>,
) -> ApiResult<Json<ResolveQuestionResponse>> {
    let (response, session_scope) =
        resolve_question_core(&state, id.clone(), request_id, body, None).await?;
    if session_scope
        && !response.0.already_resolved
        && response.0.delivery_state == Some(pharos_hitl::NativeDelivery::Acknowledged)
    {
        tokio::spawn(async move {
            crate::services::session_queue_worker::drain_node_if_ready(&state, &id).await;
        });
    }
    Ok(response)
}

pub(crate) async fn resolve_question_core(
    state: &NodeState,
    id: String,
    request_id: String,
    body: ResolveQuestionRequest,
    effect_guard: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> ApiResult<(Json<ResolveQuestionResponse>, bool)> {
    let Some(question) = state.questions.get(&request_id).await? else {
        return Err(PharosApiError::InvalidRequest {
            message: format!("question {request_id} not found"),
        }
        .into());
    };
    if question.session_id != id {
        return Err(PharosApiError::InvalidRequest {
            message: format!(
                "question {request_id} belongs to session {}, not {id}",
                question.session_id
            ),
        }
        .into());
    }
    if question.state == "expired" && question.revision.is_none() {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::GONE,
            code: "expired",
            message: format!("question {request_id} expired at {}", question.expires_at),
            field: None,
        });
    }
    if !question.answerable && question.revision.is_none() {
        return Err(PharosApiError::Conflict {
            message: format!(
                "question {request_id} has no live provider request (answerable=false)"
            ),
        }
        .into());
    }
    let revision = body
        .revision
        .ok_or_else(|| PharosApiError::InvalidRequest {
            message: "question revision is required".into(),
        })?;
    let fingerprint =
        body.fingerprint
            .as_deref()
            .ok_or_else(|| PharosApiError::InvalidRequest {
                message: "question fingerprint is required".into(),
            })?;
    let operation = body
        .operation_id
        .as_deref()
        .ok_or_else(|| PharosApiError::InvalidRequest {
            message: "question operationId is required".into(),
        })?;
    let answers = (!body.answers.is_empty()).then(|| body.answers.clone());
    let dispatch = state
        .questions
        .begin_native(
            &id,
            &request_id,
            revision,
            fingerprint,
            operation,
            body.outcome,
            answers,
            body.notes.clone(),
        )
        .await?;
    if dispatch {
        let mut cancel_guard = crate::router::NativeDispatchCancelGuard::new(state, &request_id, operation, true);
        if effect_guard.is_some_and(|guard| !guard()) {
            state
                .questions
                .reject_pre_send_native(&id, &request_id, operation)
                .await?;
            return Err(ApiError::Web {
                status: axum::http::StatusCode::FORBIDDEN,
                code: "forbidden",
                message: "HITL authorization changed.".into(),
                field: None,
            });
        }
        // Dispatch only the card selected by the successful durable CAS.
        let bound = state.questions.get(&request_id).await?.ok_or_else(|| {
            PharosApiError::InvalidRequest {
                message: "question no longer exists".into(),
            }
        })?;
        if bound.withdrawn || !bound.answerable {
            state
                .questions
                .reject_pre_send_native(&id, &request_id, operation)
                .await?;
            return Err(PharosApiError::Conflict {
                message: "question withdrawn before dispatch".into(),
            }
            .into());
        }
        if effect_guard.is_some_and(|guard| !guard()) {
            state
                .questions
                .reject_pre_send_native(&id, &request_id, operation)
                .await?;
            return Err(ApiError::Web {
                status: axum::http::StatusCode::FORBIDDEN,
                code: "forbidden",
                message: "HITL authorization changed.".into(),
                field: None,
            });
        }
        let native = QuestionResponse {
            request_id: request_id.clone(),
            outcome: body.outcome,
            answers: body.answers.clone(),
            notes: body.notes.clone(),
        };
        let result = state
            .sessions
            .resolve_question_bound(&id, &request_id, &bound, &native)
            .await;
        let delivery = result
            .as_ref()
            .cloned()
            .unwrap_or(pharos_hitl::NativeDelivery::Uncertain);
        state
            .questions
            .finish_native(&request_id, operation, delivery)
            .await?;
        cancel_guard.disarm();
        if let Err(error) = result {
            return Err(crate::router::safe_native_dispatch_error(error));
        }
    }
    let current =
        state
            .questions
            .get(&request_id)
            .await?
            .ok_or_else(|| PharosApiError::InvalidRequest {
                message: "question no longer exists".into(),
            })?;
    Ok((
        Json(ResolveQuestionResponse {
            ok: true,
            request_id,
            state: current.state,
            outcome: body.outcome,
            answers: None,
            already_resolved: !dispatch,
            answerable: current.answerable,
            delivery_state: current.delivery_state,
        }),
        question.scope.is_none(),
    ))
}

async fn server_question(
    state: &AppState,
    request_id: &str,
) -> Result<crate::services::QuestionView, PharosApiError> {
    let question =
        state
            .questions
            .get(request_id)
            .await?
            .ok_or_else(|| PharosApiError::InvalidRequest {
                message: "server question not found".into(),
            })?;
    if question
        .scope
        .as_ref()
        .is_none_or(|scope| scope.kind != "server")
    {
        return Err(PharosApiError::InvalidRequest {
            message: "question is not server-scoped".into(),
        });
    }
    Ok(question)
}

pub async fn resolve_server_question(
    State(state): State<AppState>,
    Path(request_id): Path<String>,
    Json(body): Json<ResolveQuestionRequest>,
) -> ApiResult<Json<ResolveQuestionResponse>> {
    let question = server_question(&state, &request_id).await?;
    if !state.sessions.has_live_interaction(&request_id).await {
        state.questions.mark_unanswerable(&request_id).await?;
        return Err(PharosApiError::Conflict {
            message: "server question no longer has a live provider request".into(),
        }
        .into());
    }
    resolve_question(
        State(state),
        Path((question.session_id, request_id)),
        Json(body),
    )
    .await
}

pub async fn dismiss_server_question(
    State(state): State<AppState>,
    Path(request_id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let question = server_question(&state, &request_id).await?;
    if question.state != "pending" || state.sessions.has_live_interaction(&request_id).await {
        return Err(PharosApiError::Conflict {
            message: "server question is not stale".into(),
        }
        .into());
    }
    state.questions.withdraw(&request_id).await?;
    state.events.publish(ClientEvent::QuestionExpired {
        request_id: request_id.clone(),
        reason: "stale server request dismissed".into(),
    });
    Ok(Json(
        serde_json::json!({"ok":true,"requestId":request_id,"state":"withdrawn"}),
    ))
}

pub async fn server_question_external_url(
    State(state): State<AppState>,
    Path((request_id, field_id)): Path<(String, String)>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let question = server_question(&state, &request_id).await?;
    let url = state
        .sessions
        .question_external_url(&question.session_id, &request_id, &field_id)
        .await?;
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (axum::http::header::REFERRER_POLICY, "no-referrer"),
        ],
        Json(serde_json::json!({"url":url})),
    ))
}

/// `QuestionResolved` events are emitted by the session layer after a real
/// dispatch; expose the constructor so the route/event shape stays in one place.
pub fn resolved_event(response: &ResolveQuestionResponse) -> Option<ClientEvent> {
    (!response.already_resolved).then(|| ClientEvent::QuestionResolved {
        request_id: response.request_id.clone(),
        outcome: response.outcome,
        answers: response.answers.clone().unwrap_or_default(),
        notes: None,
    })
}

/// Exact owner-scoped receipt. 404 is unknown, never proof of rejection.
pub async fn node_hitl_operation_receipt(
    State(state): State<NodeState>,
    Path((session, kind, interaction, operation)): Path<(String, String, String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    hitl_operation_receipt(&state, session, kind, interaction, operation).await
}
pub async fn app_hitl_operation_receipt(
    State(state): State<AppState>,
    Path((session, kind, interaction, operation)): Path<(String, String, String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    hitl_operation_receipt(&state.node_state(), session, kind, interaction, operation).await
}
async fn hitl_operation_receipt(
    state: &NodeState,
    session: String,
    kind: String,
    interaction: String,
    operation: String,
) -> ApiResult<Json<serde_json::Value>> {
    if operation.is_empty() || operation.len() > 128 {
        return Err(PharosApiError::InvalidRequest {
            message: "invalid operation".into(),
        }
        .into());
    }
    let (same_scope, rejected, matched, delivery) = match kind.as_str() {
        "approval" => {
            let card = state.approvals.get(&interaction).await?;
            match card {
                Some(card) if card.session_id == session => {
                    let rejected = state
                        .approvals
                        .rejected_native(&session, &interaction, &operation)
                        .await?;
                    (
                        true,
                        rejected,
                        card.operation_id.as_deref() == Some(&operation),
                        card.delivery_state,
                    )
                }
                _ => (false, false, false, None),
            }
        }
        "question" => {
            let card = state.questions.get(&interaction).await?;
            match card {
                Some(card) if card.session_id == session => {
                    let rejected = state
                        .questions
                        .rejected_native(&session, &interaction, &operation)
                        .await?;
                    (
                        true,
                        rejected,
                        card.operation_id.as_deref() == Some(&operation),
                        card.delivery_state,
                    )
                }
                _ => (false, false, false, None),
            }
        }
        _ => {
            return Err(PharosApiError::InvalidRequest {
                message: "invalid interaction kind".into(),
            }
            .into());
        }
    };
    if !same_scope || (!rejected && !matched) {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::NOT_FOUND,
            code: "unknownOperation",
            message: "Operation outcome is unknown.".into(),
            field: None,
        });
    }
    let status = if rejected {
        "rejected"
    } else {
        match delivery {
            Some(pharos_hitl::NativeDelivery::Dispatching) => "applying",
            Some(pharos_hitl::NativeDelivery::SentUnconfirmed) => "sentUnconfirmed",
            Some(pharos_hitl::NativeDelivery::Acknowledged) => "acknowledged",
            Some(pharos_hitl::NativeDelivery::Withdrawn) => "withdrawn",
            Some(pharos_hitl::NativeDelivery::Pending) => "pending",
            _ => "uncertain",
        }
    };
    Ok(Json(
        serde_json::json!({"sessionId":session,"kind":kind,"interactionId":interaction,"operationId":operation,"status":status}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_api::QuestionAnswerDisposition;

    #[test]
    fn resolved_event_is_only_synthesized_for_a_new_answer() {
        let response = ResolveQuestionResponse {
            ok: true,
            request_id: "q1".into(),
            state: "resolved".into(),
            outcome: QuestionAnswerDisposition::Answered,
            answers: None,
            already_resolved: false,
            answerable: true,
            delivery_state: None,
        };
        assert!(resolved_event(&response).is_some());
        let replay = ResolveQuestionResponse {
            already_resolved: true,
            ..response
        };
        assert!(resolved_event(&replay).is_none());
    }
}
