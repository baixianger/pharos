//! Fixed PG18 catalog reference. Physical renderings require independent measurement.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use serde_json::Value;
use super::store::Error;

pub(crate) async fn validate<C:ConnectionTrait>(db:&C,owner:&str,app:&str)->Result<(),Error>{
    set_diag(DIAG_NONE);
    if owner.is_empty()||app.is_empty()||owner==app {set_diag(DIAG_INPUT);return Err(Error::Unavailable)}
    let q=Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,[owner.into(),app.into()]);
    let row=match db.query_one_raw(q).await {
        Ok(Some(row)) => row,
        _ => {set_diag(DIAG_QUERY);return Err(Error::Unavailable)}
    };
    let raw:String=match row.try_get("","value") {
        Ok(raw) => raw,
        Err(_) => {set_diag(DIAG_QUERY);return Err(Error::Unavailable)}
    };
    validate_observation(&raw)
}
#[cfg(test)]
static LAST_DIAG:std::sync::atomic::AtomicU8=std::sync::atomic::AtomicU8::new(0);
const DIAG_NONE:u8=0;
const DIAG_INPUT:u8=1;
const DIAG_QUERY:u8=2;
const DIAG_JSON:u8=3;
const DIAG_TABLES:u8=4;
const DIAG_COLUMNS:u8=5;
const DIAG_CONSTRAINTS:u8=6;
const DIAG_INDEXES:u8=7;
const DIAG_SAFE:u8=8;
const DIAG_OTHER:u8=9;
const DIAG_MANIFEST:u8=10;
fn set_diag(code:u8) {
    #[cfg(test)]
    LAST_DIAG.store(code,std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    let _ = code;
}
#[cfg(test)]
pub(super) fn last_diagnostic()->&'static str {
    match LAST_DIAG.load(std::sync::atomic::Ordering::SeqCst) {
        DIAG_NONE => "none",
        DIAG_INPUT => "input",
        DIAG_QUERY => "query",
        DIAG_JSON => "json",
        DIAG_TABLES => "tables",
        DIAG_COLUMNS => "columns",
        DIAG_CONSTRAINTS => "constraints",
        DIAG_INDEXES => "indexes",
        DIAG_SAFE => "safe",
        DIAG_OTHER => "other",
        DIAG_MANIFEST => "manifest",
        _ => "unknown",
    }
}
fn validate_observation(raw:&str)->Result<(),Error> {
    let actual:Value=match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => {set_diag(DIAG_JSON);return Err(Error::Unavailable)}
    };
    let want=expected();
    if actual!=want {
        let code = if actual.get("tables") != want.get("tables") {
            DIAG_TABLES
        } else if actual.get("columns") != want.get("columns") {
            DIAG_COLUMNS
        } else if actual.get("constraints") != want.get("constraints") {
            DIAG_CONSTRAINTS
        } else if actual.get("indexes") != want.get("indexes") {
            DIAG_INDEXES
        } else if actual.get("safe") != want.get("safe") {
            DIAG_SAFE
        } else {
            DIAG_OTHER
        };
        set_diag(code);
        return Err(Error::Unavailable);
    }
    set_diag(DIAG_NONE);
    Ok(())
}
fn expected()->Value { serde_json::from_str(include_str!("generic_agent_catalog_v1.json")).expect("fixed generic agent v1 catalog JSON") }
const CATALOG:&str=r#"
WITH business_safety AS (WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role),
roles AS (SELECT o.oid AS owner_oid, a.oid AS app_oid, a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated
 FROM args JOIN pg_roles o ON o.rolname=args.owner_role JOIN pg_roles a ON a.rolname=args.app_role),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_agent_registry')
