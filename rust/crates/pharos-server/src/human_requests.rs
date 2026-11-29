//! Tenant adapter for the canonical collaboration HumanRequest store.
use crate::{Error, Result, TenantRuntime};
pub use pharos_chat::human_requests::{Answer, Decision, OptionItem, Request, Source, Spec};
use pharos_chat::{ChatActor, ChatError, SqliteChatStore};
fn map(e: ChatError) -> Error {
    match e {
        ChatError::NotFound(_)
        | ChatError::MemberNotFound(_)
        | ChatError::CapabilityRejected(_) => Error::NotFound,
        ChatError::Conflict(_) | ChatError::ReplyConflict(_) => Error::Conflict,
        ChatError::InvalidRequest(_) => Error::InvalidPath,
        _ => Error::UnsupportedDatabase,
    }
}
impl TenantRuntime {
    fn human_store(&self) -> Result<SqliteChatStore> {
        self.open_database()?;
        SqliteChatStore::open_tenant(
            &self
                .root
                .join("tenants")
                .join(self.id.as_str())
                .join("collaboration.sqlite3"),
            self.id.as_str(),
        )
        .map_err(map)
    }
    pub fn create_human_request(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        key: &str,
        spec: &Spec,
        source: &Source,
    ) -> Result<Request> {
        self.human_store()?
            .human_request_create(actor, channel, thread, key, spec, source)
            .map_err(map)
    }
    pub fn human_requests(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: Option<&str>,
    ) -> Result<Vec<Request>> {
        self.human_store()?
            .human_requests(actor, channel, thread)
            .map_err(map)
    }
    pub fn decide_human_request(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        revision: i64,
        key: &str,
        answer: &Answer,
    ) -> Result<Decision> {
        self.human_store()?
            .human_decide(actor, channel, id, revision, key, answer)
            .map_err(map)
    }
    /// Trusted feedback adapter must first validate the reviewer's prior full view
    /// and current source authority before invoking this operation.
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
        self.human_store()?
            .human_decide_security_release(actor, channel, id, revision, key, answer, source)
            .map_err(map)
    }
}
impl TenantRuntime {
    pub fn human_source_decision(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &Source,
    ) -> Result<Option<Decision>> {
        self.human_store()?
            .human_source_decision(actor, channel, id, source)
            .map_err(map)
    }
    pub fn human_source_ack(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &Source,
        decision: &str,
    ) -> Result<()> {
        self.human_store()?
            .human_source_ack(actor, channel, id, source, decision)
            .map_err(map)
    }
    pub fn human_decision_responder(
        &self,
        actor: &ChatActor,
        channel: &str,
        id: &str,
        source: &Source,
    ) -> Result<Option<(String, String)>> {
        self.human_store()?
            .human_decision_responder(actor, channel, id, source)
            .map_err(map)
    }
}
