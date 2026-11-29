//! Staging PostgreSQL 18 Node catalog validator. Expected rendering is independent
//! of runtime DDL and requires real-PG measurement before integration.
use crate::nodes::NodeError;
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, NodeError>;

async fn value<C: ConnectionTrait>(db: &C, sql: &str, owner: &str, app: &str) -> Result<Value> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            [owner.to_owned().into(), app.to_owned().into()],
        ))
        .await
        .map_err(|_| NodeError::Unavailable)?
        .ok_or(NodeError::Unavailable)?;
    let text: String = row
        .try_get("", "value")
        .map_err(|_| NodeError::Unavailable)?;
    serde_json::from_str(&text).map_err(|_| NodeError::Unavailable)
}

/// Caller supplies the checked identity instance, not caller-controlled HTTP data.
pub(crate) async fn validate<C: ConnectionTrait>(
    db: &C,
    owner: &str,
    app: &str,
    database: &str,
    nonce: &str,
) -> Result<()> {
    if owner.is_empty()
        || app.is_empty()
        || owner == app
        || database.is_empty()
        || uuid::Uuid::parse_str(nonce).is_err()
        || db.get_database_backend() != DbBackend::Postgres
    {
        return Err(NodeError::Unavailable);
    }
    let rows=db.query_all_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT format_version, owner_role, app_role, instance_nonce, current_database()::text AS database, current_user::text AS role, session_user::text AS session_role FROM pharos_identity.pharos_identity_manifest")).await.map_err(|_| NodeError::Unavailable)?;
    if rows.len() != 1 {
        return Err(NodeError::Unavailable);
    }
    let r = &rows[0];
    if r.try_get::<i32>("", "format_version")
        .map_err(|_| NodeError::Unavailable)?
        != 2
        || r.try_get::<String>("", "owner_role")
            .map_err(|_| NodeError::Unavailable)?
            != owner
        || r.try_get::<String>("", "app_role")
            .map_err(|_| NodeError::Unavailable)?
            != app
        || r.try_get::<String>("", "instance_nonce")
            .map_err(|_| NodeError::Unavailable)?
            != nonce
        || r.try_get::<String>("", "database")
            .map_err(|_| NodeError::Unavailable)?
            != database
    {
        return Err(NodeError::Unavailable);
    }
    let role: String = r.try_get("", "role").map_err(|_| NodeError::Unavailable)?;
    let session: String = r
        .try_get("", "session_role")
        .map_err(|_| NodeError::Unavailable)?;
    if role != session || (role != owner && role != app) {
        return Err(NodeError::Unavailable);
    }
    let manifest = db.query_all_raw(Statement::from_string(DbBackend::Postgres, "SELECT singleton,format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_nodes.manifest")).await.map_err(|_| NodeError::Unavailable)?;
    if manifest.len() != 1 {
        return Err(NodeError::Unavailable);
    }
    let m = &manifest[0];
    if !m
        .try_get::<bool>("", "singleton")
        .map_err(|_| NodeError::Unavailable)?
        || m.try_get::<i32>("", "format_version")
            .map_err(|_| NodeError::Unavailable)?
            != 2
        || m.try_get::<String>("", "nonce")
            .map_err(|_| NodeError::Unavailable)?
            != nonce
        || m.try_get::<String>("", "identity_database")
            .map_err(|_| NodeError::Unavailable)?
            != database
        || m.try_get::<String>("", "owner_role")
            .map_err(|_| NodeError::Unavailable)?
            != owner
        || m.try_get::<String>("", "app_role")
            .map_err(|_| NodeError::Unavailable)?
            != app
    {
        return Err(NodeError::Unavailable);
    }
    if value(db, CATALOG, owner, app).await? != expected_catalog()
        || value(db, SAFETY, owner, app).await? != json!(false)
    {
        return Err(NodeError::Unavailable);
    }
    Ok(())
}

