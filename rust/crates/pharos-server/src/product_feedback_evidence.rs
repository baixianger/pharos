//! Trusted, human-initiated requests for product feedback evidence review.
use crate::{
    Error, Result, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind, CollaborationStore},
    feedback::Ledger,
    human_requests::{OptionItem, Request, Spec},
    product_feedback::{self, Config, EvidenceKind, Policy},
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

fn caller_key(actor: &ChatActor, key: &str) -> String {
    let mut digest = Sha256::new();
    for part in [
        actor.actor_id.as_str(),
        actor.owner_principal_id.as_str(),
        actor.membership_instance.as_str(),
        key,
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("product-feedback-evidence-{:x}", digest.finalize())
}

/// Host must resolve a unique operator-configured binding before calling this.
/// Neither the evidence path nor source tenant/receipt comes from HTTP input.
pub fn issue_evidence_request(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    actor: &ChatActor,
    channel: &str,
    thread: &str,
    kind: EvidenceKind,
    key: &str,
    policy: &impl Policy,
) -> Result<Request> {
    if actor.kind != ChatActorKind::User
        || maintainer.kind != ChatActorKind::User
        || maintenance.tenant_id() != config.maintenance_tenant
        || key.trim().is_empty()
        || key.len() > 200
        || key.chars().any(char::is_control)
    {
        return Err(Error::NotFound);
    }
    product_feedback::open(source)?;
    let db = source.open_database()?;
    let source_channel: String = db.query_row("SELECT source_channel FROM pf_correlation WHERE receipt=?1 AND maintenance_tenant=?2 AND maintenance_channel=?3 AND thread=?4 AND config_revision=?5", params![receipt,config.maintenance_tenant,channel,thread,config.target.revision], |r|r.get(0)).optional()?.ok_or(Error::NotFound)?;
    if channel != config.maintenance_channel && channel != config.security_channel {
        return Err(Error::NotFound);
    }
    let members = maintenance.members(actor, channel)?;
    if !members.iter().any(|m| {
        m.kind == ChatActorKind::User
            && m.actor_id == actor.actor_id
            && m.owner_principal_id == actor.owner_principal_id
            && m.membership_instance == actor.membership_instance
            && matches!(m.role.as_str(), "owner" | "reviewer")
    }) || !policy.reviewer_current(
        &config.maintenance_tenant,
        channel,
        &actor.actor_id,
        &actor.membership_instance,
    ) {
        return Err(Error::NotFound);
    }
    let ledger = Ledger::open(source)?;
    let payload = ledger.review_payload(&source_channel, receipt)?;
    ledger.get(policy, &payload.actor, &source_channel, receipt)?;
    if payload.target != config.target
        || !policy.binding_current(source.id().as_str(), &source_channel, config)
        || (channel == config.security_channel
            && !policy.security_binding_current(source.id().as_str(), &source_channel, config))
    {
        return Err(Error::NotFound);
    }
    let task = maintenance.task(maintainer, channel, thread)?;
    if task.state != "completed"
        || task.review_policy != "required"
        || task.result_digest().is_none()
    {
        return Err(Error::Conflict);
    }
    let release:Option<String>=db.query_row("SELECT artifact FROM pf_evidence WHERE receipt=?1 AND thread=?2 AND kind='release' AND task_revision=?3",params![receipt,thread,task.revision],|r|r.get(0)).optional()?;
    if kind == EvidenceKind::Verification && release.is_none() {
        return Err(Error::Conflict);
    }
    let artifact = config
        .evidence_files
        .artifact(kind)
        .ok_or(Error::NotFound)?;
    let source_ref = product_feedback::evidence_source(
        thread,
        task.revision,
        kind,
        &artifact,
        release.as_deref(),
    );
    let create_key = caller_key(actor, key);
    // A previously committed key with a different fingerprint is a conflict,
    // even when the newly supplied fixed file no longer verifies.
    maintenance.human_request_by_key(maintainer, channel, &create_key, &source_ref)?;
    if !config
        .evidence_files
        .verify(kind, &artifact, &task, release.as_deref())
    {
        return Err(Error::NotFound);
    }
    let spec = Spec {
        kind: "approval".into(),
        question: format!(
            "Approve product feedback {} evidence: {}",
            kind.label(),
            artifact
        ),
        options: vec![
            OptionItem {
                id: "approve".into(),
                label: "Approve".into(),
            },
            OptionItem {
                id: "reject".into(),
                label: "Reject".into(),
            },
        ],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    // Cross-database admission is not atomic; effects must revalidate again.
    ledger.get(policy, &payload.actor, &source_channel, receipt)?;
    if !policy.reviewer_current(
        &config.maintenance_tenant,
        channel,
        &actor.actor_id,
        &actor.membership_instance,
    ) || !policy.binding_current(source.id().as_str(), &source_channel, config)
        || (channel == config.security_channel
            && !policy.security_binding_current(source.id().as_str(), &source_channel, config))
    {
        return Err(Error::NotFound);
    }
    maintenance.create_human_request_for_initiator(
        maintainer,
        channel,
        thread,
        &create_key,
        &spec,
        &source_ref,
        actor,
    )
}

/// Full bounded review payload. No local paths or source-tenant content.
#[derive(Clone, Debug)]
pub struct EvidencePreview {
    pub kind: String,
    pub release_version: String,
    pub commit_sha: String,
    pub task_revision: i64,
    pub task_result_digest: String,
    pub release_reference: Option<String>,
    pub artifact_hash: String,
    pub source_hash: String,
    pub source_revision: String,
    pub initiator_principal_id: String,
    pub initiator_membership_id: String,
}
fn review_context(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    actor: &ChatActor,
    channel: &str,
    thread: &str,
    request_id: &str,
    policy: &impl Policy,
) -> Result<(EvidencePreview, crate::human_requests::Source)> {
    if actor.kind != ChatActorKind::User
        || maintainer.kind != ChatActorKind::User
        || maintenance.tenant_id() != config.maintenance_tenant
        || (channel != config.maintenance_channel && channel != config.security_channel)
    {
        return Err(Error::NotFound);
    }
    product_feedback::open(source)?;
    let db = source.open_database()?;
    let source_channel:String=db.query_row("SELECT source_channel FROM pf_correlation WHERE receipt=?1 AND maintenance_tenant=?2 AND maintenance_channel=?3 AND thread=?4 AND config_revision=?5",params![receipt,config.maintenance_tenant,channel,thread,config.target.revision],|r|r.get(0)).optional()?.ok_or(Error::NotFound)?;
    if !maintenance.members(actor, channel)?.iter().any(|m| {
        m.kind == ChatActorKind::User
            && m.actor_id == actor.actor_id
            && m.owner_principal_id == actor.owner_principal_id
            && m.membership_instance == actor.membership_instance
            && matches!(m.role.as_str(), "owner" | "reviewer")
    }) || !policy.reviewer_current(
        &config.maintenance_tenant,
        channel,
        &actor.actor_id,
        &actor.membership_instance,
    ) {
        return Err(Error::NotFound);
    }
    let ledger = Ledger::open(source)?;
    let payload = ledger.review_payload(&source_channel, receipt)?;
    ledger.get(policy, &payload.actor, &source_channel, receipt)?;
    if payload.target != config.target
        || !policy.binding_current(source.id().as_str(), &source_channel, config)
        || (channel == config.security_channel
            && !policy.security_binding_current(source.id().as_str(), &source_channel, config))
    {
        return Err(Error::NotFound);
    }
    let task = maintenance.task(maintainer, channel, thread)?;
    if task.state != "completed" || task.review_policy != "required" {
        return Err(Error::Conflict);
    }
    let hr = maintenance.human_request(actor, channel, request_id)?;
    if hr.thread_id != thread
        || hr.source_kind != "product_feedback_evidence"
        || hr.spec.kind != "approval"
        || hr.spec.eligible != "reviewers"
        || hr.spec.options.len() != 2
        || !hr.spec.options.iter().any(|o| o.id == "approve")
        || !hr.spec.options.iter().any(|o| o.id == "reject")
        || hr.spec.expires_at.is_some_and(|t| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(true, |n| t <= n.as_secs() as i64)
        })
    {
        return Err(Error::NotFound);
    }
    let kind = if hr
        .spec
        .question
        .starts_with("Approve product feedback release evidence: ")
    {
        EvidenceKind::Release
    } else if hr
        .spec
        .question
        .starts_with("Approve product feedback verification evidence: ")
    {
        EvidenceKind::Verification
    } else {
        return Err(Error::NotFound);
    };
    let release:Option<String>=db.query_row("SELECT artifact FROM pf_evidence WHERE receipt=?1 AND thread=?2 AND kind='release' AND task_revision=?3",params![receipt,thread,task.revision],|r|r.get(0)).optional()?;
    if kind == EvidenceKind::Verification && release.is_none() {
        return Err(Error::Conflict);
    }
    let artifact = config
        .evidence_files
        .artifact(kind)
        .ok_or(Error::NotFound)?;
    let (version, commit, result, release_ref) = config
        .evidence_files
        .preview_fields(kind, &artifact, &task, release.as_deref())
        .ok_or(Error::NotFound)?;
    let expected = product_feedback::evidence_source(
        thread,
        task.revision,
        kind,
        &artifact,
        release.as_deref(),
    );
    if hr.source_id != expected.id
        || hr.source_hash != expected.hash
        || hr.source_revision != expected.revision
        || hr.spec.question
            != format!(
                "Approve product feedback {} evidence: {}",
                kind.label(),
                artifact
            )
    {
        return Err(Error::NotFound);
    }
    let (initiator_principal_id, initiator_membership_id) = maintenance
        .human_request_initiator(actor, channel, request_id)?
        .ok_or(Error::NotFound)?;
    Ok((
        EvidencePreview {
            kind: kind.label().into(),
            release_version: version,
            commit_sha: commit,
            task_revision: task.revision,
            task_result_digest: result,
            release_reference: if release_ref == "none" {
                None
            } else {
                Some(release_ref)
            },
            artifact_hash: artifact,
            source_hash: expected.hash.clone(),
            source_revision: expected.revision.clone(),
            initiator_principal_id,
            initiator_membership_id,
        },
        expected,
    ))
}
pub fn preview_evidence(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    actor: &ChatActor,
    channel: &str,
    thread: &str,
    request_id: &str,
    policy: &impl Policy,
) -> Result<EvidencePreview> {
    review_context(
        source,
        receipt,
        config,
        maintenance,
        maintainer,
        actor,
        channel,
        thread,
        request_id,
        policy,
    )
    .map(|(preview, _)| preview)
}
/// Caller explicitly confirms the payload obtained by preview; successful view
/// returns the full payload again. Both this and effect-time consumers re-read it.
pub fn confirm_evidence_view(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    actor: &ChatActor,
    channel: &str,
    thread: &str,
    request_id: &str,
    source_hash: &str,
    source_revision: &str,
    policy: &impl Policy,
) -> Result<EvidencePreview> {
    let (preview, reference) = review_context(
        source,
        receipt,
        config,
        maintenance,
        maintainer,
        actor,
        channel,
        thread,
        request_id,
        policy,
    )?;
    if reference.hash != source_hash || reference.revision != source_revision {
        return Err(Error::Conflict);
    }
    maintenance.human_record_evidence_view(actor, channel, request_id, &reference)?;
    Ok(preview)
}
pub fn decide_evidence(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    actor: &ChatActor,
    channel: &str,
    thread: &str,
    request_id: &str,
    revision: i64,
    key: &str,
    answer: &crate::human_requests::Answer,
    source_hash: &str,
    source_revision: &str,
    policy: &impl Policy,
) -> Result<crate::human_requests::Decision> {
    let (_, reference) = review_context(
        source,
        receipt,
        config,
        maintenance,
        maintainer,
        actor,
        channel,
        thread,
        request_id,
        policy,
    )?;
    if reference.hash != source_hash || reference.revision != source_revision {
        return Err(Error::Conflict);
    }
    maintenance.human_decide_evidence(
        actor, channel, request_id, revision, key, answer, &reference,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    #[test]
    fn caller_scoped_key_and_canonical_source_replay_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = TenantCatalog::initialize(&dir.path().join("catalog")).unwrap();
        let runtime = catalog
            .bootstrap(&TenantId::parse("maintenance").unwrap())
            .unwrap();
        let store = runtime.initialize_collaboration().unwrap();
        let actor = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "human".into(),
            owner_principal_id: "human".into(),
            membership_instance: "m1".into(),
            session_ref: None,
        };
        let channel = store
            .create_channel(&actor, "channel", "Maintenance")
            .unwrap()
            .channel_id;
        let thread = store
            .create_thread(&actor, "thread", &channel, "Review")
            .unwrap()
            .thread_id;
        let spec = Spec {
            kind: "approval".into(),
            question: "Approve evidence".into(),
            options: vec![OptionItem {
                id: "approve".into(),
                label: "Approve".into(),
            }],
            eligible: "reviewers".into(),
            expires_at: None,
        };
        let source = product_feedback::evidence_source(
            &thread,
            7,
            EvidenceKind::Release,
            "sha256:artifact",
            None,
        );
        let key = caller_key(&actor, "client-key");
        let first = store
            .create_human_request_for_initiator(
                &actor, &channel, &thread, &key, &spec, &source, &actor,
            )
            .unwrap();
        assert_eq!(
            store
                .create_human_request_for_initiator(
                    &actor, &channel, &thread, &key, &spec, &source, &actor
                )
                .unwrap()
                .id,
            first.id
        );
        let changed = product_feedback::evidence_source(
            &thread,
            8,
            EvidenceKind::Release,
            "sha256:other",
            None,
        );
        assert!(matches!(
            store.create_human_request_for_initiator(
                &actor, &channel, &thread, &key, &spec, &changed, &actor
            ),
            Err(Error::Conflict)
        ));
        let mut other = actor.clone();
        other.membership_instance = "m2".into();
        assert_ne!(
            caller_key(&actor, "client-key"),
            caller_key(&other, "client-key")
        );
        let replay = product_feedback::evidence_source(
            &thread,
            7,
            EvidenceKind::Release,
            "sha256:artifact",
            Some("sha256:artifact"),
        );
        assert_eq!(source.hash, replay.hash);
        let first_release = product_feedback::evidence_source(
            &thread,
            7,
            EvidenceKind::Verification,
            "sha256:verification",
            Some("sha256:release-a"),
        );
        let changed_release = product_feedback::evidence_source(
            &thread,
            7,
            EvidenceKind::Verification,
            "sha256:verification",
            Some("sha256:release-b"),
        );
        assert_ne!(first_release.hash, changed_release.hash);
    }
    #[test]
    fn persisted_release_receipt_can_be_revalidated_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let files = product_feedback::FixedEvidenceFiles {
            release_receipt: dir.path().join("release"),
            verification_receipt: dir.path().join("verification"),
        };
        let task = crate::collaboration::Task {
            thread_id: "thread".into(),
            channel_id: "channel".into(),
            objective: "fix".into(),
            state: "completed".into(),
            revision: 7,
            result: Some("fixed".into()),
            review_policy: "required".into(),
            cancel_status: None,
            author: None, created_at: None, updated_at: None, attempts: vec![], reviews: vec![],
        };
        let content = format!(
            "kind=release\ntask_revision={}\ntask_result_sha256={}\noutcome=passed\nrelease_receipt=none\nrelease_version=1.0\ncommit_sha=0123456789012345678901234567890123456789\n",
            task.revision,
            task.result_digest().unwrap()
        );
        std::fs::write(&files.release_receipt, content).unwrap();
        let artifact = files.artifact(EvidenceKind::Release).unwrap();
        assert!(files.verify(EvidenceKind::Release, &artifact, &task, None));
        assert!(files.verify(EvidenceKind::Release, &artifact, &task, Some(&artifact)));
        assert!(!files.verify(
            EvidenceKind::Release,
            &artifact,
            &task,
            Some("sha256:different")
        ));
        std::fs::write(&files.release_receipt, "changed").unwrap();
        assert!(!files.verify(EvidenceKind::Release, &artifact, &task, Some(&artifact)));
    }
}
