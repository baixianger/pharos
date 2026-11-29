//! Explicit central PostgreSQL identity store. Never falls back to SQLite.
use super::{
    postgres_schema::{EXPECTED_CATALOG_V1, EXPECTED_CATALOG_V2},
    schema,
};
use better_auth::seaorm::sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    TransactionTrait,
};
use std::{error::Error, fmt, time::Duration};

const REVISION: &str = "23c89f4e51999fe5767804879c82c60249cf9f84";
const PLUGINS: &str = "email-password,session-management,organization,teams,device-authorization";
const PATH: &str = "pg_catalog,pharos_identity,pg_temp";
const TABLES: &[&str] = &[
    "account",
    "deviceCode",
    "invitation",
    "member",
    "organization",
    "organizationRole",
    "session",
    "team",
    "teamMember",
    "user",
    "verification",
];

/// Deliberately contains no driver error or connection details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PgIdentityError {
    Unavailable,
    InvalidRole,
    UnsupportedSchema,
    AlreadyInitialized,
}
impl fmt::Display for PgIdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "PostgreSQL identity unavailable",
            Self::InvalidRole => "invalid PostgreSQL identity role",
            Self::UnsupportedSchema => "unsupported PostgreSQL identity schema",
            Self::AlreadyInitialized => "PostgreSQL identity schema already exists",
        })
    }
}
impl Error for PgIdentityError {}
type Result<T> = std::result::Result<T, PgIdentityError>;

