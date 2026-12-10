//! Directory v2 independent catalog validator. Candidate strings require real PG18 measurement.
use super::*;
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
// Release seal changes only after independent PG18 measurement and review.
pub(super) const PHYSICAL_EXPECTATION_REVIEWED:bool=false;
pub(crate) async fn validate_witness<C:ConnectionTrait>(db:&C)->Result<()> {
 if !crate::business::measured_pg::directory(){return Err(Error::MissingCapability)}
 let rows=db.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT current_database()::text AS database,instance_nonce::text AS nonce,owner_role,app_role FROM pharos_identity.pharos_identity_manifest WHERE format_version=2")).await.map_err(|_|Error::Unavailable)?;
 if rows.len()!=1{return Err(Error::Unavailable)}let r=&rows[0];
 let database:String=r.try_get("","database").map_err(|_|Error::Unavailable)?;let nonce:String=r.try_get("","nonce").map_err(|_|Error::Unavailable)?;let owner:String=r.try_get("","owner_role").map_err(|_|Error::Unavailable)?;let app:String=r.try_get("","app_role").map_err(|_|Error::Unavailable)?;
 validate(db,&database,&nonce,&owner,&app).await
}

/// This fixed comparison, not the DDL used to create the database, is the gate.
/// The caller supplies only checked identity-derived database and role values.
pub(super) async fn validate<C:ConnectionTrait>(db:&C,database:&str,nonce:&str,owner:&str,app:&str)->Result<()> {
 if db.get_database_backend()!=DbBackend::Postgres||owner.is_empty()||app.is_empty()||owner==app||uuid::Uuid::parse_str(nonce).is_err(){return Err(Error::Unavailable)}
 let rows=db.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,MANIFEST,vec![database.into(),nonce.into(),owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?;
 if rows.len()!=1||!rows[0].try_get::<bool>("","ok").map_err(|_|Error::Unavailable)? {return Err(Error::Unavailable)}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 let rendered:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
 let actual:serde_json::Value=serde_json::from_str(&rendered).map_err(|_|Error::Unavailable)?;
 let expected:serde_json::Value=serde_json::from_str(include_str!("directory-catalog-v2.json")).map_err(|_|Error::Unavailable)?;
 if actual!=expected{return Err(Error::Unavailable)}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,SAFETY,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 if !row.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}Ok(())
}
const MANIFEST:&str=r#"SELECT (count(*)=1 AND bool_and(d.singleton AND d.format_version=2 AND d.identity_database=$1 AND d.identity_nonce=$2::uuid AND d.owner_role=$3 AND d.app_role=$4) AND current_database()=$1 AND current_user=$4 AND session_user=$4) AS ok FROM pharos_directory.manifest d"#;
const CATALOG:&str=r#"
SELECT json_build_object(
 'tables',COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_directory' AND c.relkind='r'),'[]'::json),
 'columns',COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON (d.adrelid,d.adnum)=(a.attrelid,a.attnum) LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace WHERE n.nspname='pharos_directory' AND c.relkind='r'),'[]'::json),
 'constraints',COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,c.condeferrable,c.condeferred,CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END,CASE WHEN c.contype='f' THEN ref.relname ELSE NULL END,CASE WHEN c.contype='f' THEN c.confkey ELSE NULL END,CASE WHEN c.contype='f' THEN c.confdeltype::text ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C") FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace LEFT JOIN pg_class ref ON ref.oid=c.confrelid WHERE n.nspname='pharos_directory' AND c.contype<>'n'),'[]'::json),
 'indexes',COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,(SELECT json_agg(a.attname ORDER BY k.ordinality) FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ordinality) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum)) ORDER BY t.relname COLLATE "C",i.relname COLLATE "C") FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_directory'),'[]'::json)
)::text AS value WHERE $1::text<>$2::text
"#;
const SAFETY:&str=r#"
WITH roles AS (SELECT o.oid AS owner_oid,a.oid AS app_oid,a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated FROM pg_roles o,pg_roles a WHERE o.rolname=$1 AND a.rolname=$2),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_directory')
SELECT (EXISTS(SELECT 1 FROM ns,roles WHERE ns.nspowner=roles.owner_oid AND NOT roles.elevated AND NOT pg_has_role(roles.app_oid,roles.owner_oid,'MEMBER') AND has_schema_privilege(roles.app_oid,ns.oid,'USAGE') AND NOT has_schema_privilege(roles.app_oid,ns.oid,'CREATE'))
 AND NOT EXISTS(SELECT 1 FROM ns,roles,LATERAL aclexplode(COALESCE(ns.nspacl,acldefault('n',ns.nspowner))) a WHERE a.grantee<>roles.owner_oid AND (a.grantee<>roles.app_oid OR a.privilege_type<>'USAGE' OR a.is_grantable))
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relowner<>roles.owner_oid OR c.relkind NOT IN ('r','i') OR c.relpersistence<>'p' OR c.relispartition OR c.relrowsecurity OR c.relforcerowsecurity)
 AND NOT EXISTS(SELECT 1 FROM roles JOIN pg_roles r ON r.oid<>roles.app_oid WHERE pg_has_role(roles.app_oid,r.oid,'MEMBER'))
 AND NOT EXISTS(SELECT 1 FROM pg_constraint fk JOIN pg_class target ON target.oid=fk.confrelid JOIN ns ON ns.oid=target.relnamespace JOIN pg_class source ON source.oid=fk.conrelid WHERE fk.contype='f' AND source.relnamespace<>ns.oid)
 AND NOT EXISTS(SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace JOIN pg_trigger t ON t.tgrelid=c.oid WHERE NOT t.tgisinternal)
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND (NOT has_table_privilege(roles.app_oid,c.oid,'SELECT') OR (c.relname='manifest' AND (has_table_privilege(roles.app_oid,c.oid,'INSERT') OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'DELETE'))) OR (c.relname<>'manifest' AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT')) OR (c.relname IN ('sessions','session_channels') AND NOT has_table_privilege(roles.app_oid,c.oid,'DELETE')) OR (c.relname='presence' AND has_table_privilege(roles.app_oid,c.oid,'DELETE')) OR (c.relname IN ('presence','sessions','session_channels') AND NOT has_column_privilege(roles.app_oid,c.oid,'lock_marker','UPDATE'))))
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles,LATERAL aclexplode(COALESCE(c.relacl,acldefault('r',c.relowner))) x WHERE c.relkind='r' AND x.grantee<>roles.owner_oid AND (x.grantee<>roles.app_oid OR x.is_grantable OR x.privilege_type NOT IN ('SELECT','INSERT','DELETE') OR (c.relname IN ('manifest','presence') AND x.privilege_type='DELETE') OR (c.relname='manifest' AND x.privilege_type<>'SELECT')))
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped,roles,LATERAL aclexplode(COALESCE(a.attacl,'{}'::aclitem[])) x WHERE x.grantee<>roles.owner_oid AND (x.grantee<>roles.app_oid OR x.is_grantable OR x.privilege_type<>'UPDATE' OR a.attname NOT IN ('lock_marker','owner_principal','owner_member','display_name','last_seen','name','provider','project_ref')))
 AND NOT EXISTS(SELECT 1 FROM (VALUES ('presence','owner_principal'),('presence','owner_member'),('presence','display_name'),('presence','last_seen'),('presence','lock_marker'),('sessions','owner_principal'),('sessions','owner_member'),('sessions','name'),('sessions','provider'),('sessions','project_ref'),('sessions','lock_marker'),('session_channels','lock_marker')) v(tbl,col),ns,roles WHERE NOT has_column_privilege(roles.app_oid,format('%I.%I',ns.nspname,v.tbl),v.col,'UPDATE'))
) AS ok
"#;

