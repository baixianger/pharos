//! Better Auth integration backed by a separately managed private identity database.
//!
//! This module is feature gated. A database connection alone does not authenticate a user;
//! principals passed to the membership adapter must come from a verified session.

mod checked_identity;
mod invitation_ledger;
mod sqlite_to_pg;
pub use sqlite_to_pg::{IdentityMigrationReport, migrate_sqlite_identity};
pub mod local_atomic;
pub mod invitations;
pub use invitation_ledger::InvitationLedger;
mod coordinator;
mod entry;
mod held_source;
mod held_target;
#[cfg(test)]
mod postgres_catalog_probe;
mod postgres_schema;
mod postgres_store;
mod public_maintenance;
mod restore_compare;
pub use public_maintenance::{
    OfflineIdentityMigration, OfflineMigrationCancellation, OfflineMigrationError,
    OfflineMigrationStatus,
};
#[cfg(test)]
mod postgres_store_tests;
#[cfg(any(test, feature = "superagent-test"))]
mod postgres_trace_tests;
#[cfg(test)]
mod postgres_v2_catalog_tests;
#[cfg(any(test, feature = "superagent-test"))]
pub(crate) use postgres_trace_tests::SecretGuard as PgSecretGuard;
pub(crate) mod schema;
mod store;
pub use checked_identity::{CheckedIdentity, IdentityCapabilityError};

use axum::extract::FromRequestParts;
use axum::http::{HeaderMap, Request};
use better_auth::integrations::axum::OptionalSession;
use better_auth::plugins::organization::{OrganizationConfig, OrganizationTeamsConfig};
use better_auth::plugins::{
    DeviceAuthorizationPlugin, EmailPasswordPlugin, OrganizationPlugin, SessionManagementPlugin,
};
use better_auth::prelude::{AuthSession, AuthUser};
use better_auth::seaorm::SeaOrmStore;
use better_auth::seaorm::sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect,
};
use better_auth::{AuthConfig, BetterAuth};
pub use postgres_store::{PgIdentityError, PgIdentityStore};
pub(crate) use postgres_store::{connect as control_connect, validate_app as control_validate_app};
pub use schema::AppAuthSchema as IdentitySchema;
use schema::member;
use std::sync::Arc;
pub use store::IdentityStore;
pub(crate) use store::IdentityGateDenied;
pub type IdentityAuth = Arc<BetterAuth<IdentitySchema>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignupPolicy {
    Disabled,
    /// Only for an isolated operator bootstrap or synthetic fixture.
    BootstrapOnly,
}

/// Resolve a principal through the framework's session extractor. A missing or
/// invalid session is anonymous; store failures remain errors and fail closed.
pub async fn authenticate_headers(
    auth: &IdentityAuth,
    headers: &HeaderMap,
) -> Result<Option<String>, axum::http::StatusCode> {
    Ok(authenticate_headers_profile(auth, headers).await?.map(|(id, _)| id))
}

