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
use crate::state::AppState;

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
    state: &AppState,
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
    State(state): State<AppState>,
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
    State(state): State<AppState>,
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
    State(state): State<AppState>,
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
        crate::services::session_queue_worker::drain_if_ready(&queue_state, &id).await;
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
    if question.state == "expired" {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::GONE,
            code: "expired",
            message: format!("question {request_id} expired at {}", question.expires_at),
            field: None,
        });
    }
    if !question.answerable {
        return Err(PharosApiError::Conflict {
            message: format!(
                "question {request_id} has no live provider request (answerable=false)"
            ),
        }
        .into());
    }
    let answers = (!body.answers.is_empty()).then(|| body.answers.clone());
    let response = state
        .questions
        .resolve(&request_id, body.outcome, answers, body.notes.clone())
        .await?;
    if response.already_resolved {
        // First answer wins; a replay is an explicit 409 with the effective
        // outcome so two browser tabs cannot race a second reply.
        return Err(ApiError::Web {
            status: axum::http::StatusCode::CONFLICT,
            code: "alreadyResolved",
            message: format!(
                "question {request_id} was already resolved as {:?}",
                response.outcome
            ),
            field: None,
        });
    }
    {
        // Keep the provider dispatch; if it fails undo the durable answer so a
        // retry can still deliver (no silently-consumed interaction).
        let native = QuestionResponse {
            request_id: request_id.clone(),
            outcome: body.outcome,
            answers: body.answers.clone(),
            notes: body.notes.clone(),
        };
        if let Err(error) = state
            .sessions
            .resolve_question_with_native(
                &id,
                &request_id,
                &question.native,
                &question.questions,
                &native,
            )
            .await
        {
            if let Err(revert_error) = state.questions.revert(&request_id).await {
                tracing::error!(
                    request_id = %request_id,
                    ?revert_error,
                    "failed to revert question answer after session dispatch error"
                );
            }
            return Err(ApiError::from_capability_error(error));
        }
    }
    if question.scope.is_some() {
        return Ok(Json(response));
    }
    crate::services::thread_delivery::replay_pending_wakes_for_session(
        &state,
        &id,
        Some(&request_id),
    )
    .await;
    let queue_state = state.clone();
    let queue_session_id = id.clone();
    tokio::spawn(async move {
        crate::services::session_queue_worker::drain_if_ready(&queue_state, &queue_session_id)
            .await;
    });
    Ok(Json(response))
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
        };
        assert!(resolved_event(&response).is_some());
        let replay = ResolveQuestionResponse {
            already_resolved: true,
            ..response
        };
        assert!(resolved_event(&replay).is_none());
    }
}
