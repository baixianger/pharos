//! Authority-bound adapter for the existing durable SuperAgent coordinator.
//! All authority originates in operator configuration, never in model arguments.
use crate::{
    superagent::{
        BusinessPort, Call, Coordinator, DirectConsent, DirectMessage, DirectOwner, DirectReceipt,
        ModelPort, Scope, ToolOutcome,
    },
    Error, Result,
};
use serde_json::{json, Value};
use rig_core::serde;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub tenant: String,
    pub channel: String,
    pub principal: String,
    pub member_instance: String,
    pub agent: String,
    pub model_ref: String,
    /// Non-secret fingerprint of provider endpoint, model and policy.
    pub model_config_revision: String,
    pub max_steps: u32,
    pub max_tools: u32,
    pub budget_ms: i64,
    /// Trusted operator policy; never supplied by the model.
    pub human_input_allow_members: bool,
    pub human_input_max_wait_seconds: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "rig_core::serde", deny_unknown_fields)]
pub struct GuestEventOrigin {
    pub sequence: i64,
    pub channel: String,
    pub kind: String,
    pub entity: String,
    pub subject_kind: String,
    pub grant_id: String,
    pub grant_epoch: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestAuthorization { Allowed, Denied, Unavailable }
pub enum GuestOriginLookup { Found(GuestEventOrigin), InvalidSource, Unavailable }
/// Only a proven pre-commit rejection can be returned as a completed failure.
pub enum BusinessOutcome { Complete(Value), Rejected, Unknown }
/// The concrete implementation must resolve every thread to this channel and
/// recheck live membership and grant state at each method's commit boundary.
/// Side effects receive the durable coordinator operation as idempotency key.
pub trait ChannelBusiness {
    /// Verify immutable source and all live guest/issuer/grant authority.
    fn authorize_guest_source(&mut self, _binding: &Binding, _origin: &GuestEventOrigin) -> GuestAuthorization {
        GuestAuthorization::Unavailable
    }
    /// Recheck live credential and Channel read authority before each model turn.
    fn authorize_history(&mut self, binding: &Binding) -> bool;
    /// Recheck the initiating human's live tenant and Channel membership.
    fn authorize_direct(&mut self, _binding: &Binding, _owner: &DirectOwner) -> bool {
        false
    }
    fn authorize_direct_thread(
        &mut self,
        _binding: &Binding,
        _owner: &DirectOwner,
        _thread: &str,
    ) -> bool {
        false
    }
    /// Idempotent create in the single shared HumanRequest ledger.
    fn request_human_input(
        &mut self,
        _binding: &Binding,
        _operation: &str,
        _intent: &Value,
    ) -> std::result::Result<Value, ()> {
        Err(())
    }
    fn human_input_lookup(
        &mut self,
        _binding: &Binding,
        _operation: &str,
        _intent: &Value,
    ) -> std::result::Result<Option<Value>, ()> {
        Err(())
    }
    fn human_input_decision(
        &mut self,
        _binding: &Binding,
        _intent: &Value,
        _request_id: &str,
    ) -> std::result::Result<Option<Value>, ()> {
        Err(())
    }
    fn human_input_ack(
        &mut self,
        _binding: &Binding,
        _intent: &Value,
        _request_id: &str,
        _decision_id: &str,
    ) -> std::result::Result<(), ()> {
        Err(())
    }
    /// Return only a verified current human decision for this exact version.
    fn review_decision(
        &mut self,
        _binding: &Binding,
        _thread: &str,
        _revision: i64,
        _digest: &str,
    ) -> std::result::Result<Option<Value>, ()> {
        Ok(None)
    }
    fn create_thread(
        &mut self,
        _binding: &Binding,
        _operation: &str,
        _title: &str,
    ) -> std::result::Result<Value, ()> {
        Err(())
    }
    fn read_thread(&mut self, binding: &Binding, thread: &str) -> std::result::Result<Value, ()>;
    /// Read one canonical Channel main message, scoped to the bound Channel.
    fn read_channel_message(
        &mut self,
        _binding: &Binding,
        _message_id: &str,
    ) -> std::result::Result<Value, ()> {
        Err(())
    }
    /// Bounded recent main-Channel context, under current Channel read authority.
    fn list_channel_messages(&mut self, _binding: &Binding) -> std::result::Result<Value, ()> {
        Err(())
    }
    fn reply_channel_message(
        &mut self,
        _binding: &Binding,
        _operation: &str,
        _source_id: &str,
        _body: &str,
    ) -> std::result::Result<Value, ()> {
        Err(())
    }
    fn list_execution_targets(&mut self, _binding: &Binding) -> std::result::Result<Value, ()> {
        Err(())
    }
    /// List open Threads of the bound Channel so the agent can avoid duplicates.
    fn list_threads(&mut self, _binding: &Binding) -> std::result::Result<Value, ()> {
        Err(())
    }
    /// List the bound Channel's members (human and agent) for addressing.
    fn list_channel_members(&mut self, _binding: &Binding) -> std::result::Result<Value, ()> {
        Err(())
    }
    fn create_task(
        &mut self,
        binding: &Binding,
        operation: &str,
        thread: &str,
        objective: &str,
    ) -> std::result::Result<Value, ()>;
    fn create_task_outcome(&mut self, binding: &Binding, operation: &str, thread: &str, objective: &str) -> BusinessOutcome {
        match self.create_task(binding, operation, thread, objective) {
            Ok(value) => BusinessOutcome::Complete(value),
            Err(()) => BusinessOutcome::Unknown,
        }
    }
    fn dispatch_task(
        &mut self,
        binding: &Binding,
        operation: &str,
        thread: &str,
        node: &str,
        grant: &str,
        revision: i64,
    ) -> std::result::Result<Value, ()>;
    fn dispatch_task_outcome(&mut self, binding: &Binding, operation: &str, thread: &str, node: &str, grant: &str, revision: i64) -> BusinessOutcome {
        match self.dispatch_task(binding, operation, thread, node, grant, revision) {
            Ok(value) => BusinessOutcome::Complete(value), Err(()) => BusinessOutcome::Unknown,
        }
    }
    fn dispatch_receipt(&mut self, _binding: &Binding, _operation: &str, _thread: &str, _node: &str, _grant: &str, _revision: i64) -> std::result::Result<Option<String>, ()> { Err(()) }
    fn operate_desktop(
        &mut self,
        _binding: &Binding,
        _operation: &str,
        _node: &str,
        _grant: &str,
        _request: pharos_protocol::node_stream::NodeDesktopControlRequest,
    ) -> ToolOutcome {
        tool_rejection("desktop operation unavailable")
    }
    fn publish_message(
        &mut self,
        binding: &Binding,
        operation: &str,
        thread: &str,
        body: &str,
    ) -> std::result::Result<Value, ()>;
    fn request_human_review(
        &mut self,
        binding: &Binding,
        operation: &str,
        thread: &str,
    ) -> std::result::Result<Value, ()>;
    fn request_human_review_outcome(&mut self, binding: &Binding, operation: &str, thread: &str) -> BusinessOutcome {
        match self.request_human_review(binding, operation, thread) {
            Ok(value) => BusinessOutcome::Complete(value), Err(()) => BusinessOutcome::Unknown,
        }
    }
}
fn human_source(intent: &Value) -> Option<crate::human_requests::Source> {
    Some(crate::human_requests::Source {
        kind: intent["source"]["kind"].as_str()?.into(),
        id: intent["source"]["id"].as_str()?.into(),
        revision: intent["source"]["revision"].as_str()?.into(),
        hash: intent["source"]["hash"].as_str()?.into(),
    })
}
/// Revalidate current authority before recovering a scope. Caller holds the exclusive worker lease.
pub fn recover_exclusive_startup<B: ChannelBusiness>(coordinator: &mut Coordinator, binding: &Binding, business: &mut B) -> Result<bool> {
    if coordinator.tenant_id() != binding.tenant || !business.authorize_history(binding) { return Err(Error::Conflict); }
    let scope = Scope { tenant: binding.tenant.clone(), channel: binding.channel.clone(), principal: binding.principal.clone(), member_instance: binding.member_instance.clone(), model_ref: model_pin(binding).ok_or(Error::Conflict)?, agent: binding.agent.clone() };
    coordinator.recover_scoped(&scope)
}
fn context_needs_compaction(usage: &serde_json::Value, threshold: u8) -> bool {
    let used = usage.pointer("/usage/inputTokens").and_then(|v| v.as_u64());
    let window = usage.pointer("/usage/contextWindow").and_then(|v| v.as_u64());
    used.zip(window).is_some_and(|(used, window)| {
        window > 0 && (used as u128) * 100 >= (window as u128) * u128::from(threshold)
    })
}

fn model_pin(b: &Binding) -> Option<String> {
    if b.model_ref.is_empty()
        || b.model_ref.len() > 256
        || b.model_config_revision.is_empty()
        || b.model_config_revision.len() > 256
        || b.model_ref.contains('\0')
        || b.model_config_revision.contains('\0')
    {
        return None;
    }
    Some(format!("{}\0{}", b.model_ref, b.model_config_revision))
}
pub struct AuthorizedPort<'a, B> {
    pub binding: &'a Binding,
    pub business: &'a mut B,
    pub direct_owner: Option<&'a DirectOwner>,
    pub direct_consent: Option<&'a DirectConsent>,
    pub direct_created_threads: Vec<String>,
    pub channel_main_source: Option<&'a str>,
    pub guest_source: bool,
}
fn arg<'a>(v: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    v.get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}
fn message_body(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= max
            && !s
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    })
}
fn exact_keys(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}
/// A definite refusal before a business effect, distinct from legacy prose receipts.
fn tool_rejection(error: &'static str) -> ToolOutcome {
    ToolOutcome::Complete(json!({"ok":false,"error":error}).to_string())
}
impl<B: ChannelBusiness> BusinessPort for AuthorizedPort<'_, B> {
    fn prepare(
        &mut self,
        scope: &Scope,
        run: &str,
        operation: &str,
        call: &Call,
        remaining_ms: i64,
    ) -> std::result::Result<Option<String>, String> {
        if call.name != "request_human_input" || self.direct_owner.is_some() {
            return Ok(None);
        }
        if scope.tenant != self.binding.tenant
            || scope.channel != self.binding.channel
            || scope.principal != self.binding.principal
            || scope.member_instance != self.binding.member_instance
            || scope.agent != self.binding.agent
            || model_pin(self.binding).as_deref() != Some(scope.model_ref.as_str())
        {
            return Err("scope".into());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "clock")?
            .as_secs();
        let policy = crate::superagent::human_input::Policy {
            allow_members: self.binding.human_input_allow_members,
            max_wait_seconds: self.binding.human_input_max_wait_seconds,
        };
        Ok(crate::superagent::human_input::prepare(
            scope,
            run,
            operation,
            call,
            policy,
            remaining_ms,
            i64::try_from(now).map_err(|_| "clock")?,
        )
        .ok()
        .map(|v| v.to_string()))
    }
    fn execute_prepared(
        &mut self,
        scope: &Scope,
        operation: &str,
        call: &Call,
        intent: Option<&str>,
    ) -> ToolOutcome {
        if call.name != "request_human_input" {
            return self.execute(scope, operation, call);
        }
        if self.direct_owner.is_some() || !self.business.authorize_history(self.binding) {
            return tool_rejection("authorization rejected");
        }
        let Some(intent) = intent.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
            return tool_rejection("invalid human input");
        };
        match self
            .business
            .request_human_input(self.binding, operation, &intent)
        {
            Ok(result) if result["requestId"].as_str().is_some() => ToolOutcome::Waiting(
                json!({"intent":intent,"requestId":result["requestId"]}).to_string(),
            ),
            _ => ToolOutcome::Unknown,
        }
    }
    fn execute(&mut self, scope: &Scope, operation: &str, call: &Call) -> ToolOutcome {
        let b = self.binding;
        // A guest-triggered run must not gain a new enumeration path into
        // local Channel context beyond its existing source-specific reads.
        if self.guest_source && call.name == "list_channel_messages" {
            return tool_rejection("guest channel context unavailable");
        }
        if self.guest_source && matches!(call.name.as_str(), "create_task" | "dispatch_task" | "list_execution_targets" | "operate_desktop") {
            return tool_rejection("guest execution unavailable");
        }
        if scope.tenant != b.tenant
            || scope.channel != b.channel
            || scope.principal != b.principal
            || scope.member_instance != b.member_instance
            || model_pin(b).as_deref() != Some(scope.model_ref.as_str())
            || scope.agent != b.agent
        {
            return tool_rejection("authorization rejected");
        }
        if let Some(owner) = self.direct_owner {
            if !self.business.authorize_history(b) || !self.business.authorize_direct(b, owner) {
                return tool_rejection("authorization rejected");
            }
            let parsed: Value = match serde_json::from_str(&call.arguments) {
                Ok(v) => v,
                Err(_) => return tool_rejection("invalid arguments"),
            };
            let thread = parsed.get("threadId").and_then(Value::as_str);
            let channel_scoped = matches!(call.name.as_str(),
                "create_thread" | "read_channel_message" | "list_channel_messages" | "reply_channel_message" | "list_execution_targets" | "list_threads" | "list_channel_members");
            if !channel_scoped
                && !thread.is_some_and(|id| self.business.authorize_direct_thread(b, owner, id))
            {
                return tool_rejection("authorization rejected");
            }
            let read = matches!(call.name.as_str(), "read_thread" | "read_channel_message" | "list_channel_messages" | "list_execution_targets" | "list_threads" | "list_channel_members");
            let consented = self.direct_consent.is_some_and(|c| {
                c.channel_id == b.channel
                    && c.actions.contains(&call.name)
                    && (channel_scoped
                        || thread.is_some_and(|id| {
                            c.thread_ids.iter().any(|t| t == id)
                                || self.direct_created_threads.iter().any(|t| t == id)
                        }))
            });
            if !read && !consented {
                return tool_rejection("private conversation tool unavailable");
            }
        }
        let Ok(v): std::result::Result<Value, _> = serde_json::from_str(&call.arguments) else {
            return tool_rejection("invalid arguments");
        };
        let args = |keys: &[&str]| exact_keys(&v, keys).then_some(&v);
        let outcome = match call.name.as_str() {
            "create_thread" => args(&["title"])
                .and_then(|v| arg(v, "title", 200))
                .map(|title| self.business.create_thread(b, operation, title)),
            "read_thread" => args(&["threadId"])
                .and_then(|v| arg(v, "threadId", 256))
                .map(|t| self.business.read_thread(b, t)),
            "read_channel_message" => args(&["messageId"])
                .and_then(|v| arg(v, "messageId", 256))
                .map(|id| self.business.read_channel_message(b, id)),
            "reply_channel_message" => args(&["messageId", "body"])
                .and_then(|v| arg(v, "messageId", 256).zip(message_body(&v["body"], 16384)))
                .filter(|(id, _)| self.channel_main_source == Some(*id))
                .map(|(id, body)| self.business.reply_channel_message(b, operation, id, body)),
            "list_channel_messages" => args(&[]).map(|_| self.business.list_channel_messages(b)),
            "list_execution_targets" => args(&[]).map(|_| self.business.list_execution_targets(b)),
            "list_threads" => args(&[]).map(|_| self.business.list_threads(b)),
            "list_channel_members" => args(&[]).map(|_| self.business.list_channel_members(b)),
            "create_task" => {
                let Some((thread, objective)) = args(&["threadId", "objective"])
                    .and_then(|v| arg(v, "threadId", 256).zip(message_body(&v["objective"], 16384))) else {
                    return tool_rejection("invalid arguments");
                };
                return match self.business.create_task_outcome(b, operation, thread, objective) {
                    BusinessOutcome::Complete(result) => ToolOutcome::Complete(json!({"ok":true,"result":result}).to_string()),
                    BusinessOutcome::Rejected => ToolOutcome::Complete(json!({"ok":false,"error":"task rejected"}).to_string()),
                    BusinessOutcome::Unknown => ToolOutcome::Unknown,
                };
            },
            "dispatch_task" => {
                let Some((((thread,node),grant),revision)) = args(&["threadId", "nodeId", "grantId", "revision"])
                    .and_then(|v| arg(v,"threadId",256).zip(arg(v,"nodeId",512)).zip(arg(v,"grantId",256)).zip(v["revision"].as_i64().filter(|n| *n>0))) else { return tool_rejection("invalid arguments"); };
                return match self.business.dispatch_task_outcome(b,operation,thread,node,grant,revision) {
                    BusinessOutcome::Complete(result) => ToolOutcome::Complete(json!({"ok":true,"result":result}).to_string()),
                    BusinessOutcome::Rejected => tool_rejection("dispatch rejected"),
                    BusinessOutcome::Unknown => ToolOutcome::Unknown,
                };
            }
            "operate_desktop" => {
                let request = args(&["nodeId", "grantId", "command", "args"])
                    .and_then(|v| {
                        let node = arg(v, "nodeId", 512)?;
                        let grant = arg(v, "grantId", 256)?;
                        let command = arg(v, "command", 128)?;
                        let args = v["args"].as_array()?;
                        if args.len() > 64 { return None; }
                        let args = args.iter().map(|arg| {
                            arg.as_str().filter(|s| s.len() <= 4096 && !s.contains('\0')).map(str::to_owned)
                        }).collect::<Option<Vec<_>>>()?;
                        Some((node, grant, pharos_protocol::node_stream::NodeDesktopControlRequest {
                            command: command.to_owned(), args, timeout_ms: None,
                        }))
                    });
                return match request {
                    Some((node, grant, request)) => self.business.operate_desktop(b, operation, node, grant, request),
                    None => tool_rejection("invalid arguments"),
                };
            }
            "publish_message" => args(&["threadId", "body"])
                .and_then(|v| arg(v, "threadId", 256).zip(message_body(&v["body"], 16384)))
                .map(|(t, s)| self.business.publish_message(b, operation, t, s)),
            "request_human_review" => {
                let Some(thread) = args(&["threadId"]).and_then(|v| arg(v,"threadId",256)) else { return tool_rejection("invalid arguments"); };
                return match self.business.request_human_review_outcome(b,operation,thread) {
                    BusinessOutcome::Complete(result) => ToolOutcome::Waiting(json!({"ok":true,"result":result}).to_string()),
                    BusinessOutcome::Rejected => tool_rejection("review rejected"),
                    BusinessOutcome::Unknown => ToolOutcome::Unknown,
                };
            }
            _ => return tool_rejection("invalid or unsupported tool"),
        };
        match outcome {
            Some(Ok(result)) => {
                ToolOutcome::Complete(json!({"ok":true,"result":result}).to_string())
            }
            // A failing side effect can be indeterminate; never replay it automatically.
            Some(Err(())) if call.name != "read_thread" && call.name != "read_channel_message" && call.name != "list_channel_messages" && call.name != "list_execution_targets" && call.name != "list_threads" && call.name != "list_channel_members" => {
                ToolOutcome::Unknown
            }
            Some(Err(())) => tool_rejection("read failed"),
            None => tool_rejection("invalid arguments"),
        }
    }
}
/// Enqueue once with a stable source-specific delivery id. The caller must
/// authorize the source and binding before entering this method.
pub fn enqueue(
    coordinator: &mut Coordinator,
    binding: &Binding,
    inbox_id: &str,
    message: &str,
) -> Result<String> {
    if coordinator.tenant_id() != binding.tenant
        || binding.tenant.is_empty()
        || binding.channel.is_empty()
        || binding.principal.is_empty()
        || binding.member_instance.is_empty()
        || binding.agent.is_empty()
        || model_pin(binding).is_none()
        || binding.max_steps == 0
        || binding.max_steps > 32
        || binding.max_tools > 64
        || binding.budget_ms <= 0
        || inbox_id.is_empty()
        || inbox_id.len() > 256
        || message.is_empty()
        || message.len() > 16384
    {
        return Err(Error::Conflict);
    }
    let run = coordinator.enqueue_with_budget(
        &binding.channel,
        &binding.agent,
        &binding.principal,
        &binding.member_instance,
        inbox_id,
        message,
        binding.max_steps,
        binding.max_tools,
        binding.budget_ms,
        &model_pin(binding).ok_or(Error::Conflict)?,
    )?;
    Ok(run)
}
/// Authorized direct requests share the existing durable run and inbox ledger.
pub fn direct_send<B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    binding: &Binding,
    owner: &DirectOwner,
    business: &mut B,
    request_id: &str,
    body: &str,
    consent: &DirectConsent,
) -> Result<DirectReceipt> {
    if coordinator.tenant_id() != binding.tenant
        || !business.authorize_history(binding)
        || !business.authorize_direct(binding, owner)
    {
        return Err(Error::NotFound);
    }
    let scope = Scope {
        tenant: binding.tenant.clone(),
        channel: binding.channel.clone(),
        principal: binding.principal.clone(),
        member_instance: binding.member_instance.clone(),
        agent: binding.agent.clone(),
        model_ref: model_pin(binding).ok_or(Error::Conflict)?,
    };
    coordinator.enqueue_direct(
        &scope,
        owner,
        request_id,
        body,
        binding.max_steps,
        binding.max_tools,
        binding.budget_ms,
        consent,
    )
}
pub fn direct_list<B: ChannelBusiness>(
    coordinator: &Coordinator,
    binding: &Binding,
    owner: &DirectOwner,
    business: &mut B,
    after: i64,
    limit: u32,
) -> Result<Vec<DirectMessage>> {
    if coordinator.tenant_id() != binding.tenant
        || !business.authorize_history(binding)
        || !business.authorize_direct(binding, owner)
    {
        return Err(Error::NotFound);
    }
    coordinator.direct_messages(&binding.channel, &binding.agent, owner, after, limit)
}
pub fn direct_recent<B: ChannelBusiness>(
    coordinator: &Coordinator,
    binding: &Binding,
    owner: &DirectOwner,
    business: &mut B,
    before: Option<i64>,
    limit: u32,
) -> Result<Vec<DirectMessage>> {
    if coordinator.tenant_id() != binding.tenant
        || !business.authorize_history(binding)
        || !business.authorize_direct(binding, owner)
    {
        return Err(Error::NotFound);
    }
    coordinator.direct_recent(&binding.channel, &binding.agent, owner, before, limit)
}
pub fn direct_lookup_request<B: ChannelBusiness>(
    coordinator: &Coordinator,
    binding: &Binding,
    owner: &DirectOwner,
    business: &mut B,
    request_id: &str,
) -> Result<(DirectReceipt, String)> {
    if coordinator.tenant_id() != binding.tenant
        || !business.authorize_history(binding)
        || !business.authorize_direct(binding, owner)
    {
        return Err(Error::NotFound);
    }
    coordinator.direct_request(&binding.channel, &binding.agent, owner, request_id)
}
pub fn direct_status<B: ChannelBusiness>(
    coordinator: &Coordinator,
    binding: &Binding,
    owner: &DirectOwner,
    business: &mut B,
    run: &str,
) -> Result<String> {
    if coordinator.tenant_id() != binding.tenant
        || !business.authorize_history(binding)
        || !business.authorize_direct(binding, owner)
        || coordinator.direct_owner(run)?.as_ref() != Some(owner)
    {
        return Err(Error::NotFound);
    }
    let scope = coordinator.run_scope(run)?;
    if scope.channel != binding.channel || scope.agent != binding.agent {
        return Err(Error::NotFound);
    }
    coordinator.status(run)
}
/// Run only an explicitly selected model already constructed from trusted config.
/// No model is constructed from a request, webhook, or model-provided argument.
pub fn run<M: ModelPort, B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    run: &str,
    binding: &Binding,
    model: &mut M,
    business: &mut B,
) -> Result<String> {
    let scope = coordinator.run_scope(run)?;
    if scope.tenant != binding.tenant
        || scope.channel != binding.channel
        || scope.principal != binding.principal
        || scope.member_instance != binding.member_instance
        || model_pin(binding).as_deref() != Some(scope.model_ref.as_str())
        || scope.agent != binding.agent
    {
        return Err(Error::Conflict);
    }
    let direct_owner = coordinator.direct_owner(run)?;
    let guest_origin: Option<GuestEventOrigin> = coordinator.guest_event_source(run, &binding.agent)?
        .map(|value| serde_json::from_value(value).map_err(|_| Error::Conflict)).transpose()?;
    if let Some(origin) = &guest_origin {
        if origin.channel != binding.channel { return Err(Error::NotFound); }
        match business.authorize_guest_source(binding, origin) {
            GuestAuthorization::Allowed => {}, GuestAuthorization::Denied => { coordinator.cancel(run)?; return Err(Error::NotFound); },
            GuestAuthorization::Unavailable => return Err(Error::Conflict),
        }
    }
    if direct_owner
        .as_ref()
        .is_some_and(|owner| !business.authorize_direct(binding, owner))
    {
        return Err(Error::NotFound);
    }
    let direct_consent = coordinator.direct_consent(run)?;
    let channel_main_source = coordinator.channel_main_source(run, &binding.agent)?;
    let lease = coordinator.acquire(run)?;
    if lease.channel != binding.channel {
        coordinator.recover(&lease.channel)?;
        return Err(Error::Conflict);
    }
    let result = (|| {
        let mut port = AuthorizedPort {
            binding,
            business,
            direct_owner: direct_owner.as_ref(),
            direct_consent: direct_consent.as_ref(),
            direct_created_threads: Vec::new(),
            channel_main_source: channel_main_source.as_deref(),
            guest_source: guest_origin.is_some(),
        };
        let mut auto_compaction_attempted = false;
        loop {
            if !port.business.authorize_history(binding)
                || direct_owner
                    .as_ref()
                    .is_some_and(|owner| !port.business.authorize_direct(binding, owner))
            {
                coordinator.cancel(run)?;
                return Err(Error::NotFound);
            }
            if let Some(origin) = &guest_origin {
                match port.business.authorize_guest_source(binding, origin) {
                    GuestAuthorization::Allowed => {}, GuestAuthorization::Denied => { coordinator.cancel(run)?; return Err(Error::NotFound); },
                    GuestAuthorization::Unavailable => { coordinator.recover(&lease.channel)?; return Err(Error::Conflict); },
                }
            }
            // A transient authority outage can release the fence with model-created
            // tools still pending. Resume those tools before asking for another turn.
            loop {
                if let Some(origin) = &guest_origin {
                    match port.business.authorize_guest_source(binding, origin) {
                        GuestAuthorization::Allowed => {},
                        GuestAuthorization::Denied => { coordinator.cancel(run)?; return Err(Error::NotFound); },
                        GuestAuthorization::Unavailable => { coordinator.recover(&lease.channel)?; return Err(Error::Conflict); },
                    }
                }
                if direct_owner.is_some() {
                    port.direct_created_threads = coordinator.direct_created_threads(run, &binding.channel)?;
                }
                if !coordinator.execute_next(&lease, &mut port)? { break; }
                if coordinator.status(run)? != "running" { return coordinator.status(run); }
            }
            struct AuthorizedSummary<'a, M, B> {
                model: &'a mut M,
                business: &'a mut B,
                binding: &'a Binding,
                scope: &'a Scope,
                run: &'a str,
                owner: Option<&'a DirectOwner>,
                guest: Option<&'a GuestEventOrigin>,
            }
            impl<M: ModelPort, B: ChannelBusiness> crate::superagent::compact::Summarizer for AuthorizedSummary<'_, M, B> {
                fn summarize(&mut self, history: &[String]) -> std::result::Result<String, String> {
                    self.model.set_run(self.run)?;
                    let summary = self.model.summarize(self.scope, history)?;
                    if !self.business.authorize_history(self.binding)
                        || self.owner.is_some_and(|owner| !self.business.authorize_direct(self.binding, owner))
                        || self.guest.is_some_and(|guest| self.business.authorize_guest_source(self.binding, guest) != GuestAuthorization::Allowed) {
                        return Err("authorization changed".into());
                    }
                    Ok(summary)
                }
            }
            let usage = coordinator.context_usage_for_run(run)?;
            // Direct conversations belong to the human caller, which can differ
            // from the configured worker owner. Shared/background work uses owner.
            let preference_owner = direct_owner.as_ref().map(|owner| owner.principal.as_str())
                .unwrap_or(&binding.principal);
            let threshold = coordinator.context_compression_percent(preference_owner)?;
            let high_context = usage.as_ref().is_some_and(|value| {
                let Some(source_run) = value.get("runId").and_then(|v| v.as_str()) else { return false };
                let matching_history = if source_run == run {
                    true
                } else if direct_owner.is_some() {
                    coordinator.run_scope(source_run).ok().is_some_and(|source| {
                        source.channel == scope.channel && source.agent == scope.agent && source.model_ref == scope.model_ref
                    }) && coordinator.direct_owner(source_run).ok().flatten().as_ref() == direct_owner.as_ref()
                } else { false };
                matching_history && context_needs_compaction(value, threshold)
            });
            let mut summarizer = AuthorizedSummary {
                model: &mut *model,
                business: &mut *port.business,
                binding,
                scope: &scope,
                run,
                owner: direct_owner.as_ref(),
                guest: guest_origin.as_ref(),
            };
            let mut attempted_compaction = coordinator.compact_requested(&lease, &mut summarizer)?;
            if !attempted_compaction && !auto_compaction_attempted && high_context {
                auto_compaction_attempted = true;
                attempted_compaction = coordinator.compact_automatic(&lease, &mut summarizer).unwrap_or(true);
            }
            if attempted_compaction {
                // The summarizer's usage describes its own prompt, not the active
                // conversation. The following model turn publishes fresh usage.
                model.take_usage();
                if !port.business.authorize_history(binding)
                    || direct_owner.as_ref().is_some_and(|owner| !port.business.authorize_direct(binding, owner)) {
                    coordinator.cancel(run)?;
                    return Err(Error::NotFound);
                }
                if let Some(origin) = &guest_origin {
                    match port.business.authorize_guest_source(binding, origin) {
                        GuestAuthorization::Allowed => {},
                        GuestAuthorization::Denied => { coordinator.cancel(run)?; return Err(Error::NotFound); },
                        GuestAuthorization::Unavailable => { coordinator.recover(&lease.channel)?; return Err(Error::Conflict); },
                    }
                }
            }
            coordinator.run_turn(&lease, model)?;
            if coordinator.status(run)? != "running" {
                break;
            }
            loop {
                if let Some(origin) = &guest_origin {
                    match port.business.authorize_guest_source(binding, origin) {
                        GuestAuthorization::Allowed => {}, GuestAuthorization::Denied => { coordinator.cancel(run)?; return Err(Error::NotFound); },
                        GuestAuthorization::Unavailable => { coordinator.recover(&lease.channel)?; return Err(Error::Conflict); },
                    }
                }
                if direct_owner.is_some() {
                    port.direct_created_threads =
                        coordinator.direct_created_threads(run, &binding.channel)?;
                }
                if !coordinator.execute_next(&lease, &mut port)? {
                    break;
                }
                if coordinator.status(run)? != "running" {
                    return coordinator.status(run);
                }
            }
        }
        coordinator.status(run)
    })();
    if result.is_err() { coordinator.fail_lease(&lease)?; }
    result
}