/// Return the authenticated user's own name, never a caller-selected profile.
pub async fn authenticate_headers_profile(
    auth: &IdentityAuth,
    headers: &HeaderMap,
) -> Result<Option<(String, Option<String>)>, axum::http::StatusCode> {
    if headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count()
        > 1
    {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    if headers.contains_key(axum::http::header::COOKIE)
        && headers.contains_key(axum::http::header::AUTHORIZATION)
    {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    if let Some(value) = headers.get(axum::http::header::AUTHORIZATION) {
        let value = value
            .to_str()
            .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
        if value
            .split_ascii_whitespace()
            .nth(1)
            .is_some_and(|token| token.starts_with("phn1_"))
        {
            return Ok(None);
        }
    }
    let (mut parts, _) = Request::new(()).into_parts();
    parts.headers = headers.clone();
    let OptionalSession(session) =
        OptionalSession::<IdentitySchema>::from_request_parts(&mut parts, auth)
            .await
            .map_err(|response| response.status())?;
    match session {
        Some(session) => Ok(Some((
            session
                .user
                .id()
                .typed()
                .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?
                .to_string(),
            session.user.name.typed().ok().and_then(Option::as_ref).filter(|name| !name.trim().is_empty()).cloned(),
        ))),
        None => Ok(None),
    }
}

/// Framework-issued identity proof: no token, public constructor, or deserializer.
#[derive(Clone)]
pub struct AuthenticatedSession { principal: String, session_id: String, binding: Arc<std::fs::File> }
impl AuthenticatedSession { pub fn principal(&self) -> &str { &self.principal } }

/// A framework authenticator and the exact checked Local identity store from
/// which it was built. The router must mount `auth()` from this same value.
#[derive(Clone)]
pub struct LocalSessionAuthority { store: IdentityStore, auth: IdentityAuth }
impl LocalSessionAuthority {
    pub async fn new(config:AuthConfig, store:&IdentityStore) -> Result<Self,Box<dyn std::error::Error+Send+Sync>> {
        let checked=CheckedIdentity::from(store.clone());
        let auth=build_auth(config,&checked).await?;
        Ok(Self { store:store.clone(), auth })
    }
    /// Construct from the exact checked Local capability selected by Host.
    pub async fn from_checked(config:AuthConfig, identity:&CheckedIdentity) -> Result<Self,Box<dyn std::error::Error+Send+Sync>> {
        let store=identity.local_store().ok_or_else(||std::io::Error::other("local identity unavailable"))?;
        Self::new(config,store).await
    }
    pub fn auth(&self)->IdentityAuth { self.auth.clone() }
    pub async fn authenticate(&self,headers:&HeaderMap)->Result<Option<AuthenticatedSession>,axum::http::StatusCode> {
        Ok(extract_bound_session(&self.auth,headers).await?.map(|(principal,session_id)|AuthenticatedSession { principal,session_id,binding:self.store.identity_binding() }))
    }
    pub(crate) fn store(&self)->&IdentityStore { &self.store }
}

async fn extract_bound_session(
    auth: &IdentityAuth,
    headers: &HeaderMap,
) -> Result<Option<(String,String)>, axum::http::StatusCode> {
    if headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count()
        > 1
    {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    if headers.contains_key(axum::http::header::COOKIE)
        && headers.contains_key(axum::http::header::AUTHORIZATION)
    {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    if let Some(value) = headers.get(axum::http::header::AUTHORIZATION) {
        let value = value
            .to_str()
            .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
        if value
            .split_ascii_whitespace()
            .nth(1)
            .is_some_and(|token| token.starts_with("phn1_"))
        {
            return Ok(None);
        }
    }
    let (mut parts, _) = Request::new(()).into_parts();
    parts.headers = headers.clone();
    let OptionalSession(session) =
        OptionalSession::<IdentitySchema>::from_request_parts(&mut parts, auth)
            .await
            .map_err(|response| response.status())?;
    match session {
        Some(session) => Ok(Some((
            session.user.id().typed().map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?.to_string(),
            session.session.id().typed().map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?.to_string(),
        ))),
        None => Ok(None),
    }
}

/// An authenticated PostgreSQL session, bound to the checked pool from which
/// the framework was constructed. It contains no bearer token.
#[derive(Clone)]
pub struct PgAuthenticatedSession { principal:String, session_id:String, binding:Arc<()> }
impl PgAuthenticatedSession {
    pub fn principal(&self)->&str { &self.principal }
    pub(crate) fn session_id(&self)->&str { &self.session_id }
    pub(crate) fn matches(&self,store:&PgIdentityStore)->bool { Arc::ptr_eq(&self.binding,&store.identity_binding()) }
}
/// Owns a framework instance and the exact checked PostgreSQL pool used by it.
#[derive(Clone)]
pub struct PgSessionAuthority { store:PgIdentityStore,auth:IdentityAuth }
impl PgSessionAuthority {
    pub async fn new(config:AuthConfig,store:&PgIdentityStore)->Result<Self,Box<dyn std::error::Error+Send+Sync>> {
        let checked=CheckedIdentity::from(store.clone());let auth=build_auth(config,&checked).await?;
        Ok(Self {store:store.clone(),auth})
    }
    /// Bootstrap-only construction: the caller must revoke this session afterwards.
    pub(crate) async fn with_policy(config:AuthConfig,store:&PgIdentityStore,signup:SignupPolicy)->Result<Self,Box<dyn std::error::Error+Send+Sync>> {
        let checked=CheckedIdentity::from(store.clone());let auth=build_auth_with_policy(config,&checked,signup).await?;
        Ok(Self {store:store.clone(),auth})
    }
    pub fn auth(&self)->IdentityAuth {self.auth.clone()}
    pub fn checked_store(&self)->PgIdentityStore {self.store.clone()}
    pub async fn authenticate(&self,headers:&HeaderMap)->Result<Option<PgAuthenticatedSession>,axum::http::StatusCode> {
        Ok(extract_bound_session(&self.auth,headers).await?.map(|(principal,session_id)|PgAuthenticatedSession{principal,session_id,binding:self.store.identity_binding()}))
    }
}

/// Constructs the framework over a validated identity store.
pub async fn build_auth(
    config: AuthConfig,
    store: &CheckedIdentity,
) -> Result<IdentityAuth, Box<dyn std::error::Error + Send + Sync>> {
    build_auth_with_policy(config, store, SignupPolicy::Disabled).await
}

pub async fn build_auth_with_policy(
    config: AuthConfig,
    store: &CheckedIdentity,
    signup: SignupPolicy,
) -> Result<IdentityAuth, Box<dyn std::error::Error + Send + Sync>> {
    store
        .build_auth(config, signup)
        .await
        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)
}

async fn build_auth_from_checked_database(
    mut config: AuthConfig,
    database: DatabaseConnection,
    signup: SignupPolicy,
) -> Result<IdentityAuth, Box<dyn std::error::Error + Send + Sync>> {
    config.session.bearer = Some(better_auth::config::BearerConfig {
        require_signature: false,
    });
    let store = SeaOrmStore::<IdentitySchema>::new(config.clone(), database)
        .with_organization_schema::<schema::AppOrganizationSchema>()
        .with_plugin_schema::<schema::AppPluginSchema>();
    let organization = OrganizationPlugin::with_config(OrganizationConfig {
        teams: OrganizationTeamsConfig {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    });
    Ok(Arc::new(
        BetterAuth::<IdentitySchema>::new(config)
            .store(store)
            .plugin(EmailPasswordPlugin::new().enable_signup(signup == SignupPolicy::BootstrapOnly))
            .plugin(SessionManagementPlugin::new())
            .plugin(organization)
            .plugin(
                DeviceAuthorizationPlugin::new()
                    .verification_uri("/device")
                    .validate_client(|id| async move { Ok(id == "pharos-cli") }),
            )
            .build()
            .await?,
    ))
}

/// Reads the framework's authoritative membership table on every call.
#[derive(Clone)]
pub struct IdentityMembership {
    database: DatabaseConnection,
    identity: CheckedIdentity,
}

impl IdentityMembership {
    pub fn new(store: &CheckedIdentity) -> Self {
        Self {
            database: store.database(),
            identity: store.clone(),
        }
    }
    pub(crate) fn matches_checked_store(&self, store: &CheckedIdentity) -> bool {
        self.identity.same_checked_store(store)
    }

    async fn exact_member(
        &self,
        principal: &str,
        organization: &str,
    ) -> Result<Option<member::Model>, IdentityCapabilityError> {
        let mut rows = member::Entity::find()
            .filter(member::Column::UserId.eq(principal))
            .filter(member::Column::OrganizationId.eq(organization))
            .limit(2)
            .all(&self.database)
            .await
            .map_err(|_| IdentityCapabilityError)?;
        if rows.len() > 1 {
            return Err(IdentityCapabilityError);
        }
        Ok(rows.pop())
    }

    /// Live role from the framework's authoritative membership record.
    pub async fn role(
        &self,
        principal: &str,
        organization: &str,
    ) -> Result<Option<String>, IdentityCapabilityError> {
        Ok(self
            .exact_member(principal, organization)
            .await?
            .map(|row| row.role))
    }
}

impl crate::tenant_access::MembershipAuthority for IdentityMembership {
    type Error = IdentityCapabilityError;
    async fn membership_role(
        &self,
        principal: &str,
        organization: &str,
    ) -> Result<Option<String>, Self::Error> {
        self.role(principal, organization).await
    }

    async fn membership_id(
        &self,
        principal: &str,
        organization: &str,
    ) -> Result<Option<String>, Self::Error> {
        Ok(self
            .exact_member(principal, organization)
            .await?
            .map(|row| row.id))
    }

    async fn organizations_for(&self, principal: &str) -> Result<Vec<String>, Self::Error> {
        let rows = member::Entity::find()
            .filter(member::Column::UserId.eq(principal))
            .all(&self.database)
            .await
            .map_err(|_| IdentityCapabilityError)?;
        let mut seen = std::collections::HashSet::new();
        let mut organizations = Vec::with_capacity(rows.len());
        for row in rows {
            if !seen.insert(row.organization_id.clone()) {
                return Err(IdentityCapabilityError);
            }
            organizations.push(row.organization_id);
        }
        Ok(organizations)
    }

    async fn is_member(&self, principal: &str, organization: &str) -> Result<bool, Self::Error> {
        Ok(self.exact_member(principal, organization).await?.is_some())
    }
}

#[cfg(test)]
mod v1_fixture_seed;
