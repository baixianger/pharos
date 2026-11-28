//! Persistent approvals service: durable pending snapshot + idempotent decisions.
//!
//! The browser loses live `ApprovalRequired` events on reload / WebSocket
//! reconnect. [`ApprovalService`] exposes the durable pending set (backed by
//! `pharos-hitl`'s file store in production, in-memory by default) and records
//! decisions idempotently. Decisions decided elsewhere (adapter/session layer)
//! arrive through [`crate::state::AppState::spawn_approval_tap`].

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use pharos_api::{ApprovalDecision, ApprovalKind, ApprovalRequest, ClientEvent, PharosApiError};
use pharos_hitl::{
    redact_questionnaire_answers, ApprovalRegistry, ApprovalStoreError, PendingApprovalStore,
    QuestionnaireAnswer, RecordOutcome, ResolveOutcome, StoredApproval, StoredDecision,
    SystemWallClock, WallClock, HITL_TIMEOUT_SECS,
};
use serde::{Deserialize, Serialize};
use time::Duration;

/// One answered question in a read-only "answered" view.
///
/// A secret answer is represented by `secret_provided: true` and never by its
/// text, so the value cannot leak through the snapshot, the UI, or logs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnsweredQuestionView {
    pub question_id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// True when a secret answer was provided (value intentionally omitted).
    #[serde(default)]
    pub secret_provided: bool,
}

/// Wire view of one approval (flat shape front-ends can render directly).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalView {
    pub approval_id: String,
    pub session_id: String,
    /// Exact native correlation persisted on the durable record, so the UI (and
    /// a restarted process) can address the reply without guessing.
    #[serde(default)]
    pub native: pharos_api::NativeRef,
    pub kind: ApprovalKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_choices: Option<Vec<String>>,
    /// `pending` / `resolved` / `expired`.
    pub state: String,
    /// RFC3339 creation timestamp.
    pub created_at: String,
    /// RFC3339 timestamp after which the approval expires (45m HITL window).
    pub expires_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_state: Option<pharos_hitl::NativeDelivery>,
    #[serde(default)]
    pub withdrawn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// Effective decision for a resolved approval (`allowedOnce`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// Redacted answered questions for a resolved questionnaire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<AnsweredQuestionView>>,
}

impl From<StoredApproval> for PendingApprovalView {
    fn from(record: StoredApproval) -> Self {
        let state = record.state_str().to_string();
        let decision = record
            .decision
            .map(|decision| decision.as_str().to_string());
        let answers = record.questionnaire_answers.as_ref().map(|answers| {
            // Re-redact on read: stores written by older builds may still hold
            // a secret value, and every read surface must stay safe.
            redact_answers(&record.kind, answers)
        });
        Self {
            approval_id: record.approval_id,
            session_id: record.session_id,
            native: record.native,
            kind: record.kind,
            available_choices: record.available_choices,
            state,
            created_at: record.created_at,
            expires_at: record.expires_at,
            revision: None,
            fingerprint: None,
            delivery_state: None,
            withdrawn: false,
            operation_id: None,
            decision,
            answers,
        }
    }
}

fn redact_answers(
    kind: &ApprovalKind,
    answers: &[QuestionnaireAnswer],
) -> Vec<AnsweredQuestionView> {
    let redacted = redact_questionnaire_answers(kind, answers);
    let ApprovalKind::StructuredQuestionnaire { questions, .. } = kind else {
        return Vec::new();
    };
    questions
        .iter()
        .map(|question| {
            let answer = redacted
                .iter()
                .find(|answer| answer.question_id == question.id);
            if question.is_secret() {
                AnsweredQuestionView {
                    question_id: question.id.clone(),
                    question: question.question.clone(),
                    selected: Vec::new(),
                    text: None,
                    secret_provided: answer.is_some(),
                }
            } else {
                AnsweredQuestionView {
                    question_id: question.id.clone(),
                    question: question.question.clone(),
                    selected: answer
                        .map(|answer| answer.selected.clone())
                        .unwrap_or_default(),
                    text: answer.and_then(|answer| answer.text.clone()),
                    secret_provided: false,
                }
            }
        })
        .collect()
}

