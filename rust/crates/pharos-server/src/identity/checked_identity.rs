//! An identity capability constructed only from a validated store.
use super::{IdentityMembership, IdentityStore, PgIdentityStore, schema};
use better_auth::seaorm::sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};

#[derive(Clone)]
pub struct CheckedIdentity {
    inner: CheckedIdentityInner,
}
#[derive(Clone)]
enum CheckedIdentityInner {
    Sqlite(IdentityStore),
    Postgres(PgIdentityStore),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdentityCapabilityError;
impl std::fmt::Display for IdentityCapabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("identity unavailable")
    }
}
impl std::error::Error for IdentityCapabilityError {}
impl From<IdentityStore> for CheckedIdentity {
    fn from(store: IdentityStore) -> Self {
        Self {
            inner: CheckedIdentityInner::Sqlite(store),
        }
    }
}
impl From<PgIdentityStore> for CheckedIdentity {
    fn from(store: PgIdentityStore) -> Self {
        Self {
            inner: CheckedIdentityInner::Postgres(store),
        }
    }
}
impl CheckedIdentity {
    /// A checked v3 Local identity must never be paired with the old separate
    /// invitations.sqlite writer. PostgreSQL and existing Local v2 return false.
    pub fn requires_atomic_local_invitations(&self)->bool {
        matches!(&self.inner,CheckedIdentityInner::Sqlite(store) if store.invitation_v3())
    }
    pub(crate) fn same_checked_store(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (CheckedIdentityInner::Sqlite(a), CheckedIdentityInner::Sqlite(b)) => a.same_instance(b),
            (CheckedIdentityInner::Postgres(a), CheckedIdentityInner::Postgres(b)) =>
                std::sync::Arc::ptr_eq(&a.identity_binding(), &b.identity_binding()),
            _ => false,
        }
    }
    pub(crate) fn local_store(&self) -> Option<&IdentityStore> {
        match &self.inner { CheckedIdentityInner::Sqlite(store) => Some(store), _ => None }
    }
    pub(super) fn database(&self) -> DatabaseConnection {
        match &self.inner {
            CheckedIdentityInner::Sqlite(s) => s.database(),
            CheckedIdentityInner::Postgres(s) => s.database(),
        }
    }
    pub async fn build_auth(
        &self,
        config: better_auth::AuthConfig,
        policy: super::SignupPolicy,
    ) -> Result<super::IdentityAuth, IdentityCapabilityError> {
        super::build_auth_from_checked_database(config, self.database(), policy)
            .await
            .map_err(|_| IdentityCapabilityError)
    }
    pub fn memberships(&self) -> IdentityMembership {
        IdentityMembership::new(self)
    }
    pub async fn organization_exists(&self, id: &str) -> Result<bool, IdentityCapabilityError> {
        Ok(schema::organization::Entity::find_by_id(id)
            .one(&self.database())
            .await
            .map_err(|_| IdentityCapabilityError)?
            .is_some())
    }
    pub async fn user_email(&self, id: &str) -> Result<Option<String>, IdentityCapabilityError> {
        Ok(schema::user::Entity::find_by_id(id)
            .one(&self.database())
            .await
            .map_err(|_| IdentityCapabilityError)?
            .and_then(|r| r.email))
    }
    pub async fn user_id_for_email(
        &self,
        email: &str,
    ) -> Result<Option<String>, IdentityCapabilityError> {
        Ok(schema::user::Entity::find()
            .filter(schema::user::Column::Email.eq(email))
            .one(&self.database())
            .await
            .map_err(|_| IdentityCapabilityError)?
            .map(|r| r.id))
    }
    pub async fn invitation_status(
        &self,
        id: &str,
    ) -> Result<Option<String>, IdentityCapabilityError> {
        Ok(schema::invitation::Entity::find_by_id(id)
            .one(&self.database())
            .await
            .map_err(|_| IdentityCapabilityError)?
            .map(|r| r.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use better_auth::{AuthConfig, prelude::HttpMethod, server_api::EndpointInput};

    #[tokio::test]
    async fn checked_stores_are_isolated_and_errors_are_not_absence() {
        let parent = tempfile::tempdir().unwrap();
        let a = parent.path().join("a");
        let b = parent.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let first = CheckedIdentity::from(
            IdentityStore::initialize(a.join("identity.sqlite"))
                .await
                .unwrap(),
        );
        let second = CheckedIdentity::from(
            IdentityStore::initialize(b.join("identity.sqlite"))
                .await
                .unwrap(),
        );
        let auth = first
            .build_auth(
                AuthConfig::new("0123456789abcdef0123456789abcdef")
                    .base_url("http://localhost:12345".to_owned())
                    .base_path("/auth"),
                super::super::SignupPolicy::BootstrapOnly,
            )
            .await
            .unwrap();
        let response = auth.call_endpoint(HttpMethod::Post, "/sign-up/email", EndpointInput {
            body: Some(serde_json::json!({"email":"checked-fixture@example.invalid","name":"Fixture","password":"synthetic-password-123"})), ..Default::default()
        }).await.unwrap();
        let body = response.body.json().unwrap().unwrap();
        let id = body["user"]["id"].as_str().unwrap();
        assert_eq!(
            first
                .user_id_for_email("checked-fixture@example.invalid")
                .await
                .unwrap()
                .as_deref(),
            Some(id)
        );
        assert_eq!(
            first.user_email(id).await.unwrap().as_deref(),
            Some("checked-fixture@example.invalid")
        );
        assert_eq!(
            second
                .user_id_for_email("checked-fixture@example.invalid")
                .await
                .unwrap(),
            None
        );
        assert_eq!(second.user_email(id).await.unwrap(), None);
        assert!(!second.organization_exists("missing").await.unwrap());
        assert_eq!(second.invitation_status("missing").await.unwrap(), None);
        second.database().close().await.unwrap();
        assert_eq!(
            second.user_id_for_email("missing@example.invalid").await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            second.user_email("missing").await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            second.organization_exists("missing").await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            second.invitation_status("missing").await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            second.memberships().role("missing", "missing").await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            first
                .user_id_for_email("checked-fixture@example.invalid")
                .await
                .unwrap()
                .as_deref(),
            Some(id)
        );
    }
    #[tokio::test]
    async fn duplicate_membership_fails_closed_and_recovers_after_removal() {
        use crate::tenant_access::MembershipAuthority;
        use better_auth::seaorm::sea_orm::{ActiveModelTrait, ActiveValue::Set, IntoActiveModel};
        use std::collections::HashMap;

        let parent = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let identity = CheckedIdentity::from(
            IdentityStore::initialize(parent.path().join("identity.sqlite"))
                .await
                .unwrap(),
        );
        let auth = identity
            .build_auth(
                AuthConfig::new("0123456789abcdef0123456789abcdef")
                    .base_url("http://localhost:12345".to_owned())
                    .base_path("/auth"),
                super::super::SignupPolicy::BootstrapOnly,
            )
            .await
            .unwrap();
        let signup = auth.call_endpoint(HttpMethod::Post, "/sign-up/email", EndpointInput {
            body: Some(serde_json::json!({"email":"duplicate-fixture@example.invalid","name":"Fixture","password":"synthetic-password-123"})),
            ..Default::default()
        }).await.unwrap();
        let body = signup.body.json().unwrap().unwrap();
        let user = body["user"]["id"].as_str().unwrap().to_owned();
        let cookie = signup
            .headers
            .get_all("set-cookie")
            .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
            .unwrap()
            .to_owned();
        let mut orgs = Vec::new();
        for slug in ["duplicate-fixture-a", "duplicate-fixture-b"] {
            let response = auth
                .call_endpoint(
                    HttpMethod::Post,
                    "/organization/create",
                    EndpointInput {
                        headers: Some(HashMap::from([("cookie".into(), cookie.clone())])),
                        body: Some(serde_json::json!({"name":slug,"slug":slug})),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            orgs.push(
                response.body.json().unwrap().unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        let membership = identity.memberships();
        let original_id = membership
            .membership_id(&user, &orgs[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            membership.role(&user, &orgs[0]).await.unwrap().as_deref(),
            Some("owner")
        );
        assert!(membership.is_member(&user, &orgs[0]).await.unwrap());
        let mut initial = membership.organizations_for(&user).await.unwrap();
        initial.sort();
        let mut expected = orgs.clone();
        expected.sort();
        assert_eq!(initial, expected);
        assert_eq!(membership.role("missing", &orgs[0]).await.unwrap(), None);
        assert!(!membership.is_member("missing", &orgs[0]).await.unwrap());

        let db = identity.database();
        let original = schema::member::Entity::find_by_id(&original_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut duplicate = original.into_active_model();
        duplicate.id = Set("synthetic-duplicate-member".to_owned());
        duplicate.role = Set("member".to_owned());
        duplicate.insert(&db).await.unwrap();
        assert_eq!(
            membership.role(&user, &orgs[0]).await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            membership.membership_id(&user, &orgs[0]).await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            membership.is_member(&user, &orgs[0]).await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            membership.organizations_for(&user).await,
            Err(IdentityCapabilityError)
        );
        assert_eq!(
            membership.role(&user, &orgs[1]).await.unwrap().as_deref(),
            Some("owner")
        );
        assert_eq!(
            schema::member::Entity::delete_by_id("synthetic-duplicate-member")
                .exec(&db)
                .await
                .unwrap()
                .rows_affected,
            1
        );
        assert_eq!(
            membership.role(&user, &orgs[0]).await.unwrap().as_deref(),
            Some("owner")
        );
        assert_eq!(
            membership
                .membership_id(&user, &orgs[0])
                .await
                .unwrap()
                .as_deref(),
            Some(original_id.as_str())
        );
        assert!(membership.is_member(&user, &orgs[0]).await.unwrap());
        let mut restored = membership.organizations_for(&user).await.unwrap();
        restored.sort();
        assert_eq!(restored, expected);
    }
}
