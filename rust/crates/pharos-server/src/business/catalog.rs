//! Fixed PG18 catalog reference. Physical renderings require independent measurement.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use serde_json::Value;
use super::store::Error;

pub(crate) async fn validate<C:ConnectionTrait>(db:&C,owner:&str,app:&str)->Result<(),Error>{
    if owner.is_empty()||app.is_empty()||owner==app {return Err(Error::Unavailable)}
    let q=Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,[owner.into(),app.into()]);
    let row=db.query_one_raw(q).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
    let raw:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
    let actual:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
    if !matches_reference(&actual){return Err(Error::Unavailable)}
    Ok(())
}
pub(crate) async fn validate_v8<C:ConnectionTrait>(db:&C,owner:&str,app:&str)->Result<(),Error>{
    if owner.is_empty() || app.is_empty() || owner==app {return Err(Error::Unavailable)}
    let query=CATALOG.replace("<> 56\n", "<> 52\n");
    let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,query,[owner.into(),app.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
    let raw:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
    let actual:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
    let expected:Value=serde_json::from_str(include_str!("catalog_v8-unmeasured.json")).map_err(|_|Error::Unavailable)?;
    if actual!=expected {return Err(Error::Unavailable)} Ok(())
}
fn matches_reference(actual:&Value)->bool { actual==&expected() }
fn expected()->Value { serde_json::from_str(include_str!("catalog_v10-unmeasured.json")).expect("fixed unmeasured business v10 catalog JSON") }
const CATALOG:&str=r#"
WITH business_safety AS (WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role),
roles AS (SELECT o.oid AS owner_oid, a.oid AS app_oid, a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated
 FROM args JOIN pg_roles o ON o.rolname=args.owner_role JOIN pg_roles a ON a.rolname=args.app_role),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_business')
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
   OR (c.relname <> 'manifest' AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname = 'manifest' AND has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'DELETE')
   OR has_table_privilege(roles.app_oid,c.oid,'TRUNCATE') OR has_table_privilege(roles.app_oid,c.oid,'REFERENCES')
   OR has_table_privilege(roles.app_oid,c.oid,'TRIGGER') OR has_table_privilege(roles.app_oid,c.oid,'MAINTAIN')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles, LATERAL aclexplode(a.attacl) x WHERE a.attacl IS NOT NULL AND NOT (((c.relname='tenant_lifecycle' AND a.attname='lock_marker') OR (c.relname='channel_members' AND a.attname IN ('lock_marker','active','role')) OR (c.relname='threads' AND a.attname='lock_marker') OR (c.relname='messages' AND a.attname='lock_marker') OR (c.relname='channels' AND a.attname='next_event') OR (c.relname='worker_grants' AND a.attname IN ('lock_marker','session_ref','project_ref','expires_at','revision','enabled')) OR (c.relname='worker_attempts' AND a.attname IN ('state','lease_epoch','lease_expires','result')) OR (c.relname='tasks' AND a.attname IN ('state','revision','result'))) AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM (VALUES ('tenant_lifecycle','lock_marker'),('channel_members','lock_marker'),('channel_members','active'),('channel_members','role'),('threads','lock_marker'),('messages','lock_marker'),('channels','next_event'),('worker_grants','lock_marker'),('worker_grants','session_ref'),('worker_grants','project_ref'),('worker_grants','expires_at'),('worker_grants','revision'),('worker_grants','enabled'),('worker_attempts','state'),('worker_attempts','lease_epoch'),('worker_attempts','lease_expires'),('worker_attempts','result'),('tasks','state'),('tasks','revision'),('tasks','result')) expected(table_name,column_name),roles WHERE NOT EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, LATERAL aclexplode(a.attacl) x WHERE c.relname=expected.table_name AND a.attname=expected.column_name AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND has_column_privilege(roles.app_oid,c.oid,a.attnum,'UPDATE') AND NOT ((c.relname='tenant_lifecycle' AND a.attname='lock_marker') OR (c.relname='channel_members' AND a.attname IN ('lock_marker','active','role')) OR (c.relname='threads' AND a.attname='lock_marker') OR (c.relname='messages' AND a.attname='lock_marker') OR (c.relname='channels' AND a.attname='next_event') OR (c.relname='worker_grants' AND a.attname IN ('lock_marker','session_ref','project_ref','expires_at','revision','enabled')) OR (c.relname='worker_attempts' AND a.attname IN ('state','lease_epoch','lease_expires','result')) OR (c.relname='tasks' AND a.attname IN ('state','revision','result'))))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Four exact RI trigger shapes per fixed FK; no disabled or foreign triggers.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 56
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
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 94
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
 'tables',COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_business' AND c.relkind='r'),'[]'::json),
 'columns',COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace WHERE n.nspname='pharos_business' AND c.relkind='r'),'[]'::json),
 'constraints',COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,ref.relname,c.confkey,CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C") FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace LEFT JOIN pg_class ref ON ref.oid=c.confrelid WHERE n.nspname='pharos_business' AND c.contype<>'n'),'[]'::json),
 'indexes',COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,(SELECT json_agg(a.attname ORDER BY k.ord) FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum)) ORDER BY t.relname COLLATE "C",i.relname COLLATE "C") FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_business'),'[]'::json),
 'safe', (SELECT NOT bad FROM business_safety)
)::text AS value
"#;