/// `GET /api/v1/approvals?state=pending` response body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalListResponse {
    pub approvals: Vec<PendingApprovalView>,
    /// Provider HITL capability flags for the configured session adapter
    /// (additive; absent when the backend advertises none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<pharos_api::ProviderHitlCapabilities>>,
}

/// `POST /api/v1/sessions/{id}/approval` response body (additive to `{ok:true}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalResponse {
    pub ok: bool,
    pub approval_id: String,
    pub state: String,
    pub decision: ApprovalDecision,
    /// True when an earlier decision already took effect (idempotent replay).
    pub already_resolved: bool,
}

/// `POST /api/v1/sessions/{id}/approval` body — superset of the frozen
/// `ResolveApprovalRequest`: adds the `cancelled` decision and structured
/// questionnaire answers. Legacy bodies (`{approvalId, decision}`) are
/// unchanged on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalDecisionRequest {
    pub approval_id: String,
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    pub decision: StoredDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questionnaire_answers: Option<Vec<QuestionnaireAnswer>>,
}

/// `POST /api/v1/sessions/{id}/approval` response for extended decisions.
///
/// Legacy fields (`ok`, `approvalId`, `state`, `decision`, `alreadyResolved`)
/// keep their shapes; `questionnaireAnswers` is present only when answers were
/// recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtendedResolveApprovalResponse {
    pub ok: bool,
    pub approval_id: String,
    pub state: String,
    pub decision: StoredDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questionnaire_answers: Option<Vec<QuestionnaireAnswer>>,
    /// True when an earlier decision already took effect (idempotent replay).
    pub already_resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_state: Option<pharos_hitl::NativeDelivery>,
}

/// Durable approval surface mounted by the HTTP layer.
#[async_trait]
pub trait ApprovalService: Send + Sync {
    async fn reject_without_dispatch(
        &self,
        _session: &str,
        _id: &str,
        _operation: &str,
        _revision: u64,
        _fingerprint: &str,
    ) -> Result<(), PharosApiError> {
        Err(PharosApiError::OperationFailed {
            message: "native operation receipt unavailable".into(),
        })
    }
    async fn list_all_for_owner(
        &self,
        session: String,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        let mut cards = self.list_pending(Some(session.clone())).await?;
        cards.extend(self.list_resolved(Some(session)).await?);
        Ok(cards)
    }
    async fn reject_pre_send_native(
        &self,
        _session: &str,
        _id: &str,
        _operation: &str,
    ) -> Result<(), PharosApiError> {
        Err(PharosApiError::OperationFailed {
            message: "native operation receipt unavailable".into(),
        })
    }
    async fn rejected_native(
        &self,
        _session: &str,
        _id: &str,
        _operation: &str,
    ) -> Result<bool, PharosApiError> {
        Ok(false)
    }
    async fn begin_native(
        &self,
        _session: &str,
        _id: &str,
        _revision: u64,
        _fingerprint: &str,
        _operation: &str,
        _decision: StoredDecision,
        _answers: Option<Vec<QuestionnaireAnswer>>,
    ) -> Result<bool, PharosApiError> {
        Err(PharosApiError::OperationFailed {
            message: "revision-bound native approval is unavailable".into(),
        })
    }
    async fn finish_native(
        &self,
        _id: &str,
        _operation: &str,
        _delivery: pharos_hitl::NativeDelivery,
    ) -> Result<(), PharosApiError> {
        Err(PharosApiError::OperationFailed {
            message: "revision-bound native approval is unavailable".into(),
        })
    }
    /// Upsert an approval announced by a session/adapter (`ApprovalRequired` /
    /// `ApprovalUpdated`). Resolved approvals are never resurrected.
    async fn record(&self, approval: ApprovalRequest) -> Result<(), PharosApiError>;

    /// Pending approvals, optionally filtered by session, oldest first.
    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError>;

