//! Tenant-bound adapter for the shared pharos-chat collaboration authority.
use crate::{Error, Result, TenantRuntime};
use std::{path::PathBuf, sync::{Arc, Mutex, OnceLock, Weak}};
pub use pharos_chat::human_decision_events::{
    HumanDecisionCursor, HumanDecisionEvent, HumanDecisionPage,
};
pub use pharos_chat::{ChatActor, ChatActorKind, HostedAuthorOrigin, HostedMessage};
use pharos_chat::{ChatError, ConversationRef, SqliteChatStore};
pub use pharos_chat::{HostedCommand as Command, HostedGrant as Grant, HostedTask as Task};
fn error(e: ChatError) -> Error {
    match e {
        ChatError::NotFound(_)
        | ChatError::MemberNotFound(_)
        | ChatError::CapabilityRejected(_) => Error::NotFound,
        ChatError::Conflict(_) | ChatError::ReplyConflict(_) => Error::Conflict,
        ChatError::InvalidRequest(_) | ChatError::EmptyReply | ChatError::ReplyTargetMismatch => {
            Error::InvalidPath
        }
        _ => Error::UnsupportedDatabase,
    }
}
type CommandWake = dyn Fn() + Send + Sync;
struct CommandWatch { database: PathBuf, node: String, grant: String, wake: Arc<CommandWake> }
static COMMAND_WATCHES: OnceLock<Mutex<Vec<Weak<CommandWatch>>>> = OnceLock::new();
/// Holding this guard reserves stream delivery; HTTP claims become fallback-only.
pub struct CommandSubscription { _watch: Arc<CommandWatch> }

