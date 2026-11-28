//! Offline-migrated, single-writer native question ledger. Not mounted by HTTP.
use crate::{
    NativeDelivery, NativeFence, QuestionAnswerDisposition, QuestionnaireAnswer, StoredQuestion,
    StoredQuestionState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    version: u32,
    questions: BTreeMap<String, Entry>,
    #[serde(default)]
    rejected: Vec<RejectedOperation>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RejectedOperation {
    session_id: String,
    interaction_id: String,
    operation_id: String,
    revision: u64,
    fingerprint: String,
    decision_fingerprint: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub card: StoredQuestion,
    pub fence: NativeFence,
    #[serde(default)]
    pub withdrawn: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Legacy {
    version: u32,
    questions: Vec<StoredQuestion>,
}

pub struct QuestionV2 {
    path: PathBuf,
    _lease: File,
    data: Mutex<Envelope>,
    failed: AtomicBool,
}

fn binding(card: &StoredQuestion) -> Result<String, String> {
    NativeFence::fingerprint(&(
        "question-v2",
        &card.request_id,
        &card.session_id,
        &card.native,
        &card.scope,
        &card.intent,
        &card.title,
        &card.questions,
        card.is_blocking,
        card.timeout_ms,
        &card.expires_at,
    ))
    .map_err(|e| e.to_string())
}

fn private_new(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|e| e.to_string())
}
fn save(path: &Path, value: &Envelope) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".tmp.{}", uuid::Uuid::new_v4()));
    let temp = PathBuf::from(name);
    let result = (|| {
        let mut f = private_new(&temp)?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temp, path).map_err(|e| e.to_string())?;
        File::open(path.parent().ok_or("missing parent")?)
            .and_then(|p| p.sync_all())
            .map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
impl QuestionV2 {
    pub fn open(path: &Path) -> Result<Self, String> {
        let lease = pharos_store_schema::node_local::lifecycle_lease(path, true)?;
        let mut data: Envelope = match fs::read(path) {
            Ok(bytes) => {
                let envelope: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("invalid question ledger: {e}"))?;
                if envelope.get("version").and_then(|v| v.as_u64()) == Some(1) {
                    return Err("question v1 requires explicit offline migration and backup".into());
                }
                serde_json::from_value(envelope)
                    .map_err(|e| format!("invalid v2 question ledger: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Envelope {
                version: 2,
                questions: BTreeMap::new(),
                rejected: Vec::new(),
            },
            Err(e) => return Err(e.to_string()),
        };
        if data.version != 2 {
            return Err("question ledger requires explicit v1 migration".into());
        }
        let mut changed = false;
        for (id, entry) in &mut data.questions {
            if id != &entry.card.request_id || binding(&entry.card)? != entry.fence.fingerprint {
                return Err("question binding mismatch".into());
            }
            if entry.fence.delivery == NativeDelivery::Dispatching {
                entry.fence.recover();
                changed = true;
            }
        }
        if changed {
            save(path, &data)?;
        }
        Ok(Self {
            path: path.into(),
            _lease: lease,
            data: Mutex::new(data),
            failed: AtomicBool::new(false),
        })
    }
    /// Persist a cloned candidate first; errors never advance memory beyond disk.
    fn mutate<T>(
        &self,
        action: impl FnOnce(&mut Envelope) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut state = self.data.lock().map_err(|_| "question mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("question ledger needs reopening after persistence error".into());
        }
        let mut next = state.clone();
        let value = action(&mut next)?;
        if let Err(error) = save(&self.path, &next) {
            self.failed.store(true, Ordering::Release);
            return Err(error);
        }
        *state = next;
        Ok(value)
    }
    pub fn get(&self, id: &str) -> Result<Option<Entry>, String> {
        let data = self.data.lock().map_err(|_| "question mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("question ledger needs reopening after persistence error".into());
        }
        Ok(data.questions.get(id).cloned())
    }
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        let data = self.data.lock().map_err(|_| "question mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("question ledger needs reopening after persistence error".into());
        }
        Ok(data.questions.values().cloned().collect())
    }
    pub fn withdraw(&self, id: &str) -> Result<(), String> {
        self.mutate(|data| {
            if let Some(entry) = data.questions.get_mut(id) {
                entry.withdrawn = true;
                entry.card.answerable = false;
                if entry.fence.delivery == NativeDelivery::Pending {
                    entry.card.state = StoredQuestionState::Expired;
                    entry.fence.delivery = NativeDelivery::Withdrawn;
                }
            }
            Ok(())
        })
    }
    pub fn record(&self, card: StoredQuestion) -> Result<(), String> {
        let fingerprint = binding(&card)?;
        self.mutate(|data| {
            match data.questions.get_mut(&card.request_id) {
                Some(old) => {
                    if !old.card.answerable {
                        return Err("retired native question cannot be revived".into());
                    }
                    old.fence
                        .refresh(fingerprint)
                        .map_err(|e| format!("{e:?}"))?;
                    old.card = card;
                }
                None => {
                    data.questions.insert(
                        card.request_id.clone(),
                        Entry {
                            card,
                            fence: NativeFence::new(fingerprint),
                            withdrawn: false,
                        },
                    );
                }
            }
            Ok(())
        })
    }
    pub fn mark_unanswerable(&self, id: &str) -> Result<(), String> {
        self.mutate(|data| {
            if let Some(entry) = data.questions.get_mut(id) {
                entry.card.answerable = false;
            }
            Ok(())
        })
    }
    pub fn begin(
        &self,
        id: &str,
        session: &str,
        revision: u64,
        fingerprint: &str,
        operation: &str,
        outcome: QuestionAnswerDisposition,
        answers: Option<Vec<QuestionnaireAnswer>>,
        notes: Option<String>,
        now: time::OffsetDateTime,
    ) -> Result<bool, String> {
        if operation.is_empty() || operation.len() > 128 {
            return Err("invalid operation".into());
        }
        self.mutate(|data| {
            if data.questions.values().any(|entry| {
                entry.card.session_id == session
                    && entry.card.request_id != id
                    && entry.fence.operation_id.as_deref() == Some(operation)
            }) {
                return Err("operation conflict".into());
            }
            let entry = data.questions.get_mut(id).ok_or("unknown question")?;
            if entry.card.session_id != session {
                return Err("question binding mismatch".into());
            }
            // Treat the entire mixed batch as sensitive. No value or value
            // hash may enter the operation journal, including notes.
            let secret_batch = entry.card.questions.iter().any(|q| q.is_secret());
            let secret_batch = secret_batch
                || entry.fence.fingerprint != fingerprint
                || entry.fence.revision != revision;
            let redacted = answers.as_ref().map(|answers| {
                if secret_batch {
                    answers
                        .iter()
                        .map(|a| QuestionnaireAnswer {
                            question_id: a.question_id.clone(),
                            selected: Vec::new(),
                            text: a
                                .text
                                .as_ref()
                                .map(|_| pharos_api::SECRET_ANSWER_PLACEHOLDER.to_owned()),
                        })
                        .collect()
                } else {
                    pharos_api::redact_question_answers(&entry.card.questions, answers)
                }
            });
            let decision_fingerprint = if secret_batch {
                NativeFence::fingerprint(&(outcome, "secret-batch"))
            } else {
                NativeFence::fingerprint(&(outcome, &redacted, &notes))
            }
            .map_err(|e| e.to_string())?;
            if entry.fence.operation_id.as_deref() == Some(operation) {
                if entry.fence.revision == revision
                    && entry.fence.fingerprint == fingerprint
                    && entry.fence.decision_fingerprint.as_deref()
                        == Some(decision_fingerprint.as_str())
                {
                    return Ok(Ok(false));
                }
                return Err("operation conflict".into());
            }
            let expiry = time::OffsetDateTime::parse(
                &entry.card.expires_at,
                &time::format_description::well_known::Rfc3339,
            )
            .map_err(|e| e.to_string())?;
            if let Some(previous) = data
                .rejected
                .iter()
                .find(|r| r.session_id == session && r.operation_id == operation)
            {
                if previous.interaction_id != id
                    || previous.revision != revision
                    || previous.fingerprint != fingerprint
                    || previous.decision_fingerprint != decision_fingerprint
                {
                    return Err("operation conflict".into());
                }
                return Ok(Err(
                    "question operation was rejected before dispatch".to_owned()
                ));
            }
            if (secret_batch && notes.is_some())
                || entry.fence.operation_id.is_some()
                || entry.withdrawn
                || !entry.card.answerable
                || binding(&entry.card)? != fingerprint
                || entry.fence.revision != revision
                || now >= expiry
            {
                data.rejected.push(RejectedOperation {
                    session_id: session.to_owned(),
                    interaction_id: id.to_owned(),
                    operation_id: operation.to_owned(),
                    revision,
                    fingerprint: fingerprint.to_owned(),
                    decision_fingerprint,
                });
                return Ok(Err(
                    "question operation was rejected before dispatch".to_owned()
                ));
            }
            // Secret questions must also satisfy their current typed schema.
            // Validation errors remain fixed text so an invalid value is not echoed.
            for question in entry.card.questions.iter().filter(|q| q.is_secret()) {
                if let Some(answer) = answers
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .find(|a| a.question_id == question.id)
                {
                    let value = crate::question_store::question_answer_value(question, answer)
                        .map_err(|_| "invalid secret answer".to_owned())?;
                    if let (Some(schema), Some(value)) = (&question.value_schema, value) {
                        let validator = jsonschema::options()
                            .should_validate_formats(true)
                            .build(schema)
                            .map_err(|_| "invalid secret schema".to_owned())?;
                        if !validator.is_valid(&value) {
                            return Err("invalid secret answer".to_owned());
                        }
                    }
                }
            }
            crate::validate_question_response(
                &entry.card.questions,
                outcome,
                answers.as_deref().unwrap_or(&[]),
            )
            .map_err(|e| e.to_string())?;
            let dispatch = entry
                .fence
                .begin(
                    revision,
                    fingerprint,
                    operation,
                    &decision_fingerprint,
                    now < expiry,
                )
                .map_err(|e| format!("{e:?}"))?;
            if dispatch {
                entry.card.state = StoredQuestionState::Resolved;
                entry.card.outcome = Some(outcome);
                entry.card.answers = redacted;
                entry.card.notes = notes;
                entry.card.resolved_at = Some(
                    now.format(&time::format_description::well_known::Rfc3339)
                        .map_err(|e| e.to_string())?,
                );
            }
            Ok(Ok(dispatch))
        })?
    }
    pub fn rejected_operation(
        &self,
        session: &str,
        id: &str,
        operation: &str,
    ) -> Result<bool, String> {
        let data = self.data.lock().map_err(|_| "question mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("question ledger needs reopening after persistence error".into());
        }
        Ok(data.rejected.iter().any(|r| {
            r.session_id == session && r.interaction_id == id && r.operation_id == operation
        }))
    }
    /// Record a scoped denial known to precede provider dispatch. The caller
    /// must already have authenticated this Session owner and read scope.
    pub fn reject_without_dispatch(
        &self,
        session: &str,
        id: &str,
        operation: &str,
        revision: u64,
        fingerprint: &str,
    ) -> Result<(), String> {
        if operation.is_empty() || operation.len() > 128 {
            return Err("invalid operation".into());
        }
        if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid fingerprint".into());
        }
        self.mutate(|data| {
            let card = data.questions.get(id).ok_or("unknown interaction")?;
            if card.card.session_id != session {
                return Err("scope mismatch".into());
            }
            if data.questions.values().any(|entry| {
                entry.card.session_id == session
                    && entry.fence.operation_id.as_deref() == Some(operation)
            }) {
                return Err("operation already dispatched".into());
            }
            if let Some(old) = data
                .rejected
                .iter()
                .find(|r| r.session_id == session && r.operation_id == operation)
            {
                if old.interaction_id == id
                    && old.revision == revision
                    && old.fingerprint == fingerprint
                {
                    return Ok(());
                }
                return Err("operation conflict".into());
            }
            data.rejected.push(RejectedOperation {
                session_id: session.into(),
                interaction_id: id.into(),
                operation_id: operation.into(),
                revision,
                fingerprint: fingerprint.into(),
                decision_fingerprint: String::new(),
            });
            Ok(())
        })
    }
    pub fn reject_pre_send(&self, session: &str, id: &str, operation: &str) -> Result<(), String> {
        self.mutate(|data| {
            let entry = data.questions.get_mut(id).ok_or("unknown question")?;
            if entry.card.session_id != session
                || entry.fence.operation_id.as_deref() != Some(operation)
                || entry.fence.delivery != NativeDelivery::Dispatching
            {
                return Err("operation conflict".into());
            }
            let rejected = RejectedOperation {
                session_id: session.to_owned(),
                interaction_id: id.to_owned(),
                operation_id: operation.to_owned(),
                revision: entry.fence.revision,
                fingerprint: entry.fence.fingerprint.clone(),
                decision_fingerprint: entry
                    .fence
                    .decision_fingerprint
                    .clone()
                    .ok_or("missing decision")?,
            };
            entry
                .fence
                .rollback_pre_send(operation)
                .map_err(|e| format!("{e:?}"))?;
            entry.card.state = if entry.withdrawn {
                StoredQuestionState::Expired
            } else {
                StoredQuestionState::Pending
            };
            entry.card.outcome = None;
            entry.card.answers = None;
            entry.card.notes = None;
            entry.card.resolved_at = None;
            if entry.withdrawn {
                entry.fence.delivery = NativeDelivery::Withdrawn;
            }
            data.rejected.push(rejected);
            Ok(())
        })
    }
    pub fn finish(
        &self,
        id: &str,
        operation: &str,
        delivery: NativeDelivery,
    ) -> Result<(), String> {
        self.mutate(|data| {
            data.questions
                .get_mut(id)
                .ok_or("unknown question")?
                .fence
                .finish(operation, delivery)
                .map_err(|e| format!("{e:?}"))
        })
    }
    pub fn rollback_pre_send(&self, id: &str, operation: &str) -> Result<(), String> {
        self.mutate(|data| {
            let entry = data.questions.get_mut(id).ok_or("unknown question")?;
            entry
                .fence
                .rollback_pre_send(operation)
                .map_err(|e| format!("{e:?}"))?;
            entry.card.state = StoredQuestionState::Pending;
            entry.card.outcome = None;
            entry.card.answers = None;
            entry.card.notes = None;
            entry.card.resolved_at = None;
            Ok(())
        })
    }
}
/// Caller must stop old, non-cooperating binaries before taking this lease.
/// Backup must not exist; neither live paths nor app startup call this function.
pub fn migrate_question_v1(path: &Path, backup: &Path) -> Result<(), String> {
    if !backup.is_absolute() || path == backup {
        return Err("backup must be a distinct absolute path".into());
    }
    let _lease = pharos_store_schema::node_local::lifecycle_lease(path, true)?;
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let allowed = [
        "requestId",
        "sessionId",
        "scope",
        "native",
        "intent",
        "title",
        "questions",
        "isBlocking",
        "timeoutMs",
        "state",
        "createdAt",
        "expiresAt",
        "outcome",
        "answers",
        "notes",
        "resolvedAt",
        "answerable",
    ];
    for card in raw
        .get("questions")
        .and_then(|v| v.as_array())
        .ok_or("invalid v1 questions")?
    {
        if card
            .as_object()
            .ok_or("invalid v1 question")?
            .keys()
            .any(|key| !allowed.contains(&key.as_str()))
        {
            return Err("unrecognized v1 question field".into());
        }
    }
    let legacy: Legacy = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if legacy.version != 1 {
        return Err("expected question v1".into());
    }
    let mut data = Envelope {
        version: 2,
        questions: BTreeMap::new(),
        rejected: Vec::new(),
    };
    for card in legacy.questions {
        if card.request_id.trim().is_empty() || card.session_id.trim().is_empty() {
            return Err("invalid v1 question identity".into());
        }
        time::OffsetDateTime::parse(
            &card.expires_at,
            &time::format_description::well_known::Rfc3339,
        )
        .map_err(|e| e.to_string())?;
        let mut fence = NativeFence::new(binding(&card)?);
        fence.delivery = NativeDelivery::Uncertain;
        if data
            .questions
            .insert(
                card.request_id.clone(),
                Entry {
                    card,
                    fence,
                    withdrawn: false,
                },
            )
            .is_some()
        {
            return Err("duplicate question id".into());
        }
    }
    let mut out = private_new(backup)?;
    out.write_all(&bytes)
        .and_then(|_| out.sync_all())
        .map_err(|e| e.to_string())?;
    if fs::read(backup).map_err(|e| e.to_string())? != bytes {
        return Err("backup verification failed".into());
    }
    File::open(backup.parent().ok_or("missing backup parent")?)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    save(path, &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_api::{NativeRef, Provider, Question, QuestionIntent, Transport};
    fn card() -> StoredQuestion {
        StoredQuestion {
            request_id: "q".into(),
            session_id: "s".into(),
            scope: None,
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "question/request"),
            intent: QuestionIntent::Generic,
            title: None,
            questions: vec![Question::new("q1", "choose")],
            is_blocking: true,
            timeout_ms: None,
            state: StoredQuestionState::Pending,
            created_at: "2026-01-01T00:00:00Z".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            outcome: None,
            answers: None,
            notes: None,
            resolved_at: None,
            answerable: true,
        }
    }
    #[test]
    fn changed_question_and_restart_are_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("question.json");
        let store = QuestionV2::open(&path).unwrap();
        store.record(card()).unwrap();
        let old = store.get("q").unwrap().unwrap();
        let mut changed = card();
        changed.title = Some("updated".into());
        store.record(changed).unwrap();
        assert!(
            store
                .begin(
                    "q",
                    "s",
                    old.fence.revision,
                    &old.fence.fingerprint,
                    "stale-op",
                    QuestionAnswerDisposition::Skipped,
                    None,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .is_err()
        );
        let new = store.get("q").unwrap().unwrap();
        assert!(
            store
                .begin(
                    "q",
                    "s",
                    new.fence.revision,
                    &new.fence.fingerprint,
                    "op",
                    QuestionAnswerDisposition::Skipped,
                    None,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
        drop(store);
        let reopened = QuestionV2::open(&path).unwrap();
        assert_eq!(
            reopened.get("q").unwrap().unwrap().fence.delivery,
            NativeDelivery::Uncertain
        );
        assert!(
            !reopened
                .begin(
                    "q",
                    "s",
                    new.fence.revision,
                    &new.fence.fingerprint,
                    "op",
                    QuestionAnswerDisposition::Skipped,
                    None,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
    }
    #[test]
    fn legacy_requires_explicit_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q.json");
        let backup = dir.path().join("backup.json");
        let old = serde_json::json!({"version":1,"questions":[card()]}).to_string();
        fs::write(&path, &old).unwrap();
        assert!(QuestionV2::open(&path).is_err());
        migrate_question_v1(&path, &backup).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), old.as_bytes());
        let store = QuestionV2::open(&path).unwrap();
        assert_eq!(
            store.get("q").unwrap().unwrap().fence.delivery,
            NativeDelivery::Uncertain
        );
    }
    #[test]
    fn withdrawal_after_write_preserves_delivery_and_blocks_reanswer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q.json");
        let store = QuestionV2::open(&path).unwrap();
        store.record(card()).unwrap();
        let old = store.get("q").unwrap().unwrap();
        store
            .begin(
                "q",
                "s",
                1,
                &old.fence.fingerprint,
                "op",
                QuestionAnswerDisposition::Skipped,
                None,
                None,
                time::OffsetDateTime::now_utc(),
            )
            .unwrap();
        store
            .finish("q", "op", NativeDelivery::SentUnconfirmed)
            .unwrap();
        store.withdraw("q").unwrap();
        drop(store);
        let reopened = QuestionV2::open(&path).unwrap();
        let entry = reopened.get("q").unwrap().unwrap();
        assert!(entry.withdrawn);
        assert_eq!(entry.fence.delivery, NativeDelivery::SentUnconfirmed);
        assert!(
            reopened
                .begin(
                    "q",
                    "s",
                    1,
                    &entry.fence.fingerprint,
                    "another",
                    QuestionAnswerDisposition::Skipped,
                    None,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .is_err()
        );
    }
    #[test]
    fn mixed_secret_batch_persists_no_answer_values_or_hash_and_never_replays() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("questions.json");
        let store = QuestionV2::open(&path).unwrap();
        let mut question = card();
        let mut secret = Question::new("secret", "secret prompt");
        secret.secret = true;
        secret.allow_free_text = true;
        secret.value_schema = Some(serde_json::json!({"type":"string","minLength":10}));
        let mut other = Question::new("other", "other prompt");
        other.allow_free_text = true;
        question.questions = vec![secret, other];
        store.record(question).unwrap();
        let entry = store.get("q").unwrap().unwrap();
        let answers = vec![
            QuestionnaireAnswer {
                question_id: "secret".into(),
                selected: vec![],
                text: Some("SYNTHETIC_SECRET_MARKER".into()),
            },
            QuestionnaireAnswer {
                question_id: "other".into(),
                selected: vec![],
                text: Some("SYNTHETIC_OTHER_VALUE".into()),
            },
        ];
        let mut invalid = answers.clone();
        invalid[0].text = Some("short".into());
        assert!(
            store
                .begin(
                    "q",
                    "s",
                    entry.fence.revision,
                    &entry.fence.fingerprint,
                    "invalid-operation",
                    QuestionAnswerDisposition::Answered,
                    Some(invalid),
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .is_err()
        );
        assert!(
            store
                .begin(
                    "q",
                    "s",
                    entry.fence.revision,
                    &entry.fence.fingerprint,
                    "operation",
                    QuestionAnswerDisposition::Answered,
                    Some(answers.clone()),
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
        drop(store);
        let raw = fs::read_to_string(&path).unwrap();
        let digest = format!("{:x}", Sha256::digest(b"SYNTHETIC_SECRET_MARKER"));
        assert!(
            !raw.contains("SYNTHETIC_SECRET_MARKER")
                && !raw.contains("SYNTHETIC_OTHER_VALUE")
                && !raw.contains(&digest)
        );
        let reopened = QuestionV2::open(&path).unwrap();
        assert!(
            !reopened
                .begin(
                    "q",
                    "s",
                    entry.fence.revision,
                    &entry.fence.fingerprint,
                    "operation",
                    QuestionAnswerDisposition::Answered,
                    Some(answers),
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
    }
}