/// Bridges a verified delivery into the coordinator's transactional wake ledger.
/// The composition boundary must authorize the binding against live membership
/// before constructing this sink.
pub struct CoordinatorInbox<'a> {
    pub coordinator: &'a mut Coordinator,
    pub binding: &'a Binding,
}
impl crate::integrations::DurableInbox for CoordinatorInbox<'_> {
    fn record(
        &mut self,
        subscription: &crate::integrations::Subscription,
        delivery_id: &str,
        digest: &[u8; 32],
        event: &str,
        body: &[u8],
    ) -> std::result::Result<crate::integrations::Outcome, crate::integrations::Rejection> {
        use crate::integrations::{Outcome, Rejection};
        let b = self.binding;
        if self.coordinator.tenant_id() != b.tenant
            || subscription.tenant != b.tenant
            || subscription.channel != b.channel
            || subscription.principal != b.principal
            || b.member_instance.is_empty()
            || model_pin(b).is_none()
        {
            return Err(Rejection::Forbidden);
        }
        let body = std::str::from_utf8(body).map_err(|_| Rejection::Invalid)?;
        if body.len() > crate::superagent::MAX_DELIVERY_BODY_BYTES {
            return Err(Rejection::Invalid);
        }
        let (_, duplicate) = self
            .coordinator
            .enqueue_delivery(
                &b.channel,
                &b.agent,
                &b.principal,
                &b.member_instance,
                &subscription.id,
                delivery_id,
                &hex::encode(digest),
                event,
                body,
                b.max_steps,
                b.max_tools,
                b.budget_ms,
                &model_pin(b).ok_or(Rejection::Invalid)?,
            )
            .map_err(|e| match e {
                Error::Conflict => Rejection::Conflict,
                Error::InvalidPath => Rejection::Invalid,
                _ => Rejection::Unavailable,
            })?;
        Ok(if duplicate {
            Outcome::Duplicate
        } else {
            Outcome::Accepted
        })
    }
}

