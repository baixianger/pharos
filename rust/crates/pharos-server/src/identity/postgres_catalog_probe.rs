//! Opt-in measurement of the generated PostgreSQL identity schema, not validation.
use super::schema;
use better_auth::seaorm::sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DbBackend, Statement, TransactionTrait,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

const NS: &str = "pharos_identity_catalog_probe";

// All SQL identifiers here are static, never interpolated from configuration.
const CATALOG: &str = r#"
SELECT json_build_object(
 'tables', COALESCE((SELECT json_agg(t.relname ORDER BY t.relname) FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity_catalog_probe' AND t.relkind='r'), '[]'::json),
 'columns', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',a.attname,'type',format_type(a.atttypid,a.atttypmod),'not_null',a.attnotnull,'default',pg_get_expr(d.adbin,d.adrelid)) ORDER BY t.relname,a.attnum) FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid=t.oid AND d.adnum=a.attnum WHERE n.nspname='pharos_identity_catalog_probe' AND t.relkind='r'), '[]'::json),
 'constraints', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',c.conname,'kind',c.contype::text,'definition',pg_get_constraintdef(c.oid,true)) ORDER BY t.relname,c.conname) FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity_catalog_probe' AND c.contype IN ('p','u','f')), '[]'::json),
 'indexes', COALESCE((SELECT json_agg(json_build_object('table',t.relname,'name',i.relname,'definition',pg_get_indexdef(i.oid)) ORDER BY t.relname,i.relname) FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_identity_catalog_probe'), '[]'::json)
)::text AS catalog
"#;

// PostgreSQL 18 reports NOT NULL constraints in pg_constraint. Preserve the
// observed values, including OIDs, rather than assuming a canonical flag set.
const NOT_NULL_CATALOG: &str = r#"
WITH relations AS (
    SELECT t.oid, t.relname
    FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace
    WHERE n.nspname='pharos_identity_catalog_probe' AND t.relkind='r'
), probe_not_null AS (
    SELECT c.* FROM pg_constraint c JOIN relations t ON t.oid=c.conrelid
    WHERE c.contype='n'
), flag_combinations AS (
    SELECT convalidated, conenforced, condeferrable, condeferred, conislocal,
           coninhcount, connoinherit, conparentid, contypid, confrelid, count(*) AS occurrences
    FROM probe_not_null
    GROUP BY convalidated, conenforced, condeferrable, condeferred, conislocal,
             coninhcount, connoinherit, conparentid, contypid, confrelid
)
SELECT json_build_object(
 'constraints', COALESCE((
   SELECT json_agg(json_build_object(
     'table',t.relname,'column',a.attname,'attnum',a.attnum,'constraint',c.conname,'conkey',c.conkey,
     'convalidated',c.convalidated,'conenforced',c.conenforced,
     'condeferrable',c.condeferrable,'condeferred',c.condeferred,
     'conislocal',c.conislocal,'coninhcount',c.coninhcount,'connoinherit',c.connoinherit,
     'conparentid',c.conparentid::bigint,'contypid',c.contypid::bigint,'confrelid',c.confrelid::bigint
   ) ORDER BY t.relname,c.conname,a.attnum)
   FROM probe_not_null c JOIN relations t ON t.oid=c.conrelid
   LEFT JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=ANY(c.conkey)
 ), '[]'::json),
 'per_column', COALESCE((
   SELECT json_agg(json_build_object('table',t.relname,'column',a.attname,'attnum',a.attnum,
     'attnotnull',a.attnotnull,'count',(SELECT count(*) FROM probe_not_null c WHERE c.conrelid=t.oid AND a.attnum=ANY(c.conkey)))
     ORDER BY t.relname,a.attnum)
   FROM relations t JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum>0 AND NOT a.attisdropped
 ), '[]'::json),
 'distinct_flags', COALESCE((
   SELECT json_agg(json_build_object(
     'convalidated',convalidated,'conenforced',conenforced,'condeferrable',condeferrable,
     'condeferred',condeferred,'conislocal',conislocal,'coninhcount',coninhcount,
     'connoinherit',connoinherit,'conparentid',conparentid::bigint,
     'contypid',contypid::bigint,'confrelid',confrelid::bigint,'count',occurrences)
     ORDER BY convalidated,conenforced,condeferrable,condeferred,conislocal,
              coninhcount,connoinherit,conparentid,contypid,confrelid)
   FROM flag_combinations
 ), '[]'::json)
)::text AS catalog
"#;

#[tokio::test]
#[ignore = "requires private PHAROS_PG_TEST_CONFIG and explicit project evidence path"]
async fn postgres_identity_generated_catalog_probe() {
    // Report only fixed messages: database/URL errors can contain credentials.
    if run().await.is_err() {
        panic!("PostgreSQL identity catalog probe failed; no database details printed");
    }
}

async fn run() -> Result<(), ()> {
    let config_path = PathBuf::from(std::env::var_os("PHAROS_PG_TEST_CONFIG").ok_or(())?);
    let meta = fs::symlink_metadata(&config_path).map_err(|_| ())?;
    if !meta.file_type().is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(());
    }
    let config: Value =
        serde_json::from_slice(&fs::read(config_path).map_err(|_| ())?).map_err(|_| ())?;
    if config.as_object().ok_or(())?.len() != 1 {
        return Err(());
    }
    let url = config.get("url").and_then(Value::as_str).ok_or(())?;
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(());
    }
    let output = PathBuf::from(std::env::var_os("PHAROS_PG_TEST_EVIDENCE").ok_or(())?);
    let evidence_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence")
        .canonicalize()
        .map_err(|_| ())?;
    let parent = output.parent().ok_or(())?.canonicalize().map_err(|_| ())?;
    if !parent.starts_with(evidence_root) || output.file_name().is_none() {
        return Err(());
    }
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .connect_timeout(std::time::Duration::from_secs(10))
        .acquire_timeout(std::time::Duration::from_secs(10))
        .sqlx_logging(false);
    let db = Database::connect(options).await.map_err(|_| ())?;
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(());
    }
    let tx = db.begin().await.map_err(|_| ())?;
    let measured: Result<Value, ()> = async {
        tx.execute_raw(Statement::from_string(DbBackend::Postgres, "SET LOCAL statement_timeout = '10s'".to_owned())).await.map_err(|_| ())?;
        let exists = tx.query_one_raw(Statement::from_string(DbBackend::Postgres, format!("SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname='{NS}') AS present"))).await.map_err(|_| ())?.ok_or(())?.try_get::<bool>("", "present").map_err(|_| ())?;
        if exists { return Err(()); }
        tx.execute_raw(Statement::from_string(DbBackend::Postgres, format!("CREATE SCHEMA {NS}"))).await.map_err(|_| ())?;
        tx.execute_raw(Statement::from_string(DbBackend::Postgres, format!("SET LOCAL search_path TO {NS}, pg_catalog"))).await.map_err(|_| ())?;
        schema::create_auth_tables(&tx).await.map_err(|_| ())?;
        let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres, CATALOG.to_owned())).await.map_err(|_| ())?.ok_or(())?;
        let raw: String = row.try_get("", "catalog").map_err(|_| ())?;
        let catalog: Value = serde_json::from_str(&raw).map_err(|_| ())?;
        if catalog["tables"].as_array().ok_or(())?.len() != 11 { return Err(()); }
        let named = ["session_userId_idx", "account_userId_idx", "verification_identifier_idx", "member_organizationId_idx", "member_userId_idx", "invitation_organizationId_idx", "invitation_email_idx", "team_organizationId_idx", "teamMember_teamId_idx", "teamMember_userId_idx", "organizationRole_organizationId_idx", "organizationRole_role_idx", "deviceCode_deviceCode_uidx", "deviceCode_userCode_uidx"];
        let indexes = catalog["indexes"].as_array().ok_or(())?;
        if named.iter().any(|name| indexes.iter().filter(|item| item["name"] == *name).count() != 1) { return Err(()); }
        // Match the production manifest's six column declarations without
        // inserting or inspecting any identity data.
        tx.execute_raw(Statement::from_string(DbBackend::Postgres, "CREATE TABLE pharos_identity_manifest (format_version integer NOT NULL, framework_revision text NOT NULL, plugins text NOT NULL, owner_role text NOT NULL, app_role text NOT NULL, instance_nonce text NOT NULL)".to_owned())).await.map_err(|_| ())?;
        let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres, NOT_NULL_CATALOG.to_owned())).await.map_err(|_| ())?.ok_or(())?;
        let raw: String = row.try_get("", "catalog").map_err(|_| ())?;
        let not_null: Value = serde_json::from_str(&raw).map_err(|_| ())?;
        Ok(json!({"scope":"generated identity schema measurement; not production validation", "catalog":catalog, "not_null":not_null}))
    }.await;
    tx.rollback().await.map_err(|_| ())?;
    let artifact = serde_json::to_vec_pretty(&measured?).map_err(|_| ())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(output)
        .map_err(|_| ())?;
    file.write_all(&artifact).map_err(|_| ())?;
    file.write_all(b"\n").map_err(|_| ())?;
    Ok(())
}
