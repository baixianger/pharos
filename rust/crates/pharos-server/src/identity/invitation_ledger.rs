//! Asynchronous invitation ledger over explicitly opened, validated stores.
use super::{
    PgIdentityStore,
    invitations::{Invitation, InvitationError, InvitationStore},
};
use crate::pg_invitation::PgInvitationStore;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct InvitationLedger {
    inner: Arc<Backend>,
}
enum Backend {
    Local {
        store: InvitationStore,
        lease: Arc<crate::maintenance::HostLease>,
    },
    Postgres(PgInvitationStore),
}

// Dropping a timed-out join does not cancel the blocking operation: it may
// still commit. Each local closure owns the shared Host lease until it exits.
async fn blocking<T: Send + 'static>(
    duration: Duration,
    f: impl FnOnce() -> Result<T, InvitationError> + Send + 'static,
) -> Result<T, InvitationError> {
    tokio::time::timeout(duration, tokio::task::spawn_blocking(f))
        .await
        .map_err(|_| InvitationError::Unavailable)?
        .map_err(|_| InvitationError::Unavailable)?
}
const LOCAL_LIMIT: Duration = Duration::from_secs(30);
impl InvitationLedger {
    pub fn from_local(store: InvitationStore, lease: Arc<crate::maintenance::HostLease>) -> Self {
        Self {
            inner: Arc::new(Backend::Local { store, lease }),
        }
    }
    pub async fn open_postgres(identity: &PgIdentityStore) -> Result<Self, InvitationError> {
        Ok(Self {
            inner: Arc::new(Backend::Postgres(PgInvitationStore::open(identity).await?)),
        })
    }
    pub async fn create(
        &self,
        tenant: &str,
        org: &str,
        email: &str,
        role: &str,
        framework_id: &str,
    ) -> Result<(Invitation, String), InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.create(tenant, org, email, role, framework_id).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let (tenant, org, email, role, framework_id) = (
                    tenant.to_owned(),
                    org.to_owned(),
                    email.to_owned(),
                    role.to_owned(),
                    framework_id.to_owned(),
                );
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.create(&tenant, &org, &email, &role, &framework_id)
                })
                .await
            }
        }
    }
    pub async fn list(&self, tenant: &str) -> Result<Vec<Invitation>, InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.list(tenant).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let tenant = tenant.to_owned();
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.list(&tenant)
                })
                .await
            }
        }
    }
    pub async fn lookup(&self, token: &str) -> Result<Invitation, InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.lookup(token).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let token = token.to_owned();
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.lookup(&token)
                })
                .await
            }
        }
    }
    pub async fn claim(&self, token: &str) -> Result<Invitation, InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.claim(token).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let token = token.to_owned();
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.claim(&token)
                })
                .await
            }
        }
    }
    pub async fn finish(&self, id: &str) -> Result<(), InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.finish(id).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let id = id.to_owned();
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.finish(&id)
                })
                .await
            }
        }
    }
    pub async fn revoke(&self, tenant: &str, id: &str) -> Result<(), InvitationError> {
        match &*self.inner {
            Backend::Postgres(s) => s.revoke(tenant, id).await,
            Backend::Local { store: s, lease } => {
                let s = s.clone();
                let lease = Arc::clone(lease);
                let (tenant, id) = (tenant.to_owned(), id.to_owned());
                blocking(LOCAL_LIMIT, move || {
                    let _lease = lease;
                    s.revoke(&tenant, &id)
                })
                .await
            }
        }
    }
}
#[cfg(test)]
mod tests;
