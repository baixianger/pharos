//! Staging-only PG18 control catalog validator. Rendering assumptions are
//! independently specified below and MUST be measured against real PG18.
use super::ControlError;
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, ControlError>;

async fn value<C: ConnectionTrait>(db: &C, sql: &str, owner: &str, app: &str) -> Result<Value> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            [owner.to_owned().into(), app.to_owned().into()],
        ))
        .await
        .map_err(|_| ControlError::Unavailable)?
        .ok_or(ControlError::UnsupportedSchema)?;
    let text: String = row
        .try_get("", "value")
        .map_err(|_| ControlError::UnsupportedSchema)?;
    serde_json::from_str(&text).map_err(|_| ControlError::UnsupportedSchema)
}

/// Validates the physical schema and effective grants. This accepts either the
/// migration transaction or the checked app connection; neither is exposed.
pub(super) async fn validate<C: ConnectionTrait>(db: &C, owner: &str, app: &str) -> Result<()> {
    if owner.is_empty()
        || app.is_empty()
        || owner == app
        || db.get_database_backend() != DbBackend::Postgres
    {
        return Err(ControlError::UnsupportedSchema);
    }
    let actual = value(db, CATALOG, owner, app).await?;
    if actual != expected_catalog() {
        return Err(ControlError::UnsupportedSchema);
    }
    if value(db, SAFETY, owner, app).await? != json!(false) {
        return Err(ControlError::UnsupportedSchema);
    }
    Ok(())
}

// These are independently specified from the approved contract, never computed
// by executing the candidate DDL. PG-rendered spellings require live evidence.
fn expected_catalog() -> Value {
    json!({
      "tables": ["control_manifest", "mapping_receipts", "tenant_mappings"],
      "columns": [
        ["control_manifest","singleton","boolean",true,null,"true"],
        ["control_manifest","format_version","integer",true,null,null],
        ["control_manifest","identity_nonce","uuid",true,null,null],
        ["control_manifest","identity_database","text",true,"pg_catalog.default",null],
        ["control_manifest","owner_role","text",true,"pg_catalog.default",null],
        ["control_manifest","app_role","text",true,"pg_catalog.default",null],
        ["mapping_receipts","principal_id","text",true,"pg_catalog.C",null],
        ["mapping_receipts","request_key","text",true,"pg_catalog.C",null],
        ["mapping_receipts","membership_id","text",true,"pg_catalog.C",null],
        ["mapping_receipts","organization_id","text",true,"pg_catalog.C",null],
        ["mapping_receipts","created_at","timestamp with time zone",true,null,"transaction_timestamp()"],
        ["tenant_mappings","organization_id","text",true,"pg_catalog.C",null],
        ["tenant_mappings","tenant_id","text",true,"pg_catalog.C",null],
        ["tenant_mappings","created_at","timestamp with time zone",true,null,"transaction_timestamp()"]
      ],
      "constraints": [
        ["control_manifest","control_manifest_check","c",[5,6],false,false,"(owner_role <> app_role)",null,null],
        ["control_manifest","control_manifest_format_version_check","c",[2],false,false,"(format_version = 1)",null,null],
        ["control_manifest","control_manifest_pkey","p",[1],false,false,null,null,null],
        ["control_manifest","control_manifest_singleton_check","c",[1],false,false,"singleton",null,null],
        ["mapping_receipts","mapping_receipts_membership_id_check","c",[3],false,false,"((octet_length(membership_id) >= 1) AND (octet_length(membership_id) <= 512))",null,null],
        ["mapping_receipts","mapping_receipts_organization_id_fkey","f",[4],true,true,null,"tenant_mappings",[1]],
        ["mapping_receipts","mapping_receipts_pkey","p",[1,2],false,false,null,null,null],
        ["mapping_receipts","mapping_receipts_principal_id_check","c",[1],false,false,"((octet_length(principal_id) >= 1) AND (octet_length(principal_id) <= 512))",null,null],
        ["mapping_receipts","mapping_receipts_request_key_check","c",[2],false,false,"((octet_length(request_key) >= 1) AND (octet_length(request_key) <= 200))",null,null],
        ["tenant_mappings","tenant_mappings_organization_id_check","c",[1],false,false,"((octet_length(organization_id) >= 1) AND (octet_length(organization_id) <= 512))",null,null],
        ["tenant_mappings","tenant_mappings_pkey","p",[1],false,false,null,null,null],
        ["tenant_mappings","tenant_mappings_tenant_id_check","c",[2],false,false,"((octet_length(tenant_id) >= 1) AND (octet_length(tenant_id) <= 512))",null,null],
        ["tenant_mappings","tenant_mappings_tenant_id_key","u",[2],false,false,null,null,null]
      ],
      "indexes": [
        ["control_manifest","control_manifest_pkey",true,true,["singleton"],[null]],
        ["mapping_receipts","mapping_receipts_org_idx",false,false,["organization_id"],["pg_catalog.C"]],
        ["mapping_receipts","mapping_receipts_pkey",true,true,["principal_id","request_key"],["pg_catalog.C","pg_catalog.C"]],
        ["tenant_mappings","tenant_mappings_pkey",true,true,["organization_id"],["pg_catalog.C"]],
        ["tenant_mappings","tenant_mappings_tenant_id_key",true,false,["tenant_id"],["pg_catalog.C"]]
      ]
    })
}

