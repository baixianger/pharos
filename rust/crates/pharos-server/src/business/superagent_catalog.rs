//! Fixed PG18 catalog reference (v5). Physical renderings require independent measurement.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use serde_json::Value;
use super::store::Error;

pub(crate) async fn validate<C:ConnectionTrait>(db:&C,owner:&str,app:&str)->Result<(),Error>{
    if owner.is_empty()||app.is_empty()||owner==app {return Err(Error::Unavailable)}
    let q=Statement::from_sql_and_values(DbBackend::Postgres,CATALOG,[owner.into(),app.into()]);
    let row=db.query_one_raw(q).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
    let raw:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
    let actual:Value=serde_json::from_str(&raw).map_err(|_|Error::Unavailable)?;
    if actual!=expected(){return Err(Error::Unavailable)}
    Ok(())
}
/// Verify one identity-bound manifest on the same checked PG instance.
pub(crate) async fn validate_manifest<C:ConnectionTrait>(db:&C,owner:&str,app:&str,database:&str,nonce:&str)->Result<(),Error> {
    let rows=db.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_superagent.manifest".to_owned())).await.map_err(|_|Error::Unavailable)?;
    if rows.len()!=1{return Err(Error::Unavailable)}let r=&rows[0];
    let version:i32=r.try_get("","format_version").map_err(|_|Error::Unavailable)?;
    let actual_nonce:String=r.try_get("","nonce").map_err(|_|Error::Unavailable)?;
    let actual_db:String=r.try_get("","identity_database").map_err(|_|Error::Unavailable)?;
    let actual_owner:String=r.try_get("","owner_role").map_err(|_|Error::Unavailable)?;
    let actual_app:String=r.try_get("","app_role").map_err(|_|Error::Unavailable)?;
    if version!=6||(actual_db.as_str(),actual_owner.as_str(),actual_app.as_str(),actual_nonce.as_str())!=(database,owner,app,nonce){return Err(Error::Unavailable)}Ok(())
}
fn expected()->Value { serde_json::from_str(include_str!("superagent_catalog_v6.json")).expect("fixed superagent v3 catalog JSON") }
const CATALOG:&str=r#"
WITH business_safety AS (WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role),
roles AS (SELECT o.oid AS owner_oid, a.oid AS app_oid, a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated
 FROM args JOIN pg_roles o ON o.rolname=args.owner_role JOIN pg_roles a ON a.rolname=args.app_role),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_superagent')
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
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles, LATERAL aclexplode(a.attacl) x WHERE a.attacl IS NOT NULL AND NOT (((c.relname='channel' AND a.attname IN ('epoch','active_run')) OR (c.relname='subscription' AND a.attname='state') OR (c.relname='run' AND a.attname IN ('status','steps','tools')) OR (c.relname='subscription_head' AND a.attname='lock_marker') OR (c.relname='node_effect_intent' AND a.attname IN ('state','worker_epoch','result_digest','review_required')) OR (c.relname='model_turns' AND a.attname IN ('state','assistant')) OR (c.relname='model_tools' AND a.attname IN ('state','result_message')) OR (c.relname IN ('source_intent','run_source','local_message_provenance') AND a.attname='lock_marker') OR (c.relname='source_consent' AND a.attname='revoked') OR (c.relname='memory' AND a.attname IN ('value','updated_at','updated_by')) OR (c.relname='run_plan' AND a.attname IN ('text','state')) OR (c.relname='user_setting' AND a.attname IN ('value','updated_at'))) AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM (VALUES ('channel','epoch'),('channel','active_run'),('subscription','state'),('run','status'),('run','steps'),('run','tools'),('model_turns','state'),('model_turns','assistant'),('model_tools','state'),('model_tools','result_message'),('subscription_head','lock_marker'),('node_effect_intent','state'),('node_effect_intent','worker_epoch'),('node_effect_intent','result_digest'),('node_effect_intent','review_required'),('source_intent','lock_marker'),('run_source','lock_marker'),('local_message_provenance','lock_marker'),('source_consent','revoked')) expected(table_name,column_name),roles WHERE NOT EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, LATERAL aclexplode(a.attacl) x WHERE c.relname=expected.table_name AND a.attname=expected.column_name AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND has_column_privilege(roles.app_oid,c.oid,a.attnum,'UPDATE') AND NOT ((c.relname='channel' AND a.attname IN ('epoch','active_run')) OR (c.relname='subscription' AND a.attname='state') OR (c.relname='run' AND a.attname IN ('status','steps','tools')) OR (c.relname='subscription_head' AND a.attname='lock_marker') OR (c.relname='node_effect_intent' AND a.attname IN ('state','worker_epoch','result_digest','review_required')) OR (c.relname='model_turns' AND a.attname IN ('state','assistant')) OR (c.relname='model_tools' AND a.attname IN ('state','result_message')) OR (c.relname IN ('source_intent','run_source','local_message_provenance') AND a.attname='lock_marker') OR (c.relname='source_consent' AND a.attname='revoked') OR (c.relname='memory' AND a.attname IN ('value','updated_at','updated_by')) OR (c.relname='run_plan' AND a.attname IN ('text','state')) OR (c.relname='user_setting' AND a.attname IN ('value','updated_at'))))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Four exact RI trigger shapes per fixed FK; no disabled or foreign triggers.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 84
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
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 140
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
     OR x.indnullsnotdistinct OR x.indisclustered OR x.indisreplident OR (CASE WHEN idx.relname='source_intent_channel_message_once' THEN pg_get_expr(x.indpred,x.indrelid) IS DISTINCT FROM $catalog$(kind = 'channel_main'::text)$catalog$ ELSE x.indpred IS NOT NULL END) OR x.indexprs IS NOT NULL
     OR x.indnkeyatts<>x.indnatts OR am.amname<>'btree'
     OR EXISTS (SELECT 1 FROM unnest(x.indoption) AS opt WHERE opt<>0)
     OR EXISTS (SELECT 1 FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum JOIN LATERAL (SELECT v.collid FROM unnest(x.indcollation) WITH ORDINALITY v(collid,ord) WHERE v.ord=k.ord) coll ON true WHERE coll.collid IS DISTINCT FROM a.attcollation)
     OR EXISTS (SELECT 1 FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord)
       LEFT JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum
       LEFT JOIN LATERAL (SELECT o.opcname,n.nspname FROM unnest(x.indclass) WITH ORDINALITY v(opcoid,ord)
         JOIN pg_opclass o ON o.oid=v.opcoid JOIN pg_namespace n ON n.oid=o.opcnamespace WHERE v.ord=k.ord) op ON true
       WHERE a.attnum IS NULL OR op.nspname IS DISTINCT FROM 'pg_catalog'
         OR op.opcname IS DISTINCT FROM CASE WHEN a.atttypid='pg_catalog.bool'::regtype THEN 'bool_ops' WHEN a.atttypid='pg_catalog.text'::regtype THEN 'text_ops' WHEN a.atttypid='pg_catalog.bytea'::regtype THEN 'bytea_ops' WHEN a.atttypid='pg_catalog.int8'::regtype THEN 'int8_ops' WHEN a.atttypid='pg_catalog.int4'::regtype THEN 'int4_ops' ELSE '' END))
) AS bad)
SELECT json_build_object(
 'tables',COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_superagent' AND c.relkind='r'),'[]'::json),
 'columns',COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace WHERE n.nspname='pharos_superagent' AND c.relkind='r'),'[]'::json),
 'constraints',COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,ref.relname,c.confkey,CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C") FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace LEFT JOIN pg_class ref ON ref.oid=c.confrelid WHERE n.nspname='pharos_superagent' AND c.contype<>'n'),'[]'::json),
 'indexes',COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,(SELECT json_agg(a.attname ORDER BY k.ord) FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord) JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum)) ORDER BY t.relname COLLATE "C",i.relname COLLATE "C") FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_superagent'),'[]'::json),
 'safe', (SELECT NOT bad FROM business_safety)
)::text AS value
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use better_auth::seaorm::sea_orm::TransactionTrait;
    use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf};
    use tracing::instrument::WithSubscriber;
    #[test]
    fn fixed_v5_catalog_contains_sources_and_rejects_drift() {
        let v=expected();
        assert_eq!(v["tables"].as_array().unwrap().len(),19);
        assert_eq!(v["columns"].as_array().unwrap().len(),154);
        assert_eq!(v["constraints"].as_array().unwrap().len(),90);
        assert_eq!(v["indexes"].as_array().unwrap().len(),28);
        assert_eq!(v["columns"].as_array().unwrap().iter().filter(|x|x[3]==true).count(),140);
        for field in ["tables","columns","constraints","indexes"] {let mut altered=v.clone();altered[field].as_array_mut().unwrap().pop();assert_ne!(altered,v)}
        let mut unsafe_catalog=v.clone();unsafe_catalog["safe"]=false.into();assert_ne!(unsafe_catalog,v);
    }
    #[tokio::test]
    #[ignore = "requires a dedicated PG18 checked identity and initialized synthetic superagent schema"]
    async fn physical_catalog_rejects_drift_and_manifest_mismatch() {
        let result:std::result::Result<(),()>=async {
            let path=PathBuf::from(std::env::var_os("PHAROS_PG_SUPERAGENT_CATALOG_CONFIG").ok_or(())?);
            let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
            let fd=file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(&path).map_err(|_|())?;
            if !path.is_absolute()||!fd.is_file()||!entry.is_file()||fd.dev()!=entry.dev()||fd.ino()!=entry.ino()||fd.uid()!=unsafe{libc::geteuid()}||fd.permissions().mode()&0o777!=0o600||fd.len()>65536{return Err(())}
            let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}
            let cfg:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
            let get=|k:&str|cfg.get(k).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());
            let app=get("app_url")?;let migration=get("migration_url")?;
            let mut needles=vec![app.clone(),migration.clone()];for raw in [&app,&migration] {let u=url::Url::parse(raw).map_err(|_|())?;let password=u.password().filter(|s|!s.is_empty()).ok_or(())?;needles.push(password.to_owned());let q=format!("p={}",password.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
            let guard=crate::identity::PgSecretGuard::new(needles);
            let work:std::result::Result<(),()>=async {
                let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
                let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
                let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
                validate(&owner,&id.1,&id.2).await.map_err(|_|())?;validate(&identity.database(),&id.1,&id.2).await.map_err(|_|())?;
                validate_manifest(&identity.database(),&id.1,&id.2,&id.0,&id.3).await.map_err(|_|())?;
                // A partial terminal payload must fail the actual CHECK rather
                // than merely matching a schema string.
                let tx=owner.begin().await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.channel(tenant,channel) VALUES('fixture-intent','fixture-channel')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.subscription_head(tenant,id) VALUES('fixture-intent','fixture-sub')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.subscription(tenant,id,version,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,state,max_steps,max_tools,budget_ms,channel,principal,member,agent,model_ref) VALUES('fixture-intent','fixture-sub',1,'1',repeat('a',64),false,60,'active',1,0,1000,'fixture-channel','fixture-principal','fixture-member','fixture-agent','fixture-model')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.run(tenant,id,channel,subscription_id,subscription_version,principal,member,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,source_kind,status,max_steps,max_tools,budget_ms,deadline_at) VALUES('fixture-intent','fixture-run','fixture-channel','fixture-sub',1,'fixture-principal','fixture-member','fixture-agent','fixture-model','1',repeat('a',64),false,60,'webhook','ready',1,0,1000,clock_timestamp()+interval '1 minute')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.model_turns(tenant,run,turn_id,step,state) VALUES('fixture-intent','fixture-run','fixture-turn',1,'reserved')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.model_tools(tenant,run,turn_id,call_id,ordinal,operation_id,name,arguments,state) VALUES('fixture-intent','fixture-run','fixture-turn','fixture-call',0,'fixture-operation','fixture-tool','{}','pending')").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_superagent.node_effect_intent(tenant,run,channel,run_epoch,call_id,request_fingerprint,operation_id,node_id,thread_id,grant_id,grant_revision,session_ref,state) VALUES('fixture-intent','fixture-run','fixture-channel',1,'fixture-call','fixture-fingerprint','fixture-operation','fixture-node','fixture-thread','fixture-grant',1,'fixture-session','queued')").await.map_err(|_|())?;
                // waiting is valid only without a terminal result; this also
                // verifies the actual CHECK rather than a text-only oracle.
                tx.execute_unprepared("UPDATE pharos_superagent.run SET status='waiting_human' WHERE tenant='fixture-intent'").await.map_err(|_|())?;
                tx.execute_unprepared("UPDATE pharos_superagent.model_tools SET state='waiting' WHERE tenant='fixture-intent'").await.map_err(|_|())?;
                tx.execute_unprepared("SAVEPOINT fixture_check").await.map_err(|_|())?;
                for sql in [
                    "UPDATE pharos_superagent.node_effect_intent SET worker_epoch=1 WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.model_tools SET state='terminal' WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.model_tools SET result_message='fixture' WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.model_turns SET state='applied' WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.run SET model_config_digest=repeat('A',64) WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.run SET source_kind='direct' WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.run SET human_max_wait_seconds=59 WHERE tenant='fixture-intent'",
                    "UPDATE pharos_superagent.subscription SET human_max_wait_seconds=604801 WHERE tenant='fixture-intent'",
                ] {
                    let failed=tx.execute_unprepared(sql).await;
                    let check_violation=match failed {Err(better_auth::seaorm::sea_orm::DbErr::Exec(better_auth::seaorm::sea_orm::RuntimeErr::SqlxError(e)))=>matches!(e.as_ref(),better_auth::seaorm::sea_orm::sqlx::Error::Database(db) if db.code().as_deref()==Some("23514")),_=>false};
                    let restored=tx.execute_unprepared("ROLLBACK TO SAVEPOINT fixture_check").await.is_ok();
                    if !check_violation||!restored {let _=tx.rollback().await;return Err(())}
                }
                if tx.rollback().await.is_err(){return Err(())}
                for sql in [
                    "CREATE TABLE pharos_superagent.fixture_extra ()",
                    "ALTER TABLE pharos_superagent.subscription ADD CONSTRAINT fixture_extra CHECK(length(id)>0)",
                    "ALTER TABLE pharos_superagent.inbox ALTER COLUMN body DROP NOT NULL",
                    "CREATE VIEW pharos_superagent.fixture_extra_view AS SELECT 1",
                    "DROP INDEX pharos_superagent.source_intent_channel_message_once; CREATE UNIQUE INDEX source_intent_channel_message_once ON pharos_superagent.source_intent(tenant,channel,agent,source_message) WHERE kind='direct'",
                    "ALTER TABLE pharos_superagent.source_intent DROP CONSTRAINT source_intent_lock_marker_check"
                ] {
                    let tx=owner.begin().await.map_err(|_|())?;let changed=tx.execute_unprepared(sql).await.is_ok();
                    let detected=if changed {validate(&tx,&id.1,&id.2).await.is_err()}else{false};
                    let rolled=tx.rollback().await.is_ok();if !changed||!detected||!rolled{return Err(())}
                    validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
                }
                let tx=owner.begin().await.map_err(|_|())?;let role=format!("\"{}\"",id.2.replace('"',"\"\""));
                let changed=tx.execute_unprepared(&format!("GRANT UPDATE(body) ON pharos_superagent.inbox TO {role}")).await.is_ok();
                let detected=if changed {validate(&tx,&id.1,&id.2).await.is_err()}else{false};let rolled=tx.rollback().await.is_ok();if !changed||!detected||!rolled{return Err(())}
                let tx=owner.begin().await.map_err(|_|())?;let changed=tx.execute_unprepared("UPDATE pharos_superagent.manifest SET identity_nonce=gen_random_uuid()").await.is_ok();
                let detected=if changed {validate_manifest(&tx,&id.1,&id.2,&id.0,&id.3).await.is_err()}else{false};let rolled=tx.rollback().await.is_ok();if !changed||!detected||!rolled{return Err(())}
                validate(&owner,&id.1,&id.2).await.map_err(|_|())?;validate_manifest(&identity.database(),&id.1,&id.2,&id.0,&id.3).await.map_err(|_|())?;Ok(())
            }.with_subscriber(guard.subscriber()).await;
            if !guard.safe_and_observed(){return Err(())}work
        }.await;
        assert!(result.is_ok(),"synthetic catalog verification failed; details suppressed");
    }
}
