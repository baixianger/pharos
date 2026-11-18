//! Persistent questions service — the question family's durable snapshot.
//!
//! Mirrors [`super::approval::ApprovalService`], but stores questions in their
//! own file namespace (`pending-questions.json` by default) because questions
//! are not approvals (REPORT §4.1/§4.6). Both families can be pending at once.

use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use pharos_api::{
    ClientEvent, NativeRef, PharosApiError, Question, QuestionAnswerDisposition, QuestionIntent,
    QuestionRequest, QuestionnaireAnswer,
};
use pharos_hitl::{
    PendingQuestionStore, QuestionRegistry, QuestionResolveOutcome, QuestionStoreError,
    StoredQuestion, SystemWallClock, WallClock,
};
use serde::{Deserialize, Serialize};
use time::Duration;

use super::approval::AnsweredQuestionView;

fn store_error(error: QuestionStoreError) -> PharosApiError {
    match error {
        QuestionStoreError::Invalid(message) => PharosApiError::InvalidRequest { message },
        other => PharosApiError::OperationFailed {
            message: other.to_string(),
        },
    }
}

/// Wire view of one durable question record (flat, directly renderable).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionView {
    pub request_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<pharos_api::ServerQuestionScope>,
    /// Exact native correlation so a reply can be retried after a restart.
    #[serde(default)]
    pub native: NativeRef,
    #[serde(default)]
    pub intent: QuestionIntent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub questions: Vec<Question>,
    #[serde(default)]
    pub is_blocking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// `pending` / `resolved` / `expired`.
    pub state: String,
    pub created_at: String,
    pub expires_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<QuestionAnswerDisposition>,
    /// Redacted answers only (secrets never leave the provider reply).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<AnsweredQuestionView>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// False once the provider channel is gone: the card stays read-only.
    #[serde(default)]
    pub answerable: bool,
}

impl From<StoredQuestion> for QuestionView {
    fn from(record: StoredQuestion) -> Self {
        let answers = record.answers.as_ref().map(|answers| {
            record
                .questions
                .iter()
                .map(|question| {
                    let answer = answers
                        .iter()
                        .find(|answer| answer.question_id == question.id);
                    if question.is_secret() {
                        AnsweredQuestionView {
                            question_id: question.id.clone(),
                            question: question.prompt.clone(),
                            selected: Vec::new(),
                            text: None,
                            secret_provided: answer.is_some(),
                        }
                    } else {
                        AnsweredQuestionView {
                            question_id: question.id.clone(),
                            question: question.prompt.clone(),
                            selected: answer
                                .map(|answer| answer.selected.clone())
                                .unwrap_or_default(),
                            text: answer.and_then(|answer| answer.text.clone()),
                            secret_provided: false,
                        }
                    }
                })
                .collect()
        });
        let state = record.state_str().to_string();
        Self {
            request_id: record.request_id,
            session_id: record.session_id,
            scope: record.scope,
            native: record.native,
            intent: record.intent,
            title: record.title,
            questions: record.questions,
            is_blocking: record.is_blocking,
            timeout_ms: record.timeout_ms,
            state,
            created_at: record.created_at,
            expires_at: record.expires_at,
            outcome: record.outcome,
            answers,
            notes: record.notes,
            answerable: record.answerable,
        }
    }
}

/// `GET /api/v1/questions` response body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionListResponse {
    pub questions: Vec<QuestionView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<pharos_api::ProviderHitlCapabilities>>,
}

/// `GET /api/v1/sessions/{id}/interactions` response body: both families at
/// once, each independently anchored in the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInteractionsResponse {
    pub approvals: Vec<super::approval::PendingApprovalView>,
    pub questions: Vec<QuestionView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<pharos_api::ProviderHitlCapabilities>>,
}

/// `POST /api/v1/sessions/{id}/questions/{requestId}/resolve` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveQuestionRequest {
    /// `answered` (alias `accepted`) / `skipped` / `cancelled` / `timedOut`.
    pub outcome: QuestionAnswerDisposition,
    #[serde(default)]
    pub answers: Vec<QuestionnaireAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Idempotency key for double-submit from two tabs; never dispatched twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// Resolve response (200) / conflict body fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveQuestionResponse {
    pub ok: bool,
    pub request_id: String,
    pub state: String,
    pub outcome: QuestionAnswerDisposition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<QuestionnaireAnswer>>,
    /// True when an earlier answer already took effect (idempotent replay).
    pub already_resolved: bool,
    #[serde(default)]
    pub answerable: bool,
}

fn resolve_response(record: StoredQuestion, already_resolved: bool) -> ResolveQuestionResponse {
    let state = record.state_str().to_string();
    ResolveQuestionResponse {
        ok: true,
        request_id: record.request_id,
        state,
        outcome: record.outcome.unwrap_or(QuestionAnswerDisposition::Skipped),
        answers: record.answers,
        already_resolved,
        answerable: record.answerable,
    }
}