/// A pool validated against the pinned physical catalog and restricted app role.
///
/// Connection URLs require explicit nonempty host, user, password, and database.
/// Supported query keys are `sslmode`, `sslrootcert`, `sslcert`, and `sslkey`,
/// each at most once. Fragments and other query keys are rejected. Ambient
/// PostgreSQL environment settings used by SQLx are rejected rather than used
/// as connection defaults; this prevents implicit credential or host fallback.
#[derive(Clone)]
pub struct PgIdentityStore {
    database: DatabaseConnection,
    binding: std::sync::Arc<()>,
}
impl PgIdentityStore {
    /// Creates only a new schema; a preexisting schema is never adopted.
    pub async fn initialize(migration_url: &str, app_url: &str) -> Result<Self> {
        let migrator = connect(migration_url, false).await?;
        let app = connect(app_url, true).await?;
        let app_identity = identity(&app).await?;
        let migration_identity = identity(&migrator).await?;
        if app_identity.0 != migration_identity.0
            || app_identity.1 == migration_identity.1
            || app_identity.2
        {
            return Err(PgIdentityError::InvalidRole);
        }
        let tx = migrator
            .begin()
            .await
            .map_err(|_| PgIdentityError::Unavailable)?;
        execute(&tx, "SET LOCAL lock_timeout = '5s'").await?;
        execute(
            &tx,
            "SELECT pg_catalog.pg_advisory_xact_lock(1346914633, 1)",
        )
        .await?;
        if one_bool(&tx, "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_identity') AS value").await? {
            return Err(PgIdentityError::AlreadyInitialized);
        }
        execute(&tx, "CREATE SCHEMA pharos_identity").await?;
        execute(&tx, "REVOKE ALL ON SCHEMA pharos_identity FROM PUBLIC").await?;
        execute(
            &tx,
            "SET LOCAL search_path = pharos_identity, pg_catalog, pg_temp",
        )
        .await?;
        schema::create_auth_tables(&tx)
            .await
            .map_err(|_| PgIdentityError::Unavailable)?;
        execute(&tx, r#"ALTER TABLE pharos_identity.member ADD CONSTRAINT member_organization_user_unique UNIQUE ("organizationId", "userId")"#).await?;
        execute(&tx, "CREATE TABLE pharos_identity.pharos_identity_manifest (format_version integer NOT NULL, framework_revision text NOT NULL, plugins text NOT NULL, owner_role text NOT NULL, app_role text NOT NULL, instance_nonce text NOT NULL)").await?;
        let nonce = uuid::Uuid::new_v4().to_string();
        tx.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pharos_identity.pharos_identity_manifest VALUES ($1,$2,$3,$4,$5,$6)",
            [
                2_i32.into(),
                REVISION.into(),
                PLUGINS.into(),
                migration_identity.1.clone().into(),
                app_identity.1.clone().into(),
                nonce.clone().into(),
            ],
        ))
        .await
        .map_err(|_| PgIdentityError::Unavailable)?;
        validate_catalog(&tx, IdentityCatalogVersion::V2).await?;
        let role = quote_ident(&app_identity.1);
        execute(
            &tx,
            &format!("GRANT USAGE ON SCHEMA pharos_identity TO {role}"),
        )
        .await?;
        execute(
            &tx,
            &format!("GRANT SELECT ON pharos_identity.pharos_identity_manifest TO {role}"),
        )
        .await?;
        for table in TABLES {
            execute(
                &tx,
                &format!(
                    "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE pharos_identity.{} TO {role}",
                    quote_ident(table)
                ),
            )
            .await?;
        }
        tx.commit()
            .await
            .map_err(|_| PgIdentityError::Unavailable)?;
        if validate_app(&app).await? != nonce {
            return Err(PgIdentityError::InvalidRole);
        }
        Ok(Self { database: app, binding: std::sync::Arc::new(()) })
    }
    /// Opens only a previously initialized, matching schema using an app role.
    pub async fn open(app_url: &str) -> Result<Self> {
        let database = connect(app_url, true).await?;
        validate_app(&database).await?;
        Ok(Self { database, binding: std::sync::Arc::new(()) })
    }
    pub(crate) fn identity_binding(&self) -> std::sync::Arc<()> { self.binding.clone() }
    pub(crate) fn database(&self) -> DatabaseConnection {
        self.database.clone()
    }
}
fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
// SQLx initializes its PostgreSQL options from libpq-style environment
// variables even when a URL is supplied. Refuse ambient overrides rather than
// letting them alter the explicitly authorized endpoint, TLS, or timeouts.
const PG_ENV: &[&str] = &[
    "PGPORT",
    "PGHOST",
    "PGHOSTADDR",
    "PGUSER",
    "PGDATABASE",
    "PGPASSWORD",
    "PGSSLROOTCERT",
    "PGSSLCERT",
    "PGSSLKEY",
    "PGSSLMODE",
    "PGAPPNAME",
    "PGOPTIONS",
];
/// Accept only explicit PostgreSQL TCP URLs with nonempty user, password,
/// database and host. Optional query keys: sslmode, sslrootcert, sslcert,
/// sslkey, each at most once; identity/host overrides and fragments are denied.
pub(super) fn has_forbidden_pg_env(mut present: impl FnMut(&str) -> bool) -> bool {
    PG_ENV.iter().any(|name| present(name))
}
fn ambient_pg_env_present() -> bool {
    has_forbidden_pg_env(|name| {
        let name = std::ffi::CString::new(name).expect("static environment name");
        // SAFETY: name is NUL-terminated and lives through this call. Only
        // pointer presence is checked; the environment value is never read.
        unsafe { !libc::getenv(name.as_ptr()).is_null() }
    })
}
pub(super) fn checked_pg_options(
    url: &str,
) -> Result<better_auth::seaorm::sea_orm::sqlx::postgres::PgConnectOptions> {
    use better_auth::seaorm::sea_orm::sqlx::ConnectOptions as _;
    if ambient_pg_env_present() {
        return Err(PgIdentityError::Unavailable);
    }
    let parsed = url::Url::parse(url).map_err(|_| PgIdentityError::Unavailable)?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql")
        || parsed.host_str().is_none_or(str::is_empty)
        || parsed.username().is_empty()
        || parsed.password().is_none_or(str::is_empty)
        || parsed.path().trim_start_matches('/').is_empty()
        || parsed.fragment().is_some()
    {
        return Err(PgIdentityError::Unavailable);
    }
    let mut seen = std::collections::HashSet::new();
    for (key, value) in parsed.query_pairs() {
        if !matches!(
            key.as_ref(),
            "sslmode" | "sslrootcert" | "sslcert" | "sslkey"
        ) || value.is_empty()
            || !seen.insert(key.into_owned())
        {
            return Err(PgIdentityError::Unavailable);
        }
    }
    let options = url
        .parse::<better_auth::seaorm::sea_orm::sqlx::postgres::PgConnectOptions>()
        .map_err(|_| PgIdentityError::Unavailable)?;
    Ok(options
        .disable_statement_logging()
        .options([("statement_timeout", "15000"), ("lock_timeout", "5000")]))
}
pub(crate) async fn connect(url: &str, app: bool) -> Result<DatabaseConnection> {
    let pg_options = checked_pg_options(url)?;
    // SeaORM traces its ConnectOptions at TRACE. This fixed non-secret
    // descriptor has an explicit password to prevent implicit pgpass lookup;
    // the real options live only in the mapper, which SeaORM Debug skips.
    let mut options = ConnectOptions::new(
        "postgres://placeholder:placeholder@127.0.0.1:1/placeholder".to_owned(),
    );
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false)
        .record_stmt_in_spans(false)
        .connect_timeout(Duration::from_secs(10))
        .acquire_timeout(Duration::from_secs(10))
        .map_sqlx_postgres_opts(move |_| pg_options.clone());
    if app {
        options.set_schema_search_path(PATH);
    }
    let db = Database::connect(options)
        .await
        .map_err(|_| PgIdentityError::Unavailable)?;
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(PgIdentityError::Unavailable);
    }
    let version = one_i32(
        &db,
        "SELECT current_setting('server_version_num')::integer AS value",
    )
    .await?;
    if version != 180007 {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    Ok(db)
}

