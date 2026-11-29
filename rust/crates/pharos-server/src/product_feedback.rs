//! Private correlation between an authorized source receipt and a canonical
//! maintenance task. This module does not publish issues or own task state.
use crate::{
    Error, Result, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind, CollaborationStore},
    feedback::{Actor, Authority, Ledger, SecurityClass, Target},
    human_requests::{Source, Spec},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "CREATE TABLE pf_meta(version INTEGER NOT NULL, tenant TEXT NOT NULL); CREATE TABLE pf_correlation(receipt TEXT PRIMARY KEY, source_channel TEXT NOT NULL, payload_hash BLOB NOT NULL, config_revision TEXT NOT NULL, maintenance_tenant TEXT NOT NULL, maintenance_channel TEXT NOT NULL, correlation TEXT NOT NULL UNIQUE, thread TEXT, created INTEGER NOT NULL, cost INTEGER NOT NULL); CREATE TABLE pf_evidence(receipt TEXT NOT NULL, thread TEXT NOT NULL, kind TEXT NOT NULL, task_revision INTEGER NOT NULL, artifact TEXT NOT NULL, approval TEXT NOT NULL, PRIMARY KEY(receipt,thread,kind)); CREATE TABLE pf_returns(receipt TEXT NOT NULL, attempt TEXT NOT NULL, status TEXT NOT NULL, task_revision INTEGER NOT NULL, state TEXT NOT NULL, PRIMARY KEY(receipt,attempt,status,task_revision)); CREATE TABLE pf_attempt(receipt TEXT NOT NULL, delivery TEXT NOT NULL, parent_thread TEXT NOT NULL, thread TEXT, created INTEGER NOT NULL, cost INTEGER NOT NULL, PRIMARY KEY(receipt,delivery), UNIQUE(receipt,parent_thread)); CREATE TABLE pf_decision_retry(receipt TEXT NOT NULL, thread TEXT NOT NULL, kind TEXT NOT NULL, request_id TEXT NOT NULL, source_hash TEXT NOT NULL, source_revision TEXT NOT NULL, sequence INTEGER NOT NULL, PRIMARY KEY(receipt,kind,request_id));";

/// Operator configuration, never supplied by a model or source tenant.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub maintenance_tenant: String,
    pub maintenance_channel: String,
    /// Operator-configured restricted channel for private security work.
    pub security_channel: String,
    pub target: Target,
    pub max_per_day: u32,
    /// Maximum total approved payload bytes admitted in the rolling day.
    pub max_bytes_per_day: u64,
    pub evidence_files: FixedEvidenceFiles,
}

/// Result deliberately contains no maintenance-channel or source-tenant data.
#[derive(PartialEq, Eq)]
pub struct PrivateReceipt {
    pub status: &'static str,
    attempt: String,
    revision: i64,
}

type SchemaRow = (String, String, String, Option<String>);
fn schemas(db: &Connection) -> Result<Vec<SchemaRow>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='pf_' OR substr(tbl_name,1,3)='pf_' ORDER BY type,name")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
fn validate(db: &Connection, tenant: &str) -> Result<()> {
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(SCHEMA)?;
    if schemas(db)? != schemas(&expected)? {
        return Err(Error::UnsupportedDatabase);
    }
    let mut q = db.prepare("SELECT version,tenant FROM pf_meta")?;
    let rows = q
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows != [(1, tenant.to_owned())] {
        return Err(Error::UnsupportedDatabase);
    }
    Ok(())
}
fn initialize_inner(source: &TenantRuntime, checkpoint: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut db = source.open_database()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if schemas(&tx)?.is_empty() {
        tx.execute_batch(SCHEMA)?;
        tx.execute("INSERT INTO pf_meta VALUES(1,?1)", [source.id().as_str()])?;
        checkpoint()?;
    }
    validate(&tx, source.id().as_str())?;
    tx.commit()?;
    Ok(())
}
/// Explicit provisioning, atomic even if interrupted. Existing complete stores
/// are opened after strict validation; partial or foreign stores are rejected.
pub fn initialize(source: &TenantRuntime) -> Result<()> {
    initialize_inner(source, || Ok(()))
}
/// Validate the entire product-feedback namespace and exact tenant binding.
pub fn open(source: &TenantRuntime) -> Result<()> {
    validate(&source.open_database()?, source.id().as_str())
}
#[cfg(test)]
pub fn initialize_interrupted(source: &TenantRuntime) -> Result<()> {
    initialize_inner(source, || Err(Error::Conflict))
}

/// The host supplies this check from the current identity and review policy.
/// A past decision alone never grants a revoked reviewer ongoing authority.
pub trait Policy: Authority {
    fn reviewer_current(
        &self,
        tenant: &str,
        channel: &str,
        principal: &str,
        membership: &str,
    ) -> bool;
    fn binding_current(&self, source_tenant: &str, source_channel: &str, config: &Config) -> bool;
    fn security_binding_current(
        &self,
        source_tenant: &str,
        source_channel: &str,
        config: &Config,
    ) -> bool;
    fn return_agent_current(
        &self,
        source_tenant: &str,
        source_channel: &str,
        agent: &ChatActor,
    ) -> bool;
}

fn source_chat(actor: &Actor) -> Result<ChatActor> {
    let kind = match actor.kind.as_str() {
        "user" => ChatActorKind::User,
        "agent" => ChatActorKind::Agent,
        _ => return Err(Error::NotFound),
    };
    Ok(ChatActor {
        kind,
        actor_id: actor.id.clone(),
        owner_principal_id: actor.owner.clone(),
        membership_instance: actor.membership.clone(),
        session_ref: None,
    })
}

