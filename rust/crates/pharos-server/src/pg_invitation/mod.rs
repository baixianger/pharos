//! Staging implementation: not integrated; catalog validation and tests pending.
pub(crate) mod catalog;
pub(crate) mod schema;
mod store;
pub(crate) use store::PgInvitationStore;

#[cfg(test)]
mod tests;

mod delivery_crypto;
mod invitation_journal;
pub(crate) mod journal_catalog;
mod invitation_create;
pub use invitation_create::{ManagedDeliveryKeyResolver, ManagedKeyVersion, ManagedDeliveryConfig, CreateError, InvitationCreateResult, InvitationCreateService};
