//! Seeds synthetic BetterAuth sessions only inside an owned disposable fixture.
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement,TransactionTrait};
use std::{cell::Cell,io::{Read,Seek,SeekFrom,Write},os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::PathBuf};
use tracing::instrument::WithSubscriber;
#[tokio::test]
#[ignore = "requires previously seeded isolated PG business fixture"]
async fn seed_real_framework_sessions() {
 let stage=Cell::new("config");
 let result:Result<(),()>=async {
  let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
  let mut file=std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
  let meta=file.metadata().map_err(|_|())?;
  if !path.is_absolute()||!meta.is_file()||meta.uid()!=unsafe{libc::geteuid()}||meta.permissions().mode()&0o777!=0o600||meta.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
  let mut cfg:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
  let app=cfg.get("app_url").and_then(|x|x.as_str()).ok_or(())?.to_owned();
  let migration=cfg.get("migration_url").and_then(|x|x.as_str()).ok_or(())?.to_owned();
  let mut needles=Vec::new();for raw in [&app,&migration] {needles.push(raw.clone());let parsed=url::Url::parse(raw).map_err(|_|())?;let p=parsed.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
  let token_a=uuid::Uuid::new_v4().to_string();let token_b=uuid::Uuid::new_v4().to_string();let token_c=uuid::Uuid::new_v4().to_string();let token_expired=uuid::Uuid::new_v4().to_string();
  needles.extend([token_a.clone(),token_b.clone(),token_c.clone(),token_expired.clone()]);
  let guard=crate::identity::PgSecretGuard::new(needles);
  let outcome:Result<(),()>=async {
   stage.set("checked_identity");let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
   let db=identity.database();let tx=db.begin().await.map_err(|_|())?;
   stage.set("synthetic_sessions");
   let work:Result<(),()>=async {
    tx.execute_unprepared("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES ('fixture-user-c','Fixture C','fixture-c@fixture.invalid',false,now(),now())").await.map_err(|_|())?;
    tx.execute_unprepared("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ('fixture-member-c','fixture-org-a','fixture-user-c','member',now())").await.map_err(|_|())?;
    for (id,token,user) in [("fixture-session-a",&token_a,"fixture-user-a"),("fixture-session-b",&token_b,"fixture-user-b"),("fixture-session-c",&token_c,"fixture-user-c")] {
     tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",[id.into(),token.clone().into(),user.into()])).await.map_err(|_|())?;
    }
    tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES('fixture-session-expired',$1,'fixture-user-a',now()-interval '1 hour',now(),now())",[token_expired.clone().into()])).await.map_err(|_|())?;
    Ok(())
   }.await;
   if work.is_err(){tx.rollback().await.map_err(|_|())?;return Err(())}tx.commit().await.map_err(|_|())?;
   stage.set("private_output");let obj=cfg.as_object_mut().ok_or(())?;
   for (k,v) in [("session_a",token_a),("session_b",token_b),("session_c",token_c),("session_expired",token_expired)] {obj.insert(k.into(),v.into());}
   let out=serde_json::to_vec(&cfg).map_err(|_|())?;file.seek(SeekFrom::Start(0)).map_err(|_|())?;file.set_len(0).map_err(|_|())?;file.write_all(&out).map_err(|_|())?;file.sync_all().map_err(|_|())?;Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){return Err(())}outcome
 }.await;
 assert!(result.is_ok(),"HTTP fixture session seed failed at {}; details suppressed",stage.get());
}

/// Run only after the corresponding isolated HTTP test on a fresh fixture.
#[tokio::test]
#[ignore = "requires completed isolated PG HTTP business fixture"]
async fn assert_http_fixture_canonical_effects() {
 let stage=Cell::new("config");
 let table=Cell::new("none");
 let result:Result<(),()>=async {
  let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
  let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
  let m=file.metadata().map_err(|_|())?;
  if !path.is_absolute()||!m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.permissions().mode()&0o777!=0o600||m.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
  let v:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
  let get=|k:&str|v.get(k).and_then(|x|x.as_str()).ok_or(());
  let app=get("app_url")?;let migration=get("migration_url")?;let mut needles=Vec::new();
  for raw in [app,migration] {needles.push(raw.to_owned());let u=url::Url::parse(raw).map_err(|_|())?;let p=u.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
  for k in ["session_a","session_b","session_c","session_expired"] {needles.push(get(k)?.to_owned());}
  let guard=crate::identity::PgSecretGuard::new(needles);
  let outcome:Result<(),()>=async {
   stage.set("checked_identity");
   let _identity=crate::identity::PgIdentityStore::open(app).await.map_err(|_|())?;
   stage.set("owner_connect");
   let db=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
   stage.set("fixture_ids");
   let ta=get("tenant_a")?;let tb=get("tenant_b")?;let nonce=get("identity_nonce")?;
   let ca=get("http_channel_a")?;let cb=get("http_channel_b")?;let cc=get("http_channel_c")?;
   let th=get("http_thread_a")?;let thc=get("http_thread_c")?;let msg=get("http_message_a")?;
   let scope=format!("{}:{ca}{th}",ca.len());
   let expected:Vec<(&str,Vec<serde_json::Value>)>=vec![
    ("tenant_lifecycle",vec![serde_json::json!({"tenant_id":ta,"organization_id":"fixture-org-a","identity_nonce":nonce,"lock_marker":0,"state":"ready"}),serde_json::json!({"tenant_id":tb,"organization_id":"fixture-org-b","identity_nonce":nonce,"lock_marker":0,"state":"ready"})]),
    ("channels",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"title":"Project","deleted":false,"next_event":6}),serde_json::json!({"tenant_id":tb,"channel_id":cb,"title":"Other","deleted":false,"next_event":1}),serde_json::json!({"tenant_id":ta,"channel_id":cc,"title":"Member","deleted":false,"next_event":1})]),
    ("channel_members",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"principal_id":"fixture-user-c","membership_id":"fixture-member-c","role":"member","active":true,"lock_marker":0}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"principal_id":"fixture-user-a","membership_id":"fixture-member-a","role":"owner","active":true,"lock_marker":0}),serde_json::json!({"tenant_id":tb,"channel_id":cb,"principal_id":"fixture-user-b","membership_id":"fixture-member-b","role":"owner","active":true,"lock_marker":0}),serde_json::json!({"tenant_id":ta,"channel_id":cc,"principal_id":"fixture-user-c","membership_id":"fixture-member-c","role":"owner","active":true,"lock_marker":0})]),
    ("tasks",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"thread_id":thc,"objective":"Member objective","state":"ready","revision":1,"result":null,"review_policy":"required","created_cursor":6}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"thread_id":th,"objective":"Fixture objective","state":"ready","revision":1,"result":null,"review_policy":"required","created_cursor":4})]),
    ("threads",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"thread_id":thc,"title":"Member work","status":"open","lock_marker":0}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"thread_id":th,"title":"Work","status":"open","lock_marker":0})]),
    ("messages",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"message_id":msg,"thread_id":th,"body":"hello","reply_id":null,"author_principal":"fixture-user-a","author_membership":"fixture-member-a","commit_cursor":3})]),
    ("receipts",vec![serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-c","membership_id":"fixture-member-c","operation":"thread","scope":ca,"request_key":"member-thread","fingerprint":oracle_fingerprint(&["thread","Member work"]),"object_id":thc}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-c","membership_id":"fixture-member-c","operation":"task-operation","scope":"","request_key":"member-task","fingerprint":oracle_fingerprint(&["task",ca,thc,"Member objective","required"]),"object_id":thc}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-a","membership_id":"fixture-member-a","operation":"task-operation","scope":"","request_key":"task-key","fingerprint":oracle_fingerprint(&["task",ca,th,"Fixture objective","required"]),"object_id":th}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-a","membership_id":"fixture-member-a","operation":"channel","scope":"","request_key":"one","fingerprint":oracle_fingerprint(&["channel","Project"]),"object_id":ca}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-a","membership_id":"fixture-member-a","operation":"thread","scope":ca,"request_key":"two","fingerprint":oracle_fingerprint(&["thread","Work"]),"object_id":th}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-a","membership_id":"fixture-member-a","operation":"send","scope":scope,"request_key":"three","fingerprint":oracle_fingerprint(&["send",th,"hello"]),"object_id":msg}),serde_json::json!({"tenant_id":tb,"principal_id":"fixture-user-b","membership_id":"fixture-member-b","operation":"channel","scope":"","request_key":"other","fingerprint":oracle_fingerprint(&["channel","Other"]),"object_id":cb}),serde_json::json!({"tenant_id":ta,"principal_id":"fixture-user-c","membership_id":"fixture-member-c","operation":"channel","scope":"","request_key":"before","fingerprint":oracle_fingerprint(&["channel","Member"]),"object_id":cc})]),
    ("outbox",vec![serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":5,"kind":"thread_created","entity_id":thc,"origin_principal":"fixture-user-c","origin_membership":"fixture-member-c"}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":6,"kind":"task_created","entity_id":format!("{thc}:1"),"origin_principal":"fixture-user-c","origin_membership":"fixture-member-c"}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":4,"kind":"task_created","entity_id":format!("{th}:1"),"origin_principal":"fixture-user-a","origin_membership":"fixture-member-a"}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":1,"kind":"channel_created","entity_id":ca,"origin_principal":"fixture-user-a","origin_membership":"fixture-member-a"}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":2,"kind":"thread_created","entity_id":th,"origin_principal":"fixture-user-a","origin_membership":"fixture-member-a"}),serde_json::json!({"tenant_id":ta,"channel_id":ca,"cursor":3,"kind":"message_posted","entity_id":format!("{th}:{msg}"),"origin_principal":"fixture-user-a","origin_membership":"fixture-member-a"}),serde_json::json!({"tenant_id":tb,"channel_id":cb,"cursor":1,"kind":"channel_created","entity_id":cb,"origin_principal":"fixture-user-b","origin_membership":"fixture-member-b"}),serde_json::json!({"tenant_id":ta,"channel_id":cc,"cursor":1,"kind":"channel_created","entity_id":cc,"origin_principal":"fixture-user-c","origin_membership":"fixture-member-c"})])
   ];
   for (table_name,mut expected_rows) in expected {
    // table_name is from the closed constant list above, never fixture input.
    table.set(table_name);stage.set("table_query");
    let query=format!("SELECT COALESCE(jsonb_agg(to_jsonb(x)),'[]'::jsonb)::text AS rows FROM pharos_business.{table_name} x");
    let row=db.query_one_raw(Statement::from_string(DbBackend::Postgres,query)).await.map_err(|_|())?.ok_or(())?;
    stage.set("table_parse");
    let text:String=row.try_get("","rows").map_err(|_|())?;let mut actual:Vec<serde_json::Value>=serde_json::from_str(&text).map_err(|_|())?;
    stage.set("table_compare");
    if matches!(table_name,"channels"|"threads") {for item in &mut actual {let object=item.as_object_mut().ok_or(())?;if !object.remove("created_at").is_some_and(|v|v.is_string()){return Err(())}}}
    let actual_count=actual.len();let expected_count=expected_rows.len();
    let actual=canonical_rows(&actual);
    let expected_rows=canonical_rows(&expected_rows);
    if actual!=expected_rows {
      use sha2::{Digest,Sha256};
      let ah=Sha256::digest(serde_json::to_vec(&actual).map_err(|_|())?);let eh=Sha256::digest(serde_json::to_vec(&expected_rows).map_err(|_|())?);
      eprintln!("canonical_table={} expected_count={} actual_count={} expected_sha256={:x} actual_sha256={:x}",table_name,expected_count,actual_count,eh,ah);
      return Err(())
    }
   }
   table.set("none");stage.set("manifest_query");
   let manifest=db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT count(*)=1 AND bool_and(b.singleton AND b.format_version=3 AND b.identity_nonce::text=i.instance_nonce AND b.identity_database=current_database() AND b.owner_role=i.owner_role AND b.app_role=i.app_role) AS ok FROM pharos_business.manifest b CROSS JOIN pharos_identity.pharos_identity_manifest i".to_owned())).await.map_err(|_|())?.ok_or(())?;
   stage.set("manifest_compare");
   if !manifest.try_get::<bool>("","ok").map_err(|_|())? {return Err(())}
   stage.set("mapping_query");
   let mappings=db.query_all_raw(Statement::from_string(DbBackend::Postgres,"SELECT organization_id,tenant_id FROM pharos_control.tenant_mappings ORDER BY organization_id".to_owned())).await.map_err(|_|())?;
   stage.set("mapping_count");
   if mappings.len()!=2{eprintln!("canonical_check=mapping_count expected_count=2 actual_count={}",mappings.len());return Err(())}
   stage.set("mapping_compare");
   for (row,(org,tenant)) in mappings.iter().zip([("fixture-org-a",ta),("fixture-org-b",tb)]) {if row.try_get::<String>("","organization_id").map_err(|_|())?!=org || row.try_get::<String>("","tenant_id").map_err(|_|())?!=tenant{return Err(())}}

   Ok(())
  }.with_subscriber(guard.subscriber()).await;
  if !guard.safe_and_observed(){stage.set("trace_guard");return Err(())}outcome
 }.await;
 assert!(result.is_ok(),"HTTP canonical effects check failed: stage={} table={}; details suppressed",stage.get(),table.get());
}

