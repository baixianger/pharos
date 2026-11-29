//! Only for a fresh disposable PG18 database with separately provisioned roles.
use super::store::CheckedTenant;
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use std::{
    cell::Cell,
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
use tracing::instrument::WithSubscriber;

#[tokio::test]
#[ignore = "requires fresh disposable PG18 and a private two-role config"]
async fn fresh_v3_business_fixture() {
    let stage = Cell::new("private_config");
    let outcome:Result<(),()>=async {
        let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
        let mut file=std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
        let meta=file.metadata().map_err(|_|())?;
        if !path.is_absolute() || !meta.is_file() || meta.uid()!=unsafe{libc::geteuid()} || meta.permissions().mode()&0o777!=0o600 || meta.len()>65536 {return Err(())}
        let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
        if bytes.len()>65536 {return Err(())}
        let mut v:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
        let obj=v.as_object().ok_or(())?;
        if obj.len()!=2 || !["migration_url","app_url"].iter().all(|k|obj.contains_key(*k)) {return Err(())}
        let migration=v["migration_url"].as_str().ok_or(())?.to_owned();
        let app=v["app_url"].as_str().ok_or(())?.to_owned();
        let mut needles=Vec::new();
        for raw in [&migration,&app] {
            needles.push(raw.clone());
            let parsed=url::Url::parse(raw).map_err(|_|())?;
            let encoded=parsed.password().filter(|x|!x.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let query=format!("p={}",encoded.replace('+',"%2B"));
            needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(())?.1.into_owned());
        }
        let guard=crate::identity::PgSecretGuard::new(needles);
        let result:Result<(),()>=async {
            stage.set("identity_initialize");
            let identity=crate::identity::PgIdentityStore::initialize(&migration,&app).await.map_err(|_|())?;
            stage.set("control_initialize");
            let control=crate::control::PgControlStore::initialize(&migration,&identity).await.map_err(|_|())?;
            stage.set("business_initialize");
            CheckedTenant::initialize(&identity,&migration).await.map_err(|_|())?;
            stage.set("identity_rows");
            let db=identity.database(); let tx=db.begin().await.map_err(|_|())?;
            let work:Result<(),()>=async {
                tx.execute_unprepared("INSERT INTO pharos_identity.\"user\" (id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES ('fixture-user-a','Fixture A','fixture-a@fixture.invalid',false,now(),now()),('fixture-user-b','Fixture B','fixture-b@fixture.invalid',false,now(),now())").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_identity.organization (id,name,slug,\"createdAt\") VALUES ('fixture-org-a','Fixture A','fixture-org-a',now()),('fixture-org-b','Fixture B','fixture-org-b',now())").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ('fixture-member-a','fixture-org-a','fixture-user-a','owner',now()),('fixture-member-b','fixture-org-b','fixture-user-b','owner',now())").await.map_err(|_|())?;
                Ok(())
            }.await;
            if work.is_err(){tx.rollback().await.map_err(|_|())?;return Err(())} tx.commit().await.map_err(|_|())?;
            stage.set("reserve_mappings");
            let a=control.reserve_org("fixture-user-a","fixture-org-a","fixture-reserve-a").await.map_err(|_|())?;
            let b=control.reserve_org("fixture-user-b","fixture-org-b","fixture-reserve-b").await.map_err(|_|())?;
            if a.tenant_id==b.tenant_id {return Err(())}
            let nonce=db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT instance_nonce FROM pharos_identity.pharos_identity_manifest".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get::<String>("","instance_nonce").map_err(|_|())?;
            stage.set("fixture_only_ready");
            let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
            let tx=owner.begin().await.map_err(|_|())?;
            let work:Result<(),()>=async {
                for (tenant,org) in [(a.tenant_id.as_str(),"fixture-org-a"),(b.tenant_id.as_str(),"fixture-org-b")] {
                    tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,$2,$3,'ready')",[tenant.into(),org.into(),nonce.clone().into()])).await.map_err(|_|())?;
                } Ok(())
            }.await;
            if work.is_err(){tx.rollback().await.map_err(|_|())?;return Err(())} tx.commit().await.map_err(|_|())?;
            stage.set("verified_tenant_open");
            CheckedTenant::open(&identity,&a.tenant_id,"fixture-user-a").await.map_err(|_|())?;
            CheckedTenant::open(&identity,&b.tenant_id,"fixture-user-b").await.map_err(|_|())?;
            stage.set("private_output");
            let obj=v.as_object_mut().ok_or(())?;
            for (k,value) in [("principal_a","fixture-user-a"),("principal_b","fixture-user-b"),("membership_a","fixture-member-a"),("membership_b","fixture-member-b"),("organization_a","fixture-org-a"),("organization_b","fixture-org-b"),("tenant_a",a.tenant_id.as_str()),("tenant_b",b.tenant_id.as_str()),("identity_nonce",nonce.as_str())] {obj.insert(k.into(),serde_json::Value::String(value.into()));}
            let out=serde_json::to_vec(&v).map_err(|_|())?;
            file.seek(SeekFrom::Start(0)).map_err(|_|())?;file.set_len(0).map_err(|_|())?;file.write_all(&out).map_err(|_|())?;file.sync_all().map_err(|_|())?;
            Ok(())
        }.with_subscriber(guard.subscriber()).await;
        if !guard.safe_and_observed(){return Err(())} result
    }.await;
    assert!(
        outcome.is_ok(),
        "business fixture seed failed at {}; details suppressed",
        stage.get()
    );
}