/// Concrete adapter for the shared tenant chat/task store. Each call resolves
/// the Agent credential anew, checks the pinned owner membership and capability,
/// and then invokes a channel-scoped store transaction.
pub trait GuestSourceAuthorizer {
    fn authorize(&self, binding: &Binding, origin: &GuestEventOrigin) -> GuestAuthorization;
}
pub struct SharedChannelBusiness<'a, A> {
    pub store: &'a crate::collaboration::CollaborationStore,
    pub registry: &'a crate::agents::Registry,
    pub authority: &'a A,
    pub agent_token: &'a str,
    pub guest_authorizer: Option<&'a dyn GuestSourceAuthorizer>,
}
impl<A: crate::agents::Authority> SharedChannelBusiness<'_, A> {
    fn actor(
        &self,
        binding: &Binding,
        capability: &str,
    ) -> std::result::Result<crate::collaboration::ChatActor, ()> {
        use crate::collaboration::{ChatActor, ChatActorKind};
        if self.registry.tenant_id() != binding.tenant || self.store.tenant_id() != binding.tenant {
            return Err(());
        }
        let agent = self
            .registry
            .resolve(self.authority, self.agent_token)
            .map_err(|_| ())?;
        if agent.id != binding.agent
            || agent.owner != binding.principal
            || agent.membership != binding.member_instance
            || !agent.capabilities.iter().any(|c| c == capability)
        {
            return Err(());
        }
        Ok(ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: agent.id,
            owner_principal_id: agent.owner,
            membership_instance: agent.membership,
            session_ref: agent.session_ref,
        })
    }
}
impl<A: crate::agents::Authority> ChannelBusiness for SharedChannelBusiness<'_, A> {
    fn authorize_guest_source(&mut self, b: &Binding, origin: &GuestEventOrigin) -> GuestAuthorization {
        self.guest_authorizer.map_or(GuestAuthorization::Unavailable, |authorizer| authorizer.authorize(b, origin))
    }
    fn authorize_history(&mut self, b: &Binding) -> bool {
        self.actor(b, "channel.read")
            .ok()
            .is_some_and(|actor| self.store.threads(&actor, &b.channel).is_ok())
    }
    fn authorize_direct(&mut self, b: &Binding, owner: &DirectOwner) -> bool {
        use crate::collaboration::{ChatActor, ChatActorKind};
        if !self
            .authority
            .membership_current(&b.tenant, &owner.principal, &owner.member_instance)
        {
            return false;
        }
        let user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: owner.principal.clone(),
            owner_principal_id: owner.principal.clone(),
            membership_instance: owner.member_instance.clone(),
            session_ref: None,
        };
        self.store.threads(&user, &b.channel).is_ok()
    }
    fn authorize_direct_thread(&mut self, b: &Binding, owner: &DirectOwner, thread: &str) -> bool {
        use crate::collaboration::{ChatActor, ChatActorKind};
        if !self
            .authority
            .membership_current(&b.tenant, &owner.principal, &owner.member_instance)
        {
            return false;
        }
        let user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: owner.principal.clone(),
            owner_principal_id: owner.principal.clone(),
            membership_instance: owner.member_instance.clone(),
            session_ref: None,
        };
        self.store.messages(&user, &b.channel, thread).is_ok()
    }
    fn request_human_input(
        &mut self,
        b: &Binding,
        operation: &str,
        intent: &Value,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "review.request")?;
        let thread = intent["threadId"].as_str().ok_or(())?;
        let spec: crate::human_requests::Spec =
            serde_json::from_value(intent["spec"].clone()).map_err(|_| ())?;
        let source = human_source(intent).ok_or(())?;
        let request = self
            .store
            .create_human_request(&actor, &b.channel, thread, operation, &spec, &source)
            .map_err(|_| ())?;
        Ok(json!({"requestId":request.id}))
    }
    fn human_input_lookup(
        &mut self,
        b: &Binding,
        operation: &str,
        intent: &Value,
    ) -> std::result::Result<Option<Value>, ()> {
        let actor = self.actor(b, "review.request")?;
        let source = human_source(intent).ok_or(())?;
        let request = self
            .store
            .human_request_by_key(&actor, &b.channel, operation, &source)
            .map_err(|_| ())?;
        match request {
            Some(request) => {
                let expected: crate::human_requests::Spec =
                    serde_json::from_value(intent["spec"].clone()).map_err(|_| ())?;
                if request.thread_id != intent["threadId"].as_str().ok_or(())?
                    || request.spec != expected
                {
                    return Err(());
                }
                Ok(Some(json!({"requestId":request.id})))
            }
            None => Ok(None),
        }
    }
    fn human_input_decision(
        &mut self,
        b: &Binding,
        intent: &Value,
        request_id: &str,
    ) -> std::result::Result<Option<Value>, ()> {
        let actor = self.actor(b, "review.request")?;
        let source = human_source(intent).ok_or(())?;
        let request = self
            .store
            .human_request(&actor, &b.channel, request_id)
            .map_err(|_| ())?;
        let expected: crate::human_requests::Spec =
            serde_json::from_value(intent["spec"].clone()).map_err(|_| ())?;
        if request.thread_id != intent["threadId"].as_str().ok_or(())?
            || request.spec != expected
            || request.source_kind != source.kind
            || request.source_id != source.id
            || request.source_revision != source.revision
            || request.source_hash != source.hash
        {
            return Err(());
        }
        let decision = self
            .store
            .human_source_decision(&actor, &b.channel, request_id, &source)
            .map_err(|_| ())?;
        let Some(decision) = decision else {
            return Ok(None);
        };
        let (principal, membership) = self
            .store
            .human_decision_responder(&actor, &b.channel, request_id, &source)
            .map_err(|_| ())?
            .ok_or(())?;
        if !self
            .authority
            .membership_current(&b.tenant, &principal, &membership)
            || decision.revision != 1
        {
            return Err(());
        }
        Ok(Some(
            json!({"decisionId":decision.id,"requestId":decision.request_id,"revision":decision.revision,"decidedAt":decision.decided_at,"answer":decision.answer,"responderId":principal}),
        ))
    }
    fn human_input_ack(
        &mut self,
        b: &Binding,
        intent: &Value,
        request_id: &str,
        decision_id: &str,
    ) -> std::result::Result<(), ()> {
        let actor = self.actor(b, "review.request")?;
        let source = human_source(intent).ok_or(())?;
        self.store
            .human_source_ack(&actor, &b.channel, request_id, &source, decision_id)
            .map_err(|_| ())
    }
    fn review_decision(
        &mut self,
        b: &Binding,
        thread: &str,
        revision: i64,
        digest: &str,
    ) -> std::result::Result<Option<Value>, ()> {
        let actor = self.actor(b, "review.request")?;
        match self
            .store
            .review_record(&actor, &b.channel, thread, revision, digest)
        {
            Ok(review) => Ok(Some(
                json!({"reviewId":review.id,"threadId":review.thread_id,"reviewedRevision":review.revision,"resultDigest":review.result_digest,"reviewerId":review.actor_id,"approved":review.approved}),
            )),
            Err(Error::NotFound | Error::Conflict) => Ok(None),
            Err(_) => Err(()),
        }
    }
    fn create_thread(
        &mut self,
        b: &Binding,
        operation: &str,
        title: &str,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.post")?;
        let thread = self
            .store
            .create_thread(&actor, operation, &b.channel, title)
            .map_err(|_| ())?;
        // Test-feature-only barrier: the real canonical effect has committed, while
        // the durable coordinator still holds its unknown result. No production build uses this.
        #[cfg(feature = "superagent-test")]
        if let Some(path) = std::env::var_os("PHAROS_TEST_WEBHOOK_EFFECT_BARRIER") {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            let mut marker = std::fs::OpenOptions::new().write(true).create_new(true)
                .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_| ())?;
            marker.write_all(b"committed\n").map_err(|_| ())?;
            marker.sync_all().map_err(|_| ())?;
            std::thread::sleep(std::time::Duration::from_secs(45));
        }
        Ok(json!({"threadId":thread.thread_id,"channelId":thread.channel_id}))
    }
    fn read_thread(&mut self, b: &Binding, thread: &str) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.read")?;
        let messages = self
            .store
            .messages(&actor, &b.channel, thread)
            .map_err(|_| ())?;
        let entries: Vec<_>=messages.into_iter().map(|m|json!({"message":m.message,"authorId":m.author.actor_id,"ownerPrincipalId":m.author.owner_principal_id,"sessionRef":m.author.session_ref})).collect();
        // Listing tasks is authorized for this channel and distinguishes a missing
        // task from a failed read. Never turn a storage or authorization error
        // into an apparently empty thread.
        let task = self.store.tasks(&actor, &b.channel).map_err(|_| ())?
            .into_iter().find(|task| task.thread_id == thread)
            .map(|task| json!({
                "state": task.state,
                "revision": task.revision,
                "objective": task.objective,
                "reviewPolicy": task.review_policy,
                "resultDigest": task.result_digest(),
                "result": task.result,
            }));
        Ok(json!({"messages":entries,"task":task}))
    }
    fn read_channel_message(&mut self, b: &Binding, id: &str) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.read")?;
        let message = self
            .store
            .channel_message(&actor, &b.channel, id)
            .map_err(|_| ())?;
        Ok(channel_message_context(message))
    }
    fn list_channel_members(&mut self, b: &Binding) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.read")?;
        let rows = self.store.members(&actor, &b.channel).map_err(|_| ())?;
        let mut members = Vec::new();
        for m in rows {
            // An agent row is only a live address when the registry still knows
            // that agent for this owner and membership instance; the raw store
            // also carries members left behind by earlier runs.
            if m.kind == pharos_chat::ChatActorKind::Agent {
                match self.registry.candidate_by_id(&m.actor_id) {
                    Ok(agent)
                        if agent.owner == m.owner_principal_id
                            && agent.membership == m.membership_instance => {}
                    _ => continue,
                }
            }
            members.push(json!({
                "actorId": m.actor_id,
                "kind": match m.kind { pharos_chat::ChatActorKind::User => "human", pharos_chat::ChatActorKind::Agent => "agent" },
                "role": m.role,
                "sessionRef": m.session_ref,
            }));
        }
        Ok(json!({"channelId": b.channel, "members": members}))
    }
    fn list_threads(&mut self, b: &Binding) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.read")?;
        let rows = self.store.threads(&actor, &b.channel).map_err(|_| ())?;
        let threads: Vec<_> = rows
            .into_iter()
            .map(|t| json!({"threadId": t.thread_id, "title": t.title, "status": t.status}))
            .collect();
        Ok(json!({"channelId": b.channel, "threads": threads}))
    }
    fn list_channel_messages(&mut self, b: &Binding) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.read")?;
        let rows = self.store.channel_page(&actor, &b.channel, None, None, 21).map_err(|_| ())?;
        let mut truncated = rows.len() > 20;
        let mut messages = Vec::new();
        let mut bytes = 0;
        for row in rows.into_iter().rev().take(20) {
            let value = channel_message_context(row);
            let size = serde_json::to_vec(&value).map_err(|_| ())?.len();
            if bytes + size > 32768 { truncated = true; break; }
            bytes += size;
            messages.push(value);
        }
        messages.reverse();
        Ok(json!({"messages":messages,"truncated":truncated}))
    }
    fn reply_channel_message(
        &mut self,
        b: &Binding,
        operation: &str,
        source: &str,
        body: &str,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.post")?;
        let message = self
            .store
            .reply_channel_message(&actor, operation, &b.channel, source, body)
            .map_err(|_| ())?;
        Ok(json!({"id":message.message.id,"replyToMessageId":source}))
    }
    fn list_execution_targets(&mut self, b: &Binding) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "task.dispatch")?;
        let targets = self.store.execution_targets(&actor, &b.channel).map_err(|_| ())?;
        Ok(json!({"targets":targets.into_iter().map(|g| json!({"nodeId":g.node_id,"grantId":g.id,"grantRevision":g.revision,"allowedOperations":g.allowed_operations})).collect::<Vec<_>>()}))
    }
    fn create_task(
        &mut self,
        b: &Binding,
        operation: &str,
        thread: &str,
        objective: &str,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "task.create")?;
        let task = self
            .store
            .create_task(&actor, operation, &b.channel, thread, objective, "required")
            .map_err(|_| ())?;
        Ok(json!({"threadId":task.thread_id,"revision":task.revision,"state":task.state}))
    }
    fn create_task_outcome(&mut self, b: &Binding, operation: &str, thread: &str, objective: &str) -> BusinessOutcome {
        let Ok(actor) = self.actor(b, "task.create") else { return BusinessOutcome::Rejected };
        match self.store.create_task_classified(&actor, operation, &b.channel, thread, objective, "required") {
            Ok(task) => BusinessOutcome::Complete(json!({"threadId":task.thread_id,"revision":task.revision,"state":task.state})),
            Err(pharos_chat::TaskCreateError::Rejected(_)) => BusinessOutcome::Rejected,
            Err(pharos_chat::TaskCreateError::Unknown(_)) => BusinessOutcome::Unknown,
        }
    }
    fn dispatch_task(
        &mut self,
        b: &Binding,
        operation: &str,
        thread: &str,
        node: &str,
        grant: &str,
        revision: i64,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "task.dispatch")?;
        let id = self
            .store
            .dispatch(&actor, operation, &b.channel, thread, node, grant, revision)
            .map_err(|_| ())?;
        Ok(json!({"operationId":id}))
    }
    fn dispatch_task_outcome(&mut self, b: &Binding, operation: &str, thread: &str, node: &str, grant: &str, revision: i64) -> BusinessOutcome {
        let Ok(actor) = self.actor(b, "task.dispatch") else { return BusinessOutcome::Rejected };
        match self.store.dispatch_classified(&actor, operation, &b.channel, thread, node, grant, revision) {
            Ok(id) => BusinessOutcome::Complete(json!({"operationId":id})),
            Err(pharos_chat::TaskDispatchError::Rejected(_)) => BusinessOutcome::Rejected,
            Err(pharos_chat::TaskDispatchError::Unknown(_)) => BusinessOutcome::Unknown,
        }
    }
    fn dispatch_receipt(&mut self, b: &Binding, operation: &str, thread: &str, node: &str, grant: &str, revision: i64) -> std::result::Result<Option<String>, ()> {
        let actor = self.actor(b, "task.dispatch")?;
        self.store.dispatch_receipt(&actor, operation, &b.channel, thread, node, grant, revision).map_err(|_| ())
    }
    fn operate_desktop(
        &mut self,
        b: &Binding,
        operation: &str,
        node: &str,
        grant: &str,
        request: pharos_protocol::node_stream::NodeDesktopControlRequest,
    ) -> ToolOutcome {
        let authorized = self.actor(b, "task.dispatch").and_then(|actor| {
            let targets = self.store.execution_targets(&actor, &b.channel).map_err(|_| ())?;
            targets.into_iter().find(|g| g.node_id == node && g.id == grant
                && g.allowed_operations.iter().any(|op| op == "desktop.control")).ok_or(())
        });
        let Ok(grant) = authorized else {
            return tool_rejection("desktop grant denied");
        };
        match self.authority.desktop_control(&b.tenant, node, &grant.owner_principal, &grant.member_key, operation, request) {
            Ok(result) => ToolOutcome::Complete(json!({"ok": true, "result": result}).to_string()),
            Err(crate::agents::DesktopControlError::Rejected(_)) => tool_rejection("desktop operation rejected"),
            Err(crate::agents::DesktopControlError::Unavailable) => tool_rejection("desktop operation unavailable"),
            Err(crate::agents::DesktopControlError::Unknown) => ToolOutcome::Unknown,
        }
    }
    fn publish_message(
        &mut self,
        b: &Binding,
        operation: &str,
        thread: &str,
        body: &str,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "channel.post")?;
        let message = self
            .store
            .post_message(&actor, operation, &b.channel, thread, body)
            .map_err(|_| ())?;
        Ok(json!({"id":message.id}))
    }
    fn request_human_review(
        &mut self,
        b: &Binding,
        _: &str,
        thread: &str,
    ) -> std::result::Result<Value, ()> {
        let actor = self.actor(b, "review.request")?;
        let task = self
            .store
            .task(&actor, &b.channel, thread)
            .map_err(|_| ())?;
        if task.state != "awaiting_review" {
            return Err(());
        }
        let digest = task.result_digest().ok_or(())?;
        Ok(
            json!({"threadId":thread,"revision":task.revision,"resultDigest":digest,"state":"awaiting_review"}),
        )
    }
    fn request_human_review_outcome(&mut self, b: &Binding, _: &str, thread: &str) -> BusinessOutcome {
        let Ok(actor) = self.actor(b, "review.request") else { return BusinessOutcome::Rejected };
        let Ok(task) = self.store.task(&actor, &b.channel, thread) else { return BusinessOutcome::Unknown };
        if task.state != "awaiting_review" { return BusinessOutcome::Rejected; }
        let Some(digest) = task.result_digest() else { return BusinessOutcome::Rejected };
        BusinessOutcome::Complete(json!({"threadId":thread,"revision":task.revision,"resultDigest":digest,"state":"awaiting_review"}))
    }
}

