//! Ignored: dedicated PG18 database, independently created two-tenant v2 fixture.
use super::store::{Actor, CheckedTenant, Error};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait, DbErr, RuntimeErr};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

#[tokio::test]
#[ignore = "requires isolated PG18 v2 two-tenant business fixture"]
async fn tenant_transactions_replay_isolate_rollback_and_revoke() {
    let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("private fixture configuration required"));
    let m=std::fs::symlink_metadata(&path).expect("fixture metadata");
    assert!(path.is_absolute() && m.file_type().is_file() && m.permissions().mode() & 0o077 == 0);
    let v:serde_json::Value=serde_json::from_slice(&std::fs::read(path).expect("fixture config")).expect("fixture config format");
    let get=|name:&str|v.get(name).and_then(|x|x.as_str()).expect("fixture field").to_owned();
    let app=crate::identity::control_connect(&get("app_url"),true).await.map_err(|_|()).expect("fixture app connect");
    let owner=crate::identity::control_connect(&get("migration_url"),false).await.map_err(|_|()).expect("fixture owner connect");
    let a=Actor{principal:get("principal_a"),membership:get("membership_a")};
    let b=Actor{principal:get("principal_b"),membership:get("membership_b")};
    let tenant_a=get("tenant_a");let tenant_b=get("tenant_b");let org_a=get("organization_a");let org_b=get("organization_b");let nonce=get("identity_nonce");
    let _ = (&org_b,&nonce);
    // The production constructor must validate the checked v2 identity, the
    // control reservation and fixed catalog rather than adopt arbitrary DDL.
    let checked=crate::identity::PgIdentityStore::open(&get("app_url")).await.map_err(|_|()).expect("checked v2 identity");
    let tenant_id=crate::TenantId::parse(&tenant_a).expect("tenant id");
    let one=CheckedTenant::open(&checked,&tenant_id,&a.principal).await.map_err(|_|()).expect("checked tenant a");
    let tenant_id_b=crate::TenantId::parse(&tenant_b).expect("tenant b id");
    let two=CheckedTenant::open(&checked,&tenant_id_b,&b.principal).await.map_err(|_|()).expect("checked tenant b");
    let api=super::HumanBusiness::open(&checked,&tenant_id,&a.principal,&a.membership).await.map_err(|_|()).expect("checked public business");
    // The test session is fixture-only, but the proof is issued by the real
    // BetterAuth extractor over the same checked pool used by the ledger.
    let session_id=format!("business-test-{}",uuid::Uuid::new_v4());
    let token=uuid::Uuid::new_v4().to_string();
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",[session_id.clone().into(),token.clone().into(),a.principal.clone().into()])).await.map_err(|_|()).unwrap();
    let authority=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-secret-0123456789abcdef").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&checked).await.map_err(|_|()).unwrap();
    let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {token}").parse().unwrap());
    let proof=authority.authenticate(&headers).await.map_err(|_|()).unwrap().expect("real framework session");
    let ledger=super::BusinessLedger::open_postgres(&checked).await.expect("validated business ledger");
    let other_store=crate::identity::PgIdentityStore::open(&get("app_url")).await.map_err(|_|()).unwrap();
    let other_ledger=super::BusinessLedger::open_postgres(&other_store).await.unwrap();
    assert!(matches!(other_ledger.bind_postgres(&tenant_id,proof.clone()).await,Err(super::BusinessError::Denied)));
    let scope=ledger.bind_postgres(&tenant_id,proof).await.expect("checked ledger tenant");
    assert_eq!(ledger.require_worker_tasks(),Err(super::BusinessError::MissingCapability));
    let revoke_id=format!("business-revoked-{}",uuid::Uuid::new_v4());let revoke_token=uuid::Uuid::new_v4().to_string();
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",[revoke_id.clone().into(),revoke_token.clone().into(),a.principal.clone().into()])).await.map_err(|_|()).unwrap();
    headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {revoke_token}").parse().unwrap());
    let stale=authority.authenticate(&headers).await.map_err(|_|()).unwrap().unwrap();
    let revoked_scope=ledger.bind_postgres(&tenant_id,stale).await.unwrap();
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_identity.session WHERE id=$1",[revoke_id.into()])).await.map_err(|_|()).unwrap();
    assert!(matches!(revoked_scope.channels().await,Err(super::BusinessError::Denied)));
    let mapping_before=app.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT organization_id,tenant_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",[tenant_a.clone().into()])).await.map_err(|_|()).unwrap().unwrap();
    let mapping_pair=(mapping_before.try_get::<String>("","organization_id").unwrap(),mapping_before.try_get::<String>("","tenant_id").unwrap());
    let update=app.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_control.tenant_mappings SET tenant_id=tenant_id WHERE tenant_id=$1",[tenant_a.clone().into()])).await;
    let delete=app.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_control.tenant_mappings WHERE tenant_id=$1",[tenant_a.clone().into()])).await;
    assert!(sqlstate_is(update,"42501") && sqlstate_is(delete,"42501"));
    let mapping_after=app.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT organization_id,tenant_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",[tenant_a.clone().into()])).await.map_err(|_|()).unwrap().unwrap();
    assert_eq!((mapping_after.try_get::<String>("","organization_id").unwrap(),mapping_after.try_get::<String>("","tenant_id").unwrap()),mapping_pair);
    owner.execute_unprepared("CREATE VIEW pharos_business.fixture_unexpected_view AS SELECT 1 AS x").await.map_err(|_|()).expect("install fixture drift");
    let rejected=CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_err();
    let removed=owner.execute_unprepared("DROP VIEW pharos_business.fixture_unexpected_view").await;
    assert!(removed.is_ok());assert!(rejected);
    assert!(CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_ok());
    owner.execute_unprepared("ALTER TABLE pharos_business.channels ADD CONSTRAINT fixture_extra_check CHECK (length(title)>0)").await.map_err(|_|()).expect("install check drift");
    let rejected=CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_err();
    let removed=owner.execute_unprepared("ALTER TABLE pharos_business.channels DROP CONSTRAINT fixture_extra_check").await;
    assert!(removed.is_ok());assert!(rejected);
    assert!(CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_ok());
    let role_row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT app_role FROM pharos_business.manifest".to_owned())).await.map_err(|_|()).unwrap().unwrap();
    let app_role:String=role_row.try_get("","app_role").unwrap();
    let role=format!("\"{}\"",app_role.replace('"',"\"\""));
    // The row lock requires exactly one UPDATE column; status must remain owner-controlled.
    let privilege=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT has_column_privilege($1::name,'pharos_business.threads','lock_marker','UPDATE') AS marker,has_column_privilege($1::name,'pharos_business.threads','status','UPDATE') AS status,has_table_privilege($1::name,'pharos_business.threads','UPDATE') AS whole",[app_role.clone().into()])).await.map_err(|_|()).unwrap().unwrap();
    assert!(privilege.try_get::<bool>("","marker").unwrap());assert!(!privilege.try_get::<bool>("","status").unwrap());assert!(!privilege.try_get::<bool>("","whole").unwrap());

    owner.execute_unprepared(&format!("GRANT UPDATE (title) ON pharos_business.channels TO {role}")).await.map_err(|_|()).expect("install ACL drift");
    let rejected=CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_err();
    let removed=owner.execute_unprepared(&format!("REVOKE UPDATE (title) ON pharos_business.channels FROM {role}")).await;
    assert!(removed.is_ok());assert!(rejected);
    assert!(CheckedTenant::open(&checked,&tenant_id,&a.principal).await.is_ok());
    assert!(api.list_channels().await.unwrap().is_empty());
    let channel=one.create_channel(&a,"project","channel-key").await.map_err(|_|()).unwrap();
    assert_eq!(one.create_channel(&a,"project","channel-key").await.map_err(|_|()).unwrap(),channel);
    let ledger_channel=scope.create_channel("channel-key","project").await.unwrap();
    assert_eq!((&ledger_channel.id,&ledger_channel.name),(&channel,&"project".to_owned()));
    let wire_channel=api.create_channel(" project "," channel-key ").await.unwrap();
    assert_eq!((wire_channel.id,wire_channel.name),(channel.clone(),"project".to_owned()));
    assert_eq!(one.create_channel(&a,"changed","channel-key").await,Err(Error::Conflict));
    assert_eq!(two.create_thread(&b,&channel,"wrong tenant","k").await,Err(Error::Denied));
    let thread=one.create_thread(&a,&channel,"thread","thread-key").await.map_err(|_|()).unwrap();
    let lock=app.begin().await.map_err(|_|()).unwrap();
    let locked=lock.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",[tenant_a.clone().into(),channel.clone().into(),thread.clone().into()])).await.map_err(|_|()).unwrap();assert!(locked.is_some());assert!(lock.rollback().await.is_ok());
    let forbidden=app.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.threads SET status='archived' WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[tenant_a.clone().into(),channel.clone().into(),thread.clone().into()])).await;assert!(sqlstate_is(forbidden,"42501"));

    let listed=api.list_channels().await.unwrap();assert_eq!(listed.len(),1);assert_eq!((listed[0].id.as_str(),listed[0].name.as_str()),(channel.as_str(),"project"));
    assert!(matches!(api.list_threads("not-a-channel").await,Err(super::HumanBusinessError::Denied)));
    let wire_thread=api.create_thread(&channel," thread "," thread-key ").await.unwrap();
    assert_eq!((wire_thread.id,wire_thread.channel_id,wire_thread.title),(thread.clone(),channel.clone(),"thread".to_owned()));
    let message=one.send(&a,&channel,Some(&thread),"hello","message-key").await.map_err(|_|()).unwrap();
    let wire_message=api.send_thread(&thread," hello "," message-key ").await.unwrap();
    assert_eq!((wire_message.id,wire_message.channel_id,wire_message.thread_id,wire_message.body,wire_message.author_principal_id),(message.clone(),channel.clone(),thread.clone(),"hello".to_owned(),a.principal.clone()));
    assert_eq!(one.send(&a,&channel,Some(&thread),"hello","message-key").await.map_err(|_|()).unwrap(),message);
    assert_eq!(one.send(&a,&channel,Some(&thread),"changed","message-key").await,Err(Error::Conflict));
    let listed_threads=api.list_threads(&channel).await.unwrap();assert!(listed_threads.iter().any(|x|x.id==thread));
    let ledger_threads=scope.threads(&channel).await.unwrap(); assert_eq!(ledger_threads[0].id,thread);
    let ledger_messages=scope.messages(&thread).await.unwrap(); assert_eq!(ledger_messages[0].id,message); assert_eq!(ledger_messages[0].author.actor_id,a.principal);
    let listed_messages=api.list_thread_messages(&thread).await.unwrap();assert_eq!(listed_messages.len(),1);assert_eq!((listed_messages[0].id.as_str(),listed_messages[0].body.as_str()),(message.as_str(),"hello"));
    let resolved=one.send_thread(&a,&thread," hello "," message-key ").await.unwrap();
    assert_eq!((resolved.id,resolved.channel,resolved.body),(message.clone(),channel.clone(),"hello".to_owned()));
    assert_eq!(two.send_thread(&b,&thread,"hello","message-key").await,Err(Error::Denied));
    assert_eq!(one.send_thread(&a,&thread,"different","message-key").await,Err(Error::Conflict));
    // Two independently opened one-connection pools race the same key.
    let second_identity=crate::identity::PgIdentityStore::open(&get("app_url")).await.map_err(|_|()).expect("second checked identity");
    let parallel=CheckedTenant::open(&second_identity,&tenant_id,&a.principal).await.map_err(|_|()).expect("second checked tenant");
    let first_pid=backend_pid(&checked.database()).await;
    let second_pid=backend_pid(&second_identity.database()).await;
    assert_ne!(first_pid,second_pid);
    let holder=owner.begin().await.map_err(|_|()).expect("hold tenant transaction");
    let held_pid=backend_pid(&holder).await;
    holder.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT tenant_id FROM pharos_business.tenant_lifecycle WHERE tenant_id=$1 FOR UPDATE",[tenant_a.clone().into()])).await.map_err(|_|()).expect("hold tenant row").expect("tenant row");
    let observer=async {
        let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);
        let mut observed=false;
        while tokio::time::Instant::now()<deadline {
            let q=Statement::from_sql_and_values(DbBackend::Postgres,"WITH RECURSIVE w(root,pid,path) AS (SELECT p,p,ARRAY[p] FROM unnest(ARRAY[$1::int,$2::int]) p UNION ALL SELECT w.root,b.pid,w.path || b.pid FROM w CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(w.pid)) b(pid) WHERE NOT b.pid=ANY(w.path) AND cardinality(w.path)<16) SELECT count(DISTINCT root)::bigint AS n FROM w WHERE pid=$3",[first_pid.into(),second_pid.into(),held_pid.into()]);
            if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,app.query_one_raw(q)).await {if row.try_get::<i64>("","n").ok()==Some(2) {observed=true;break}}
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let released=holder.rollback().await.is_ok();
        (observed,released)
    };
    let (left,right,(observed,released))=tokio::join!(one.send(&a,&channel,None,"racing","race-key"),parallel.send(&a,&channel,None,"racing","race-key"),observer);
    assert!(released && observed,"two exact application connections must wait behind the tenant lock");
    assert_eq!(left.unwrap(),right.unwrap());
    assert_eq!(backend_pid(&checked.database()).await,first_pid);
    assert_eq!(backend_pid(&second_identity.database()).await,second_pid);
    let rows=app.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT cursor FROM pharos_business.outbox WHERE tenant_id=$1 AND channel_id=$2 ORDER BY cursor",[tenant_a.clone().into(),channel.clone().into()])).await.map_err(|_|()).unwrap();
    let cursors:Vec<i64>=rows.iter().map(|r|r.try_get("","cursor").unwrap()).collect();
    assert_eq!(cursors,vec![1,2,3,4]);
    let query=||Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2) AS messages,(SELECT count(*) FROM pharos_business.outbox WHERE tenant_id=$1 AND channel_id=$2) AS events",[tenant_a.clone().into(),channel.clone().into()]);
    let before=app.query_one_raw(query()).await.map_err(|_|()).unwrap().unwrap();
    let counts=(before.try_get::<i64>("","messages").unwrap(),before.try_get::<i64>("","events").unwrap());
    assert_eq!(counts,(2,4));
    // A fixed fixture-only constraint forces failure after message + receipt writes;
    // dropping it is attempted before making assertions, even if send fails.
    owner.execute_unprepared("ALTER TABLE pharos_business.outbox ADD CONSTRAINT fixture_reject_main CHECK(kind <> 'channel_message_posted') NOT VALID").await.map_err(|_|()).expect("install rollback probe");
    let failed=one.send(&a,&channel,None,"rollback probe","rollback-key").await;
    let removed=owner.execute_unprepared("ALTER TABLE pharos_business.outbox DROP CONSTRAINT fixture_reject_main").await;
    assert!(removed.is_ok());assert_eq!(failed,Err(Error::Unavailable));
    let after=app.query_one_raw(query()).await.map_err(|_|()).unwrap().unwrap();
    assert_eq!((after.try_get::<i64>("","messages").unwrap(),after.try_get::<i64>("","events").unwrap()),counts);
    let counter=app.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT next_event FROM pharos_business.channels WHERE tenant_id=$1 AND channel_id=$2",[tenant_a.clone().into(),channel.clone().into()])).await.map_err(|_|()).unwrap().unwrap();assert_eq!(counter.try_get::<i64>("","next_event").unwrap(),4);
    assert!(one.send(&a,&channel,None,"rollback probe","rollback-key").await.is_ok());
    let second_message=api.send_thread(&thread,"second","second-message-key").await.unwrap();
    let ordered=api.list_thread_messages(&thread).await.unwrap();assert_eq!(ordered.iter().map(|m|m.id.as_str()).collect::<Vec<_>>(),vec![message.as_str(),second_message.id.as_str()]); assert!(second_message.created_at_ms.is_some()); assert_eq!(ordered[1].created_at_ms,second_message.created_at_ms);
    // A fixture-only outbox prune cannot change durable message ordering.
    owner.execute_unprepared("CREATE TEMP TABLE fixture_saved_outbox AS TABLE pharos_business.outbox").await.map_err(|_|()).expect("save outbox");
    owner.execute_unprepared("DELETE FROM pharos_business.outbox").await.map_err(|_|()).expect("prune fixture outbox");
    let after_prune=api.list_thread_messages(&thread).await;
    let restored=owner.execute_unprepared("INSERT INTO pharos_business.outbox SELECT * FROM fixture_saved_outbox").await;
    assert!(restored.is_ok());let after_prune=after_prune.unwrap();assert_eq!(after_prune.iter().map(|m|m.id.as_str()).collect::<Vec<_>>(),vec![message.as_str(),second_message.id.as_str()]);
    let main_message=one.send(&a,&channel,None,"root source","root-source-key").await.unwrap();
    let reply=scope.pg_channel_reply(&channel,"human reply","human-reply-key",Some(&main_message)).await.unwrap();
    assert_eq!(reply.reply_to_message_id.as_deref(),Some(main_message.as_str()));
    assert_eq!(scope.pg_channel_reply(&channel,"human reply","human-reply-key",Some(&main_message)).await.unwrap(),reply);
    assert!(matches!(scope.pg_channel_reply(&channel,"human reply","human-reply-key",Some(&message)).await,Err(super::BusinessError::Conflict)));
    assert!(matches!(scope.pg_channel_reply(&channel,"bad reply","bad-reply-key",Some(&message)).await,Err(super::BusinessError::Denied)));

    let rooted=api.create_rooted_thread(&channel,"rooted","root-thread-key",&main_message).await.unwrap();
    assert_eq!(rooted.root_message_id.as_deref(),Some(main_message.as_str()));
    assert_eq!(api.create_rooted_thread(&channel,"rooted","root-thread-key",&main_message).await.unwrap(),rooted);
    assert!(matches!(api.create_rooted_thread(&channel,"rooted","root-conflict",&main_message).await,Err(super::HumanBusinessError::Conflict)));
    assert!(matches!(api.create_rooted_thread(&channel,"wrong","root-wrong",&message).await,Err(super::HumanBusinessError::Denied)));
    assert!(api.list_threads(&channel).await.unwrap().iter().any(|t|t.id==rooted.id&&t.root_message_id.as_deref()==Some(main_message.as_str())));

    // A second channel with the same tenant-local thread id is legal in the
    // current physical schema. The thread-only API must reject ambiguity.
    let other_channel=one.create_channel(&a,"other","other-channel-key").await.unwrap();
    assert!(matches!(scope.pg_channel_reply(&other_channel,"bad","foreign-reply-key",Some(&main_message)).await,Err(super::BusinessError::Denied)));
    assert!(matches!(api.create_rooted_thread(&other_channel,"cross scope","cross-scope-root",&main_message).await,Err(super::HumanBusinessError::Denied)));
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channels SET created_at='2020-01-01T00:00:00Z' WHERE tenant_id=$1 AND channel_id IN ($2,$3)",[tenant_a.clone().into(),channel.clone().into(),other_channel.clone().into()])).await.map_err(|_|()).expect("tie fixture creation times");
    let tied=api.list_channels().await.unwrap();let mut expected_ids=vec![channel.clone(),other_channel.clone()];expected_ids.sort();assert_eq!(tied.into_iter().map(|x|x.id).collect::<Vec<_>>(),expected_ids);
    let (concurrent_a,concurrent_b)=tokio::join!(one.send_thread(&a,&thread,"concurrent-a","read-order-a"),parallel.send_thread(&a,&thread,"concurrent-b","read-order-b"));
    assert!(concurrent_a.is_ok()&&concurrent_b.is_ok());
    let ordered_db=app.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT message_id FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 ORDER BY commit_cursor",[tenant_a.clone().into(),channel.clone().into(),thread.clone().into()])).await.map_err(|_|()).unwrap();
    let ids:Vec<String>=ordered_db.iter().map(|r|r.try_get("","message_id").unwrap()).collect();
    assert_eq!(api.list_thread_messages(&thread).await.unwrap().into_iter().map(|x|x.id).collect::<Vec<_>>(),ids);
    let latest=api.thread_page(&thread,None,None,2).await.unwrap();
    assert_eq!(latest.iter().map(|x|x.id.as_str()).collect::<Vec<_>>(), ids[ids.len()-2..].iter().map(String::as_str).collect::<Vec<_>>());
    let next=api.thread_page(&thread,None,Some(&ids[0]),2).await.unwrap();
    assert_eq!(next.iter().map(|x|x.id.as_str()).collect::<Vec<_>>(), ids[1..3].iter().map(String::as_str).collect::<Vec<_>>());
    assert!(api.thread_page(&thread,Some("foreign"),None,2).await.is_err());
    // The full and paginated reads must preserve the stored Agent identity,
    // session, reply reference and creation time, not manufacture a human.
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.messages SET author_kind='agent',author_actor_id='fixture-agent',author_session_ref='fixture-session',reply_id=$4 WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",[tenant_a.clone().into(),channel.clone().into(),second_message.id.clone().into(),message.clone().into()])).await.unwrap();
    let full=api.list_thread_messages(&thread).await.unwrap();
    let paged=api.thread_page(&thread,None,Some(&message),100).await.unwrap();
    for row in [full.iter().find(|x|x.id==second_message.id).unwrap(),paged.iter().find(|x|x.id==second_message.id).unwrap()] {
        assert_eq!((row.author_kind.as_str(),row.author_actor_id.as_str(),row.author_principal_id.as_str(),row.author_session_ref.as_deref()),("agent","fixture-agent",a.principal.as_str(),Some("fixture-session")));
        assert_eq!(row.reply_to_message_id.as_deref(),Some(message.as_str())); assert!(row.created_at_ms.is_some());
    }


    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title) VALUES($1,$2,$3,'fixture')",[tenant_a.clone().into(),other_channel.clone().into(),thread.clone().into()])).await.map_err(|_|()).expect("install duplicate thread");
    let ambiguous=api.send_thread(&thread,"ambiguous","ambiguous-key").await;
    let ambiguous_read=api.list_thread_messages(&thread).await;
    let removed=owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[tenant_a.clone().into(),other_channel.into(),thread.clone().into()])).await;
    assert!(removed.is_ok());
    assert!(matches!(ambiguous,Err(super::HumanBusinessError::Denied)));
    assert!(matches!(ambiguous_read,Err(super::HumanBusinessError::Denied)));
    // A channel-grant update must serialize with the checked read, even
    // though the application role itself cannot change active membership.
    let channel_revoke=owner.begin().await.map_err(|_|()).expect("channel revoke transaction");
    let channel_revoke_pid=backend_pid(&channel_revoke).await;
    channel_revoke.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channel_members SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",[tenant_a.clone().into(),channel.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|()).expect("hold channel revoke");
    let read_pid=backend_pid(&checked.database()).await;
    let observe_channel=async {
        let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);let mut blocked=false;
        while tokio::time::Instant::now()<deadline {
            let q=Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $1::int = ANY(pg_catalog.pg_blocking_pids($2::int)) AS blocked",[channel_revoke_pid.into(),read_pid.into()]);
            if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,app.query_one_raw(q)).await {if row.try_get::<bool>("","blocked").ok()==Some(true){blocked=true;break}}
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        if blocked {(true,channel_revoke.commit().await.is_ok())} else {(false,channel_revoke.rollback().await.is_ok())}
    };
    let (read_during,(blocked,finished))=tokio::join!(api.list_threads(&channel),observe_channel);
    // Restore fixture state before assertions even on an observer failure.
    let restored=owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channel_members SET active=true WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",[tenant_a.clone().into(),channel.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await;
    assert!(restored.is_ok()&&blocked&&finished,"exact read must wait for channel membership revocation");
    assert!(matches!(read_during,Err(super::HumanBusinessError::Denied)));
    assert_eq!(backend_pid(&checked.database()).await,read_pid);
    assert!(api.list_threads(&channel).await.is_ok());
    // Task auth and effect use the same checked session and transaction.
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.threads SET status='archived' WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[tenant_a.clone().into(),channel.clone().into(),thread.clone().into()])).await.map_err(|_|()).unwrap();
    assert!(matches!(scope.create_task("archived-task",&thread,"objective","required").await,Err(super::BusinessError::Denied)));
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.threads SET status='open' WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[tenant_a.clone().into(),channel.clone().into(),thread.clone().into()])).await.map_err(|_|()).unwrap();
    headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {token}").parse().unwrap());
    let second_authority=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-secret-0123456789abcdef").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&second_identity).await.map_err(|_|()).unwrap();
    let second_proof=second_authority.authenticate(&headers).await.map_err(|_|()).unwrap().unwrap();
    let second_ledger=super::BusinessLedger::open_postgres(&second_identity).await.unwrap();
    let second_scope=second_ledger.bind_postgres(&tenant_id,second_proof).await.unwrap();
    let first_task_pid=backend_pid(&checked.database()).await;
    let second_task_pid=backend_pid(&second_identity.database()).await;
    assert_ne!(first_task_pid,second_task_pid);
    let task_holder=owner.begin().await.map_err(|_|()).unwrap();
    let task_held_pid=backend_pid(&task_holder).await;
    task_holder.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT tenant_id FROM pharos_business.tenant_lifecycle WHERE tenant_id=$1 FOR UPDATE",[tenant_a.clone().into()])).await.map_err(|_|()).unwrap().unwrap();
    let observer=async {
        let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);
        let mut observed=false;
        while tokio::time::Instant::now()<deadline {
            let q=Statement::from_sql_and_values(DbBackend::Postgres,"WITH RECURSIVE w(root,pid,path) AS (SELECT p,p,ARRAY[p] FROM unnest(ARRAY[$1::int,$2::int]) p UNION ALL SELECT w.root,b.pid,w.path || b.pid FROM w CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(w.pid)) b(pid) WHERE NOT b.pid=ANY(w.path) AND cardinality(w.path)<16) SELECT count(DISTINCT root)::bigint AS n FROM w WHERE pid=$3",[first_task_pid.into(),second_task_pid.into(),task_held_pid.into()]);
            if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,app.query_one_raw(q)).await {if row.try_get::<i64>("","n").ok()==Some(2) {observed=true;break}}
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let released=task_holder.rollback().await.is_ok();(observed,released)
    };
    let (first,replay,(observed,released))=tokio::join!(scope.create_task("same-task",&thread,"objective","required"),second_scope.create_task("same-task",&thread,"objective","required"),observer);
    assert!(observed&&released);assert_eq!(backend_pid(&checked.database()).await,first_task_pid);assert_eq!(backend_pid(&second_identity.database()).await,second_task_pid);
    let first=first.unwrap();let replay=replay.unwrap();assert_eq!(first,replay);assert_eq!(first.state,"ready");assert_eq!(first.revision,1);
    assert!(matches!(scope.create_task("same-task",&thread,"changed","required").await,Err(super::BusinessError::Conflict)));
    assert!(matches!(scope.create_task("other-task",&thread,"objective","required").await,Err(super::BusinessError::Conflict)));
    assert!(first.author.is_some());
    let page=scope.tasks_page(&channel,Some("ready"),None,1).await.unwrap();
    assert_eq!(page,vec![first.clone()]);
    assert!(scope.tasks_page(&channel,Some("ready"),Some(&thread),1).await.unwrap().is_empty());
    assert!(matches!(scope.tasks_page(&channel,None,Some("missing"),1).await,Err(super::BusinessError::Invalid)));
    assert_eq!(scope.task(&thread).await.unwrap(),first);assert_eq!(scope.tasks(&channel).await.unwrap(),vec![first]);
    let task_counts=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.tasks WHERE tenant_id=$1 AND thread_id=$2) AS tasks,(SELECT count(*) FROM pharos_business.outbox WHERE tenant_id=$1 AND kind='task_created' AND entity_id=$3) AS events,(SELECT count(*) FROM pharos_business.receipts WHERE tenant_id=$1 AND operation='task-operation' AND request_key='same-task') AS receipts",[tenant_a.clone().into(),thread.clone().into(),format!("{thread}:1").into()])).await.map_err(|_|()).unwrap().unwrap();
    assert_eq!((task_counts.try_get::<i64>("","tasks").unwrap(),task_counts.try_get::<i64>("","events").unwrap(),task_counts.try_get::<i64>("","receipts").unwrap()),(1,1,1));
    // Preserve the exact fixture row for a new membership instance; the ID is
    // changed before reinsertion, never reconnecting the old grant implicitly.
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"CREATE TEMP TABLE fixture_saved_member AS SELECT * FROM pharos_identity.member WHERE id=$1 AND \"organizationId\"=$2 AND \"userId\"=$3",[a.membership.clone().into(),org_a.clone().into(),a.principal.clone().into()])).await.map_err(|_|()).expect("save fixture member");
    let reply=scope.send_thread_reply("thread-reply-key",&thread,"reply",Some(&message)).await.unwrap();
    assert_eq!(reply.reply_to_message_id.as_deref(),Some(message.as_str()));
    assert_eq!(scope.send_thread_reply("thread-reply-key",&thread,"reply",Some(&message)).await.unwrap().id,reply.id);
    assert_eq!(scope.send_thread_reply("thread-reply-key",&thread,"reply",Some(&second_message.id)).await,Err(super::BusinessError::Conflict));
    assert!(matches!(scope.send_thread_reply("wrong-parent-key",&thread,"reply",Some(&main_message)).await,Err(super::BusinessError::Denied)));
    assert!(matches!(two.send_thread_reply(&b,&thread,"reply","foreign-tenant",Some(&message)).await,Err(Error::Denied)));
    assert!(scope.messages(&thread).await.unwrap().iter().any(|x|x.id==reply.id && x.reply_to_message_id.as_deref()==Some(message.as_str())));
    // Destructive only within the dedicated fixture: exact identity row is revoked.
    let revoker=owner.begin().await.map_err(|_|()).expect("revoke transaction");
    let revoke_pid=backend_pid(&revoker).await;
    revoker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_identity.member WHERE id=$1 AND \"organizationId\"=$2 AND \"userId\"=$3",[a.membership.clone().into(),org_a.clone().into(),a.principal.clone().into()])).await.map_err(|_|()).expect("fixture revoke");
    let sender_pid=backend_pid(&checked.database()).await;
    let reader_pid=backend_pid(&second_identity.database()).await;
    assert_ne!(sender_pid,reader_pid);
    let observe_revoke=async {
        let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);
        let mut blocked=false;
        while tokio::time::Instant::now()<deadline {
            let q=Statement::from_sql_and_values(DbBackend::Postgres,"WITH RECURSIVE w(root,pid,path) AS (SELECT p,p,ARRAY[p] FROM unnest(ARRAY[$1::int,$2::int]) p UNION ALL SELECT w.root,b.pid,w.path || b.pid FROM w CROSS JOIN LATERAL unnest(pg_catalog.pg_blocking_pids(w.pid)) b(pid) WHERE NOT b.pid=ANY(w.path) AND cardinality(w.path)<16) SELECT count(DISTINCT root)::bigint AS n FROM w WHERE pid=$3",[sender_pid.into(),reader_pid.into(),revoke_pid.into()]);
            if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,app.query_one_raw(q)).await {if row.try_get::<i64>("","n").ok()==Some(2) {blocked=true;break}}
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        if blocked {(true,revoker.commit().await.is_ok())} else {(false,revoker.rollback().await.is_ok())}
    };
    let (revoked,revoked_read,(blocked,finished))=tokio::join!(one.send(&a,&channel,None,"after revoke","revoked-key"),parallel.list_channels(&a),observe_revoke);
    assert!(blocked && finished,"revoke must hold the exact membership row before the read and send");
    assert_eq!(revoked,Err(Error::Denied));assert_eq!(revoked_read,Err(Error::Denied));
    assert_eq!(backend_pid(&checked.database()).await,sender_pid);assert_eq!(backend_pid(&second_identity.database()).await,reader_pid);
    assert_eq!(one.send_thread(&a,&thread,"after revoke","revoked-thread-key").await,Err(Error::Denied));
    assert!(matches!(api.list_channels().await,Err(super::HumanBusinessError::Denied)));
    assert!(matches!(scope.channels().await,Err(super::BusinessError::Denied)));
    assert!(matches!(scope.task(&thread).await,Err(super::BusinessError::Denied)));
    let new_membership=format!("fixture-rejoin-{}",uuid::Uuid::new_v4());
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE fixture_saved_member SET id=$1",[new_membership.clone().into()])).await.map_err(|_|()).expect("set replacement instance");
    owner.execute_unprepared("INSERT INTO pharos_identity.member SELECT * FROM fixture_saved_member").await.map_err(|_|()).expect("rejoin fixture member");
    assert_eq!(one.send_thread(&a,&thread,"old instance","old-instance-key").await,Err(Error::Denied));
    let fresh=Actor{principal:a.principal.clone(),membership:new_membership};
    assert_eq!(one.send_thread(&fresh,&thread,"new instance without channel grant","new-instance-key").await,Err(Error::Denied));
    assert!(one.list_channels(&fresh).await.unwrap().is_empty());
    assert_eq!(one.list_threads(&fresh,&channel).await,Err(Error::Denied));
    assert_eq!(one.list_thread_messages(&fresh,&thread).await,Err(Error::Denied));
    assert!(one.create_channel(&fresh,"fresh membership","fresh-instance-key").await.is_ok());
    owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_identity.session WHERE id=$1",[session_id.into()])).await.map_err(|_|()).unwrap();
}

fn sqlstate_is<T>(result: Result<T, DbErr>, expected: &str) -> bool {
    match result {
        Err(DbErr::Exec(RuntimeErr::SqlxError(error))) | Err(DbErr::Query(RuntimeErr::SqlxError(error))) => match error.as_ref() {
            better_auth::seaorm::sea_orm::sqlx::Error::Database(database) => database.code().as_deref()==Some(expected),
            _ => false,
        },
        _ => false,
    }
}

async fn backend_pid<C: ConnectionTrait>(db: &C) -> i32 {
    db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_catalog.pg_backend_pid() AS pid".to_owned())).await.map_err(|_|()).unwrap().unwrap().try_get("","pid").unwrap()
}