#[cfg(test)]
mod v4_reference_tests {
    use super::{expected,matches_reference};
    fn v4_reference()->serde_json::Value {serde_json::from_str(include_str!("catalog_v4.json")).expect("retained v4 reference")}
    fn matches_v4(value:&serde_json::Value)->bool {*value==v4_reference()}
    #[test]
    fn fixed_v4_reference_rejects_missing_or_mutated_objects() {
        let v=v4_reference();
        assert_eq!(v["tables"].as_array().unwrap().len(),12);
        assert_eq!(v["columns"].as_array().unwrap().len(),97);
        assert_eq!(v["columns"].as_array().unwrap().iter().filter(|x|x[3]==true).count(),90);
        assert_eq!(v["constraints"].as_array().unwrap().len(),53);
        assert_eq!(v["indexes"].as_array().unwrap().len(),18);
        let mut missing=v.clone();missing["tables"].as_array_mut().unwrap().pop();assert_ne!(v,missing);
        let mut altered=v.clone();altered["safe"]=false.into();assert_ne!(v,altered);
        let mut column=v.clone();column["columns"].as_array_mut().unwrap().pop();assert_ne!(v,column);
        let mut index=v.clone();index["indexes"].as_array_mut().unwrap().pop();assert_ne!(v,index);
        let mut constraint=v.clone();constraint["constraints"].as_array_mut().unwrap().pop();assert_ne!(v,constraint);
        assert!(matches_v4(&v));
        for (table,name) in [("worker_attempts","worker_attempts_check"),("worker_attempts","worker_attempts_check1"),("worker_reviews","worker_reviews_result_digest_check")] {
            let index=v["constraints"].as_array().unwrap().iter().position(|row|row[0]==table && row[1]==name).unwrap();
            let mut removed=v.clone();removed["constraints"].as_array_mut().unwrap().remove(index);assert!(!matches_v4(&removed));
            let mut changed=v.clone();changed["constraints"][index][6]="altered".into();assert!(!matches_v4(&changed));
        }
    }
    #[test]
    fn retained_v5_reference_is_not_v6() {
        let v:serde_json::Value=serde_json::from_str(include_str!("catalog_v5-unmeasured.json")).unwrap();
        assert_eq!(v["columns"].as_array().unwrap().len(),101);
        assert_eq!(v["columns"].as_array().unwrap().iter().filter(|x|x[3]==true).count(),93);
        assert_ne!(v,expected());
    }
    #[test]
    fn fixed_v9_reference_is_distinct_and_rejects_drift() {
        let v=expected();
        assert_eq!(v["tables"].as_array().unwrap().len(),12);
        assert_eq!(v["columns"].as_array().unwrap().len(),103);
        assert_eq!(v["columns"].as_array().unwrap().iter().filter(|x|x[3]==true).count(),94);
        assert_eq!(v["constraints"].as_array().unwrap().len(),58);
        assert_eq!(v["indexes"].as_array().unwrap().len(),19);
        let retained_v6:serde_json::Value=serde_json::from_str(include_str!("catalog_v6-unmeasured.json")).unwrap();
        assert_ne!(v,retained_v6);assert!(!matches_reference(&retained_v6));
        assert_ne!(v,v4_reference());assert!(matches_reference(&v));
        for field in ["tables","columns","constraints","indexes"] {let mut changed=v.clone();changed[field].as_array_mut().unwrap().pop();assert!(!matches_reference(&changed))}
        let mut changed=v.clone();changed["safe"]=false.into();assert!(!matches_reference(&changed));
    }

}