/// Record a scheduler setup failure on queued work without altering its pins.
pub fn block_ready_for_binding(coordinator: &mut Coordinator, binding: &Binding, limit: usize) -> Result<()> {
    if coordinator.tenant_id() != binding.tenant { return Err(Error::NotFound); }
    let scope = Scope { tenant: binding.tenant.clone(), channel: binding.channel.clone(), principal: binding.principal.clone(), member_instance: binding.member_instance.clone(), agent: binding.agent.clone(), model_ref: model_pin(binding).ok_or(Error::Conflict)? };
    for id in coordinator.ready_runs(&binding.channel, limit)? {
        if coordinator.run_scope(&id)? != scope { coordinator.mark_blocked(&id, true)?; }
    }
    for id in coordinator.ready_for_scope(&scope, limit)? { coordinator.mark_blocked(&id, false)?; }
    Ok(())
}

/// One scheduler pass for a single operator-configured binding. Each run is
/// individually scope-checked and claimed under the coordinator's channel
/// fence; expired, revoked, or mismatched work fails closed.
pub fn run_ready<M: ModelPort, B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    binding: &Binding,
    model: &mut M,
    business: &mut B,
    limit: usize,
) -> Result<Vec<(String, String)>> {
    if coordinator.tenant_id() != binding.tenant {
        return Err(Error::NotFound);
    }
    let scope = Scope {
        tenant: binding.tenant.clone(),
        channel: binding.channel.clone(),
        principal: binding.principal.clone(),
        member_instance: binding.member_instance.clone(),
        agent: binding.agent.clone(),
        model_ref: model_pin(binding).ok_or(Error::Conflict)?,
    };
    let mut completed = Vec::new();
    coordinator.expire_blocked(&binding.channel, limit)?;
    for run_id in coordinator.ready_runs(&binding.channel, limit)? {
        if coordinator.run_scope(&run_id)? != scope {
            coordinator.mark_blocked(&run_id, true)?;
            completed.push((run_id, "blocked".into()));
        }
    }
    let ready = coordinator.ready_for_scope(&scope, limit)?;
    for run_id in ready {
        if coordinator.expire_if_due(&run_id)? {
            completed.push((run_id, "expired".into()));
            continue;
        }
        // A stale binding or failed run must not starve later ready work.
        // Preserve its ledger for operator inspection; never alter its pin.
        let status = match run(coordinator, &run_id, binding, model, business) {
            Ok(status) => status,
            Err(_) => {
                coordinator.mark_blocked(&run_id, false)?;
                coordinator.status(&run_id)?
            }
        };
        completed.push((run_id, status));
    }
    Ok(completed)
}

