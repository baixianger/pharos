//! Private fixed mappings. Integration requires the typed same-transaction
//! methods listed in README; this module never accepts a pool, SQL or Scope.
use super::*;
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FixedCall<'a> {
    Reply { source: &'a str, body: &'a str },
    Thread { title: &'a str },
    Task { thread: &'a str, objective: &'a str },
    Publish { thread: &'a str, body: &'a str },
    Remember { key: &'a str, value: &'a str },
    Recall { key: &'a str },
}
fn keys(v: &Value, want: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == want.len() && want.iter().all(|k| o.contains_key(*k)))
}
fn arg<'a>(v: &'a Value, k: &str, max: usize) -> Option<&'a str> {
    v.get(k)?
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}
fn body(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 16384
            && !s
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    })
}
fn memory_value(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 8192
            && !s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    })
}
fn parse<'a>(name: &str, v: &'a Value, source: Option<&str>) -> Option<FixedCall<'a>> {
    match name {
        "reply_channel_message" if keys(v, &["messageId", "body"]) => {
            let id = arg(v, "messageId", 256)?;
            if source != Some(id) {
                return None;
            }
            Some(FixedCall::Reply {
                source: id,
                body: body(&v["body"])?,
            })
        }
        "create_thread" if keys(v, &["title"]) => Some(FixedCall::Thread {
            title: arg(v, "title", 200)?,
        }),
        "create_task" if keys(v, &["threadId", "objective"]) => Some(FixedCall::Task {
            thread: arg(v, "threadId", 256)?,
            objective: arg(v, "objective", 16384)?,
        }),
        "publish_message" if keys(v, &["threadId", "body"]) => Some(FixedCall::Publish {
            thread: arg(v, "threadId", 256)?,
            body: arg(v, "body", 16384)?,
        }),
        "remember" if keys(v, &["key", "value"]) => Some(FixedCall::Remember {
            key: arg(v, "key", 128)?,
            value: memory_value(&v["value"])?,
        }),
        "recall" if keys(v, &["key"]) => Some(FixedCall::Recall {
            key: arg(v, "key", 128)?,
        }),
        _ => None,
    }
}

