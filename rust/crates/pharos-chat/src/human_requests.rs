//! Durable Thread-scoped human decisions. Source delivery remains explicitly pending.
use crate::{ChatActor, ChatActorKind, ChatError, SqliteChatStore};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[path = "human_request_validation.rs"]
pub mod validation;

type Result<T> = std::result::Result<T, ChatError>;
pub const SCHEMA: &str = "CREATE TABLE hosted_cancel_reports (operation_id TEXT PRIMARY KEY NOT NULL REFERENCES hosted_attempts(operation_id), lease_epoch INTEGER NOT NULL, cancel_revision INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('unsupported','uncertain','not_authorized'))) STRICT; CREATE TABLE human_requests (id TEXT PRIMARY KEY NOT NULL, channel_id TEXT NOT NULL REFERENCES channels(id), thread_id TEXT NOT NULL REFERENCES chat_threads(id), creator TEXT NOT NULL, create_key TEXT NOT NULL, spec TEXT NOT NULL, source_kind TEXT NOT NULL, source_id TEXT NOT NULL, source_revision TEXT NOT NULL, source_hash TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(creator,create_key)) STRICT; CREATE TABLE human_decisions (id TEXT PRIMARY KEY NOT NULL, request_id TEXT NOT NULL REFERENCES human_requests(id), revision INTEGER NOT NULL, actor TEXT NOT NULL, key TEXT NOT NULL, answer TEXT NOT NULL, delivery TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(actor,key), UNIQUE(request_id,revision)) STRICT;";
pub const V4_SCHEMA: &str = "ALTER TABLE human_requests ADD COLUMN initiator_principal_id TEXT; ALTER TABLE human_requests ADD COLUMN initiator_membership_id TEXT CHECK ((initiator_principal_id IS NULL) = (initiator_membership_id IS NULL)); CREATE TABLE human_request_views (request_id TEXT NOT NULL REFERENCES human_requests(id), actor TEXT NOT NULL, source_hash TEXT NOT NULL, source_revision TEXT NOT NULL, viewed_at INTEGER NOT NULL, PRIMARY KEY(request_id,actor,source_hash,source_revision)) STRICT; CREATE TRIGGER human_request_identity_immutable BEFORE UPDATE OF creator,create_key,channel_id,thread_id,spec,source_kind,source_id,source_revision,source_hash,initiator_principal_id,initiator_membership_id ON human_requests BEGIN SELECT RAISE(ABORT,'immutable human request source'); END; CREATE TRIGGER human_request_view_immutable_update BEFORE UPDATE ON human_request_views BEGIN SELECT RAISE(ABORT,'immutable human request view'); END; CREATE TRIGGER human_request_view_immutable_delete BEFORE DELETE ON human_request_views BEGIN SELECT RAISE(ABORT,'immutable human request view'); END;";
fn invalid() -> ChatError {
    ChatError::InvalidRequest("human request".into())
}
fn missing() -> ChatError {
    ChatError::NotFound("human request".into())
}
fn conflict() -> ChatError {
    ChatError::Conflict("human request revision or idempotency key".into())
}
fn now() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| ChatError::Store(e.to_string()))?
        .as_secs() as i64)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionItem {
    pub id: String,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spec {
    pub kind: String,
    pub question: String,
    pub options: Vec<OptionItem>,
    pub eligible: String,
    pub expires_at: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answer {
    pub option_id: Option<String>,
    pub text: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub channel_id: String,
    pub thread_id: String,
    #[serde(flatten)]
    pub spec: Spec,
    pub revision: i64,
    pub state: String,
    pub delivery: Option<String>,
    pub source_kind: String,
    pub source_id: String,
    pub source_revision: String,
    pub source_hash: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub id: String,
    pub request_id: String,
    pub revision: i64,
    pub answer: Answer,
    pub delivery: String,
    pub decided_at: i64,
}
#[derive(Debug, Clone)]
pub struct Source {
    pub kind: String,
    pub id: String,
    pub revision: String,
    pub hash: String,
}
fn valid(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max
}
fn authorize(c: &rusqlite::Connection, actor: &ChatActor, channel: &str) -> Result<String> {
    c.query_row("SELECT r.role FROM hosted_roles r JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key JOIN channels c ON c.id=r.channel_id WHERE r.channel_id=?1 AND r.member_key=?2 AND m.deleted=0 AND c.deleted=0", params![channel,actor.member_key()], |r|r.get(0)).optional()?.ok_or_else(missing)
}
fn get(c: &rusqlite::Connection, channel: &str, id: &str) -> Result<Request> {
    let row: Option<(String,String,String,i64,String,String,String,String,String)> = c.query_row("SELECT id,thread_id,spec,revision,state,source_kind,source_id,source_revision,source_hash FROM human_requests WHERE channel_id=?1 AND id=?2",params![channel,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?))).optional()?;
    let (
        id,
        thread_id,
        spec,
        revision,
        state,
        source_kind,
        source_id,
        source_revision,
        source_hash,
    ) = row.ok_or_else(missing)?;
    let spec: Spec = serde_json::from_str(&spec).map_err(|e| ChatError::Store(e.to_string()))?;
    let state = if state == "pending"
        && spec
            .expires_at
            .is_some_and(|expires| now().map_or(true, |n| expires <= n))
    {
        "expired".to_owned()
    } else {
        state
    };
    let delivery = c
        .query_row(
            "SELECT delivery FROM human_decisions WHERE request_id=?1",
            [&id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(Request {
        id,
        channel_id: channel.into(),
        thread_id,
        spec,
        revision,
        state,
        delivery,
        source_kind,
        source_id,
        source_revision,
        source_hash,
    })
}
fn event(c: &rusqlite::Connection, channel: &str, kind: &str, id: &str, actor: &str) -> Result<()> {
    c.execute("INSERT INTO hosted_outbox(channel_id,event_kind,entity_id,origin_actor,created_at) VALUES(?1,?2,?3,?4,?5)",params![channel,kind,id,actor,now()?])?;
    Ok(())
}
impl SqliteChatStore {
    /// Caller supplies an authenticated source adapter, never untrusted HTTP source fields.
    pub fn human_request_create(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &Spec,
        source: &Source,
    ) -> Result<Request> {
        self.human_request_create_inner(actor, channel, thread, key, spec, source, None)
    }
    /// Trusted host adapter supplies the current authenticated human initiator.
    pub fn human_request_create_for_initiator(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &Spec,
        source: &Source,
        initiator: &ChatActor,
    ) -> Result<Request> {
        if initiator.kind != ChatActorKind::User || source.kind != "product_feedback_evidence" {
            return Err(missing());
        }
        self.human_request_create_inner(actor, channel, thread, key, spec, source, Some(initiator))
    }
    fn human_request_create_inner(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &Spec,
        source: &Source,
        initiator: Option<&ChatActor>,
    ) -> Result<Request> {
        if source.kind == "product_feedback_evidence" && initiator.is_none() {
            return Err(missing());
        }
        if !valid(key, 256) {
            return Err(invalid());
        }
        let encoded = serde_json::to_string(spec).map_err(|_| invalid())?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        authorize(&tx, actor, channel)?;
        if let Some(initiator) = initiator {
            let role = authorize(&tx, initiator, channel)?;
            if !matches!(role.as_str(), "owner" | "reviewer") {
                return Err(missing());
            }
        }
        let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2 AND status='open')",params![thread,channel],|r|r.get(0))?;
        if !exists {
            return Err(missing());
        }
        let old:Option<(String,String,String,String,String,String,String,String,Option<String>,Option<String>)>=tx.query_row("SELECT id,channel_id,thread_id,spec,source_kind,source_id,source_revision,source_hash,initiator_principal_id,initiator_membership_id FROM human_requests WHERE creator=?1 AND create_key=?2",params![actor.member_key(),key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?))).optional()?;
        if let Some((id, ch, t, s, k, i, r, h, principal, membership)) = old {
            if ch != channel
                || t != thread
                || s != encoded
                || k != source.kind
                || i != source.id
                || r != source.revision
                || h != source.hash
                || principal.as_deref() != initiator.map(|v| v.actor_id.as_str())
                || membership.as_deref() != initiator.map(|v| v.membership_instance.as_str())
            {
                return Err(conflict());
            }
            return get(&tx, channel, &id);
        }
        if !validation::valid_spec(spec)
            || !valid(&source.kind, 64)
            || !valid(&source.id, 512)
            || !valid(&source.revision, 256)
            || !valid(&source.hash, 256)
        {
            return Err(invalid());
        }
        if spec
            .expires_at
            .is_some_and(|v| now().map_or(true, |n| v <= n))
        {
            return Err(invalid());
        }
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO human_requests(id,channel_id,thread_id,creator,create_key,spec,source_kind,source_id,source_revision,source_hash,revision,state,created_at,initiator_principal_id,initiator_membership_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,'pending',?11,?12,?13)",
            params![
                id,
                channel,
                thread,
                actor.member_key(),
                key,
                encoded,
                source.kind,
                source.id,
                source.revision,
                source.hash,
                now()?,
                initiator.map(|v|v.actor_id.as_str()),
                initiator.map(|v|v.membership_instance.as_str())
            ],
        )?;
        event(
            &tx,
            channel,
            "human_request_created",
            &id,
            &actor.member_key(),
        )?;
        let out = get(&tx, channel, &id)?;
        tx.commit()?;
        Ok(out)
    }
    /// Recover a source-bound create receipt without creating a new request.
    pub fn human_request_by_key(
        &self,
        actor: &ChatActor,
        channel: &str,
        key: &str,
        source: &Source,
    ) -> Result<Option<Request>> {
        if !valid(key, 256) {
            return Err(invalid());
        }
        let c = self.lock()?;
        authorize(&c, actor, channel)?;
        let row:Option<(String,String,String,String,String,String)>=c.query_row("SELECT id,channel_id,source_kind,source_id,source_revision,source_hash FROM human_requests WHERE creator=?1 AND create_key=?2",params![actor.member_key(),key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        match row {
            None => Ok(None),
            Some((id, ch, kind, source_id, revision, hash))
                if ch == channel
                    && kind == source.kind
                    && source_id == source.id
                    && revision == source.revision
                    && hash == source.hash =>
            {
                get(&c, channel, &id).map(Some)
            }
            Some(_) => Err(conflict()),
        }
    }
    /// Read one request with current Channel membership; callers recheck tenant identity.
    pub fn human_request(&self, actor: &ChatActor, channel: &str, id: &str) -> Result<Request> {
        let c = self.lock()?;
        authorize(&c, actor, channel)?;
        get(&c, channel, id)
    }
    pub fn human_requests(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: Option<&str>,
    ) -> Result<Vec<Request>> {
        let c = self.lock()?;
        authorize(&c, actor, channel)?;
        let mut q=c.prepare("SELECT id FROM human_requests WHERE channel_id=?1 AND (?2 IS NULL OR thread_id=?2) ORDER BY created_at,id")?;
        let ids = q
            .query_map(params![channel, thread], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| get(&c, channel, id)).collect()
    }
    pub fn human_decide(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
    ) -> Result<Decision> {
        self.human_decide_inner(actor, channel, id, revision, key, answer, None, None)
    }
    /// Trusted adapter only: the caller must establish prior exact-payload view
    /// and current cross-database authority before calling this method.
    pub fn human_decide_security_release(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
        source: &Source,
    ) -> Result<Decision> {
        self.human_decide_inner(
            actor,
            channel,
            id,
            revision,
            key,
            answer,
            Some(source),
            None,
        )
    }
    /// Trusted adapter verifies the fixed payload and current external authority.
    pub fn human_decide_evidence(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
        source: &Source,
    ) -> Result<Decision> {
        self.human_decide_inner(
            actor,
            channel,
            id,
            revision,
            key,
            answer,
            None,
            Some(source),
        )
    }
    /// Trusted adapter must deliver the exact bounded payload before recording view.
    pub fn human_record_evidence_view(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &Source,
    ) -> Result<()> {
        if actor.kind != ChatActorKind::User || source.kind != "product_feedback_evidence" {
            return Err(missing());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let role = authorize(&tx, actor, channel)?;
        let request = get(&tx, channel, id)?;
        if !matches!(role.as_str(), "owner" | "reviewer")
            || request.state != "pending"
            || request.spec.kind != "approval"
            || request.spec.eligible != "reviewers"
            || request.source_kind != source.kind
            || request.source_id != source.id
            || request.source_revision != source.revision
            || request.source_hash != source.hash
            || request
                .spec
                .expires_at
                .is_some_and(|t| now().map_or(true, |n| t <= n))
        {
            return Err(missing());
        }
        let attributed:bool=tx.query_row("SELECT initiator_principal_id IS NOT NULL AND initiator_membership_id IS NOT NULL FROM human_requests WHERE id=?1 AND channel_id=?2",params![id,channel],|r|r.get(0))?;
        if !attributed {
            return Err(missing());
        }
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2 AND status='open')",params![request.thread_id,channel],|r|r.get(0))?;
        if !active {
            return Err(missing());
        }
        tx.execute(
            "INSERT OR IGNORE INTO human_request_views VALUES(?1,?2,?3,?4,?5)",
            params![id, actor.member_key(), source.hash, source.revision, now()?],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Current Channel reviewers can inspect the immutable initiating human.
    pub fn human_request_initiator(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
    ) -> Result<Option<(String, String)>> {
        let c = self.lock()?;
        if actor.kind != ChatActorKind::User
            || !matches!(
                authorize(&c, actor, channel)?.as_str(),
                "owner" | "reviewer"
            )
        {
            return Err(missing());
        }
        let row:Option<(Option<String>,Option<String>)>=c.query_row("SELECT initiator_principal_id,initiator_membership_id FROM human_requests WHERE id=?1 AND channel_id=?2",params![id,channel],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match row.ok_or_else(missing)? {
            (None, None) => Ok(None),
            (Some(p), Some(m)) => Ok(Some((p, m))),
            _ => Err(ChatError::Store("invalid initiator".into())),
        }
    }
    /// Recheck persisted evidence decision provenance before any new effect.
    pub fn human_evidence_decision_authorized(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &Source,
    ) -> Result<bool> {
        let mut c = self.lock()?;
        let tx = c.transaction()?;
        authorize(&tx, actor, channel)?;
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM human_requests h JOIN human_decisions d ON d.request_id=h.id JOIN human_request_views v ON v.request_id=h.id AND v.actor=d.actor AND v.source_hash=h.source_hash AND v.source_revision=h.source_revision JOIN hosted_roles r ON r.channel_id=h.channel_id AND r.member_key=d.actor JOIN channel_memberships m ON m.channel_id=h.channel_id AND m.member_id=d.actor WHERE h.id=?1 AND h.channel_id=?2 AND h.creator=?3 AND h.source_kind='product_feedback_evidence' AND h.source_id=?4 AND h.source_revision=?5 AND h.source_hash=?6 AND h.initiator_principal_id IS NOT NULL AND h.initiator_membership_id IS NOT NULL AND r.role IN ('owner','reviewer') AND m.deleted=0)",params![id,channel,actor.member_key(),source.id,source.revision,source.hash],|r|r.get(0))?;
        tx.commit()?;
        Ok(source.kind == "product_feedback_evidence" && valid)
    }
    fn human_decide_inner(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
        security_source: Option<&Source>,
        evidence_source: Option<&Source>,
    ) -> Result<Decision> {
        if actor.kind != ChatActorKind::User || !valid(key, 256) {
            return Err(missing());
        }
        let encoded = serde_json::to_string(answer).map_err(|_| invalid())?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let role = authorize(&tx, actor, channel)?;
        let request = get(&tx, channel, id)?;
        match security_source {
            None if request.source_kind == "feedback_security_release" => return Err(missing()),
            Some(source)
                if source.kind != "feedback_security_release"
                    || request.source_kind != source.kind
                    || request.source_id != source.id
                    || request.source_revision != source.revision
                    || request.source_hash != source.hash
                    || request.spec.kind != "approval"
                    || request.spec.eligible != "reviewers"
                    || answer.text.is_some()
                    || !matches!(
                        answer.option_id.as_deref(),
                        Some("publish" | "keep_private")
                    ) =>
            {
                return Err(missing());
            }
            _ => {}
        }
        if request.source_kind == "product_feedback_evidence" {
            let source = evidence_source.ok_or_else(missing)?;
            if source.kind != request.source_kind
                || source.id != request.source_id
                || source.hash != request.source_hash
                || source.revision != request.source_revision
                || request.spec.kind != "approval"
                || request.spec.eligible != "reviewers"
                || answer.text.is_some()
                || !matches!(answer.option_id.as_deref(), Some("approve" | "reject"))
            {
                return Err(missing());
            }
            let attributed:bool=tx.query_row("SELECT initiator_principal_id IS NOT NULL AND initiator_membership_id IS NOT NULL FROM human_requests WHERE id=?1 AND channel_id=?2",params![id,channel],|r|r.get(0))?;
            if !attributed {
                return Err(missing());
            }
            let viewed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM human_request_views WHERE request_id=?1 AND actor=?2 AND source_hash=?3 AND source_revision=?4)",params![id,actor.member_key(),source.hash,source.revision],|r|r.get(0))?;
            if !viewed {
                return Err(missing());
            }
        } else if evidence_source.is_some() {
            return Err(missing());
        }
        if request.spec.eligible == "reviewers" && !matches!(role.as_str(), "owner" | "reviewer") {
            return Err(missing());
        }
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2 AND status='open')",params![request.thread_id,channel],|r|r.get(0))?;
        if !active {
            return Err(missing());
        }
        let prior:Option<(String,String,i64,String,String,i64)>=tx.query_row("SELECT id,request_id,revision,answer,delivery,created_at FROM human_decisions WHERE actor=?1 AND key=?2",params![actor.member_key(),key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        if let Some((did, rid, rev, old, delivery, decided_at)) = prior {
            if rid != id || rev != revision || old != encoded {
                return Err(conflict());
            }
            return Ok(Decision {
                id: did,
                request_id: rid,
                revision: rev,
                answer: answer.clone(),
                delivery,
                decided_at,
            });
        }
        let decided_at = now()?;
        if request.revision != revision
            || request.state != "pending"
            || request.spec.expires_at.is_some_and(|v| v <= decided_at)
        {
            return Err(conflict());
        }
        if !validation::valid_answer(&request.spec, answer) {
            return Err(invalid());
        }
        let did = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO human_decisions VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",
            params![
                did,
                id,
                revision,
                actor.member_key(),
                key,
                encoded,
                decided_at
            ],
        )?;
        tx.execute("UPDATE human_requests SET state='answered',revision=revision+1 WHERE id=?1 AND revision=?2 AND state='pending'",params![id,revision])?;
        event(
            &tx,
            channel,
            "human_request_decided",
            &did,
            &actor.member_key(),
        )?;
        tx.commit()?;
        Ok(Decision {
            id: did,
            request_id: id.into(),
            revision,
            answer: answer.clone(),
            delivery: "pending".into(),
            decided_at,
        })
    }
}
impl SqliteChatStore {
    /// Only the originating actor can recover its decision; it must still be a Channel member.
    pub fn human_source_decision(
        &self,
        actor: &ChatActor,
        channel: &str,
        request_id: &str,
        source: &Source,
    ) -> Result<Option<Decision>> {
        let c = self.lock()?;
        authorize(&c, actor, channel)?;
        let matches:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM human_requests WHERE id=?1 AND channel_id=?2 AND creator=?3 AND source_kind=?4 AND source_id=?5 AND source_revision=?6 AND source_hash=?7)",params![request_id,channel,actor.member_key(),source.kind,source.id,source.revision,source.hash],|r|r.get(0))?;
        if !matches {
            return Err(missing());
        }
        let row: Option<(String, i64, String, String, i64)> = c
            .query_row(
                "SELECT id,revision,answer,delivery,created_at FROM human_decisions WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        row.map(|(id, revision, answer, delivery, decided_at)| {
            Ok(Decision {
                id,
                request_id: request_id.into(),
                revision,
                answer: serde_json::from_str(&answer)
                    .map_err(|e| ChatError::Store(e.to_string()))?,
                delivery,
                decided_at,
            })
        })
        .transpose()
    }
    /// Revalidate the answering Channel member and expose its tenant identity to the trusted adapter.
    pub fn human_decision_responder(
        &self,
        actor: &ChatActor,
        channel: &str,
        request_id: &str,
        source: &Source,
    ) -> Result<Option<(String, String)>> {
        let c = self.lock()?;
        authorize(&c, actor, channel)?;
        let request = get(&c, channel, request_id)?;
        let owner: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM human_requests WHERE id=?1 AND creator=?2 AND source_kind=?3 AND source_id=?4 AND source_revision=?5 AND source_hash=?6)", params![request_id, actor.member_key(), source.kind, source.id, source.revision, source.hash], |r|r.get(0))?;
        if !owner {
            return Err(missing());
        }
        let row: Option<(String,String,String)> = c.query_row("SELECT a.actor_id,a.membership_instance,r.role FROM human_decisions d JOIN hosted_actors a ON a.member_key=d.actor JOIN hosted_roles r ON r.member_key=a.member_key AND r.channel_id=?2 JOIN channel_memberships m ON m.member_id=a.member_key AND m.channel_id=r.channel_id WHERE d.request_id=?1 AND a.kind='user' AND m.deleted=0",params![request_id,channel],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        match row {
            Some((principal, membership, role))
                if request.spec.eligible == "members"
                    || matches!(role.as_str(), "owner" | "reviewer") =>
            {
                Ok(Some((principal, membership)))
            }
            Some(_) => Err(missing()),
            None => {
                let decided: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM human_decisions WHERE request_id=?1)",
                    [request_id],
                    |r| r.get(0),
                )?;
                if decided { Err(missing()) } else { Ok(None) }
            }
        }
    }
    /// The source adapter calls this only after its own durable acknowledgement.
    pub fn human_source_ack(
        &self,
        actor: &ChatActor,
        channel: &str,
        request_id: &str,
        source: &Source,
        decision_id: &str,
    ) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        authorize(&tx, actor, channel)?;
        let count=tx.execute("UPDATE human_decisions SET delivery='acknowledged' WHERE id=?1 AND request_id=?2 AND EXISTS(SELECT 1 FROM human_requests WHERE id=?2 AND channel_id=?3 AND creator=?4 AND source_kind=?5 AND source_id=?6 AND source_revision=?7 AND source_hash=?8)",params![decision_id,request_id,channel,actor.member_key(),source.kind,source.id,source.revision,source.hash])?;
        if count != 1 {
            return Err(missing());
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn actor(id: &str, kind: ChatActorKind) -> ChatActor {
        ChatActor {
            kind,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: "membership".into(),
            session_ref: None,
        }
    }
    #[test]
    fn persistence_authority_and_exact_replay() {
        let dir = std::env::temp_dir().join(format!("pharos-human-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("collaboration.sqlite3");
        let store = SqliteChatStore::initialize_tenant(&path, "test").unwrap();
        let owner = actor("owner", ChatActorKind::User);
        let member = actor("member", ChatActorKind::User);
        let agent = actor("agent", ChatActorKind::Agent);
        let channel = store
            .hosted_create_channel(&owner, "Channel", "channel-key")
            .unwrap()
            .channel_id;
        store
            .hosted_set_member(&owner, &channel, &member, "member", true)
            .unwrap();
        store
            .hosted_set_member(&owner, &channel, &agent, "reviewer", true)
            .unwrap();
        let thread = store
            .hosted_create_thread(&owner, &channel, "Issue", "thread-key")
            .unwrap()
            .thread_id;
        let spec = Spec {
            kind: "choice".into(),
            question: "Which approach?".into(),
            options: vec![OptionItem {
                id: "a".into(),
                label: "Approach A".into(),
            }],
            eligible: "reviewers".into(),
            expires_at: None,
        };
        let source = Source {
            kind: "thread".into(),
            id: thread.clone(),
            revision: "1".into(),
            hash: "source".into(),
        };
        let request = store
            .human_request_create(&owner, &channel, &thread, "create", &spec, &source)
            .unwrap();
        assert_eq!(
            store
                .human_request_create(&owner, &channel, &thread, "create", &spec, &source)
                .unwrap(),
            request
        );
        let answer = Answer {
            option_id: Some("a".into()),
            text: None,
        };
        assert!(
            store
                .human_decide(&member, &channel, &request.id, 1, "decision", &answer)
                .is_err()
        );
        assert!(
            store
                .human_decide(&agent, &channel, &request.id, 1, "decision", &answer)
                .is_err()
        );
        assert!(
            store
                .human_decide(&owner, &channel, &request.id, 2, "decision", &answer)
                .is_err()
        );
        assert!(
            store
                .human_decide(
                    &owner,
                    &channel,
                    &request.id,
                    1,
                    "decision",
                    &Answer {
                        option_id: Some("unknown".into()),
                        text: None
                    }
                )
                .is_err()
        );
        let decision = store
            .human_decide(&owner, &channel, &request.id, 1, "decision", &answer)
            .unwrap();
        assert_eq!(
            store
                .human_decide(&owner, &channel, &request.id, 1, "decision", &answer)
                .unwrap(),
            decision
        );
        assert!(
            store
                .human_decide(&owner, &channel, &request.id, 1, "different", &answer)
                .is_err()
        );
        drop(store);
        let store = SqliteChatStore::open_tenant(&path, "test").unwrap();
        assert_eq!(
            store
                .human_source_decision(&owner, &channel, &request.id, &source)
                .unwrap(),
            Some(decision.clone())
        );
        let bad = Source {
            hash: "different".into(),
            ..source.clone()
        };
        assert!(
            store
                .human_source_decision(&owner, &channel, &request.id, &bad)
                .is_err()
        );
        store
            .human_source_ack(&owner, &channel, &request.id, &source, &decision.id)
            .unwrap();
        assert_eq!(
            store
                .human_source_decision(&owner, &channel, &request.id, &source)
                .unwrap()
                .unwrap()
                .delivery,
            "acknowledged"
        );
        store
            .hosted_set_member(&owner, &channel, &member, "reviewer", false)
            .unwrap();
        assert!(store.human_requests(&member, &channel, None).is_err());
    }
    #[test]
    fn clarification_approval_and_expiry() {
        let dir = std::env::temp_dir().join(format!("pharos-human-kinds-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = SqliteChatStore::initialize_tenant(&dir.join("db"), "test").unwrap();
        let owner = actor("owner", ChatActorKind::User);
        let channel = store
            .hosted_create_channel(&owner, "Channel", "channel")
            .unwrap()
            .channel_id;
        let thread = store
            .hosted_create_thread(&owner, &channel, "Thread", "thread")
            .unwrap()
            .thread_id;
        let source = Source {
            kind: "thread".into(),
            id: thread.clone(),
            revision: "1".into(),
            hash: "source".into(),
        };
        let clarification = Spec {
            kind: "clarification".into(),
            question: "What should we do?".into(),
            options: vec![],
            eligible: "members".into(),
            expires_at: None,
        };
        let req = store
            .human_request_create(
                &owner,
                &channel,
                &thread,
                "clarify",
                &clarification,
                &source,
            )
            .unwrap();
        let answer = Answer {
            option_id: None,
            text: Some("Proceed with A".into()),
        };
        let decision = store
            .human_decide(&owner, &channel, &req.id, 1, "clarify-answer", &answer)
            .unwrap();
        assert_eq!(
            store
                .human_source_decision(&owner, &channel, &req.id, &source)
                .unwrap(),
            Some(decision)
        );
        let approval = Spec {
            kind: "approval".into(),
            question: "Approve?".into(),
            options: vec![
                OptionItem {
                    id: "yes".into(),
                    label: "Yes".into(),
                },
                OptionItem {
                    id: "no".into(),
                    label: "No".into(),
                },
            ],
            eligible: "reviewers".into(),
            expires_at: Some(now().unwrap() + 3),
        };
        let req = store
            .human_request_create(&owner, &channel, &thread, "approval", &approval, &source)
            .unwrap();
        let expires_at = approval.expires_at.unwrap();
        let mut invalid_past = approval.clone();
        invalid_past.expires_at = Some(now().unwrap() - 1);
        // The source spec is immutable, and creating an already-expired
        // request is invalid; neither can be used to fabricate expiry.
        assert!(store.lock().unwrap().execute(
            "UPDATE human_requests SET spec=?1 WHERE id=?2",
            params![serde_json::to_string(&invalid_past).unwrap(), req.id],
        ).is_err());
        assert!(store.human_request_create(&owner, &channel, &thread, "already-expired", &invalid_past, &source).is_err());
        assert_eq!(store.human_request(&owner, &channel, &req.id).unwrap().spec, approval);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while now().unwrap() < expires_at {
            assert!(std::time::Instant::now() < deadline, "clock did not reach expiry");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(store.human_request(&owner, &channel, &req.id).unwrap().state, "expired");
        assert!(
            store
                .human_decide(
                    &owner,
                    &channel,
                    &req.id,
                    1,
                    "late",
                    &Answer {
                        option_id: Some("yes".into()),
                        text: None
                    }
                )
                .is_err()
        );
        assert!(
            store
                .human_source_decision(&owner, &channel, &req.id, &source)
                .unwrap()
                .is_none()
        );
        let mut fresh = approval;
        fresh.expires_at = Some(now().unwrap() + 30);
        let fresh_req = store.human_request_create(&owner, &channel, &thread, "fresh-approval", &fresh, &source).unwrap();
        let approved = store.human_decide(&owner, &channel, &fresh_req.id, 1, "approve", &Answer { option_id: Some("yes".into()), text: None }).unwrap();
        assert_eq!(store.human_source_decision(&owner, &channel, &fresh_req.id, &source).unwrap(), Some(approved));
    }
    #[test]
    fn accepted_decision_and_create_replay_survive_expiry_and_reopen() {
        let dir = std::env::temp_dir().join(format!("pharos-expiry-recovery-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("db");
        let store = SqliteChatStore::initialize_tenant(&path, "test").unwrap();
        let owner = actor("owner", ChatActorKind::User);
        let channel = store
            .hosted_create_channel(&owner, "Channel", "channel")
            .unwrap()
            .channel_id;
        let thread = store
            .hosted_create_thread(&owner, &channel, "Thread", "thread")
            .unwrap()
            .thread_id;
        let spec = Spec {
            kind: "clarification".into(),
            question: "Clarify".into(),
            options: vec![],
            eligible: "members".into(),
            expires_at: Some(now().unwrap() + 2),
        };
        let source = Source {
            kind: "thread".into(),
            id: thread.clone(),
            revision: "1".into(),
            hash: "source".into(),
        };
        let req = store
            .human_request_create(&owner, &channel, &thread, "create", &spec, &source)
            .unwrap();
        let answer = Answer {
            option_id: None,
            text: Some("Answer".into()),
        };
        let decision = store
            .human_decide(&owner, &channel, &req.id, 1, "decision", &answer)
            .unwrap();
        assert!(decision.decided_at < spec.expires_at.unwrap());
        let before: i64 = store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM hosted_outbox", [], |r| r.get(0))
            .unwrap();
        drop(store);
        while now().unwrap() < spec.expires_at.unwrap() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let store = SqliteChatStore::open_tenant(&path, "test").unwrap();
        let replay = store
            .human_request_create(&owner, &channel, &thread, "create", &spec, &source)
            .unwrap();
        assert_eq!(replay.id, req.id);
        assert_eq!(
            store
                .human_request_by_key(&owner, &channel, "create", &source)
                .unwrap()
                .unwrap()
                .id,
            req.id
        );
        assert!(
            store
                .human_request_by_key(&owner, &channel, "not-created", &source)
                .unwrap()
                .is_none()
        );
        let other_source = Source {
            hash: "changed".into(),
            ..source.clone()
        };
        assert!(matches!(
            store.human_request_by_key(&owner, &channel, "create", &other_source),
            Err(ChatError::Conflict(_))
        ));
        let mut changed = spec.clone();
        changed.question = "Changed".into();
        assert!(matches!(
            store.human_request_create(&owner, &channel, &thread, "create", &changed, &source),
            Err(ChatError::Conflict(_))
        ));
        assert!(
            store
                .human_request_create(&owner, &channel, &thread, "new", &spec, &source)
                .is_err()
        );
        assert_eq!(
            store
                .human_source_decision(&owner, &channel, &req.id, &source)
                .unwrap(),
            Some(decision.clone())
        );
        assert_eq!(
            store
                .human_decide(&owner, &channel, &req.id, 1, "decision", &answer)
                .unwrap(),
            decision
        );
        let after: i64 = store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM hosted_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
    }
}

#[cfg(test)]
mod security_decision_tests {
    use super::*;
    #[test]
    fn generic_decision_denied_and_trusted_source_exact() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteChatStore::initialize_tenant(&dir.path().join("db"), "test").unwrap();
        let actor = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "owner".into(),
            owner_principal_id: "owner".into(),
            membership_instance: "member".into(),
            session_ref: None,
        };
        let channel = store
            .hosted_create_channel(&actor, "Channel", "channel-key")
            .unwrap()
            .channel_id;
        let thread = store
            .hosted_create_thread(&actor, &channel, "Review", "thread-key")
            .unwrap()
            .thread_id;
        let spec = Spec {
            kind: "approval".into(),
            question: "Publish private content?".into(),
            options: vec![
                OptionItem {
                    id: "publish".into(),
                    label: "Publish".into(),
                },
                OptionItem {
                    id: "keep_private".into(),
                    label: "Keep private".into(),
                },
            ],
            eligible: "reviewers".into(),
            expires_at: None,
        };
        let source = Source {
            kind: "feedback_security_release".into(),
            id: "receipt".into(),
            revision: "1".into(),
            hash: "payload-hash".into(),
        };
        let request = store
            .human_request_create(&actor, &channel, &thread, "create", &spec, &source)
            .unwrap();
        let answer = Answer {
            option_id: Some("publish".into()),
            text: None,
        };
        assert!(
            store
                .human_decide(&actor, &channel, &request.id, 1, "decision", &answer)
                .is_err()
        );
        let bad = Source {
            hash: "different".into(),
            ..source.clone()
        };
        assert!(
            store
                .human_decide_security_release(
                    &actor,
                    &channel,
                    &request.id,
                    1,
                    "decision",
                    &answer,
                    &bad
                )
                .is_err()
        );
        assert_eq!(
            store
                .human_request(&actor, &channel, &request.id)
                .unwrap()
                .state,
            "pending"
        );
        let first = store
            .human_decide_security_release(
                &actor,
                &channel,
                &request.id,
                1,
                "decision",
                &answer,
                &source,
            )
            .unwrap();
        assert_eq!(
            store
                .human_decide_security_release(
                    &actor,
                    &channel,
                    &request.id,
                    1,
                    "decision",
                    &answer,
                    &source
                )
                .unwrap(),
            first
        );
        assert!(
            store
                .human_decide(&actor, &channel, &request.id, 1, "decision", &answer)
                .is_err()
        );
    }
}

#[cfg(test)]
mod evidence_view_tests {
    use super::*;
    fn user(id: &str) -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: "membership".into(),
            session_ref: None,
        }
    }
    #[test]
    fn initiator_and_prior_same_reviewer_exact_view_are_required() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteChatStore::initialize_tenant(&dir.path().join("db"), "tenant").unwrap();
        let owner = user("owner");
        let reviewer = user("reviewer");
        let other = user("other");
        let channel = store
            .hosted_create_channel(&owner, "Channel", "channel")
            .unwrap()
            .channel_id;
        store
            .hosted_set_member(&owner, &channel, &reviewer, "reviewer", true)
            .unwrap();
        store
            .hosted_set_member(&owner, &channel, &other, "reviewer", true)
            .unwrap();
        let thread = store
            .hosted_create_thread(&owner, &channel, "Review", "thread")
            .unwrap()
            .thread_id;
        let spec = Spec {
            kind: "approval".into(),
            question: "Review evidence".into(),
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
        let source = Source {
            kind: "product_feedback_evidence".into(),
            id: thread.clone(),
            revision: "7".into(),
            hash: "hash".into(),
        };
        assert!(
            store
                .human_request_create(&owner, &channel, &thread, "key", &spec, &source)
                .is_err()
        );
        let req = store
            .human_request_create_for_initiator(
                &owner, &channel, &thread, "key", &spec, &source, &reviewer,
            )
            .unwrap();
        assert_eq!(
            store
                .human_request_initiator(&owner, &channel, &req.id)
                .unwrap(),
            Some(("reviewer".into(), "membership".into()))
        );
        assert!(
            store
                .human_request_create_for_initiator(
                    &owner, &channel, &thread, "key", &spec, &source, &other
                )
                .is_err()
        );
        let answer = Answer {
            option_id: Some("approve".into()),
            text: None,
        };
        assert!(
            store
                .human_decide(&owner, &channel, &req.id, 1, "d", &answer)
                .is_err()
        );
        assert!(
            store
                .human_decide_evidence(&reviewer, &channel, &req.id, 1, "d", &answer, &source)
                .is_err()
        );
        let bad = Source {
            hash: "wrong".into(),
            ..source.clone()
        };
        assert!(
            store
                .human_record_evidence_view(&reviewer, &channel, &req.id, &bad)
                .is_err()
        );
        store
            .human_record_evidence_view(&reviewer, &channel, &req.id, &source)
            .unwrap();
        assert!(
            store
                .human_decide_evidence(&other, &channel, &req.id, 1, "d", &answer, &source)
                .is_err()
        );
        store
            .hosted_set_member(&owner, &channel, &reviewer, "reviewer", false)
            .unwrap();
        assert!(
            store
                .human_decide_evidence(&reviewer, &channel, &req.id, 1, "d", &answer, &source)
                .is_err()
        );
        store
            .hosted_set_member(&owner, &channel, &reviewer, "reviewer", true)
            .unwrap();
        store
            .human_decide_evidence(&reviewer, &channel, &req.id, 1, "d", &answer, &source)
            .unwrap();
        assert!(
            store
                .human_evidence_decision_authorized(&owner, &channel, &req.id, &source)
                .unwrap()
        );
    }
}