#[derive(Debug, Clone)]
pub struct ChannelEvent {
    pub id: String,
    pub channel: String,
    pub kind: String,
    pub entity: String,
}
/// A source must return stable, durable event IDs and only acknowledge the
/// individual event after the Coordinator commit succeeds. Redelivery is safe.
pub trait ChannelEventSource {
    fn guest_origin(&mut self, _channel: &str, _event_id: &str) -> Result<GuestOriginLookup> {
        Ok(GuestOriginLookup::Unavailable)
    }
    fn pending(&mut self, channel: &str, consumer: &str, limit: usize)
        -> Result<Vec<ChannelEvent>>;
    fn acknowledge(&mut self, channel: &str, consumer: &str, event_id: &str) -> Result<()>;
}
/// Transfer shared-store events into durable Coordinator wakes without reaching
/// into the chat database. A crash between commit and ack replays the same ID.
pub fn consume_channel_events<B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    binding: &Binding,
    business: &mut B,
    source: &mut impl ChannelEventSource,
    limit: usize,
) -> Result<usize> {
    if coordinator.tenant_id() != binding.tenant
        || !(1..=100).contains(&limit)
        || !business.authorize_history(binding)
    {
        return Err(Error::NotFound);
    }
    let events = source.pending(&binding.channel, &binding.agent, limit)?;
    if events.len() > limit {
        return Err(Error::Conflict);
    }
    let mut count = 0;
    for event in events {
        if event.channel != binding.channel
            || event.id.is_empty()
            || event.id.len() > 128
            || event.entity.len() > 512
        {
            return Err(Error::Conflict);
        }
        let supported = matches!(
            event.kind.as_str(),
            "message_posted"
                | "channel_message_posted"
                | "task_created"
                | "task_queued"
                | "task_state"
                | "task_uncertain"
                | "task_cancel_requested"
                | "task_reviewed"
                | "manual_wake"
        );
        if event.kind == "human_request_decided" {
            reconcile_human_inputs(coordinator, binding, business)?;
            source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
            continue;
        }
        if matches!(event.kind.as_str(), "guest_channel_message_posted" | "guest_message_posted") {
            let origin = match source.guest_origin(&binding.channel, &event.id)? {
                GuestOriginLookup::Found(origin) => origin,
                GuestOriginLookup::Unavailable => return Err(Error::Conflict),
                GuestOriginLookup::InvalidSource => {
                    let body = json!({"kind":event.kind,"entity":event.entity,"invalidSource":true}).to_string();
                    coordinator.record_guest_denial(&binding.channel, &binding.agent, &event.id, &body)?;
                    source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
                    continue;
                }
            };
            if origin.sequence <= 0 || origin.sequence.to_string() != event.id
                || origin.channel != event.channel || origin.kind != event.kind || origin.entity != event.entity
                || !matches!(origin.subject_kind.as_str(), "human" | "agent")
                || origin.grant_id.is_empty() || origin.grant_epoch <= 0 { return Err(Error::NotFound); }
            match business.authorize_guest_source(binding, &origin) {
                GuestAuthorization::Allowed => {},
                GuestAuthorization::Denied => {
                    coordinator.record_guest_denial(&binding.channel, &binding.agent, &event.id, &serde_json::to_string(&origin).map_err(|_| Error::Conflict)?)?;
                    source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
                    continue;
                },
                GuestAuthorization::Unavailable => return Err(Error::Conflict),
            }
            let thread = if event.kind == "guest_channel_message_posted" { None } else {
                let (thread, message) = event.entity.split_once(':').ok_or(Error::Conflict)?;
                if thread.is_empty() || message.is_empty() || message.contains(':') { return Err(Error::Conflict); }
                Some(thread)
            };
            let summary = json!({"source":"guest", "origin":origin, "kind":event.kind,
                "entity":event.entity, "threadId":thread}).to_string();
            enqueue(coordinator, binding, &format!("channel-event:{}:{}", binding.agent, event.id), &summary)?;
            count += 1;
            source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
            continue;
        }
        if event.kind == "task_reviewed" && reconcile_reviews(coordinator, binding, business)? > 0 {
            source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
            continue;
        }
        if supported {
            let summary = if event.kind == "channel_message_posted" {
                if event.entity.is_empty() {
                    return Err(Error::Conflict);
                }
                json!({"source":"channel","conversation":"channel","kind":event.kind,"entity":event.entity,"messageId":event.entity,"threadId":null}).to_string()
            } else {
                let thread_id = event
                    .entity
                    .split_once(':')
                    .map(|(thread, _)| thread)
                    .filter(|s| !s.is_empty());
                json!({"source":"channel","kind":event.kind,"entity":event.entity,"threadId":thread_id}).to_string()
            };
            enqueue(
                coordinator,
                binding,
                &format!("channel-event:{}:{}", binding.agent, event.id),
                &summary,
            )?;
            count += 1;
        }
        source.acknowledge(&binding.channel, &binding.agent, &event.id)?;
    }
    Ok(count)
}

