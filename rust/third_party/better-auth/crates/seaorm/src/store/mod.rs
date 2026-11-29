//! SeaORM-backed persistence implementation for built-in auth tables.

mod accounts;
mod api_key_numbers;
mod api_keys;
mod bundled_schema;
mod create_readback;
mod db_error;
mod device_code_consume;
mod device_code_fields;
mod device_code_transactions;
mod device_codes;
pub mod entities;
mod field_output;
#[cfg(test)]
mod history_tests;
mod id_filter;
mod identity_schema;
mod instrumentation;
mod invitations;
mod invitation_receipt;
mod joins;
mod jwks;
mod member_user_join;
mod members;
mod migrator;
mod model_names;
mod organization_extensions;
mod organization_joins;
mod organization_models;
mod organization_parent_joins;
pub(crate) use organization_models::record_fields as organization_record_fields;
mod organization_roles;
mod organizations;
mod pagination;
mod passkeys;
mod plugin_models;
mod plugin_records;
mod plugin_rows;
mod rate_limits;
pub(crate) mod record_bindings;
mod record_write;
mod runtime;
mod schema_preflight;
mod session_delete;
mod session_output;
mod session_write;
mod sessions;
#[cfg(test)]
mod shared_column_tests;
mod team_capacity;
mod team_details;
mod team_invitation;
mod team_member_fields;
mod team_member_joins;
mod team_member_schema;
mod teams;
mod transaction_hooks;
mod two_factor;
mod two_factor_security;
mod updates;
mod user_column_defaults;
mod user_delete;
mod user_output;
#[cfg(test)]
mod user_verification_tests;
mod users;
mod value_filter;
mod verification_fields;
mod verifications;
mod wallets;

#[doc(hidden)]
pub mod __private_test_support {
    pub mod bundled_schema {
        pub use super::super::bundled_schema::BundledSchema;
    }

    pub mod migrator {
        pub use super::super::migrator::{AuthMigrator, run_migrations};
    }
}

use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use better_auth_core::store::{
    AuthTransaction, BoxedTransactionValue, TransactionStore, TransactionWork,
};
pub(crate) use db_error::map_db_err;
use sea_orm::{DatabaseConnection, DbErr, TransactionTrait};

use crate::config::AuthConfig;
use crate::error::{AuthError, AuthResult};
use crate::hooks::{SeaOrmHookContext, SeaOrmHooks, current_request_hook_context};
use crate::schema::{AuthSchema, SeaOrmAccountModel, SeaOrmSessionModel, SeaOrmUserModel};

pub struct SeaOrmStore<
    S: AuthSchema,
    O: crate::SeaOrmOrganizationSchema = crate::OrganizationModels,
    P: crate::SeaOrmPluginSchema = crate::PluginModels,
> {
    config: Arc<AuthConfig>,
    model_fields: better_auth_core::plugin_runtime::ModelFields,
    db: DatabaseConnection,
    schema_revision: Arc<std::sync::atomic::AtomicU64>,
    invitation_binding: better_auth_core::store::InvitationStoreBinding,
    hooks: Vec<Arc<dyn SeaOrmHooks<S>>>,
    organization_fields:
        Arc<std::sync::RwLock<better_auth_core::organization_fields::OrganizationFields>>,
    _schema: PhantomData<(S, O, P)>,
}

impl<S: AuthSchema, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema> Clone
    for SeaOrmStore<S, O, P>
{
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            model_fields: self.model_fields.clone(),
            db: self.db.clone(),
            schema_revision: self.schema_revision.clone(),
            invitation_binding: self.invitation_binding.clone(),
            hooks: self.hooks.clone(),
            organization_fields: self.organization_fields.clone(),
            _schema: PhantomData,
        }
    }
}

impl<S: AuthSchema> SeaOrmStore<S> {
    /// Construct a store with bundled organization models.
    pub fn new(config: impl Into<Arc<AuthConfig>>, db: DatabaseConnection) -> Self {
        Self {
            config: config.into(),
            model_fields: Default::default(),
            db,
            schema_revision: Default::default(),
            invitation_binding: better_auth_core::store::InvitationStoreBinding::new_for_adapter(),
            hooks: Vec::new(),
            organization_fields: Arc::new(std::sync::RwLock::new(
                better_auth_core::organization_fields::OrganizationFields::default().into_storage(),
            )),
            _schema: PhantomData,
        }
    }
}