#[cfg(test)]
pub(super) async fn connect_for_test(url: &str) -> Result<DatabaseConnection> {
    connect(url, false).await
}
async fn execute(db: &impl ConnectionTrait, sql: &str) -> Result<()> {
    db.execute_unprepared(sql)
        .await
        .map(|_| ())
        .map_err(|_| PgIdentityError::Unavailable)
}
async fn one_bool(db: &impl ConnectionTrait, sql: &str) -> Result<bool> {
    db.query_one_raw(Statement::from_string(DbBackend::Postgres, sql.to_owned()))
        .await
        .map_err(|_| PgIdentityError::Unavailable)?
        .ok_or(PgIdentityError::UnsupportedSchema)?
        .try_get("", "value")
        .map_err(|_| PgIdentityError::UnsupportedSchema)
}
async fn one_i32(db: &impl ConnectionTrait, sql: &str) -> Result<i32> {
    db.query_one_raw(Statement::from_string(DbBackend::Postgres, sql.to_owned()))
        .await
        .map_err(|_| PgIdentityError::Unavailable)?
        .ok_or(PgIdentityError::UnsupportedSchema)?
        .try_get("", "value")
        .map_err(|_| PgIdentityError::UnsupportedSchema)
}
async fn identity(db: &impl ConnectionTrait) -> Result<(String, String, bool)> {
    let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT current_database()::text AS db, current_user::text AS role, (current_user <> session_user OR (SELECT rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls FROM pg_catalog.pg_roles WHERE rolname=current_user)) AS privileged".to_owned()))
        .await.map_err(|_| PgIdentityError::Unavailable)?.ok_or(PgIdentityError::InvalidRole)?;
    Ok((
        row.try_get("", "db")
            .map_err(|_| PgIdentityError::InvalidRole)?,
        row.try_get("", "role")
            .map_err(|_| PgIdentityError::InvalidRole)?,
        row.try_get("", "privileged")
            .map_err(|_| PgIdentityError::InvalidRole)?,
    ))
}

pub(crate) async fn validate_app(db: &DatabaseConnection) -> Result<String> {
    validate_app_version(db, IdentityCatalogVersion::V2).await
}

/// Restricted-app preflight; V1 is solely for the explicit offline migrator.
pub(super) async fn validate_app_version(
    db: &DatabaseConnection,
    catalog_version: IdentityCatalogVersion,
) -> Result<String> {
    validate_app_version_on(db, catalog_version).await
}