pub struct CollaborationStore {
    chat: SqliteChatStore,
    tenant_id: String,
    database: PathBuf,
}
impl TenantRuntime {
    pub fn initialize_collaboration(&self) -> Result<CollaborationStore> {
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        let chat = SqliteChatStore::initialize_tenant(&path, self.id.as_str()).map_err(error)?;
        Ok(CollaborationStore {
            chat,
            tenant_id: self.id.as_str().to_owned(),
            database: path,
        })
    }
    pub fn collaboration(&self) -> Result<CollaborationStore> {
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        let chat = SqliteChatStore::open_tenant(&path, self.id.as_str()).map_err(error)?;
        Ok(CollaborationStore {
            chat,
            tenant_id: self.id.as_str().to_owned(),
            database: path,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetResolveError { Members, Unknown }

impl CollaborationStore {
    pub fn subscribe_commands(&self, node: &str, grant: &str, wake: Arc<dyn Fn() + Send + Sync>) -> CommandSubscription {
        let watch = Arc::new(CommandWatch { database: self.database.clone(), node: node.into(), grant: grant.into(), wake });
        let mut watches = COMMAND_WATCHES.get_or_init(Default::default).lock().unwrap();
        watches.retain(|w| w.strong_count() > 0);
        watches.push(Arc::downgrade(&watch));
        CommandSubscription { _watch: watch }
    }
    fn commands_changed(&self) {
        let wakes: Vec<_> = COMMAND_WATCHES.get_or_init(Default::default).lock().unwrap()
            .iter().filter_map(Weak::upgrade).filter(|w| w.database == self.database)
            .map(|w| w.wake.clone()).collect();
        for wake in wakes { wake(); }
    }
    pub fn claim_fallback(&self, node: &str, owner: &ChatActor) -> Result<Option<Command>> {
        let excluded: Vec<String> = COMMAND_WATCHES.get_or_init(Default::default).lock().unwrap()
            .iter().filter_map(Weak::upgrade).filter(|w| w.database == self.database && w.node == node)
            .map(|w| w.grant.clone()).collect();
        self.chat.hosted_claim_filtered(node, owner, None, &excluded).map_err(error)
    }
    pub fn claim_stream(&self, node: &str, owner: &ChatActor, grant: &str) -> Result<Option<Command>> {
        self.chat.hosted_claim_filtered(node, owner, Some(grant), &[]).map_err(error)
    }
    pub fn pending_cancellations(&self, node: &str, owner: &ChatActor) -> Result<Vec<String>> {
        self.chat.hosted_pending_cancellations(node, owner).map_err(error)
    }
    pub fn tenant_id(&self) -> &str {
        &self.tenant_id
    }
    pub fn thread_channel(&self, thread: &str) -> Result<String> {
        self.chat.hosted_thread_channel(thread).map_err(error)
    }
    pub fn pending_events(
        &self,
        actor: &ChatActor,
        channel: &str,
        limit: u32,
    ) -> Result<Vec<pharos_chat::HostedEvent>> {
        self.chat
            .hosted_pending_events(actor, channel, limit)
            .map_err(error)
    }
    pub fn ack_event(&self, actor: &ChatActor, channel: &str, sequence: i64) -> Result<()> {
        self.chat
            .hosted_ack_event(actor, channel, sequence)
            .map_err(error)
    }
    pub fn create_channel(
        &self,
        actor: &ChatActor,
        key: &str,
        name: &str,
    ) -> Result<pharos_chat::ChannelSummary> {
        self.chat
            .hosted_create_channel(actor, name, key)
            .map_err(error)
    }
    pub fn channels(&self, actor: &ChatActor) -> Result<Vec<pharos_chat::ChannelSummary>> {
        self.chat.hosted_channels(actor).map_err(error)
    }
    pub fn create_thread(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        title: &str,
    ) -> Result<pharos_chat::model::ThreadSummary> {
        self.chat
            .hosted_create_thread(actor, channel, title, key)
            .map_err(error)
    }
    pub fn create_thread_from_message(&self, actor:&ChatActor, key:&str, channel:&str, title:&str, root:&str) -> Result<pharos_chat::model::ThreadSummary> {
        self.chat.hosted_create_thread_from_message(actor, channel, title, root, key).map_err(error)
    }
    pub fn threads(
        &self,
        actor: &ChatActor,
        channel: &str,
    ) -> Result<Vec<pharos_chat::model::ThreadSummary>> {
        self.chat.hosted_threads(actor, channel).map_err(error)
    }
    pub fn members(
        &self,
        actor: &ChatActor,
        channel: &str,
    ) -> Result<Vec<pharos_chat::HostedMember>> {
        self.chat.hosted_members(actor, channel).map_err(error)
    }
    pub fn set_member(
        &self,
        actor: &ChatActor,
        channel: &str,
        target: &ChatActor,
        role: &str,
        enabled: bool,
    ) -> Result<()> {
        self.chat
            .hosted_set_member(actor, channel, target, role, enabled)
            .map_err(error)
    }
    pub fn post_message(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        thread: &str,
        body: &str,
    ) -> Result<pharos_chat::ChatMessage> {
        self.chat
            .hosted_send(actor, channel, thread, body, key)
            .map_err(error)
    }
    pub fn messages(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
    ) -> Result<Vec<pharos_chat::HostedMessage>> {
        self.chat
            .hosted_messages(actor, &ConversationRef::thread(channel, thread))
            .map_err(error)
    }
    pub fn thread_page(&self, actor: &ChatActor, channel: &str, thread: &str, before: Option<&str>, after: Option<&str>, limit: u32) -> Result<Vec<pharos_chat::HostedMessage>> {
        self.chat.hosted_thread_page(actor, &ConversationRef::thread(channel, thread), before, after, limit).map_err(error)
    }
    pub fn tasks(&self, actor: &ChatActor, channel: &str) -> Result<Vec<Task>> {
        self.chat.hosted_tasks(actor, channel).map_err(error)
    }
    pub fn tasks_page(&self, actor: &ChatActor, channel: &str, state: Option<&str>, before: Option<&str>, limit: u32) -> Result<Vec<Task>> {
        self.chat.hosted_tasks_page(actor, channel, state, before, limit).map_err(error)
    }
    pub fn create_task(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        thread: &str,
        objective: &str,
        policy: &str,
    ) -> Result<Task> {
        self.chat
            .hosted_create_task(actor, channel, thread, key, objective, policy)
            .map_err(error)
    }
    pub(crate) fn create_task_classified(
        &self, actor: &ChatActor, key: &str, channel: &str, thread: &str,
        objective: &str, policy: &str,
    ) -> std::result::Result<Task, pharos_chat::TaskCreateError> {
        self.chat.hosted_create_task_classified(actor, channel, thread, key, objective, policy)
    }
    pub fn task(&self, actor: &ChatActor, channel: &str, thread: &str) -> Result<Task> {
        self.chat.hosted_task(actor, channel, thread).map_err(error)
    }
    pub fn publish_grant(&self, actor: &ChatActor, grant: &Grant) -> Result<()> {
        self.chat.hosted_publish_grant(actor, grant).map_err(error)
    }
    pub fn grant(&self, node: &str, grant: &str) -> Result<Grant> {
        self.chat.hosted_grant(node, grant).map_err(error)
    }
    pub fn execution_targets(&self, actor: &ChatActor, channel: &str) -> Result<Vec<Grant>> {
        self.chat
            .hosted_execution_targets(actor, channel)
            .map_err(error)
    }
    pub fn dispatch_receipt(&self, actor:&ChatActor, key:&str, channel:&str, thread:&str, node:&str, grant:&str, rev:i64) -> Result<Option<String>> {
        self.chat.hosted_dispatch_receipt(actor,channel,thread,key,node,grant,rev).map_err(error)
    }
    pub fn dispatch(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        thread: &str,
        node: &str,
        grant: &str,
        rev: i64,
    ) -> Result<String> {
        let op = self.chat.hosted_dispatch(actor, channel, thread, key, node, grant, rev).map_err(error)?;
        self.commands_changed();
        Ok(op)
    }
    pub(crate) fn dispatch_classified(
        &self, actor: &ChatActor, key: &str, channel: &str, thread: &str,
        node: &str, grant: &str, task_revision: i64,
    ) -> std::result::Result<String, pharos_chat::TaskDispatchError> {
        let op = self.chat.hosted_dispatch_classified(actor, channel, thread, key, node, grant, task_revision)?;
        self.commands_changed();
        Ok(op)
    }
    pub fn claim(&self, node: &str, owner: &ChatActor) -> Result<Option<Command>> {
        self.chat.hosted_claim(node, owner).map_err(error)
    }
    pub fn cancel_control(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
    ) -> Result<Option<i64>> {
        self.chat
            .hosted_cancel_control(node, owner, op, epoch)
            .map_err(error)
    }
    pub fn cancel_report(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        revision: i64,
        status: &str,
    ) -> Result<()> {
        self.chat
            .hosted_cancel_report(node, owner, op, epoch, revision, status)
            .map_err(error)
    }
    pub fn cancelled_receipt(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        revision: i64,
    ) -> Result<i64> {
        self.chat
            .hosted_receipt_with_cancel_revision(
                node,
                owner,
                op,
                epoch,
                "cancelled",
                None,
                Some(revision),
            )
            .map_err(error)
    }
    pub fn receipt(
        &self,
        node: &str,
        owner: &ChatActor,
        op: &str,
        epoch: i64,
        kind: &str,
        result: Option<&str>,
    ) -> Result<i64> {
        self.chat
            .hosted_receipt(node, owner, op, epoch, kind, result)
            .map_err(error)
    }
    pub fn cancel(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        revision: i64,
    ) -> Result<Task> {
        let task = self.chat.hosted_cancel(actor, channel, thread, revision).map_err(error)?;
        self.commands_changed();
        Ok(task)
    }
    pub fn review_record(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        revision: i64,
        digest: &str,
    ) -> Result<pharos_chat::HostedReview> {
        self.chat
            .hosted_review_record(actor, channel, thread, revision, digest)
            .map_err(error)
    }
    pub fn review(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        rev: i64,
        digest: &str,
        approve: bool,
    ) -> Result<()> {
        self.chat
            .hosted_review(actor, channel, thread, rev, digest, approve)
            .map_err(error)
    }
}

// Channel main stream uses the same tenant chat authority as child Threads.
impl CollaborationStore {
    pub fn channel_message(
        &self,
        actor: &ChatActor,
        channel: &str,
        message_id: &str,
    ) -> Result<pharos_chat::HostedMessage> {
        self.chat
            .hosted_channel_message(actor, channel, message_id)
            .map_err(error)
    }
    pub fn post_channel_message(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        body: &str,
    ) -> Result<pharos_chat::HostedMessage> {
        let msg = self
            .chat
            .hosted_send_scope(actor, &ConversationRef::channel(channel), body, key)
            .map_err(error)?;
        self.channel_message(actor, channel, &msg.id)
    }
    /// Map caller-facing actor ids to the internal member keys a stored message
    /// records. An unknown id is a request error, not a missing resource.
    pub fn resolve_target_member_keys(&self, actor: &ChatActor, channel: &str, targets: &[String]) -> std::result::Result<Vec<String>, TargetResolveError> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let members = self.members(actor, channel).map_err(|_| TargetResolveError::Members)?;
        let mut keys = Vec::with_capacity(targets.len());
        for target in targets {
            let member = members
                .iter()
                .find(|member| member.actor_id == *target)
                .ok_or(TargetResolveError::Unknown)?;
            keys.push(
                ChatActor {
                    kind: member.kind,
                    actor_id: member.actor_id.clone(),
                    owner_principal_id: member.owner_principal_id.clone(),
                    membership_instance: member.membership_instance.clone(),
                    session_ref: member.session_ref.clone(),
                }
                .member_key(),
            );
        }
        Ok(keys)
    }

    pub fn reply_channel_message_optional(&self, actor: &ChatActor, key: &str, channel: &str, body: &str, reply: Option<&str>) -> Result<pharos_chat::HostedMessage> {
        self.reply_channel_message_optional_targets(actor, key, channel, body, reply, &[])
    }
    pub fn reply_channel_message_optional_targets(&self, actor: &ChatActor, key: &str, channel: &str, body: &str, reply: Option<&str>, targets: &[String]) -> Result<pharos_chat::HostedMessage> {
        let msg = self.chat.hosted_send_scope_reply_targets(actor, &ConversationRef::channel(channel), body, key, reply, targets).map_err(error)?;
        self.channel_message(actor, channel, &msg.id)
    }
    pub fn post_thread_reply(&self, actor: &ChatActor, key: &str, channel: &str, thread: &str, body: &str, reply: Option<&str>) -> Result<pharos_chat::ChatMessage> {
        self.chat.hosted_send_scope_reply(actor, &ConversationRef::thread(channel, thread), body, key, reply).map_err(error)
    }
    pub fn reply_channel_message(
        &self,
        actor: &ChatActor,
        key: &str,
        channel: &str,
        source_id: &str,
        body: &str,
    ) -> Result<pharos_chat::HostedMessage> {
        let msg = self
            .chat
            .hosted_send_scope_reply(
                actor,
                &ConversationRef::channel(channel),
                body,
                key,
                Some(source_id),
            )
            .map_err(error)?;
        self.channel_message(actor, channel, &msg.id)
    }
    pub fn channel_page(
        &self,
        actor: &ChatActor,
        channel: &str,
        before: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<pharos_chat::HostedMessage>> {
        self.chat
            .hosted_channel_page(actor, channel, before, after, limit)
            .map_err(error)
    }
    pub fn channel_request(
        &self,
        actor: &ChatActor,
        channel: &str,
        key: &str,
    ) -> Result<pharos_chat::HostedMessage> {
        self.chat
            .hosted_channel_request(actor, channel, key)
            .map_err(error)
    }
}

impl CollaborationStore {
    /// Trusted source adapters supply Source after authenticating their own scope.
    pub fn create_human_request_for_initiator(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &pharos_chat::human_requests::Spec,
        source: &pharos_chat::human_requests::Source,
        initiator: &ChatActor,
    ) -> Result<pharos_chat::human_requests::Request> {
        self.chat
            .human_request_create_for_initiator(
                actor, channel, thread, key, spec, source, initiator,
            )
            .map_err(error)
    }
    pub fn human_request_initiator(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
    ) -> Result<Option<(String, String)>> {
        self.chat
            .human_request_initiator(actor, channel, id)
            .map_err(error)
    }
    pub fn human_evidence_decision_authorized(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<bool> {
        self.chat
            .human_evidence_decision_authorized(actor, channel, id, source)
            .map_err(error)
    }
    pub fn human_record_evidence_view(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<()> {
        self.chat
            .human_record_evidence_view(actor, channel, id, source)
            .map_err(error)
    }
    pub fn human_decide_evidence(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &pharos_chat::human_requests::Answer,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<pharos_chat::human_requests::Decision> {
        self.chat
            .human_decide_evidence(actor, channel, id, revision, key, answer, source)
            .map_err(error)
    }
    pub fn human_decision_events(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        source_kind: &str,
        cursor: Option<&HumanDecisionCursor>,
        limit: u32,
    ) -> Result<HumanDecisionPage> {
        self.chat
            .human_decision_events(actor, channel, thread, source_kind, cursor, limit)
            .map_err(error)
    }

    pub fn create_human_request(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &pharos_chat::human_requests::Spec,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<pharos_chat::human_requests::Request> {
        self.chat
            .human_request_create(actor, channel, thread, key, spec, source)
            .map_err(error)
    }
    pub fn human_request_by_key(
        &self,
        actor: &ChatActor,
        channel: &str,
        key: &str,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<Option<pharos_chat::human_requests::Request>> {
        self.chat
            .human_request_by_key(actor, channel, key, source)
            .map_err(error)
    }
    pub fn human_request(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
    ) -> Result<pharos_chat::human_requests::Request> {
        self.chat.human_request(actor, channel, id).map_err(error)
    }
    pub fn human_source_decision(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<Option<pharos_chat::human_requests::Decision>> {
        self.chat
            .human_source_decision(actor, channel, id, source)
            .map_err(error)
    }
    pub fn human_decision_responder(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &pharos_chat::human_requests::Source,
    ) -> Result<Option<(String, String)>> {
        self.chat
            .human_decision_responder(actor, channel, id, source)
            .map_err(error)
    }
    pub fn human_source_ack(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &pharos_chat::human_requests::Source,
        decision: &str,
    ) -> Result<()> {
        self.chat
            .human_source_ack(actor, channel, id, source, decision)
            .map_err(error)
    }
}

impl CollaborationStore {
    /// Trusted internal lookup only; callers must still check current guest
    /// and issuer authority before each model call or effect.
    pub fn guest_event_source(
        &self,
        sequence: i64,
        channel: &str,
    ) -> pharos_chat::guest_event_source::GuestEventSourceResult {
        self.chat.guest_event_source(sequence, channel)
    }
}