/// Reconcile durable human answers without creating a second decision ledger.
/// A completed coordinator receipt is persisted before the shared-store ACK.
pub fn reconcile_human_inputs<B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    binding: &Binding,
    business: &mut B,
) -> Result<usize> {
    if coordinator.tenant_id() != binding.tenant || !business.authorize_history(binding) {
        return Err(Error::NotFound);
    }
    let scope = Scope {
        tenant: binding.tenant.clone(),
        channel: binding.channel.clone(),
        principal: binding.principal.clone(),
        member_instance: binding.member_instance.clone(),
        agent: binding.agent.clone(),
        model_ref: model_pin(binding).ok_or(Error::Conflict)?,
    };
    let policy = crate::superagent::human_input::Policy {
        allow_members: binding.human_input_allow_members,
        max_wait_seconds: binding.human_input_max_wait_seconds,
    };
    let records = coordinator.human_input_records(&scope)?;
    if records.is_empty() {
        coordinator.advance_human_cursor(&scope, 0)?;
        return Ok(0);
    }
    let mut changed = 0;
    let mut failed = false;
    for record in records {
        let outcome = (|| -> Result<bool> {
            let value: Value = match serde_json::from_str(&record.receipt) {
                Ok(v) => v,
                Err(_) if record.state == "complete" => return Ok(false),
                Err(_) => return Err(Error::Conflict),
            };
            if record.state == "complete" && value["ackPending"] != true {
                return Ok(false);
            }
            let intent = if record.state == "unknown" {
                &value
            } else {
                &value["intent"]
            };
            if intent["remainingMs"]
                .as_i64()
                .is_none_or(|n| n <= 0 || n > binding.budget_ms)
            {
                return Err(Error::Conflict);
            }
            if !crate::superagent::human_input::verify(
                &scope,
                &record.run,
                &record.operation,
                &record.call,
                policy,
                intent,
            ) {
                return Err(Error::Conflict);
            }
            if record.state == "unknown" {
                if record.status == "running" {
                    coordinator.expire_if_due(&record.run)?;
                    return Ok(false);
                }
                if !matches!(record.status.as_str(), "unknown" | "expired_unknown") {
                    return Ok(false);
                }
                if let Some(found) = business
                    .human_input_lookup(binding, &record.operation, intent)
                    .map_err(|_| Error::Conflict)?
                {
                    let id = found["requestId"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(Error::Conflict)?;
                    let expires = intent["spec"]["expiresAt"]
                        .as_i64()
                        .and_then(|n| n.checked_mul(1000))
                        .ok_or(Error::Conflict)?;
                    let waiting = json!({"intent":intent,"requestId":id}).to_string();
                    coordinator.human_restore_waiting(&record, &waiting, expires)?;
                    return Ok(true);
                }
                return Ok(false); // Cannot prove a previously sent create will never commit.
            }
            let request_id = value["requestId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Error::Conflict)?;
            if record.state == "complete" {
                let decision_id = value["decision"]["decisionId"]
                    .as_str()
                    .ok_or(Error::Conflict)?;
                let live = business
                    .human_input_decision(binding, intent, request_id)
                    .map_err(|_| Error::Conflict)?
                    .ok_or(Error::Conflict)?;
                if live["decisionId"].as_str() != Some(decision_id) || live != value["decision"] {
                    return Err(Error::Conflict);
                }
                business
                    .human_input_ack(binding, intent, request_id, decision_id)
                    .map_err(|_| Error::Conflict)?;
                let mut updated = value.clone();
                updated["ackPending"] = json!(false);
                coordinator.human_acknowledged(&record, &updated.to_string())?;
                return Ok(true);
            }
            if record.state != "waiting"
                || !matches!(
                    record.status.as_str(),
                    "waiting" | "expired_unknown" | "expired"
                )
            {
                return Ok(false);
            }
            let now_ms = i64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| Error::Conflict)?
                    .as_millis(),
            )
            .map_err(|_| Error::Conflict)?;
            let expires = intent["spec"]["expiresAt"]
                .as_i64()
                .ok_or(Error::Conflict)?;
            let expires_ms = expires.checked_mul(1000).ok_or(Error::Conflict)?;
            match business
                .human_input_decision(binding, intent, request_id)
                .map_err(|_| Error::Conflict)?
            {
                Some(decision) => {
                    let decided = decision["decidedAt"].as_i64().ok_or(Error::Conflict)?;
                    if decided >= expires
                        || decision["requestId"].as_str() != Some(request_id)
                        || decision["decisionId"].as_str().is_none()
                    {
                        return Err(Error::Conflict);
                    }
                    let remaining = intent["remainingMs"].as_i64().ok_or(Error::Conflict)?;
                    let expired_approval =
                        intent["spec"]["kind"].as_str() == Some("approval") && now_ms >= expires_ms;
                    let receipt=json!({"intent":intent,"requestId":request_id,"decision":decision,"ackPending":true}).to_string();
                    coordinator.human_apply_decision(
                        &record,
                        &receipt,
                        remaining,
                        now_ms,
                        expired_approval,
                    )?;
                    Ok(true)
                }
                None if now_ms >= expires_ms && record.status != "expired" => {
                    coordinator.human_mark_expired(&record)?;
                    Ok(true)
                }
                None => Ok(false),
            }
        })();
        coordinator.advance_human_cursor(&scope, record.rowid)?;
        match outcome {
            Ok(true) => changed += 1,
            Ok(false) => {}
            Err(_) => failed = true,
        }
    }
    if failed {
        Err(Error::Conflict)
    } else {
        Ok(changed)
    }
}