fn map_resolve_outcome(
    request_id: &str,
    outcome: QuestionResolveOutcome,
) -> Result<ResolveQuestionResponse, PharosApiError> {
    match outcome {
        QuestionResolveOutcome::Resolved(record) => Ok(resolve_response(record, false)),
        QuestionResolveOutcome::AlreadyResolved(record) => Ok(resolve_response(record, true)),
        QuestionResolveOutcome::Expired(record) => Err(PharosApiError::Conflict {
            message: format!(
                "question {} expired at {}",
                record.request_id, record.expires_at
            ),
        }),
        QuestionResolveOutcome::NotFound => Err(PharosApiError::InvalidRequest {
            message: format!("question {request_id} not found"),
        }),
    }
}

fn default_timeout() -> Duration {
    Duration::seconds(pharos_hitl::HITL_TIMEOUT_SECS as i64)
}

/// Durable question surface mounted by the HTTP layer.
#[async_trait]
pub trait QuestionService: Send + Sync {
    async fn record(&self, request: QuestionRequest) -> Result<(), PharosApiError>;

    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError>;

    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError>;

    async fn get(&self, request_id: &str) -> Result<Option<QuestionView>, PharosApiError>;

    /// Apply an answer idempotently (first answer wins).
    async fn resolve(
        &self,
        request_id: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
    ) -> Result<ResolveQuestionResponse, PharosApiError>;

    /// Undo an answer whose adapter dispatch failed (card stays retryable).
    async fn revert(&self, request_id: &str) -> Result<(), PharosApiError>;

    async fn withdraw(&self, request_id: &str) -> Result<(), PharosApiError>;

    /// Mark a still-pending question unanswerable because the provider channel
    /// is gone (hydration after a restart). Never re-emits to the provider.
    async fn mark_unanswerable(&self, _request_id: &str) -> Result<(), PharosApiError> {
        Ok(())
    }