/// Same restricted-role and catalog validation on a pinned transaction.
pub(super) async fn validate_app_version_on(
    db: &impl ConnectionTrait,
    catalog_version: IdentityCatalogVersion,
) -> Result<String> {
    let (_, role, privileged) = identity(db).await?;
    if privileged || one_bool(db, "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname <> current_user AND pg_catalog.pg_has_role(current_user, r.oid, 'MEMBER')) AS value").await? {
        return Err(PgIdentityError::InvalidRole);
    }
    let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT format_version, framework_revision, plugins, owner_role, app_role, instance_nonce FROM pharos_identity.pharos_identity_manifest".to_owned()))
        .await.map_err(|_| PgIdentityError::UnsupportedSchema)?.ok_or(PgIdentityError::UnsupportedSchema)?;
    // Reject multiple rows, including duplicate otherwise-valid manifests.
    if one_i32(
        db,
        "SELECT count(*)::integer AS value FROM pharos_identity.pharos_identity_manifest",
    )
    .await?
        != 1
    {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    let version: i32 = row
        .try_get("", "format_version")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let revision: String = row
        .try_get("", "framework_revision")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let plugins: String = row
        .try_get("", "plugins")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let owner: String = row
        .try_get("", "owner_role")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let app: String = row
        .try_get("", "app_role")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let nonce: String = row
        .try_get("", "instance_nonce")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let expected_version = match catalog_version {
        IdentityCatalogVersion::V1 => 1,
        IdentityCatalogVersion::V2 => 2,
    };
    if version != expected_version
        || revision != REVISION
        || plugins != PLUGINS
        || app != role
        || owner == role
        || uuid::Uuid::parse_str(&nonce).is_err()
    {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    if one_bool(db, ROLE_VIOLATION).await? {
        return Err(PgIdentityError::InvalidRole);
    }
    validate_catalog(db, catalog_version).await?;
    Ok(nonce)
}

// No roles other than owner and the designated app receive schema or table
// privileges; deny unexpected object ownership, column ACLs and schema CREATE.
const ROLE_VIOLATION: &str = r#"
SELECT (
  NOT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname='pharos_identity'
    AND pg_catalog.pg_get_userbyid(n.nspowner)=(SELECT owner_role FROM pharos_identity.pharos_identity_manifest)
    AND NOT pg_catalog.pg_has_role(current_user, n.nspowner, 'MEMBER')
    AND pg_catalog.has_schema_privilege(current_user,n.oid,'USAGE')
    AND NOT pg_catalog.has_schema_privilege(current_user,n.oid,'CREATE'))
  OR EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n,
    LATERAL pg_catalog.aclexplode(COALESCE(n.nspacl, pg_catalog.acldefault('n',n.nspowner))) a
    WHERE n.nspname='pharos_identity' AND a.grantee <> n.nspowner
      AND (a.grantee <> (SELECT oid FROM pg_catalog.pg_roles WHERE rolname=current_user) OR a.privilege_type <> 'USAGE' OR a.is_grantable))
  OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname='pharos_identity' AND c.relowner <> n.nspowner)
  OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace,
    LATERAL pg_catalog.aclexplode(COALESCE(c.relacl, pg_catalog.acldefault('r',c.relowner))) a
    WHERE n.nspname='pharos_identity' AND c.relkind='r' AND a.grantee <> c.relowner
      AND (a.grantee <> (SELECT oid FROM pg_catalog.pg_roles WHERE rolname=current_user) OR a.is_grantable
        OR (CASE WHEN c.relname='pharos_identity_manifest' THEN a.privilege_type <> 'SELECT'
                 ELSE a.privilege_type NOT IN ('SELECT','INSERT','UPDATE','DELETE') END)))
  OR EXISTS (SELECT 1 FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid
    JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND a.attacl IS NOT NULL)
  OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname='pharos_identity' AND c.relkind='r' AND c.relname <> 'pharos_identity_manifest'
      AND NOT (pg_catalog.has_table_privilege(current_user,c.oid,'SELECT') AND pg_catalog.has_table_privilege(current_user,c.oid,'INSERT')
       AND pg_catalog.has_table_privilege(current_user,c.oid,'UPDATE') AND pg_catalog.has_table_privilege(current_user,c.oid,'DELETE')))
  OR pg_catalog.has_table_privilege(current_user,'pharos_identity.pharos_identity_manifest','INSERT')
  OR pg_catalog.has_table_privilege(current_user,'pharos_identity.pharos_identity_manifest','UPDATE')
  OR pg_catalog.has_table_privilege(current_user,'pharos_identity.pharos_identity_manifest','DELETE')
) AS value
"#;