    /// Recently resolved approvals, oldest first, optionally scoped to one
    /// session. Backs the UI's read-only "answered" cards.
    ///
    /// Default: no history is exposed (an implementation that does not store
    /// resolved approvals must not invent them).
    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        let _ = session_id;
        Ok(Vec::new())
    }

    /// Look up one approval (any state; `None` when unknown/pruned).
    async fn get(&self, approval_id: &str) -> Result<Option<PendingApprovalView>, PharosApiError>;

    /// Apply a decision idempotently. First decision wins; later calls return
    /// `already_resolved = true` with the effective decision.
    async fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ResolveApprovalResponse, PharosApiError>;

    /// Undo a just-recorded decision when the downstream session/adapter
    /// dispatch failed, so the approval stays pending and retryable.
    async fn revert_decision(&self, approval_id: &str) -> Result<(), PharosApiError>;

    /// Apply an extended decision (`cancelled`) plus structured questionnaire
    /// answers. First decision wins, exactly like [`Self::resolve`].
    ///
    /// Default: maps freeze-compatible decisions onto [`Self::resolve`];
    /// `cancelled` on a service without extended support is an explicit error.
    async fn resolve_with(
        &self,
        approval_id: &str,
        decision: StoredDecision,
        answers: Option<Vec<QuestionnaireAnswer>>,
    ) -> Result<ExtendedResolveApprovalResponse, PharosApiError> {
        let Some(api_decision) = decision.to_api() else {
            return Err(PharosApiError::OperationFailed {
                message: "this approval service does not support cancelled decisions".into(),
            });
        };
        // Answers cannot be carried through the legacy response; a service that
        // does not override this method must not claim they were stored.
        if answers.is_some_and(|answers| !answers.is_empty()) {
            return Err(PharosApiError::OperationFailed {
                message: "this approval service does not support questionnaire answers".into(),
            });
        }
        let legacy = self.resolve(approval_id, api_decision).await?;
        Ok(ExtendedResolveApprovalResponse {
            ok: legacy.ok,
            approval_id: legacy.approval_id,
            state: legacy.state,
            decision,
            questionnaire_answers: None,
            already_resolved: legacy.already_resolved,
            delivery_state: None,
        })
    }

    /// Drop a withdrawn approval.
    async fn withdraw(&self, approval_id: &str) -> Result<(), PharosApiError>;

    /// Persist a change announced on the WS event bus (see the approval tap).
    async fn apply_event(&self, event: &ClientEvent) -> Result<(), PharosApiError> {
        match event {
            ClientEvent::ApprovalRequired { approval }
            | ClientEvent::ApprovalUpdated { approval } => self.record(approval.clone()).await,
            ClientEvent::ApprovalResolved {
                approval_id,
                decision,
            } => match self.resolve(approval_id, *decision).await {
                // An event for an approval we never persisted is benign: there
                // is nothing for the snapshot to hide.
                Err(PharosApiError::ApprovalNotFound { .. }) => Ok(()),
                other => other.map(|_| ()),
            },
            ClientEvent::ApprovalWithdrawn { approval_id } => self.withdraw(approval_id).await,
            _ => Ok(()),
        }
    }
}

fn store_error(error: ApprovalStoreError) -> PharosApiError {
    match error {
        // Bad field values / invalid decision combinations are client errors.
        ApprovalStoreError::Invalid(message) => PharosApiError::InvalidRequest { message },
        other => PharosApiError::OperationFailed {
            message: other.to_string(),
        },
    }
}

fn decision_of(record: &StoredApproval) -> ApprovalDecision {
    record
        .decision
        .and_then(StoredDecision::to_api)
        .unwrap_or(ApprovalDecision::Rejected)
}

fn extended_response(
    record: StoredApproval,
    already_resolved: bool,
) -> ExtendedResolveApprovalResponse {
    ExtendedResolveApprovalResponse {
        ok: true,
        approval_id: record.approval_id.clone(),
        state: record.state_str().to_string(),
        decision: record.decision.unwrap_or(StoredDecision::Rejected),
        questionnaire_answers: record.questionnaire_answers.clone(),
        already_resolved,
        delivery_state: None,
    }
}