    /// Persist question lifecycle events announced on the WS bus.
    async fn apply_event(&self, event: &ClientEvent) -> Result<(), PharosApiError> {
        match event {
            ClientEvent::QuestionRequested { request } => self.record(request.clone()).await,
            ClientEvent::QuestionResolved {
                request_id,
                outcome,
                answers,
                notes,
            } => match self
                .resolve(
                    request_id,
                    *outcome,
                    (!answers.is_empty()).then(|| answers.clone()),
                    notes.clone(),
                )
                .await
            {
                // A resolved event for an unknown question is benign.
                Err(PharosApiError::InvalidRequest { .. }) => Ok(()),
                other => other.map(|_| ()),
            },
            ClientEvent::QuestionExpired { request_id, .. } => {
                // Provider gone: keep the record read-only, never re-emit.
                let _ = self.withdraw(request_id).await;
                Ok(())
            }
            ClientEvent::QuestionPending { request_id, .. } => {
                // The card stays answerable; the durable record already is.
                let _ = self.get(request_id).await?;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// In-memory default (used by `AppState::new` / tests without a data dir).
#[derive(Debug)]
pub struct InMemoryQuestionService<C: WallClock = SystemWallClock> {
    registry: Mutex<QuestionRegistry<C>>,
}

impl Default for InMemoryQuestionService {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryQuestionService {
    pub fn new() -> Self {
        Self::with_clock(SystemWallClock)
    }
}

impl<C: WallClock> InMemoryQuestionService<C> {
    pub fn with_clock(clock: C) -> Self {
        Self {
            registry: Mutex::new(QuestionRegistry::new(clock, default_timeout())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, QuestionRegistry<C>> {
        self.registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl<C: WallClock> QuestionService for InMemoryQuestionService<C> {
    async fn record(&self, request: QuestionRequest) -> Result<(), PharosApiError> {
        self.lock().record(&request).map_err(store_error)?;
        Ok(())
    }

    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError> {
        let mut registry = self.lock();
        registry.prune().map_err(store_error)?;
        Ok(registry
            .collect_pending(session_id.as_deref())
            .into_iter()
            .map(QuestionView::from)
            .collect())
    }

    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError> {
        let mut registry = self.lock();
        registry.prune().map_err(store_error)?;
        Ok(registry
            .collect_resolved(session_id.as_deref())
            .into_iter()
            .map(QuestionView::from)
            .collect())
    }

    async fn get(&self, request_id: &str) -> Result<Option<QuestionView>, PharosApiError> {
        Ok(self
            .lock()
            .get(request_id)
            .map_err(store_error)?
            .map(QuestionView::from))
    }

    async fn resolve(
        &self,
        request_id: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
    ) -> Result<ResolveQuestionResponse, PharosApiError> {
        let outcome = self
            .lock()
            .resolve(request_id, outcome, answers, notes)
            .map_err(store_error)?;
        map_resolve_outcome(request_id, outcome)
    }

    async fn revert(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.lock()
            .revert_resolution(request_id)
            .map_err(store_error)?;
        Ok(())
    }

    async fn withdraw(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.lock().withdraw(request_id);
        Ok(())
    }

    async fn mark_unanswerable(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.lock()
            .mark_unanswerable(request_id)
            .map_err(store_error)?;
        Ok(())
    }
}

/// File-backed service: pending questions survive restarts.
#[derive(Debug)]
pub struct FileQuestionService<C: WallClock = SystemWallClock> {
    store: PendingQuestionStore<C>,
}

impl FileQuestionService<SystemWallClock> {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, QuestionStoreError> {
        PendingQuestionStore::open(path).map(Self::from_store)
    }
}

impl<C: WallClock> FileQuestionService<C> {
    pub fn from_store(store: PendingQuestionStore<C>) -> Self {
        Self { store }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }
}

#[async_trait]
impl<C: WallClock> QuestionService for FileQuestionService<C> {
    async fn record(&self, request: QuestionRequest) -> Result<(), PharosApiError> {
        self.store.record(&request).map_err(store_error)?;
        Ok(())
    }

    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError> {
        Ok(self
            .store
            .list_pending(session_id.as_deref())
            .map_err(store_error)?
            .into_iter()
            .map(QuestionView::from)
            .collect())
    }

    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<QuestionView>, PharosApiError> {
        Ok(self
            .store
            .list_resolved(session_id.as_deref())
            .map_err(store_error)?
            .into_iter()
            .map(QuestionView::from)
            .collect())
    }

    async fn get(&self, request_id: &str) -> Result<Option<QuestionView>, PharosApiError> {
        Ok(self
            .store
            .get(request_id)
            .map_err(store_error)?
            .map(QuestionView::from))
    }

    async fn resolve(
        &self,
        request_id: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
    ) -> Result<ResolveQuestionResponse, PharosApiError> {
        let outcome = self
            .store
            .resolve(request_id, outcome, answers, notes)
            .map_err(store_error)?;
        map_resolve_outcome(request_id, outcome)
    }

    async fn revert(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.store
            .revert_resolution(request_id)
            .map_err(store_error)?;
        Ok(())
    }

    async fn withdraw(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.store.withdraw(request_id).map_err(store_error)?;
        Ok(())
    }

    async fn mark_unanswerable(&self, request_id: &str) -> Result<(), PharosApiError> {
        self.store
            .mark_unanswerable(request_id)
            .map_err(store_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use pharos_api::{Provider, QuestionAnswerDisposition, QuestionRequest, Transport};

    use super::*;

    fn request(id: &str, session: &str) -> QuestionRequest {
        QuestionRequest {
            request_id: id.into(),
            session_id: session.into(),
            scope: None,
            native: NativeRef::new(
                Provider::Dsh,
                Transport::EventWaterfall,
                "user-questions/request",
            ),
            intent: QuestionIntent::Generic,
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
    async fn in_memory_question_snapshot_is_first_wins() {
        let service = InMemoryQuestionService::new();
        service.record(request("q1", "s1")).await.expect("record");
        service.record(request("q2", "s2")).await.expect("record");
        assert_eq!(service.list_pending(None).await.expect("list").len(), 2);
        assert_eq!(
            service
                .list_pending(Some("s2".into()))
                .await
                .expect("filtered")
                .len(),
            1
        );
        let first = service
            .resolve(
                "q1",
                QuestionAnswerDisposition::Answered,
                Some(vec![QuestionnaireAnswer {
                    question_id: "env".into(),
                    selected: vec!["prod".into()],
                    text: None,
                }]),
                None,
            )
            .await
            .expect("resolve");
        assert!(!first.already_resolved);
        let replay = service
            .resolve("q1", QuestionAnswerDisposition::Cancelled, None, None)
            .await
            .expect("replay");
        assert!(replay.already_resolved);
        assert_eq!(replay.outcome, QuestionAnswerDisposition::Answered);
    }

    #[tokio::test]
    async fn apply_event_records_question_events() {
        let service = InMemoryQuestionService::new();
        service
            .apply_event(&ClientEvent::QuestionRequested {
                request: request("q1", "s1"),
            })
            .await
            .expect("requested");
        assert_eq!(service.list_pending(None).await.expect("list").len(), 1);
        service
            .apply_event(&ClientEvent::QuestionResolved {
                request_id: "q1".into(),
                outcome: QuestionAnswerDisposition::Cancelled,
                answers: Vec::new(),
                notes: None,
            })
            .await
            .expect("resolved");
        assert!(service.list_pending(None).await.expect("list").is_empty());
    }
}
