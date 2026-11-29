//! Guest Channel boundary over the canonical tenant collaboration database.
//!
//! None of these functions authenticate external identities. The caller must
//! resolve both tenant authorities live, including the home Agent credential,
//! before admission. The chat store rechecks grant epoch, Channel, scope and
//! provenance in the same transaction as each operation.
use crate::{Error, Result, TenantRuntime};
pub use pharos_chat::guest_channel::{
    GuestDiscoveryEvent, GuestDiscoveryPage, GuestGrant, GuestIdentity, GuestInvite, GuestMessage,
    GuestMessagePage, GuestPrincipal, GuestThread, GuestThreadPage, InviteSpec,
};
use pharos_chat::{ChatActor, ChatError, SqliteChatStore};

pub(crate) fn map(e: ChatError) -> Error {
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
impl TenantRuntime {
    pub(crate) fn guest_store(&self) -> Result<SqliteChatStore> {
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        SqliteChatStore::open_tenant(&path, self.id.as_str()).map_err(map)
    }
    pub fn guest_invite(
        &self,
        issuer: &ChatActor,
        spec: &InviteSpec,
        key: &str,
    ) -> Result<GuestInvite> {
        self.guest_store()?
            .guest_invite(issuer, spec, key)
            .map_err(map)
    }
    /// Internal identity-routing lookup: never expose this without independently
    /// authenticating and checking the exact intended recipient.
    pub fn guest_invite_record(&self, id: &str) -> Result<GuestInvite> {
        self.guest_store()?.guest_invite_record(id).map_err(map)
    }
    /// Internal identity-routing lookup: authorization is not established here.
    pub fn guest_grant_record(&self, id: &str) -> Result<GuestGrant> {
        self.guest_store()?.guest_grant_record(id).map_err(map)
    }
    pub fn guest_accept(
        &self,
        identity: &GuestIdentity,
        invite_id: &str,
        key: &str,
    ) -> Result<GuestGrant> {
        self.guest_store()?
            .guest_accept(identity, invite_id, key)
            .map_err(map)
    }
    pub fn guest_revoke(&self, issuer: &ChatActor, grant_id: &str, epoch: i64) -> Result<()> {
        self.guest_store()?
            .guest_revoke(issuer, grant_id, epoch)
            .map_err(map)
    }
    pub fn guest_validate(&self, principal: &GuestPrincipal) -> Result<GuestGrant> {
        self.guest_store()?.guest_validate(principal).map_err(map)
    }
    pub fn guest_threads(
        &self,
        principal: &GuestPrincipal,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestThreadPage> {
        self.guest_store()?
            .guest_threads(principal, after, limit)
            .map_err(map)
    }
    pub fn guest_messages(
        &self,
        principal: &GuestPrincipal,
        thread: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestMessagePage> {
        self.guest_store()?
            .guest_messages(principal, thread, after, limit)
            .map_err(map)
    }
    pub fn guest_create_thread(
        &self,
        principal: &GuestPrincipal,
        title: &str,
        key: &str,
    ) -> Result<GuestThread> {
        self.guest_store()?
            .guest_create_thread(principal, title, key)
            .map_err(map)
    }
    pub fn guest_send(
        &self,
        principal: &GuestPrincipal,
        thread: Option<&str>,
        text: &str,
        reply_to: Option<&str>,
        key: &str,
    ) -> Result<GuestMessage> {
        self.guest_store()?
            .guest_send(principal, thread, text, reply_to, key)
            .map_err(map)
    }
}
impl TenantRuntime {
    /// Caller must authenticate the current owner; the chat transaction checks
    /// the Channel owner and actor membership again.
    pub fn guest_invites_for_channel(
        &self,
        issuer: &ChatActor,
        channel: &str,
    ) -> Result<Vec<GuestInvite>> {
        self.guest_store()?
            .guest_invites_for_channel(issuer, channel)
            .map_err(map)
    }
    pub fn guest_grants_for_channel(
        &self,
        issuer: &ChatActor,
        channel: &str,
    ) -> Result<Vec<GuestGrant>> {
        self.guest_store()?
            .guest_grants_for_channel(issuer, channel)
            .map_err(map)
    }
    /// Only a specified host tenant, and only after live home authentication.
    pub fn guest_grants_for_home(&self, identity: &GuestIdentity) -> Result<Vec<GuestGrant>> {
        self.guest_store()?
            .guest_grants_for_home(identity)
            .map_err(map)
    }
}
impl TenantRuntime {
    pub fn guest_invite_by_key(
        &self,
        issuer: &ChatActor,
        channel: &str,
        key: &str,
    ) -> Result<Option<GuestInvite>> {
        self.guest_store()?
            .guest_invite_by_key(issuer, channel, key)
            .map_err(map)
    }
    pub fn guest_accept_by_key(
        &self,
        identity: &GuestIdentity,
        invite_id: &str,
        key: &str,
    ) -> Result<Option<GuestGrant>> {
        self.guest_store()?
            .guest_accept_by_key(identity, invite_id, key)
            .map_err(map)
    }
}

impl TenantRuntime {
    pub fn guest_discovery_pending(
        &self,
        after: i64,
        limit: u32,
    ) -> Result<Vec<GuestDiscoveryEvent>> {
        self.guest_store()?
            .guest_discovery_pending(after, limit)
            .map_err(map)
    }
    pub fn guest_discovery_ack(&self, sequence: i64, event_id: &str) -> Result<()> {
        self.guest_store()?
            .guest_discovery_ack(sequence, event_id)
            .map_err(map)
    }
    pub fn guest_apply_discovery(
        &self,
        authenticated_host: &str,
        event: &GuestDiscoveryEvent,
    ) -> Result<()> {
        self.guest_store()?
            .guest_apply_discovery(authenticated_host, event)
            .map_err(map)
    }
    pub fn guest_discovery_for_identity(
        &self,
        identity: &GuestIdentity,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestDiscoveryPage> {
        self.guest_store()?
            .guest_discovery_for_identity(identity, after, limit)
            .map_err(map)
    }
    pub fn guest_thread_by_key(
        &self,
        principal: &GuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestThread>> {
        self.guest_store()?
            .guest_thread_by_key(principal, key)
            .map_err(map)
    }
    pub fn guest_message_by_key(
        &self,
        principal: &GuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestMessage>> {
        self.guest_store()?
            .guest_message_by_key(principal, key)
            .map_err(map)
    }
}

impl TenantRuntime {
    pub fn guest_revoke_invite(&self, actor: &ChatActor, id: &str) -> Result<()> {
        self.guest_store()?
            .guest_revoke_invite(actor, id)
            .map_err(map)
    }
    pub fn guest_decline_invite(&self, identity: &GuestIdentity, id: &str) -> Result<()> {
        self.guest_store()?
            .guest_decline_invite(identity, id)
            .map_err(map)
    }
}
impl TenantRuntime {
    pub fn guest_discovery_claim(&self, limit: u32) -> Result<Vec<GuestDiscoveryEvent>> {
        self.guest_store()?
            .guest_discovery_claim(limit)
            .map_err(map)
    }
}
/// Trusted source reconstruction. It does not replace live authorization.
pub use pharos_chat::guest_event_source::{
    GuestEventEntity, GuestEventSource, GuestEventSourceResult, GuestEventSubject,
};
impl TenantRuntime {
    pub fn guest_event_source(&self, sequence: i64, channel: &str) -> GuestEventSourceResult {
        match self.guest_store() {
            Ok(store) => store.guest_event_source(sequence, channel),
            Err(_) => GuestEventSourceResult::Unavailable,
        }
    }
}