impl<S: AuthSchema, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema>
    SeaOrmStore<S, O, P>
{
    /// Invalidate checks after application-owned schema changes, including partially failed migrations.
    /// Clones of this store share invalidation; separately constructed stores do not.
    /// Direct SQL does not trigger invalidation automatically.
    pub fn invalidate_schema_check(&self) {
        let _previous = self
            .schema_revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Bind application-owned organization models while retaining core auth models and hooks.
    pub fn with_organization_schema<T: crate::SeaOrmOrganizationSchema>(
        self,
    ) -> SeaOrmStore<S, T, P> {
        SeaOrmStore {
            config: self.config,
            model_fields: self.model_fields,
            db: self.db,
            schema_revision: self.schema_revision,
            invitation_binding: self.invitation_binding,
            hooks: self.hooks,
            organization_fields: self.organization_fields,
            _schema: PhantomData,
        }
    }

    /// Bind application-owned plugin models while retaining core and organization models.
    pub fn with_plugin_schema<T: crate::SeaOrmPluginSchema>(self) -> SeaOrmStore<S, O, T> {
        SeaOrmStore {
            config: self.config,
            model_fields: self.model_fields,
            db: self.db,
            schema_revision: self.schema_revision,
            invitation_binding: self.invitation_binding,
            hooks: self.hooks,
            organization_fields: self.organization_fields,
            _schema: PhantomData,
        }
    }

    pub(crate) fn organization_fields(
        &self,
    ) -> AuthResult<better_auth_core::organization_fields::OrganizationFields> {
        self.organization_fields
            .read()
            .map(|fields| fields.clone())
            .map_err(|error| AuthError::internal(error.to_string()))
    }

    pub fn with_hooks(mut self, hooks: Vec<Arc<dyn SeaOrmHooks<S>>>) -> Self {
        self.hooks = hooks;
        self
    }

    pub fn hook<H: SeaOrmHooks<S> + 'static>(mut self, hook: H) -> Self {
        self.hooks.push(Arc::new(hook));
        self
    }

    pub fn connection(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn config(&self) -> &Arc<AuthConfig> {
        &self.config
    }

    fn readback_scope(
        &self,
        tx: Option<HookTransaction<'_, S>>,
    ) -> create_readback::ReadbackScope<'_> {
        if tx.is_some() {
            create_readback::ReadbackScope::Transaction
        } else {
            create_readback::ReadbackScope::Direct(self.connection())
        }
    }

    pub(crate) fn hooks(&self) -> &[Arc<dyn SeaOrmHooks<S>>] {
        &self.hooks
    }

    pub(crate) fn hook_context<'a>(
        &'a self,
        tx: Option<HookTransaction<'a, S>>,
    ) -> SeaOrmHookContext<'a, S> {
        SeaOrmHookContext {
            config: self.config.as_ref(),
            db: &self.db,
            tx: tx.map(|(raw, _)| raw),
            transaction: tx.map(|(_, store)| store),
            request: current_request_hook_context(),
        }
    }

    pub async fn test_connection(&self) -> Result<(), DbErr> {
        self.db.ping().await
    }
}

type HookTransaction<'a, S> = (&'a crate::TransactionConnection, &'a dyn AuthTransaction<S>);

struct SeaOrmTransaction<
    S: AuthSchema,
    O: crate::SeaOrmOrganizationSchema,
    P: crate::SeaOrmPluginSchema,
> {
    store: SeaOrmStore<S, O, P>,
    tx: crate::TransactionConnection,
    effects: std::sync::Weak<Mutex<Vec<transaction_hooks::PendingEffect>>>,
    invitation_mode: bool,
}

impl<S: AuthSchema, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema>
    SeaOrmTransaction<S, O, P>
{
    async fn begin_invitation(
        parent: &SeaOrmStore<S, O, P>,
        effects: &Arc<Mutex<Vec<transaction_hooks::PendingEffect>>>,
    ) -> AuthResult<Self> {
        use sea_orm::{ConnectionTrait, DbBackend, SqliteTransactionMode, TransactionOptions};
        if !parent.hooks().is_empty() {
            return Err(better_auth_core::AuthError::config("Transactional invitation database hooks unsupported"));
        }
        let sqlite_transaction_mode = match parent.db.get_database_backend() {
            DbBackend::Sqlite => Some(SqliteTransactionMode::Immediate),
            DbBackend::Postgres => None,
            _ => return Err(better_auth_core::AuthError::config("Transactional invitation backend unsupported")),
        };
        let tx = parent.db.begin_with_options(TransactionOptions { sqlite_transaction_mode, ..Default::default() }).await.map_err(map_db_err)?;
        let mut store = parent.clone();
        store.model_fields = parent.model_fields.fresh_runtime();
        Ok(Self { store, tx: crate::TransactionConnection::new(tx), effects: Arc::downgrade(effects), invitation_mode: true })
    }

    async fn begin(
        parent: &SeaOrmStore<S, O, P>,
        effects: &Arc<Mutex<Vec<transaction_hooks::PendingEffect>>>,
    ) -> AuthResult<Self> {
        let tx = crate::TransactionConnection::new(parent.db.begin().await.map_err(map_db_err)?);
        let mut store = parent.clone();
        store.model_fields = parent.model_fields.fresh_runtime();
        Ok(Self {
            store,
            tx,
            effects: Arc::downgrade(effects),
            invitation_mode: false,
        })
    }
}

#[async_trait]
impl<S, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema> AuthTransaction<S>
    for SeaOrmTransaction<S, O, P>