fn map_resolve_outcome_ext(
    approval_id: &str,
    outcome: ResolveOutcome,
) -> Result<ExtendedResolveApprovalResponse, PharosApiError> {
    match outcome {
        ResolveOutcome::Resolved(record) => Ok(extended_response(record, false)),
        ResolveOutcome::AlreadyResolved(record) => Ok(extended_response(record, true)),
        ResolveOutcome::Expired(record) => Err(PharosApiError::Conflict {
            message: format!(
                "approval {} expired at {}",
                record.approval_id, record.expires_at
            ),
        }),
        ResolveOutcome::NotFound => Err(PharosApiError::ApprovalNotFound {
            id: approval_id.to_string(),
        }),
    }
}

fn resolve_response(record: StoredApproval, already_resolved: bool) -> ResolveApprovalResponse {
    ResolveApprovalResponse {
        ok: true,
        approval_id: record.approval_id.clone(),
        state: record.state_str().to_string(),
        decision: decision_of(&record),
        already_resolved,
    }
}

fn map_resolve_outcome(
    approval_id: &str,
    outcome: ResolveOutcome,
) -> Result<ResolveApprovalResponse, PharosApiError> {
    match outcome {
        ResolveOutcome::Resolved(record) => Ok(resolve_response(record, false)),
        ResolveOutcome::AlreadyResolved(record) => Ok(resolve_response(record, true)),
        ResolveOutcome::Expired(record) => Err(PharosApiError::Conflict {
            message: format!(
                "approval {} expired at {}",
                record.approval_id, record.expires_at
            ),
        }),
        ResolveOutcome::NotFound => Err(PharosApiError::ApprovalNotFound {
            id: approval_id.to_string(),
        }),
    }
}

fn default_timeout() -> Duration {
    Duration::seconds(HITL_TIMEOUT_SECS as i64)
}

/// In-memory default (used by `AppState::new` and by tests without a data dir).
#[derive(Debug)]
pub struct InMemoryApprovalService<C: WallClock = SystemWallClock> {
    registry: Mutex<ApprovalRegistry<C>>,
}

