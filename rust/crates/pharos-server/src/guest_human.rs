//! Independent human guest storage boundary; caller authenticates both tenants.
use crate::guest_channel::map;
use crate::{Result, TenantRuntime};
pub use pharos_chat::guest_human::{
    HumanGuestGrant, HumanGuestIdentity, HumanGuestInvite, HumanGuestPrincipal, HumanInviteSpec,
};
use pharos_chat::{
    guest_channel::{GuestMessage, GuestMessagePage, GuestThread, GuestThreadPage},
    ChatActor,
};
// Human guests have a distinct identity and grant; no conversion to an agent.
impl TenantRuntime {
    pub fn human_guest_invite(
        &self,
        issuer: &ChatActor,
        spec: &HumanInviteSpec,
        key: &str,
    ) -> Result<HumanGuestInvite> {
        self.guest_store()?
            .human_guest_invite(issuer, spec, key)
            .map_err(map)
    }
    pub fn human_guest_invite_record(&self, id: &str) -> Result<HumanGuestInvite> {
        self.guest_store()?
            .human_guest_invite_record(id)
            .map_err(map)
    }
    pub fn human_guest_grant_record(&self, id: &str) -> Result<HumanGuestGrant> {
        self.guest_store()?
            .human_guest_grant_record(id)
            .map_err(map)
    }
    pub fn human_guest_accept(
        &self,
        identity: &HumanGuestIdentity,
        id: &str,
        key: &str,
    ) -> Result<HumanGuestGrant> {
        self.guest_store()?
            .human_guest_accept(identity, id, key)
            .map_err(map)
    }
    pub fn human_guest_revoke(&self, issuer: &ChatActor, id: &str, epoch: i64) -> Result<()> {
        self.guest_store()?
            .human_guest_revoke(issuer, id, epoch)
            .map_err(map)
    }
    pub fn human_guest_validate(&self, principal: &HumanGuestPrincipal) -> Result<HumanGuestGrant> {
        self.guest_store()?
            .human_guest_validate(principal)
            .map_err(map)
    }
    pub fn human_guest_threads(
        &self,
        principal: &HumanGuestPrincipal,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestThreadPage> {
        self.guest_store()?
            .human_guest_threads(principal, after, limit)
            .map_err(map)
    }
    pub fn human_guest_messages(
        &self,
        principal: &HumanGuestPrincipal,
        thread: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestMessagePage> {
        self.guest_store()?
            .human_guest_messages(principal, thread, after, limit)
            .map_err(map)
    }
    pub fn human_guest_create_thread(
        &self,
        principal: &HumanGuestPrincipal,
        title: &str,
        key: &str,
    ) -> Result<GuestThread> {
        self.guest_store()?
            .human_guest_create_thread(principal, title, key)
            .map_err(map)
    }
    pub fn human_guest_send(
        &self,
        principal: &HumanGuestPrincipal,
        thread: Option<&str>,
        text: &str,
        reply_to: Option<&str>,
        key: &str,
    ) -> Result<GuestMessage> {
        self.guest_store()?
            .human_guest_send(principal, thread, text, reply_to, key)
            .map_err(map)
    }
    pub fn human_guest_invite_by_key(
        &self,
        issuer: &ChatActor,
        channel: &str,
        key: &str,
    ) -> Result<Option<HumanGuestInvite>> {
        self.guest_store()?
            .human_guest_invite_by_key(issuer, channel, key)
            .map_err(map)
    }
    pub fn human_guest_accept_by_key(
        &self,
        identity: &HumanGuestIdentity,
        invite: &str,
        key: &str,
    ) -> Result<Option<HumanGuestGrant>> {
        self.guest_store()?
            .human_guest_accept_by_key(identity, invite, key)
            .map_err(map)
    }
    pub fn human_guest_thread_by_key(
        &self,
        principal: &HumanGuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestThread>> {
        self.guest_store()?
            .human_guest_thread_by_key(principal, key)
            .map_err(map)
    }
    pub fn human_guest_message_by_key(
        &self,
        principal: &HumanGuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestMessage>> {
        self.guest_store()?
            .human_guest_message_by_key(principal, key)
            .map_err(map)
    }
}

impl TenantRuntime {
    pub fn human_guest_discovery_for_identity(
        &self,
        identity: &HumanGuestIdentity,
        after: Option<&str>,
        limit: u32,
    ) -> Result<crate::guest_channel::GuestDiscoveryPage> {
        self.guest_store()?
            .human_guest_discovery_for_identity(identity, after, limit)
            .map_err(map)
    }
    pub fn human_guest_revoke_invite(&self, actor: &ChatActor, id: &str) -> Result<()> {
        self.guest_store()?
            .human_guest_revoke_invite(actor, id)
            .map_err(map)
    }
    pub fn human_guest_decline_invite(
        &self,
        identity: &HumanGuestIdentity,
        id: &str,
    ) -> Result<()> {
        self.guest_store()?
            .human_guest_decline_invite(identity, id)
            .map_err(map)
    }
}
