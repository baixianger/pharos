//! Durable per-channel coordination. The caller authenticates and authorizes every
//! entry point and provides the business ports; this module is not an auth service.
// A 256 KiB webhook plus JSON envelope/serialization expansion, without truncation.
pub const MAX_DELIVERY_BODY_BYTES: usize = 2 * 1024 * 1024;

use crate::{Error, Result, TenantRuntime};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

pub mod human_input;
pub mod compact;
pub mod context;
pub mod settings;
pub mod migration;
pub mod rig_adapter;
pub mod configured_model;
mod history;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub tenant: String,
    pub channel: String,
    pub principal: String,
    pub member_instance: String,
    pub model_ref: String,
    pub agent: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub channel: String,
    pub run: String,
    pub epoch: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub message: String,
    pub calls: Vec<Call>,
}
/// Token counters reported by the model provider for one completed request.
/// Missing counters remain unknown rather than being estimated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub context_window: Option<u64>,
    /// Provider/catalog provenance; missing data stays unknown.
    pub model_id: Option<String>,
    pub context_window_source: Option<String>,
    /// Content-free estimates of the request we actually submitted.
    pub request_context: Option<context::ContextBreakdown>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolOutcome {
    Complete(String),
    Waiting(String),
    Unknown,
}
/// Implementations must recheck authorization/revisions at the execution boundary.
/// A transport failure after sending MUST return Unknown, never retry implicitly.
pub trait BusinessPort {
    /// Pure local preparation only. The Coordinator persists the returned
    /// intent atomically before handing any call to an external store.
    fn prepare(
        &mut self,
        _scope: &Scope,
        _run: &str,
        _operation: &str,
        _call: &Call,
        _remaining_ms: i64,
    ) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    fn execute(&mut self, scope: &Scope, operation: &str, call: &Call) -> ToolOutcome;
    fn execute_prepared(
        &mut self,
        scope: &Scope,
        operation: &str,
        call: &Call,
        _intent: Option<&str>,
    ) -> ToolOutcome {
        self.execute(scope, operation, call)
    }
}
/// Receives only explicit public text, never reasoning or tool arguments.
pub type TextSink = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