where
    S: AuthSchema,
    S::User: SeaOrmUserModel,
    S::Account: SeaOrmAccountModel,
    S::Session: SeaOrmSessionModel,
    S::Verification: crate::schema::SeaOrmVerificationModel,
{
    fn invitation_binding(&self) -> Option<better_auth_core::store::InvitationStoreBinding> {
        self.invitation_mode.then(|| self.store.invitation_binding.clone())
    }
    async fn invite_lock_authority(
        &self,
        session: &better_auth_core::FieldValue,
        user: &better_auth_core::FieldValue,
        organization: &better_auth_core::FieldValue,
        membership: &better_auth_core::FieldValue,
    ) -> AuthResult<()> {
        use better_auth_core::entity::AuthSession;
        use better_auth_core::store::schema::EntityRole;
        use sea_orm::{ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, QuerySelect, Statement};
        use sea_orm::sea_query::LockType;

        if !self.invitation_mode {
            return Err(AuthError::config("Invitation transaction unsupported"));
        }
        let backend = self.tx.get_database_backend();
        if !matches!(backend, DbBackend::Sqlite | DbBackend::Postgres) {
            return Err(AuthError::config("Invitation transaction backend unsupported"));
        }
        // Restrict this bounded transaction mode to the validated standard
        // identity table names. Application receipt storage is checked by the
        // separate Local receipt methods, not by generic invitation operations.
        use crate::SeaOrmOrganizationModel;
        use sea_orm::{EntityName, IdenStatic};
        let organization_entity = <<O::Organization as SeaOrmOrganizationModel>::Entity as Default>::default();
        let member_entity = <<O::Member as SeaOrmOrganizationModel>::Entity as Default>::default();
        let invitation_entity = <<O::Invitation as SeaOrmOrganizationModel>::Entity as Default>::default();
        let session_entity = <<S::Session as SeaOrmSessionModel>::Entity as Default>::default();
        if organization_entity.table_name() != "organization" || member_entity.table_name() != "member"
            || invitation_entity.table_name() != "invitation"
            || session_entity.table_name() != "session"
            || O::Organization::column("id")?.as_str() != "id"
            || O::Member::column("id")?.as_str() != "id"
            || O::Member::column("organizationId")?.as_str() != "organizationId"
            || O::Member::column("userId")?.as_str() != "userId"
            || O::Member::column("role")?.as_str() != "role"
            || <S::Session as SeaOrmSessionModel>::id_column().as_str() != "id"
            || <S::Session as SeaOrmSessionModel>::user_id_column().as_str() != "userId"
            || <S::Session as SeaOrmSessionModel>::expires_at_column().as_str() != "expiresAt"
        { return Err(AuthError::config("Unsupported invitation identity schema")); }
        let allowed_schema = if backend == DbBackend::Postgres { "pharos_identity" } else { "main" };
        if [organization_entity.schema_name(), member_entity.schema_name(), invitation_entity.schema_name(),session_entity.schema_name()]
            .into_iter().flatten().any(|schema| schema != allowed_schema) {
            return Err(AuthError::config("Unsupported invitation identity namespace"));
        }
        if backend == DbBackend::Postgres {
            // Hold relation locks through the transaction so catalog evidence
            // cannot be invalidated by concurrent DDL after the check.
            self.tx.execute_unprepared("LOCK TABLE pharos_identity.organization, pharos_identity.member, pharos_identity.session, pharos_identity.invitation IN ACCESS SHARE MODE").await.map_err(map_db_err)?;
            let sql = r#"SELECT
              COALESCE(to_regclass('organization') = to_regclass('pharos_identity.organization'), false)
              AND COALESCE(to_regclass('member') = to_regclass('pharos_identity.member'), false)
              AND COALESCE(to_regclass('session') = to_regclass('pharos_identity.session'), false)
              AND COALESCE(to_regclass('invitation') = to_regclass('pharos_identity.invitation'), false)
              AND EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c
                WHERE c.conrelid = 'pharos_identity.member'::regclass AND c.contype = 'f'
                  AND c.confrelid = 'pharos_identity.organization'::regclass
                  AND c.convalidated AND c.conenforced AND NOT c.condeferrable
                  AND c.conkey = ARRAY[(SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.conrelid AND a.attname='organizationId' AND NOT a.attisdropped)]::smallint[]
                  AND c.confkey = ARRAY[(SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.confrelid AND a.attname='id' AND NOT a.attisdropped)]::smallint[])
              AND EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c
                WHERE c.conrelid = 'pharos_identity.member'::regclass AND c.contype = 'u'
                  AND c.convalidated AND c.conenforced AND NOT c.condeferrable
                  AND c.conkey = ARRAY[(SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.conrelid AND a.attname='organizationId' AND NOT a.attisdropped),
                    (SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.conrelid AND a.attname='userId' AND NOT a.attisdropped)]::smallint[])
              AND EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c
                JOIN pg_catalog.pg_index i ON i.indexrelid=c.conindid
                WHERE c.conrelid='pharos_identity.member'::regclass AND c.contype='u'
                  AND c.convalidated AND c.conenforced AND NOT c.condeferrable
                  AND i.indisunique AND i.indisvalid AND i.indisready AND i.indislive AND i.indimmediate
                  AND i.indpred IS NULL AND i.indexprs IS NULL
                  AND c.conkey = ARRAY[(SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.conrelid AND a.attname='organizationId' AND a.attnotnull AND NOT a.attisdropped),
                    (SELECT a.attnum FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.conrelid AND a.attname='userId' AND a.attnotnull AND NOT a.attisdropped)]::smallint[])
              AND pg_catalog.has_table_privilege(current_user, 'pharos_identity.organization', 'UPDATE')
              AND pg_catalog.has_table_privilege(current_user, 'pharos_identity.session', 'SELECT')
              AND pg_catalog.has_table_privilege(current_user, 'pharos_identity.member', 'SELECT') AS valid"#;
            let row = self.tx.query_one_raw(Statement::from_string(backend, sql.to_owned())).await.map_err(map_db_err)?
                .ok_or_else(|| AuthError::config("Invitation identity catalog unavailable"))?;
            let valid: bool = row.try_get("", "valid").map_err(map_db_err)?;
            if !valid { return Err(AuthError::config("Unsupported invitation identity catalog")); }
        } else {
            // Unqualified SQLite entity names must resolve in main, not a
            // temporary schema that could shadow the trusted identity tables.
            let sql = "SELECT (SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('organization','member','session','invitation')) = 4 AND NOT EXISTS (SELECT 1 FROM sqlite_temp_master WHERE name IN ('organization','member','session','invitation')) AS valid";
            let row = self.tx.query_one_raw(Statement::from_string(backend, sql.to_owned())).await.map_err(map_db_err)?
                .ok_or_else(|| AuthError::config("Invitation identity catalog unavailable"))?;
            let valid: i64 = row.try_get("", "valid").map_err(map_db_err)?;
            if valid != 1 { return Err(AuthError::config("Unsupported invitation identity catalog")); }
        }
        // Organization is the per-organization serialization point. SQLite's
        // invitation transaction already holds BEGIN IMMEDIATE; PG locks rows.
        let mut org = plugin_rows::select_all::<organization_models::Entity<O::Organization>>()
            .filter(self.store.organization_field_equals::<O::Organization>(EntityRole::Organization, "id", organization)?)
            .limit(2);
        if backend == DbBackend::Postgres { org = org.lock(LockType::Update); }
        if plugin_rows::all(&self.tx, org).await?.len() != 1 {
            return Err(AuthError::forbidden("Invitation authority unavailable"));
        }
        let session_id = session.as_str().ok_or_else(|| AuthError::config("Unsupported session id"))?;
        let user_id = user.as_str().ok_or_else(|| AuthError::config("Unsupported user id"))?;
        let mut query = <<S::Session as SeaOrmSessionModel>::Entity as EntityTrait>::find()
            .filter(<S::Session as SeaOrmSessionModel>::id_column().eq(<S::Session as SeaOrmSessionModel>::parse_id(session_id)?))
            .filter(<S::Session as SeaOrmSessionModel>::user_id_column().eq(<S::Session as SeaOrmSessionModel>::parse_user_id(user_id)?))
            .limit(2);
        if backend == DbBackend::Postgres { query = query.lock(LockType::Share); }
        let sessions = query.all(&self.tx).await.map_err(map_db_err)?;
        if sessions.len() != 1 || !sessions[0].active() {
            return Err(AuthError::forbidden("Invitation authority unavailable"));
        }
        let mut members = plugin_rows::select_all::<organization_models::Entity<O::Member>>()
            .filter(self.store.organization_fields_equal::<O::Member>(EntityRole::Member, [("organizationId", organization), ("userId", user)])?)
            .limit(2);
        if backend == DbBackend::Postgres { members = members.lock(LockType::Share); }
        let members = plugin_rows::all(&self.tx, members).await?;
        if members.len() != 1 {
            return Err(AuthError::forbidden("Invitation authority unavailable"));
        }
        // Inspect locked physical fields directly: output transforms or plugin
        // callbacks cannot manufacture the rechecked role or member id.
        let locked_id = members[0].value(O::Member::column("id")?.as_str())?;
        let locked_role = members[0].value(O::Member::column("role")?.as_str())?;
        if locked_id != *membership { return Err(AuthError::forbidden("Invitation authority unavailable")); }
        let role = locked_role.as_str().ok_or_else(|| AuthError::forbidden("Invitation authority unavailable"))?;
        if !role.split(',').map(str::trim).any(|value| matches!(value, "owner" | "admin"))
            || !role.split(',').map(str::trim).all(|value| matches!(value, "owner" | "admin" | "member")) {
            return Err(AuthError::forbidden("Invitation authority unavailable"));
        }
        // Read time only after all potentially blocking locks, never from the
        // pre-authenticated snapshot. A nonrepresentable expiry fails closed.
        let sql = match backend {
            DbBackend::Postgres => "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint AS now_ms",
            DbBackend::Sqlite => "SELECT CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) + 1 AS now_ms",
            _ => unreachable!(),
        };
        let row = self.tx.query_one_raw(Statement::from_string(backend, sql.to_owned())).await.map_err(map_db_err)?
            .ok_or_else(|| AuthError::config("Invitation clock unavailable"))?;
        let now_ms: i64 = row.try_get("", "now_ms").map_err(map_db_err)?;
        let expires = sessions[0].expires_at().typed()?.to_datetime()?
            .ok_or_else(|| AuthError::forbidden("Invitation authority unavailable"))?.timestamp_millis();
        if expires <= now_ms { return Err(AuthError::forbidden("Invitation authority unavailable")); }
        Ok(())
    }
    async fn invite_create(&self, input: better_auth_core::CreateInvitation) -> AuthResult<better_auth_core::Invitation> {
        self.store.create_invitation_with_connection(&self.tx, input).await
    }
    async fn invite_pending(&self, organization: &better_auth_core::FieldValue, email: &str) -> AuthResult<Option<better_auth_core::Invitation>> {
        Ok(self.store.pending_invitation_rows(&self.tx, organization, Some(email)).await?.into_iter().next())
    }
    async fn invite_by_id(&self,id:&better_auth_core::FieldValue)->AuthResult<Option<better_auth_core::Invitation>> {
        use better_auth_core::store::schema::EntityRole;
        use sea_orm::ConnectionTrait;
        // This adapter is used only by the Local revoke candidate. PostgreSQL
        // needs its own locked-row/catalog proof before the same API is enabled.
        if !self.invitation_mode || self.tx.get_database_backend()!=sea_orm::DbBackend::Sqlite {
            return Err(AuthError::config("Transactional invitation unavailable"));
        }
        let row=self.store.find_organization_model::<O::Invitation>(&self.tx,EntityRole::Invitation,id).await?;
        match row {
            Some(row)=>organization_models::record::<O::Invitation>(&row,&self.store.organization_fields()?.invitation,
                self.tx.get_database_backend(),(&self.store.model_fields,EntityRole::Invitation)).await.map(Some),
            None=>Ok(None),
        }
    }
    async fn invite_status(&self, id: &better_auth_core::FieldValue, status: better_auth_core::InvitationStatus) -> AuthResult<Option<better_auth_core::Invitation>> {
        self.store.transition_invitation_with_connection(&self.tx, id, None, &status.to_string()).await
    }
    async fn invite_list_roles(&self, organization: &better_auth_core::FieldValue) -> AuthResult<Vec<better_auth_core::OrganizationRole>> {
        self.store.invite_list_roles_with_connection(&self.tx, organization).await
    }
    async fn invite_roles(&self, organization: &better_auth_core::FieldValue, names: &[String]) -> AuthResult<Vec<better_auth_core::OrganizationRole>> {
        self.store.invite_roles_with_connection(&self.tx, organization, names).await
    }
    async fn invite_pending_count(&self, organization: &better_auth_core::FieldValue) -> AuthResult<i64> {
        Ok(self.store.pending_invitation_rows(&self.tx, organization, None).await?.len() as i64)
    }
    async fn invite_expiry(&self, id: &better_auth_core::FieldValue, expires_at: chrono::DateTime<chrono::Utc>) -> AuthResult<better_auth_core::Invitation> {
        self.store.update_organization_model::<O::Invitation>(
            &self.tx,
            better_auth_core::store::schema::EntityRole::Invitation,
            id,
            organization_models::values([("expires_at", better_auth_core::FieldValue::Date(expires_at.into()))]),
            Default::default(),
            &self.store.organization_fields()?.invitation,
        ).await
    }
    async fn invite_receipt_find(&self, session:&better_auth_core::FieldValue, user:&better_auth_core::FieldValue, organization:&better_auth_core::FieldValue, membership:&better_auth_core::FieldValue, tenant:&str, key:&[u8], fingerprint:&[u8]) -> AuthResult<better_auth_core::store::AtomicReceiptRead> {
        self.local_receipt_find(session,user,organization,membership,tenant,key,fingerprint).await
    }
    async fn invite_receipt_insert(&self, session:&better_auth_core::FieldValue, user:&better_auth_core::FieldValue, organization:&better_auth_core::FieldValue, membership:&better_auth_core::FieldValue, receipt:&better_auth_core::store::AtomicInvitationReceipt) -> AuthResult<()> {
        self.local_receipt_insert(session,user,organization,membership,receipt).await
    }
    async fn invite_revoke_target(&self,session:&better_auth_core::FieldValue,user:&better_auth_core::FieldValue,organization:&better_auth_core::FieldValue,membership:&better_auth_core::FieldValue,tenant:&str,id:&str)->AuthResult<better_auth_core::store::AtomicRevokeTarget> {
        self.local_revoke_target(session,user,organization,membership,tenant,id).await
    }
    async fn invite_revoke_finish(&self,session:&better_auth_core::FieldValue,user:&better_auth_core::FieldValue,organization:&better_auth_core::FieldValue,membership:&better_auth_core::FieldValue,tenant:&str,id:&str,framework_id:&str)->AuthResult<()> {
        self.local_revoke_finish(session,user,organization,membership,tenant,id,framework_id).await
    }
    async fn invite_member_with_user(&self, organization: &better_auth_core::FieldValue, user: &better_auth_core::FieldValue) -> AuthResult<Option<better_auth_core::store::MemberUser>> {
        use sea_orm::QueryFilter;
        let query = plugin_rows::select_all::<organization_models::Entity<O::Member>>().filter(
            self.store.organization_fields_equal::<O::Member>(better_auth_core::store::schema::EntityRole::Member, [("organizationId", organization), ("userId", user)])?
        );
        self.store.read_member_user_with_connection(&self.tx, query, false).await
    }
    async fn get_member_value(
        &self,
        organization_id: &better_auth_core::FieldValue,
        user_id: &better_auth_core::FieldValue,
    ) -> AuthResult<Option<better_auth_core::Member>> {
        self.store
            .get_member_value_with_connection(&self.tx, organization_id, user_id)
            .await
    }
    async fn get_organization_by_id_value(
        &self,
        id: &better_auth_core::FieldValue,
    ) -> AuthResult<Option<better_auth_core::Organization>> {
        self.store
            .get_organization_by_id_value_with_connection(&self.tx, id)
            .await
    }
    async fn get_team_value(
        &self,
        id: &better_auth_core::FieldValue,
    ) -> AuthResult<Option<better_auth_core::Team>> {
        self.store
            .get_team_value_with_connection(&self.tx, id)
            .await
    }
    async fn get_team_details_value(
        &self,
        team_id: &better_auth_core::FieldValue,
        organization_id: Option<&better_auth_core::FieldValue>,
        include_members: bool,
    ) -> AuthResult<Option<better_auth_core::store::TeamDetails>> {
        self.store
            .read_team_details(&self.tx, team_id, organization_id, include_members)
            .await
    }
    async fn count_organization_members_value(
        &self,
        id: &better_auth_core::FieldValue,
    ) -> AuthResult<i64> {
        self.store
            .count_organization_members_with_connection(&self.tx, id)
            .await
    }
    async fn create_member(
        &self,
        input: better_auth_core::CreateMember,
    ) -> AuthResult<better_auth_core::Member> {
        self.store
            .create_member_with_connection(
                &self.tx,
                create_readback::ReadbackScope::Transaction,
                input,
            )
            .await
    }
    async fn add_team_member(
        &self,
        team_id: &better_auth_core::SchemaValue<String>,
        user_id: &str,
        maximum: Option<usize>,
    ) -> AuthResult<Option<better_auth_core::TeamMember>> {
        self.add_team_member_value(&team_id.field_value(), &user_id.into(), maximum)
            .await
    }
    async fn add_team_member_value(
        &self,
        team_id: &better_auth_core::FieldValue,
        user_id: &better_auth_core::FieldValue,
        maximum: Option<usize>,
    ) -> AuthResult<Option<better_auth_core::TeamMember>> {
        self.store
            .add_team_member_with_connection(&self.tx, team_id, user_id, maximum)
            .await
    }
    async fn delete_member(&self, id: &str) -> AuthResult<()> {
        self.delete_member_value(&id.into()).await
    }
    async fn delete_member_value(&self, id: &better_auth_core::FieldValue) -> AuthResult<()> {
        self.store.delete_member_with_connection(&self.tx, id).await
    }
    async fn delete_member_for_user(
        &self,
        id: &str,
        organization_id: &str,
        user_id: &str,
    ) -> AuthResult<()> {
        self.delete_member_for_user_value(&id.into(), &organization_id.into(), &user_id.into())
            .await
    }
    async fn delete_member_for_user_value(
        &self,
        id: &better_auth_core::FieldValue,
        organization_id: &better_auth_core::FieldValue,
        user_id: &better_auth_core::FieldValue,
    ) -> AuthResult<()> {
        self.store
            .delete_member_for_user_with_connection(&self.tx, id, organization_id, user_id)
            .await
    }
    fn clone_handle(&self) -> Arc<dyn AuthTransaction<S>> {
        Arc::new(Self {
            store: self.store.clone(),
            tx: self.tx.clone(),
            effects: self.effects.clone(),
            invitation_mode: self.invitation_mode,
        })
    }

    async fn create_user_fields_optional(
        &self,
        input: better_auth_core::FieldMap,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        let record = self
            .store
            .create_user_fields_with_connection(&self.tx, Some((&self.tx, self)), input)
            .await?;
        Ok(record)
    }
    async fn create_session_optional(
        &self,
        input: better_auth_core::CreateSession,
    ) -> AuthResult<Option<better_auth_core::wire::SessionView>> {
        self.store
            .create_session_with_connection(&self.tx, Some((&self.tx, self)), input, None)
            .await
    }
    async fn create_session_with_writer(
        &self,
        input: better_auth_core::CreateSession,
        writer: Option<better_auth_core::store::SessionCreateWriter>,
    ) -> AuthResult<Option<better_auth_core::wire::SessionView>> {
        self.store
            .create_session_with_connection(&self.tx, Some((&self.tx, self)), input, writer)
            .await
    }

    async fn update_session_with_writer_by_token_value(
        &self,
        token: &better_auth_core::FieldValue,
        update: better_auth_core::store::database_hooks::SessionUpdate,
        writer: Option<better_auth_core::store::SessionUpdateWriter>,
    ) -> AuthResult<Option<better_auth_core::wire::SessionView>> {
        self.store
            .update_session_with_writer_and_connection(
                &self.tx,
                Some((&self.tx, self)),
                token,
                update,
                writer,
            )
            .await
    }

    async fn before_create_runtime_session_optional(
        &self,
        input: &mut better_auth_core::store::PreparedSessionCreate,
    ) -> AuthResult<bool> {
        self.store
            .before_runtime_session_optional_in_tx(input, Some((&self.tx, self)))
            .await
    }
    fn queue_after_commit(
        &self,
        effect: better_auth_core::store::TypedTransactionFuture<'static, ()>,
    ) -> AuthResult<()> {
        if let Some(queue) = self.effects.upgrade() {
            queue
                .lock()
                .map_err(|_| AuthError::internal("Transaction hook queue lock poisoned"))?
                .push(transaction_hooks::PendingEffect::External { effect });
        }
        Ok(())
    }

    async fn before_create_runtime_verification(
        &self,
        input: &mut better_auth_core::CreateVerification,
    ) -> AuthResult<()> {
        self.store
            .before_runtime_verification_in_tx(input, Some((&self.tx, self)))
            .await
    }
    async fn before_create_runtime_verification_optional(
        &self,
        input: &mut better_auth_core::CreateVerification,
    ) -> AuthResult<bool> {
        self.store
            .before_runtime_verification_optional_in_tx(input, Some((&self.tx, self)))
            .await
    }
    async fn create_verification(
        &self,
        input: better_auth_core::CreateVerification,
    ) -> AuthResult<better_auth_core::wire::VerificationView> {
        self.create_verification_optional(input)
            .await?
            .ok_or_else(|| AuthError::internal("Verification creation returned no record"))
    }
    async fn create_verification_optional(
        &self,
        input: better_auth_core::CreateVerification,
    ) -> AuthResult<Option<better_auth_core::wire::VerificationView>> {
        self.create_verification_with_writer(input, None).await
    }
    async fn create_verification_with_writer(
        &self,
        input: better_auth_core::CreateVerification,
        writer: Option<better_auth_core::store::VerificationCreateWriter>,
    ) -> AuthResult<Option<better_auth_core::wire::VerificationView>> {
        self.store
            .create_verification_with_connection(&self.tx, Some((&self.tx, self)), input, writer)
            .await
    }

    async fn update_verification(
        &self,
        identifier: &str,
        update: better_auth_core::store::database_hooks::VerificationUpdate,
    ) -> AuthResult<Option<better_auth_core::wire::VerificationView>> {
        self.store
            .update_verification_with_connection(
                &self.tx,
                Some((&self.tx, self)),
                identifier,
                update,
            )
            .await
    }

    async fn get_verification_including_expired(
        &self,
        identifier: &str,
    ) -> AuthResult<Option<better_auth_core::wire::VerificationView>> {
        self.store
            .find_verification_with_connection(&self.tx, identifier)
            .await
    }
    async fn delete_expired_verifications(&self) -> AuthResult<usize> {
        self.delete_expired_transaction_verifications().await
    }
    async fn consume_verification_including_expired(
        &self,
        identifier: &str,
    ) -> AuthResult<Option<better_auth_core::wire::VerificationView>> {
        let consumed = self
            .store
            .consume_verification_with_transaction(self, identifier, None)
            .await?;
        if let Some(record) = &consumed {
            self.queue(transaction_hooks::Effect::Deleted(Box::new(record.clone())))?;
        }
        Ok(consumed)
    }
    async fn delete_verification_by_identifier(&self, identifier: &str) -> AuthResult<()> {
        self.store
            .delete_single_verification(
                &self.tx,
                Some((&self.tx, self)),
                "identifier",
                identifier.into(),
            )
            .await
    }
    async fn get_user_by_id(
        &self,
        id: &str,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        self.store
            .get_user_by_id_with_connection(&self.tx, &id.into(), false)
            .await
    }
    async fn get_user_by_id_field(
        &self,
        id: &better_auth_core::SchemaValue<String>,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        self.store
            .get_user_by_id_with_connection(&self.tx, &id.field_value(), false)
            .await
    }
    async fn get_user_by_email(
        &self,
        email: &str,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        match plugin_rows::one(
            &self.tx,
            self.store.user_field_query(
                &self.tx,
                "email",
                &crate::utils::email::normalize_user_email(email).into(),
            )?,
        )
        .await?
        .as_ref()
        {
            Some(row) => self.store.output_user(row, &self.tx).await.map(Some),
            None => Ok(None),
        }
    }
    async fn get_user_by_username(
        &self,
        username: &str,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        self.store.find_user_by_username(&self.tx, username).await
    }
    async fn get_user_by_field_value(
        &self,
        field: &str,
        value: &better_auth_core::FieldValue,
    ) -> AuthResult<Option<better_auth_core::UserView>> {
        self.store
            .find_user_by_field_value(&self.tx, field, value)
            .await
    }
    async fn update_user(
        &self,
        id: &str,
        update: better_auth_core::UpdateUser,
    ) -> AuthResult<better_auth_core::wire::UserView> {
        let record = self
            .store
            .update_user_with_connection(&self.tx, Some((&self.tx, self)), id, update)
            .await?;
        self.queue(transaction_hooks::Effect::UserUpdated(Some(record.clone())))?;
        Ok(record)
    }
    async fn update_user_optional(
        &self,
        id: &str,
        update: better_auth_core::UpdateUser,
    ) -> AuthResult<Option<better_auth_core::UserView>> {
        self.update_user_by_id_value(&better_auth_core::FieldValue::from(id), update)
            .await
    }
    async fn update_user_by_field_value(
        &self,
        field: &str,
        value: &better_auth_core::FieldValue,
        update: better_auth_core::UpdateUser,
    ) -> AuthResult<Option<better_auth_core::UserView>> {
        let record = self
            .store
            .update_user_outcome_with_connection(
                &self.tx,
                Some((&self.tx, self)),
                field,
                value,
                update,
            )
            .await?
            .continue_value()
            .flatten();
        if let Some(user) = &record {
            self.queue(transaction_hooks::Effect::UserUpdated(Some(user.clone())))?;
        }
        Ok(record)
    }
    async fn delete_user(&self, id: &str) -> AuthResult<()> {
        self.delete_user_optional(id, true).await.map(|_| ())
    }

    async fn delete_user_optional(
        &self,
        id: &str,
        delete_database_sessions: bool,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        self.delete_user_optional_value(&id.into(), delete_database_sessions)
            .await
    }

    async fn delete_user_value(&self, id: &better_auth_core::FieldValue) -> AuthResult<()> {
        self.delete_user_optional_value(id, true).await.map(|_| ())
    }

    async fn delete_user_optional_value(
        &self,
        id: &better_auth_core::FieldValue,
        delete_database_sessions: bool,
    ) -> AuthResult<Option<better_auth_core::wire::UserView>> {
        let record = self
            .store
            .delete_user_with_connection(
                &self.tx,
                Some((&self.tx, self)),
                id,
                delete_database_sessions,
            )
            .await?;
        if let Some(record) = &record {
            self.queue(transaction_hooks::Effect::UserDeleted(record.clone()))?;
        }
        Ok(record)
    }

    async fn delete_user_sessions_optional_value(
        &self,
        user_id: &better_auth_core::FieldValue,
        preserve: bool,
    ) -> AuthResult<Option<usize>> {
        let backend = sea_orm::ConnectionTrait::get_database_backend(&self.tx);
        self.store
            .delete_sessions_with_connection(
                &self.tx,
                Some((&self.tx, self)),
                || {
                    self.store
                        .bind_session_query_field("userId", user_id, backend)
                },
                better_auth_core::WhereOperator::Eq,
                None,
                preserve,
            )
            .await
    }

    async fn delete_user_accounts_value(
        &self,
        user_id: &better_auth_core::FieldValue,
    ) -> AuthResult<()> {
        self.store
            .delete_user_accounts_with_connection(&self.tx, Some((&self.tx, self)), user_id)
            .await
            .map(|_| ())
    }
    fn passkey_storage(&self) -> better_auth_core::PasskeyStorage {
        <P::Passkey as crate::SeaOrmPluginModel>::passkey_storage()
    }
    async fn create_passkey(
        &self,
        input: better_auth_core::CreatePasskey,
    ) -> AuthResult<better_auth_core::Passkey> {
        self.create_passkey_optional(input)
            .await?
            .ok_or_else(|| AuthError::internal("Passkey creation returned no record"))
    }
    async fn create_passkey_optional(
        &self,
        input: better_auth_core::CreatePasskey,
    ) -> AuthResult<Option<better_auth_core::Passkey>> {
        self.store
            .create_passkey_with_connection(
                &self.tx,
                create_readback::ReadbackScope::Transaction,
                input,
            )
            .await
    }
    async fn before_create_runtime_session(
        &self,
        session: &mut better_auth_core::store::PreparedSessionCreate,
    ) -> AuthResult<()> {
        self.store
            .before_runtime_session_in_tx(session, Some((&self.tx, self)))
            .await
    }
    async fn create_user(
        &self,
        create_user: better_auth_core::CreateUser,
    ) -> AuthResult<better_auth_core::wire::UserView> {
        let record = self
            .store
            .create_user_in_tx((&self.tx, self), create_user)
            .await?;
        Ok(record)
    }

    async fn create_account_optional(
        &self,
        create_account: better_auth_core::CreateAccount,
    ) -> AuthResult<Option<better_auth_core::wire::AccountView>> {
        self.store
            .create_account_with_connection(&self.tx, Some((&self.tx, self)), create_account)
            .await
    }

    async fn create_account(
        &self,
        create_account: better_auth_core::CreateAccount,
    ) -> AuthResult<better_auth_core::wire::AccountView> {
        let record = self
            .store
            .create_account_in_tx((&self.tx, self), create_account)
            .await?;
        Ok(record)
    }

    async fn update_accounts(
        &self,
        selectors: &better_auth_core::FieldMap,
        update: better_auth_core::UpdateAccount,
    ) -> AuthResult<Option<u64>> {
        self.store
            .update_accounts_with_connection(&self.tx, Some((&self.tx, self)), selectors, update)
            .await
    }

    async fn create_session(
        &self,
        create_session: better_auth_core::CreateSession,
    ) -> AuthResult<better_auth_core::wire::SessionView> {
        let record = self
            .store
            .create_session_in_tx((&self.tx, self), create_session)
            .await?;
        Ok(record)
    }
}