fn expected_catalog() -> Value {
    json!({
     "tables":["challenges","credentials","guards","manifest"],
     "columns":[
      ["challenges","id","text",true,"pg_catalog.C",null],["challenges","tenant","text",true,"pg_catalog.C",null],["challenges","principal","text",true,"pg_catalog.C",null],["challenges","origin","text",true,"pg_catalog.C",null],["challenges","nonce","text",true,"pg_catalog.C",null],["challenges","expires","bigint",true,null,null],["challenges","consumed","boolean",true,null,"false"],["challenges","membership_id","text",true,"pg_catalog.default",null],
      ["credentials","digest","bytea",true,null,null],["credentials","tenant","text",true,"pg_catalog.C",null],["credentials","principal","text",true,"pg_catalog.C",null],["credentials","node_id","text",true,"pg_catalog.C",null],["credentials","local_id","text",true,"pg_catalog.default",null],["credentials","public_key","text",true,"pg_catalog.default",null],["credentials","revoked","boolean",true,null,"false"],["credentials","membership_id","text",true,"pg_catalog.default",null],
      ["guards","tenant","text",true,"pg_catalog.C",null],["guards","principal","text",true,"pg_catalog.C",null],["guards","lock_marker","boolean",true,null,"true"],
      ["manifest","singleton","boolean",true,null,"true"],["manifest","format_version","integer",true,null,null],["manifest","identity_nonce","uuid",true,null,null],["manifest","identity_database","text",true,"pg_catalog.default",null],["manifest","owner_role","text",true,"pg_catalog.default",null],["manifest","app_role","text",true,"pg_catalog.default",null]],
     "constraints":[
      ["challenges","challenges_pkey","p",[1],false,false,null,null,null],["challenges","challenges_tenant_principal_fkey","f",[2,3],false,false,null,"guards",[1,2]],
      ["credentials","credentials_digest_check","c",[1],false,false,"(octet_length(digest) = 32)",null,null],["credentials","credentials_pkey","p",[1],false,false,null,null,null],["credentials","credentials_tenant_principal_fkey","f",[2,3],false,false,null,"guards",[1,2]],["credentials","credentials_tenant_principal_node_id_key","u",[2,3,4],false,false,null,null,null],
      ["guards","guards_lock_marker_check","c",[3],false,false,"lock_marker",null,null],["guards","guards_pkey","p",[1,2],false,false,null,null,null],
      ["manifest","manifest_check","c",[5,6],false,false,"(owner_role <> app_role)",null,null],["manifest","manifest_format_version_check","c",[2],false,false,"(format_version = 2)",null,null],["manifest","manifest_pkey","p",[1],false,false,null,null,null],["manifest","manifest_singleton_check","c",[1],false,false,"singleton",null,null]],
     "indexes":[
      ["challenges","challenges_pkey",true,true,["id"],["pg_catalog.C"]],["challenges","challenges_scope_idx",false,false,["tenant","principal"],["pg_catalog.C","pg_catalog.C"]],
      ["credentials","credentials_pkey",true,true,["digest"],[null]],["credentials","credentials_tenant_node_idx",false,false,["tenant","node_id"],["pg_catalog.C","pg_catalog.C"]],["credentials","credentials_tenant_principal_node_id_key",true,false,["tenant","principal","node_id"],["pg_catalog.C","pg_catalog.C","pg_catalog.C"]],
      ["guards","guards_pkey",true,true,["tenant","principal"],["pg_catalog.C","pg_catalog.C"]],["manifest","manifest_pkey",true,true,["singleton"],[null]]]
    })
}

const CATALOG: &str = r#"
WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role)
SELECT json_build_object(
 'tables', COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_nodes' AND c.relkind='r'), '[]'::json),
 'columns', COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,
    CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,
    pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum)
   FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
   JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
   LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
   LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace
   WHERE n.nspname='pharos_nodes' AND c.relkind='r'), '[]'::json),
 'constraints', COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,c.condeferrable,c.condeferred,
    CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END,
    CASE WHEN c.contype='f' THEN ref.relname ELSE NULL END,
    CASE WHEN c.contype='f' THEN c.confkey ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C")
   FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace
   LEFT JOIN pg_class ref ON ref.oid=c.confrelid
   WHERE n.nspname='pharos_nodes' AND c.contype <> 'n'), '[]'::json),
 'indexes', COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,
   (SELECT json_agg(a.attname ORDER BY keys.ordinality) FROM unnest(x.indkey) WITH ORDINALITY keys(attnum,ordinality)
     JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=keys.attnum),
   (SELECT json_agg(CASE WHEN coll.oid IS NULL THEN NULL ELSE cn.nspname||'.'||coll.collname END ORDER BY keys.ordinality)
     FROM unnest(x.indcollation) WITH ORDINALITY keys(collid,ordinality)
     LEFT JOIN pg_collation coll ON coll.oid=keys.collid LEFT JOIN pg_namespace cn ON cn.oid=coll.collnamespace))
   ORDER BY t.relname COLLATE "C",i.relname COLLATE "C")
   FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid
   JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_nodes'), '[]'::json)
)::text AS value FROM args
"#;