fn approval(
    source: &TenantRuntime,
    ledger: &Ledger,
    policy: &impl Policy,
    actor: &Actor,
    channel: &str,
    receipt: &str,
    request: &str,
    payload: &crate::feedback::ReviewPayload,
) -> Result<()> {
    let chat = source_chat(actor)?;
    let review_thread = payload.review_thread.as_deref().ok_or(Error::NotFound)?;
    if !policy.allowed(source.id().as_str(), actor, channel, Some(review_thread)) {
        return Err(Error::NotFound);
    }
    let source_ref = Source {
        kind: "feedback".into(),
        id: receipt.into(),
        revision: payload.target.revision.clone(),
        hash: hex::encode(&payload.payload_hash),
    };
    let collaboration = source.collaboration()?;
    let expected_key = format!(
        "feedback-review-{}-{}",
        receipt,
        hex::encode(&payload.payload_hash)
    );
    let canonical = collaboration
        .human_request_by_key(&chat, channel, &expected_key, &source_ref)?
        .ok_or(Error::NotFound)?;
    if canonical.id != request {
        return Err(Error::NotFound);
    }
    let hr = collaboration.human_request(&chat, channel, request)?;
    if hr.spec.expires_at.is_some_and(|t| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(true, |n| t <= n.as_secs() as i64)
    }) {
        return Err(Error::NotFound);
    }
    if hr.thread_id != review_thread
        || hr.state != "answered"
        || hr.spec.kind != "approval"
        || hr.spec.eligible != "reviewers"
        || hr.spec.question
            != "Review the complete feedback and publication target before deciding."
    {
        return Err(Error::NotFound);
    }
    let decision = source
        .human_source_decision(&chat, channel, request, &source_ref)?
        .ok_or(Error::NotFound)?;
    if decision.answer.option_id.as_deref() != Some("approve")
        || decision.revision.checked_add(1) != Some(hr.revision)
    {
        return Err(Error::NotFound);
    }
    let (principal, membership) = source
        .human_decision_responder(&chat, channel, request, &source_ref)?
        .ok_or(Error::NotFound)?;
    if !policy.reviewer_current(source.id().as_str(), channel, &principal, &membership)
        || !ledger.review_viewed(
            receipt,
            request,
            &principal,
            &membership,
            &payload.payload_hash,
        )?
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