/// Returns a completed turn only; incomplete streamed output must be an error.
pub trait ModelPort {
    fn set_text_sink(&mut self, _sink: Option<TextSink>) {}
    fn begin_private_stream(&mut self, _run: &str) {}
    fn end_private_stream(&mut self) {}
    /// Bind the next turn to its durable run before exposing any history.
    fn set_run(&mut self, _run_id: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    fn turn(&mut self, scope: &Scope, history: &[String]) -> std::result::Result<Turn, String>;
    fn summarize(&mut self, _scope: &Scope, _history: &[String]) -> std::result::Result<String, String> {
        Err("compaction unavailable".into())
    }
    fn take_usage(&mut self) -> Option<ModelUsage> { None }
    fn set_approved_skills(&mut self, skills: &[String]) -> std::result::Result<(), String> {
        if skills.is_empty() { Ok(()) } else { Err("model does not support skills".into()) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewWait {
    pub operation: String,
    pub thread: String,
    pub revision: i64,
    pub result_digest: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectOwner {
    pub principal: String,
    pub member_instance: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessage {
    pub id: i64,
    pub run: String,
    pub role: String,
    pub text: String,
    pub status: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectConsent {
    pub channel_id: String,
    pub actions: Vec<String>,
    pub thread_ids: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectReceipt {
    pub message_id: i64,
    pub run_id: String,
}
#[derive(Clone, Debug)]
pub struct HumanInputRecord {
    pub rowid: i64,
    pub run: String,
    pub operation: String,
    pub call: Call,
    pub state: String,
    pub status: String,
    pub receipt: String,
}
pub struct Coordinator {
    db: Connection,
    tenant: String,
}
const SCHEMA: &str = "CREATE TABLE sa_meta(version INTEGER NOT NULL);\
 CREATE TABLE sa_channel(channel TEXT PRIMARY KEY, epoch INTEGER NOT NULL DEFAULT 0, active_run TEXT);\
 CREATE TABLE sa_run(id TEXT PRIMARY KEY, channel TEXT NOT NULL, principal TEXT NOT NULL, member_instance TEXT NOT NULL, model_ref TEXT NOT NULL, agent TEXT NOT NULL, status TEXT NOT NULL, steps INTEGER NOT NULL DEFAULT 0, tools INTEGER NOT NULL DEFAULT 0, max_steps INTEGER NOT NULL, max_tools INTEGER NOT NULL, deadline_ms INTEGER, budget_ms INTEGER, checkpoint TEXT NOT NULL DEFAULT '');\
 CREATE TABLE sa_message(seq INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL);\
 CREATE TABLE sa_tool(operation TEXT PRIMARY KEY, run TEXT NOT NULL, call_id TEXT NOT NULL, name TEXT NOT NULL, arguments TEXT NOT NULL, state TEXT NOT NULL, receipt TEXT, UNIQUE(run,call_id));\
 CREATE TABLE sa_inbox(id TEXT PRIMARY KEY, channel TEXT NOT NULL, body TEXT NOT NULL, run TEXT NOT NULL);\
 CREATE TABLE sa_note(channel TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, source TEXT NOT NULL, PRIMARY KEY(channel,id));\
 CREATE TABLE sa_delivery(subscription TEXT NOT NULL, delivery TEXT NOT NULL, digest TEXT NOT NULL, run TEXT NOT NULL, event TEXT NOT NULL, PRIMARY KEY(subscription,delivery), UNIQUE(subscription,digest));\
 CREATE TABLE sa_direct(run TEXT PRIMARY KEY, channel TEXT NOT NULL, agent TEXT NOT NULL, owner TEXT NOT NULL, member_instance TEXT NOT NULL, request_id TEXT NOT NULL, body TEXT NOT NULL, consent TEXT NOT NULL, UNIQUE(channel,agent,owner,member_instance,request_id));\
 CREATE TABLE sa_direct_message(id INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL, UNIQUE(run,role));";

fn schema_objects(db: &Connection) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='sa_' OR substr(tbl_name,1,3)='sa_' ORDER BY type,name")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}
impl Coordinator {
    /// Explicitly install into a tenant with no SuperAgent objects. This choice
    /// is made by an authorized operator; open never repairs or initializes.
    pub fn initialize(runtime: &TenantRuntime) -> Result<Self> {
        let mut db = runtime.open_database()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !schema_objects(&tx)?.is_empty() {
            return Err(Error::UnsupportedDatabase);
        }
        tx.execute_batch(SCHEMA)?;
        tx.execute("INSERT INTO sa_meta VALUES (3)", [])?;
        tx.commit()?;
        Ok(Self {
            db,
            tenant: runtime.id().as_str().to_owned(),
        })
    }
    /// Open only an intact, known schema. Missing objects, changed definitions,
    /// extra indexes/triggers, and unknown versions require explicit recovery.
    pub fn open(runtime: &TenantRuntime) -> Result<Self> {
        let mut db = runtime.open_database()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(SCHEMA)?;
        if schema_objects(&tx)? != schema_objects(&expected)? {
            return Err(Error::UnsupportedDatabase);
        }
        let versions: Vec<i64> = {
            let mut q = tx.prepare("SELECT version FROM sa_meta")?;
            let rows = q
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            rows
        };
        if versions != [3] {
            return Err(Error::UnsupportedDatabase);
        }
        tx.commit()?;
        Ok(Self {
            db,
            tenant: runtime.id().as_str().to_owned(),
        })
    }
    pub fn enqueue(
        &mut self,
        channel: &str,
        agent: &str,
        principal: &str,
        inbox_id: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
    ) -> Result<String> {
        self.enqueue_with_deadline(
            channel, agent, principal, "", inbox_id, body, max_steps, max_tools, None,
        )
    }
    /// Atomically persist the run, wake and its immutable execution deadline.
    pub fn enqueue_with_deadline(
        &mut self,
        channel: &str,
        agent: &str,
        principal: &str,
        member_instance: &str,
        inbox_id: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
        deadline_ms: Option<i64>,
    ) -> Result<String> {
        self.enqueue_inner(
            channel,
            agent,
            principal,
            member_instance,
            inbox_id,
            body,
            max_steps,
            max_tools,
            deadline_ms,
            None,
            "",
        )
    }
    /// Compute the deadline for a new wake; retries preserve the original one.
    pub fn enqueue_with_budget(
        &mut self,
        channel: &str,
        agent: &str,
        principal: &str,
        member_instance: &str,
        inbox_id: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
        budget_ms: i64,
        model_ref: &str,
    ) -> Result<String> {
        if !(1..=3_600_000).contains(&budget_ms) {
            return Err(Error::Conflict);
        }
        let current = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?
            .as_millis();
        let deadline = i64::try_from(current)
            .map_err(|_| Error::Conflict)?
            .checked_add(budget_ms)
            .ok_or(Error::Conflict)?;
        self.enqueue_inner(
            channel,
            agent,
            principal,
            member_instance,
            inbox_id,
            body,
            max_steps,
            max_tools,
            Some(deadline),
            Some(budget_ms),
            model_ref,
        )
    }
    fn enqueue_inner(
        &mut self,
        channel: &str,
        agent: &str,
        principal: &str,
        member_instance: &str,
        inbox_id: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
        deadline_ms: Option<i64>,
        budget_ms: Option<i64>,
        model_ref: &str,
    ) -> Result<String> {
        if deadline_ms.is_some_and(|d| d <= 0) {
            return Err(Error::Conflict);
        }
        if channel.is_empty()
            || agent.is_empty()
            || principal.is_empty()
            || inbox_id.is_empty()
            || max_steps == 0
        {
            return Err(Error::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((existing_channel, existing_body, run, existing_principal, existing_agent, existing_steps, existing_tools, existing_deadline, existing_member, existing_budget, existing_model)) = tx
            .query_row(
                "SELECT i.channel,i.body,i.run,r.principal,r.agent,r.max_steps,r.max_tools,r.deadline_ms,r.member_instance,r.budget_ms,r.model_ref FROM sa_inbox i JOIN sa_run r ON r.id=i.run WHERE i.id=?1",
                [inbox_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_,u32>(5)?, r.get::<_,u32>(6)?, r.get::<_, Option<i64>>(7)?, r.get::<_, String>(8)?, r.get::<_, Option<i64>>(9)?, r.get::<_, String>(10)?,
                    ))
                },
            )
            .optional()?
        {
            if existing_channel != channel || existing_body != body || existing_principal != principal || existing_agent != agent || existing_steps != max_steps || existing_tools != max_tools || (budget_ms.is_none() && deadline_ms.is_some() && existing_deadline != deadline_ms) || existing_budget != budget_ms || existing_member != member_instance || existing_model != model_ref {
                return Err(Error::Conflict);
            }
            return Ok(run);
        }
        let run = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO sa_channel(channel) VALUES(?1) ON CONFLICT DO NOTHING",
            [channel],
        )?;
        tx.execute("INSERT INTO sa_run(id,channel,agent,principal,member_instance,model_ref,status,max_steps,max_tools,deadline_ms,budget_ms) VALUES(?1,?2,?3,?4,?8,?10,'ready',?5,?6,?7,?9)", params![run,channel,agent,principal,max_steps,max_tools,deadline_ms,member_instance,budget_ms,model_ref])?;
        tx.execute(
            "INSERT INTO sa_inbox VALUES(?1,?2,?3,?4)",
            params![inbox_id, channel, body, run],
        )?;
        let message = rig_adapter::user_message(body).map_err(|_| Error::Conflict)?;
        tx.execute(
            "INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)",
            params![run, message],
        )?;
        tx.commit()?;
        Ok(run)
    }
    /// Atomically insert the private request, visible message and existing durable wake.
    pub fn enqueue_direct(
        &mut self,
        scope: &Scope,
        owner: &DirectOwner,
        request_id: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
        budget_ms: i64,
        consent: &DirectConsent,
    ) -> Result<DirectReceipt> {
        if scope.tenant != self.tenant
            || [
                &scope.channel,
                &scope.agent,
                &scope.principal,
                &scope.member_instance,
                &scope.model_ref,
                &owner.principal,
                &owner.member_instance,
            ]
            .iter()
            .any(|v| v.is_empty())
            || request_id.is_empty()
            || request_id.len() > 256
            || body.is_empty()
            || body.len() > 16384
            || max_steps == 0
            || max_steps > 32
            || max_tools > 64
            || !(1..=3_600_000).contains(&budget_ms)
        {
            return Err(Error::Conflict);
        }
        if consent.channel_id != scope.channel
            || consent.actions.len() > 4
            || consent.thread_ids.len() > 32
            || consent.actions.iter().any(|a| {
                !matches!(a.as_str(), "publish_message" | "create_task" | "create_thread" | "dispatch_task")
            })
            || consent
                .thread_ids
                .iter()
                .any(|t| t.is_empty() || t.len() > 256)
            || (!consent.actions.is_empty()
                && consent.thread_ids.is_empty()
                && !consent.actions.iter().any(|a| a == "create_thread"))
        {
            return Err(Error::Conflict);
        }
        let consent_json = serde_json::json!({"channelId":consent.channel_id,"actions":consent.actions,"threadIds":consent.thread_ids}).to_string();
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::Conflict)?
                .as_millis(),
        )
        .map_err(|_| Error::Conflict)?;
        let deadline = now.checked_add(budget_ms).ok_or(Error::Conflict)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<(String,String,String,String,String,u32,u32,Option<i64>,String,i64)> = tx.query_row("SELECT d.run,d.body,r.principal,r.member_instance,r.model_ref,r.max_steps,r.max_tools,r.budget_ms,d.consent,m.id FROM sa_direct d JOIN sa_run r ON r.id=d.run JOIN sa_direct_message m ON m.run=d.run AND m.role='user' WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND d.request_id=?5", params![scope.channel,scope.agent,owner.principal,owner.member_instance,request_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?))).optional()?;
        if let Some((
            run,
            old_body,
            principal,
            member,
            _model,
            _steps,
            _tools,
            _budget,
            old_consent,
            message_id,
        )) = old
        {
            if old_body != body
                || principal != scope.principal
                || member != scope.member_instance
                || old_consent != consent_json
            {
                return Err(Error::Conflict);
            }
            return Ok(DirectReceipt {
                message_id,
                run_id: run,
            });
        }
        // A conversation advances in order: do not accept a new turn while a
        // predecessor is unresolved, including indeterminate side effects.
        let busy: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_direct d JOIN sa_run r ON r.id=d.run WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND r.status NOT IN ('complete','cancelled','expired','model_error','budget'))", params![scope.channel,scope.agent,owner.principal,owner.member_instance], |r| r.get(0))?;
        if busy {
            return Err(Error::Conflict);
        }
        let run = Uuid::new_v4().to_string();
        let inbox = format!("direct:{run}");
        let message = rig_adapter::user_message(body).map_err(|_| Error::Conflict)?;
        tx.execute(
            "INSERT INTO sa_channel(channel) VALUES(?1) ON CONFLICT DO NOTHING",
            [&scope.channel],
        )?;
        tx.execute("INSERT INTO sa_run(id,channel,agent,principal,member_instance,model_ref,status,max_steps,max_tools,deadline_ms,budget_ms) VALUES(?1,?2,?3,?4,?5,?6,'ready',?7,?8,?9,?10)", params![run,scope.channel,scope.agent,scope.principal,scope.member_instance,scope.model_ref,max_steps,max_tools,deadline,budget_ms])?;
        tx.execute(
            "INSERT INTO sa_inbox VALUES(?1,?2,?3,?4)",
            params![inbox, scope.channel, body, run],
        )?;
        history::project_direct(&tx, scope, owner, &run)?;
        tx.execute(
            "INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)",
            params![run, message],
        )?;
        tx.execute(
            "INSERT INTO sa_direct VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                run,
                scope.channel,
                scope.agent,
                owner.principal,
                owner.member_instance,
                request_id,
                body,
                consent_json
            ],
        )?;
        tx.execute(
            "INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,'protocol-v1','internal-compact-history')",
            params![scope.channel, format!("internal-compact-history:{run}")],
        )?;
        tx.execute(
            "INSERT INTO sa_direct_message(run,role,text) VALUES(?1,'user',?2)",
            params![run, body],
        )?;
        let message_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(DirectReceipt {
            message_id,
            run_id: run,
        })
    }
    /// Resolve an idempotency key only within the authenticated owner's conversation.
    pub fn direct_request(
        &self,
        channel: &str,
        agent: &str,
        owner: &DirectOwner,
        request_id: &str,
    ) -> Result<(DirectReceipt, String)> {
        if request_id.is_empty() || request_id.len() > 256 {
            return Err(Error::NotFound);
        }
        self.db.query_row("SELECT d.run,m.id,r.status FROM sa_direct d JOIN sa_run r ON r.id=d.run JOIN sa_direct_message m ON m.run=d.run AND m.role='user' WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND d.request_id=?5", params![channel,agent,owner.principal,owner.member_instance,request_id], |r| Ok((DirectReceipt {run_id:r.get(0)?,message_id:r.get(1)?},r.get(2)?))).optional()?.ok_or(Error::NotFound)
    }
    pub fn direct_consent(&self, run: &str) -> Result<Option<DirectConsent>> {
        let value: Option<String> = self
            .db
            .query_row("SELECT consent FROM sa_direct WHERE run=?1", [run], |r| {
                r.get(0)
            })
            .optional()?;
        value
            .map(|v| {
                let v: serde_json::Value = serde_json::from_str(&v).map_err(|_| Error::Conflict)?;
                let strings = |key: &str| -> Result<Vec<String>> {
                    v.get(key)
                        .and_then(|v| v.as_array())
                        .ok_or(Error::Conflict)?
                        .iter()
                        .map(|v| v.as_str().map(str::to_owned).ok_or(Error::Conflict))
                        .collect()
                };
                Ok(DirectConsent {
                    channel_id: v
                        .get("channelId")
                        .and_then(|v| v.as_str())
                        .ok_or(Error::Conflict)?
                        .to_owned(),
                    actions: strings("actions")?,
                    thread_ids: strings("threadIds")?,
                })
            })
            .transpose()
    }
    /// Only a successful create_thread receipt in this run grants a new target.
    pub fn direct_created_threads(&self, run: &str, channel: &str) -> Result<Vec<String>> {
        let mut q = self.db.prepare("SELECT receipt FROM sa_tool WHERE run=?1 AND name='create_thread' AND state='complete' ORDER BY rowid")?;
        let rows = q
            .query_map([run], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|s| {
                let v: serde_json::Value = serde_json::from_str(&s).ok()?;
                if v["ok"] != true || v["result"]["channelId"].as_str()? != channel {
                    return None;
                }
                Some(v["result"]["threadId"].as_str()?.to_owned())
            })
            .collect())
    }
    /// Resolve only a trusted Channel-event wake to its canonical main message.
    pub fn guest_event_source(&self, run: &str, agent: &str) -> Result<Option<serde_json::Value>> {
        let row: Option<(String, String)> = self.db.query_row(
            "SELECT id,body FROM sa_inbox WHERE run=?1", [run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let Some((id, body)) = row else { return Ok(None) };
        if !id.starts_with(&format!("channel-event:{agent}:")) { return Ok(None) }
        let value: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
        if value.get("source").and_then(|v| v.as_str()) != Some("guest") { return Ok(None) }
        Ok(Some(value.get("origin").cloned().ok_or(Error::Conflict)?))
    }
    pub fn channel_main_source(&self, run: &str, agent: &str) -> Result<Option<String>> {
        let row: Option<(String, String)> = self
            .db
            .query_row("SELECT id,body FROM sa_inbox WHERE run=?1", [run], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((id, body)) = row else {
            return Ok(None);
        };
        if !id.starts_with(&format!("channel-event:{agent}:")) {
            return Ok(None);
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            return Ok(None);
        };
        if value.get("source").and_then(|v| v.as_str()) == Some("guest")
            && value.get("kind").and_then(|v| v.as_str()) == Some("guest_channel_message_posted")
            && value.get("threadId").is_some_and(|v| v.is_null())
        {
            let origin = value.get("origin").ok_or(Error::Conflict)?;
            let message = value.get("entity").and_then(|v| v.as_str()).filter(|v| !v.is_empty() && v.len() <= 256).ok_or(Error::Conflict)?;
            if origin.get("entity").and_then(|v| v.as_str()) != Some(message) { return Err(Error::Conflict); }
            return Ok(Some(message.to_owned()));
        }
        if value.get("source").and_then(|v| v.as_str()) != Some("channel")
            || value.get("conversation").and_then(|v| v.as_str()) != Some("channel")
            || value.get("kind").and_then(|v| v.as_str()) != Some("channel_message_posted")
            || !value.get("threadId").is_some_and(|v| v.is_null())
        {
            return Ok(None);
        }
        let Some(message) = value
            .get("messageId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && s.len() <= 256)
        else {
            return Ok(None);
        };
        if value.get("entity").and_then(|v| v.as_str()) != Some(message) {
            return Ok(None);
        }
        Ok(Some(message.to_owned()))
    }
    pub fn direct_owner(&self, run: &str) -> Result<Option<DirectOwner>> {
        Ok(self
            .db
            .query_row(
                "SELECT owner,member_instance FROM sa_direct WHERE run=?1",
                [run],
                |r| {
                    Ok(DirectOwner {
                        principal: r.get(0)?,
                        member_instance: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }
    /// Caller must first revalidate the authenticated owner's live Channel authority.
    pub fn direct_messages(
        &self,
        channel: &str,
        agent: &str,
        owner: &DirectOwner,
        after: i64,
        limit: u32,
    ) -> Result<Vec<DirectMessage>> {
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(Error::Conflict);
        }
        let mut q = self.db.prepare("SELECT m.id,m.run,m.role,m.text,r.status FROM sa_direct_message m JOIN sa_direct d ON d.run=m.run JOIN sa_run r ON r.id=m.run WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND m.id>?5 ORDER BY m.id LIMIT ?6")?;
        Ok(q.query_map(
            params![
                channel,
                agent,
                owner.principal,
                owner.member_instance,
                after,
                limit
            ],
            |r| {
                Ok(DirectMessage {
                    id: r.get(0)?,
                    run: r.get(1)?,
                    role: r.get(2)?,
                    text: r.get(3)?,
                    status: r.get(4)?,
                })
            },
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?)
    }
    /// Read the newest owner-scoped page, or the page strictly before a
    /// previously observed message. Return messages in display order.
    pub fn direct_recent(
        &self,
        channel: &str,
        agent: &str,
        owner: &DirectOwner,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<DirectMessage>> {
        if !(1..=100).contains(&limit) || before.is_some_and(|id| id <= 0) {
            return Err(Error::Conflict);
        }
        if let Some(id) = before {
            let owned: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sa_direct_message m JOIN sa_direct d ON d.run=m.run WHERE m.id=?1 AND d.channel=?2 AND d.agent=?3 AND d.owner=?4 AND d.member_instance=?5)", params![id,channel,agent,owner.principal,owner.member_instance], |r| r.get(0))?;
            if !owned {
                return Err(Error::NotFound);
            }
        }
        let mut q = self.db.prepare("SELECT m.id,m.run,m.role,m.text,r.status FROM sa_direct_message m JOIN sa_direct d ON d.run=m.run JOIN sa_run r ON r.id=m.run WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND (?5 IS NULL OR m.id<?5) ORDER BY m.id DESC LIMIT ?6")?;
        let mut rows = q
            .query_map(
                params![
                    channel,
                    agent,
                    owner.principal,
                    owner.member_instance,
                    before,
                    limit
                ],
                |r| {
                    Ok(DirectMessage {
                        id: r.get(0)?,
                        run: r.get(1)?,
                        role: r.get(2)?,
                        text: r.get(3)?,
                        status: r.get(4)?,
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }
    /// Atomically deduplicate a verified webhook and persist its bounded run.
    pub fn enqueue_delivery(
        &mut self,
        channel: &str,
        agent: &str,
        principal: &str,
        member_instance: &str,
        subscription: &str,
        delivery: &str,
        digest: &str,
        event: &str,
        body: &str,
        max_steps: u32,
        max_tools: u32,
        budget_ms: i64,
        model_ref: &str,
    ) -> Result<(String, bool)> {
        if [
            channel,
            agent,
            principal,
            member_instance,
            subscription,
            delivery,
            digest,
            event,
            body,
        ]
        .iter()
        .any(|v| v.is_empty())
            || body.len() > MAX_DELIVERY_BODY_BYTES
            || subscription.len() > 256
            || delivery.len() > 256
            || digest.len() != 64
            || max_steps == 0
            || max_steps > 32
            || max_tools > 64
            || !(1..=3_600_000).contains(&budget_ms)
        {
            return Err(Error::Conflict);
        }
        let current = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?
            .as_millis();
        let deadline_ms = i64::try_from(current)
            .map_err(|_| Error::Conflict)?
            .checked_add(budget_ms)
            .ok_or(Error::Conflict)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT digest,run,event FROM sa_delivery WHERE subscription=?1 AND delivery=?2",
                params![subscription, delivery],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((old_digest, run, old_event)) = existing {
            let authority: (String, String, String, String, String) = tx.query_row(
                "SELECT channel,agent,principal,member_instance,model_ref FROM sa_run WHERE id=?1",
                [&run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            if authority
                != (
                    channel.into(),
                    agent.into(),
                    principal.into(),
                    member_instance.into(),
                    model_ref.into(),
                )
            {
                return Err(Error::Conflict);
            }
            if old_digest != digest || old_event != event {
                return Err(Error::Conflict);
            }
            return Ok((run, true));
        }
        let same: Option<String> = tx
            .query_row(
                "SELECT run FROM sa_delivery WHERE subscription=?1 AND digest=?2",
                params![subscription, digest],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(run) = same {
            let authority: (String, String, String, String, String) = tx.query_row(
                "SELECT channel,agent,principal,member_instance,model_ref FROM sa_run WHERE id=?1",
                [&run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            if authority
                != (
                    channel.into(),
                    agent.into(),
                    principal.into(),
                    member_instance.into(),
                    model_ref.into(),
                )
            {
                return Err(Error::Conflict);
            }
            return Ok((run, true));
        }
        let run = Uuid::new_v4().to_string();
        let inbox_id = format!("webhook:{}:{}", subscription, delivery);
        tx.execute(
            "INSERT INTO sa_channel(channel) VALUES(?1) ON CONFLICT DO NOTHING",
            [channel],
        )?;
        tx.execute("INSERT INTO sa_run(id,channel,agent,principal,member_instance,model_ref,status,max_steps,max_tools,deadline_ms,budget_ms) VALUES(?1,?2,?3,?4,?5,?10,'ready',?6,?7,?8,?9)", params![run,channel,agent,principal,member_instance,max_steps,max_tools,deadline_ms,budget_ms,model_ref])?;
        tx.execute(
            "INSERT INTO sa_inbox VALUES(?1,?2,?3,?4)",
            params![inbox_id, channel, body, run],
        )?;
        let message = rig_adapter::user_message(body).map_err(|_| Error::Conflict)?;
        tx.execute(
            "INSERT INTO sa_message(run,kind,body) VALUES(?1,'user',?2)",
            params![run, message],
        )?;
        tx.execute(
            "INSERT INTO sa_delivery VALUES(?1,?2,?3,?4,?5)",
            params![subscription, delivery, digest, run, event],
        )?;
        tx.commit()?;
        Ok((run, false))
    }
    /// List only ready runs for a configured channel. This is discovery, not a
    /// claim; `acquire` is the transactional, channel-fenced claim operation.
    pub fn ready_runs(&self, channel: &str, limit: usize) -> Result<Vec<String>> {
        if channel.is_empty() || !(1..=100).contains(&limit) {
            return Err(Error::Conflict);
        }
        let mut q = self.db.prepare(
            "SELECT id FROM sa_run WHERE channel=?1 AND status IN ('ready','blocked_retry') ORDER BY rowid LIMIT ?2",
        )?;
        let rows = q
            .query_map(params![channel, limit as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Select authorized configuration exactly in SQL so stale entries cannot
    /// starve matching work even when there are more stale entries than the page.
    pub fn ready_for_scope(&self, scope: &Scope, limit: usize) -> Result<Vec<String>> {
        if scope.tenant != self.tenant || scope.channel.is_empty() || !(1..=100).contains(&limit) {
            return Err(Error::Conflict);
        }
        let mut q=self.db.prepare("SELECT id FROM sa_run WHERE channel=?1 AND principal=?2 AND member_instance=?3 AND agent=?4 AND model_ref=?5 AND status IN ('ready','blocked_scope','blocked_retry') ORDER BY CASE WHEN status='ready' THEN 0 ELSE 1 END, random() LIMIT ?6")?;
        let rows = q
            .query_map(
                params![
                    scope.channel,
                    scope.principal,
                    scope.member_instance,
                    scope.agent,
                    scope.model_ref,
                    limit as i64
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Expire idle blocked work even when its original binding is no longer configured.
    pub fn expire_blocked(&mut self, channel: &str, limit: usize) -> Result<()> {
        if channel.is_empty() || !(1..=100).contains(&limit) { return Err(Error::Conflict); }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?.as_millis();
        let now = i64::try_from(now).map_err(|_| Error::Conflict)?;
        let mut query = self.db.prepare("SELECT id FROM sa_run WHERE channel=?1 AND status IN ('blocked_scope','blocked_retry') AND deadline_ms <= ?2 ORDER BY deadline_ms LIMIT ?3")?;
        let runs = query.query_map(params![channel, now, limit as i64], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        for run in runs { self.expire_if_due(&run)?; }
        Ok(())
    }
    /// Keep a retryable pre-acquisition failure durable without changing its pinned scope.
    /// A removed host profile cannot execute, but remains visible as blocked.
    pub fn block_unconfigured_direct(&self, channel: &str, agent: &str, principal: &str, member: &str, allowed_pins: &[String]) -> Result<()> {
        let mut query = self.db.prepare("SELECT r.id,r.model_ref FROM sa_run r JOIN sa_direct d ON d.run=r.id WHERE r.channel=?1 AND r.agent=?2 AND r.principal=?3 AND r.member_instance=?4 AND r.status IN ('ready','blocked_retry')")?;
        let rows = query.query_map(params![channel,agent,principal,member], |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        for (run, pin) in rows {
            if !allowed_pins.contains(&pin) { self.mark_blocked(&run, true)?; }
        }
        Ok(())
    }
    pub fn mark_blocked(&self, run: &str, scope_mismatch: bool) -> Result<()> {
        let status = if scope_mismatch { "blocked_scope" } else { "blocked_retry" };
        self.db.execute("UPDATE sa_run SET status=?2 WHERE id=?1 AND status IN ('ready','blocked_scope','blocked_retry')", params![run, status])?;
        Ok(())
    }
    /// Fence only this failed acquisition. Unknown tool effects never become retryable.
    pub fn fail_lease(&mut self, lease: &Lease) -> Result<()> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_channel c JOIN sa_run r ON r.id=c.active_run WHERE c.channel=?1 AND c.active_run=?2 AND c.epoch=?3 AND r.status IN ('running','modeling'))", params![lease.channel,lease.run,lease.epoch], |r| r.get(0))?;
        if current {
            let status: String = tx.query_row("SELECT CASE WHEN EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='unknown') THEN 'unknown' WHEN EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='waiting') THEN 'waiting' WHEN EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='pending') THEN 'blocked_retry' ELSE 'model_error' END", [&lease.run], |r| r.get(0))?;
            tx.execute("UPDATE sa_run SET status=?2 WHERE id=?1", params![lease.run,status])?;
            tx.execute("UPDATE sa_channel SET active_run=NULL,epoch=epoch+1 WHERE channel=?1 AND active_run=?2 AND epoch=?3", params![lease.channel,lease.run,lease.epoch])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn acquire(&mut self, run: &str) -> Result<Lease> {
        if self.expire_if_due(run)? {
            return Err(Error::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (channel, status): (String, String) = tx
            .query_row(
                "SELECT channel,status FROM sa_run WHERE id=?1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if !matches!(status.as_str(), "ready" | "blocked_scope" | "blocked_retry") {
            return Err(Error::Conflict);
        }
        if tx.execute("UPDATE sa_channel SET epoch=epoch+1,active_run=?2 WHERE channel=?1 AND active_run IS NULL", params![channel,run])? != 1 { return Err(Error::Conflict); }
        let epoch = tx.query_row(
            "SELECT epoch FROM sa_channel WHERE channel=?1",
            [&channel],
            |r| r.get(0),
        )?;
        tx.execute("UPDATE sa_run SET status='running' WHERE id=?1", [run])?;
        tx.commit()?;
        Ok(Lease {
            channel,
            run: run.to_owned(),
            epoch,
        })
    }
    fn check(db: &Connection, l: &Lease) -> Result<()> {
        let valid: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sa_channel c JOIN sa_run r ON r.id=c.active_run WHERE c.channel=?1 AND c.active_run=?2 AND c.epoch=?3 AND r.status='running')", params![l.channel,l.run,l.epoch], |r| r.get(0))?;
        if valid {
            Ok(())
        } else {
            Err(Error::Conflict)
        }
    }
    pub fn run_turn(&mut self, l: &Lease, model: &mut impl ModelPort) -> Result<()> {
        if self.expire_if_due(&l.run)? {
            return Err(Error::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, l)?;
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state != 'complete')",
            [&l.run],
            |r| r.get(0),
        )?;
        if pending {
            return Err(Error::Conflict);
        }
        let (agent, principal, member_instance, model_ref, steps, max): (String, String, String, String, i64, i64) =
            tx.query_row(
                "SELECT agent,principal,member_instance,model_ref,steps,max_steps FROM sa_run WHERE id=?1",
                [&l.run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )?;
        if steps >= max {
            tx.execute("UPDATE sa_run SET status='budget' WHERE id=?1", [&l.run])?;
            tx.execute(
                "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                [&l.channel],
            )?;
            tx.commit()?;
            return Ok(());
        }
        let history = compact::model_history(&tx, l)?;
        let trusted_summary = trusted_context_summary(&tx, l, &history)?;
        // Reserve budget before the model call; a crash cannot grant free calls.
        tx.execute(
            "UPDATE sa_run SET steps=steps+1,status='modeling' WHERE id=?1",
            [&l.run],
        )?;
        tx.commit()?;
        let scope = Scope {
            tenant: self.tenant.clone(),
            channel: l.channel.clone(),
            principal,
            member_instance,
            model_ref,
            agent,
        };
        let private: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sa_direct WHERE run=?1)", [&l.run], |r| r.get(0))?;
        let skills = crate::superagent_skills::approved_instructions(&self.db, &l.channel);
        if private { model.begin_private_stream(&l.run); }
        let turn = model.set_run(&l.run)
            .and_then(|()| model.set_approved_skills(&skills.map_err(|_| "skills unavailable")?))
            .and_then(|()| model.turn(&scope, &history)).and_then(|turn| {
            rig_adapter::validate(&turn)?;
            if private && turn.calls.is_empty() { rig_adapter::visible_text(&turn.message)?; }
            Ok(turn)
        });
        if private { model.end_private_stream(); }
        let mut usage = model.take_usage();
        if let (Some(usage), Some(summary)) = (usage.as_mut(), trusted_summary.as_deref()) {
            if let Some(breakdown) = usage.request_context.as_mut() {
                // Accounting must never change execution after a completed model turn.
                // Invalid telemetry remains unknown instead of guessing its category.
                if breakdown.mark_trusted_summary(summary).is_err() {
                    usage.request_context = None;
                }
            }
        }
        if self.expire_if_due(&l.run)? {
            return Err(Error::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_channel c JOIN sa_run r ON r.id=c.active_run WHERE c.channel=?1 AND c.active_run=?2 AND c.epoch=?3 AND r.status='modeling')", params![l.channel,l.run,l.epoch], |r|r.get(0))?;
        if !valid {
            return Err(Error::Conflict);
        }
        let turn = match turn {
            Ok(turn) => turn,
            Err(_) => {
                tx.execute(
                    "UPDATE sa_run SET status='model_error' WHERE id=?1",
                    [&l.run],
                )?;
                tx.execute(
                    "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                    [&l.channel],
                )?;
                tx.commit()?;
                return Ok(());
            }
        };
        if let Some(usage) = usage {
            let observed_at_ms: i64 = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::Conflict)?
                .as_millis().try_into().map_err(|_| Error::Conflict)?;
            let body = serde_json::json!({"runId":l.run,"observedAtMs":observed_at_ms,"requestContext":usage.request_context,"usage":{"inputTokens":usage.input_tokens,"outputTokens":usage.output_tokens,"totalTokens":usage.total_tokens,"contextWindow":usage.context_window,"modelId":usage.model_id,"contextWindowSource":usage.context_window_source}}).to_string();
            let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,'internal:model-usage',?2,'internal-model-usage') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-model-usage'", params![l.channel, body])?;
            if changed != 1 { return Err(Error::Conflict); }
            let id = format!("internal:model-usage:{}", l.run);
            let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-model-usage') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-model-usage'", params![l.channel, id, body])?;
            if changed != 1 { return Err(Error::Conflict); }
        }
        tx.execute("UPDATE sa_run SET status='running' WHERE id=?1", [&l.run])?;
        let (tools, max_tools): (i64, i64) = tx.query_row(
            "SELECT tools,max_tools FROM sa_run WHERE id=?1",
            [&l.run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        tx.execute(
            "INSERT INTO sa_message(run,kind,body) VALUES(?1,'assistant',?2)",
            params![l.run, turn.message],
        )?;
        if tools + turn.calls.len() as i64 > max_tools {
            tx.execute("UPDATE sa_run SET status='budget' WHERE id=?1", [&l.run])?;
            tx.execute(
                "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                [&l.channel],
            )?;
            tx.commit()?;
            return Ok(());
        }
        for call in &turn.calls {
            tx.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state) VALUES(?1,?2,?3,?4,?5,'pending')", params![Uuid::new_v4().to_string(),l.run,call.id,call.name,call.arguments])?;
        }
        tx.execute(
            "UPDATE sa_run SET tools=tools+?2,checkpoint='turn' WHERE id=?1",
            params![l.run, turn.calls.len() as i64],
        )?;
        if turn.calls.is_empty() {
            let private: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sa_direct WHERE run=?1)",
                [&l.run],
                |r| r.get(0),
            )?;
            if private {
                let text = rig_adapter::visible_text(&turn.message).map_err(|_| Error::Conflict)?;
                tx.execute(
                    "INSERT INTO sa_direct_message(run,role,text) VALUES(?1,'assistant',?2)",
                    params![l.run, text],
                )?;
            }
            tx.execute("UPDATE sa_run SET status='complete' WHERE id=?1", [&l.run])?;
            tx.execute(
                "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                [&l.channel],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn execute_next(&mut self, l: &Lease, port: &mut impl BusinessPort) -> Result<bool> {
        if self.expire_if_due(&l.run)? {
            return Err(Error::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, l)?;
        let unresolved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state IN ('unknown','waiting'))",
            [&l.run],
            |r| r.get(0),
        )?;
        if unresolved {
            return Err(Error::Conflict);
        }
        let item: Option<(String,String,String,String,String,String,String,String,Option<i64>)> = tx.query_row("SELECT t.operation,t.call_id,t.name,t.arguments,r.agent,r.principal,r.member_instance,r.model_ref,r.deadline_ms FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE t.run=?1 AND t.state='pending' ORDER BY t.rowid LIMIT 1", [&l.run], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?))).optional()?;
        let Some((op, id, name, arguments, agent, principal, member_instance, model_ref, deadline)) =
            item
        else {
            return Ok(false);
        };
        let call = Call {
            id,
            name,
            arguments,
        };
        let scope = Scope {
            tenant: self.tenant.clone(),
            channel: l.channel.clone(),
            principal,
            member_instance,
            model_ref,
            agent,
        };
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::Conflict)?
                .as_millis(),
        )
        .map_err(|_| Error::Conflict)?;
        let remaining = deadline.and_then(|d| d.checked_sub(now)).unwrap_or(0);
        let intent = port
            .prepare(&scope, &l.run, &op, &call, remaining)
            .map_err(|_| Error::Conflict)?;
        // Commit the deterministic intent before any call crosses the store boundary.
        tx.execute(
            "UPDATE sa_tool SET state='unknown',receipt=?2 WHERE operation=?1",
            params![op, intent],
        )?;
        tx.commit()?;
        let result = port.execute_prepared(&scope, &op, &call, intent.as_deref());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, l)?;
        match result {
            ToolOutcome::Complete(receipt) => {
                let message =
                    rig_adapter::result_message(&call, &receipt).map_err(|_| Error::Conflict)?;
                if tx.execute("UPDATE sa_tool SET state='complete',receipt=?2 WHERE operation=?1 AND state='unknown'", params![op,receipt])? != 1 { return Err(Error::Conflict); }
                tx.execute(
                    "INSERT INTO sa_message(run,kind,body) VALUES(?1,'tool',?2)",
                    params![l.run, message],
                )?;
            }
            ToolOutcome::Waiting(receipt) => {
                if call.name == "request_human_input" {
                    let value: serde_json::Value =
                        serde_json::from_str(&receipt).map_err(|_| Error::Conflict)?;
                    let expires = value["intent"]["spec"]["expiresAt"]
                        .as_i64()
                        .filter(|n| *n > 0)
                        .and_then(|n| n.checked_mul(1000))
                        .ok_or(Error::Conflict)?;
                    if value["intent"]["remainingMs"]
                        .as_i64()
                        .filter(|n| *n > 0)
                        .is_none()
                        || value["requestId"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .is_none()
                    {
                        return Err(Error::Conflict);
                    }
                    tx.execute(
                        "UPDATE sa_run SET deadline_ms=?2 WHERE id=?1",
                        params![l.run, expires],
                    )?;
                }
                if tx.execute("UPDATE sa_tool SET state='waiting',receipt=?2 WHERE operation=?1 AND state='unknown'", params![op,receipt])? != 1 { return Err(Error::Conflict); }
                tx.execute("UPDATE sa_run SET status='waiting' WHERE id=?1", [&l.run])?;
                tx.execute(
                    "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                    [&l.channel],
                )?;
            }
            ToolOutcome::Unknown => {
                tx.execute("UPDATE sa_run SET status='unknown' WHERE id=?1", [&l.run])?;
                tx.execute(
                    "UPDATE sa_channel SET active_run=NULL WHERE channel=?1",
                    [&l.channel],
                )?;
            }
        }
        tx.commit()?;
        self.expire_if_due(&l.run)?;
        Ok(true)
    }
    /// Durable intents, waits and acknowledgements for the exact configured scope.
    fn human_cursor_id(scope: &Scope) -> String {
        use sha2::{Digest, Sha256};
        let key = serde_json::json!([
            scope.tenant,
            scope.channel,
            scope.principal,
            scope.member_instance,
            scope.agent,
            scope.model_ref
        ])
        .to_string();
        format!(
            "internal-human-cursor:{}",
            hex::encode(Sha256::digest(key.as_bytes()))
        )
    }
    pub fn human_input_records(&self, scope: &Scope) -> Result<Vec<HumanInputRecord>> {
        if scope.tenant != self.tenant {
            return Err(Error::NotFound);
        }
        let key = Self::human_cursor_id(scope);
        let cursor: Option<String>=self.db.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-human-cursor'",params![scope.channel,key],|r|r.get(0)).optional()?;
        let cursor = cursor
            .map(|v| v.parse::<i64>().map_err(|_| Error::Conflict))
            .transpose()?
            .unwrap_or(0);
        let mut q=self.db.prepare("SELECT t.rowid,t.run,t.operation,t.call_id,t.name,t.arguments,t.state,r.status,t.receipt FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE r.channel=?1 AND r.principal=?2 AND r.member_instance=?3 AND r.agent=?4 AND r.model_ref=?5 AND t.name='request_human_input' AND t.receipt IS NOT NULL AND t.state IN ('unknown','waiting','complete') AND t.rowid>?6 ORDER BY t.rowid LIMIT 100")?;
        let rows = q
            .query_map(
                params![
                    scope.channel,
                    scope.principal,
                    scope.member_instance,
                    scope.agent,
                    scope.model_ref,
                    cursor
                ],
                |r| {
                    Ok(HumanInputRecord {
                        rowid: r.get(0)?,
                        run: r.get(1)?,
                        operation: r.get(2)?,
                        call: Call {
                            id: r.get(3)?,
                            name: r.get(4)?,
                            arguments: r.get(5)?,
                        },
                        state: r.get(6)?,
                        status: r.get(7)?,
                        receipt: r.get(8)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn advance_human_cursor(&self, scope: &Scope, rowid: i64) -> Result<()> {
        if scope.tenant != self.tenant || rowid < 0 {
            return Err(Error::Conflict);
        }
        let key = Self::human_cursor_id(scope);
        let changed=self.db.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-human-cursor') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-human-cursor'",params![scope.channel,key,rowid.to_string()])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    /// Recovery repeats only the exact idempotent shared-store create intent.
    pub fn human_restore_waiting(
        &mut self,
        record: &HumanInputRecord,
        waiting: &str,
        expires_ms: i64,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed=tx.execute("UPDATE sa_tool SET state='waiting',receipt=?3 WHERE operation=?1 AND state='unknown' AND receipt=?2",params![record.operation,record.receipt,waiting])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let changed=tx.execute("UPDATE sa_run SET status='waiting',deadline_ms=?2 WHERE id=?1 AND status IN ('unknown','expired_unknown')",params![record.run,expires_ms])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
    /// Store the immutable decision and re-arm only the previously remaining
    /// active budget, once. The external acknowledgement happens afterwards.
    pub fn human_apply_decision(
        &mut self,
        record: &HumanInputRecord,
        receipt: &str,
        remaining_ms: i64,
        now_ms: i64,
        expired_approval: bool,
    ) -> Result<()> {
        if remaining_ms <= 0 || now_ms <= 0 {
            return Err(Error::Conflict);
        }
        let deadline = now_ms.checked_add(remaining_ms).ok_or(Error::Conflict)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let status: String = tx.query_row(
            "SELECT status FROM sa_run WHERE id=?1",
            [&record.run],
            |r| r.get(0),
        )?;
        if !matches!(status.as_str(), "waiting" | "expired_unknown" | "expired") {
            return Err(Error::Conflict);
        }
        if tx.execute("UPDATE sa_tool SET state='complete',receipt=?3 WHERE operation=?1 AND state='waiting' AND receipt=?2",params![record.operation,record.receipt,receipt])? != 1 { return Err(Error::Conflict); }
        if !expired_approval {
            let message =
                rig_adapter::result_message(&record.call, receipt).map_err(|_| Error::Conflict)?;
            tx.execute(
                "INSERT INTO sa_message(run,kind,body) VALUES(?1,'tool',?2)",
                params![record.run, message],
            )?;
        }
        tx.execute(
            "UPDATE sa_run SET status=?2,deadline_ms=?3 WHERE id=?1",
            params![
                record.run,
                if expired_approval { "expired" } else { "ready" },
                deadline
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn human_mark_expired(&mut self, record: &HumanInputRecord) -> Result<()> {
        if self.db.execute("UPDATE sa_run SET status='expired' WHERE id=?1 AND status IN ('waiting','expired_unknown') AND EXISTS(SELECT 1 FROM sa_tool WHERE operation=?2 AND state='waiting' AND receipt=?3)",params![record.run,record.operation,record.receipt])? != 1 { return Err(Error::Conflict); }
        Ok(())
    }
    pub fn human_acknowledged(&mut self, record: &HumanInputRecord, updated: &str) -> Result<()> {
        if self.db.execute(
            "UPDATE sa_tool SET receipt=?3 WHERE operation=?1 AND state='complete' AND receipt=?2",
            params![record.operation, record.receipt, updated],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    /// Discover only waiting human-review tools owned by the exact persisted scope.
    pub fn waiting_reviews(&self, scope: &Scope) -> Result<Vec<ReviewWait>> {
        if scope.tenant != self.tenant {
            return Err(Error::NotFound);
        }
        let mut q=self.db.prepare("SELECT t.operation,t.receipt FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE r.channel=?1 AND r.principal=?2 AND r.member_instance=?3 AND r.agent=?4 AND r.model_ref=?5 AND r.status='waiting' AND t.state='waiting' AND t.name='request_human_review' ORDER BY t.rowid")?;
        let rows = q
            .query_map(
                params![
                    scope.channel,
                    scope.principal,
                    scope.member_instance,
                    scope.agent,
                    scope.model_ref
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(operation, receipt)| {
                let v: serde_json::Value =
                    serde_json::from_str(&receipt).map_err(|_| Error::Conflict)?;
                let result = &v["result"];
                let thread = result["threadId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::Conflict)?
                    .to_owned();
                let revision = result["revision"]
                    .as_i64()
                    .filter(|n| *n > 0)
                    .ok_or(Error::Conflict)?;
                let result_digest = result["resultDigest"]
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or(Error::Conflict)?
                    .to_owned();
                Ok(ReviewWait {
                    operation,
                    thread,
                    revision,
                    result_digest,
                })
            })
            .collect()
    }
    /// Unknown dispatches in the exact pinned scope; absence of a receipt is not a failure proof.
    pub fn unknown_dispatches(&self, scope: &Scope) -> Result<Vec<(String, String, String)>> {
        if scope.tenant != self.tenant { return Err(Error::NotFound); }
        let mut q = self.db.prepare("SELECT t.operation,t.run,t.arguments FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE r.channel=?1 AND r.principal=?2 AND r.member_instance=?3 AND r.agent=?4 AND r.model_ref=?5 AND r.status IN ('unknown','cancelled_unknown','expired_unknown') AND t.state='unknown' AND t.name='dispatch_task' ORDER BY random() LIMIT 100")?;
        let rows = q.query_map(params![scope.channel,scope.principal,scope.member_instance,scope.agent,scope.model_ref], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Trusted reconciliation delivers an authoritative result, never re-executes.
    pub fn reconcile(&mut self, operation: &str, receipt: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (run,id,name,arguments,status): (String,String,String,String,String) = tx.query_row("SELECT t.run,t.call_id,t.name,t.arguments,r.status FROM sa_tool t JOIN sa_run r ON r.id=t.run WHERE t.operation=?1 AND t.state IN ('waiting','unknown') AND r.status IN ('waiting','unknown','cancelled_unknown','expired_unknown')", [operation], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or(Error::Conflict)?;
        let message = rig_adapter::result_message(
            &Call {
                id,
                name,
                arguments,
            },
            receipt,
        )
        .map_err(|_| Error::Conflict)?;
        if tx.execute(
            "UPDATE sa_tool SET state='complete',receipt=?2 WHERE operation=?1 AND state IN ('waiting','unknown')",
            params![operation, receipt],
        )? != 1 { return Err(Error::Conflict); }
        tx.execute(
            "INSERT INTO sa_message(run,kind,body) VALUES(?1,'tool',?2)",
            params![run, message],
        )?;
        let unresolved: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state IN ('unknown','waiting'))", [&run], |r| r.get(0))?;
        let next = if unresolved { status.as_str() } else { match status.as_str() {
            "cancelled_unknown" => "cancelled",
            "expired_unknown" => "expired",
            _ => "ready",
        }};
        tx.execute(
            "UPDATE sa_run SET status=?2 WHERE id=?1",
            params![run, next],
        )?;
        if !unresolved {
            // Only the confirmed run may release its own retained fence.
            tx.execute("UPDATE sa_channel SET active_run=NULL,epoch=epoch+1 WHERE channel=(SELECT channel FROM sa_run WHERE id=?1) AND active_run=?1", [&run])?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Operator recovery is explicit: any in-flight intent remains unknown and
    /// the old lease is fenced. It never replays a potentially executed operation.
    pub fn recover(&mut self, channel: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run: Option<String> = tx
            .query_row(
                "SELECT active_run FROM sa_channel WHERE channel=?1",
                [channel],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(run) = run {
            let status: String = tx.query_row("SELECT status FROM sa_run WHERE id=?1", [&run], |r| r.get(0))?;
            let unknown: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='unknown')",
                [&run],
                |r| r.get(0),
            )?;
            let waiting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='waiting')", [&run], |r| r.get(0))?;
            if waiting { return Err(Error::Conflict); }
            let uncertain = unknown || matches!(status.as_str(), "modeling" | "unknown");
            tx.execute(
                "UPDATE sa_run SET status=?2 WHERE id=?1",
                params![run, if uncertain { "unknown" } else { "ready" }],
            )?;
            if uncertain {
                tx.execute("UPDATE sa_channel SET epoch=epoch+1 WHERE channel=?1 AND active_run=?2", params![channel,run])?;
            } else {
                tx.execute("UPDATE sa_channel SET active_run=NULL,epoch=epoch+1 WHERE channel=?1", [channel])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    /// Recover only the exact configured scope while the host holds its exclusive worker lease.
    pub fn active_run_id(&self, channel: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT active_run FROM sa_channel WHERE channel=?1", [channel], |r| r.get(0)).optional()?.flatten())
    }
    pub fn recover_scoped(&mut self, scope: &Scope) -> Result<bool> {
        if self.tenant_id() != scope.tenant { return Err(Error::Conflict); }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run: Option<String> = tx.query_row(
            "SELECT active_run FROM sa_channel WHERE channel=?1", [&scope.channel], |r| r.get(0)
        ).optional()?.flatten();
        let Some(run) = run else { tx.commit()?; return Ok(false); };
        let row: Option<(String, String, String, String, String, String)> = tx.query_row(
            "SELECT channel,principal,member_instance,model_ref,agent,status FROM sa_run WHERE id=?1",
            [&run], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        ).optional()?;
        let Some((channel, principal, member, model, agent, status)) = row else { return Err(Error::Conflict); };
        if channel != scope.channel || principal != scope.principal || member != scope.member_instance
            || model != scope.model_ref || agent != scope.agent || !matches!(status.as_str(), "running" | "modeling" | "unknown") {
            return Err(Error::Conflict);
        }
        let unknown: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='unknown')", [&run], |r| r.get(0))?;
        let waiting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state='waiting')", [&run], |r| r.get(0))?;
        if waiting { return Err(Error::Conflict); }
        let uncertain = unknown || matches!(status.as_str(), "modeling" | "unknown");
        if tx.execute("UPDATE sa_run SET status=?2 WHERE id=?1 AND status=?3", params![run, if uncertain { "unknown" } else { "ready" }, status])? != 1 { return Err(Error::Conflict); }
        let changed = if uncertain {
            tx.execute("UPDATE sa_channel SET epoch=epoch+1 WHERE channel=?1 AND active_run=?2", params![channel,run])?
        } else {
            tx.execute("UPDATE sa_channel SET active_run=NULL,epoch=epoch+1 WHERE channel=?1 AND active_run=?2", params![channel,run])?
        };
        if changed != 1 { return Err(Error::Conflict); }
        tx.commit()?;
        Ok(true)
    }
    /// Set once before the run starts. Deadline is an absolute Unix time in
    /// milliseconds; a scheduler must call `expire_if_due` for idle runs.
    pub fn set_deadline(&self, run: &str, deadline_ms: i64) -> Result<()> {
        if deadline_ms < 0 {
            return Err(Error::Conflict);
        }
        if self.db.execute("UPDATE sa_run SET deadline_ms=?2 WHERE id=?1 AND status='ready' AND steps=0 AND (deadline_ms IS NULL OR deadline_ms=?2)",params![run,deadline_ms])? != 1 { return Err(Error::Conflict); }
        Ok(())
    }
    /// Cancel from any active state, fencing a live model/tool worker. Unknown
    /// or waiting operations remain visible and require authoritative recovery.
    pub fn cancel(&mut self, run: &str) -> Result<()> {
        self.stop_run(run, "cancelled")
    }
    fn stop_run(&mut self, run: &str, reason: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (channel, status): (String, String) = tx
            .query_row(
                "SELECT channel,status FROM sa_run WHERE id=?1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if !["ready", "blocked_scope", "blocked_retry", "running", "modeling", "waiting", "unknown"].contains(&status.as_str()) {
            return Err(Error::Conflict);
        }
        let unresolved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state IN ('waiting','unknown'))",
            [run],
            |r| r.get(0),
        )?;
        let next = if unresolved {
            format!("{reason}_unknown")
        } else {
            reason.to_owned()
        };
        tx.execute(
            "UPDATE sa_run SET status=?2 WHERE id=?1",
            params![run, next],
        )?;
        tx.execute("UPDATE sa_channel SET active_run=NULL,epoch=epoch+1 WHERE channel=?1 AND active_run=?2",params![channel,run])?;
        tx.commit()?;
        Ok(())
    }
    pub fn expire_if_due(&mut self, run: &str) -> Result<bool> {
        let (deadline, status): (Option<i64>, String) = self
            .db
            .query_row(
                "SELECT deadline_ms,status FROM sa_run WHERE id=?1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?
            .as_millis();
        if deadline.is_some_and(|d| now >= d as u128)
            && ["ready", "blocked_scope", "blocked_retry", "running", "modeling", "waiting", "unknown"].contains(&status.as_str())
        {
            self.stop_run(run, "expired")?;
            return Ok(true);
        }
        Ok(false)
    }
    pub fn tenant_id(&self) -> &str {
        &self.tenant
    }
    /// Read the persisted authority before exposing run history to a model.
    pub fn run_scope(&self, run: &str) -> Result<Scope> {
        self.db
            .query_row(
                "SELECT channel,principal,agent,member_instance,model_ref FROM sa_run WHERE id=?1",
                [run],
                |r| {
                    Ok(Scope {
                        tenant: self.tenant.clone(),
                        channel: r.get(0)?,
                        principal: r.get(1)?,
                        agent: r.get(2)?,
                        member_instance: r.get(3)?,
                        model_ref: r.get(4)?,
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound)
    }
    pub fn status(&self, run: &str) -> Result<String> {
        Ok(self
            .db
            .query_row("SELECT status FROM sa_run WHERE id=?1", [run], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)?)
    }
    pub fn operations(&self, run: &str) -> Result<Vec<(String, String)>> {
        let mut s = self
            .db
            .prepare("SELECT operation,state FROM sa_tool WHERE run=?1 ORDER BY rowid")?;
        Ok(s.query_map([run], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?)
    }
    /// The caller must first authorize this exact private run via direct_status.
    pub fn effect_records(&self, run: &str) -> Result<Vec<(String, String, String, Option<String>)>> {
        let mut query = self.db.prepare("SELECT operation,name,state,receipt FROM sa_tool WHERE run=?1 ORDER BY rowid")?;
        Ok(query.query_map([run], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<std::result::Result<_, _>>()?)
    }
    /// The caller must authorize access to this specific channel before calling.
    pub fn record_guest_denial(&self, channel: &str, agent: &str, event: &str, body: &str) -> Result<()> {
        use sha2::{Digest, Sha256};
        let key = format!("internal-guest-denial:{}", hex::encode(Sha256::digest(format!("{channel}\0{agent}\0{event}").as_bytes())));
        self.db.execute("INSERT OR IGNORE INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-guest-denial')", params![channel,key,body])?;
        let stored: String = self.db.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-guest-denial'", params![channel,key], |r| r.get(0))?;
        if stored != body { return Err(Error::Conflict); }
        Ok(())
    }
    pub fn put_note(&self, channel: &str, id: &str, body: &str, source: &str) -> Result<()> {
        if id.starts_with("internal-human-cursor:") || source == "internal-human-cursor" || id.starts_with("internal-guest-denial:") || source == "internal-guest-denial" || id == "internal:model-usage" || id.starts_with("internal:model-usage:") || source == "internal-model-usage" || id.starts_with("internal-compact:") || source == "internal-compact" || id.starts_with("internal-compact-request:") || source == "internal-compact-request" || id.starts_with("internal-compact-history:") || source == "internal-compact-history" || id.starts_with("internal-compact-event:") || source == "internal-compact-event" || id.starts_with("internal-context-summary:") || source == "internal-context-summary" {
            return Err(Error::Conflict);
        }
        self.db.execute(
            "INSERT INTO sa_note VALUES(?1,?2,?3,?4)",
            params![channel, id, body, source],
        )?;
        Ok(())
    }
    pub fn notes(&self, channel: &str) -> Result<Vec<String>> {
        let mut s = self
            .db
            .prepare("SELECT body FROM sa_note WHERE channel=?1 AND source NOT IN ('internal-human-cursor','internal-guest-denial','internal-model-usage','internal-compact','internal-compact-request','internal-compact-history','internal-compact-event','internal-context-summary') ORDER BY id")?;
        Ok(s.query_map([channel], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?)
    }
    /// The caller must authorize the tenant and channel before reading usage.
    /// Prefer the caller's latest direct observation, then a public observation.
    pub fn context_usage(&self, channel: &str, principal: &str, membership: &str) -> Result<Option<serde_json::Value>> {
        // A per-run record is authoritative even when a legacy singleton exists.
        // Rank by observation time, since ready runs may execute out of order.
        let selected: Option<(String, String)> = self.db.query_row(
            "SELECT r.id, COALESCE(n.body, legacy.body) FROM sa_run r LEFT JOIN sa_direct d ON d.run=r.id LEFT JOIN sa_note n ON n.channel=r.channel AND n.id='internal:model-usage:' || r.id AND n.source='internal-model-usage' LEFT JOIN sa_note legacy ON legacy.channel=r.channel AND legacy.id='internal:model-usage' AND legacy.source='internal-model-usage' AND json_valid(legacy.body) AND json_extract(legacy.body,'$.runId')=r.id WHERE r.channel=?1 AND (d.run IS NULL OR (d.channel=r.channel AND d.owner=?2 AND d.member_instance=?3)) AND COALESCE(n.body, legacy.body) IS NOT NULL ORDER BY CASE WHEN d.run IS NULL THEN 1 ELSE 0 END, CASE WHEN json_valid(COALESCE(n.body, legacy.body)) THEN json_extract(COALESCE(n.body, legacy.body),'$.observedAtMs') ELSE NULL END DESC, r.rowid DESC LIMIT 1",
            params![channel, principal, membership], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        selected.map(|(selected_run, body)| {
            let value: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
            let run = value.get("runId").and_then(serde_json::Value::as_str).ok_or(Error::Conflict)?;
            // The join selected the canonical id and channel in one read snapshot.
            // Do not re-read: a concurrent observation may legitimately replace it.
            if run != selected_run { return Err(Error::Conflict); }
            Ok(value)
        }).transpose()
    }

    /// Use this run's observation, or the latest earlier direct run with the
    /// same complete authority and model scope. Public runs never share usage.
    pub fn context_usage_for_run(&self, run: &str) -> Result<Option<serde_json::Value>> {
        let scope = self.run_scope(run)?;
        if let Some(value) = self.usage_for_exact_run(&scope.channel, run)? { return Ok(Some(value)); }
        let Some(owner) = self.direct_owner(run)? else { return Ok(None) };
        let mut query = self.db.prepare(
            "SELECT prev.id FROM sa_run current JOIN sa_run prev ON prev.channel=current.channel AND prev.agent=current.agent AND prev.model_ref=current.model_ref AND prev.rowid<current.rowid JOIN sa_direct d ON d.run=prev.id AND d.channel=prev.channel AND d.agent=prev.agent WHERE current.id=?1 AND d.owner=?2 AND d.member_instance=?3 ORDER BY prev.rowid DESC"
        )?;
        let runs = query.query_map(params![run, owner.principal, owner.member_instance], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for previous in runs {
            if let Some(value) = self.usage_for_exact_run(&scope.channel, &previous)? { return Ok(Some(value)); }
        }
        Ok(None)
    }

    fn usage_for_exact_run(&self, channel: &str, run: &str) -> Result<Option<serde_json::Value>> {
        let body: Option<String> = self.db.query_row(
            "SELECT body FROM sa_note WHERE channel=?1 AND source='internal-model-usage' AND (id=?2 OR (id='internal:model-usage' AND json_valid(body) AND json_extract(body,'$.runId')=?3)) ORDER BY CASE WHEN id=?2 THEN 0 ELSE 1 END LIMIT 1",
            params![channel, format!("internal:model-usage:{run}"), run], |r| r.get(0),
        ).optional()?;
        body.map(|body| {
            let value: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
            if value.get("runId").and_then(serde_json::Value::as_str) != Some(run) { return Err(Error::Conflict); }
            Ok(value)
        }).transpose()
    }

}

/// A summary is trusted only when the exact first message comes from a durable
/// snapshot or an authenticated projection marker. User-written prefixes never
/// classify a message as a summary.
fn trusted_context_summary(db: &rusqlite::Connection, lease: &Lease, history: &[String]) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let Some(first) = history.first() else { return Ok(None) };
    let snapshot: Option<String> = db.query_row(
        "SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact'",
        params![lease.channel, format!("internal-compact:{}", lease.run)], |r| r.get(0),
    ).optional()?;
    if let Some(snapshot) = snapshot {
        let value: serde_json::Value = serde_json::from_str(&snapshot).map_err(|_| Error::UnsupportedDatabase)?;
        return Ok((value["message"].as_str() == Some(first.as_str())).then(|| first.clone()));
    }
    let marker: Option<String> = db.query_row(
        "SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-context-summary'",
        params![lease.channel, format!("internal-context-summary:{}", lease.run)], |r| r.get(0),
    ).optional()?;
    Ok(marker.filter(|hash| *hash == hex::encode(Sha256::digest(first.as_bytes()))).map(|_| first.clone()))
}
