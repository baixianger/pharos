//! Durable pending-question store — a **separate domain** from approvals.
//!
//! Questions are not approvals (REPORT §4.1): they have their own outcome
//! vocabulary ([`QuestionAnswerDisposition`]), their own provider timeouts, and
//! their own reply payload. This module mirrors the approval store's guarantees
//! in its own file namespace so both families can be pending at the same time:
//!
//! - `record` upserts a pending question without losing its creation time; a
//!   resolved question is never resurrected by a late event.
//! - `resolve` is idempotent and first-wins; a replayed answer reports the
//!   effective one.
//! - a provider-declared `timeout_ms` sets the record's deadline; the 45 minute
//!   HITL window is only a backstop when the provider declares nothing.
//! - secret answers are redacted **after validation and before persistence**, so
//!   the store can never hold a plaintext secret.
//! - writes are atomic (temp file + rename); a corrupt store is a hard error.
//!
//! Pre-split stores kept questions inside
//! `ApprovalKind::StructuredQuestionnaire`. [`migrate_legacy_questionnaire_approvals`]
//! reads those records once, moves them into this store and withdraws them from
//! the approval store.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use pharos_api::{
    ApprovalKind, NativeRef, Question, QuestionAnswerDisposition, QuestionIntent, QuestionRequest,
    QuestionnaireAnswer, redact_question_answers,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::approval_store::{ApprovalStoreError, PendingApprovalStore, StoredApproval};
use crate::decision::StoredDecision;
use crate::pending::HITL_TIMEOUT_SECS;

/// On-disk envelope version for `pending-questions.json`.
pub const QUESTION_STORE_VERSION: u32 = 1;

/// Resolved / expired question records older than this are pruned (24h).
pub const QUESTION_RESOLVED_RETENTION_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Error)]
pub enum QuestionStoreError {
    #[error("invalid question: {0}")]
    Invalid(String),
    #[error("question store io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("question store data is corrupt: {detail}")]
    Corrupt { detail: String },
    #[error("question store migration failed: {0}")]
    Migration(String),
}

impl From<ApprovalStoreError> for QuestionStoreError {
    fn from(error: ApprovalStoreError) -> Self {
        match error {
            ApprovalStoreError::Invalid(message) => Self::Invalid(message),
            ApprovalStoreError::Corrupt { detail } => Self::Corrupt { detail },
            ApprovalStoreError::Io { path, source } => Self::Io { path, source },
        }
    }
}

/// Wall clock abstraction re-used from the approval store so both stores share
/// one test clock type.
pub use crate::approval_store::{SystemWallClock, WallClock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredQuestionState {
    Pending,
    Resolved,
    Expired,
}

impl StoredQuestionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Resolved => "resolved",
            Self::Expired => "expired",
        }
    }
}

/// One durable question record (API `camelCase` JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredQuestion {
    pub request_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<pharos_api::ServerQuestionScope>,
    /// Native correlation persisted so a reply can be retried after a process
    /// restart while the provider request is still live (REPORT §4.10 P1).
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
    pub state: StoredQuestionState,
    pub created_at: String,
    pub expires_at: String,
    /// Effective outcome for a resolved question batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<QuestionAnswerDisposition>,
    /// Redacted answers (secret values are replaced by a placeholder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<QuestionnaireAnswer>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
    /// False once the provider channel is gone (process restart / session end);
    /// hydration exposes this so the UI never shows an answerable dead card.
    #[serde(default)]
    pub answerable: bool,
}

impl StoredQuestion {
    pub fn is_pending(&self) -> bool {
        self.state == StoredQuestionState::Pending
    }