#[derive(Clone, Copy)]
pub(super) enum IdentityCatalogVersion {
    V1,
    V2,
}

// V1 is callable only from the future explicit offline inspector/migrator.
pub(super) async fn validate_catalog(
    db: &impl ConnectionTrait,
    version: IdentityCatalogVersion,
) -> Result<()> {
    let extra = one_bool(db, r#"SELECT (
      EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND c.relkind NOT IN ('r','i'))
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid=i.indexrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND (NOT i.indisvalid OR NOT i.indisready OR NOT i.indislive))
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND (c.relpersistence <> 'p' OR c.relispartition))
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_inherits i JOIN pg_catalog.pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_type t JOIN pg_catalog.pg_namespace n ON n.oid=t.typnamespace WHERE n.nspname='pharos_identity' AND t.typelem=0 AND t.typtype <> 'c')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON c.oid=t.tgrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND NOT t.tgisinternal)
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_namespace n ON n.oid=c.connamespace WHERE n.nspname='pharos_identity' AND (c.contype NOT IN ('p','u','f','n') OR (c.conrelid='pharos_identity.pharos_identity_manifest'::regclass AND c.contype <> 'n')))
      -- PG 18 stores NOT NULL constraints explicitly. Reject malformed,
      -- unvalidated or inherited entries before checking the one-to-one map.
      OR (SELECT count(*) FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_namespace n ON n.oid=c.connamespace WHERE n.nspname='pharos_identity' AND c.contype='n') <> 64
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_namespace n ON n.oid=c.connamespace
        LEFT JOIN pg_catalog.pg_class t ON t.oid=c.conrelid
        LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid AND a.attnum=c.conkey[1]
        WHERE n.nspname='pharos_identity' AND c.contype='n' AND (
          t.oid IS NULL OR t.relnamespace <> n.oid OR t.relkind <> 'r'
          OR a.attnum IS NULL OR a.attnum <= 0 OR a.attisdropped OR NOT a.attnotnull
          OR c.conkey IS DISTINCT FROM ARRAY[a.attnum]::smallint[]
          OR NOT c.convalidated OR NOT c.conenforced OR c.condeferrable OR c.condeferred
          OR NOT c.conislocal OR c.coninhcount <> 0 OR c.connoinherit
          OR c.conparentid <> 0 OR c.contypid <> 0 OR c.confrelid <> 0))
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_class t JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
        JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid
        WHERE n.nspname='pharos_identity' AND t.relkind='r' AND a.attnum>0 AND NOT a.attisdropped
          AND (SELECT count(*) FROM pg_catalog.pg_constraint c WHERE c.connamespace=n.oid
            AND c.conrelid=t.oid AND c.contype='n' AND c.conkey=ARRAY[a.attnum]::smallint[])
            <> CASE WHEN a.attnotnull THEN 1 ELSE 0 END)
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity' AND (c.relrowsecurity OR c.relforcerowsecurity))
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_collation o JOIN pg_catalog.pg_namespace n ON n.oid=o.collnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_conversion o JOIN pg_catalog.pg_namespace n ON n.oid=o.connamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_operator o JOIN pg_catalog.pg_namespace n ON n.oid=o.oprnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_opclass o JOIN pg_catalog.pg_namespace n ON n.oid=o.opcnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_opfamily o JOIN pg_catalog.pg_namespace n ON n.oid=o.opfnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_statistic_ext o JOIN pg_catalog.pg_namespace n ON n.oid=o.stxnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_ts_config o JOIN pg_catalog.pg_namespace n ON n.oid=o.cfgnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_ts_dict o JOIN pg_catalog.pg_namespace n ON n.oid=o.dictnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_ts_parser o JOIN pg_catalog.pg_namespace n ON n.oid=o.prsnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_ts_template o JOIN pg_catalog.pg_namespace n ON n.oid=o.tmplnamespace WHERE n.nspname='pharos_identity')
      OR EXISTS (SELECT 1 FROM pg_catalog.pg_rewrite r JOIN pg_catalog.pg_class c ON c.oid=r.ev_class JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_identity')
    ) AS value"#).await?;
    if extra {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    let manifest = db.query_one_raw(Statement::from_string(DbBackend::Postgres, r#"SELECT COALESCE(json_agg(json_build_array(a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,a.atthasdef,a.attidentity::text,a.attgenerated::text) ORDER BY a.attnum),'[]'::json)::text AS value FROM pg_catalog.pg_attribute a WHERE a.attrelid='pharos_identity.pharos_identity_manifest'::regclass AND a.attnum>0 AND NOT a.attisdropped"#.to_owned())).await.map_err(|_| PgIdentityError::Unavailable)?.ok_or(PgIdentityError::UnsupportedSchema)?;
    let manifest: String = manifest
        .try_get("", "value")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let actual: serde_json::Value =
        serde_json::from_str(&manifest).map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let expected = serde_json::json!([
        ["format_version", "integer", true, false, "", ""],
        ["framework_revision", "text", true, false, "", ""],
        ["plugins", "text", true, false, "", ""],
        ["owner_role", "text", true, false, "", ""],
        ["app_role", "text", true, false, "", ""],
        ["instance_nonce", "text", true, false, "", ""]
    ]);
    if actual != expected {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            CATALOG.to_owned(),
        ))
        .await
        .map_err(|_| PgIdentityError::Unavailable)?
        .ok_or(PgIdentityError::UnsupportedSchema)?;
    let actual: String = row
        .try_get("", "catalog")
        .map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let actual: serde_json::Value =
        serde_json::from_str(&actual).map_err(|_| PgIdentityError::UnsupportedSchema)?;
    let expected_text = match version {
        IdentityCatalogVersion::V1 => EXPECTED_CATALOG_V1,
        IdentityCatalogVersion::V2 => EXPECTED_CATALOG_V2,
    };
    let expected: serde_json::Value =
        serde_json::from_str(expected_text).map_err(|_| PgIdentityError::UnsupportedSchema)?;
    if actual != expected {
        return Err(PgIdentityError::UnsupportedSchema);
    }
    if matches!(version, IdentityCatalogVersion::V2) {
        let valid = one_bool(db, r#"SELECT EXISTS (
          SELECT 1 FROM pg_catalog.pg_constraint c
          JOIN pg_catalog.pg_class t ON t.oid=c.conrelid
          JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
          JOIN pg_catalog.pg_index i ON i.indexrelid=c.conindid AND i.indrelid=t.oid
          WHERE n.nspname='pharos_identity' AND t.relname='member'
          AND c.conname='member_organization_user_unique' AND c.contype='u'
          AND c.convalidated AND c.conenforced AND NOT c.condeferrable AND NOT c.condeferred
          AND c.conislocal AND c.coninhcount=0 AND c.connoinherit AND c.conparentid=0
          AND c.contypid=0 AND c.confrelid=0
          AND i.indisunique AND i.indisvalid AND i.indisready AND i.indislive
          AND i.indimmediate AND NOT i.indnullsnotdistinct AND NOT i.indisexclusion
          AND i.indpred IS NULL AND i.indexprs IS NULL
          AND NOT EXISTS (SELECT 1 FROM unnest(i.indoption) AS option WHERE option<>0)
          AND i.indnkeyatts=2 AND i.indnatts=2
          AND c.conkey=ARRAY[(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=t.oid AND attname='organizationId' AND attnotnull AND NOT attisdropped),
                             (SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=t.oid AND attname='userId' AND attnotnull AND NOT attisdropped)]::smallint[]
        ) AS value"#).await?;
        if !valid {
            return Err(PgIdentityError::UnsupportedSchema);
        }
    }
    Ok(())
}

const CATALOG: &str = r#"
SELECT json_build_object(
 'tables', COALESCE((SELECT json_agg(t.relname ORDER BY t.relname) FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity' AND t.relkind='r' AND t.relname <> 'pharos_identity_manifest'), '[]'::json),
 'columns', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',a.attname,'type',format_type(a.atttypid,a.atttypmod),'not_null',a.attnotnull,'default',pg_get_expr(d.adbin,d.adrelid)) ORDER BY t.relname,a.attnum) FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid=t.oid AND d.adnum=a.attnum WHERE n.nspname='pharos_identity' AND t.relkind='r' AND t.relname <> 'pharos_identity_manifest'), '[]'::json),
 'constraints', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',c.conname,'kind',c.contype::text,'definition',pg_get_constraintdef(c.oid,true)) ORDER BY t.relname,c.conname) FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity' AND c.contype IN ('p','u','f') AND t.relname <> 'pharos_identity_manifest'), '[]'::json),
 'indexes', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',i.relname,'definition',pg_get_indexdef(i.oid)) ORDER BY t.relname,i.relname) FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity'), '[]'::json)
)::text AS catalog
"#;

