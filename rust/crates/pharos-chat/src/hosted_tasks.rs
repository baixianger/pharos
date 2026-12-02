//! Tenant task and Node operation ledger, stored beside canonical chat tables.
use crate::{ChatActor, ChatError, SqliteChatStore};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

type Result<T> = std::result::Result<T, ChatError>;
/// Invalid input, a definite authorization denial, and task conflicts reject before commit.
/// Store and commit failures remain ambiguous to an external coordinator.
#[derive(Debug)]
pub enum TaskCreateError {
    Rejected(ChatError),
    Unknown(ChatError),
}
impl From<ChatError> for TaskCreateError {
    fn from(error: ChatError) -> Self { Self::Unknown(error) }
}
impl From<rusqlite::Error> for TaskCreateError {
    fn from(error: rusqlite::Error) -> Self { Self::Unknown(error.into()) }
}
/// A rejection proves this call did not dispatch; storage and replay errors are ambiguous.
#[derive(Debug)]
pub enum TaskDispatchError {
    Rejected(ChatError),
    Unknown(ChatError),
}
impl From<ChatError> for TaskDispatchError {
    fn from(error: ChatError) -> Self { Self::Unknown(error) }
}
impl From<rusqlite::Error> for TaskDispatchError {
    fn from(error: rusqlite::Error) -> Self { Self::Unknown(error.into()) }
}
fn conflict() -> ChatError {
    ChatError::Conflict("stale or conflicting operation".into())
}
fn not_found() -> ChatError {
    ChatError::NotFound("resource".into())
}
fn valid(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n
}
fn now() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| ChatError::Store(e.to_string()))?
        .as_secs() as i64)
}
fn auth(c: &Connection, actor: &ChatActor, channel: &str, review: bool) -> Result<()> {
    let role:Option<String>=c.query_row("SELECT r.role FROM hosted_roles r JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key WHERE r.channel_id=?1 AND r.member_key=?2 AND m.deleted=0",params![channel,actor.member_key()],|r|r.get(0)).optional()?;
    match role.as_deref() {
        Some("owner" | "reviewer") => Ok(()),
        Some("member") if !review => Ok(()),
        _ => Err(not_found()),
    }
}
fn event(
    c: &Connection,
    channel: &str,
    kind: &str,
    entity: &str,
    version: i64,
    origin: Option<&str>,
) -> Result<()> {
    c.execute(
        "INSERT INTO hosted_outbox(channel_id,event_kind,entity_id,origin_actor,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![channel, kind, format!("{entity}:{version}"), origin, now()?],
    )?;
    Ok(())
}
fn expire_channel(c: &Connection, channel: &str) -> Result<()> {
    let expired: Vec<(String, i64, String)> = {
        let mut q=c.prepare("SELECT t.thread_id,t.revision,t.state FROM hosted_tasks t WHERE t.channel_id=?1 AND t.state IN ('running','cancel_requested') AND EXISTS(SELECT 1 FROM hosted_attempts a WHERE a.thread_id=t.thread_id AND a.state='started' AND a.lease_expires<?2)")?;
        let rows = q.query_map(params![channel, now()?], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (thread, revision, state) in expired {
        c.execute(
            "UPDATE hosted_attempts SET state='uncertain' WHERE thread_id=?1 AND state='started'",
            [&thread],
        )?;
        c.execute(
            "UPDATE hosted_tasks SET state=CASE WHEN state='cancel_requested' THEN state ELSE 'uncertain' END,revision=CASE WHEN state='cancel_requested' THEN revision ELSE revision+1 END WHERE thread_id=?1",
            [&thread],
        )?;
        event(c, channel, "task_uncertain", &thread, revision + i64::from(state != "cancel_requested"), None)?;
    }
    Ok(())
}
fn replay(
    c: &Connection,
    actor: &str,
    key: &str,
    kind: &str,
    payload: &str,
) -> Result<Option<String>> {
    if !valid(key, 256) {
        return Err(ChatError::InvalidRequest("idempotency key".into()));
    }
    let row: Option<(String, String, String)> = c
        .query_row(
            "SELECT kind,payload,result_id FROM hosted_operations WHERE actor=?1 AND key=?2",
            params![actor, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((k, p, id)) if k == kind && p == payload => Ok(Some(id)),
        _ => Err(conflict()),
    }
}
fn record(
    c: &Connection,
    actor: &str,
    key: &str,
    kind: &str,
    payload: &str,
    id: &str,
) -> Result<()> {
    c.execute(
        "INSERT INTO hosted_operations VALUES(?1,?2,?3,?4,?5)",
        params![actor, key, kind, payload, id],
    )?;
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedTask {
    pub thread_id: String,
    pub channel_id: String,
    pub objective: String,
    pub state: String,
    pub revision: i64,
    pub result: Option<String>,
    pub review_policy: String,
    pub cancel_status: Option<String>,
    /// Derived from the durable operation and outbox records; older records may be absent.
    pub author: Option<String>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub attempts: Vec<serde_json::Value>,
    pub reviews: Vec<serde_json::Value>,
}
impl HostedTask {
    pub fn result_digest(&self) -> Option<String> {
        self.result
            .as_ref()
            .map(|v| format!("{:x}", Sha256::digest(v.as_bytes())))
    }
}
fn task_details(c: &Connection, task: &mut HostedTask) -> Result<()> {
    task.author = c.query_row("SELECT actor FROM hosted_operations WHERE kind='task' AND result_id=?1 ORDER BY rowid LIMIT 1", [&task.thread_id], |r| r.get(0)).optional()?;
    (task.created_at, task.updated_at) = c.query_row("SELECT CAST(MIN(CASE WHEN event_kind='task_created' THEN created_at END) AS INTEGER),CAST(MAX(created_at) AS INTEGER) FROM hosted_outbox WHERE channel_id=?1 AND substr(entity_id,1,length(?2)+1)=?2||':'", params![task.channel_id, task.thread_id], |r| Ok((r.get(0)?,r.get(1)?)))?;
    let mut q = c.prepare("SELECT a.operation_id,a.node_id,a.grant_id,a.grant_revision,a.session_ref,a.project_ref,a.state,a.lease_epoch,(SELECT actor FROM hosted_operations WHERE kind='dispatch' AND result_id=a.operation_id LIMIT 1) FROM hosted_attempts a WHERE a.thread_id=?1 ORDER BY a.rowid")?;
    task.attempts = q.query_map([&task.thread_id], |r| Ok(serde_json::json!({"operationId":r.get::<_,String>(0)?,"nodeId":r.get::<_,String>(1)?,"grantId":r.get::<_,String>(2)?,"grantRevision":r.get::<_,i64>(3)?,"sessionRef":r.get::<_,String>(4)?,"projectRef":r.get::<_,Option<String>>(5)?,"state":r.get::<_,String>(6)?,"leaseEpoch":r.get::<_,i64>(7)?,"dispatcher":r.get::<_,Option<String>>(8)?})))?.collect::<rusqlite::Result<_>>()?;
    let mut q = c.prepare("SELECT id,revision,result_digest,actor,approved FROM hosted_reviews WHERE thread_id=?1 ORDER BY revision")?;
    task.reviews = q.query_map([&task.thread_id], |r| Ok(serde_json::json!({"id":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)?,"resultDigest":r.get::<_,String>(2)?,"reviewer":r.get::<_,String>(3)?,"approved":r.get::<_,bool>(4)?})))?.collect::<rusqlite::Result<_>>()?;
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedGrant {
    pub id: String,
    pub node_id: String,
    pub owner_principal: String,
    pub member_key: String,
    pub channel_id: String,
    pub session_ref: String,
    pub project_ref: Option<String>,
    pub allowed_operations: Vec<String>,
    pub expires: i64,
    pub revision: i64,
    pub enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedCommand {
    pub operation_id: String,
    pub thread_id: String,
    pub channel_id: String,
    pub node_id: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub session_ref: String,
    pub project_ref: Option<String>,
    pub lease_epoch: i64,
    pub lease_expires: i64,
    pub objective: String,
}
impl SqliteChatStore {
    /// Read cancellation only for the current, unexpired started lease and its
    /// Node owner. The task revision fences the worker's interrupt intent.
    pub fn hosted_pending_cancellations(&self, node: &str, owner: &ChatActor) -> Result<Vec<String>> {
        let c = self.lock()?;
        let mut q = c.prepare("SELECT a.operation_id FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key WHERE a.node_id=?1 AND g.member_key=?2 AND m.deleted=0 AND g.enabled=1 AND g.expires>?3 AND g.revision=a.grant_revision AND a.state IN ('started','uncertain') AND t.state='cancel_requested'")?;
        let rows = q.query_map(params![node, owner.member_key(), now()?], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>().map_err(Into::into)
    }
    pub fn hosted_cancel_control(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
    ) -> Result<Option<i64>> {
        let c = self.lock()?;
        let row: Option<(String, i64, i64, String)> = c.query_row(
            "SELECT t.state,t.revision,a.lease_expires,a.state FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key WHERE a.operation_id=?1 AND a.node_id=?2 AND a.lease_epoch=?3 AND g.member_key=?4 AND m.deleted=0 AND g.enabled=1 AND g.expires>?5 AND g.revision=a.grant_revision",
            params![op,node,epoch,owner.member_key(),now()?], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        ).optional()?;
        let (task, revision, _expiry, state) = row.ok_or_else(not_found)?;
        if !matches!(state.as_str(), "started" | "uncertain") {
            return Err(conflict());
        }
        Ok((task == "cancel_requested").then_some(revision))
    }
    pub fn hosted_cancel_report(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        revision: i64,
        status: &str,
    ) -> Result<()> {
        if !matches!(status, "unsupported" | "uncertain" | "not_authorized") {
            return Err(ChatError::InvalidRequest("cancel report".into()));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String,String,i64,String,i64,i64)> = tx.query_row(
            "SELECT a.thread_id,a.channel_id,a.lease_epoch,a.state,a.lease_expires,t.revision FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key WHERE a.operation_id=?1 AND a.node_id=?2 AND g.member_key=?3 AND m.deleted=0 AND g.enabled=1 AND g.expires>?4 AND g.revision=a.grant_revision AND t.state='cancel_requested'",
            params![op,node,owner.member_key(),now()?], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))
        ).optional()?;
        let (thread, channel, current, state, _expires, current_revision) =
            row.ok_or_else(not_found)?;
        if current != epoch
            || !matches!(state.as_str(), "started" | "uncertain")
            || current_revision != revision
        {
            return Err(conflict());
        }
        let old: Option<(i64,i64,String)>=tx.query_row("SELECT lease_epoch,cancel_revision,status FROM hosted_cancel_reports WHERE operation_id=?1",[op],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some(existing) = old {
            if existing != (epoch, revision, status.to_owned()) {
                return Err(conflict());
            }
            return Ok(());
        }
        tx.execute("INSERT INTO hosted_cancel_reports(operation_id,lease_epoch,cancel_revision,status) VALUES(?1,?2,?3,?4)",params![op,epoch,revision,status])?;
        event(
            &tx,
            &channel,
            "task_cancel_reported",
            &thread,
            revision,
            None,
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn hosted_create_task(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        objective: &str,
        policy: &str,
    ) -> Result<HostedTask> {
        self.hosted_create_task_classified(actor, channel, thread, key, objective, policy)
            .map_err(|error| match error { TaskCreateError::Rejected(e) | TaskCreateError::Unknown(e) => e })
    }
    pub fn hosted_create_task_classified(
        &self, actor: &ChatActor, channel: &str, thread: &str, key: &str,
        objective: &str, policy: &str,
    ) -> std::result::Result<HostedTask, TaskCreateError> {
        if !valid(objective, 16384)
            || !matches!(policy, "required" | "none")
            || (actor.kind == crate::ChatActorKind::Agent && policy != "required")
        {
            return Err(TaskCreateError::Rejected(ChatError::InvalidRequest("task".into())));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false).map_err(|error| match error {
            ChatError::NotFound(_) => TaskCreateError::Rejected(error),
            _ => TaskCreateError::Unknown(error),
        })?;
        let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2 AND status='open')",params![thread,channel],|r|r.get(0))?;
        if !exists {
            return Err(TaskCreateError::Rejected(not_found()));
        }
        let key_actor = actor.member_key();
        let payload = serde_json::json!([channel, thread, objective, policy]).to_string();
        if replay(&tx, &key_actor, key, "task", &payload)?.is_none() {
            if tx.execute(
                "INSERT OR IGNORE INTO hosted_tasks VALUES(?1,?2,?3,'ready',1,NULL,?4)",
                params![thread, channel, objective, policy],
            )? != 1
            {
                return Err(TaskCreateError::Rejected(conflict()));
            }
            record(&tx, &key_actor, key, "task", &payload, thread)?;
            event(&tx, channel, "task_created", thread, 1, Some(&key_actor))?;
        }
        tx.commit()?;
        drop(c);
        self.hosted_task(actor, channel, thread).map_err(TaskCreateError::Unknown)
    }
    pub fn hosted_task(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
    ) -> Result<HostedTask> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false)?;
        expire_channel(&tx, channel)?;
        let task=tx.query_row("SELECT t.thread_id,t.channel_id,t.objective,t.state,t.revision,t.result,t.review_policy,CASE WHEN t.state='cancel_requested' THEN (SELECT r.status FROM hosted_cancel_reports r JOIN hosted_attempts a ON a.operation_id=r.operation_id WHERE a.thread_id=t.thread_id AND r.cancel_revision=t.revision ORDER BY a.rowid DESC LIMIT 1) END FROM hosted_tasks t WHERE t.thread_id=?1 AND t.channel_id=?2",params![thread,channel],|r|Ok(HostedTask{thread_id:r.get(0)?,channel_id:r.get(1)?,objective:r.get(2)?,state:r.get(3)?,revision:r.get(4)?,result:r.get(5)?,review_policy:r.get(6)?,cancel_status:r.get(7)?,author:None,created_at:None,updated_at:None,attempts:vec![],reviews:vec![]})).optional()?.ok_or_else(not_found)?;
        let mut task = task;
        task_details(&tx, &mut task)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn hosted_publish_grant(&self, owner: &ChatActor, g: &HostedGrant) -> Result<()> {
        if owner.kind != crate::ChatActorKind::User
            || owner.actor_id != owner.owner_principal_id
            || owner.member_key() != g.member_key
            || owner.owner_principal_id != g.owner_principal
            || !valid(&g.id, 256)
            || !valid(&g.node_id, 256)
            || !valid(&g.session_ref, 512)
            || !valid_grant_operations(&g.allowed_operations)
            || g.revision < 1
            || (g.enabled && g.expires <= now()?)
        {
            return Err(ChatError::InvalidRequest("grant".into()));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 5
            && g.allowed_operations
                .iter()
                .any(|op| op == "desktop.control")
        {
            return Err(ChatError::InvalidRequest(
                "desktop.control requires collaboration schema v5".into(),
            ));
        }
        auth(&tx, owner, &g.channel_id, false)?;
        let existing:Option<(String,String,String,String,Option<String>,i64,i64,bool)>=tx.query_row("SELECT owner_principal,member_key,channel_id,session_ref,project_ref,expires,revision,enabled FROM hosted_grants WHERE node_id=?1 AND id=?2",params![g.node_id,g.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let desktop: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM hosted_grant_desktop WHERE node_id=?1 AND grant_id=?2)",
            params![g.node_id, g.id],
            |r| r.get(0),
        )?;
        let wants_desktop = g
            .allowed_operations
            .iter()
            .any(|op| op == "desktop.control");
        if let Some((p, m, c, s, project, expires, rev, enabled)) = existing {
            if p != g.owner_principal
                || m != g.member_key
                || c != g.channel_id
                || g.revision < rev
                || (g.revision == rev
                    && (s != g.session_ref
                        || project != g.project_ref
                        || expires != g.expires
                        || enabled != g.enabled
                        || desktop != wants_desktop))
            {
                return Err(conflict());
            }
            if g.revision == rev {
                return Ok(());
            }
        }
        tx.execute("INSERT INTO hosted_grants VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(node_id,id) DO UPDATE SET session_ref=excluded.session_ref,project_ref=excluded.project_ref,expires=excluded.expires,revision=excluded.revision,enabled=excluded.enabled",params![g.id,g.node_id,g.owner_principal,g.member_key,g.channel_id,g.session_ref,g.project_ref,g.expires,g.revision,g.enabled])?;
        tx.execute(
            "DELETE FROM hosted_grant_desktop WHERE node_id=?1 AND grant_id=?2",
            params![g.node_id, g.id],
        )?;
        if wants_desktop {
            tx.execute(
                "INSERT INTO hosted_grant_desktop(node_id,grant_id) VALUES(?1,?2)",
                params![g.node_id, g.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Read a previously committed operation without dispatching. A missing
    /// receipt is a point-in-time observation, not proof of noncommit.
    pub fn hosted_dispatch_receipt(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        node: &str,
        grant: &str,
        expected: i64,
    ) -> Result<Option<String>> {
        if expected <= 0 {
            return Err(ChatError::InvalidRequest("revision".into()));
        }
        let mut c = self.lock()?;
        let tx = c.transaction()?;
        auth(&tx, actor, channel, false)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM hosted_tasks WHERE thread_id=?1 AND channel_id=?2)",
            params![thread, channel],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(not_found());
        }
        let payload = serde_json::json!([channel, thread, node, grant, expected]).to_string();
        replay(&tx, &actor.member_key(), key, "dispatch", &payload)
    }
    pub fn hosted_dispatch(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        node: &str,
        grant: &str,
        expected: i64,
    ) -> Result<String> {
        self.hosted_dispatch_classified(actor, channel, thread, key, node, grant, expected)
            .map_err(|error| match error { TaskDispatchError::Rejected(e) | TaskDispatchError::Unknown(e) => e })
    }
    /// `expected` is the task revision, independent of the grant revision.
    pub fn hosted_dispatch_classified(
        &self, actor: &ChatActor, channel: &str, thread: &str, key: &str,
        node: &str, grant: &str, expected: i64,
    ) -> std::result::Result<String, TaskDispatchError> {
        if expected <= 0 {
            return Err(TaskDispatchError::Rejected(ChatError::InvalidRequest("revision".into())));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false).map_err(|error| match error {
            ChatError::NotFound(_) => TaskDispatchError::Rejected(error),
            _ => TaskDispatchError::Unknown(error),
        })?;
        let ak = actor.member_key();
        let payload = serde_json::json!([channel, thread, node, grant, expected]).to_string();
        if let Some(id) = replay(&tx, &ak, key, "dispatch", &payload)? {
            return Ok(id);
        }
        let g:Option<(String,String,Option<String>,i64,i64,bool)>=tx.query_row("SELECT member_key,session_ref,project_ref,expires,revision,enabled FROM hosted_grants WHERE node_id=?1 AND id=?2 AND channel_id=?3",params![node,grant,channel],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        let (member, session, project, expires, revision, enabled) = g.ok_or_else(|| TaskDispatchError::Rejected(not_found()))?;
        let member_active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM channel_memberships WHERE channel_id=?1 AND member_id=?2 AND deleted=0)",params![channel,member],|r|r.get(0))?;
        if !enabled || !member_active || expires <= now()? {
            return Err(TaskDispatchError::Rejected(conflict()));
        }
        if tx.execute("UPDATE hosted_tasks SET state='queued',revision=revision+1 WHERE thread_id=?1 AND channel_id=?2 AND revision=?3 AND state='ready'",params![thread,channel,expected])?!=1{return Err(TaskDispatchError::Rejected(conflict()))}
        let op = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO hosted_attempts VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'queued',0,0,NULL)",
            params![op, thread, channel, node, grant, revision, session, project],
        )?;
        record(&tx, &ak, key, "dispatch", &payload, &op)?;
        event(&tx, channel, "task_queued", thread, expected + 1, Some(&ak))?;
        tx.commit()?;
        Ok(op)
    }
}
impl SqliteChatStore {
    /// The Node identity and its owner's membership instance are verified by the transport.
    pub fn hosted_claim(&self, node: &str, owner: &ChatActor) -> Result<Option<HostedCommand>> {
        self.hosted_claim_filtered(node, owner, None, &[])
    }
    pub fn hosted_claim_filtered(&self, node: &str, owner: &ChatActor, grant: Option<&str>, excluded: &[String]) -> Result<Option<HostedCommand>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let t = now()?;
        // Expired external starts are never re-leased.
        let expired: Vec<(String, String, i64, String)> = {
            let mut q=tx.prepare("SELECT a.thread_id,a.channel_id,t.revision,t.state FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id WHERE a.node_id=?1 AND a.state='started' AND a.lease_expires<?2 AND g.member_key=?3")?;
            let rows = q.query_map(params![node, t, owner.member_key()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (thread, channel, revision, state) in expired {
            tx.execute(
                "UPDATE hosted_tasks SET state=CASE WHEN state='cancel_requested' THEN state ELSE 'uncertain' END,revision=CASE WHEN state='cancel_requested' THEN revision ELSE revision+1 END WHERE thread_id=?1",
                [&thread],
            )?;
            event(&tx, &channel, "task_uncertain", &thread, revision + i64::from(state != "cancel_requested"), None)?;
        }
        tx.execute("UPDATE hosted_attempts SET state='uncertain' WHERE node_id=?1 AND state='started' AND lease_expires<?2 AND EXISTS(SELECT 1 FROM hosted_grants g WHERE g.node_id=hosted_attempts.node_id AND g.id=hosted_attempts.grant_id AND g.member_key=?3)",params![node,t,owner.member_key()])?;
        let op:Option<String>=tx.query_row("SELECT a.operation_id FROM hosted_attempts a JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key JOIN hosted_tasks t ON t.thread_id=a.thread_id WHERE t.state='queued' AND a.node_id=?1 AND g.member_key=?3 AND m.deleted=0 AND g.enabled=1 AND g.expires>?2 AND g.revision=a.grant_revision AND (a.state='queued' OR (a.state='leased' AND a.lease_expires<?2)) AND (?4 IS NULL OR a.grant_id=?4) AND NOT EXISTS (SELECT 1 FROM hosted_attempts busy WHERE busy.operation_id!=a.operation_id AND busy.node_id=a.node_id AND busy.session_ref=a.session_ref AND (busy.state IN ('started','uncertain') OR (busy.state='leased' AND busy.lease_expires>=?2))) AND a.grant_id NOT IN (SELECT value FROM json_each(?5)) ORDER BY a.rowid LIMIT 1",params![node,t,owner.member_key(),grant,serde_json::to_string(excluded).unwrap()],|r|r.get(0)).optional()?;
        let Some(op) = op else {
            tx.commit()?;
            return Ok(None);
        };
        tx.execute("UPDATE hosted_attempts SET state='leased',lease_epoch=lease_epoch+1,lease_expires=?2 WHERE operation_id=?1",params![op,t+60])?;
        let cmd=tx.query_row("SELECT a.operation_id,a.thread_id,a.channel_id,a.node_id,a.grant_id,a.grant_revision,a.session_ref,a.project_ref,a.lease_epoch,a.lease_expires,t.objective FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id WHERE a.operation_id=?1",[&op],|r|Ok(HostedCommand{operation_id:r.get(0)?,thread_id:r.get(1)?,channel_id:r.get(2)?,node_id:r.get(3)?,grant_id:r.get(4)?,grant_revision:r.get(5)?,session_ref:r.get(6)?,project_ref:r.get(7)?,lease_epoch:r.get(8)?,lease_expires:r.get(9)?,objective:r.get(10)?}))?;
        tx.commit()?;
        Ok(Some(cmd))
    }
    pub fn hosted_receipt(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        kind: &str,
        result: Option<&str>,
    ) -> Result<i64> {
        self.hosted_receipt_with_cancel_revision(node, owner, op, epoch, kind, result, None)
    }
    pub fn hosted_receipt_with_cancel_revision(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        kind: &str,
        result: Option<&str>,
        cancel_revision: Option<i64>,
    ) -> Result<i64> {
        if !matches!(
            kind,
            "started" | "completed" | "failed" | "uncertain" | "cancelled"
        ) || result.is_some_and(|v| v.len() > 16384)
            || (kind == "started" && result.is_some())
            || (matches!(kind, "completed" | "failed") && result.is_none())
            || (kind != "cancelled" && cancel_revision.is_some())
        {
            return Err(ChatError::InvalidRequest("receipt".into()));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row:Option<(String,String,i64,i64,String,Option<String>,i64,String)>=tx.query_row("SELECT a.thread_id,a.channel_id,a.lease_epoch,a.lease_expires,a.state,a.result,t.revision,t.review_policy FROM hosted_attempts a JOIN hosted_tasks t ON t.thread_id=a.thread_id JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id WHERE a.operation_id=?1 AND a.node_id=?2 AND g.member_key=?3",params![op,node,owner.member_key()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let (thread, channel, current, expires, state, old, revision, policy) =
            row.ok_or_else(not_found)?;
        if current != epoch {
            return Err(conflict());
        }
        if state == "uncertain" && kind == "uncertain" {
            if old.is_none() {
                tx.execute(
                    "UPDATE hosted_attempts SET result=?2 WHERE operation_id=?1",
                    params![op, result],
                )?;
                tx.commit()?;
                return Ok(expires);
            }
            return if old.as_deref() == result {
                Ok(expires)
            } else {
                Err(conflict())
            };
        }
        if state == kind && old.as_deref() == result {
            if kind == "cancelled"
                && (cancel_revision != revision.checked_sub(1) || result.is_some())
            {
                return Err(conflict());
            }
            if kind == "started" && expires < now()? {
                return Err(conflict());
            }
            return Ok(expires);
        }
        if kind == "cancelled" {
            let task_state: String = tx.query_row(
                "SELECT state FROM hosted_tasks WHERE thread_id=?1",
                [&thread],
                |r| r.get(0),
            )?;
            if task_state != "cancel_requested"
                || cancel_revision != Some(revision)
                || result.is_some()
            {
                return Err(conflict());
            }
        }
        // Started work is never re-leased. A durable terminal receipt from the
        // same epoch remains authoritative after a worker restart or lease expiry.
        let terminal_after_start = matches!(kind, "completed" | "failed" | "cancelled")
            && (state == "started"
                || (state == "uncertain"
                    && matches!(old.as_deref(), None | Some("outcome_unknown"))));
        if (expires < now()?
            && !(kind == "uncertain" && state == "started")
            && !terminal_after_start)
            || !((state == "leased" && kind == "started")
                || terminal_after_start
                || (state == "started" && matches!(kind, "uncertain" | "cancelled")))
        {
            return Err(conflict());
        }
        if kind == "started" {
            let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM hosted_attempts a JOIN hosted_grants g ON g.node_id=a.node_id AND g.id=a.grant_id JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key JOIN hosted_tasks t ON t.thread_id=a.thread_id WHERE t.state='queued' AND a.operation_id=?1 AND m.deleted=0 AND g.enabled=1 AND g.expires>?2 AND g.revision=a.grant_revision)",params![op,now()?],|r|r.get(0))?;
            if !allowed {
                return Err(conflict());
            }
        }
        let target = match kind {
            "started" => "running",
            "completed" if policy == "none" => "completed",
            "completed" => "awaiting_review",
            "uncertain" => "uncertain",
            "cancelled" => "cancelled",
            _ => "failed",
        };
        let deadline = if kind == "started" {
            now()? + 600
        } else {
            expires
        };
        tx.execute(
            "UPDATE hosted_attempts SET state=?2,result=?3,lease_expires=?4 WHERE operation_id=?1",
            params![op, kind, result, deadline],
        )?;
        // An unknown execution outcome does not revoke a pending interrupt.
        // Keep its revision stable so the Node can still acknowledge that request.
        let preserve_cancel = kind == "uncertain" && tx.query_row(
            "SELECT state='cancel_requested' FROM hosted_tasks WHERE thread_id=?1",
            [&thread], |r| r.get::<_, bool>(0),
        )?;
        if !preserve_cancel {
            tx.execute(
                "UPDATE hosted_tasks SET state=?2,result=?3,revision=revision+1 WHERE thread_id=?1",
                params![thread, target, result],
            )?;
        }
        event(&tx, &channel, "task_state", &thread, revision + i64::from(!preserve_cancel), None)?;
        tx.commit()?;
        Ok(deadline)
    }
    pub fn hosted_review(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        revision: i64,
        digest: &str,
        approve: bool,
    ) -> Result<()> {
        if actor.kind != crate::ChatActorKind::User {
            return Err(not_found());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, true)?;
        let prior:Option<(String,String,bool)>=tx.query_row("SELECT r.result_digest,r.actor,r.approved FROM hosted_reviews r JOIN hosted_tasks t ON t.thread_id=r.thread_id WHERE t.channel_id=?1 AND r.thread_id=?2 AND r.revision=?3",params![channel,thread,revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((old_digest, old_actor, old_approval)) = prior {
            return if old_digest == digest
                && old_actor == actor.member_key()
                && old_approval == approve
            {
                Ok(())
            } else {
                Err(conflict())
            };
        }
        let result:Option<String>=tx.query_row("SELECT result FROM hosted_tasks WHERE channel_id=?1 AND thread_id=?2 AND revision=?3 AND state='awaiting_review'",params![channel,thread,revision],|r|r.get(0)).optional()?.flatten();
        let result = result.ok_or_else(conflict)?;
        let expected = format!("{:x}", Sha256::digest(result.as_bytes()));
        if expected != digest {
            return Err(conflict());
        }
        let state = if approve { "completed" } else { "ready" };
        if tx.execute("UPDATE hosted_tasks SET state=?4,revision=revision+1 WHERE channel_id=?1 AND thread_id=?2 AND revision=?3 AND state='awaiting_review'",params![channel,thread,revision,state])?!=1{return Err(conflict())}
        tx.execute(
            "INSERT INTO hosted_reviews VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                Uuid::new_v4().to_string(),
                thread,
                revision,
                digest,
                actor.member_key(),
                approve
            ],
        )?;
        event(
            &tx,
            channel,
            "task_reviewed",
            thread,
            revision + 1,
            Some(&actor.member_key()),
        )?;
        tx.commit()?;
        Ok(())
    }
}
impl SqliteChatStore {
    pub fn hosted_grant(&self, node: &str, id: &str) -> Result<HostedGrant> {
        let c = self.lock()?;
        c.query_row("SELECT id,node_id,owner_principal,member_key,channel_id,session_ref,project_ref,expires,revision,enabled,EXISTS(SELECT 1 FROM hosted_grant_desktop d WHERE d.node_id=hosted_grants.node_id AND d.grant_id=hosted_grants.id) FROM hosted_grants WHERE node_id=?1 AND id=?2",params![node,id],|r|Ok(HostedGrant{id:r.get(0)?,node_id:r.get(1)?,owner_principal:r.get(2)?,member_key:r.get(3)?,channel_id:r.get(4)?,session_ref:r.get(5)?,project_ref:r.get(6)?,expires:r.get(7)?,revision:r.get(8)?,enabled:r.get(9)?,allowed_operations:grant_operations(r.get(10)?)})).optional()?.ok_or_else(not_found)
    }
    pub fn hosted_execution_targets(
        &self,
        actor: &ChatActor,
        channel: &str,
    ) -> Result<Vec<HostedGrant>> {
        let c = self.lock()?;
        auth(&c, actor, channel, false)?;
        let mut q=c.prepare("SELECT g.id,g.node_id,g.owner_principal,g.member_key,g.channel_id,g.session_ref,g.project_ref,g.expires,g.revision,g.enabled,EXISTS(SELECT 1 FROM hosted_grant_desktop d WHERE d.node_id=g.node_id AND d.grant_id=g.id) FROM hosted_grants g JOIN channel_memberships m ON m.channel_id=g.channel_id AND m.member_id=g.member_key WHERE g.channel_id=?1 AND m.deleted=0 AND g.enabled=1 AND g.expires>?2 ORDER BY g.node_id,g.id")?;
        let rows = q.query_map(params![channel, now()?], |r| {
            Ok(HostedGrant {
                id: r.get(0)?,
                node_id: r.get(1)?,
                owner_principal: r.get(2)?,
                member_key: r.get(3)?,
                channel_id: r.get(4)?,
                session_ref: r.get(5)?,
                project_ref: r.get(6)?,
                expires: r.get(7)?,
                revision: r.get(8)?,
                enabled: r.get(9)?,
                allowed_operations: grant_operations(r.get(10)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
impl SqliteChatStore {
    /// Internal lookup only. Every resulting operation must still authorize the
    /// actor against this exact channel in its own transaction.
    pub fn hosted_thread_channel(&self, thread: &str) -> Result<String> {
        let c = self.lock()?;
        c.query_row(
            "SELECT channel_id FROM chat_threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(not_found)
    }
}
impl SqliteChatStore {
    pub fn hosted_tasks(&self, actor: &ChatActor, channel: &str) -> Result<Vec<HostedTask>> {
        let mut result = Vec::new();
        let mut before: Option<String> = None;
        loop {
            let page = self.hosted_tasks_page(actor, channel, None, before.as_deref(), 100)?;
            if page.len() < 100 { result.extend(page); break; }
            before = page.last().map(|task| task.thread_id.clone());
            result.extend(page);
        }
        Ok(result)
    }
    pub fn hosted_tasks_page(&self, actor: &ChatActor, channel: &str, state: Option<&str>, before: Option<&str>, limit: u32) -> Result<Vec<HostedTask>> {
        if !(1..=100).contains(&limit) || state.is_some_and(|s| !matches!(s, "ready" | "queued" | "running" | "awaiting_review" | "uncertain" | "cancel_requested" | "completed" | "failed" | "cancelled")) { return Err(ChatError::InvalidRequest("task page".into())); }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false)?;
        expire_channel(&tx, channel)?;
        let cursor: Option<i64> = match before { Some(id) => Some(tx.query_row("SELECT rowid FROM hosted_tasks WHERE channel_id=?1 AND thread_id=?2",params![channel,id],|r|r.get(0)).optional()?.ok_or_else(|| ChatError::InvalidRequest("task cursor".into()))?), None => None };
        let mut q=tx.prepare("SELECT t.thread_id,t.channel_id,t.objective,t.state,t.revision,t.result,t.review_policy,CASE WHEN t.state='cancel_requested' THEN (SELECT r.status FROM hosted_cancel_reports r JOIN hosted_attempts a ON a.operation_id=r.operation_id WHERE a.thread_id=t.thread_id AND r.cancel_revision=t.revision ORDER BY a.rowid DESC LIMIT 1) END FROM hosted_tasks t WHERE t.channel_id=?1 AND (?2 IS NULL OR t.state=?2) AND (?3 IS NULL OR t.rowid<?3) ORDER BY t.rowid DESC LIMIT ?4")?;
        let rows = q.query_map(params![channel,state,cursor,limit], |r| {
            Ok(HostedTask {
                thread_id: r.get(0)?,
                channel_id: r.get(1)?,
                objective: r.get(2)?,
                state: r.get(3)?,
                revision: r.get(4)?,
                result: r.get(5)?,
                review_policy: r.get(6)?,
                cancel_status: r.get(7)?,
                author: None, created_at: None, updated_at: None, attempts: vec![], reviews: vec![],
            })
        })?;
        let mut tasks: Vec<HostedTask> = rows.collect::<rusqlite::Result<_>>()?;
        drop(q);
        for task in &mut tasks { task_details(&tx, task)?; }
        tx.commit()?;
        Ok(tasks)
    }
}

impl SqliteChatStore {
    /// Stable per-actor cursor. The actor is resolved by the live authorization adapter.
    pub fn hosted_pending_events(
        &self,
        actor: &ChatActor,
        channel: &str,
        limit: u32,
    ) -> Result<Vec<crate::HostedEvent>> {
        let c = self.lock()?;
        auth(&c, actor, channel, false)?;
        let cursor:i64=c.query_row("SELECT sequence FROM hosted_outbox_cursors WHERE channel_id=?1 AND consumer_key=?2",params![channel,actor.member_key()],|r|r.get(0)).optional()?.unwrap_or(0);
        let mut q=c.prepare("SELECT sequence,channel_id,event_kind,entity_id FROM hosted_outbox WHERE channel_id=?1 AND sequence>?2 AND (origin_actor IS NULL OR origin_actor!=?4) ORDER BY sequence LIMIT ?3")?;
        let rows = q.query_map(
            params![channel, cursor, limit.clamp(1, 100), actor.member_key()],
            |r| {
                Ok(crate::HostedEvent {
                    sequence: r.get(0)?,
                    channel_id: r.get(1)?,
                    kind: r.get(2)?,
                    entity_id: r.get(3)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Advance only over the next event; coordinator enqueue must already be durable.
    pub fn hosted_ack_event(&self, actor: &ChatActor, channel: &str, sequence: i64) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false)?;
        let key = actor.member_key();
        let cursor:i64=tx.query_row("SELECT sequence FROM hosted_outbox_cursors WHERE channel_id=?1 AND consumer_key=?2",params![channel,key],|r|r.get(0)).optional()?.unwrap_or(0);
        if sequence <= cursor {
            return Ok(());
        }
        let next:Option<i64>=tx.query_row("SELECT sequence FROM hosted_outbox WHERE channel_id=?1 AND sequence>?2 AND (origin_actor IS NULL OR origin_actor!=?3) ORDER BY sequence LIMIT 1",params![channel,cursor,key],|r|r.get(0)).optional()?;
        if next != Some(sequence) {
            return Err(conflict());
        }
        tx.execute("INSERT INTO hosted_outbox_cursors VALUES(?1,?2,?3) ON CONFLICT(channel_id,consumer_key) DO UPDATE SET sequence=excluded.sequence",params![channel,key,sequence])?;
        tx.commit()?;
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedReview {
    pub id: String,
    pub thread_id: String,
    pub revision: i64,
    pub result_digest: String,
    pub actor_id: String,
    pub owner_principal_id: String,
    pub approved: bool,
}
impl SqliteChatStore {
    /// Return a review only while it still describes the current task result.
    pub fn hosted_review_record(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        revision: i64,
        digest: &str,
    ) -> Result<HostedReview> {
        let c = self.lock()?;
        auth(&c, actor, channel, false)?;
        let row:Option<(String,String,String,bool,String,String)>=c.query_row("SELECT r.id,r.result_digest,r.actor,r.approved,a.actor_id,a.owner_principal_id FROM hosted_reviews r JOIN hosted_tasks t ON t.thread_id=r.thread_id JOIN hosted_actors a ON a.member_key=r.actor WHERE t.channel_id=?1 AND r.thread_id=?2 AND r.revision=?3 AND t.revision=?3+1 AND t.state IN ('completed','ready') AND a.kind='user'",params![channel,thread,revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        let (id, stored, _actor, approved, actor_id, owner_principal_id) =
            row.ok_or_else(not_found)?;
        if stored != digest {
            return Err(conflict());
        }
        let result: Option<String> = c.query_row(
            "SELECT result FROM hosted_tasks WHERE channel_id=?1 AND thread_id=?2",
            params![channel, thread],
            |r| r.get(0),
        )?;
        let result = result.ok_or_else(conflict)?;
        if format!("{:x}", Sha256::digest(result.as_bytes())) != digest {
            return Err(conflict());
        }
        Ok(HostedReview {
            id,
            thread_id: thread.into(),
            revision,
            result_digest: stored,
            actor_id,
            owner_principal_id,
            approved,
        })
    }
}

impl SqliteChatStore {
    /// Request cancellation without claiming that an external provider stopped.
    pub fn hosted_cancel(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        expected: i64,
    ) -> Result<HostedTask> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        auth(&tx, actor, channel, false)?;
        let state:Option<String>=tx.query_row("SELECT state FROM hosted_tasks WHERE channel_id=?1 AND thread_id=?2 AND revision=?3",params![channel,thread,expected],|r|r.get(0)).optional()?;
        let state = state.ok_or_else(conflict)?;
        if !matches!(
            state.as_str(),
            "ready" | "queued" | "running" | "awaiting_review" | "uncertain"
        ) {
            return Err(conflict());
        }
        // A task with no claimed work can be cancelled immediately; all others need
        // an explicit Node/provider acknowledgement or reconciliation.
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM hosted_attempts WHERE thread_id=?1 AND state IN ('started','uncertain'))",[thread],|r|r.get(0))?;
        let target = if active {
            "cancel_requested"
        } else {
            "cancelled"
        };
        tx.execute("UPDATE hosted_tasks SET state=?4,revision=revision+1 WHERE channel_id=?1 AND thread_id=?2 AND revision=?3",params![channel,thread,expected,target])?;
        if !active {
            tx.execute("UPDATE hosted_attempts SET state='cancelled' WHERE thread_id=?1 AND state IN ('queued','leased')",[thread])?;
        }
        event(
            &tx,
            channel,
            "task_cancel_requested",
            thread,
            expected + 1,
            Some(&actor.member_key()),
        )?;
        tx.commit()?;
        drop(c);
        self.hosted_task(actor, channel, thread)
    }
}

fn grant_operations(desktop: bool) -> Vec<String> {
    let mut operations = vec!["session.send".to_string()];
    if desktop {
        operations.push("desktop.control".to_string());
    }
    operations
}

fn valid_grant_operations(operations: &[String]) -> bool {
    operations == ["session.send"] || operations == ["session.send", "desktop.control"]
}