const SAFETY: &str = r#"
WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role),
roles AS (SELECT o.oid AS owner_oid, a.oid AS app_oid, a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated
 FROM args JOIN pg_roles o ON o.rolname=args.owner_role JOIN pg_roles a ON a.rolname=args.app_role),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_nodes')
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
     OR (c.relname='manifest' AND a.privilege_type<>'SELECT') OR (c.relname<>'manifest' AND a.privilege_type NOT IN ('SELECT','INSERT','DELETE')) OR (c.relname='guards' AND a.privilege_type='DELETE')))
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles WHERE c.relkind='r' AND (
   NOT has_table_privilege(roles.app_oid,c.oid,'SELECT')
   OR (c.relname<>'manifest' AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname='manifest' AND has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname IN ('challenges','credentials') AND NOT has_table_privilege(roles.app_oid,c.oid,'DELETE'))
   OR (c.relname IN ('guards','manifest') AND has_table_privilege(roles.app_oid,c.oid,'DELETE'))
   OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'TRUNCATE')
   OR has_table_privilege(roles.app_oid,c.oid,'REFERENCES') OR has_table_privilege(roles.app_oid,c.oid,'TRIGGER') OR has_table_privilege(roles.app_oid,c.oid,'MAINTAIN')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles
   CROSS JOIN LATERAL aclexplode(a.attacl) acl WHERE a.attacl IS NOT NULL AND
   (acl.grantee<>roles.app_oid OR acl.is_grantable OR acl.privilege_type<>'UPDATE' OR NOT
      ((c.relname='guards' AND a.attname='lock_marker') OR (c.relname='challenges' AND a.attname='consumed') OR (c.relname='credentials' AND a.attname='revoked'))))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace, roles
   WHERE c.relkind='r' AND a.attnum>0 AND NOT a.attisdropped AND
   has_column_privilege(roles.app_oid,c.oid,a.attnum,'UPDATE') IS DISTINCT FROM
   ((c.relname='guards' AND a.attname='lock_marker') OR (c.relname='challenges' AND a.attname='consumed') OR (c.relname='credentials' AND a.attname='revoked')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Exactly four internal RI triggers per ordinary, non-deferred guard FK.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 8
 OR EXISTS (SELECT 1 FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace
   LEFT JOIN pg_constraint fk ON fk.oid=tr.tgconstraint
   LEFT JOIN pg_class source ON source.oid=fk.conrelid LEFT JOIN pg_class target ON target.oid=fk.confrelid
   LEFT JOIN pg_proc fn ON fn.oid=tr.tgfoid LEFT JOIN pg_namespace fn_ns ON fn_ns.oid=fn.pronamespace
   WHERE NOT tr.tgisinternal OR tr.tgenabled<>'O' OR tr.tgdeferrable OR tr.tginitdeferred
      OR tr.tgnargs<>0 OR octet_length(tr.tgargs)<>0 OR tr.tgattr::text<>''
      OR tr.tgqual IS NOT NULL OR tr.tgoldtable IS NOT NULL OR tr.tgnewtable IS NOT NULL
      OR tr.tgtype IS DISTINCT FROM CASE fn.proname WHEN 'RI_FKey_check_ins' THEN 5
          WHEN 'RI_FKey_check_upd' THEN 17 WHEN 'RI_FKey_noaction_del' THEN 9 WHEN 'RI_FKey_noaction_upd' THEN 17 ELSE NULL END
      OR fk.oid IS NULL OR fk.contype<>'f' OR fk.connamespace<>ns.oid
      OR NOT ((fk.conname='challenges_tenant_principal_fkey' AND source.relname='challenges')
           OR (fk.conname='credentials_tenant_principal_fkey' AND source.relname='credentials'))
      OR target.relname IS DISTINCT FROM 'guards' OR source.relnamespace<>ns.oid OR target.relnamespace<>ns.oid
      OR fn_ns.nspname IS DISTINCT FROM 'pg_catalog'
      OR NOT ((c.oid=source.oid AND fn.proname IN ('RI_FKey_check_ins','RI_FKey_check_upd'))
           OR (c.oid=target.oid AND fn.proname IN ('RI_FKey_noaction_del','RI_FKey_noaction_upd'))))
 OR EXISTS (SELECT 1 FROM (VALUES ('challenges_tenant_principal_fkey','RI_FKey_check_ins'),('challenges_tenant_principal_fkey','RI_FKey_check_upd'),('challenges_tenant_principal_fkey','RI_FKey_noaction_del'),('challenges_tenant_principal_fkey','RI_FKey_noaction_upd'),('credentials_tenant_principal_fkey','RI_FKey_check_ins'),('credentials_tenant_principal_fkey','RI_FKey_check_upd'),('credentials_tenant_principal_fkey','RI_FKey_noaction_del'),('credentials_tenant_principal_fkey','RI_FKey_noaction_upd')) AS expected(constraint_name,function_name)
   WHERE (SELECT count(*) FROM pg_trigger tr JOIN pg_constraint fk ON fk.oid=tr.tgconstraint JOIN pg_proc fn ON fn.oid=tr.tgfoid JOIN ns ON ns.oid=fk.connamespace
     WHERE fk.conname=expected.constraint_name AND fn.proname=expected.function_name) <> 1)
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
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 25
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
     OR EXISTS (SELECT 1 FROM unnest(x.indkey) WITH ORDINALITY k(attnum,ord)
       LEFT JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum
       LEFT JOIN LATERAL (SELECT o.opcname,n.nspname FROM unnest(x.indclass) WITH ORDINALITY v(opcoid,ord)
         JOIN pg_opclass o ON o.oid=v.opcoid JOIN pg_namespace n ON n.oid=o.opcnamespace WHERE v.ord=k.ord) op ON true
       WHERE a.attnum IS NULL OR op.nspname IS DISTINCT FROM 'pg_catalog'
         OR op.opcname IS DISTINCT FROM CASE WHEN a.atttypid='pg_catalog.bool'::regtype THEN 'bool_ops' WHEN a.atttypid='pg_catalog.text'::regtype THEN 'text_ops' WHEN a.atttypid='pg_catalog.bytea'::regtype THEN 'bytea_ops' ELSE '' END))
) ::text AS value
"#;