#[cfg(test)]
pub(super) async fn initialize_exact_v1_fixture(
    migration_url: &str,
    app_url: &str,
) -> Result<DatabaseConnection> {
    let migrator = connect(migration_url, false).await?;
    let app = connect(app_url, true).await?;
    let app_identity = identity(&app).await?;
    let migration_identity = identity(&migrator).await?;
    if app_identity.0 != migration_identity.0
        || app_identity.1 == migration_identity.1
        || app_identity.2
    {
        return Err(PgIdentityError::InvalidRole);
    }
    let tx = migrator
        .begin()
        .await
        .map_err(|_| PgIdentityError::Unavailable)?;
    execute(&tx, "SET LOCAL lock_timeout = '5s'").await?;
    execute(
        &tx,
        "SELECT pg_catalog.pg_advisory_xact_lock(1346914633, 1)",
    )
    .await?;
    if one_bool(&tx, "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='pharos_identity') AS value").await? {
            return Err(PgIdentityError::AlreadyInitialized);
        }
    execute(&tx, "CREATE SCHEMA pharos_identity").await?;
    execute(&tx, "REVOKE ALL ON SCHEMA pharos_identity FROM PUBLIC").await?;
    execute(
        &tx,
        "SET LOCAL search_path = pharos_identity, pg_catalog, pg_temp",
    )
    .await?;
    schema::create_auth_tables(&tx)
        .await
        .map_err(|_| PgIdentityError::Unavailable)?;
    execute(&tx, "CREATE TABLE pharos_identity.pharos_identity_manifest (format_version integer NOT NULL, framework_revision text NOT NULL, plugins text NOT NULL, owner_role text NOT NULL, app_role text NOT NULL, instance_nonce text NOT NULL)").await?;
    let nonce = uuid::Uuid::new_v4().to_string();
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO pharos_identity.pharos_identity_manifest VALUES ($1,$2,$3,$4,$5,$6)",
        [
            1_i32.into(),
            REVISION.into(),
            PLUGINS.into(),
            migration_identity.1.clone().into(),
            app_identity.1.clone().into(),
            nonce.clone().into(),
        ],
    ))
    .await
    .map_err(|_| PgIdentityError::Unavailable)?;
    validate_catalog(&tx, IdentityCatalogVersion::V1).await?;
    let role = quote_ident(&app_identity.1);
    execute(
        &tx,
        &format!("GRANT USAGE ON SCHEMA pharos_identity TO {role}"),
    )
    .await?;
    execute(
        &tx,
        &format!("GRANT SELECT ON pharos_identity.pharos_identity_manifest TO {role}"),
    )
    .await?;
    for table in TABLES {
        execute(
            &tx,
            &format!(
                "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE pharos_identity.{} TO {role}",
                quote_ident(table)
            ),
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|_| PgIdentityError::Unavailable)?;
    if validate_app_version(&app, IdentityCatalogVersion::V1).await? != nonce {
        return Err(PgIdentityError::InvalidRole);
    }
    Ok(app)
}
