//! Fresh, disposable v1 fixture; refusal does not perform or prove migration.
use super::{catalog_v1, store::CheckedTenant};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use std::{
    cell::Cell,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tracing::instrument::WithSubscriber;
fn private_read(path: &Path) -> Result<Vec<u8>, ()> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| ())?;
    let m = file.metadata().map_err(|_| ())?;
    if !path.is_absolute()
        || !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.permissions().mode() & 0o777 != 0o600
        || m.len() > 65536
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() > 65536 {
        return Err(());
    }
    Ok(bytes)
}
fn private_snapshot(path: &Path) -> Result<(u64, u64, Vec<u8>), ()> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !path.is_absolute()
        || !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.permissions().mode() & 0o777 != 0o600
        || meta.len() > 65536
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() > 65536 {
        return Err(());
    }
    Ok((meta.dev(), meta.ino(), bytes))
}
#[tokio::test]
#[ignore = "requires fresh isolated PG18 and owned existing synthetic backup sentinel"]
async fn real_v1_rejection_preserves_full_rows_catalog_and_sentinel() {
    let stage = Cell::new("config");
    let result:Result<(),()>=async {
  let config=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_V1_CONFIG").ok_or(())?);
  let v:serde_json::Value=serde_json::from_slice(&private_read(&config)?).map_err(|_|())?;
  let get=|k:&str|v.get(k).and_then(|x|x.as_str()).ok_or(());
  if v.as_object().ok_or(())?.len()!=3{return Err(())}
  let migration=get("migration_url")?;let app=get("app_url")?;let backup=PathBuf::from(get("backup_file")?);
  let backup_before=private_snapshot(&backup)?;if backup_before.2.is_empty(){return Err(())}
  let mut needles=Vec::new();for raw in [migration,app] {needles.push(raw.to_owned());let u=url::Url::parse(raw).map_err(|_|())?;let p=u.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
  let guard=crate::identity::PgSecretGuard::new(needles);
  let work:Result<(),()>=async {
   stage.set("identity_control");let identity=crate::identity::PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
   let control=crate::control::PgControlStore::initialize(migration,&identity).await.map_err(|_|())?;
   let appdb=identity.database();
   appdb.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES('v1-fixture-user','Fixture','v1-fixture@fixture.invalid',false,now(),now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.organization(id,name,slug,\"createdAt\") VALUES('v1-fixture-org','Fixture','v1-fixture-org',now())").await.map_err(|_|())?;
   appdb.execute_unprepared("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES('v1-fixture-member','v1-fixture-org','v1-fixture-user','owner',now())").await.map_err(|_|())?;
   let mapping=control.reserve_org("v1-fixture-user","v1-fixture-org","v1-fixture-request").await.map_err(|_|())?;
   let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
   let owner=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
   stage.set("fixed_v1_seed");owner.execute_unprepared(include_str!("schema_v1.sql")).await.map_err(|_|())?;
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(1,$1::text::uuid,$2,$3,$4)",[id.3.clone().into(),id.0.clone().into(),id.1.clone().into(),id.2.clone().into()])).await.map_err(|_|())?;
   let role=format!("\"{}\"",id.2.replace('"',"\"\""));
   for statement in [format!("GRANT USAGE ON SCHEMA pharos_business TO {role}"),format!("GRANT SELECT ON pharos_business.manifest,pharos_business.tenant_lifecycle TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.tenant_lifecycle TO {role}"),format!("GRANT SELECT,INSERT ON pharos_business.channels,pharos_business.channel_members,pharos_business.threads,pharos_business.messages,pharos_business.receipts,pharos_business.outbox TO {role}"),format!("GRANT UPDATE (next_event) ON pharos_business.channels TO {role}"),format!("GRANT UPDATE (lock_marker) ON pharos_business.channel_members TO {role}")] {owner.execute_unprepared(&statement).await.map_err(|_|())?;}
   owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,'v1-fixture-org',$2,'ready')",[mapping.tenant_id.as_str().into(),id.3.clone().into()])).await.map_err(|_|())?;
   stage.set("seed_all_tables");
   for sql in [
    "INSERT INTO pharos_business.channels(tenant_id,channel_id,title,next_event) VALUES($1,'v1-channel','Synthetic channel',1)",
    "INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,'v1-channel','v1-fixture-user','v1-fixture-member','owner')",
    "INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title) VALUES($1,'v1-channel','v1-thread','Synthetic thread')",
    "INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership) VALUES($1,'v1-channel','v1-message','v1-thread','Synthetic message','v1-fixture-user','v1-fixture-member')",
    "INSERT INTO pharos_business.receipts(tenant_id,principal_id,membership_id,operation,scope,request_key,fingerprint,object_id) VALUES($1,'v1-fixture-user','v1-fixture-member','channel','','v1-key','synthetic-fingerprint','v1-channel')",
    "INSERT INTO pharos_business.outbox(tenant_id,channel_id,cursor,kind,entity_id,origin_principal,origin_membership) VALUES($1,'v1-channel',1,'channel_created','v1-channel','v1-fixture-user','v1-fixture-member')"
   ] { owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,sql,[mapping.tenant_id.as_str().into()])).await.map_err(|_|())?; }
   catalog_v1::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   stage.set("snapshot_before");
   let rows_before=snapshot_rows(&owner).await?;
   let catalog_before=snapshot_catalog(&owner,&id.1,&id.2).await?;
   if rows_before.len()!=8 || rows_before.iter().any(|(_,rows)|rows.len()!=1){return Err(())}
   // Prove the actual database row snapshot detects a mutation, and always
   // await rollback before evaluating the result.
   stage.set("row_oracle_control");
   let tx=owner.begin().await.map_err(|_|())?;
   let changed=tx.execute_unprepared("UPDATE pharos_business.channels SET title='Changed synthetic' WHERE channel_id='v1-channel'").await;
   let changed_rows=if changed.is_ok(){snapshot_rows(&tx).await}else{Err(())};
   let reverted=tx.rollback().await;
   if reverted.is_err() || changed_rows.map(|x|x==rows_before).unwrap_or(true) || snapshot_rows(&owner).await?!=rows_before{return Err(())}
   // Owner ACL changes are outside the validator's grantee safety predicate;
   // the richer snapshot must detect one, and rollback restores it.
   stage.set("acl_oracle_control");
   let tx=owner.begin().await.map_err(|_|())?;
   let owner_role=format!("\"{}\"",id.1.replace('\"',"\"\""));
   let changed=tx.execute_unprepared(&format!("REVOKE UPDATE ON TABLE pharos_business.channels FROM {owner_role}")).await;
   let changed_acl=if changed.is_ok(){snapshot_catalog(&tx,&id.1,&id.2).await}else{Err(())};
   let reverted=tx.rollback().await;
   if reverted.is_err() || changed_acl.map(|x|x==catalog_before).unwrap_or(true) || snapshot_catalog(&owner,&id.1,&id.2).await?!=catalog_before{return Err(())}
   // Positively establish the same identity and reservation before checking the
   // specific v2-catalog rejection. Unavailable is the current typed error;
   // it is not a distinct public schema-version error.
   crate::identity::PgIdentityStore::open(app).await.map_err(|_|())?;
   let found=control.lookup_org("v1-fixture-user","v1-fixture-org").await.map_err(|_|())?.ok_or(())?;
   if found!=mapping{return Err(())}
   if !matches!(super::catalog::validate(&owner,&id.1,&id.2).await,Err(super::store::Error::Unavailable)){return Err(())}
   stage.set("v2_open_rejects_v1");
   if !matches!(CheckedTenant::open(&identity,&mapping.tenant_id,"v1-fixture-user").await,Err(super::store::Error::Unavailable)){return Err(())}
   stage.set("snapshot_after");
   catalog_v1::validate(&owner,&id.1,&id.2).await.map_err(|_|())?;
   let rows_after=snapshot_rows(&owner).await?;
   let catalog_after=snapshot_catalog(&owner,&id.1,&id.2).await?;
   if rows_before!=rows_after || catalog_before!=catalog_after{return Err(())}
   let row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.tenant_lifecycle)=1 AND (SELECT format_version FROM pharos_business.manifest)=1 AS unchanged".to_owned())).await.map_err(|_|())?.ok_or(())?;
   if !row.try_get::<bool>("","unchanged").map_err(|_|())?||private_snapshot(&backup)?!=backup_before{return Err(())}Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){stage.set("trace_guard");return Err(())}work
 }.await;
    assert!(
        result.is_ok(),
        "v1 strong rejection fixture failed at {}; details suppressed",
        stage.get()
    );
}