/// Resolve an interrupted dispatch only from its exact authoritative idempotency receipt.
/// No receipt is merely inconclusive; this function never issues the dispatch again.
pub fn reconcile_dispatches<B: ChannelBusiness>(coordinator: &mut Coordinator, binding: &Binding, business: &mut B) -> Result<usize> {
    if !business.authorize_history(binding) { return Err(Error::NotFound); }
    let scope = Scope { tenant: binding.tenant.clone(), channel: binding.channel.clone(), principal: binding.principal.clone(), member_instance: binding.member_instance.clone(), agent: binding.agent.clone(), model_ref: model_pin(binding).ok_or(Error::Conflict)? };
    let mut count = 0;
    for (operation, run, arguments) in coordinator.unknown_dispatches(&scope)? {
        if coordinator.direct_owner(&run)?.as_ref().is_some_and(|owner| !business.authorize_direct(binding, owner)) { continue; }
        let Ok(value) = serde_json::from_str::<Value>(&arguments) else { continue; };
        if !exact_keys(&value, &["threadId", "nodeId", "grantId", "revision"]) { continue; }
        let Some((thread, node, grant, revision)) = arg(&value, "threadId", 256).zip(arg(&value, "nodeId", 256)).zip(arg(&value, "grantId", 256)).zip(value["revision"].as_i64().filter(|v| *v > 0)).map(|(((t,n),g),r)| (t,n,g,r)) else { continue; };
        if let Ok(Some(id)) = business.dispatch_receipt(binding, &operation, thread, node, grant, revision) {
            coordinator.reconcile(&operation, &json!({"ok":true,"result":{"operationId":id}}).to_string())?;
            count += 1;
        }
    }
    Ok(count)
}