SELECT (
 NOT EXISTS (SELECT 1 FROM ns, roles WHERE ns.nspowner=roles.owner_oid AND NOT roles.elevated
   AND NOT pg_has_role(roles.app_oid,roles.owner_oid,'MEMBER')
   AND has_schema_privilege(roles.app_oid,ns.oid,'USAGE') AND NOT has_schema_privilege(roles.app_oid,ns.oid,'CREATE'))
 OR EXISTS (SELECT 1 FROM roles JOIN pg_roles r ON r.oid <> roles.app_oid WHERE pg_has_role(roles.app_oid,r.oid,'MEMBER'))
 OR EXISTS (SELECT 1 FROM ns, roles, LATERAL aclexplode(COALESCE(ns.nspacl,acldefault('n',ns.nspowner))) a
   WHERE a.grantee<>roles.owner_oid AND (a.grantee<>roles.app_oid OR a.privilege_type<>'USAGE' OR a.is_grantable))
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles
   WHERE c.relowner<>roles.owner_oid OR c.relkind NOT IN ('r','i') OR c.relpersistence<>'p' OR c.relispartition OR c.relrowsecurity OR c.relforcerowsecurity)
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles,
   LATERAL aclexplode(COALESCE(c.relacl,acldefault('r',c.relowner))) a
   WHERE c.relkind='r' AND a.grantee<>roles.owner_oid AND (a.grantee<>roles.app_oid OR a.is_grantable
     OR CASE WHEN c.relname='manifest' THEN a.privilege_type<>'SELECT' ELSE a.privilege_type NOT IN ('SELECT','INSERT') END))
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles WHERE c.relkind='r' AND (
   NOT has_table_privilege(roles.app_oid,c.oid,'SELECT')
   OR (c.relname NOT IN ('manifest') AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname IN ('manifest') AND has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'DELETE')
   OR has_table_privilege(roles.app_oid,c.oid,'TRUNCATE') OR has_table_privilege(roles.app_oid,c.oid,'REFERENCES')
   OR has_table_privilege(roles.app_oid,c.oid,'TRIGGER') OR has_table_privilege(roles.app_oid,c.oid,'MAINTAIN')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles, LATERAL aclexplode(a.attacl) x WHERE a.attacl IS NOT NULL AND NOT (((c.relname='agents' AND a.attname IN ('revoked')) OR (c.relname='channel_memberships' AND a.attname IN ('role','active'))) AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM (VALUES ('agents','revoked'),('channel_memberships','role'),('channel_memberships','active')) expected(table_name,column_name),roles WHERE NOT EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, LATERAL aclexplode(a.attacl) x WHERE c.relname=expected.table_name AND a.attname=expected.column_name AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND has_column_privilege(roles.app_oid,c.oid,a.attnum,'UPDATE') AND NOT ((c.relname='agents' AND a.attname IN ('revoked')) OR (c.relname='channel_memberships' AND a.attname IN ('role','active'))))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Four exact RI trigger shapes per fixed FK; no disabled or foreign triggers.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 8
 OR EXISTS (SELECT 1 FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace LEFT JOIN pg_constraint fk ON fk.oid=tr.tgconstraint LEFT JOIN pg_class source ON source.oid=fk.conrelid LEFT JOIN pg_class target ON target.oid=fk.confrelid LEFT JOIN pg_proc fn ON fn.oid=tr.tgfoid LEFT JOIN pg_namespace fn_ns ON fn_ns.oid=fn.pronamespace WHERE NOT tr.tgisinternal OR tr.tgenabled<>'O' OR tr.tgdeferrable OR tr.tginitdeferred OR tr.tgnargs<>0 OR octet_length(tr.tgargs)<>0 OR tr.tgattr::text<>'' OR tr.tgqual IS NOT NULL OR tr.tgoldtable IS NOT NULL OR tr.tgnewtable IS NOT NULL OR tr.tgtype IS DISTINCT FROM CASE fn.proname WHEN 'RI_FKey_check_ins' THEN 5 WHEN 'RI_FKey_check_upd' THEN 17 WHEN 'RI_FKey_noaction_del' THEN 9 WHEN 'RI_FKey_noaction_upd' THEN 17 ELSE NULL END OR fk.oid IS NULL OR fk.contype<>'f' OR fk.connamespace<>ns.oid OR source.relnamespace<>ns.oid OR target.relnamespace<>ns.oid OR fn_ns.nspname IS DISTINCT FROM 'pg_catalog' OR NOT ((tr.tgrelid=fk.conrelid AND fn.proname IN ('RI_FKey_check_ins','RI_FKey_check_upd')) OR (tr.tgrelid=fk.confrelid AND fn.proname IN ('RI_FKey_noaction_del','RI_FKey_noaction_upd'))))
 OR EXISTS (SELECT 1 FROM pg_constraint fk JOIN ns ON ns.oid=fk.connamespace CROSS JOIN (VALUES ('RI_FKey_check_ins'),('RI_FKey_check_upd'),('RI_FKey_noaction_del'),('RI_FKey_noaction_upd')) f(name) WHERE fk.contype='f' AND (SELECT count(*) FROM pg_trigger tr JOIN pg_proc fn ON fn.oid=tr.tgfoid WHERE tr.tgconstraint=fk.oid AND fn.proname=f.name)<>1)
 OR EXISTS (SELECT 1 FROM pg_rewrite r JOIN pg_class c ON c.oid=r.ev_class JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_collation x JOIN ns ON ns.oid=x.collnamespace)
 OR EXISTS (SELECT 1 FROM pg_conversion x JOIN ns ON ns.oid=x.connamespace)
 OR EXISTS (SELECT 1 FROM pg_operator x JOIN ns ON ns.oid=x.oprnamespace)
 OR EXISTS (SELECT 1 FROM pg_opclass x JOIN ns ON ns.oid=x.opcnamespace)
 OR EXISTS (SELECT 1 FROM pg_opfamily x JOIN ns ON ns.oid=x.opfnamespace)
 OR EXISTS (SELECT 1 FROM pg_statistic_ext x JOIN ns ON ns.oid=x.stxnamespace)
 OR EXISTS (SELECT 1 FROM pg_ts_config x JOIN ns ON ns.oid=x.cfgnamespace)
 OR EXISTS (SELECT 1 FROM pg_ts_dict x JOIN ns ON ns.oid=x.dictnamespace)
 OR EXISTS (SELECT 1 FROM pg_ts_parser x JOIN ns ON ns.oid=x.prsnamespace)
 OR EXISTS (SELECT 1 FROM pg_ts_template x JOIN ns ON ns.oid=x.tmplnamespace)
 OR EXISTS (SELECT 1 FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace
   WHERE c.contype NOT IN ('p','u','f','c','n') OR NOT c.convalidated OR NOT c.conenforced
      OR NOT c.conislocal OR c.coninhcount<>0 OR c.connoinherit IS DISTINCT FROM (c.contype IN ('p','u','f')) OR c.conparentid<>0 OR c.contypid<>0
      OR (c.contype <> 'f' AND (c.condeferrable OR c.condeferred OR c.confrelid<>0))
      OR (c.contype='f' AND (c.confupdtype<>'a' OR c.confdeltype<>'a' OR c.confmatchtype<>'s'
          OR NOT EXISTS (SELECT 1 FROM pg_class ref WHERE ref.oid=c.confrelid AND ref.relnamespace=ns.oid))))
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 24
 OR EXISTS (SELECT 1 FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace
   LEFT JOIN pg_class t ON t.oid=c.conrelid LEFT JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=c.conkey[1]
   WHERE c.contype='n' AND (t.oid IS NULL OR t.relnamespace<>ns.oid OR t.relkind<>'r' OR a.attnum IS NULL
     OR a.attnum<=0 OR a.attisdropped OR NOT a.attnotnull OR c.conkey IS DISTINCT FROM ARRAY[a.attnum]::smallint[]))
 OR EXISTS (SELECT 1 FROM pg_class t JOIN ns ON ns.oid=t.relnamespace JOIN pg_attribute a ON a.attrelid=t.oid
   WHERE t.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND
   (SELECT count(*) FROM pg_constraint c WHERE c.connamespace=ns.oid AND c.conrelid=t.oid AND c.contype='n' AND c.conkey=ARRAY[a.attnum]::smallint[]) <> CASE WHEN a.attnotnull THEN 1 ELSE 0 END)
 OR EXISTS (SELECT 1 FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN ns ON ns.oid=t.relnamespace
   JOIN pg_class idx ON idx.oid=x.indexrelid JOIN pg_am am ON am.oid=idx.relam
   WHERE NOT x.indisvalid OR NOT x.indisready OR NOT x.indislive OR NOT x.indimmediate OR x.indisexclusion
     OR x.indnullsnotdistinct OR x.indisclustered OR x.indisreplident OR x.indpred IS NOT NULL OR x.indexprs IS NOT NULL
     OR x.indnkeyatts<>x.indnatts OR am.amname<>'btree'
     OR EXISTS (SELECT 1 FROM unnest(x.indoption) AS opt WHERE opt<>0)
     OR EXISTS (SELECT 1 FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum JOIN LATERAL (SELECT v.collid FROM unnest(x.indcollation) WITH ORDINALITY v(collid,ord) WHERE v.ord=k.ord) coll ON true WHERE coll.collid IS DISTINCT FROM a.attcollation)
     OR EXISTS (SELECT 1 FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord)
       LEFT JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum
       LEFT JOIN LATERAL (SELECT o.opcname,n.nspname FROM unnest(x.indclass) WITH ORDINALITY v(opcoid,ord)
         JOIN pg_opclass o ON o.oid=v.opcoid JOIN pg_namespace n ON n.oid=o.opcnamespace WHERE v.ord=k.ord) op ON true
       WHERE a.attnum IS NULL OR op.nspname IS DISTINCT FROM 'pg_catalog'
         OR op.opcname IS DISTINCT FROM CASE WHEN a.atttypid='pg_catalog.bool'::regtype THEN 'bool_ops' WHEN a.atttypid='pg_catalog.text'::regtype THEN 'text_ops' WHEN a.atttypid='pg_catalog.bytea'::regtype THEN 'bytea_ops' WHEN a.atttypid='pg_catalog.int8'::regtype THEN 'int8_ops' ELSE '' END))
) AS bad)
SELECT json_build_object(
 'tables',COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_agent_registry' AND c.relkind='r'),'[]'::json),
 'columns',COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace WHERE n.nspname='pharos_agent_registry' AND c.relkind='r'),'[]'::json),
 'constraints',COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,ref.relname,c.confkey,CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C") FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace LEFT JOIN pg_class ref ON ref.oid=c.confrelid WHERE n.nspname='pharos_agent_registry' AND c.contype<>'n'),'[]'::json),
 'indexes',COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,(SELECT json_agg(a.attname ORDER BY k.ord) FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum)) ORDER BY t.relname COLLATE "C",i.relname COLLATE "C") FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_agent_registry'),'[]'::json),
 'safe', (SELECT NOT bad FROM business_safety)
)::text AS value
"#;