#[cfg(test)]
mod physical_measurement {
    use super::*;
    use better_auth::seaorm::sea_orm::TransactionTrait;
    use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf};
    use tracing::instrument::WithSubscriber;
    #[tokio::test]
    #[ignore = "requires dedicated checked synthetic PG18 catalog fixture"]
    async fn physical_catalog_rejects_extra_table() {
        let result:std::result::Result<(),()>=async {
            let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CATALOG_CONFIG").ok_or(())?);
            let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
            let fd=file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(&path).map_err(|_|())?;
            if !path.is_absolute()||!fd.is_file()||!entry.is_file()||fd.dev()!=entry.dev()||fd.ino()!=entry.ino()||fd.uid()!=unsafe{libc::geteuid()}||fd.permissions().mode()&0o777!=0o600||fd.len()>65536{return Err(())}
            let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}
            let cfg:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
            let get=|key:&str|cfg.get(key).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());
            let app=get("app_url")?;let migration=get("migration_url")?;
            let mut needles=vec![app.clone(),migration.clone()];for raw in [&app,&migration] {let url=url::Url::parse(raw).map_err(|_|())?;let password=url.password().filter(|s|!s.is_empty()).ok_or(())?;needles.push(password.to_owned());let q=format!("p={}",password.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
            let guard=crate::identity::PgSecretGuard::new(needles);
            let work:std::result::Result<(),()>=async {
                let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
                let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
                let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
                validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
                validate(&identity.database(),&id.1,&id.2).await.map_err(|_|())?;
                let tx=owner.begin().await.map_err(|_|())?;
                tx.execute_unprepared("CREATE TABLE pharos_business.fixture_extra ()").await.map_err(|_|())?;
                if validate(&tx,&id.1,&id.2).await.is_ok(){let _=tx.rollback().await;return Err(())}
                tx.rollback().await.map_err(|_|())?;
                validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
                let tx=owner.begin().await.map_err(|_|())?;
                tx.execute_unprepared("ALTER TABLE pharos_business.messages DROP CONSTRAINT messages_lock_marker_check").await.map_err(|_|())?;
                if validate(&tx,&id.1,&id.2).await.is_ok(){let _=tx.rollback().await;return Err(())}
                tx.rollback().await.map_err(|_|())?;
                let tx=owner.begin().await.map_err(|_|())?;let role=format!("\"{}\"",id.2.replace('\"',"\"\""));
                tx.execute_unprepared(&format!("REVOKE UPDATE(lock_marker) ON pharos_business.messages FROM {role}")).await.map_err(|_|())?;
                if validate(&tx,&id.1,&id.2).await.is_ok(){let _=tx.rollback().await;return Err(())}
                tx.rollback().await.map_err(|_|())?;
                validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
                Ok(())
            }.with_subscriber(guard.subscriber()).await;
            if !guard.safe_and_observed(){return Err(())}work
        }.await;
        assert!(result.is_ok(),"physical catalog measurement failed; details suppressed");
    }
}