/// Runs only within the existing dedicated isolated PG fixture. These changes
/// are committed solely to that disposable DB and are restored before return.
#[cfg(test)]
pub(super) async fn fixture_acl_drift(owner_db:&better_auth::seaorm::sea_orm::DatabaseConnection,app_db:&better_auth::seaorm::sea_orm::DatabaseConnection,identity:&(String,String,String,String))->Result<()> {
 use better_auth::seaorm::sea_orm::ConnectionTrait;
 let (database,owner,app,nonce)=identity;
 validate(app_db,database,nonce,owner,app).await?;
 let role=format!("\"{}\"",app.replace('"',"\"\""));
 // Never interpolate anything except an independently validated quoted role.
 let revoke=format!("REVOKE UPDATE(lock_marker) ON pharos_directory.sessions FROM {role}");
 let restore=format!("GRANT UPDATE(lock_marker) ON pharos_directory.sessions TO {role}");
 owner_db.execute_unprepared(&revoke).await.map_err(|_|Error::Unavailable)?;
 let rejected=validate(app_db,database,nonce,owner,app).await.is_err();
 let restored=owner_db.execute_unprepared(&restore).await.is_ok();
 if !rejected||!restored{return Err(Error::Unavailable)}
 validate(app_db,database,nonce,owner,app).await?;
 let grant=format!("GRANT UPDATE(node_id) ON pharos_directory.sessions TO {role}");
 let undo=format!("REVOKE UPDATE(node_id) ON pharos_directory.sessions FROM {role}");
 owner_db.execute_unprepared(&grant).await.map_err(|_|Error::Unavailable)?;
 let rejected=validate(app_db,database,nonce,owner,app).await.is_err();
 let restored=owner_db.execute_unprepared(&undo).await.is_ok();
 if !rejected||!restored{return Err(Error::Unavailable)}
 validate(app_db,database,nonce,owner,app).await
}
/// Strict candidate v1 source inventory used only while offline tables are locked.
pub(super) async fn validate_v1_owner<C:ConnectionTrait>(db:&C,database:&str,nonce:&str,owner:&str,app:&str)->Result<()> {
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (count(*)=1 AND bool_and(singleton AND format_version=1 AND identity_nonce=$2::uuid AND identity_database=$1 AND owner_role=$3 AND app_role=$4) AND current_database()=$1 AND current_user=$3 AND session_user=$3) AS ok FROM pharos_directory.manifest",vec![database.into(),nonce.into(),owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 if !row.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 let actual:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
 let a:serde_json::Value=serde_json::from_str(&actual).map_err(|_|Error::Unavailable)?;let expected:serde_json::Value=serde_json::from_str(include_str!("directory-catalog-v1.json")).map_err(|_|Error::Unavailable)?;
 if a!=expected{return Err(Error::Unavailable)}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,V1_SAFETY,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 if !row.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}Ok(())
}
const V1_SAFETY:&str=r#"WITH roles AS (SELECT o.oid own,a.oid app,a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls elevated FROM pg_roles o,pg_roles a WHERE o.rolname=$1 AND a.rolname=$2), ns AS (SELECT * FROM pg_namespace WHERE nspname='pharos_directory')
SELECT (EXISTS(SELECT 1 FROM ns,roles WHERE nspowner=own AND NOT elevated AND NOT pg_has_role(app,own,'MEMBER') AND has_schema_privilege(app,ns.oid,'USAGE') AND NOT has_schema_privilege(app,ns.oid,'CREATE'))
 AND NOT EXISTS(SELECT 1 FROM roles JOIN pg_roles r ON r.oid<>roles.app WHERE pg_has_role(roles.app,r.oid,'MEMBER'))
 AND NOT EXISTS(SELECT 1 FROM ns,roles,LATERAL aclexplode(COALESCE(ns.nspacl,acldefault('n',ns.nspowner))) a WHERE a.grantee<>roles.own AND (a.grantee<>roles.app OR a.privilege_type<>'USAGE' OR a.is_grantable))
 AND NOT EXISTS(SELECT 1 FROM pg_constraint fk JOIN pg_class target ON target.oid=fk.confrelid JOIN ns ON ns.oid=target.relnamespace JOIN pg_class source ON source.oid=fk.conrelid WHERE fk.contype='f' AND source.relnamespace<>ns.oid)
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND (NOT has_table_privilege(roles.app,c.oid,'SELECT') OR (c.relname<>'manifest' AND NOT has_table_privilege(roles.app,c.oid,'INSERT')) OR (c.relname IN ('sessions','session_channels') AND NOT has_table_privilege(roles.app,c.oid,'DELETE')) OR (c.relname IN ('manifest','presence') AND has_table_privilege(roles.app,c.oid,'DELETE'))))
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relowner<>roles.own OR c.relkind NOT IN ('r','i') OR c.relpersistence<>'p' OR c.relrowsecurity OR c.relforcerowsecurity)
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace JOIN pg_trigger t ON t.tgrelid=c.oid WHERE NOT t.tgisinternal)
 AND NOT EXISTS(SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace,roles,LATERAL aclexplode(COALESCE(c.relacl,acldefault('r',c.relowner))) x WHERE c.relkind='r' AND x.grantee<>roles.own AND (x.grantee<>roles.app OR x.is_grantable OR x.privilege_type NOT IN ('SELECT','INSERT','DELETE') OR (c.relname IN ('manifest','presence') AND x.privilege_type='DELETE') OR (c.relname='manifest' AND x.privilege_type<>'SELECT')))
 AND NOT EXISTS(SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped,roles,LATERAL aclexplode(COALESCE(a.attacl,'{}'::aclitem[])) x WHERE x.grantee<>roles.own AND (x.grantee<>roles.app OR x.is_grantable OR x.privilege_type<>'UPDATE' OR a.attname NOT IN ('owner_principal','owner_member','display_name','last_seen','name','provider','project_ref')))) AS ok"#;

pub(super) async fn validate_v2_owner<C:ConnectionTrait>(db:&C,database:&str,nonce:&str,owner:&str,app:&str)->Result<()> {
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (count(*)=1 AND bool_and(singleton AND format_version=2 AND identity_nonce=$2::uuid AND identity_database=$1 AND owner_role=$3 AND app_role=$4) AND current_database()=$1 AND current_user=$3 AND session_user=$3) AS ok FROM pharos_directory.manifest",vec![database.into(),nonce.into(),owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 if !row.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 let actual:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;let a:serde_json::Value=serde_json::from_str(&actual).map_err(|_|Error::Unavailable)?;let expected:serde_json::Value=serde_json::from_str(include_str!("directory-catalog-v2.json")).map_err(|_|Error::Unavailable)?;
 if a!=expected{return Err(Error::Unavailable)}let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,SAFETY,vec![owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
 if !row.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)?{return Err(Error::Unavailable)}Ok(())
}