#[async_trait]
impl<S, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema> TransactionStore<S>
    for SeaOrmStore<S, O, P>
where
    S: AuthSchema,
    S::User: SeaOrmUserModel,
    S::Account: SeaOrmAccountModel,
    S::Session: SeaOrmSessionModel,
    S::Verification: crate::schema::SeaOrmVerificationModel,
{
    fn invitation_binding(&self) -> Option<better_auth_core::store::InvitationStoreBinding> {
        // The native preparation path calls this before resolving a session.
        // Reject configured database hooks before any store operation can invoke
        // them, rather than discovering unsupported effects only at BEGIN.
        use sea_orm::{ConnectionTrait, DbBackend};
        if !self.hooks().is_empty()
            || !matches!(self.db.get_database_backend(), DbBackend::Sqlite | DbBackend::Postgres)
        {
            return None;
        }
        Some(self.invitation_binding.clone())
    }
    async fn invitation_transaction_boxed(
        &self,
        work: Box<TransactionWork<S>>,
    ) -> Result<BoxedTransactionValue, better_auth_core::store::InvitationTransactionError> {
        use better_auth_core::store::InvitationTransactionError as E;
        let effects = Arc::new(Mutex::new(Vec::new()));
        let tx_store = SeaOrmTransaction::begin_invitation(self, &effects).await.map_err(E::Work)?;
        match work(&tx_store).await {
            Ok(value) => {
                tx_store.tx.commit().await.map_err(|_| E::UnknownCommit)?;
                self.finish_queued_transaction_effects(&effects).await.map_err(|_| E::UnknownCommit)?;
                Ok(value)
            }
            Err(err) => {
                tx_store.tx.rollback().await.map_err(|_| E::RollbackUnknown)?;
                Err(E::Work(err))
            }
        }
    }

    async fn transaction_boxed(
        &self,
        work: Box<TransactionWork<S>>,
    ) -> AuthResult<BoxedTransactionValue> {
        let effects = Arc::new(Mutex::new(Vec::new()));
        let tx_store = SeaOrmTransaction::begin(self, &effects).await?;

        match work(&tx_store).await {
            Ok(value) => {
                tx_store.tx.commit().await.map_err(map_db_err)?;
                self.finish_queued_transaction_effects(&effects).await?;
                Ok(value)
            }
            Err(err) => {
                tx_store.tx.rollback().await.map_err(map_db_err)?;
                Err(err)
            }
        }
    }
}

pub(crate) fn cancelled_by_hook(operation: &str) -> AuthError {
    AuthError::forbidden(format!("{operation} cancelled by database hook"))
}

#[cfg(test)]
mod invitation_authority_tests;
#[cfg(test)]
mod invitation_session_tests;
#[cfg(test)]
mod organization_extension_tests;