/// Reconcile only exact revision/digest-matched authoritative human reviews.
/// The business port must recheck live actor authority and reject superseded
/// task versions; outbox events are hints, never approval evidence.
pub fn reconcile_reviews<B: ChannelBusiness>(
    coordinator: &mut Coordinator,
    binding: &Binding,
    business: &mut B,
) -> Result<usize> {
    if !business.authorize_history(binding) {
        return Err(Error::NotFound);
    }
    let scope = Scope {
        tenant: binding.tenant.clone(),
        channel: binding.channel.clone(),
        principal: binding.principal.clone(),
        member_instance: binding.member_instance.clone(),
        agent: binding.agent.clone(),
        model_ref: model_pin(binding).ok_or(Error::Conflict)?,
    };
    let pending = coordinator.waiting_reviews(&scope)?;
    let mut count = 0;
    for wait in pending {
        if let Some(decision) = business
            .review_decision(binding, &wait.thread, wait.revision, &wait.result_digest)
            .map_err(|_| Error::Conflict)?
        {
            coordinator.reconcile(&wait.operation, &decision.to_string())?;
            count += 1;
        }
    }
    Ok(count)
}

/// Channel event cursor bound to a verified Agent, independent for each Agent.
pub struct SharedEventSource<'a, A> {
    pub binding: &'a Binding,
    pub business: SharedChannelBusiness<'a, A>,
}
impl<A: crate::agents::Authority> ChannelEventSource for SharedEventSource<'_, A> {
    fn guest_origin(&mut self, channel: &str, event_id: &str) -> Result<GuestOriginLookup> {
        use pharos_chat::guest_event_source::{GuestEventEntity, GuestEventSubject, GuestEventSourceResult};
        if channel != self.binding.channel { return Err(Error::NotFound); }
        let sequence = event_id.parse::<i64>().ok().filter(|n| *n > 0).ok_or(Error::Conflict)?;
        self.business.actor(self.binding, "channel.read").map_err(|_| Error::NotFound)?;
        let source = match self.business.store.guest_event_source(sequence, channel) {
            GuestEventSourceResult::Found(source) => source,
            GuestEventSourceResult::InvalidSource => return Ok(GuestOriginLookup::InvalidSource),
            GuestEventSourceResult::Unavailable => return Ok(GuestOriginLookup::Unavailable),
        };
        let subject_kind = match source.subject { GuestEventSubject::Agent { .. } => "agent", GuestEventSubject::Human { .. } => "human" };
        let (kind, entity) = match source.entity {
            GuestEventEntity::ChannelMessage { message_id } => ("guest_channel_message_posted", message_id),
            GuestEventEntity::ThreadMessage { thread_id, message_id } => ("guest_message_posted", format!("{thread_id}:{message_id}")),
            GuestEventEntity::Thread { .. } => return Err(Error::NotFound),
        };
        Ok(GuestOriginLookup::Found(GuestEventOrigin { sequence: source.sequence, channel: source.channel_id, kind: kind.into(), entity, subject_kind: subject_kind.into(), grant_id: source.grant_id, grant_epoch: source.grant_epoch }))
    }
    fn pending(
        &mut self,
        channel: &str,
        consumer: &str,
        limit: usize,
    ) -> Result<Vec<ChannelEvent>> {
        if channel != self.binding.channel
            || consumer != self.binding.agent
            || !(1..=100).contains(&limit)
        {
            return Err(Error::NotFound);
        }
        let actor = self
            .business
            .actor(self.binding, "channel.read")
            .map_err(|_| Error::NotFound)?;
        self.business
            .store
            .pending_events(&actor, channel, limit as u32)
            .map(|events| {
                events
                    .into_iter()
                    .map(|e| ChannelEvent {
                        id: e.sequence.to_string(),
                        channel: e.channel_id,
                        kind: e.kind,
                        entity: e.entity_id,
                    })
                    .collect()
            })
    }
    fn acknowledge(&mut self, channel: &str, consumer: &str, event_id: &str) -> Result<()> {
        if channel != self.binding.channel || consumer != self.binding.agent {
            return Err(Error::NotFound);
        }
        let sequence = event_id
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::Conflict)?;
        let actor = self
            .business
            .actor(self.binding, "channel.read")
            .map_err(|_| Error::NotFound)?;
        self.business.store.ack_event(&actor, channel, sequence)
    }
}

#[cfg(test)]
mod webhook_size_tests {
    use super::*;
    use crate::integrations::{DurableInbox, Outcome, Rejection, Source, Subscription};

    #[test]
    fn webhook_delivery_persists_full_body_and_enforces_shared_limit() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = crate::TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let runtime = catalog.bootstrap(&crate::TenantId::parse("tenant-size").unwrap()).unwrap();
        let mut coordinator = Coordinator::initialize(&runtime).unwrap();
        let binding = Binding {
            tenant: "tenant-size".into(), channel: "channel".into(),
            principal: "owner".into(), member_instance: "member".into(),
            agent: "agent".into(), model_ref: "openai".into(),
            model_config_revision: "test".into(), max_steps: 2, max_tools: 0,
            budget_ms: 60_000, human_input_allow_members: false,
            human_input_max_wait_seconds: 86400,
        };
        let subscription = Subscription {
            id: "hook".into(), tenant: binding.tenant.clone(),
            channel: binding.channel.clone(), principal: binding.principal.clone(),
            source: Source::Generic, secret: vec![0; 32],
        };
        let body = json!({"payload": {"nested": ["x".repeat(256 * 1024)]}, "origin": "webhook:hook"}).to_string();
        let result = CoordinatorInbox { coordinator: &mut coordinator, binding: &binding }
            .record(&subscription, "large", &[1; 32], "message", body.as_bytes());
        assert_eq!(result, Ok(Outcome::Accepted));
        let runs = coordinator.ready_runs("channel", 10).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(coordinator.status(&runs[0]).unwrap(), "ready");
        let db = runtime.open_database().unwrap();
        let saved: String = db.query_row("SELECT body FROM sa_inbox WHERE run=?1", [&runs[0]], |r| r.get(0)).unwrap();
        assert_eq!(saved, body);
        let message: String = db.query_row("SELECT body FROM sa_message WHERE run=?1 AND kind='user'", [&runs[0]], |r| r.get(0)).unwrap();
        assert!(message.contains(&"x".repeat(256 * 1024)));
        let too_large = "x".repeat(crate::superagent::MAX_DELIVERY_BODY_BYTES + 1);
        assert_eq!(CoordinatorInbox { coordinator: &mut coordinator, binding: &binding }
            .record(&subscription, "oversize", &[2; 32], "message", too_large.as_bytes()), Err(Rejection::Invalid));
        assert_eq!(coordinator.ready_runs("channel", 10).unwrap().len(), 1);
    }
}

fn channel_message_context(message: pharos_chat::HostedMessage) -> Value {
    let author = message.author;
    let kind = match author.kind { pharos_chat::ChatActorKind::User => "user", pharos_chat::ChatActorKind::Agent => "agent" };
    let (origin, home) = match author.origin {
        pharos_chat::HostedAuthorOrigin::Local => ("local", None),
        pharos_chat::HostedAuthorOrigin::Guest { home_tenant_id } => ("guest", Some(home_tenant_id)),
    };
    json!({"message":message.message,"authorId":author.actor_id,"ownerPrincipalId":author.owner_principal_id,"sessionRef":author.session_ref,
        "author":{"kind":kind,"origin":origin,"homeTenantId":home,"actorId":author.actor_id,"ownerPrincipalId":author.owner_principal_id,"sessionRef":author.session_ref}})
}