impl PgAgentTx<'_> {
    /// Reads and locks only the already persisted, run-bound model tool. The
    /// typed seam rechecks epoch, current scope, consent and persisted arguments.
    /// No caller-supplied operation ID, channel, source message or SQL is used.
    pub(super) async fn execute_fixed_tool(
        mut self,
        proof: &PgAgentProof,
        lease: &Epoch,
        call_id: &str,
    ) -> Result<String> {
        let work = async {
            if !valid(call_id) || lease.epoch <= 0 {
                return Err(Error::Invalid);
            }
            let (scope, source) = self.authorize_checked_run(proof, lease).await?;
            let record = self
                .lock_persisted_fixed_tool(&scope, lease, call_id)
                .await?;
            if let Some(result) = record.terminal_result() {
                return Ok(result.to_owned());
            }
            let value: Value =
                serde_json::from_str(record.arguments()).map_err(|_| Error::Invalid)?;
            let call =
                parse(record.name(), &value, record.channel_main_source()).ok_or(Error::Invalid)?;
            // This check is closed and transaction-bound: direct-channel owner/thread
            // consent and guest restrictions are revalidated here. Direct/private
            // operations must fail closed until consent is persisted and checked.
            // Lock any target Thread before checking clock-bound consent. A
            // waiter must not act on a consent that expired while blocked.
            if source.is_some() {
                let target=match &call {FixedCall::Task{thread,..}|FixedCall::Publish{thread,..}=>Some(*thread),_=>None};
                if let Some(thread)=target {
                    let locked=self.tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
                    if locked.is_none(){return Err(Error::Denied)}
                }
                self.check_persisted_source(&scope,&lease.run,source.as_ref().ok_or(Error::Denied)?).await?;
                let fresh=self.tx.query_one_raw(stmt("SELECT r.id FROM pharos_superagent.run r JOIN pharos_agents.credentials c ON c.tenant_id=r.tenant AND c.agent_id=r.agent WHERE r.tenant=$1 AND r.id=$2 AND r.deadline_at>clock_timestamp() AND c.digest=$3 AND NOT c.revoked AND c.expires_at>clock_timestamp()",vec![scope.tenant.clone().into(),lease.run.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                if fresh.is_none(){return Err(Error::Denied)}
            }
            match (&source, &call) {
                (None, _) => self.check_fixed_tool_consent(&scope, lease, &record, &call).await?,
                (Some(_), FixedCall::Reply { .. }) if record.source_kind=="channel_main" => {},
                (Some(src), FixedCall::Thread { .. }) if record.is_direct() => self.check_source_action(&scope,&lease.run,src,"create_thread",None).await?,
                (Some(src), FixedCall::Task { thread, .. }) if record.is_direct() => self.check_source_action(&scope,&lease.run,src,"create_task",Some(thread)).await?,
                (Some(src), FixedCall::Publish { thread, .. }) if record.is_direct() => self.check_source_action(&scope,&lease.run,src,"publish_message",Some(thread)).await?,
                (Some(_), FixedCall::Remember { .. } | FixedCall::Recall { .. }) => {},
                _ => return Err(Error::Denied),
            }
            let operation = record.operation_id();
            let channel = scope.channel.as_str();
            let output = match call {
                FixedCall::Reply { source, body } => {
                    self.typed_reply_channel_message(proof, &scope, operation, source, body)
                        .await?
                }
                FixedCall::Thread { title } => {
                    let id = if let Some(src)=source.as_ref() {
                        self.create_bound_thread(&scope,&lease.run,src,operation,title).await?
                    } else { self.typed_create_thread(&scope, operation, title).await? };
                    json!({"threadId":id,"channelId":channel})
                }
                FixedCall::Task { thread, objective } => {
                    let task = self
                        .typed_create_task(&scope, operation, thread, objective, "required")
                        .await?;
                    json!({"threadId":task.thread_id,"revision":task.revision,"state":task.state})
                }
                FixedCall::Publish { thread, body } => {
                    self.typed_publish_message(proof, &scope, operation, thread, body)
                        .await?
                }
                FixedCall::Remember { key, value } => {
                    self.tx.execute_raw(stmt("INSERT INTO pharos_superagent.memory(tenant,channel,key,value,updated_by) VALUES($1,$2,$3,$4,$5) ON CONFLICT(tenant,channel,key) DO UPDATE SET value=excluded.value,updated_at=clock_timestamp(),updated_by=excluded.updated_by",vec![scope.tenant.clone().into(),scope.channel.clone().into(),key.into(),value.into(),scope.agent.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                    json!({"remembered":true,"key":key})
                }
                FixedCall::Recall { key } => {
                    let row=self.tx.query_one_raw(stmt("SELECT value FROM pharos_superagent.memory WHERE tenant=$1 AND channel=$2 AND key=$3",vec![scope.tenant.clone().into(),scope.channel.clone().into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
                    let value:Option<String>=match row {Some(row)=>Some(row.try_get("","value").map_err(|_|Error::Unavailable)?),None=>None};
                    json!({"key":key,"value":value})
                }
            };
            self.complete_persisted_fixed_tool(&scope, lease, &record, &output)
                .await
        }
        .await;
        match work {
            Ok(value) => {
                self.commit().await?;
                Ok(value)
            }
            Err(error) => {
                self.rollback().await?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_shapes_and_source_are_closed() {
        let v = json!({"messageId":"m","body":"line\nnext"});
        assert!(matches!(
            parse("reply_channel_message", &v, Some("m")),
            Some(FixedCall::Reply { .. })
        ));
        assert!(parse("reply_channel_message", &v, Some("other")).is_none());
        assert!(parse("create_thread", &json!({"title":"t","extra":1}), None).is_none());
        assert!(
            parse(
                "create_task",
                &json!({"threadId":"t","objective":"x\ny"}),
                None
            )
            .is_none()
        );
        assert!(
            parse(
                "publish_message",
                &json!({"threadId":"t","body":"x\ny"}),
                None
            )
            .is_none()
        );
        assert!(
            parse(
                "publish_message",
                &json!({"threadId":"t","body":"hello"}),
                None
            )
            .is_some()
        );
        assert!(parse("dispatch_task", &json!({}), None).is_none());
        assert!(matches!(
            parse("remember", &json!({"key":"deploy_color","value":"teal"}), None),
            Some(FixedCall::Remember { .. })
        ));
        assert!(parse("remember", &json!({"key":"","value":"teal"}), None).is_none());
        assert!(parse("remember", &json!({"key":"k","value":""}), None).is_none());
        assert!(parse("remember", &json!({"key":"k","value":"v","extra":1}), None).is_none());
        assert!(matches!(
            parse("recall", &json!({"key":"deploy_color"}), None),
            Some(FixedCall::Recall { .. })
        ));
        assert!(parse("recall", &json!({}), None).is_none());
    }
}

// PRIVATE TRANSACTION KERNELS. `LockedTool` must be minted only by the
// checked, same-pool coordinator seam documented in README; no public API
// accepts a database, arbitrary tenant/channel, actor, session or SQL.
impl PgAgentTx<'_> {
    async fn typed_create_thread(
        &self,
        scope: &PgAgentScope,
        operation: &str,
        title: &str,
    ) -> Result<String> {
        let title = title.trim();
        if !valid(title) || !valid(operation) {
            return Err(Error::Invalid);
        }
        let owner = &self.authority.tenant;
        let actor = Actor {
            principal: scope.principal.clone(),
            membership: scope.member.clone(),
        };
        owner.create_thread_checked(&self.tx,&actor,&scope.channel,title,operation).await
    }
    async fn typed_create_task(
        &self,
        scope: &PgAgentScope,
        operation: &str,
        thread: &str,
        objective: &str,
        policy: &str,
    ) -> Result<TaskRow> {
        if !valid(thread)
            || !valid(operation)
            || objective.trim().is_empty()
            || objective.len() > 16384
            || policy != "required"
        {
            return Err(Error::Invalid);
        }
        let owner = &self.authority.tenant;
        let actor = Actor {
            principal: scope.principal.clone(),
            membership: scope.member.clone(),
        };
        let row=self.tx.query_one_raw(stmt("SELECT status FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",vec![scope.tenant.clone().into(),scope.channel.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let status: String = row.try_get("", "status").map_err(|_| Error::Unavailable)?;
        if status != "open" {
            return Err(Error::Denied);
        }
        owner.create_task_checked(&self.tx,&actor,&scope.channel,thread,operation,objective,policy).await
    }
    async fn typed_publish_message(
        &self,
        proof: &PgAgentProof,
        scope: &PgAgentScope,
        operation: &str,
        thread: &str,
        body: &str,
    ) -> Result<Value> {
        self.typed_agent_message(proof, scope, operation, Some(thread), None, body)
            .await
    }
    async fn typed_reply_channel_message(
        &self,
        proof: &PgAgentProof,
        scope: &PgAgentScope,
        operation: &str,
        source: &str,
        body: &str,
    ) -> Result<Value> {
        self.typed_agent_message(proof, scope, operation, None, Some(source), body)
            .await
    }
    async fn typed_agent_message(
        &self,
        proof: &PgAgentProof,
        scope: &PgAgentScope,
        operation: &str,
        thread: Option<&str>,
        reply: Option<&str>,
        body: &str,
    ) -> Result<Value> {
        let body = body.trim();
        if !valid(operation)
            || body.is_empty()
            || body.len() > 16384
            || thread.is_some_and(|x| !valid(x))
            || reply.is_some_and(|x| !valid(x))
        {
            return Err(Error::Invalid);
        }
        // This checked accessor must return the session reference proved by the
        // locked binding, or fail closed if the binding has no provenance evidence.
        let session = self.checked_agent_session(scope,proof).await?;
        let owner = &self.authority.tenant;
        let actor = Actor {
            principal: scope.principal.clone(),
            membership: scope.member.clone(),
        };
        let target = thread.unwrap_or("");
        let receipt_scope = format!("{}:{}{}", scope.channel.len(), scope.channel, target);
        // Distinguish a channel reply from a new channel message and bind its source.
        let fp = fingerprint(&[
            "agent-message-v1",
            target,
            reply.unwrap_or(""),
            body,
            &scope.agent,
        ]);
        if let Some(id) = owner
            .replay(
                &self.tx,
                &actor,
                "agent-send",
                &receipt_scope,
                operation,
                &fp,
            )
            .await?
        {
            return self.agent_message_result(scope, &id).await;
        }
        if let Some(t) = thread {
            let row=self.tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![scope.tenant.clone().into(),scope.channel.clone().into(),t.into()])).await.map_err(|_|Error::Unavailable)?;
            if row.is_none() {
                return Err(Error::Denied);
            }
        }
        if let Some(source) = reply {
            let row=self.tx.query_one_raw(stmt("SELECT message_id FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![scope.tenant.clone().into(),scope.channel.clone().into(),source.into()])).await.map_err(|_|Error::Unavailable)?;
            if row.is_none() {
                return Err(Error::Denied);
            }
        }
        let cursor = owner.reserve_event(&self.tx, &scope.channel).await?;
        let id = uuid::Uuid::new_v4().to_string();
        self.tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,reply_id,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,commit_cursor) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'agent',$9,$10,$11)",vec![scope.tenant.clone().into(),scope.channel.clone().into(),id.clone().into(),thread.map(str::to_owned).into(),body.into(),reply.map(str::to_owned).into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),session.into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
        owner
            .record(
                &self.tx,
                &actor,
                "agent-send",
                &receipt_scope,
                operation,
                &fp,
                &id,
            )
            .await?;
        let entity = thread
            .map(|t| format!("{t}:{id}"))
            .unwrap_or_else(|| id.clone());
        owner
            .event_at(
                &self.tx,
                &actor,
                &scope.channel,
                cursor,
                if thread.is_some() {
                    "message_posted"
                } else {
                    "channel_message_posted"
                },
                &entity,
            )
            .await?;
        self.agent_message_result(scope, &id).await
    }
    async fn agent_message_result(&self, scope: &PgAgentScope, id: &str) -> Result<Value> {
        let row=self.tx.query_one_raw(stmt("SELECT message_id,body,thread_id,reply_id,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,floor(extract(epoch FROM created_at)*1000)::bigint AS created_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",vec![scope.tenant.clone().into(),scope.channel.clone().into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        let actual_id: String = row
            .try_get("", "message_id")
            .map_err(|_| Error::Unavailable)?;
        let body: String = row.try_get("", "body").map_err(|_| Error::Unavailable)?;
        let thread: Option<String> = row
            .try_get("", "thread_id")
            .map_err(|_| Error::Unavailable)?;
        let reply: Option<String> = row
            .try_get("", "reply_id")
            .map_err(|_| Error::Unavailable)?;
        let principal: String = row
            .try_get("", "author_principal")
            .map_err(|_| Error::Unavailable)?;
        let member: String = row
            .try_get("", "author_membership")
            .map_err(|_| Error::Unavailable)?;
        let kind: String = row
            .try_get("", "author_kind")
            .map_err(|_| Error::Unavailable)?;
        let agent: String = row
            .try_get("", "author_actor_id")
            .map_err(|_| Error::Unavailable)?;
        let session: Option<String> = row
            .try_get("", "author_session_ref")
            .map_err(|_| Error::Unavailable)?;
        let created: i64 = row
            .try_get("", "created_ms")
            .map_err(|_| Error::Unavailable)?;
        if actual_id != id
            || kind != "agent"
            || principal != scope.principal
            || member != scope.member
            || agent != scope.agent
        {
            return Err(Error::Conflict);
        }
        Ok(
            json!({"version":1,"id":actual_id,"body":body,"createdAt":created,"actor":{"kind":"agent","id":agent,"owner":principal,"membership":member,"sessionRef":session},"channel":scope.channel,"thread":thread,"replyToMessageId":reply}),
        )
    }
}

use super::superagent_adapter::Epoch;
use super::source_admission::CheckedSource;
pub(super) struct LockedTool { pub(super) name:String, pub(super) arguments:String, pub(super) operation:String, pub(super) terminal:Option<String>, pub(super) source_kind:String, pub(super) source:Option<String>, pub(super) call_id:String }
impl LockedTool {
    fn name(&self)->&str{&self.name} fn arguments(&self)->&str{&self.arguments} fn operation_id(&self)->&str{&self.operation}
    fn terminal_result(&self)->Option<&str>{self.terminal.as_deref()}
    fn is_direct(&self)->bool{self.source_kind=="direct"}
    fn channel_main_source(&self)->Option<&str>{self.source.as_deref()}
}
impl PgAgentTx<'_> {
    pub(super) async fn authorize_checked_run(&mut self,proof:&PgAgentProof,lease:&Epoch)->Result<(PgAgentScope,Option<CheckedSource>)>{
        let discovered=self.tx.query_one_raw(stmt("SELECT r.source_kind,x.intent FROM pharos_superagent.run r LEFT JOIN pharos_superagent.run_source x ON (x.tenant,x.channel,x.run)=(r.tenant,r.channel,r.id) WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3",vec![proof.tenant.clone().into(),proof.channel.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let kind:String=discovered.try_get("","source_kind").map_err(|_|Error::Unavailable)?;let intent:Option<String>=discovered.try_get("","intent").map_err(|_|Error::Unavailable)?;
        let (scope,source)=match (kind.as_str(),intent) {
            ("webhook"|"cron",None)=>(self.authorize(proof,&proof.channel,&proof.model,proof.revision).await?,None),
            ("direct"|"channel_main",Some(id))=>{let (scope,source)=self.authorize_with_source(proof,&id).await?;(scope,Some(source))},
            _=>return Err(Error::Denied),
        };
        let row=self.tx.query_one_raw(stmt("SELECT r.subscription_id,r.subscription_version FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status='running' AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR UPDATE OF c,r",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let _:String=row.try_get("","subscription_id").map_err(|_|Error::Unavailable)?;
        let valid=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.run r JOIN pharos_superagent.subscription s ON (s.tenant,s.id,s.version)=(r.tenant,r.subscription_id,r.subscription_version) WHERE r.tenant=$1 AND r.id=$2 AND r.deadline_at>clock_timestamp() AND s.state='active' AND s.channel=r.channel AND s.principal=r.principal AND s.member=r.member AND s.agent=r.agent AND s.model_ref=r.model_ref AND s.config_revision=r.config_revision AND s.model_config_digest=r.model_config_digest AND s.human_allow_members=r.human_allow_members AND s.human_max_wait_seconds=r.human_max_wait_seconds FOR SHARE OF s",vec![scope.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if valid.is_none(){return Err(Error::Conflict)}
        if let Some(src)=source.as_ref(){self.check_persisted_source(&scope,&lease.run,src).await?;}
        // Deadline and credential expiry are re-read after all blocking locks.
        let fresh=self.tx.query_one_raw(stmt("SELECT r.id FROM pharos_superagent.run r JOIN pharos_agents.credentials c ON c.tenant_id=r.tenant AND c.agent_id=r.agent WHERE r.tenant=$1 AND r.id=$2 AND r.deadline_at>clock_timestamp() AND c.digest=$3 AND NOT c.revoked AND c.expires_at>clock_timestamp()",vec![scope.tenant.clone().into(),lease.run.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if fresh.is_none(){return Err(Error::Denied)}Ok((scope,source))
    }
    pub(super) async fn lock_persisted_fixed_tool(&self,scope:&PgAgentScope,lease:&Epoch,call_id:&str)->Result<LockedTool>{
        let row=self.tx.query_one_raw(stmt("SELECT t.name,t.arguments,t.operation_id,t.state,t.result_message,r.source_kind,r.source_message_id FROM pharos_superagent.model_tools t JOIN pharos_superagent.run r ON (r.tenant,r.id)=(t.tenant,t.run) WHERE t.tenant=$1 AND t.run=$2 AND t.call_id=$3 FOR UPDATE OF t",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let terminal:Option<String>=row.try_get("","result_message").map_err(|_|Error::Unavailable)?;
        if !matches!(state.as_str(),"unknown"|"terminal") || (state=="terminal")!=terminal.is_some(){return Err(Error::Conflict)}
        Ok(LockedTool{name:row.try_get("","name").map_err(|_|Error::Unavailable)?,arguments:row.try_get("","arguments").map_err(|_|Error::Unavailable)?,operation:row.try_get("","operation_id").map_err(|_|Error::Unavailable)?,source_kind:row.try_get("","source_kind").map_err(|_|Error::Unavailable)?,source:row.try_get("","source_message_id").map_err(|_|Error::Unavailable)?,terminal,call_id:call_id.into()})
    }
    async fn check_fixed_tool_consent(&self,_scope:&PgAgentScope,_lease:&Epoch,record:&LockedTool,_call:&FixedCall<'_>)->Result<()> {
        // Only checked host admissions exist; direct/channel-main need their
        // own authenticated admission and current consent implementation.
        if !matches!(record.source_kind.as_str(),"webhook"|"cron") {return Err(Error::MissingCapability)}Ok(())
    }
    pub(super) async fn checked_agent_session(&self,scope:&PgAgentScope,proof:&PgAgentProof)->Result<Option<String>> {
        if !self.validated || !std::sync::Arc::ptr_eq(&self.authority.binding,&proof.binding) || (scope.tenant.as_str(),scope.channel.as_str(),scope.principal.as_str(),scope.member.as_str(),scope.agent.as_str(),scope.model.as_str(),scope.revision)!=(proof.tenant.as_str(),proof.channel.as_str(),proof.principal.as_str(),proof.member.as_str(),proof.agent.as_str(),proof.model.as_str(),proof.revision) {return Err(Error::Denied)}
        // Exact owner-issued route grant plus the same digest that established
        // the current transaction's authenticated Agent scope. The transaction
        // already holds the member, tenant, credential and binding locks.
        let row=self.tx.query_one_raw(stmt("SELECT c.agent_id FROM pharos_agents.credentials c JOIN pharos_agents.bindings b USING(tenant_id,agent_id) WHERE c.tenant_id=$1 AND c.agent_id=$2 AND c.principal_id=$3 AND c.membership_id=$4 AND c.digest=$5 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND b.channel_id=$6 AND b.model_ref=$7 AND b.config_revision=$8 AND b.active AND b.channel_post",vec![scope.tenant.clone().into(),scope.agent.clone().into(),scope.principal.clone().into(),scope.member.clone().into(),proof.digest.clone().into(),scope.channel.clone().into(),scope.model.clone().into(),scope.revision.into()])).await.map_err(|_|Error::Unavailable)?;
        if row.is_none(){return Err(Error::Denied)}
        // PG Agent registration has no session provenance. NULL is the actual
        // registered value, not an invented Session ID or provider completion.
        Ok(None)
    }
    async fn complete_persisted_fixed_tool(&self,scope:&PgAgentScope,lease:&Epoch,record:&LockedTool,output:&Value)->Result<String> {
        let call=crate::superagent::Call{id:record.call_id.clone(),name:record.name.clone(),arguments:record.arguments.clone()};
        let result=crate::superagent::rig_adapter::result_message(&call,&output.to_string()).map_err(|_|Error::Invalid)?;
        let n=self.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='terminal',result_message=$5 WHERE tenant=$1 AND run=$2 AND call_id=$3 AND operation_id=$4 AND state='unknown' AND result_message IS NULL",vec![scope.tenant.clone().into(),lease.run.clone().into(),record.call_id.clone().into(),record.operation.clone().into(),result.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();if n!=1{return Err(Error::Conflict)}Ok(result)
    }
}

pub(in crate::business) enum ToolAdvance { None, Settled, Progress, Dispatched, Waiting { budget_live:bool, request_live:bool } }
impl PgAgentTx<'_> {
    /// Fixed dispatch based solely on the persisted first outstanding call.
    /// Unsupported names fail closed; no caller can choose an operation.
    pub(in crate::business) async fn advance_persisted_tool(mut self,proof:&PgAgentProof,lease:&Epoch)->Result<ToolAdvance> {
        let row=self.tx.query_one_raw(stmt("SELECT name,call_id,state,arguments FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND state IN ('pending','dispatched','unknown','waiting') ORDER BY turn_id,ordinal LIMIT 1",vec![proof.tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let Some(row)=row else {self.rollback().await?;return Ok(ToolAdvance::None)};
        let name:String=row.try_get("","name").map_err(|_|Error::Unavailable)?;
        let call:String=row.try_get("","call_id").map_err(|_|Error::Unavailable)?;
        let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
        let arguments:String=row.try_get("","arguments").map_err(|_|Error::Unavailable)?;
        if state=="waiting" {
            if name!="request_human_input" {self.rollback().await?;return Err(Error::Conflict)}
            let mut tx=self;
            let mut wait=tx.authorize_waiting_human(proof,lease,&call).await?;
            let outcome=wait.consume_decision().await?;
            let (budget_live,request_live)=(wait.budget_live,wait.request_live);
            drop(wait);
            tx.commit().await?;
            return Ok(match outcome {
                super::human_wait::HumanWaitOutcome::Consumed=>ToolAdvance::Settled,
                super::human_wait::HumanWaitOutcome::Waiting=>ToolAdvance::Waiting{budget_live,request_live},
                super::human_wait::HumanWaitOutcome::Expired=>ToolAdvance::Waiting{budget_live,request_live},
            })
        }
        match name.as_str(){
            "request_human_input"=>{
                let authority=self.authority;
                if state=="pending" {
                    let mut reservation=self;
                    let (scope,_source)=reservation.authorize_checked_run(proof,lease).await?;
                    let n=reservation.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='unknown' WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state='pending'",vec![scope.tenant.into(),lease.run.clone().into(),call.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
                    if n!=1{reservation.rollback().await?;return Err(Error::Conflict)}
                    reservation.commit().await?;
                    match authority.begin(proof).await?.request_human(proof,lease,&call).await {
                        Ok(_)=>{},
                        Err(e @ (Error::Invalid|Error::Denied|Error::MissingCapability)) => {
                            let _=e;
                            authority.begin(proof).await?.reject_persisted_tool(proof,lease,&call,"human_input_rejected").await?;
                        }
                        Err(e)=>return Err(e),
                    }
                } else if state=="unknown" {
                    match self.request_human(proof,lease,&call).await {
                        Ok(_)=>{},
                        Err(e @ (Error::Invalid|Error::Denied|Error::MissingCapability)) => {
                            let _=e;
                            authority.begin(proof).await?.reject_persisted_tool(proof,lease,&call,"human_input_rejected").await?;
                        }
                        Err(e)=>return Err(e),
                    }
                } else {self.rollback().await?;return Err(Error::Conflict)}
                Ok(ToolAdvance::Progress)
            },
            "create_thread"|"create_task"|"publish_message"|"reply_channel_message"|"remember"|"recall"=>{
                if state=="unknown" {
                    // The effect transaction holds the same model_tools row
                    // until its receipt and terminal commit. FOR UPDATE in
                    // execute_fixed_tool waits for that transaction; replay
                    // uses its durable operation and business fingerprint.
                    let authority=self.authority;
                    match self.execute_fixed_tool(proof,lease,&call).await {
                        Ok(_)=>{},
                        Err(e @ (Error::Invalid|Error::Denied|Error::MissingCapability)) => {
                            let _=e;
                            authority.begin(proof).await?.reject_persisted_tool(proof,lease,&call,"tool_rejected").await?;
                        }
                        Err(e)=>return Err(e),
                    }
                    return Ok(ToolAdvance::Settled)
                }
                if state!="pending"{self.rollback().await?;return Err(Error::Conflict)}
                // Commit a durable uncertainty fence before effect dispatch. A
                // cancelled or ambiguous later commit cannot replay on restart.
                let authority=self.authority;
                let mut reservation=self;
                let (scope,_source)=reservation.authorize_checked_run(proof,lease).await?;
                let n=reservation.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='unknown' WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state='pending'",vec![scope.tenant.into(),lease.run.clone().into(),call.clone().into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
                if n!=1{reservation.rollback().await?;return Err(Error::Conflict)}
                reservation.commit().await?;
                match authority.begin(proof).await?.execute_fixed_tool(proof,lease,&call).await {
                    Ok(_)=>{},
                    Err(e @ (Error::Invalid|Error::Denied|Error::MissingCapability)) => {
                        let _=e;
                        authority.begin(proof).await?.reject_persisted_tool(proof,lease,&call,"tool_rejected").await?;
                    }
                    Err(e)=>return Err(e),
                }
                Ok(ToolAdvance::Settled)
            },
            "dispatch_task"=>{
                let authority=self.authority;
                match self.dispatch_next(proof,&proof.channel,&proof.model,proof.revision,lease).await {
                    Ok(_)=>Ok(ToolAdvance::Dispatched),
                    Err(e @ (Error::Invalid|Error::Denied|Error::MissingCapability)) => {
                        let _=e;
                        authority.begin(proof).await?.reject_persisted_tool(proof,lease,&call,"dispatch_not_authorized").await?;
                        Ok(ToolAdvance::Settled)
                    }
                    Err(e)=>Err(e),
                }
            },
            // A persisted call this surface cannot execute (for example a read
            // tool that is only implemented on the SQLite coordinator) must not
            // wedge the channel. Nothing was dispatched, so the only durable
            // effect is a terminal error result the model can react to. Calls
            // already marked unknown stay fail-closed.
            _=>{
                if matches!(state.as_str(),"pending"|"unknown") {
                    let scope=match self.authorize_checked_run(proof,lease).await {Ok((scope,_))=>scope,Err(e)=>{self.rollback().await?;return Err(e)}};
                    let _=(name.clone(),arguments.clone());
                    if let Err(e)=self.reject_tool_in_tx(&scope,lease,&call,"tool_not_supported_on_this_surface").await {self.rollback().await?;return Err(e)}
                    self.commit().await?;
                    return Ok(ToolAdvance::Settled)
                }
                self.rollback().await?;Err(Error::MissingCapability)
            }
        }
    }
}

impl PgAgentTx<'_> {
    /// Conclusive, effect-free rejection: persist a terminal tool error so the
    /// model can continue. Never used for unknown/dispatched external effects.
    async fn reject_tool_in_tx(&self,scope:&PgAgentScope,lease:&Epoch,call_id:&str,reason:&str)->Result<()> {
        let row=self.tx.query_one_raw(stmt("SELECT name,arguments,state FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2 AND call_id=$3 FOR UPDATE",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
        let name:String=row.try_get("","name").map_err(|_|Error::Unavailable)?;
        let arguments:String=row.try_get("","arguments").map_err(|_|Error::Unavailable)?;
        let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
        if state=="terminal"{return Ok(())}
        if !matches!(state.as_str(),"pending"|"unknown"){return Err(Error::Conflict)}
        let call=crate::superagent::Call{id:call_id.into(),name,arguments};
        let message=crate::superagent::rig_adapter::result_message(&call,&serde_json::json!({"error":reason}).to_string()).map_err(|_|Error::Invalid)?;
        let n=self.tx.execute_raw(stmt("UPDATE pharos_superagent.model_tools SET state='terminal',result_message=$4 WHERE tenant=$1 AND run=$2 AND call_id=$3 AND state IN ('pending','unknown')",vec![scope.tenant.clone().into(),lease.run.clone().into(),call_id.into(),message.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
        if n!=1{return Err(Error::Conflict)}
        Ok(())
    }
    /// Settle a rejected call from a fresh transaction (the execution attempt
    /// consumed its own transaction and rolled back without any effect).
    pub(in crate::business) async fn reject_persisted_tool(mut self,proof:&PgAgentProof,lease:&Epoch,call_id:&str,reason:&str)->Result<()> {
        let result=async {
            let scope=self.authorize(proof,&proof.channel,&proof.model,proof.revision).await?;
            let active=self.tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.channel c JOIN pharos_superagent.run r ON (r.tenant,r.channel,r.id)=(c.tenant,c.channel,c.active_run) WHERE c.tenant=$1 AND c.channel=$2 AND c.active_run=$3 AND c.epoch=$4 AND r.status IN ('running','modeling') AND r.principal=$5 AND r.member=$6 AND r.agent=$7 AND r.model_ref=$8 AND r.config_revision=$9 FOR SHARE OF c,r",vec![scope.tenant.clone().into(),scope.channel.clone().into(),lease.run.clone().into(),lease.epoch.into(),scope.principal.clone().into(),scope.member.clone().into(),scope.agent.clone().into(),scope.model.clone().into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?;
            if active.is_none(){return Err(Error::Conflict)}
            self.reject_tool_in_tx(&scope,lease,call_id,reason).await
        }.await;
        match result {Ok(())=>{self.commit().await?;Ok(())},Err(e)=>{self.rollback().await?;Err(e)}}
    }
}

impl PgAgentTx<'_> {
    /// Read-only recovery for an exact persisted model call. Absence of a
    /// terminal record is not proof that an ambiguous transaction failed.
    pub(in crate::business) async fn recover_fixed_call(mut self,proof:&PgAgentProof,lease:&Epoch,call_id:&str)->Result<Option<String>> {
        let result=async {
            if !valid(call_id)||lease.epoch<=0{return Err(Error::Invalid)}
            let scope=self.authorize(proof,&proof.channel,&proof.model,proof.revision).await?;
            let row=self.tx.query_one_raw(stmt("SELECT t.state,t.result_message FROM pharos_superagent.model_tools t JOIN pharos_superagent.run r ON (r.tenant,r.id)=(t.tenant,t.run) JOIN pharos_superagent.channel c ON (c.tenant,c.channel,c.active_run)=(r.tenant,r.channel,r.id) WHERE t.tenant=$1 AND t.run=$2 AND t.call_id=$3 AND c.epoch=$4 AND r.channel=$5 AND r.principal=$6 AND r.member=$7 AND r.agent=$8 AND r.model_ref=$9 AND r.config_revision=$10 FOR SHARE OF t,r,c",vec![scope.tenant.into(),lease.run.clone().into(),call_id.into(),lease.epoch.into(),scope.channel.into(),scope.principal.into(),scope.member.into(),scope.agent.into(),scope.model.into(),scope.revision.to_string().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let value:Option<String>=row.try_get("","result_message").map_err(|_|Error::Unavailable)?;
            match (state.as_str(),value){("terminal",Some(value))=>Ok(Some(value)),("unknown",None)=>Ok(None),_=>Err(Error::Conflict)}
        }.await;
        match result {Ok(value)=>{self.commit().await?;Ok(value)},Err(error)=>{self.rollback().await?;Err(error)}}
    }
}