const CATALOG: &str = r#"
WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role)
SELECT json_build_object(
 'tables', COALESCE((SELECT json_agg(c.relname ORDER BY c.relname COLLATE "C") FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pharos_control' AND c.relkind='r'), '[]'::json),
 'columns', COALESCE((SELECT json_agg(json_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,
    CASE WHEN a.attcollation=0 THEN NULL ELSE nc.nspname||'.'||co.collname END,
    pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname COLLATE "C",a.attnum)
   FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
   JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
   LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
   LEFT JOIN pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_namespace nc ON nc.oid=co.collnamespace
   WHERE n.nspname='pharos_control' AND c.relkind='r'), '[]'::json),
 'constraints', COALESCE((SELECT json_agg(json_build_array(t.relname,c.conname,c.contype::text,c.conkey,c.condeferrable,c.condeferred,
    CASE WHEN c.contype='c' THEN pg_get_expr(c.conbin,c.conrelid) ELSE NULL END,
    CASE WHEN c.contype='f' THEN ref.relname ELSE NULL END,
    CASE WHEN c.contype='f' THEN c.confkey ELSE NULL END) ORDER BY t.relname COLLATE "C",c.conname COLLATE "C")
   FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=c.connamespace
   LEFT JOIN pg_class ref ON ref.oid=c.confrelid
   WHERE n.nspname='pharos_control' AND c.contype <> 'n'), '[]'::json),
 'indexes', COALESCE((SELECT json_agg(json_build_array(t.relname,i.relname,x.indisunique,x.indisprimary,
   (SELECT json_agg(a.attname ORDER BY keys.ordinality) FROM unnest(x.indkey) WITH ORDINALITY keys(attnum,ordinality)
     JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=keys.attnum),
   (SELECT json_agg(CASE WHEN coll.oid IS NULL THEN NULL ELSE cn.nspname||'.'||coll.collname END ORDER BY keys.ordinality)
     FROM unnest(x.indcollation) WITH ORDINALITY keys(collid,ordinality)
     LEFT JOIN pg_collation coll ON coll.oid=keys.collid LEFT JOIN pg_namespace cn ON cn.oid=coll.collnamespace))
   ORDER BY t.relname COLLATE "C",i.relname COLLATE "C")
   FROM pg_index x JOIN pg_class t ON t.oid=x.indrelid JOIN pg_class i ON i.oid=x.indexrelid
   JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname='pharos_control'), '[]'::json)
)::text AS value FROM args
"#;

// Safety checks are structural; no strings, passwords, query text or database
// errors are returned to callers. The schema must already exist in the same
// transaction or committed database being checked.
const SAFETY: &str = r#"
WITH args AS (SELECT $1::text AS owner_role, $2::text AS app_role),
roles AS (SELECT o.oid AS owner_oid, a.oid AS app_oid, a.rolsuper OR a.rolcreaterole OR a.rolcreatedb OR a.rolreplication OR a.rolbypassrls AS elevated
 FROM args JOIN pg_roles o ON o.rolname=args.owner_role JOIN pg_roles a ON a.rolname=args.app_role),
ns AS (SELECT n.* FROM pg_namespace n WHERE n.nspname='pharos_control')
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
     OR CASE WHEN c.relname='control_manifest' THEN a.privilege_type<>'SELECT' ELSE a.privilege_type NOT IN ('SELECT','INSERT') END))
 OR EXISTS (SELECT 1 FROM pg_class c JOIN ns ON ns.oid=c.relnamespace, roles WHERE c.relkind='r' AND (
   NOT has_table_privilege(roles.app_oid,c.oid,'SELECT')
   OR (c.relname<>'control_manifest' AND NOT has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR (c.relname='control_manifest' AND has_table_privilege(roles.app_oid,c.oid,'INSERT'))
   OR has_table_privilege(roles.app_oid,c.oid,'UPDATE') OR has_table_privilege(roles.app_oid,c.oid,'DELETE')
   OR has_table_privilege(roles.app_oid,c.oid,'TRUNCATE') OR has_table_privilege(roles.app_oid,c.oid,'REFERENCES')
   OR has_table_privilege(roles.app_oid,c.oid,'TRIGGER') OR has_table_privilege(roles.app_oid,c.oid,'MAINTAIN')))
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE a.attacl IS NOT NULL)
 OR EXISTS (SELECT 1 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN ns ON ns.oid=c.relnamespace WHERE c.relkind='r' AND a.attnum>0 AND (a.attisdropped OR a.attinhcount<>0 OR NOT a.attislocal))
 OR EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid OR c.oid=i.inhparent JOIN ns ON ns.oid=c.relnamespace)
 OR EXISTS (SELECT 1 FROM pg_proc p JOIN ns ON ns.oid=p.pronamespace)
 OR EXISTS (SELECT 1 FROM pg_type t JOIN ns ON ns.oid=t.typnamespace WHERE t.typelem=0 AND t.typtype<>'c')
 -- Exactly the four live PG RI triggers of our one deferred FK; names
 -- include OIDs, so match table, FK identity and catalog function instead.
 OR (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace) <> 4
 OR EXISTS (SELECT 1 FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace
   LEFT JOIN pg_constraint fk ON fk.oid=tr.tgconstraint
   LEFT JOIN pg_class source ON source.oid=fk.conrelid LEFT JOIN pg_class target ON target.oid=fk.confrelid
   LEFT JOIN pg_proc fn ON fn.oid=tr.tgfoid LEFT JOIN pg_namespace fn_ns ON fn_ns.oid=fn.pronamespace
   WHERE NOT tr.tgisinternal OR tr.tgenabled<>'O' OR NOT tr.tgdeferrable OR NOT tr.tginitdeferred
      OR tr.tgnargs<>0 OR octet_length(tr.tgargs)<>0 OR tr.tgattr::text<>''
      OR tr.tgqual IS NOT NULL OR tr.tgoldtable IS NOT NULL OR tr.tgnewtable IS NOT NULL
      OR tr.tgtype IS DISTINCT FROM CASE fn.proname WHEN 'RI_FKey_check_ins' THEN 5
          WHEN 'RI_FKey_check_upd' THEN 17 WHEN 'RI_FKey_noaction_del' THEN 9
          WHEN 'RI_FKey_noaction_upd' THEN 17 ELSE NULL END
      OR fk.oid IS NULL OR fk.contype<>'f' OR fk.connamespace<>ns.oid
      OR fk.conname<>'mapping_receipts_organization_id_fkey'
      OR source.relname IS DISTINCT FROM 'mapping_receipts' OR target.relname IS DISTINCT FROM 'tenant_mappings'
      OR source.relnamespace<>ns.oid OR target.relnamespace<>ns.oid OR fn_ns.nspname IS DISTINCT FROM 'pg_catalog'
      OR NOT ((c.relname='mapping_receipts' AND fn.proname IN ('RI_FKey_check_ins','RI_FKey_check_upd'))
           OR (c.relname='tenant_mappings' AND fn.proname IN ('RI_FKey_noaction_del','RI_FKey_noaction_upd'))))
 OR EXISTS (SELECT 1 FROM (VALUES ('mapping_receipts','RI_FKey_check_ins'),('mapping_receipts','RI_FKey_check_upd'),
          ('tenant_mappings','RI_FKey_noaction_del'),('tenant_mappings','RI_FKey_noaction_upd')) AS expected(table_name,function_name)
   WHERE (SELECT count(*) FROM pg_trigger tr JOIN pg_class c ON c.oid=tr.tgrelid JOIN ns ON ns.oid=c.relnamespace
     JOIN pg_proc fn ON fn.oid=tr.tgfoid WHERE c.relname=expected.table_name AND fn.proname=expected.function_name) <> 1)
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
 OR (SELECT count(*) FROM pg_constraint c JOIN ns ON ns.oid=c.connamespace WHERE c.contype='n') <> 14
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
         OR op.opcname IS DISTINCT FROM CASE WHEN a.atttypid='pg_catalog.bool'::regtype THEN 'bool_ops' WHEN a.atttypid='pg_catalog.text'::regtype THEN 'text_ops' ELSE '' END))
) ::text AS value
"#;