impl Default for InMemoryApprovalService {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryApprovalService {
    pub fn new() -> Self {
        Self::with_clock(SystemWallClock)
    }
}

impl<C: WallClock> InMemoryApprovalService<C> {
    pub fn with_clock(clock: C) -> Self {
        Self {
            registry: Mutex::new(ApprovalRegistry::new(clock, default_timeout())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ApprovalRegistry<C>> {
        self.registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl<C: WallClock> ApprovalService for InMemoryApprovalService<C> {
    async fn record(&self, approval: ApprovalRequest) -> Result<(), PharosApiError> {
        self.lock().record(&approval).map_err(store_error)?;
        Ok(())
    }

    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        let mut registry = self.lock();
        registry.prune().map_err(store_error)?;
        Ok(registry
            .collect_pending(session_id.as_deref())
            .into_iter()
            .map(PendingApprovalView::from)
            .collect())
    }

    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        let mut registry = self.lock();
        registry.prune().map_err(store_error)?;
        Ok(registry
            .collect_resolved(session_id.as_deref())
            .into_iter()
            .map(PendingApprovalView::from)
            .collect())
    }

    async fn get(&self, approval_id: &str) -> Result<Option<PendingApprovalView>, PharosApiError> {
        Ok(self
            .lock()
            .get(approval_id)
            .map_err(store_error)?
            .map(PendingApprovalView::from))
    }

    async fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ResolveApprovalResponse, PharosApiError> {
        let outcome = self
            .lock()
            .resolve(approval_id, decision)
            .map_err(store_error)?;
        map_resolve_outcome(approval_id, outcome)
    }

    async fn resolve_with(
        &self,
        approval_id: &str,
        decision: StoredDecision,
        answers: Option<Vec<QuestionnaireAnswer>>,
    ) -> Result<ExtendedResolveApprovalResponse, PharosApiError> {
        let outcome = self
            .lock()
            .resolve_with(approval_id, decision, answers)
            .map_err(store_error)?;
        map_resolve_outcome_ext(approval_id, outcome)
    }

    async fn revert_decision(&self, approval_id: &str) -> Result<(), PharosApiError> {
        self.lock()
            .revert_resolution(approval_id)
            .map_err(store_error)?;
        Ok(())
    }

    async fn withdraw(&self, approval_id: &str) -> Result<(), PharosApiError> {
        self.lock().withdraw(approval_id);
        Ok(())
    }
}

/// File-backed service: pending approvals survive restarts (via `pharos-hitl`).
#[derive(Debug)]
pub struct FileApprovalService<C: WallClock = SystemWallClock> {
    store: PendingApprovalStore<C>,
}

impl FileApprovalService<SystemWallClock> {
    /// Open the JSON store at `path` (5xx on unreadable/corrupt data).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, ApprovalStoreError> {
        PendingApprovalStore::open(path).map(Self::from_store)
    }
}

impl<C: WallClock> FileApprovalService<C> {
    pub fn from_store(store: PendingApprovalStore<C>) -> Self {
        Self { store }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }
}

#[async_trait]
impl<C: WallClock> ApprovalService for FileApprovalService<C> {
    async fn record(&self, approval: ApprovalRequest) -> Result<(), PharosApiError> {
        let outcome = self.store.record(&approval).map_err(store_error)?;
        if outcome == RecordOutcome::IgnoredResolved {
            tracing::debug!(
                approval_id = %approval.approval_id,
                "ignoring announcement for already-resolved approval"
            );
        }
        Ok(())
    }

    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .list_pending(session_id.as_deref())
            .map_err(store_error)?
            .into_iter()
            .map(PendingApprovalView::from)
            .collect())
    }

    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .list_resolved(session_id.as_deref())
            .map_err(store_error)?
            .into_iter()
            .map(PendingApprovalView::from)
            .collect())
    }

    async fn get(&self, approval_id: &str) -> Result<Option<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .get(approval_id)
            .map_err(store_error)?
            .map(PendingApprovalView::from))
    }

    async fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ResolveApprovalResponse, PharosApiError> {
        let outcome = self
            .store
            .resolve(approval_id, decision)
            .map_err(store_error)?;
        map_resolve_outcome(approval_id, outcome)
    }

    async fn resolve_with(
        &self,
        approval_id: &str,
        decision: StoredDecision,
        answers: Option<Vec<QuestionnaireAnswer>>,
    ) -> Result<ExtendedResolveApprovalResponse, PharosApiError> {
        let outcome = self
            .store
            .resolve_with(approval_id, decision, answers)
            .map_err(store_error)?;
        map_resolve_outcome_ext(approval_id, outcome)
    }

    async fn revert_decision(&self, approval_id: &str) -> Result<(), PharosApiError> {
        self.store
            .revert_resolution(approval_id)
            .map_err(store_error)?;
        Ok(())
    }

    async fn withdraw(&self, approval_id: &str) -> Result<(), PharosApiError> {
        self.store.withdraw(approval_id).map_err(store_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use pharos_api::ApprovalKind;
    use serde_json::json;

    use super::*;

    fn approval(id: &str, session: &str) -> ApprovalRequest {
        ApprovalRequest {
            approval_id: id.into(),
            session_id: session.into(),
            native: Default::default(),
            kind: ApprovalKind::ToolPermission {
                tool_name: "shell".into(),
                params: json!({ "command": "printf ok" }),
                explanation: Some("run a command".into()),
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
        }
    }

    #[tokio::test]
    async fn in_memory_service_snapshot_and_idempotent_resolve() {
        let service = InMemoryApprovalService::new();
        service.record(approval("a1", "s1")).await.expect("record");
        service.record(approval("a2", "s2")).await.expect("record");
        assert_eq!(service.list_pending(None).await.expect("list").len(), 2);
        let filtered = service
            .list_pending(Some("s2".into()))
            .await
            .expect("filtered");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].approval_id, "a2");
        assert_eq!(filtered[0].state, "pending");

        let first = service
            .resolve("a1", ApprovalDecision::AllowedOnce)
            .await
            .expect("first");
        assert!(!first.already_resolved);
        assert_eq!(first.state, "resolved");
        let second = service
            .resolve("a1", ApprovalDecision::Rejected)
            .await
            .expect("second");
        assert!(second.already_resolved);
        assert_eq!(second.decision, ApprovalDecision::AllowedOnce);
        assert_eq!(service.list_pending(None).await.expect("list").len(), 1);
    }

    #[tokio::test]
    async fn apply_event_records_and_withdraws() {
        let service = InMemoryApprovalService::new();
        service
            .apply_event(&ClientEvent::ApprovalRequired {
                approval: approval("a1", "s1"),
            })
            .await
            .expect("required");
        assert_eq!(service.list_pending(None).await.expect("list").len(), 1);
        service
            .apply_event(&ClientEvent::ApprovalWithdrawn {
                approval_id: "a1".into(),
            })
            .await
            .expect("withdrawn");
        assert!(service.list_pending(None).await.expect("list").is_empty());
    }

    #[tokio::test]
    async fn expired_resolve_is_a_conflict() {
        use std::sync::Arc;

        use time::format_description::well_known::Rfc3339;
        use time::OffsetDateTime;

        #[derive(Debug, Clone)]
        struct TestClock(Arc<Mutex<OffsetDateTime>>);
        impl WallClock for TestClock {
            fn now(&self) -> OffsetDateTime {
                *self.0.lock().expect("clock")
            }
        }

        let clock = TestClock(Arc::new(Mutex::new(
            OffsetDateTime::parse("2026-11-11T10:00:00Z", &Rfc3339).expect("time"),
        )));
        let service = InMemoryApprovalService::with_clock(clock.clone());
        service.record(approval("a1", "s1")).await.expect("record");
        *clock.0.lock().expect("clock") += Duration::seconds(HITL_TIMEOUT_SECS as i64 + 1);
        assert!(service.list_pending(None).await.expect("list").is_empty());
        let error = service
            .resolve("a1", ApprovalDecision::AllowedOnce)
            .await
            .expect_err("expired resolve must fail");
        assert!(matches!(error, PharosApiError::Conflict { .. }));
    }
}

