//! Opaque Host-configured invitation creation; never accepts key material over HTTP.
use super::{
    delivery_crypto::{DeliveryKey, DeliveryKeyRing},
    invitation_journal::{CreateResult, InvitationJournal, JournalError},
};
use crate::identity::{PgAuthenticatedSession, PgSessionAuthority};
use axum::http::HeaderMap;
use std::sync::Arc;
use zeroize::Zeroizing;

/// Implemented only by the trusted Host credential-reference adapter. It
/// resolves existing managed references, never creates a credential.
pub trait ManagedDeliveryKeyResolver: Send + Sync {
    fn resolve(&self, reference: &str) -> std::result::Result<Zeroizing<[u8; 32]>, ()>;
}
pub struct ManagedKeyVersion {
    pub version_id: String,
    pub reference: String,
}
pub struct ManagedDeliveryConfig {
    pub active_version: String,
    pub versions: Vec<ManagedKeyVersion>,
}
#[derive(Debug)]
pub enum CreateError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
    UnknownCommit,
}
pub enum InvitationCreateResult {
    Issued {
        invitation_id: String,
        token: Zeroizing<String>,
        expires: i64,
    },
    Uncertain,
}
pub struct InvitationCreateService {
    journal: InvitationJournal,
}
impl InvitationCreateService {
    pub async fn open(
        authority: PgSessionAuthority,
        auth_config: better_auth::AuthConfig,
        config: ManagedDeliveryConfig,
        resolver: &dyn ManagedDeliveryKeyResolver,
    ) -> Result<Self, CreateError> {
        if config.versions.is_empty() || config.versions.len() > 16 {
            return Err(CreateError::Invalid);
        }
        let mut keys = Vec::with_capacity(config.versions.len());
        for version in config.versions {
            if version.reference.is_empty()
                || version.reference.len() > 512
                || version.reference.chars().any(char::is_control)
            {
                return Err(CreateError::Invalid);
            }
            let secret = resolver
                .resolve(&version.reference)
                .map_err(|_| CreateError::Unavailable)?;
            keys.push(
                DeliveryKey::from_host(&version.version_id, secret)
                    .map_err(|_| CreateError::Invalid)?,
            );
        }
        let ring = DeliveryKeyRing::from_host(&config.active_version, keys)
            .map_err(|_| CreateError::Unavailable)?;
        let journal = InvitationJournal::open(authority, auth_config, Arc::new(ring))
            .await
            .map_err(map)?;
        Ok(Self { journal })
    }
    pub async fn create_or_replay(
        &self,
        proof: &PgAuthenticatedSession,
        headers: &HeaderMap,
        tenant: &str,
        org: &str,
        member: &str,
        key: &str,
        email: &str,
        role: &str,
    ) -> Result<InvitationCreateResult, CreateError> {
        match self
            .journal
            .create_or_replay(proof, headers, tenant, org, member, key, email, role)
            .await
            .map_err(map)?
        {
            CreateResult::Issued {
                invitation_id,
                token,
                expires,
            } => Ok(InvitationCreateResult::Issued {
                invitation_id,
                token,
                expires,
            }),
            CreateResult::Uncertain => Ok(InvitationCreateResult::Uncertain),
        }
    }
}
fn map(e: JournalError) -> CreateError {
    match e {
        JournalError::Invalid => CreateError::Invalid,
        JournalError::Denied => CreateError::Denied,
        JournalError::Conflict => CreateError::Conflict,
        JournalError::Unavailable => CreateError::Unavailable,
        JournalError::UnknownCommit => CreateError::UnknownCommit,
    }
}