/// Both open and initialize stay closed until a separate physical measurement is accepted.
pub(crate) fn measured()->bool { crate::business::measured_pg::generic_agent() }
/// Uses the same verified identity pool and exact independent namespace binding.
pub(super) async fn validate_namespace(checked:&crate::identity::PgIdentityStore)->super::store::Result<()> {
 if !measured(){return Err(Error::MissingCapability)}
 validate_namespace_inner(checked).await
}
async fn validate_namespace_inner(checked:&crate::identity::PgIdentityStore)->super::store::Result<()> {
 tokio::time::timeout(std::time::Duration::from_secs(30),async {
  let identity=crate::control::initializer::checked_identity(checked).await.map_err(|_|Error::Unavailable)?;
  crate::control::PgControlStore::open(checked).await.map_err(|_|Error::Unavailable)?;
  let db=checked.database();validate(&db,&identity.1,&identity.2).await?;
  let q=Statement::from_string(DbBackend::Postgres,"SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_agent_registry.manifest".to_owned());
  let rows=db.query_all_raw(q).await.map_err(|_|Error::Unavailable)?;if rows.len()!=1{set_diag(DIAG_MANIFEST);return Err(Error::Unavailable)}
  let row=&rows[0];let version:i32=row.try_get("","format_version").map_err(|_|{set_diag(DIAG_MANIFEST);Error::Unavailable})?;
  let database:String=row.try_get("","identity_database").map_err(|_|{set_diag(DIAG_MANIFEST);Error::Unavailable})?;let owner:String=row.try_get("","owner_role").map_err(|_|{set_diag(DIAG_MANIFEST);Error::Unavailable})?;let app:String=row.try_get("","app_role").map_err(|_|{set_diag(DIAG_MANIFEST);Error::Unavailable})?;let nonce:String=row.try_get("","nonce").map_err(|_|{set_diag(DIAG_MANIFEST);Error::Unavailable})?;
  if version!=1||(database,owner,app,nonce)!=identity{set_diag(DIAG_MANIFEST);return Err(Error::Unavailable)}Ok(())
 }).await.map_err(|_|Error::Unavailable)?
}
/// Fixture entry is available only to unit-test builds and requires the held,
/// verified private target descriptor throughout initialization and open.
#[cfg(test)]
pub(super) async fn validate_fixture(checked:&crate::identity::PgIdentityStore,permit:&crate::control::initializer::GenericAgentFixturePermit)->super::store::Result<()> {
 permit.check(checked).await.map_err(|_|Error::Unavailable)?;
 validate_namespace_inner(checked).await?;
 permit.check(checked).await.map_err(|_|Error::Unavailable)
}
#[cfg(test)] mod tests {
 use super::{expected,last_diagnostic,measured,validate_observation};
 #[test] fn fixed_generic_catalog_rejects_object_and_acl_drift(){
  assert!(!measured());let v=expected();assert!(validate_observation(&v.to_string()).is_ok());assert_eq!(last_diagnostic(),"none");
  for field in ["tables","columns","constraints","indexes"] {let mut altered=v.clone();altered[field].as_array_mut().unwrap().pop();assert!(validate_observation(&altered.to_string()).is_err(),"{field}");assert_eq!(last_diagnostic(),field);}
  let mut altered=v.clone();altered["columns"][0][3]=false.into();assert!(validate_observation(&altered.to_string()).is_err());assert_eq!(last_diagnostic(),"columns");
  let mut unsafe_acl=v.clone();unsafe_acl["safe"]=false.into();assert!(validate_observation(&unsafe_acl.to_string()).is_err());assert_eq!(last_diagnostic(),"safe");
  assert!(validate_observation("{}").is_err());assert_eq!(last_diagnostic(),"tables");assert!(validate_observation("not json").is_err());assert_eq!(last_diagnostic(),"json");
 }
}