// Full typed JSON rows for all eight business tables. Array order is sorted
// only at the row level; recursive object normalization preserves scalar types,
// arrays and duplicates. Values stay private and are never printed.
fn normalized_rows(rows: &[serde_json::Value]) -> Vec<String> {
    let mut out: Vec<_> = rows
        .iter()
        .map(|v| {
            let mut v = v.clone();
            v.sort_all_objects();
            v.to_string()
        })
        .collect();
    out.sort();
    out
}
async fn snapshot_rows<C: ConnectionTrait>(db: &C) -> Result<Vec<(&'static str, Vec<String>)>, ()> {
    let mut result = Vec::new();
    for table in [
        "manifest",
        "tenant_lifecycle",
        "channels",
        "channel_members",
        "threads",
        "messages",
        "receipts",
        "outbox",
    ] {
        let sql=format!("SELECT COALESCE(jsonb_agg(to_jsonb(x)),'[]'::jsonb)::text AS rows FROM pharos_business.{table} x");
        let row = db
            .query_one_raw(Statement::from_string(DbBackend::Postgres, sql))
            .await
            .map_err(|_| ())?
            .ok_or(())?;
        let raw: String = row.try_get("", "rows").map_err(|_| ())?;
        let values: Vec<serde_json::Value> = serde_json::from_str(&raw).map_err(|_| ())?;
        result.push((table, normalized_rows(&values)));
    }
    Ok(result)
}
async fn snapshot_catalog<C: ConnectionTrait>(
    db: &C,
    owner: &str,
    app: &str,
) -> Result<serde_json::Value, ()> {
    let statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        include_str!("v1_snapshot_catalog.sql"),
        [owner.into(), app.into()],
    );
    let row = db
        .query_one_raw(statement)
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let raw: String = row.try_get("", "value").map_err(|_| ())?;
    let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| ())?;
    value.sort_all_objects();
    Ok(value)
}
#[test]
fn v1_snapshot_oracle_rejects_real_row_drift() {
    use serde_json::json;
    let before = vec![
        json!({"id":"a","active":true,"nested":{"x":1}}),
        json!({"id":"b","active":false}),
    ];
    let reordered = vec![
        json!({"active":false,"id":"b"}),
        json!({"nested":{"x":1},"active":true,"id":"a"}),
    ];
    assert_eq!(normalized_rows(&before), normalized_rows(&reordered));
    let mut changed = reordered.clone();
    changed[1]["active"] = json!(false);
    assert_ne!(normalized_rows(&before), normalized_rows(&changed));
    let mut typed = reordered.clone();
    typed[1]["nested"]["x"] = json!("1");
    assert_ne!(normalized_rows(&before), normalized_rows(&typed));
    assert_ne!(normalized_rows(&before), normalized_rows(&reordered[..1]));
    let trigger_before = json!({"triggers":[["channels","RI_synthetic","O",true,false,false,5]]});
    let mut trigger_changed = trigger_before.clone();
    trigger_changed["triggers"][0][2] = json!("D");
    assert_ne!(trigger_before, trigger_changed);
    let mut duplicate = reordered.clone();
    duplicate.push(reordered[0].clone());
    assert_ne!(normalized_rows(&before), normalized_rows(&duplicate));
    assert_ne!(
        normalized_rows(&[json!({"x":null})]),
        normalized_rows(&[json!({"x":"null"})])
    );
    assert_ne!(
        normalized_rows(&[json!({"x":[1,2]})]),
        normalized_rows(&[json!({"x":[2,1]})])
    );
}
