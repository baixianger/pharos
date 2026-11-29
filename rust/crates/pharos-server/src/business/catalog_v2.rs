//! Fixed PG18 catalog reference. Physical renderings require independent measurement.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use serde_json::{json,Value};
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
fn expected()->Value { json!({
 "tables":["channel_members","channels","manifest","messages","outbox","receipts","tenant_lifecycle","threads"],
 "columns":[
 ["channel_members","tenant_id","text",true,"pg_catalog.C",null],["channel_members","channel_id","text",true,"pg_catalog.C",null],["channel_members","principal_id","text",true,"pg_catalog.C",null],["channel_members","membership_id","text",true,"pg_catalog.C",null],["channel_members","role","text",true,"pg_catalog.default",null],["channel_members","active","boolean",true,null,"true"],["channel_members","lock_marker","integer",true,null,"0"],
 ["channels","tenant_id","text",true,"pg_catalog.C",null],["channels","channel_id","text",true,"pg_catalog.C",null],["channels","title","text",true,"pg_catalog.default",null],["channels","deleted","boolean",true,null,"false"],["channels","next_event","bigint",true,null,"0"],["channels","created_at","timestamp with time zone",true,null,"clock_timestamp()"],
 ["manifest","singleton","boolean",true,null,"true"],["manifest","format_version","integer",true,null,null],["manifest","identity_nonce","uuid",true,null,null],["manifest","identity_database","text",true,"pg_catalog.default",null],["manifest","owner_role","text",true,"pg_catalog.default",null],["manifest","app_role","text",true,"pg_catalog.default",null],
 ["messages","tenant_id","text",true,"pg_catalog.C",null],["messages","channel_id","text",true,"pg_catalog.C",null],["messages","message_id","text",true,"pg_catalog.C",null],["messages","thread_id","text",false,"pg_catalog.C",null],["messages","body","text",true,"pg_catalog.default",null],["messages","reply_id","text",false,"pg_catalog.C",null],["messages","author_principal","text",true,"pg_catalog.default",null],["messages","author_membership","text",true,"pg_catalog.default",null],["messages","commit_cursor","bigint",true,null,null],
 ["outbox","tenant_id","text",true,"pg_catalog.C",null],["outbox","channel_id","text",true,"pg_catalog.C",null],["outbox","cursor","bigint",true,null,null],["outbox","kind","text",true,"pg_catalog.default",null],["outbox","entity_id","text",true,"pg_catalog.C",null],["outbox","origin_principal","text",true,"pg_catalog.C",null],["outbox","origin_membership","text",true,"pg_catalog.C",null],
 ["receipts","tenant_id","text",true,"pg_catalog.C",null],["receipts","principal_id","text",true,"pg_catalog.C",null],["receipts","membership_id","text",true,"pg_catalog.C",null],["receipts","operation","text",true,"pg_catalog.C",null],["receipts","scope","text",true,"pg_catalog.C",null],["receipts","request_key","text",true,"pg_catalog.C",null],["receipts","fingerprint","text",true,"pg_catalog.default",null],["receipts","object_id","text",true,"pg_catalog.C",null],
 ["tenant_lifecycle","tenant_id","text",true,"pg_catalog.C",null],["tenant_lifecycle","organization_id","text",true,"pg_catalog.C",null],["tenant_lifecycle","identity_nonce","text",true,"pg_catalog.default",null],["tenant_lifecycle","lock_marker","integer",true,null,"0"],["tenant_lifecycle","state","text",true,"pg_catalog.default",null],
 ["threads","tenant_id","text",true,"pg_catalog.C",null],["threads","channel_id","text",true,"pg_catalog.C",null],["threads","thread_id","text",true,"pg_catalog.C",null],["threads","title","text",true,"pg_catalog.default",null],["threads","created_at","timestamp with time zone",true,null,"clock_timestamp()"]
 ],
 "constraints":[
 ["channel_members","channel_members_lock_marker_check","c",[7],null,null,"(lock_marker = 0)"],
 ["channel_members","channel_members_pkey","p",[1,2,3,4],null,null,null],
 ["channel_members","channel_members_role_check","c",[5],null,null,"(role = ANY (ARRAY['owner'::text, 'member'::text]))"],
 ["channel_members","channel_members_tenant_id_channel_id_fkey","f",[1,2],"channels",[1,2],null],
 ["channels","channels_next_event_check","c",[5],null,null,"(next_event >= 0)"],
 ["channels","channels_pkey","p",[1,2],null,null,null],
 ["channels","channels_tenant_id_fkey","f",[1],"tenant_lifecycle",[1],null],
 ["manifest","manifest_check","c",[5,6],null,null,"(owner_role <> app_role)"],
 ["manifest","manifest_format_version_check","c",[2],null,null,"(format_version = 2)"],
 ["manifest","manifest_pkey","p",[1],null,null,null],
 ["manifest","manifest_singleton_check","c",[1],null,null,"singleton"],
 ["messages","messages_commit_cursor_check","c",[9],null,null,"(commit_cursor > 0)"],
 ["messages","messages_pkey","p",[1,2,3],null,null,null],
 ["messages","messages_tenant_id_channel_id_commit_cursor_key","u",[1,2,9],null,null,null],
 ["messages","messages_tenant_id_channel_id_fkey","f",[1,2],"channels",[1,2],null],
 ["messages","messages_tenant_id_channel_id_reply_id_fkey","f",[1,2,6],"messages",[1,2,3],null],
 ["messages","messages_tenant_id_channel_id_thread_id_fkey","f",[1,2,4],"threads",[1,2,3],null],
 ["outbox","outbox_cursor_check","c",[3],null,null,"(cursor > 0)"],
 ["outbox","outbox_pkey","p",[1,2,3],null,null,null],
 ["outbox","outbox_tenant_id_channel_id_fkey","f",[1,2],"channels",[1,2],null],
 ["receipts","receipts_pkey","p",[1,2,3,4,5,6],null,null,null],
 ["receipts","receipts_tenant_id_fkey","f",[1],"tenant_lifecycle",[1],null],
 ["tenant_lifecycle","tenant_lifecycle_lock_marker_check","c",[4],null,null,"(lock_marker = 0)"],
 ["tenant_lifecycle","tenant_lifecycle_organization_id_key","u",[2],null,null,null],
 ["tenant_lifecycle","tenant_lifecycle_pkey","p",[1],null,null,null],
 ["tenant_lifecycle","tenant_lifecycle_state_check","c",[5],null,null,"(state = ANY (ARRAY['provisioning'::text, 'ready'::text, 'disabled'::text]))"],
 ["threads","threads_pkey","p",[1,2,3],null,null,null],
 ["threads","threads_tenant_id_channel_id_fkey","f",[1,2],"channels",[1,2],null]
 ],
 "indexes":[
 ["channel_members","channel_members_pkey",true,true,["tenant_id","channel_id","principal_id","membership_id"]],
 ["channels","channels_pkey",true,true,["tenant_id","channel_id"]],
 ["manifest","manifest_pkey",true,true,["singleton"]],
 ["messages","business_messages_reply",false,false,["tenant_id","channel_id","reply_id"]],
 ["messages","business_messages_thread",false,false,["tenant_id","channel_id","thread_id"]],
 ["messages","messages_pkey",true,true,["tenant_id","channel_id","message_id"]],
 ["messages","messages_tenant_id_channel_id_commit_cursor_key",true,false,["tenant_id","channel_id","commit_cursor"]],
 ["outbox","outbox_pkey",true,true,["tenant_id","channel_id","cursor"]],
 ["receipts","receipts_pkey",true,true,["tenant_id","principal_id","membership_id","operation","scope","request_key"]],
 ["tenant_lifecycle","tenant_lifecycle_organization_id_key",true,false,["organization_id"]],
 ["tenant_lifecycle","tenant_lifecycle_pkey",true,true,["tenant_id"]],
 ["threads","threads_pkey",true,true,["tenant_id","channel_id","thread_id"]]
 ],
 "safe":true
}) }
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
     OR CASE WHEN c.relname='manifest' THEN a.privilege_type<>'SELECT' WHEN c.relname='tenant_lifecycle' THEN a.privilege_type<>'SELECT' ELSE a.privilege_type NOT IN ('SELECT','INSERT') END))
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles WHERE c.relkind='r' AND (
   NOT has_table_privilege(roles.app_oid,c.oid,'SELECT')
   OR (c.relname NOT IN ('manifest','tenant_lifecycle') AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname IN ('manifest','tenant_lifecycle') AND has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'DELETE')
   OR has_table_privilege(roles.app_oid,c.oid,'TRUNCATE') OR has_table_privilege(roles.app_oid,c.oid,'REFERENCES')
   OR has_table_privilege(roles.app_oid,c.oid,'TRIGGER') OR has_table_privilege(roles.app_oid,c.oid,'MAINTAIN')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles, LATERAL aclexplode(a.attacl) x WHERE a.attacl IS NOT NULL AND NOT (((c.relname='tenant_lifecycle' AND a.attname='lock_marker') OR (c.relname='channel_members' AND a.attname='lock_marker') OR (c.relname='channels' AND a.attname='next_event')) AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM (VALUES ('tenant_lifecycle','lock_marker'),('channel_members','lock_marker'),('channels','next_event')) expected(table_name,column_name),roles WHERE NOT EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, LATERAL aclexplode(a.attacl) x WHERE c.relname=expected.table_name AND a.attname=expected.column_name AND x.grantee=roles.app_oid AND x.grantor=roles.owner_oid AND x.privilege_type='UPDATE' AND NOT x.is_grantable))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace,roles WHERE c.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND has_column_privilege(roles.app_oid,c.oid,a.attnum,'UPDATE') AND NOT ((c.relname='tenant_lifecycle' AND a.attname='lock_marker') OR (c.relname='channel_members' AND a.attname='lock_marker') OR (c.relname='channels' AND a.attname='next_event')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Four exact RI trigger shapes per fixed FK; no disabled or foreign triggers.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 32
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
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 51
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