// Independently specified v1 wire fingerprint: domain tag, then u64 big-endian length and UTF-8 bytes for each part.
fn oracle_fingerprint(parts:&[&str])->String { use sha2::{Digest,Sha256}; let mut h=Sha256::new();h.update(b"pharos-business-v1\0");for p in parts {h.update((p.len() as u64).to_be_bytes());h.update(p.as_bytes());}format!("{:x}",h.finalize()) }

/// Normalize object key order recursively while preserving array order and
/// scalar types, then sort complete rows as a vector (duplicates retained).
fn canonical_rows(rows:&[serde_json::Value])->Vec<String> {
    let mut values:Vec<String>=rows.iter().map(|row|{let mut row=row.clone();row.sort_all_objects();row.to_string()}).collect();
    values.sort();values
}
#[test]
fn canonical_rows_ignore_object_insertion_and_row_order_but_reject_drift() {
    use serde_json::{Map,Value,json};
    fn object(id:&str,reverse:bool)->Value {
        let x=if id=="a" {2} else {1};
        let mut inner=Map::new();if reverse {inner.insert("y".into(),json!(2));inner.insert("x".into(),json!(x));}else{inner.insert("x".into(),json!(x));inner.insert("y".into(),json!(2));}
        let mut row=Map::new();if reverse {row.insert("nested".into(),Value::Object(inner));row.insert("id".into(),json!(id));}else{row.insert("id".into(),json!(id));row.insert("nested".into(),Value::Object(inner));}Value::Object(row)
    }
    let left=vec![object("a",false),object("b",false)];
    let right=vec![object("b",true),object("a",true)];
    // The old comparator must actually fail under preserve_order; otherwise
    // the instrument did not reproduce the observed configuration.
    let mut old_left=left.clone();let mut old_right=right.clone();old_left.sort_by_key(|v|v.to_string());old_right.sort_by_key(|v|v.to_string());assert_eq!(old_left[0]["id"],"a");assert_eq!(old_right[0]["id"],"b");assert_ne!(old_left,old_right);
    assert_eq!(canonical_rows(&left),canonical_rows(&right));
    assert_ne!(canonical_rows(&left),canonical_rows(&[left[0].clone(),object("a",true)]));
    assert_ne!(canonical_rows(&left),canonical_rows(&[left[0].clone()]));
    let mut changed=right.clone();changed[0]["nested"]["x"]=json!(3);assert_ne!(canonical_rows(&left),canonical_rows(&changed));
    let mut changed_type=right.clone();changed_type[0]["nested"]["x"]=json!("1");assert_ne!(canonical_rows(&left),canonical_rows(&changed_type));
    let array_a=vec![json!({"array":[1,2]})];let array_b=vec![json!({"array":[2,1]})];assert_ne!(canonical_rows(&array_a),canonical_rows(&array_b));
}