/// Node-only revision-bound approval service. The legacy JSON envelope is
/// rejected until an operator explicitly migrates it offline.
pub struct NativeApprovalService {
    store: pharos_hitl::ApprovalV2,
}
impl NativeApprovalService {
    pub fn open(path: &Path) -> Result<Self, String> {
        Ok(Self {
            store: pharos_hitl::ApprovalV2::open(path)?,
        })
    }
    fn view(entry: pharos_hitl::NativeApprovalEntry) -> PendingApprovalView {
        let mut view = PendingApprovalView::from(entry.card);
        view.revision = Some(entry.fence.revision);
        view.fingerprint = Some(entry.fence.fingerprint);
        view.delivery_state = Some(entry.fence.delivery);
        view.withdrawn = entry.withdrawn;
        view.operation_id = entry.fence.operation_id;
        view
    }
}
fn native_error(message: String) -> PharosApiError {
    PharosApiError::Conflict { message }
}
#[async_trait]
impl ApprovalService for NativeApprovalService {
    async fn reject_without_dispatch(
        &self,
        session: &str,
        id: &str,
        operation: &str,
        revision: u64,
        fingerprint: &str,
    ) -> Result<(), PharosApiError> {
        self.store
            .reject_without_dispatch(session, id, operation, revision, fingerprint)
            .map_err(native_error)
    }
    async fn list_all_for_owner(
        &self,
        session: String,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .list()
            .map_err(native_error)?
            .into_iter()
            .filter(|entry| entry.card.session_id == session)
            .map(Self::view)
            .collect())
    }
    async fn reject_pre_send_native(
        &self,
        session: &str,
        id: &str,
        operation: &str,
    ) -> Result<(), PharosApiError> {
        self.store
            .reject_pre_send(session, id, operation)
            .map_err(native_error)
    }
    async fn rejected_native(
        &self,
        session: &str,
        id: &str,
        operation: &str,
    ) -> Result<bool, PharosApiError> {
        self.store
            .rejected_operation(session, id, operation)
            .map_err(native_error)
    }
    async fn record(&self, request: ApprovalRequest) -> Result<(), PharosApiError> {
        let now = time::OffsetDateTime::now_utc();
        let existing = self.store.get(&request.approval_id).map_err(native_error)?;
        let (created_at, expires_at) = match existing {
            Some(entry) => (entry.card.created_at, entry.card.expires_at),
            None => (
                now.format(&time::format_description::well_known::Rfc3339)
                    .map_err(|e| native_error(e.to_string()))?,
                (now + time::Duration::seconds(HITL_TIMEOUT_SECS as i64))
                    .format(&time::format_description::well_known::Rfc3339)
                    .map_err(|e| native_error(e.to_string()))?,
            ),
        };
        self.store
            .record(StoredApproval {
                approval_id: request.approval_id,
                session_id: request.session_id,
                native: request.native,
                kind: request.kind,
                available_choices: request.available_choices,
                state: pharos_hitl::StoredApprovalState::Pending,
                created_at,
                expires_at,
                decision: None,
                questionnaire_answers: None,
                resolved_at: None,
            })
            .map_err(native_error)
    }
    async fn list_pending(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .list()
            .map_err(native_error)?
            .into_iter()
            .filter(|entry| {
                (entry.card.state == pharos_hitl::StoredApprovalState::Pending
                    || matches!(
                        entry.fence.delivery,
                        pharos_hitl::NativeDelivery::Dispatching
                            | pharos_hitl::NativeDelivery::SentUnconfirmed
                            | pharos_hitl::NativeDelivery::Uncertain
                    ))
                    && session_id
                        .as_ref()
                        .is_none_or(|id| &entry.card.session_id == id)
            })
            .map(Self::view)
            .collect())
    }
    async fn list_resolved(
        &self,
        session_id: Option<String>,
    ) -> Result<Vec<PendingApprovalView>, PharosApiError> {
        Ok(self
            .store
            .list()
            .map_err(native_error)?
            .into_iter()
            .filter(|entry| {
                entry.card.state == pharos_hitl::StoredApprovalState::Resolved
                    && session_id
                        .as_ref()
                        .is_none_or(|id| &entry.card.session_id == id)
            })
            .map(Self::view)
            .collect())
    }
    async fn get(&self, id: &str) -> Result<Option<PendingApprovalView>, PharosApiError> {
        Ok(self.store.get(id).map_err(native_error)?.map(Self::view))
    }
    async fn resolve(
        &self,
        _id: &str,
        _decision: ApprovalDecision,
    ) -> Result<ResolveApprovalResponse, PharosApiError> {
        Err(native_error("revision-bound decision required".into()))
    }
    async fn revert_decision(&self, _id: &str) -> Result<(), PharosApiError> {
        Err(native_error("operation-bound rollback required".into()))
    }
    async fn withdraw(&self, id: &str) -> Result<(), PharosApiError> {
        self.store.withdraw(id).map_err(native_error)
    }
    async fn begin_native(
        &self,
        session: &str,
        id: &str,
        revision: u64,
        fingerprint: &str,
        operation: &str,
        decision: StoredDecision,
        answers: Option<Vec<QuestionnaireAnswer>>,
    ) -> Result<bool, PharosApiError> {
        self.store
            .begin(
                id,
                session,
                revision,
                fingerprint,
                operation,
                decision,
                answers,
                time::OffsetDateTime::now_utc(),
            )
            .map_err(native_error)
    }
    async fn finish_native(
        &self,
        id: &str,
        operation: &str,
        delivery: pharos_hitl::NativeDelivery,
    ) -> Result<(), PharosApiError> {
        self.store
            .finish(id, operation, delivery)
            .map_err(native_error)
    }
}