fn verified_issue(
    ledger: &Ledger,
    channel: &str,
    receipt: &str,
    config: &Config,
    issue: Option<u64>,
) -> Result<()> {
    let matched = ledger
        .verified_issue_events(channel, receipt, 100)?
        .into_iter()
        .any(|e| {
            e.kind == "issue"
                && Some(e.issue_number) == issue
                && e.receipt == receipt
                && e.repository_id == config.target.repository_id
                && e.repository_owner == config.target.owner
                && e.repository_name == config.target.repo
                && e.config_revision == config.target.revision
                && e.event_hash.len() == 32
        });
    if matched {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

/// Call only from the trusted host adapter with trusted classification. Public
/// fields require the source-bound HumanRequest approval; security stays local.
/// Repeated calls recover a crash between reservation, thread and task creation.
pub fn intake(
    source: &TenantRuntime,
    ledger: &Ledger,
    authority: &impl Policy,
    source_actor: &Actor,
    source_channel: &str,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    approval_request: Option<&str>,
) -> Result<()> {
    open(source)?;
    if ledger.tenant_id() != source.id().as_str()
        || config.max_per_day == 0
        || config.max_bytes_per_day == 0
        || config.maintenance_tenant != maintenance.tenant_id()
        || config.maintenance_tenant == source.id().as_str()
        || config.maintenance_channel.is_empty()
        || !authority.binding_current(source.id().as_str(), source_channel, config)
    {
        return Err(Error::NotFound);
    }
    let original = ledger.get(authority, source_actor, source_channel, receipt)?;
    // Public issue/webhook authorization is checked after classification.
    let payload = ledger.review_payload(source_channel, receipt)?;
    if payload.actor != *source_actor || payload.target != config.target {
        return Err(Error::Conflict);
    }
    match payload.security_class {
        SecurityClass::PrivateSecurity => {
            let review_thread = payload.review_thread.as_deref().ok_or(Error::NotFound)?;
            if !authority.allowed(
                source.id().as_str(),
                source_actor,
                source_channel,
                Some(review_thread),
            ) {
                return Err(Error::NotFound);
            }
            let actor = source_chat(source_actor)?;
            let spec = Spec {
                kind: "clarification".into(),
                question: "Private security feedback requires human review in this tenant.".into(),
                options: vec![],
                eligible: "reviewers".into(),
                expires_at: None,
            };
            let source_ref = Source {
                kind: "product_security".into(),
                id: receipt.into(),
                revision: payload.target.revision.clone(),
                hash: hex::encode(&payload.payload_hash),
            };
            if config.security_channel.is_empty()
                || config.security_channel == config.maintenance_channel
                || !authority.security_binding_current(source.id().as_str(), source_channel, config)
            {
                return Err(Error::NotFound);
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Conflict)?
                .as_secs() as i64;
            let cost = payload
                .title
                .len()
                .checked_add(payload.body.len())
                .ok_or(Error::Conflict)?;
            if cost > 16_640 || cost as u64 > config.max_bytes_per_day {
                return Err(Error::Conflict);
            }
            let mut db = source.open_database()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let old: Option<(String,Vec<u8>,String,String,String,String)> = tx.query_row(
                "SELECT source_channel,payload_hash,config_revision,maintenance_tenant,maintenance_channel,correlation FROM pf_correlation WHERE receipt=?1",[receipt],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
            let key = if let Some((ch, hash, revision, tenant, security_channel, key)) = old {
                if ch != source_channel
                    || hash != payload.payload_hash
                    || revision != config.target.revision
                    || tenant != config.maintenance_tenant
                    || security_channel != config.security_channel
                {
                    return Err(Error::Conflict);
                }
                key
            } else {
                let (count, used): (i64, i64) = tx.query_row(
                    "SELECT count(*),coalesce(sum(cost),0) FROM (SELECT created,cost FROM pf_correlation UNION ALL SELECT created,cost FROM pf_attempt) WHERE created > ?1",
                    [now.saturating_sub(86400)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if count >= i64::from(config.max_per_day)
                    || u64::try_from(used)
                        .map_err(|_| Error::Conflict)?
                        .saturating_add(cost as u64)
                        > config.max_bytes_per_day
                {
                    return Err(Error::Conflict);
                }
                let key = format!(
                    "{:x}",
                    Sha256::digest(format!("{}\0{}", source.id().as_str(), receipt).as_bytes())
                );
                tx.execute(
                    "INSERT INTO pf_correlation VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9)",
                    params![
                        receipt,
                        source_channel,
                        payload.payload_hash,
                        config.target.revision,
                        config.maintenance_tenant,
                        config.security_channel,
                        key,
                        now,
                        cost as i64
                    ],
                )?;
                key
            };
            tx.commit()?;
            ledger.get(authority, source_actor, source_channel, receipt)?;
            if !authority.allowed(
                source.id().as_str(),
                source_actor,
                source_channel,
                Some(review_thread),
            ) {
                return Err(Error::NotFound);
            }
            source.create_human_request(
                &actor,
                source_channel,
                review_thread,
                &format!("product-security-{receipt}"),
                &spec,
                &source_ref,
            )?;
            ledger.get(authority, source_actor, source_channel, receipt)?;
            if !authority.security_binding_current(source.id().as_str(), source_channel, config) {
                return Err(Error::NotFound);
            }
            let thread = maintenance.create_thread(
                maintainer,
                &format!("pf-security-thread-{key}"),
                &config.security_channel,
                "Private security feedback",
            )?;
            ledger.get(authority, source_actor, source_channel, receipt)?;
            if !authority.security_binding_current(source.id().as_str(), source_channel, config) {
                return Err(Error::NotFound);
            }
            maintenance.create_task(
                maintainer,
                &format!("pf-security-task-{key}"),
                &config.security_channel,
                &thread.thread_id,
                "Review the private feedback via the authorized source workflow.",
                "required",
            )?;
            if db.execute("UPDATE pf_correlation SET thread=?2 WHERE receipt=?1 AND (thread IS NULL OR thread=?2)",params![receipt,thread.thread_id])? != 1 { return Err(Error::Conflict); }
            return Ok(());
        }
        SecurityClass::PublicFeedback
            if original.state != "published" || original.issue_number.is_none() =>
        {
            return Err(Error::Conflict);
        }
        SecurityClass::PublicFeedback => {
            let approval_request = approval_request.ok_or(Error::NotFound)?;
            verified_issue(
                ledger,
                source_channel,
                receipt,
                config,
                original.issue_number,
            )?;
            approval(
                source,
                ledger,
                authority,
                source_actor,
                source_channel,
                receipt,
                approval_request,
                &payload,
            )?;
        }
    }
    let cost = payload
        .title
        .len()
        .checked_add(payload.body.len())
        .ok_or(Error::Conflict)?;
    if cost > 16_640 || u64::try_from(cost).map_err(|_| Error::Conflict)? > config.max_bytes_per_day
    {
        return Err(Error::Conflict);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Conflict)?
        .as_secs() as i64;
    let mut db = source.open_database()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous: Option<(String,Vec<u8>,String,String,String,String)> = tx.query_row(
        "SELECT source_channel,payload_hash,config_revision,maintenance_tenant,maintenance_channel,correlation FROM pf_correlation WHERE receipt=?1",
        [receipt], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
    let correlation = if let Some((channel, hash, revision, tenant, maintenance_channel, key)) =
        previous
    {
        if channel != source_channel
            || hash != payload.payload_hash
            || revision != config.target.revision
            || tenant != config.maintenance_tenant
            || maintenance_channel != config.maintenance_channel
        {
            return Err(Error::Conflict);
        }
        key
    } else {
        let count: i64 = tx.query_row(
                "SELECT count(*) FROM (SELECT created,cost FROM pf_correlation UNION ALL SELECT created,cost FROM pf_attempt) WHERE created > ?1",
                [now.saturating_sub(86400)],
                |r| r.get(0),
            )?;
        let used: i64 = tx.query_row(
                "SELECT coalesce(sum(cost),0) FROM (SELECT created,cost FROM pf_correlation UNION ALL SELECT created,cost FROM pf_attempt) WHERE created > ?1",
                [now.saturating_sub(86400)],
                |r| r.get(0),
            )?;
        if count >= i64::from(config.max_per_day)
            || u64::try_from(used)
                .map_err(|_| Error::Conflict)?
                .saturating_add(cost as u64)
                > config.max_bytes_per_day
        {
            return Err(Error::Conflict);
        }
        let key = format!(
            "{:x}",
            Sha256::digest(format!("{}\0{}", source.id().as_str(), receipt).as_bytes())
        );
        tx.execute(
            "INSERT INTO pf_correlation VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9)",
            params![
                receipt,
                source_channel,
                payload.payload_hash,
                config.target.revision,
                config.maintenance_tenant,
                config.maintenance_channel,
                key,
                now,
                cost as i64
            ],
        )?;
        key
    };
    tx.commit()?;
    // Recheck current source access and operator binding before the cross-tenant effect.
    if !authority.binding_current(source.id().as_str(), source_channel, config) {
        return Err(Error::NotFound);
    }
    ledger.get(authority, source_actor, source_channel, receipt)?;
    if payload.security_class == SecurityClass::PublicFeedback {
        let approval_request = approval_request.ok_or(Error::NotFound)?;
        verified_issue(
            ledger,
            source_channel,
            receipt,
            config,
            original.issue_number,
        )?;
        approval(
            source,
            ledger,
            authority,
            source_actor,
            source_channel,
            receipt,
            approval_request,
            &payload,
        )?;
    }
    let thread = maintenance.create_thread(
        maintainer,
        &format!("pf-thread-{correlation}"),
        &config.maintenance_channel,
        &payload.title,
    )?;
    if !authority.binding_current(source.id().as_str(), source_channel, config) {
        return Err(Error::NotFound);
    }
    ledger.get(authority, source_actor, source_channel, receipt)?;
    if payload.security_class == SecurityClass::PublicFeedback {
        let approval_request = approval_request.ok_or(Error::NotFound)?;
        verified_issue(
            ledger,
            source_channel,
            receipt,
            config,
            original.issue_number,
        )?;
        approval(
            source,
            ledger,
            authority,
            source_actor,
            source_channel,
            receipt,
            approval_request,
            &payload,
        )?;
    }
    maintenance.create_task(
        maintainer,
        &format!("pf-task-{correlation}"),
        &config.maintenance_channel,
        &thread.thread_id,
        &payload.body,
        "required",
    )?;
    if db.execute(
        "UPDATE pf_correlation SET thread=?2 WHERE receipt=?1 AND (thread IS NULL OR thread=?2)",
        params![receipt, thread.thread_id],
    )? != 1
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// Source receipt lookup is always authorized against the source ledger first.
/// A task's completion means fix-ready only; release and verification require
/// separate evidence and are intentionally not inferred from task completion.
pub fn receipt(
    source: &TenantRuntime,
    ledger: &Ledger,
    authority: &impl Policy,
    source_actor: &Actor,
    source_channel: &str,
    id: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
) -> Result<PrivateReceipt> {
    open(source)?;
    if ledger.tenant_id() != source.id().as_str() {
        return Err(Error::NotFound);
    }
    ledger.get(authority, source_actor, source_channel, id)?;
    if maintenance.tenant_id() != config.maintenance_tenant
        || !authority.binding_current(source.id().as_str(), source_channel, config)
        || ledger.review_payload(source_channel, id)?.target != config.target
    {
        return Err(Error::NotFound);
    }
    let db = source.open_database()?;
    let row: Option<(String,Option<String>)> = db.query_row("SELECT maintenance_channel,thread FROM pf_correlation WHERE receipt=?1 AND source_channel=?2 AND maintenance_tenant=?3 AND maintenance_channel IN (?4,?5) AND config_revision=?6",params![id,source_channel,config.maintenance_tenant,config.maintenance_channel,config.security_channel,config.target.revision],|r| Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((channel, Some(thread))) = row else {
        return Ok(PrivateReceipt {
            status: "reported",
            attempt: "unassigned".into(),
            revision: 0,
        });
    };
    if channel == config.security_channel
        && !authority.security_binding_current(source.id().as_str(), source_channel, config)
    {
        return Err(Error::NotFound);
    }
    let task = maintenance.task(maintainer, &channel, &thread)?;
    let status = match task.state.as_str() {
        "ready" | "queued" => "triaged",
        "running" => "working",
        "awaiting_review" | "uncertain" | "failed" | "cancelled" => "needs_human",
        "completed" if task.review_policy == "required" => "fix_ready",
        _ => return Err(Error::Conflict),
    };
    let status = if status == "fix_ready" {
        let verified: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pf_evidence WHERE receipt=?1 AND thread=?3 AND kind='verification' AND task_revision=?2)",params![id,task.revision,thread],|r|r.get(0))?;
        let released: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pf_evidence WHERE receipt=?1 AND thread=?3 AND kind='release' AND task_revision=?2)",params![id,task.revision,thread],|r|r.get(0))?;
        if verified && released {
            "verified"
        } else if released {
            "released"
        } else {
            status
        }
    } else {
        status
    };
    Ok(PrivateReceipt {
        status,
        attempt: thread,
        revision: task.revision,
    })
}

/// A release or verification is accepted only from an approved canonical
/// maintenance HumanRequest whose immutable source binds the task revision and
/// exact artifact. The release artifact is e.g. a version plus commit digest;
/// verification is a separate evidence reference, not a PR/issue state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceKind {
    Release,
    Verification,
}
impl EvidenceKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Verification => "verification",
        }
    }
}

pub(crate) fn evidence_source(
    thread: &str,
    revision: i64,
    kind: EvidenceKind,
    artifact: &str,
    release: Option<&str>,
) -> Source {
    let release = if kind == EvidenceKind::Release {
        None
    } else {
        release
    };
    let binding = format!(
        "{}\0{}\0{}\0{}\0{}",
        thread,
        revision,
        kind.label(),
        artifact,
        release.unwrap_or("")
    );
    Source {
        kind: "product_feedback_evidence".into(),
        id: thread.into(),
        revision: revision.to_string(),
        hash: format!("{:x}", Sha256::digest(binding.as_bytes())),
    }
}

pub fn record_evidence(
    source: &TenantRuntime,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    policy: &impl Policy,
    kind: EvidenceKind,
    artifact: &str,
    request_id: &str,
) -> Result<()> {
    open(source)?;
    if maintenance.tenant_id() != config.maintenance_tenant
        || maintainer.kind != ChatActorKind::User
        || artifact.trim().is_empty()
        || artifact.len() > 512
        || artifact.chars().any(char::is_control)
    {
        return Err(Error::NotFound);
    }
    let mut db = source.open_database()?;
    let (source_channel,channel,thread): (String,String,String) = db.query_row("SELECT source_channel,maintenance_channel,thread FROM pf_correlation WHERE receipt=?1 AND maintenance_tenant=?2 AND maintenance_channel IN (?3,?4) AND config_revision=?5",params![receipt,config.maintenance_tenant,config.maintenance_channel,config.security_channel,config.target.revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or(Error::NotFound)?;
    let ledger = Ledger::open(source)?;
    let source_payload = ledger.review_payload(&source_channel, receipt)?;
    ledger.get(policy, &source_payload.actor, &source_channel, receipt)?;
    if source_payload.target != config.target {
        return Err(Error::NotFound);
    }
    if !policy.binding_current(source.id().as_str(), &source_channel, config)
        || (channel == config.security_channel
            && !policy.security_binding_current(source.id().as_str(), &source_channel, config))
    {
        return Err(Error::NotFound);
    }
    let task = maintenance.task(maintainer, &channel, &thread)?;
    if task.state != "completed" || task.review_policy != "required" {
        return Err(Error::Conflict);
    }
    // A previously persisted effect may resume its ACK, including legacy v3
    // decisions. It cannot authorize a different artifact or new effect.
    let prior:Option<(i64,String,String)>=db.query_row("SELECT task_revision,artifact,approval FROM pf_evidence WHERE receipt=?1 AND thread=?2 AND kind=?3",params![receipt,thread,kind.label()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    if let Some((revision, old_artifact, approval)) = prior {
        return if revision == task.revision && old_artifact == artifact && approval == request_id {
            Ok(())
        } else {
            Err(Error::Conflict)
        };
    }
    let release: Option<String> = db.query_row("SELECT artifact FROM pf_evidence WHERE receipt=?1 AND thread=?3 AND kind='release' AND task_revision=?2",params![receipt,task.revision,thread],|r|r.get(0)).optional()?;
    if kind == EvidenceKind::Verification && release.is_none() {
        return Err(Error::Conflict);
    }
    if !config
        .evidence_files
        .verify(kind, artifact, &task, release.as_deref())
    {
        return Err(Error::NotFound);
    }
    let source_ref = evidence_source(&thread, task.revision, kind, artifact, release.as_deref());
    if !maintenance.human_evidence_decision_authorized(
        maintainer,
        &channel,
        request_id,
        &source_ref,
    )? {
        return Err(Error::NotFound);
    }
    let hr = maintenance.human_request(maintainer, &channel, request_id)?;
    let expected_question = format!(
        "Approve product feedback {} evidence: {}",
        kind.label(),
        artifact
    );
    if hr.spec.expires_at.is_some_and(|t| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(true, |n| t <= n.as_secs() as i64)
    }) {
        return Err(Error::NotFound);
    }
    if hr.thread_id != thread
        || hr.state != "answered"
        || hr.spec.kind != "approval"
        || hr.spec.eligible != "reviewers"
        || hr.spec.question != expected_question
    {
        return Err(Error::NotFound);
    }
    let decision = maintenance
        .human_source_decision(maintainer, &channel, request_id, &source_ref)?
        .ok_or(Error::NotFound)?;
    let (principal, membership) = maintenance
        .human_decision_responder(maintainer, &channel, request_id, &source_ref)?
        .ok_or(Error::NotFound)?;
    if decision.answer.option_id.as_deref() != Some("approve")
        || decision.revision.checked_add(1) != Some(hr.revision)
        || !policy.reviewer_current(
            &config.maintenance_tenant,
            &channel,
            &principal,
            &membership,
        )
    {
        return Err(Error::NotFound);
    }
    ledger.get(policy, &source_payload.actor, &source_channel, receipt)?;
    if !policy.binding_current(source.id().as_str(), &source_channel, config)
        || !policy.reviewer_current(
            &config.maintenance_tenant,
            &channel,
            &principal,
            &membership,
        )
        || !config
            .evidence_files
            .verify(kind, artifact, &task, release.as_deref())
    {
        return Err(Error::NotFound);
    }
    if !maintenance.human_evidence_decision_authorized(
        maintainer,
        &channel,
        request_id,
        &source_ref,
    )? {
        return Err(Error::NotFound);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let prior: Option<(i64, String, String)> = tx
        .query_row(
            "SELECT task_revision,artifact,approval FROM pf_evidence WHERE receipt=?1 AND kind=?2 AND thread=?3",
            params![receipt, kind.label(),thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((revision, old_artifact, approval)) = prior {
        if revision != task.revision || old_artifact != artifact || approval != request_id {
            return Err(Error::Conflict);
        }
    } else {
        tx.execute(
            "INSERT INTO pf_evidence VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                receipt,
                thread,
                kind.label(),
                task.revision,
                artifact,
                request_id
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Snapshot a canonical status into a private per-receipt return outbox.
/// A caller periodically invokes this after canonical events; it is idempotent.
pub fn enqueue_return(
    source: &TenantRuntime,
    ledger: &Ledger,
    authority: &impl Policy,
    actor: &Actor,
    channel: &str,
    id: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
) -> Result<()> {
    open(source)?;
    let current = self::receipt(
        source,
        ledger,
        authority,
        actor,
        channel,
        id,
        config,
        maintenance,
        maintainer,
    )?;
    let payload = ledger.review_payload(channel, id)?;
    if payload.actor != *actor {
        return Err(Error::NotFound);
    }
    if payload.return_to_thread && payload.source_thread.is_some() {
        let db = source.open_database()?;
        db.execute(
            "INSERT OR IGNORE INTO pf_returns VALUES(?1,?2,?3,?4,'pending')",
            params![id, current.attempt, current.status, current.revision],
        )?;
    }
    Ok(())
}

/// Recheck original consent, actor and configured source agent on each retry.
/// The shared chat operation key makes a crash after send replay safely.
pub fn deliver_return(
    source: &TenantRuntime,
    ledger: &Ledger,
    authority: &impl Policy,
    actor: &Actor,
    channel: &str,
    id: &str,
    config: &Config,
    return_agent: &ChatActor,
    limit: u32,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<usize> {
    open(source)?;
    if !(1..=100).contains(&limit) {
        return Err(Error::InvalidPath);
    }
    if ledger.tenant_id() != source.id().as_str() {
        return Err(Error::NotFound);
    }
    if return_agent.kind != ChatActorKind::Agent
        || !authority.binding_current(source.id().as_str(), channel, config)
        || !authority.return_agent_current(source.id().as_str(), channel, return_agent)
    {
        return Err(Error::NotFound);
    }
    ledger.get(authority, actor, channel, id)?;
    let payload = ledger.review_payload(channel, id)?;
    let thread = payload.source_thread.as_deref().ok_or(Error::NotFound)?;
    if !payload.return_to_thread || payload.actor != *actor || payload.target != config.target {
        return Err(Error::NotFound);
    }
    let db = source.open_database()?;
    let pending: Vec<(String, String, i64)> = {
        let mut q = db.prepare(
            "SELECT attempt,status,task_revision FROM pf_returns WHERE receipt=?1 AND state='pending' ORDER BY rowid LIMIT ?2",
        )?;
        let rows = q
            .query_map(params![id, limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let mut count = 0;
    for (attempt, status, revision) in pending {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        ledger.get(authority, actor, channel, id)?;
        if !authority.binding_current(source.id().as_str(), channel, config)
            || !authority.return_agent_current(source.id().as_str(), channel, return_agent)
        {
            return Err(Error::NotFound);
        }
        if !authority.allowed(source.id().as_str(), actor, channel, Some(thread)) {
            return Err(Error::NotFound);
        }
        let key = format!(
            "product-feedback-return-{:x}",
            Sha256::digest(format!("{id}\0{attempt}\0{status}\0{revision}").as_bytes())
        );
        source.collaboration()?.post_message(
            return_agent,
            &key,
            channel,
            thread,
            &format!("Product feedback status: {status}"),
        )?;
        db.execute("UPDATE pf_returns SET state='delivered' WHERE receipt=?1 AND status=?2 AND task_revision=?3 AND attempt=?4 AND state='pending'",params![id,status,revision,attempt])?;
        count += 1;
    }
    Ok(count)
}

/// Operator-configured receipt files, not URLs. Their containing directory and
/// producer must be trusted by the deployment; this checks content and task
/// binding, it does not establish a compromised producer's honesty.
/// The fixed producer writes exactly seven UTF-8 key=value lines: kind,
/// task_revision, task_result_sha256, outcome=passed, release_receipt,
/// release_version and commit_sha. A release uses release_receipt=none;
/// verification names the sha256 digest of the exact release receipt.
#[derive(Clone, PartialEq, Eq)]
pub struct FixedEvidenceFiles {
    pub release_receipt: std::path::PathBuf,
    pub verification_receipt: std::path::PathBuf,
}
fn fixed_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    if !path.is_absolute() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 64 * 1024 {
        None
    } else {
        Some(bytes)
    }
}
fn parse_receipt(bytes: &[u8]) -> Option<std::collections::BTreeMap<&str, &str>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut result = std::collections::BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=')?;
        if key.is_empty()
            || value.is_empty()
            || key.chars().any(char::is_control)
            || value.chars().any(char::is_control)
            || result.insert(key, value).is_some()
        {
            return None;
        }
    }
    if result.len() != 7 {
        return None;
    }
    Some(result)
}
impl FixedEvidenceFiles {
    pub(crate) fn preview_fields(
        &self,
        kind: EvidenceKind,
        artifact: &str,
        task: &crate::collaboration::Task,
        release: Option<&str>,
    ) -> Option<(String, String, String, String)> {
        if !self.verify(kind, artifact, task, release) {
            return None;
        }
        let path = match kind {
            EvidenceKind::Release => &self.release_receipt,
            EvidenceKind::Verification => &self.verification_receipt,
        };
        let bytes = fixed_bytes(path)?;
        if artifact != format!("sha256:{:x}", Sha256::digest(&bytes)) {
            return None;
        }
        let fields = parse_receipt(&bytes)?;
        let version = fields.get("release_version")?.to_string();
        let commit = fields.get("commit_sha")?.to_string();
        let result = fields.get("task_result_sha256")?.to_string();
        let release_ref = fields.get("release_receipt")?.to_string();
        Some((version, commit, result, release_ref))
    }
    pub(crate) fn artifact(&self, kind: EvidenceKind) -> Option<String> {
        let path = match kind {
            EvidenceKind::Release => &self.release_receipt,
            EvidenceKind::Verification => &self.verification_receipt,
        };
        Some(format!("sha256:{:x}", Sha256::digest(fixed_bytes(path)?)))
    }
    pub fn verify(
        &self,
        kind: EvidenceKind,
        artifact: &str,
        task: &crate::collaboration::Task,
        released_artifact: Option<&str>,
    ) -> bool {
        let path = match kind {
            EvidenceKind::Release => &self.release_receipt,
            EvidenceKind::Verification => &self.verification_receipt,
        };
        let Some(bytes) = fixed_bytes(path) else {
            return false;
        };
        if artifact != format!("sha256:{:x}", Sha256::digest(&bytes)) {
            return false;
        }
        let Some(obj) = parse_receipt(&bytes) else {
            return false;
        };
        let Some(result_digest) = task.result_digest() else {
            return false;
        };
        let version = obj.get("release_version").copied().unwrap_or("");
        let commit = obj.get("commit_sha").copied().unwrap_or("");
        if version.is_empty()
            || version.len() > 128
            || !matches!(commit.len(), 40 | 64)
            || !commit.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return false;
        }
        if obj.get("kind").copied() != Some(kind.label())
            || obj.get("task_revision").and_then(|v| v.parse::<i64>().ok()) != Some(task.revision)
            || obj.get("task_result_sha256").copied() != Some(result_digest.as_str())
            || obj.get("outcome").copied() != Some("passed")
        {
            return false;
        }
        match kind {
            EvidenceKind::Release => {
                obj.get("release_receipt").copied() == Some("none")
                    && released_artifact.is_none_or(|existing| existing == artifact)
            }
            EvidenceKind::Verification => {
                let Some(release_hash) = released_artifact else {
                    return false;
                };
                if obj.get("release_receipt").copied() != Some(release_hash) {
                    return false;
                }
                let Some(release_bytes) = fixed_bytes(&self.release_receipt) else {
                    return false;
                };
                if format!("sha256:{:x}", Sha256::digest(&release_bytes)) != release_hash {
                    return false;
                }
                let Some(release) = parse_receipt(&release_bytes) else {
                    return false;
                };
                release.get("release_version").copied() == Some(version)
                    && release.get("commit_sha").copied() == Some(commit)
            }
        }
    }
}

/// Explicitly reopen a completed public task after a verified issue-reopened
/// event and a reviewer decision bound to that event and prior task revision.
/// The signed action is re-read from the feedback ledger before each effect.
pub fn reopen(
    source: &TenantRuntime,
    ledger: &Ledger,
    policy: &impl Policy,
    actor: &Actor,
    channel: &str,
    receipt: &str,
    config: &Config,
    maintenance: &CollaborationStore,
    maintainer: &ChatActor,
    delivery: &str,
    approval_id: &str,
) -> Result<()> {
    open(source)?;
    if ledger.tenant_id() != source.id().as_str()
        || !policy.binding_current(source.id().as_str(), channel, config)
        || maintenance.tenant_id() != config.maintenance_tenant
    {
        return Err(Error::NotFound);
    }
    let original = ledger.get(policy, actor, channel, receipt)?;
    let payload = ledger.review_payload(channel, receipt)?;
    if payload.actor != *actor
        || payload.target != config.target
        || payload.security_class != SecurityClass::PublicFeedback
    {
        return Err(Error::NotFound);
    }
    verified_issue(ledger, channel, receipt, config, original.issue_number)?;
    let feedback_source = Source {
        kind: "feedback".into(),
        id: receipt.into(),
        revision: payload.target.revision.clone(),
        hash: hex::encode(&payload.payload_hash),
    };
    let source_request = source
        .collaboration()?
        .human_request_by_key(
            &source_chat(actor)?,
            channel,
            &format!(
                "feedback-review-{}-{}",
                receipt,
                hex::encode(&payload.payload_hash)
            ),
            &feedback_source,
        )?
        .ok_or(Error::NotFound)?;
    approval(
        source,
        ledger,
        policy,
        actor,
        channel,
        receipt,
        &source_request.id,
        &payload,
    )?;
    let event = ledger
        .verified_issue_event(channel, receipt, delivery)?
        .ok_or(Error::NotFound)?;
    if event.kind != "issue" || event.action != "reopened" {
        return Err(Error::NotFound);
    }
    let mut db = source.open_database()?;
    let prior: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT parent_thread,thread FROM pf_attempt WHERE receipt=?1 AND delivery=?2",
            params![receipt, delivery],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    // A later attempt may already be active; replay never rewinds it.
    if matches!(&prior, Some((_, Some(_)))) {
        return Ok(());
    }
    let parent = if let Some((parent, _)) = &prior {
        parent.clone()
    } else {
        db.query_row("SELECT thread FROM pf_correlation WHERE receipt=?1 AND source_channel=?2 AND maintenance_tenant=?3 AND maintenance_channel=?4 AND config_revision=?5",params![receipt,channel,config.maintenance_tenant,config.maintenance_channel,config.target.revision],|r|r.get::<_,Option<String>>(0)).optional()?.flatten().ok_or(Error::NotFound)?
    };
    let task = maintenance.task(maintainer, &config.maintenance_channel, &parent)?;
    if task.state != "completed" || task.review_policy != "required" {
        return Err(Error::Conflict);
    }
    let source_ref = Source {
        kind: "product_feedback_reopen".into(),
        id: parent.clone(),
        revision: task.revision.to_string(),
        hash: hex::encode(&event.event_hash),
    };
    let hr = maintenance.human_request(maintainer, &config.maintenance_channel, approval_id)?;
    if hr.spec.expires_at.is_some_and(|t| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(true, |n| t <= n.as_secs() as i64)
    }) {
        return Err(Error::NotFound);
    }
    if hr.thread_id != parent
        || hr.state != "answered"
        || hr.spec.kind != "approval"
        || hr.spec.eligible != "reviewers"
        || hr.spec.question != "Reopen product feedback after verified issue event."
    {
        return Err(Error::NotFound);
    }
    let decision = maintenance
        .human_source_decision(
            maintainer,
            &config.maintenance_channel,
            approval_id,
            &source_ref,
        )?
        .ok_or(Error::NotFound)?;
    let (reviewer, membership) = maintenance
        .human_decision_responder(
            maintainer,
            &config.maintenance_channel,
            approval_id,
            &source_ref,
        )?
        .ok_or(Error::NotFound)?;
    if decision.answer.option_id.as_deref() != Some("approve")
        || decision.revision.checked_add(1) != Some(hr.revision)
        || !policy.reviewer_current(
            &config.maintenance_tenant,
            &config.maintenance_channel,
            &reviewer,
            &membership,
        )
    {
        return Err(Error::NotFound);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if prior.is_none() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?
            .as_secs() as i64;
        let cost = payload
            .title
            .len()
            .checked_add(payload.body.len())
            .ok_or(Error::Conflict)?;
        let (count,used):(i64,i64)=tx.query_row("SELECT count(*),coalesce(sum(cost),0) FROM (SELECT created,cost FROM pf_correlation UNION ALL SELECT created,cost FROM pf_attempt) WHERE created>?1",[now.saturating_sub(86400)],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if count >= i64::from(config.max_per_day)
            || u64::try_from(used)
                .map_err(|_| Error::Conflict)?
                .saturating_add(cost as u64)
                > config.max_bytes_per_day
        {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT OR IGNORE INTO pf_attempt VALUES(?1,?2,?3,NULL,?4,?5)",
            params![receipt, delivery, parent, now, cost as i64],
        )?;
    }
    let stored: String = tx.query_row(
        "SELECT parent_thread FROM pf_attempt WHERE receipt=?1 AND delivery=?2",
        params![receipt, delivery],
        |r| r.get(0),
    )?;
    if stored != parent {
        return Err(Error::Conflict);
    }
    tx.commit()?;
    let key = format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}\0{}", source.id().as_str(), receipt, delivery).as_bytes())
    );
    ledger.get(policy, actor, channel, receipt)?;
    approval(
        source,
        ledger,
        policy,
        actor,
        channel,
        receipt,
        &source_request.id,
        &payload,
    )?;
    if !policy.reviewer_current(
        &config.maintenance_tenant,
        &config.maintenance_channel,
        &reviewer,
        &membership,
    ) {
        return Err(Error::NotFound);
    }
    if !policy.binding_current(source.id().as_str(), channel, config)
        || !ledger
            .verified_issue_event(channel, receipt, delivery)?
            .is_some_and(|e| {
                e.kind == "issue" && e.action == "reopened" && e.event_hash == event.event_hash
            })
    {
        return Err(Error::NotFound);
    }
    let thread = maintenance.create_thread(
        maintainer,
        &format!("pf-reopen-thread-{key}"),
        &config.maintenance_channel,
        &payload.title,
    )?;
    ledger.get(policy, actor, channel, receipt)?;
    approval(
        source,
        ledger,
        policy,
        actor,
        channel,
        receipt,
        &source_request.id,
        &payload,
    )?;
    if !policy.reviewer_current(
        &config.maintenance_tenant,
        &config.maintenance_channel,
        &reviewer,
        &membership,
    ) {
        return Err(Error::NotFound);
    }
    if !policy.binding_current(source.id().as_str(), channel, config)
        || !ledger
            .verified_issue_event(channel, receipt, delivery)?
            .is_some_and(|e| {
                e.kind == "issue" && e.action == "reopened" && e.event_hash == event.event_hash
            })
    {
        return Err(Error::NotFound);
    }
    maintenance.create_task(
        maintainer,
        &format!("pf-reopen-task-{key}"),
        &config.maintenance_channel,
        &thread.thread_id,
        &payload.body,
        "required",
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE pf_correlation SET thread=?3 WHERE receipt=?1 AND thread IN (?2,?3)",
        params![receipt, parent, thread.thread_id],
    )? != 1
    {
        return Err(Error::Conflict);
    }
    if tx.execute("UPDATE pf_attempt SET thread=?3 WHERE receipt=?1 AND delivery=?2 AND (thread IS NULL OR thread=?3)",params![receipt,delivery,thread.thread_id])?!=1 { return Err(Error::Conflict); }
    tx.commit()?;
    Ok(())
}

/// Page only correlation references within the configured source Channel.
/// This does not read source contents or confer access to them.
pub fn receipt_page(
    source: &TenantRuntime,
    channel: &str,
    after: &str,
    limit: u32,
) -> Result<Vec<String>> {
    open(source)?;
    if channel.is_empty() || channel.len() > 256 || after.len() > 256 || !(1..=100).contains(&limit)
    {
        return Err(Error::InvalidPath);
    }
    let db = source.open_database()?;
    let mut q=db.prepare("SELECT receipt FROM pf_correlation WHERE source_channel=?1 AND receipt>?2 ORDER BY receipt LIMIT ?3")?;
    let rows = q
        .query_map(params![channel, after, limit], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Host-only lookup for the existing canonical task; never expose this mapping
/// in a source-tenant receipt or to a model.
pub fn current_task_ref(
    source: &TenantRuntime,
    channel: &str,
    receipt: &str,
    config: &Config,
) -> Result<Option<(String, String)>> {
    open(source)?;
    let db = source.open_database()?;
    let row: Option<(String,Option<String>)> = db.query_row("SELECT maintenance_channel,thread FROM pf_correlation WHERE receipt=?1 AND source_channel=?2 AND maintenance_tenant=?3 AND maintenance_channel IN (?4,?5) AND config_revision=?6",params![receipt,channel,config.maintenance_tenant,config.maintenance_channel,config.security_channel,config.target.revision],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    Ok(row.and_then(|(channel, thread)| thread.map(|thread| (channel, thread))))
}

/// Persist a bounded canonical decision pointer before advancing scan watermarks.
/// This stores no HR answer or private feedback content.
pub fn stage_decision(
    source: &TenantRuntime,
    channel: &str,
    receipt: &str,
    thread: &str,
    kind: &str,
    request: &str,
    hash: &str,
    revision: &str,
    sequence: i64,
) -> Result<()> {
    open(source)?;
    if !matches!(
        kind,
        "product_feedback_reopen" | "product_feedback_evidence"
    ) || request.is_empty()
        || request.len() > 256
        || hash.len() != 64
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        || revision.is_empty()
        || revision.len() > 256
        || sequence <= 0
    {
        return Err(Error::InvalidPath);
    }
    let mut db = source.open_database()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pf_correlation WHERE receipt=?1 AND source_channel=?2 AND thread=?3)",
        params![receipt, channel,thread],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(Error::NotFound);
    }
    let old:Option<(String,String,i64)>=tx.query_row("SELECT source_hash,source_revision,sequence FROM pf_decision_retry WHERE receipt=?1 AND kind=?2 AND request_id=?3",params![receipt,kind,request],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    if let Some((old_hash, old_revision, old_sequence)) = old {
        if old_hash != hash || old_revision != revision || old_sequence != sequence {
            return Err(Error::Conflict);
        }
    } else {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM pf_decision_retry WHERE receipt=?1",
            [receipt],
            |r| r.get(0),
        )?;
        if count >= 1024 {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO pf_decision_retry VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![receipt, thread, kind, request, hash, revision, sequence],
        )?;
    }
    tx.commit()?;
    Ok(())
}
#[derive(Clone)]
pub struct DecisionRetry {
    pub request_id: String,
    pub source_hash: String,
    pub source_revision: String,
    pub sequence: i64,
}

/// Exact durable pointer for completing a previously committed effect.
pub fn decision_retry_exact(source: &TenantRuntime, receipt: &str, kind: &str, request: &str) -> Result<(String, DecisionRetry)> {
    open(source)?;
    source.open_database()?.query_row(
        "SELECT thread,request_id,source_hash,source_revision,sequence FROM pf_decision_retry WHERE receipt=?1 AND kind=?2 AND request_id=?3",
        params![receipt,kind,request],
        |r| Ok((r.get(0)?, DecisionRetry { request_id:r.get(1)?, source_hash:r.get(2)?, source_revision:r.get(3)?, sequence:r.get(4)? })),
    ).optional()?.ok_or(Error::NotFound)
}
/// One retry, with caller-managed keyset cursor for fair rotation.
pub fn next_decision_retry(
    source: &TenantRuntime,
    receipt: &str,
    thread: &str,
    kind: &str,
    after: &str,
) -> Result<Option<DecisionRetry>> {
    open(source)?;
    let db = source.open_database()?;
    let fetch = |cursor: &str| -> Result<Option<DecisionRetry>> {
        db.query_row("SELECT request_id,source_hash,source_revision,sequence FROM pf_decision_retry WHERE receipt=?1 AND kind=?2 AND thread=?4 AND request_id>?3 ORDER BY request_id LIMIT 1",params![receipt,kind,cursor,thread],|r|Ok(DecisionRetry{request_id:r.get(0)?,source_hash:r.get(1)?,source_revision:r.get(2)?,sequence:r.get(3)?})).optional().map_err(Into::into)
    };
    let row = fetch(after)?;
    if row.is_none() && !after.is_empty() {
        fetch("")
    } else {
        Ok(row)
    }
}
pub fn ack_decision(
    source: &TenantRuntime,
    receipt: &str,
    kind: &str,
    request: &str,
) -> Result<()> {
    open(source)?;
    source.open_database()?.execute(
        "DELETE FROM pf_decision_retry WHERE receipt=?1 AND kind=?2 AND request_id=?3",
        params![receipt, kind, request],
    )?;
    Ok(())
}
/// Resolve a maintenance task to its unique source receipt within one trusted
/// operator binding. Callers must not treat database errors as no match.
pub fn resolve_receipt(
    source: &TenantRuntime,
    source_channel: &str,
    config: &Config,
    maintenance_channel: &str,
    thread: &str,
) -> Result<String> {
    if source_channel.trim().is_empty()
        || source_channel.len() > 256
        || thread.trim().is_empty()
        || thread.len() > 256
        || (maintenance_channel != config.maintenance_channel
            && maintenance_channel != config.security_channel)
        || config.maintenance_tenant.is_empty()
        || config.target.revision.is_empty()
    {
        return Err(Error::InvalidPath);
    }
    open(source)?;
    let db = source.open_database()?;
    let mut q=db.prepare("SELECT receipt FROM pf_correlation WHERE source_channel=?1 AND maintenance_tenant=?2 AND maintenance_channel=?3 AND thread=?4 AND config_revision=?5 ORDER BY receipt LIMIT 2")?;
    let rows = q
        .query_map(
            params![
                source_channel,
                config.maintenance_tenant,
                maintenance_channel,
                thread,
                config.target.revision
            ],
            |r| r.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    match rows.as_slice() {
        [] => Err(Error::NotFound),
        [receipt] => Ok(receipt.clone()),
        _ => Err(Error::Conflict),
    }
}

#[cfg(test)]
mod resolve_receipt_tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    #[test]
    fn exact_binding_rejects_missing_ambiguous_and_database_errors() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = TenantCatalog::initialize(&dir.path().join("catalog")).unwrap();
        let source = catalog
            .bootstrap(&TenantId::parse("source").unwrap())
            .unwrap();
        initialize(&source).unwrap();
        let config = Config {
            maintenance_tenant: "maintenance".into(),
            maintenance_channel: "normal".into(),
            security_channel: "secure".into(),
            target: Target {
                owner: "owner".into(),
                repo: "repo".into(),
                repository_id: 1,
                revision: "revision".into(),
                review_required: true,
            },
            max_per_day: 1,
            max_bytes_per_day: 1024,
            evidence_files: FixedEvidenceFiles {
                release_receipt: dir.path().join("release"),
                verification_receipt: dir.path().join("verification"),
            },
        };
        assert!(matches!(
            resolve_receipt(&source, "source-channel", &config, "normal", "thread"),
            Err(Error::NotFound)
        ));
        let db = source.open_database().unwrap();
        db.execute("INSERT INTO pf_correlation VALUES('receipt-a','source-channel',x'01','revision','maintenance','normal','correlation-a','thread',1,1)",[]).unwrap();
        assert_eq!(
            resolve_receipt(&source, "source-channel", &config, "normal", "thread").unwrap(),
            "receipt-a"
        );
        assert!(matches!(
            resolve_receipt(&source, "other", &config, "normal", "thread"),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            resolve_receipt(&source, "source-channel", &config, "normal", "other"),
            Err(Error::NotFound)
        ));
        let mut foreign = config.clone();
        foreign.maintenance_tenant = "other".into();
        assert!(matches!(
            resolve_receipt(&source, "source-channel", &foreign, "normal", "thread"),
            Err(Error::NotFound)
        ));
        foreign = config.clone();
        foreign.target.revision = "other".into();
        assert!(matches!(
            resolve_receipt(&source, "source-channel", &foreign, "normal", "thread"),
            Err(Error::NotFound)
        ));
        db.execute("INSERT INTO pf_correlation VALUES('receipt-b','source-channel',x'02','revision','maintenance','normal','correlation-b','thread',2,1)",[]).unwrap();
        assert!(matches!(
            resolve_receipt(&source, "source-channel", &config, "normal", "thread"),
            Err(Error::Conflict)
        ));
        db.execute("DROP TABLE pf_correlation", []).unwrap();
        assert!(!matches!(
            resolve_receipt(&source, "source-channel", &config, "normal", "thread"),
            Err(Error::NotFound)
        ));
    }
}
