use better_auth::AuthSchema;
use better_auth::seaorm::AuthEntity;
use better_auth::seaorm::sea_orm;
use better_auth::seaorm::sea_orm::entity::prelude::*;
use better_auth::seaorm::sea_orm::sea_query::{Alias, Index, Table};
use better_auth::seaorm::sea_orm::sea_query::{ForeignKey, ForeignKeyAction};
use better_auth::seaorm::sea_orm::{ConnectionTrait, Schema};
pub mod user {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "user")]
    #[sea_orm(table_name = "user")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub name: String,
        pub email: Option<String>,
        #[sea_orm(column_name = "emailVerified")]
        #[auth(alias = "emailVerified")]
        pub email_verified: bool,
        pub image: Option<String>,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: DateTimeUtc,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod session {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "session", row_presence)]
    #[sea_orm(table_name = "session")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "expiresAt")]
        #[auth(alias = "expiresAt")]
        pub expires_at: DateTimeUtc,
        pub token: String,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: DateTimeUtc,
        #[sea_orm(column_name = "ipAddress")]
        #[auth(alias = "ipAddress")]
        pub ip_address: Option<String>,
        #[sea_orm(column_name = "userAgent")]
        #[auth(alias = "userAgent")]
        pub user_agent: Option<String>,
        #[sea_orm(column_name = "userId")]
        #[auth(alias = "userId")]
        pub user_id: String,
        #[sea_orm(column_name = "activeOrganizationId")]
        #[auth(alias = "activeOrganizationId")]
        pub active_organization_id: Option<String>,
        #[sea_orm(column_name = "activeTeamId")]
        #[auth(alias = "activeTeamId")]
        pub active_team_id: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod account {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "account")]
    #[sea_orm(table_name = "account")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "accountId")]
        #[auth(alias = "accountId")]
        pub account_id: String,
        #[sea_orm(column_name = "providerId")]
        #[auth(alias = "providerId")]
        pub provider_id: String,
        #[sea_orm(column_name = "userId")]
        #[auth(alias = "userId")]
        pub user_id: String,
        #[sea_orm(column_name = "accessToken")]
        #[auth(alias = "accessToken")]
        pub access_token: Option<String>,
        #[sea_orm(column_name = "refreshToken")]
        #[auth(alias = "refreshToken")]
        pub refresh_token: Option<String>,
        #[sea_orm(column_name = "idToken")]
        #[auth(alias = "idToken")]
        pub id_token: Option<String>,
        #[sea_orm(column_name = "accessTokenExpiresAt")]
        #[auth(alias = "accessTokenExpiresAt")]
        pub access_token_expires_at: Option<DateTimeUtc>,
        #[sea_orm(column_name = "refreshTokenExpiresAt")]
        #[auth(alias = "refreshTokenExpiresAt")]
        pub refresh_token_expires_at: Option<DateTimeUtc>,
        pub scope: Option<String>,
        pub password: Option<String>,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: DateTimeUtc,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod verification {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "verification")]
    #[sea_orm(table_name = "verification")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub identifier: String,
        pub value: String,
        #[sea_orm(column_name = "expiresAt")]
        #[auth(alias = "expiresAt")]
        pub expires_at: DateTimeUtc,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: DateTimeUtc,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod organization {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "organization")]
    #[sea_orm(table_name = "organization")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub name: String,
        pub slug: String,
        pub logo: Option<String>,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        pub metadata: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod member {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "member")]
    #[sea_orm(table_name = "member")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "organizationId")]
        #[auth(alias = "organizationId")]
        pub organization_id: String,
        #[sea_orm(column_name = "userId")]
        #[auth(alias = "userId")]
        pub user_id: String,
        pub role: String,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod invitation {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "invitation")]
    #[sea_orm(table_name = "invitation")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "organizationId")]
        #[auth(alias = "organizationId")]
        pub organization_id: String,
        pub email: String,
        pub role: Option<String>,
        #[sea_orm(column_name = "teamId")]
        #[auth(alias = "teamId")]
        pub team_id: Option<String>,
        pub status: String,
        #[sea_orm(column_name = "expiresAt")]
        #[auth(alias = "expiresAt")]
        pub expires_at: DateTimeUtc,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "inviterId")]
        #[auth(alias = "inviterId")]
        pub inviter_id: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod team {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "team")]
    #[sea_orm(table_name = "team")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub name: String,
        #[sea_orm(column_name = "memberCount")]
        #[auth(alias = "memberCount")]
        pub member_count: i64,
        #[sea_orm(column_name = "organizationId")]
        #[auth(alias = "organizationId")]
        pub organization_id: String,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: Option<DateTimeUtc>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod team_member {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "team_member")]
    #[sea_orm(table_name = "teamMember")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "teamId")]
        #[auth(alias = "teamId")]
        pub team_id: String,
        #[sea_orm(column_name = "userId")]
        #[auth(alias = "userId")]
        pub user_id: String,
        #[sea_orm(column_name = "membershipKey")]
        #[auth(alias = "membershipKey")]
        pub membership_key: Option<String>,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: Option<DateTimeUtc>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod organization_role {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "organization_role")]
    #[sea_orm(table_name = "organizationRole")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "organizationId")]
        #[auth(alias = "organizationId")]
        pub organization_id: String,
        pub role: String,
        pub permission: Json,
        #[sea_orm(column_name = "createdAt")]
        #[auth(alias = "createdAt")]
        pub created_at: DateTimeUtc,
        #[sea_orm(column_name = "updatedAt")]
        #[auth(alias = "updatedAt")]
        pub updated_at: Option<DateTimeUtc>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod device_code {
    use super::*;
    #[derive(Clone, Debug, serde::Serialize, DeriveEntityModel, AuthEntity)]
    #[auth(role = "device_code")]
    #[sea_orm(table_name = "deviceCode")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(column_name = "deviceCode")]
        #[auth(alias = "deviceCode")]
        pub device_code: String,
        #[sea_orm(column_name = "userCode")]
        #[auth(alias = "userCode")]
        pub user_code: String,
        #[sea_orm(column_name = "userId")]
        #[auth(reference = false)]
        #[auth(alias = "userId")]
        pub user_id: Option<String>,
        #[sea_orm(column_name = "expiresAt")]
        #[auth(alias = "expiresAt")]
        pub expires_at: DateTimeUtc,
        pub status: String,
        #[sea_orm(column_name = "lastPolledAt")]
        #[auth(alias = "lastPolledAt")]
        pub last_polled_at: Option<DateTimeUtc>,
        #[sea_orm(column_name = "pollingInterval")]
        #[sea_orm(column_type = "Integer", nullable)]
        #[auth(alias = "pollingInterval")]
        pub polling_interval: Option<better_auth::seaorm::SqlNumber>,
        #[sea_orm(column_name = "clientId")]
        #[auth(alias = "clientId")]
        pub client_id: Option<String>,
        pub scope: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub type AppOrganizationSchema = better_auth::seaorm::OrganizationModels<
    organization::Model,
    member::Model,
    invitation::Model,
    team::Model,
    team_member::Model,
    organization_role::Model,
>;
pub type AppPluginSchema = better_auth::seaorm::PluginModels<
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::ApiKey,
    device_code::Model,
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::Passkey,
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::TwoFactor,
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::Jwk,
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::WalletAddress,
    <better_auth::seaorm::PluginModels as better_auth::seaorm::SeaOrmPluginSchema>::RateLimit,
>;
pub struct AppAuthSchema;
impl AuthSchema for AppAuthSchema {
    type User = user::Model;
    type Session = session::Model;
    type Account = account::Model;
    type Verification = verification::Model;
    fn model_declarations() -> &'static [better_auth::schema::ModelDeclaration] {
        &[]
    }
}
/// Create auth tables in an empty database.
///
/// Call this scaffold from the application's initial migration.
/// Use versioned migrations to change existing tables.
pub async fn create_auth_tables(database: &impl ConnectionTrait) -> Result<(), sea_orm::DbErr> {
    let schema = Schema::new(database.get_database_backend());
    for statement in [
        {
            let mut table = Table::create();
            table.table(Alias::new("user"));
            for mut column in schema
                .create_table_from_entity(user::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "name" {
                    column.text();
                }
                if column.get_column_name().as_str() == "email" {
                    column.text();
                    column.unique_key();
                    column.not_null();
                }
                if database.get_database_backend() != sea_orm::DbBackend::Postgres
                    && column.get_column_name().as_str() == "emailVerified"
                {
                    column.integer();
                }
                if column.get_column_name().as_str() == "image" {
                    column.text();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table.to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("session"));
            for mut column in schema
                .create_table_from_entity(session::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "expiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "token" {
                    column.text();
                    column.unique_key();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "ipAddress" {
                    column.text();
                }
                if column.get_column_name().as_str() == "userAgent" {
                    column.text();
                }
                if column.get_column_name().as_str() == "userId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "activeOrganizationId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "activeTeamId" {
                    column.text();
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_session_userId")
                        .from(Alias::new("session"), Alias::new("userId"))
                        .to(Alias::new("user"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("account"));
            for mut column in schema
                .create_table_from_entity(account::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "accountId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "providerId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "userId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "accessToken" {
                    column.text();
                }
                if column.get_column_name().as_str() == "refreshToken" {
                    column.text();
                }
                if column.get_column_name().as_str() == "idToken" {
                    column.text();
                }
                if column.get_column_name().as_str() == "accessTokenExpiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "refreshTokenExpiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "scope" {
                    column.text();
                }
                if column.get_column_name().as_str() == "password" {
                    column.text();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_account_userId")
                        .from(Alias::new("account"), Alias::new("userId"))
                        .to(Alias::new("user"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("verification"));
            for mut column in schema
                .create_table_from_entity(verification::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "identifier" {
                    column.text();
                }
                if column.get_column_name().as_str() == "value" {
                    column.text();
                }
                if column.get_column_name().as_str() == "expiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table.to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("organization"));
            for mut column in schema
                .create_table_from_entity(organization::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "name" {
                    column.text();
                }
                if column.get_column_name().as_str() == "slug" {
                    column.text();
                    column.unique_key();
                }
                if column.get_column_name().as_str() == "logo" {
                    column.text();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "metadata" {
                    column.text();
                }
                table.col(column);
            }
            table.to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("member"));
            for mut column in schema
                .create_table_from_entity(member::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "organizationId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "userId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "role" {
                    column.text();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_member_organizationId")
                        .from(Alias::new("member"), Alias::new("organizationId"))
                        .to(Alias::new("organization"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_member_userId")
                        .from(Alias::new("member"), Alias::new("userId"))
                        .to(Alias::new("user"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("invitation"));
            for mut column in schema
                .create_table_from_entity(invitation::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "organizationId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "email" {
                    column.text();
                }
                if column.get_column_name().as_str() == "role" {
                    column.text();
                }
                if column.get_column_name().as_str() == "teamId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "status" {
                    column.text();
                }
                if column.get_column_name().as_str() == "expiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "inviterId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_invitation_organizationId")
                        .from(Alias::new("invitation"), Alias::new("organizationId"))
                        .to(Alias::new("organization"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_invitation_inviterId")
                        .from(Alias::new("invitation"), Alias::new("inviterId"))
                        .to(Alias::new("user"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("team"));
            for mut column in schema
                .create_table_from_entity(team::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "name" {
                    column.text();
                }
                if column.get_column_name().as_str() == "memberCount" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.big_integer();
                    } else {
                        column.integer();
                    }
                }
                if column.get_column_name().as_str() == "organizationId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_team_organizationId")
                        .from(Alias::new("team"), Alias::new("organizationId"))
                        .to(Alias::new("organization"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("teamMember"));
            for mut column in schema
                .create_table_from_entity(team_member::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "teamId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "userId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "membershipKey" {
                    column.text();
                    column.unique_key();
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_teamMember_teamId")
                        .from(Alias::new("teamMember"), Alias::new("teamId"))
                        .to(Alias::new("team"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_teamMember_userId")
                        .from(Alias::new("teamMember"), Alias::new("userId"))
                        .to(Alias::new("user"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("organizationRole"));
            for mut column in schema
                .create_table_from_entity(organization_role::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "organizationId" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "role" {
                    column.text();
                }
                if column.get_column_name().as_str() == "permission" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.json_binary();
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "createdAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "updatedAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                table.col(column);
            }
            table
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_organizationRole_organizationId")
                        .from(Alias::new("organizationRole"), Alias::new("organizationId"))
                        .to(Alias::new("organization"), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned()
        },
        {
            let mut table = Table::create();
            table.table(Alias::new("deviceCode"));
            for mut column in schema
                .create_table_from_entity(device_code::Entity)
                .get_columns()
                .clone()
            {
                if column.get_column_name().as_str() == "id" {
                    if database.get_database_backend() == sea_orm::DbBackend::MySql {
                        column.string_len(36);
                    } else {
                        column.text();
                    }
                }
                if column.get_column_name().as_str() == "deviceCode" {
                    column.text();
                }
                if column.get_column_name().as_str() == "userCode" {
                    column.text();
                }
                if column.get_column_name().as_str() == "userId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "expiresAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "status" {
                    column.text();
                }
                if column.get_column_name().as_str() == "lastPolledAt" {
                    if database.get_database_backend() == sea_orm::DbBackend::Postgres {
                        column.timestamp_with_time_zone();
                    } else {
                        column.custom(Alias::new("date"));
                    }
                }
                if column.get_column_name().as_str() == "pollingInterval"
                    && database.get_database_backend() == sea_orm::DbBackend::Postgres
                {
                    column.double();
                }
                if column.get_column_name().as_str() == "clientId" {
                    column.text();
                }
                if column.get_column_name().as_str() == "scope" {
                    column.text();
                }
                table.col(column);
            }
            table.to_owned()
        },
    ] {
        let _ = database.execute(&statement).await?;
    }
    for statement in [
        Index::create()
            .name("session_userId_idx")
            .table(Alias::new("session"))
            .col(Alias::new("userId"))
            .to_owned(),
        Index::create()
            .name("account_userId_idx")
            .table(Alias::new("account"))
            .col(Alias::new("userId"))
            .to_owned(),
        Index::create()
            .name("verification_identifier_idx")
            .table(Alias::new("verification"))
            .col(Alias::new("identifier"))
            .to_owned(),
        Index::create()
            .name("member_organizationId_idx")
            .table(Alias::new("member"))
            .col(Alias::new("organizationId"))
            .to_owned(),
        Index::create()
            .name("member_userId_idx")
            .table(Alias::new("member"))
            .col(Alias::new("userId"))
            .to_owned(),
        Index::create()
            .name("invitation_organizationId_idx")
            .table(Alias::new("invitation"))
            .col(Alias::new("organizationId"))
            .to_owned(),
        Index::create()
            .name("invitation_email_idx")
            .table(Alias::new("invitation"))
            .col(Alias::new("email"))
            .to_owned(),
        Index::create()
            .name("team_organizationId_idx")
            .table(Alias::new("team"))
            .col(Alias::new("organizationId"))
            .to_owned(),
        Index::create()
            .name("teamMember_teamId_idx")
            .table(Alias::new("teamMember"))
            .col(Alias::new("teamId"))
            .to_owned(),
        Index::create()
            .name("teamMember_userId_idx")
            .table(Alias::new("teamMember"))
            .col(Alias::new("userId"))
            .to_owned(),
        Index::create()
            .name("organizationRole_organizationId_idx")
            .table(Alias::new("organizationRole"))
            .col(Alias::new("organizationId"))
            .to_owned(),
        Index::create()
            .name("organizationRole_role_idx")
            .table(Alias::new("organizationRole"))
            .col(Alias::new("role"))
            .to_owned(),
        Index::create()
            .name("deviceCode_deviceCode_uidx")
            .table(Alias::new("deviceCode"))
            .col(Alias::new("deviceCode"))
            .unique()
            .to_owned(),
        Index::create()
            .name("deviceCode_userCode_uidx")
            .table(Alias::new("deviceCode"))
            .col(Alias::new("userCode"))
            .unique()
            .to_owned(),
    ] {
        let _ = database.execute(&statement).await?;
    }
    Ok(())
}
