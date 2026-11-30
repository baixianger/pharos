//! Offline-migrated, single-writer native approval ledger. Not mounted by HTTP.
use crate::{
    NativeDelivery, NativeFence, QuestionnaireAnswer, StoredApproval, StoredApprovalState,
    StoredDecision,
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
    approvals: BTreeMap<String, Entry>,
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
    pub card: StoredApproval,
    pub fence: NativeFence,
    #[serde(default)]
    pub withdrawn: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Legacy {
    version: u32,
    approvals: Vec<StoredApproval>,
}

pub struct ApprovalV2 {
    path: PathBuf,
    _lease: File,
    data: Mutex<Envelope>,
    failed: AtomicBool,
}

fn binding(card: &StoredApproval) -> Result<String, String> {
    NativeFence::fingerprint(&(
        "approval-v2",
        &card.approval_id,
        &card.session_id,
        &card.native,
        &card.kind,
        &card.available_choices,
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
impl ApprovalV2 {
    pub fn open(path: &Path) -> Result<Self, String> {
        let lease = pharos_store_schema::node_local::lifecycle_lease(path, true)?;
        let mut data: Envelope = match fs::read(path) {
            Ok(bytes) => {
                let envelope: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("invalid approval ledger: {e}"))?;
                if envelope.get("version").and_then(|v| v.as_u64()) == Some(1) {
                    return Err("approval v1 requires explicit offline migration and backup".into());
                }
                serde_json::from_value(envelope)
                    .map_err(|e| format!("invalid v2 approval ledger: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Envelope {
                version: 2,
                approvals: BTreeMap::new(),
                rejected: Vec::new(),
            },
            Err(e) => return Err(e.to_string()),
        };
        if data.version != 2 {
            return Err("approval ledger requires explicit v1 migration".into());
        }
        let mut changed = false;
        for (id, entry) in &mut data.approvals {
            if id != &entry.card.approval_id || binding(&entry.card)? != entry.fence.fingerprint {
                return Err("approval binding mismatch".into());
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
        let mut state = self.data.lock().map_err(|_| "approval mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("approval ledger needs reopening after persistence error".into());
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
        let data = self.data.lock().map_err(|_| "approval mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("approval ledger needs reopening after persistence error".into());
        }
        Ok(data.approvals.get(id).cloned())
    }
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        let data = self.data.lock().map_err(|_| "approval mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("approval ledger needs reopening after persistence error".into());
        }
        Ok(data.approvals.values().cloned().collect())
    }
    pub fn withdraw(&self, id: &str) -> Result<(), String> {
        self.mutate(|data| {
            if let Some(entry) = data.approvals.get_mut(id) {
                entry.withdrawn = true;
                if entry.fence.delivery == NativeDelivery::Pending {
                    entry.card.state = StoredApprovalState::Expired;
                    entry.fence.delivery = NativeDelivery::Withdrawn;
                }
            }
            Ok(())
        })
    }
    pub fn record(&self, card: StoredApproval) -> Result<(), String> {
        let fingerprint = binding(&card)?;
        self.mutate(|data| {
            match data.approvals.get_mut(&card.approval_id) {
                Some(old) => {
                    old.fence
                        .refresh(fingerprint)
                        .map_err(|e| format!("{e:?}"))?;
                    old.card = card;
                }
                None => {
                    data.approvals.insert(
                        card.approval_id.clone(),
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
    pub fn begin(
        &self,
        id: &str,
        session: &str,
        revision: u64,
        fingerprint: &str,
        operation: &str,
        decision: StoredDecision,
        answers: Option<Vec<QuestionnaireAnswer>>,
        now: time::OffsetDateTime,
    ) -> Result<bool, String> {
        if operation.is_empty() || operation.len() > 128 {
            return Err("invalid operation".into());
        }
        self.mutate(|data| {
            if data.approvals.values().any(|entry| {
                entry.card.session_id == session
                    && entry.card.approval_id != id
                    && entry.fence.operation_id.as_deref() == Some(operation)
            }) {
                return Err("operation conflict".into());
            }
            let entry = data.approvals.get_mut(id).ok_or("unknown approval")?;
            if entry.card.session_id != session {
                return Err("approval binding mismatch".into());
            }
            // Secret-bearing batches never persist any answer value, even in
            // another question. Replay fences cannot contain a secret hash.
            let secret_batch = matches!(&entry.card.kind, pharos_api::ApprovalKind::StructuredQuestionnaire { questions, .. } if questions.iter().any(|q| q.is_secret()));
            let secret_batch = secret_batch || entry.fence.fingerprint != fingerprint || entry.fence.revision != revision;
            let redacted = answers.as_ref().map(|answers| if secret_batch {
                answers.iter().map(|a| QuestionnaireAnswer { question_id:a.question_id.clone(), selected:Vec::new(), text:a.text.as_ref().map(|_| pharos_api::SECRET_ANSWER_PLACEHOLDER.to_owned()) }).collect()
            } else { pharos_api::redact_questionnaire_answers(&entry.card.kind, answers) });
            let decision_fingerprint = if secret_batch {
                NativeFence::fingerprint(&(decision, "secret-batch"))
            } else { NativeFence::fingerprint(&(decision, &redacted)) }.map_err(|e| e.to_string())?;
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
                    "approval operation was rejected before dispatch".to_owned()
                ));
            }
            if entry.fence.operation_id.is_some()
                || entry.withdrawn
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
                    "approval operation was rejected before dispatch".to_owned()
                ));
            }
            crate::decision::validate_decision(
                &entry.card.kind,
                entry.card.available_choices.as_deref(),
                decision,
                answers.as_deref(),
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
                entry.card.state = StoredApprovalState::Resolved;
                entry.card.decision = Some(decision);
                entry.card.questionnaire_answers = redacted;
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
        let data = self.data.lock().map_err(|_| "approval mutex poisoned")?;
        if self.failed.load(Ordering::Acquire) {
            return Err("approval ledger needs reopening after persistence error".into());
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
            let card = data.approvals.get(id).ok_or("unknown interaction")?;
            if card.card.session_id != session {
                return Err("scope mismatch".into());
            }
            if data.approvals.values().any(|entry| {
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
            let entry = data.approvals.get_mut(id).ok_or("unknown approval")?;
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
                StoredApprovalState::Expired
            } else {
                StoredApprovalState::Pending
            };
            entry.card.decision = None;
            entry.card.questionnaire_answers = None;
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
            data.approvals
                .get_mut(id)
                .ok_or("unknown approval")?
                .fence
                .finish(operation, delivery)
                .map_err(|e| format!("{e:?}"))
        })
    }
    pub fn rollback_pre_send(&self, id: &str, operation: &str) -> Result<(), String> {
        self.mutate(|data| {
            let entry = data.approvals.get_mut(id).ok_or("unknown approval")?;
            entry
                .fence
                .rollback_pre_send(operation)
                .map_err(|e| format!("{e:?}"))?;
            entry.card.state = StoredApprovalState::Pending;
            entry.card.decision = None;
            entry.card.questionnaire_answers = None;
            entry.card.resolved_at = None;
            Ok(())
        })
    }
}
/// Caller must stop old, non-cooperating binaries before taking this lease.
/// Backup must not exist; neither live paths nor app startup call this function.
pub fn migrate_approval_v1(path: &Path, backup: &Path) -> Result<(), String> {
    if !backup.is_absolute() || path == backup {
        return Err("backup must be a distinct absolute path".into());
    }
    let _lease = pharos_store_schema::node_local::lifecycle_lease(path, true)?;
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let allowed = [
        "approvalId",
        "sessionId",
        "native",
        "kind",
        "availableChoices",
        "state",
        "createdAt",
        "expiresAt",
        "decision",
        "questionnaireAnswers",
        "resolvedAt",
    ];
    for card in raw
        .get("approvals")
        .and_then(|v| v.as_array())
        .ok_or("invalid v1 approvals")?
    {
        if card
            .as_object()
            .ok_or("invalid v1 approval")?
            .keys()
            .any(|key| !allowed.contains(&key.as_str()))
        {
            return Err("unrecognized v1 approval field".into());
        }
    }
    let legacy: Legacy = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if legacy.version != 1 {
        return Err("expected approval v1".into());
    }
    let mut data = Envelope {
        version: 2,
        approvals: BTreeMap::new(),
        rejected: Vec::new(),
    };
    for card in legacy.approvals {
        if card.approval_id.trim().is_empty() || card.session_id.trim().is_empty() {
            return Err("invalid v1 approval identity".into());
        }
        time::OffsetDateTime::parse(
            &card.expires_at,
            &time::format_description::well_known::Rfc3339,
        )
        .map_err(|e| e.to_string())?;
        let mut fence = NativeFence::new(binding(&card)?);
        fence.delivery = NativeDelivery::Uncertain;
        if data
            .approvals
            .insert(
                card.approval_id.clone(),
                Entry {
                    card,
                    fence,
                    withdrawn: false,
                },
            )
            .is_some()
        {
            return Err("duplicate approval id".into());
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
    use pharos_api::{ApprovalKind, NativeRef, Provider, Transport};
    fn card() -> StoredApproval {
        StoredApproval {
            approval_id: "approval".into(),
            session_id: "session".into(),
            native: NativeRef::new(Provider::Dsh, Transport::EventWaterfall, "request"),
            kind: ApprovalKind::ToolPermission {
                tool_name: "shell".into(),
                params: serde_json::json!({"command":"one"}),
                explanation: None,
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
            state: StoredApprovalState::Pending,
            created_at: "2026-01-01T00:00:00Z".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            decision: None,
            questionnaire_answers: None,
            resolved_at: None,
        }
    }
    #[test]
    fn refresh_rejects_stale_and_restart_does_not_redispatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let store = ApprovalV2::open(&path).unwrap();
        store.record(card()).unwrap();
        let old = store.get("approval").unwrap().unwrap();
        let mut updated = card();
        updated.available_choices = Some(vec!["rejected".into()]);
        store.record(updated).unwrap();
        assert!(
            store
                .begin(
                    "approval",
                    "session",
                    old.fence.revision,
                    &old.fence.fingerprint,
                    "stale-op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .is_err()
        );
        let current = store.get("approval").unwrap().unwrap();
        assert!(
            store
                .begin(
                    "approval",
                    "session",
                    current.fence.revision,
                    &current.fence.fingerprint,
                    "op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
        drop(store);
        let reopened = ApprovalV2::open(&path).unwrap();
        assert_eq!(
            reopened.get("approval").unwrap().unwrap().fence.delivery,
            NativeDelivery::Uncertain
        );
        assert!(
            !reopened
                .begin(
                    "approval",
                    "session",
                    current.fence.revision,
                    &current.fence.fingerprint,
                    "op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
        assert!(reopened.rollback_pre_send("approval", "op").is_err());
    }
    #[test]
    fn concurrent_approval_refresh_and_stale_decision_have_one_winner() {
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ApprovalV2::open(&dir.path().join("approvals.json")).unwrap());
        store.record(card()).unwrap();
        let old = store.get("approval").unwrap().unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let refresh_store = store.clone();
        let refresh_barrier = barrier.clone();
        let refresh = std::thread::spawn(move || {
            let mut updated = card();
            updated.available_choices = Some(vec!["rejected".into()]);
            refresh_barrier.wait();
            refresh_store.record(updated)
        });
        let decision_store = store.clone();
        let decision_barrier = barrier.clone();
        let decision = std::thread::spawn(move || {
            decision_barrier.wait();
            decision_store.begin(
                "approval", "session", old.fence.revision, &old.fence.fingerprint,
                "old-operation", StoredDecision::Rejected, None, time::OffsetDateTime::now_utc(),
            )
        });
        barrier.wait();
        let refreshed = refresh.join().unwrap();
        let dispatched = decision.join().unwrap();
        match (refreshed, dispatched) {
            (Ok(()), Err(_)) => {
                let current = store.get("approval").unwrap().unwrap();
                assert_eq!(current.fence.revision, 2);
                assert_eq!(current.fence.delivery, NativeDelivery::Pending);
            }
            (Err(_), Ok(true)) => {
                let current = store.get("approval").unwrap().unwrap();
                assert_eq!(current.fence.revision, 1);
                assert_eq!(current.fence.delivery, NativeDelivery::Dispatching);
            }
            outcome => panic!("refresh and decision must have one winner: {outcome:?}"),
        }
    }

    #[test]
    fn legacy_requires_explicit_backup_and_cannot_be_redispatched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let backup = dir.path().join("backup.json");
        let legacy = serde_json::json!({"version":1,"approvals":[card()]}).to_string();
        fs::write(&path, &legacy).unwrap();
        assert!(ApprovalV2::open(&path).is_err());
        migrate_approval_v1(&path, &backup).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), legacy.as_bytes());
        let store = ApprovalV2::open(&path).unwrap();
        assert_eq!(
            store.get("approval").unwrap().unwrap().fence.delivery,
            NativeDelivery::Uncertain
        );
    }

    #[test]
    fn competing_operations_have_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let store = std::sync::Arc::new(ApprovalV2::open(&path).unwrap());
        store.record(card()).unwrap();
        let current = store.get("approval").unwrap().unwrap();
        let threads: Vec<_> = ["one", "two"]
            .into_iter()
            .map(|operation| {
                let store = store.clone();
                let fingerprint = current.fence.fingerprint.clone();
                std::thread::spawn(move || {
                    store.begin(
                        "approval",
                        "session",
                        1,
                        &fingerprint,
                        operation,
                        StoredDecision::Rejected,
                        None,
                        time::OffsetDateTime::now_utc(),
                    )
                })
            })
            .collect();
        let results: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Ok(true)))
                .count(),
            1
        );
        assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
    }

    #[test]
    fn withdrawal_during_dispatch_is_durable_and_keeps_delivery_separate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let store = ApprovalV2::open(&path).unwrap();
        store.record(card()).unwrap();
        let entry = store.get("approval").unwrap().unwrap();
        store
            .begin(
                "approval",
                "session",
                1,
                &entry.fence.fingerprint,
                "op",
                StoredDecision::Rejected,
                None,
                time::OffsetDateTime::now_utc(),
            )
            .unwrap();
        store.withdraw("approval").unwrap();
        assert!(store.get("approval").unwrap().unwrap().withdrawn);
        store
            .finish("approval", "op", NativeDelivery::Uncertain)
            .unwrap();
        drop(store);
        let reopened = ApprovalV2::open(&path).unwrap();
        let entry = reopened.get("approval").unwrap().unwrap();
        assert!(entry.withdrawn);
        assert_eq!(entry.fence.delivery, NativeDelivery::Uncertain);
        assert!(
            !reopened
                .begin(
                    "approval",
                    "session",
                    1,
                    &entry.fence.fingerprint,
                    "op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
    }
    #[test]
    fn an_existing_dispatch_can_never_be_reclassified_as_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        let store = ApprovalV2::open(&path).unwrap();
        store.record(card()).unwrap();
        let entry = store.get("approval").unwrap().unwrap();
        assert!(
            store
                .begin(
                    "approval",
                    "session",
                    1,
                    &entry.fence.fingerprint,
                    "op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
        assert!(
            store
                .begin(
                    "approval",
                    "session",
                    99,
                    "wrong",
                    "op",
                    StoredDecision::Rejected,
                    None,
                    time::OffsetDateTime::now_utc()
                )
                .is_err()
        );
        assert!(
            !store
                .rejected_operation("session", "approval", "op")
                .unwrap()
        );
    }
    #[test]
    fn mixed_secret_approval_persists_no_answer_values_or_hash_and_never_replays() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let store = ApprovalV2::open(&path).unwrap();
        let mut request = card();
        let option = |id: &str, secret: bool| pharos_api::QuestionOption {
            id: id.into(),
            question: "prompt".into(),
            header: None,
            detail: None,
            options: vec![],
            option_details: None,
            is_multi_select: false,
            allows_free_text: Some(true),
            is_secret: Some(secret),
        };
        request.kind = ApprovalKind::StructuredQuestionnaire {
            intent: "fixture".into(),
            questions: vec![option("secret", true), option("other", false)],
        };
        store.record(request).unwrap();
        let entry = store.get("approval").unwrap().unwrap();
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
        assert!(
            store
                .begin(
                    "approval",
                    "session",
                    entry.fence.revision,
                    &entry.fence.fingerprint,
                    "operation",
                    StoredDecision::AllowedOnce,
                    Some(answers.clone()),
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
        let reopened = ApprovalV2::open(&path).unwrap();
        assert!(
            !reopened
                .begin(
                    "approval",
                    "session",
                    entry.fence.revision,
                    &entry.fence.fingerprint,
                    "operation",
                    StoredDecision::AllowedOnce,
                    Some(answers),
                    time::OffsetDateTime::now_utc()
                )
                .unwrap()
        );
    }
}