/// Test-only physical measurement on a disposable PG18.7 store.
#[cfg(test)]
mod measure {
    use super::*;
    use better_auth::seaorm::sea_orm::{DbBackend, Statement};
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a disposable PG18 store with initialized identity and a private config file"]
    async fn print_physical_catalog() {
        let path = std::path::PathBuf::from(std::env::var_os("PHAROS_PG_AGENT_CONFIG").unwrap());
        let raw = std::fs::read_to_string(&path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let app = v["app_url"].as_str().unwrap().to_owned();
        let migration = v["migration_url"].as_str().unwrap().to_owned();
        let identity = crate::identity::PgIdentityStore::open(&app).await.unwrap();
        if let Err(e) = crate::control::initializer::initialize_generic_agent_for_measurement(
            &identity,
            crate::control::initializer::MigrationCredential(&migration),
        )
        .await
        {
            println!("PHASE={} ERR={e:?} (continuing)", crate::control::initializer::last_init_phase());
        }
        let (_, owner, app_role, _) = crate::control::initializer::checked_identity(&identity)
            .await
            .unwrap();
        let q = Statement::from_sql_and_values(DbBackend::Postgres, CATALOG, [owner.into(), app_role.into()]);
        let row = identity.database().query_one_raw(q).await.unwrap().unwrap();
        let value: String = row.try_get("", "value").unwrap();
        println!("CATALOG_JSON={value}");
    }
}