    pub fn state_str(&self) -> &'static str {
        self.state.as_str()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionRecordOutcome {
    Inserted,
    Refreshed,
    IgnoredResolved,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QuestionResolveOutcome {
    Resolved(StoredQuestion),
    AlreadyResolved(StoredQuestion),
    Expired(StoredQuestion),
    NotFound,
}

impl QuestionResolveOutcome {
    pub fn record(&self) -> Option<&StoredQuestion> {
        match self {
            Self::Resolved(record) | Self::AlreadyResolved(record) | Self::Expired(record) => {
                Some(record)
            }
            Self::NotFound => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QuestionPruneReport {
    pub expired: usize,
    pub pruned: usize,
    pub changed: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreFile {
    version: u32,
    questions: Vec<StoredQuestion>,
}

fn format_timestamp(ts: OffsetDateTime) -> Result<String, QuestionStoreError> {
    ts.format(&Rfc3339)
        .map_err(|err| QuestionStoreError::Invalid(format!("timestamp format: {err}")))
}

fn parse_timestamp(raw: &str) -> Result<OffsetDateTime, QuestionStoreError> {
    OffsetDateTime::parse(raw, &Rfc3339).map_err(|err| QuestionStoreError::Corrupt {
        detail: format!("bad timestamp {raw:?}: {err}"),
    })
}

/// Validate a question response against the stored questions before anything is
/// persisted or dispatched (REPORT §4.3 invariants).
pub fn validate_question_response(
    questions: &[Question],
    outcome: QuestionAnswerDisposition,
    answers: &[QuestionnaireAnswer],
) -> Result<(), QuestionStoreError> {
    let active = question_activity(questions, answers)?;
    let mut seen = std::collections::BTreeSet::new();
    for answer in answers {
        if !seen.insert(answer.question_id.as_str()) {
            return Err(QuestionStoreError::Invalid(format!(
                "duplicate answer for question {:?}",
                answer.question_id
            )));
        }
        let Some(question) = questions
            .iter()
            .find(|question| question.id == answer.question_id)
        else {
            return Err(QuestionStoreError::Invalid(format!(
                "unknown question id {:?}",
                answer.question_id
            )));
        };
        if active.get(&question.id) == Some(&false) {
            return Err(QuestionStoreError::Invalid(format!(
                "inactive question {:?} must not be answered",
                question.id
            )));
        }
        if question.secret {
            if !answer.selected.is_empty() {
                return Err(QuestionStoreError::Invalid(format!(
                    "secret question {:?} accepts free text only",
                    question.id
                )));
            }
            continue;
        }
        if let Some(schema) = &question.value_schema {
            if let Some(value) = question_answer_value(question, answer)? {
                let validator = jsonschema::options()
                    .should_validate_formats(true)
                    .build(schema)
                    .map_err(|_| {
                        QuestionStoreError::Invalid(format!(
                            "invalid schema for question {:?}",
                            question.id
                        ))
                    })?;
                validator.validate(&value).map_err(|error| {
                    QuestionStoreError::Invalid(format!(
                        "invalid answer for question {:?}: {error}",
                        question.id
                    ))
                })?;
            }
            continue;
        }
        for value in &answer.selected {
            if !question
                .options
                .iter()
                .any(|option| option.id == *value || option.label == *value)
            {
                return Err(QuestionStoreError::Invalid(format!(
                    "answer value {value:?} is not an option of question {:?}",
                    question.id
                )));
            }
        }
        if question.options.is_empty() && !question.allow_free_text && answer.text.is_none() {
            return Err(QuestionStoreError::Invalid(format!(
                "question {:?} has no options and allows no free text",
                question.id
            )));
        }
    }
    if outcome == QuestionAnswerDisposition::Answered {
        for question in questions
            .iter()
            .filter(|question| question.required && active.get(&question.id) != Some(&false))
        {
            let answer = answers
                .iter()
                .find(|answer| answer.question_id == question.id);
            let answered = answer.is_some_and(|answer| {
                if question.value_schema.is_some() {
                    !answer.selected.is_empty() || answer.text.is_some() || question.multi_select
                } else {
                    !answer.selected.is_empty()
                        || answer.text.as_ref().is_some_and(|t| !t.is_empty())
                }
            }) || question.value_schema.as_ref().is_some_and(|schema| {
                schema
                    .get("x-pharos-hidden")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                    && schema.get("default").is_some()
            });
            if !answered {
                return Err(QuestionStoreError::Invalid(format!(
                    "required question {:?} is unanswered",
                    question.id
                )));
            }
        }
    }
    Ok(())
}

/// OpenCode conditions refer only to earlier fields; missing values make both
/// equality and inequality conditions false, matching the provider contract.
pub fn question_activity(
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
) -> Result<std::collections::HashMap<String, bool>, QuestionStoreError> {
    if !questions.iter().any(|question| {
        question
            .value_schema
            .as_ref()
            .and_then(|schema| schema.get("x-pharos-when"))
            .is_some()
    }) {
        return Ok(questions
            .iter()
            .map(|question| (question.id.clone(), true))
            .collect());
    }
    let mut activity = std::collections::HashMap::new();
    let mut values: std::collections::HashMap<String, serde_json::Value> =
        std::collections::HashMap::new();
    for question in questions {
        let schema = question.value_schema.as_ref();
        let active = schema
            .and_then(|s| s.get("x-pharos-when"))
            .and_then(serde_json::Value::as_array)
            .is_none_or(|conditions| {
                conditions.iter().all(|condition| {
                    let Some(key) = condition.get("key").and_then(serde_json::Value::as_str) else {
                        return false;
                    };
                    let Some(actual) = values.get(key) else {
                        return false;
                    };
                    let Some(expected) = condition.get("value") else {
                        return false;
                    };
                    let equal = actual
                        .as_array()
                        .map_or(actual == expected, |items| items.contains(expected));
                    match condition.get("op").and_then(serde_json::Value::as_str) {
                        Some("eq") => equal,
                        Some("neq") => !equal,
                        _ => false,
                    }
                })
            });
        activity.insert(question.id.clone(), active);
        if !active {
            continue;
        }
        if let Some(answer) = answers
            .iter()
            .find(|answer| answer.question_id == question.id)
        {
            if let Some(value) = question_answer_value(question, answer)? {
                values.insert(question.id.clone(), value);
            }
        } else if let Some(schema) = schema
            && schema
                .get("x-pharos-hidden")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            && let Some(default) = schema.get("default")
        {
            values.insert(question.id.clone(), default.clone());
        }
    }
    Ok(activity)
}

/// Convert the UI's textual choices to the primitive types required by ACP.
pub fn question_answer_value(
    question: &Question,
    answer: &QuestionnaireAnswer,
) -> Result<Option<serde_json::Value>, QuestionStoreError> {
    let invalid =
        || QuestionStoreError::Invalid(format!("invalid answer for question {:?}", question.id));
    if !question.multi_select
        && (answer.selected.len() > 1
            || (!answer.selected.is_empty() && answer.text.as_ref().is_some_and(|v| !v.is_empty())))
    {
        return Err(invalid());
    }
    if !question.allow_free_text && answer.text.as_ref().is_some_and(|v| !v.is_empty()) {
        return Err(invalid());
    }
    let mut values = Vec::new();
    for selected in &answer.selected {
        let option = question
            .options
            .iter()
            .find(|option| option.id == *selected || option.label == *selected)
            .ok_or_else(invalid)?;
        values.push(option.id.clone());
    }
    if let Some(text) = answer.text.as_ref() {
        values.push(text.clone());
    }
    let schema = question.value_schema.as_ref();
    if question.multi_select {
        return Ok(Some(serde_json::json!(values)));
    }
    let Some(text) = values.first() else {
        return Ok(None);
    };
    let result = match schema
        .and_then(|s| s.get("type"))
        .and_then(serde_json::Value::as_str)
    {
        Some("boolean") => serde_json::Value::Bool(text.parse::<bool>().map_err(|_| invalid())?),
        Some("integer") => serde_json::json!(text.parse::<i64>().map_err(|_| invalid())?),
        Some("number") => {
            let value = text.parse::<f64>().map_err(|_| invalid())?;
            serde_json::Value::Number(serde_json::Number::from_f64(value).ok_or_else(invalid)?)
        }
        Some("string") | None => serde_json::Value::String(text.clone()),
        _ => return Err(invalid()),
    };
    Ok(Some(result))
}

/// Pure in-memory question state machine (shared by the file store and the
/// HTTP layer's in-memory default service).
#[derive(Debug)]
pub struct QuestionRegistry<C: WallClock = SystemWallClock> {
    clock: C,
    timeout: time::Duration,
    questions: BTreeMap<String, StoredQuestion>,
}

impl<C: WallClock> QuestionRegistry<C> {
    pub fn new(clock: C, timeout: time::Duration) -> Self {
        Self {
            clock,
            timeout,
            questions: BTreeMap::new(),
        }
    }

    pub(crate) fn from_entries(
        clock: C,
        timeout: time::Duration,
        entries: impl IntoIterator<Item = StoredQuestion>,
    ) -> Self {
        let mut questions = BTreeMap::new();
        for entry in entries {
            questions.insert(entry.request_id.clone(), entry);
        }
        Self {
            clock,
            timeout,
            questions,
        }
    }

    pub fn entries(&self) -> Vec<StoredQuestion> {
        self.questions.values().cloned().collect()
    }

    /// Store (or refresh) a pending question announced by an adapter/session.
    pub fn record(
        &mut self,
        request: &QuestionRequest,
    ) -> Result<QuestionRecordOutcome, QuestionStoreError> {
        if request.request_id.trim().is_empty() {
            return Err(QuestionStoreError::Invalid(
                "question request id must not be empty".into(),
            ));
        }
        if request.session_id.trim().is_empty() {
            return Err(QuestionStoreError::Invalid(
                "question session id must not be empty".into(),
            ));
        }
        let now = self.clock.now();
        // Provider-declared timeout wins; the 45m HITL window is a backstop.
        let deadline = request
            .timeout_ms
            .filter(|ms| *ms > 0)
            .map(|ms| now + time::Duration::milliseconds(ms as i64))
            .unwrap_or(now + self.timeout);
        if let Some(existing) = self.questions.get_mut(&request.request_id) {
            if existing.state == StoredQuestionState::Resolved {
                return Ok(QuestionRecordOutcome::IgnoredResolved);
            }
            existing.session_id = request.session_id.clone();
            existing.scope = request.scope.clone();
            existing.native = request.native.clone();
            existing.intent = request.intent;
            existing.title = request.title.clone();
            existing.questions = request.questions.clone();
            existing.is_blocking = request.is_blocking;
            existing.timeout_ms = request.timeout_ms;
            existing.answerable = request.is_answerable();
            if existing.state == StoredQuestionState::Expired {
                existing.state = StoredQuestionState::Pending;
                existing.created_at = format_timestamp(now)?;
                existing.expires_at = format_timestamp(deadline)?;
                existing.outcome = None;
                existing.answers = None;
                existing.notes = None;
                existing.resolved_at = None;
            }
            return Ok(QuestionRecordOutcome::Refreshed);
        }
        let record = StoredQuestion {
            request_id: request.request_id.clone(),
            session_id: request.session_id.clone(),
            scope: request.scope.clone(),
            native: request.native.clone(),
            intent: request.intent,
            title: request.title.clone(),
            questions: request.questions.clone(),
            is_blocking: request.is_blocking,
            timeout_ms: request.timeout_ms,
            state: StoredQuestionState::Pending,
            created_at: format_timestamp(now)?,
            expires_at: format_timestamp(deadline)?,
            outcome: None,
            answers: None,
            notes: None,
            resolved_at: None,
            answerable: request.is_answerable(),
        };
        self.questions.insert(record.request_id.clone(), record);
        Ok(QuestionRecordOutcome::Inserted)
    }

    /// Mark stale pending questions expired and drop very old terminal records.
    pub fn prune(&mut self) -> Result<QuestionPruneReport, QuestionStoreError> {
        let now = self.clock.now();
        let retention = time::Duration::seconds(QUESTION_RESOLVED_RETENTION_SECS);
        let mut report = QuestionPruneReport::default();
        let mut remove = Vec::new();
        for record in self.questions.values_mut() {
            match record.state {
                StoredQuestionState::Pending => {
                    let expires = parse_timestamp(&record.expires_at).map_err(|err| {
                        QuestionStoreError::Corrupt {
                            detail: format!("question {}: {err}", record.request_id),
                        }
                    })?;
                    if now >= expires {
                        record.state = StoredQuestionState::Expired;
                        record.answerable = false;
                        // Only a provider-declared timer may synthesize a
                        // timeout outcome; the 45m backstop stays neutral.
                        if record.timeout_ms.is_some() {
                            record.outcome = Some(QuestionAnswerDisposition::TimedOut);
                        }
                        report.expired += 1;
                        report.changed = true;
                    }
                }
                StoredQuestionState::Resolved => {
                    let resolved_at = match &record.resolved_at {
                        Some(raw) => parse_timestamp(raw)?,
                        None => parse_timestamp(&record.expires_at)?,
                    };
                    if now - resolved_at >= retention {
                        remove.push(record.request_id.clone());
                    }
                }
                StoredQuestionState::Expired => {
                    let expires = parse_timestamp(&record.expires_at)?;
                    if now - expires >= retention {
                        remove.push(record.request_id.clone());
                    }
                }
            }
        }
        for id in remove {
            self.questions.remove(&id);
            report.pruned += 1;
            report.changed = true;
        }
        Ok(report)
    }

    pub fn collect_pending(&self, session_id: Option<&str>) -> Vec<StoredQuestion> {
        let mut items: Vec<StoredQuestion> = self
            .questions
            .values()
            .filter(|record| record.is_pending())
            .filter(|record| match session_id {
                Some(session) => record.session_id == session,
                None => true,
            })
            .cloned()
            .collect();
        items.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.request_id.cmp(&right.request_id))
        });
        items
    }

    pub fn collect_resolved(&self, session_id: Option<&str>) -> Vec<StoredQuestion> {
        let mut items: Vec<StoredQuestion> = self
            .questions
            .values()
            .filter(|record| record.state == StoredQuestionState::Resolved)
            .filter(|record| match session_id {
                Some(session) => record.session_id == session,
                None => true,
            })
            .cloned()
            .collect();
        items.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        items
    }

    pub fn get(&mut self, request_id: &str) -> Result<Option<StoredQuestion>, QuestionStoreError> {
        self.prune()?;
        Ok(self.questions.get(request_id).cloned())
    }

    /// Apply a human answer idempotently: the first answer wins.
    pub fn resolve(
        &mut self,
        request_id: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
    ) -> Result<QuestionResolveOutcome, QuestionStoreError> {
        if request_id.trim().is_empty() {
            return Err(QuestionStoreError::Invalid(
                "question request id must not be empty".into(),
            ));
        }
        let now = self.clock.now();
        let Some(record) = self.questions.get(request_id).cloned() else {
            return Ok(QuestionResolveOutcome::NotFound);
        };
        validate_question_response(
            &record.questions,
            outcome,
            answers.as_deref().unwrap_or(&[]),
        )?;
        // Redact secrets after validation, before mutation/persistence.
        let answers = answers.map(|answers| redact_question_answers(&record.questions, &answers));
        let Some(record) = self.questions.get_mut(request_id) else {
            return Ok(QuestionResolveOutcome::NotFound);
        };
        match record.state {
            StoredQuestionState::Resolved => {
                return Ok(QuestionResolveOutcome::AlreadyResolved(record.clone()));
            }
            StoredQuestionState::Expired => {
                return Ok(QuestionResolveOutcome::Expired(record.clone()));
            }
            StoredQuestionState::Pending => {}
        }
        let expires = parse_timestamp(&record.expires_at)?;
        if now >= expires {
            record.state = StoredQuestionState::Expired;
            record.answerable = false;
            return Ok(QuestionResolveOutcome::Expired(record.clone()));
        }
        record.state = StoredQuestionState::Resolved;
        record.outcome = Some(outcome);
        record.answers = answers;
        record.notes = notes;
        record.resolved_at = Some(format_timestamp(now)?);
        record.answerable = true;
        Ok(QuestionResolveOutcome::Resolved(record.clone()))
    }

    /// Undo an answer whose adapter dispatch failed so the card stays retryable.
    pub fn revert_resolution(&mut self, request_id: &str) -> Result<bool, QuestionStoreError> {
        let Some(record) = self.questions.get_mut(request_id) else {
            return Ok(false);
        };
        if record.state != StoredQuestionState::Resolved {
            return Ok(false);
        }
        let now = self.clock.now();
        record.outcome = None;
        record.answers = None;
        record.notes = None;
        record.resolved_at = None;
        let expires = parse_timestamp(&record.expires_at)?;
        record.state = if now >= expires {
            StoredQuestionState::Expired
        } else {
            StoredQuestionState::Pending
        };
        record.answerable = record.state == StoredQuestionState::Pending;
        Ok(true)
    }

    /// Mark a question unanswerable when the provider channel is gone (used on
    /// hydration after a restart). Never re-emits anything to the provider.
    pub fn mark_unanswerable(&mut self, request_id: &str) -> Result<bool, QuestionStoreError> {
        let Some(record) = self.questions.get_mut(request_id) else {
            return Ok(false);
        };
        if !record.answerable {
            return Ok(false);
        }
        record.answerable = false;
        Ok(true)
    }

    pub fn withdraw(&mut self, request_id: &str) -> bool {
        self.questions.remove(request_id).is_some()
    }
}

/// File-backed question store. Wrap in `Arc` at wiring.
#[derive(Debug)]
pub struct PendingQuestionStore<C: WallClock = SystemWallClock> {
    path: PathBuf,
    registry: Mutex<QuestionRegistry<C>>,
}

impl PendingQuestionStore<SystemWallClock> {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, QuestionStoreError> {
        Self::open_with(
            path,
            SystemWallClock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
    }
}

impl<C: WallClock> PendingQuestionStore<C> {
    pub fn open_with(
        path: impl Into<PathBuf>,
        clock: C,
        timeout: time::Duration,
    ) -> Result<Self, QuestionStoreError> {
        let path = path.into();
        let entries = load_entries(&path)?;
        let registry = QuestionRegistry::from_entries(clock, timeout, entries);
        let store = Self {
            path,
            registry: Mutex::new(registry),
        };
        store.prune()?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, QuestionRegistry<C>> {
        self.registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn record(
        &self,
        request: &QuestionRequest,
    ) -> Result<QuestionRecordOutcome, QuestionStoreError> {
        let mut registry = self.lock();
        let outcome = registry.record(request)?;
        if outcome != QuestionRecordOutcome::IgnoredResolved {
            self.persist(&registry)?;
        }
        Ok(outcome)
    }

    pub fn list_pending(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<StoredQuestion>, QuestionStoreError> {
        let mut registry = self.lock();
        let report = registry.prune()?;
        let items = registry.collect_pending(session_id);
        if report.changed {
            self.persist(&registry)?;
        }
        Ok(items)
    }

    pub fn list_resolved(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<StoredQuestion>, QuestionStoreError> {
        let mut registry = self.lock();
        let report = registry.prune()?;
        let items = registry.collect_resolved(session_id);
        if report.changed {
            self.persist(&registry)?;
        }
        Ok(items)
    }

    pub fn get(&self, request_id: &str) -> Result<Option<StoredQuestion>, QuestionStoreError> {
        let mut registry = self.lock();
        let report = registry.prune()?;
        let record = registry.get(request_id)?;
        if report.changed {
            self.persist(&registry)?;
        }
        Ok(record)
    }

    pub fn resolve(
        &self,
        request_id: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
    ) -> Result<QuestionResolveOutcome, QuestionStoreError> {
        let mut registry = self.lock();
        let result = registry.resolve(request_id, outcome, answers, notes)?;
        if matches!(
            result,
            QuestionResolveOutcome::Resolved(_) | QuestionResolveOutcome::Expired(_)
        ) {
            self.persist(&registry)?;
        }
        Ok(result)
    }

    pub fn revert_resolution(&self, request_id: &str) -> Result<bool, QuestionStoreError> {
        let mut registry = self.lock();
        let reverted = registry.revert_resolution(request_id)?;
        if reverted {
            self.persist(&registry)?;
        }
        Ok(reverted)
    }

    pub fn mark_unanswerable(&self, request_id: &str) -> Result<bool, QuestionStoreError> {
        let mut registry = self.lock();
        let changed = registry.mark_unanswerable(request_id)?;
        if changed {
            self.persist(&registry)?;
        }
        Ok(changed)
    }

    pub fn withdraw(&self, request_id: &str) -> Result<bool, QuestionStoreError> {
        let mut registry = self.lock();
        let removed = registry.withdraw(request_id);
        if removed {
            self.persist(&registry)?;
        }
        Ok(removed)
    }

    pub fn prune(&self) -> Result<QuestionPruneReport, QuestionStoreError> {
        let mut registry = self.lock();
        let report = registry.prune()?;
        if report.changed {
            self.persist(&registry)?;
        }
        Ok(report)
    }

    fn persist(&self, registry: &QuestionRegistry<C>) -> Result<(), QuestionStoreError> {
        let file = StoreFile {
            version: QUESTION_STORE_VERSION,
            questions: registry.entries(),
        };
        let bytes =
            serde_json::to_vec_pretty(&file).map_err(|err| QuestionStoreError::Corrupt {
                detail: format!("serialize question store: {err}"),
            })?;
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| QuestionStoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let tmp = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp).map_err(|source| QuestionStoreError::Io {
                path: tmp.clone(),
                source,
            })?;
            file.write_all(&bytes)
                .map_err(|source| QuestionStoreError::Io {
                    path: tmp.clone(),
                    source,
                })?;
            file.sync_all().map_err(|source| QuestionStoreError::Io {
                path: tmp.clone(),
                source,
            })?;
        }
        fs::rename(&tmp, &self.path).map_err(|source| QuestionStoreError::Io {
            path: self.path.clone(),
            source,
        })
    }
}

fn load_entries(path: &Path) -> Result<Vec<StoredQuestion>, QuestionStoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(QuestionStoreError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(QuestionStoreError::Corrupt {
            detail: format!("{}: store file is empty", path.display()),
        });
    }
    let file: StoreFile =
        serde_json::from_slice(&bytes).map_err(|err| QuestionStoreError::Corrupt {
            detail: format!("{}: {err}", path.display()),
        })?;
    if file.version != QUESTION_STORE_VERSION {
        return Err(QuestionStoreError::Corrupt {
            detail: format!(
                "{}: unsupported question store version {} (expected {QUESTION_STORE_VERSION})",
                path.display(),
                file.version
            ),
        });
    }
    Ok(file.questions)
}

// ---------------------------------------------------------------------------
// v1 migration: ApprovalKind::StructuredQuestionnaire -> QuestionRequest
// ---------------------------------------------------------------------------

/// Convert one legacy questionnaire approval into a [`QuestionRequest`].
///
/// The v1 record has no native frame, so the migrated request is honestly
/// marked `Provider::Legacy` / `Transport::Legacy` and therefore
/// `answerable: false` — the UI shows the historical card read-only instead of
/// pretending a reply channel exists.
pub fn question_request_from_legacy(record: &StoredApproval) -> Option<QuestionRequest> {
    let ApprovalKind::StructuredQuestionnaire { intent, questions } = &record.kind else {
        return None;
    };
    Some(QuestionRequest {
        request_id: record.approval_id.clone(),
        session_id: record.session_id.clone(),
        scope: None,
        native: NativeRef::legacy("legacy-v1-structured-questionnaire"),
        intent: QuestionIntent::parse(intent),
        title: None,
        questions: questions.iter().map(Question::from).collect(),
        is_blocking: true,
        timeout_ms: None,
        created_at_ms: 0,
        extensions: Default::default(),
    })
}

fn legacy_outcome(decision: Option<StoredDecision>) -> QuestionAnswerDisposition {
    match decision {
        Some(
            StoredDecision::AllowedOnce
            | StoredDecision::AllowedAlways
            | StoredDecision::AllowedSession,
        ) => QuestionAnswerDisposition::Answered,
        Some(StoredDecision::Skipped) => QuestionAnswerDisposition::Skipped,
        Some(StoredDecision::Cancelled | StoredDecision::Rejected) | None => {
            QuestionAnswerDisposition::Cancelled
        }
    }
}

/// Move every pre-split questionnaire approval into the question store, then
/// remove it from the approval store. Idempotent: migrated ids no longer match
/// the questionnaire shape, so a second run is a no-op.
pub fn migrate_legacy_questionnaire_approvals<C: WallClock>(
    approvals: &PendingApprovalStore<C>,
    questions: &PendingQuestionStore<C>,
) -> Result<usize, QuestionStoreError> {
    let records = approvals.all_records()?;
    let mut migrated = 0;
    for record in records {
        let Some(request) = question_request_from_legacy(&record) else {
            continue;
        };
        questions.record(&request)?;
        if record.state == crate::approval_store::StoredApprovalState::Resolved {
            let outcome = legacy_outcome(record.decision);
            let answers = record.questionnaire_answers.clone();
            let _ = questions.resolve(&request.request_id, outcome, answers, None)?;
        }
        approvals.withdraw(&record.approval_id)?;
        migrated += 1;
    }
    Ok(migrated)
}

/// Convenience for callers that only have paths (web wiring, tests).
pub fn migrate_legacy_questionnaire_files(
    approval_path: impl AsRef<Path>,
    question_path: impl AsRef<Path>,
) -> Result<usize, QuestionStoreError> {
    let approvals = PendingApprovalStore::open(approval_path.as_ref())?;
    let questions = PendingQuestionStore::open(question_path.as_ref())?;
    migrate_legacy_questionnaire_approvals(&approvals, &questions)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use pharos_api::{Provider, QuestionOptionDetail, SECRET_ANSWER_PLACEHOLDER, Transport};
    use tempfile::TempDir;

    use super::*;

    #[derive(Debug, Clone)]
    struct TestClock(Arc<Mutex<OffsetDateTime>>);

    impl TestClock {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(
                OffsetDateTime::parse("2026-11-11T10:00:00Z", &Rfc3339).expect("fixed time"),
            )))
        }

        fn advance(&self, delta: time::Duration) {
            let mut guard = self.0.lock().expect("clock");
            *guard += delta;
        }
    }

    impl WallClock for TestClock {
        fn now(&self) -> OffsetDateTime {
            *self.0.lock().expect("clock")
        }
    }

    fn question_request(id: &str) -> QuestionRequest {
        QuestionRequest {
            request_id: id.to_string(),
            session_id: "session-1".to_string(),
            scope: None,
            native: NativeRef::new(
                Provider::Dsh,
                Transport::EventWaterfall,
                "user-questions/request",
            ),
            intent: QuestionIntent::Generic,
            title: Some("Clarify".into()),
            questions: vec![Question {
                options: vec![QuestionOptionDetail {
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

    fn temp_store(clock: TestClock) -> (TempDir, PathBuf) {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("pending-questions.json");
        let _ = PendingQuestionStore::open_with(
            &path,
            clock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("open store");
        (dir, path)
    }

    #[test]
    fn pending_question_survives_reopen_with_native_ref() {
        let clock = TestClock::new();
        let (_dir, path) = temp_store(clock.clone());
        {
            let store = PendingQuestionStore::open_with(
                &path,
                clock.clone(),
                time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
            )
            .expect("open");
            assert_eq!(
                store.record(&question_request("q1")).expect("record"),
                QuestionRecordOutcome::Inserted
            );
        }
        let reopened = PendingQuestionStore::open_with(
            &path,
            clock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("reopen");
        let pending = reopened.list_pending(None).expect("list");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, "q1");
        assert_eq!(pending[0].native.provider, Provider::Dsh);
        assert!(pending[0].answerable);
    }

    #[test]
    fn resolve_is_first_wins_and_does_not_consume_on_invalid_answer() {
        let clock = TestClock::new();
        let (_dir, path) = temp_store(clock.clone());
        let store = PendingQuestionStore::open_with(
            &path,
            clock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("open");
        store.record(&question_request("q1")).expect("record");
        let bad = store
            .resolve(
                "q1",
                QuestionAnswerDisposition::Answered,
                Some(vec![QuestionnaireAnswer {
                    question_id: "env".into(),
                    selected: vec!["nope".into()],
                    text: None,
                }]),
                None,
            )
            .expect_err("unknown option");
        assert!(matches!(bad, QuestionStoreError::Invalid(_)));
        assert_eq!(store.list_pending(None).expect("list").len(), 1);

        let first = store
            .resolve(
                "q1",
                QuestionAnswerDisposition::Answered,
                Some(vec![QuestionnaireAnswer {
                    question_id: "env".into(),
                    selected: vec!["prod".into()],
                    text: None,
                }]),
                Some("note".into()),
            )
            .expect("resolve");
        assert!(matches!(first, QuestionResolveOutcome::Resolved(_)));
        let second = store
            .resolve("q1", QuestionAnswerDisposition::Cancelled, None, None)
            .expect("replay");
        match second {
            QuestionResolveOutcome::AlreadyResolved(record) => {
                assert_eq!(record.outcome, Some(QuestionAnswerDisposition::Answered));
            }
            other => panic!("expected AlreadyResolved, got {other:?}"),
        }
    }

    #[test]
    fn failed_dispatch_revert_keeps_question_retryable() {
        let clock = TestClock::new();
        let (_dir, path) = temp_store(clock.clone());
        let store = PendingQuestionStore::open_with(
            &path,
            clock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("open");
        store.record(&question_request("q1")).expect("record");
        store
            .resolve("q1", QuestionAnswerDisposition::Skipped, None, None)
            .expect("skip");
        assert!(store.revert_resolution("q1").expect("revert"));
        let pending = store.list_pending(None).expect("list");
        assert_eq!(pending.len(), 1);
        assert!(pending[0].answerable);
        assert!(pending[0].outcome.is_none());
    }

    #[test]
    fn secret_answer_is_redacted_before_it_is_persisted() {
        let clock = TestClock::new();
        let (dir, path) = temp_store(clock.clone());
        let store = PendingQuestionStore::open_with(
            &path,
            clock,
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("open");
        store
            .record(&QuestionRequest {
                request_id: "secret-q".into(),
                questions: vec![Question {
                    secret: true,
                    allow_free_text: true,
                    ..Question::new("api_key", "Token")
                }],
                ..question_request("secret-q")
            })
            .expect("record");
        store
            .resolve(
                "secret-q",
                QuestionAnswerDisposition::Answered,
                Some(vec![QuestionnaireAnswer {
                    question_id: "api_key".into(),
                    selected: Vec::new(),
                    text: Some("dummy-secret-value".into()),
                }]),
                None,
            )
            .expect("resolve");
        let record = store.get("secret-q").expect("get").expect("record");
        let answers = record.answers.expect("answers");
        assert_eq!(answers[0].text.as_deref(), Some(SECRET_ANSWER_PLACEHOLDER));
        let raw = std::fs::read_to_string(&path).expect("store");
        assert!(!raw.contains("dummy-secret-value"));
        drop(dir);
    }

    #[test]
    fn provider_timeout_bounds_expiry_and_45m_is_only_a_backstop() {
        let clock = TestClock::new();
        let (_dir, path) = temp_store(clock.clone());
        let store = PendingQuestionStore::open_with(
            &path,
            clock.clone(),
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("open");
        let mut request = question_request("timed");
        request.timeout_ms = Some(30_000);
        store.record(&request).expect("record");
        clock.advance(time::Duration::seconds(31));
        assert!(store.list_pending(None).expect("list").is_empty());
        let record = store.get("timed").expect("get").expect("record");
        assert_eq!(record.state, StoredQuestionState::Expired);
        assert_eq!(record.outcome, Some(QuestionAnswerDisposition::TimedOut));
        assert!(!record.answerable);
    }

    #[test]
    fn legacy_questionnaire_approval_migrates_on_load() {
        use crate::approval_store::{PendingApprovalStore, RecordOutcome};
        use pharos_api::{ApprovalRequest, QuestionOption};

        let dir = TempDir::new().expect("tempdir");
        let approval_path = dir.path().join("pending-approvals.json");
        let question_path = dir.path().join("pending-questions.json");
        let clock = TestClock::new();
        let approvals = PendingApprovalStore::open_with(
            &approval_path,
            clock.clone(),
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("approvals");
        let legacy = ApprovalRequest {
            approval_id: "legacy-q1".into(),
            session_id: "session-1".into(),
            native: NativeRef::legacy("legacy"),
            kind: ApprovalKind::StructuredQuestionnaire {
                intent: "ask_user".into(),
                questions: vec![QuestionOption {
                    id: "format".into(),
                    question: "Format?".into(),
                    options: vec!["json".into(), "toml".into()],
                    ..Default::default()
                }],
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
        };
        assert_eq!(
            approvals.record(&legacy).expect("record"),
            RecordOutcome::Inserted
        );
        let questions = PendingQuestionStore::open_with(
            &question_path,
            clock.clone(),
            time::Duration::seconds(HITL_TIMEOUT_SECS as i64),
        )
        .expect("questions");
        let migrated =
            migrate_legacy_questionnaire_approvals(&approvals, &questions).expect("migrate");
        assert_eq!(migrated, 1);
        assert!(approvals.list_pending(None).expect("approvals").is_empty());
        let pending = questions.list_pending(None).expect("questions");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, "legacy-q1");
        assert!(!pending[0].answerable, "a v1 record has no native frame");
        // Idempotent on a second run.
        assert_eq!(
            migrate_legacy_questionnaire_approvals(&approvals, &questions).expect("again"),
            0
        );
    }
}
