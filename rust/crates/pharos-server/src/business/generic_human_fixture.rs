//! Owned, ignored PG18 fixture. No provider; never print config, tokens or rows.
use super::*;
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt},path::PathBuf};
use tracing::instrument::WithSubscriber;

#[tokio::test(flavor="multi_thread",worker_threads=4)]
#[ignore="requires a fresh owned checked PG18 two-tenant business fixture"]
async fn generic_human_and_channel_checked_session_real_pg() {
    assert!(fixture().await.is_ok(),"generic human/channel PG fixture failed");
}
async fn fixture()->Result<(),()> {
    let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
    let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
    let meta=file.metadata().map_err(|_|())?;
    if !path.is_absolute()||!meta.is_file()||meta.uid()!=unsafe{libc::geteuid()}||meta.mode()&0o7777!=0o600||meta.len()>65536{return Err(())}
    let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
    if bytes.len()>65536{return Err(())}let v:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
    let get=|key:&str|->Result<String,()>{v.get(key).and_then(|x|x.as_str()).map(str::to_owned).ok_or(())};
    let app=get("app_url")?;let migration=get("migration_url")?;let principal=get("principal_a")?;let tenant=get("tenant_a")?;let other=get("tenant_b")?;
    let mut needles=vec![app.clone(),migration.clone()];
    for raw in [&app,&migration] {let url=url::Url::parse(raw).map_err(|_|())?;let encoded=url.password().filter(|x|!x.is_empty()).ok_or(())?;needles.push(encoded.into());let query=format!("p={}",encoded.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(())?.1.into_owned());}
    let guard=crate::identity::PgSecretGuard::new(needles.clone());
    let result:Result<(),()>=async {
        let identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
        initialize_generic_human(&identity,&migration).await.map_err(|_|())?;
        let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
        let session=format!("fixture-{}",uuid::Uuid::new_v4());let token=format!("fixture-{}",uuid::Uuid::new_v4());
        owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec![session.clone().into(),token.clone().into(),principal.into()])).await.map_err(|_|())?;
        let session_b=format!("fixture-{}",uuid::Uuid::new_v4());let token_b=format!("fixture-{}",uuid::Uuid::new_v4());
        owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,'fixture-user-b',now()+interval '1 hour',now(),now())",vec![session_b.into(),token_b.clone().into()])).await.map_err(|_|())?;
        let mut token_needles=needles.clone();token_needles.extend([token.clone(),token_b.clone()]);let token_guard=crate::identity::PgSecretGuard::new(token_needles);
        let outcome:Result<(),()>=async {
            let authority=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-fixture-secret-0123456789").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&identity).await.map_err(|_|())?;
            let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {token}").parse().map_err(|_|())?);
            let proof=authority.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
            let ledger=BusinessLedger::open_postgres(&identity).await.map_err(|_|())?;
            let tid=crate::TenantId::parse(&tenant).map_err(|_|())?;let other_tid=crate::TenantId::parse(&other).map_err(|_|())?;
            if !matches!(ledger.bind_postgres(&other_tid,proof.clone()).await,Err(BusinessError::Denied)){return Err(())}
            let scoped=ledger.bind_postgres(&tid,proof.clone()).await.map_err(|_|())?;
            // A separate checked store supplies an independent single-connection pool.
            // Re-authenticate on that store: opaque proof is bound to its originating pool.
            let second_identity=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
            let second_authority=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-fixture-secret-0123456789").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&second_identity).await.map_err(|_|())?;
            let second_proof=second_authority.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
            let second_ledger=BusinessLedger::open_postgres(&second_identity).await.map_err(|_|())?;
            let second_scope=second_ledger.bind_postgres(&tid,second_proof).await.map_err(|_|())?;
            let ch=scoped.create_channel("fixture-channel-key","Fixture channel").await.map_err(|_|())?.id;
            let thread=scoped.create_thread("fixture-thread-key",&ch,"Fixture thread").await.map_err(|_|())?.id;
            let first=scoped.pg_channel_send(&ch," first ","message-1").await.map_err(|_|())?;
            if first.body!="first"||scoped.pg_channel_send(&ch," first ","message-1").await.map_err(|_|())?!=first{return Err(())}
            if !matches!(scoped.pg_channel_send(&ch,"changed","message-1").await,Err(BusinessError::Conflict)){return Err(())}
            let second=scoped.pg_channel_send(&ch,"second","message-2").await.map_err(|_|())?;
            if scoped.pg_channel_request(&ch,"message-1").await.map_err(|_|())?!=first{return Err(())}
            let reply=scoped.pg_channel_reply(&ch,"reply","reply-key",Some(&first.id)).await.map_err(|_|())?;
            if reply.reply_to_message_id.as_deref()!=Some(first.id.as_str()) || scoped.pg_channel_reply(&ch,"reply","reply-key",Some(&first.id)).await.map_err(|_|())?!=reply {return Err(())}
            if !matches!(scoped.pg_channel_reply(&ch,"reply","reply-key",Some(&second.id)).await,Err(BusinessError::Conflict)) || !matches!(scoped.pg_channel_reply(&ch,"bad","bad-reply",Some("missing" )).await,Err(BusinessError::Denied)) {return Err(())}
            let foreign=scoped.create_channel("fixture-foreign-channel","Foreign channel").await.map_err(|_|())?.id;
            if !matches!(scoped.pg_channel_reply(&foreign,"bad","cross-channel-reply",Some(&first.id)).await,Err(BusinessError::Denied)){return Err(())}
            let thread_message=scoped.send_thread("fixture-thread-message",&thread,"thread only").await.map_err(|_|())?;
            let names=scoped.message_author_names(&[first.id.clone(),thread_message.id.clone()]).await.map_err(|_|())?;
            let expected:String=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT name FROM pharos_identity.\"user\" WHERE id=$1",vec![first.author.owner_principal_id.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","name").map_err(|_|())?;
            if expected.trim().is_empty() || names.get(&first.id)!=Some(&expected) || names.get(&thread_message.id)!=Some(&expected) {return Err(())}
            // A message from an earlier membership instance must not inherit the new member's name.
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.messages SET author_membership='expired-fixture-membership' WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",vec![tenant.clone().into(),ch.clone().into(),first.id.clone().into()])).await.map_err(|_|())?;
            if scoped.message_author_names(&[first.id.clone(),thread_message.id.clone()]).await.map_err(|_|())?.contains_key(&first.id){return Err(())}
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.messages SET author_membership=(SELECT id FROM pharos_identity.member WHERE \"organizationId\"=(SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1) AND \"userId\"=author_principal) WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",vec![tenant.clone().into(),ch.clone().into(),first.id.clone().into()])).await.map_err(|_|())?;
            // A real message in the other tenant must not expose its author's name here.
            let mut headers_b=axum::http::HeaderMap::new();headers_b.insert(axum::http::header::AUTHORIZATION,format!("Bearer {token_b}").parse().map_err(|_|())?);
            let proof_b=authority.authenticate(&headers_b).await.map_err(|_|())?.ok_or(())?;
            let scoped_b=ledger.bind_postgres(&other_tid,proof_b).await.map_err(|_|())?;
            let channel_b=scoped_b.create_channel("fixture-b-channel","Fixture B").await.map_err(|_|())?.id;
            let message_b=scoped_b.pg_channel_send(&channel_b,"other tenant","fixture-b-message").await.map_err(|_|())?;
            if !scoped.message_author_names(&[message_b.id]).await.map_err(|_|())?.is_empty(){return Err(())}
            // Two different current human authors in the same Channel keep distinct names.
            owner.execute_unprepared("INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ('fixture-member-b-a','fixture-org-a','fixture-user-b','member',now())").await.map_err(|_|())?;
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,$2,'fixture-user-b','fixture-member-b-a','member')",vec![tenant.clone().into(),ch.clone().into()])).await.map_err(|_|())?;
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.messages SET author_principal='fixture-user-b',author_actor_id='fixture-user-b',author_membership='fixture-member-b-a' WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",vec![tenant.clone().into(),ch.clone().into(),second.id.clone().into()])).await.map_err(|_|())?;
            let two=scoped.message_author_names(&[first.id.clone(),second.id.clone()]).await.map_err(|_|())?;
            if two.get(&first.id)!=Some(&expected) || two.get(&second.id).map(String::as_str)!=Some("Fixture B") {return Err(())}
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channel_members SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3",vec![tenant.clone().into(),ch.clone().into(),first.author.owner_principal_id.clone().into()])).await.map_err(|_|())?;
            if !matches!(scoped.message_author_names(&[second.id.clone()]).await,Err(BusinessError::Denied)){return Err(())}
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channel_members SET active=true WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3",vec![tenant.clone().into(),ch.clone().into(),first.author.owner_principal_id.clone().into()])).await.map_err(|_|())?;
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.messages SET author_principal=$4,author_actor_id=$4,author_membership=(SELECT id FROM pharos_identity.member WHERE \"organizationId\"='fixture-org-a' AND \"userId\"=$4) WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3",vec![tenant.clone().into(),ch.clone().into(),second.id.clone().into(),first.author.owner_principal_id.clone().into()])).await.map_err(|_|())?;
            // No current access to the Channel means even known message IDs do not reveal names.
            let restricted=scoped.create_channel("fixture-restricted","Restricted").await.map_err(|_|())?.id;
            let restricted_message=scoped.pg_channel_send(&restricted,"private","fixture-restricted-message").await.map_err(|_|())?;
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.channel_members SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3",vec![tenant.clone().into(),restricted.into(),first.author.owner_principal_id.clone().into()])).await.map_err(|_|())?;
            if !matches!(scoped.message_author_names(&[restricted_message.id]).await,Ok(names) if names.is_empty()) {return Err(())}
            if !matches!(scoped.pg_channel_reply(&ch,"bad","cross-thread-reply",Some(&thread_message.id)).await,Err(BusinessError::Denied)){return Err(())}


            let page=scoped.pg_channel_page(&ch,None,Some(&first.id),10).await.map_err(|_|())?;if page.len()!=2||page[0]!=second||page[1]!=reply{return Err(())}
            if !matches!(scoped.pg_channel_page(&ch,Some("missing"),None,10).await,Err(BusinessError::NotFound)){return Err(())}
            let spec=crate::human_requests::Spec{kind:"choice".into(),question:"Choose".into(),options:vec![crate::human_requests::OptionItem{id:"yes".into(),label:"Yes".into()}],eligible:"members".into(),expires_at:None};
            // Shared shape contract: the same public validator is called by SQLite and PG.
            if !pharos_chat::human_requests::validation::valid_spec(&spec){return Err(())}
            let mut invalid_spec=spec.clone();invalid_spec.options.push(invalid_spec.options[0].clone());
            if pharos_chat::human_requests::validation::valid_spec(&invalid_spec) || !matches!(scoped.pg_human_create(&ch,&thread,"invalid-shape",&invalid_spec).await,Err(BusinessError::Invalid)){return Err(())}
            let (left,right)=tokio::join!(scoped.pg_human_create(&ch,&thread,"human-1",&spec),second_scope.pg_human_create(&ch,&thread,"human-1",&spec));
            let request=left.map_err(|_|())?;if right.map_err(|_|())?.id!=request.id{return Err(())}
            if request.source_kind!="thread"||request.source_id!=thread||scoped.pg_human_create(&ch,&thread,"human-1",&spec).await.map_err(|_|())?.id!=request.id{return Err(())}
            let mut changed=spec.clone();changed.question="Changed".into();if !matches!(scoped.pg_human_create(&ch,&thread,"human-1",&changed).await,Err(BusinessError::Conflict)){return Err(())}
            if scoped.pg_human_list(&ch,Some(&thread)).await.map_err(|_|())?.len()!=1{return Err(())}
            let answer=crate::human_requests::Answer{option_id:Some("yes".into()),text:None};
            let decision=scoped.pg_human_decide(&ch,&request.id,1,"decision-1",&answer).await.map_err(|_|())?;
            if scoped.pg_human_decide(&ch,&request.id,1,"decision-1",&answer).await.map_err(|_|())?.id!=decision.id{return Err(())}
            if !matches!(scoped.pg_human_decide(&ch,&request.id,1,"different",&answer).await,Err(BusinessError::Conflict)){return Err(())}
            let listed=scoped.pg_human_list(&ch,Some(&thread)).await.map_err(|_|())?;if listed.len()!=1||listed[0].state!="answered"||listed[0].revision!=2{return Err(())}
            let mut expired=spec.clone();expired.expires_at=Some(1);if !matches!(scoped.pg_human_create(&ch,&thread,"expired-key",&expired).await,Err(BusinessError::Invalid)){return Err(())}
            // Revoke the exact synthetic session after binding; the next effect must recheck it.
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"DELETE FROM pharos_identity.session WHERE id=$1",vec![session.clone().into()])).await.map_err(|_|())?;
            if scoped.pg_channel_send(&ch,"must not appear","revoked-key").await.is_ok(){return Err(())}
            Ok(())
        }.with_subscriber(token_guard.subscriber()).await;
        if !token_guard.safe_and_observed(){return Err(())}outcome
    }.with_subscriber(guard.subscriber()).await;
    if !guard.safe_and_observed(){return Err(())}result
}
