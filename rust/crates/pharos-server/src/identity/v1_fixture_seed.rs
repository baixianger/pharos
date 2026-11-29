//! Test-only initializer for an isolated, exact V1 identity source.
use super::postgres_store::{
    IdentityCatalogVersion, initialize_exact_v1_fixture, validate_app_version,
};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
use tracing::instrument::WithSubscriber;

#[tokio::test]
#[ignore = "requires fresh disposable PG18, fixture-only roles and private seed config"]
async fn initialize_exact_v1_seed_with_optional_duplicate() {
    let stage = std::cell::Cell::new("config");
    let result:Result<(),()>=async {
        let path=PathBuf::from(std::env::var_os("PHAROS_PG_V1_SEED_CONFIG").ok_or(())?);
        let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
        let meta=file.metadata().map_err(|_|())?;
        if !path.is_absolute() || !meta.is_file() || meta.uid()!=unsafe{libc::geteuid()} || meta.permissions().mode()&0o777!=0o600 || meta.len()>65536{return Err(())}
        let mut bytes=Vec::new();file.by_ref().take(65537).read_to_end(&mut bytes).map_err(|_|())?;
        if bytes.len()>65536{return Err(())}
        let value:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
        let map=value.as_object().ok_or(())?;
        if map.len()!=3 || !["migration_url","app_url","duplicate"].iter().all(|k|map.contains_key(*k)){return Err(())}
        let migration=value["migration_url"].as_str().ok_or(())?;
        let app=value["app_url"].as_str().ok_or(())?;
        let duplicate=value["duplicate"].as_bool().ok_or(())?;
        let mut needles=Vec::new();
        for raw in [migration,app] {
            needles.push(raw.to_owned());
            let parsed=url::Url::parse(raw).map_err(|_|())?;
            let encoded=parsed.password().filter(|x|!x.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let query=format!("p={}",encoded.replace('+',"%2B"));
            needles.push(url::form_urlencoded::parse(query.as_bytes()).next().ok_or(())?.1.into_owned());
        }
        let guard=crate::identity::PgSecretGuard::new(needles);
        let result:Result<(),()>=async {
            stage.set("initialize_v1");
            let db=initialize_exact_v1_fixture(migration,app).await.map_err(|_|())?;
            let nonce=validate_app_version(&db,IdentityCatalogVersion::V1).await.map_err(|_|())?;
            stage.set("seed_rows");
            let tx=db.begin().await.map_err(|_|())?;
            let work:Result<(),()>=async {
                tx.execute_unprepared("INSERT INTO pharos_identity.\"user\" (id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES ('fixture-user','Fixture',NULL,false,now(),now())").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_identity.organization (id,name,slug,\"createdAt\") VALUES ('fixture-org','Fixture','fixture-org',now())").await.map_err(|_|())?;
                tx.execute_unprepared("INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ('fixture-member-a','fixture-org','fixture-user','owner',now())").await.map_err(|_|())?;
                if duplicate {tx.execute_unprepared("INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ('fixture-member-b','fixture-org','fixture-user','member',now())").await.map_err(|_|())?;}
                Ok(())
            }.await;
            if work.is_err(){tx.rollback().await.map_err(|_|())?;return Err(())}
            tx.commit().await.map_err(|_|())?;
            stage.set("verify_v1");
            if validate_app_version(&db,IdentityCatalogVersion::V1).await.map_err(|_|())?!=nonce{return Err(())}
            let row=db.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT count(*)::bigint AS value FROM pharos_identity.member WHERE \"organizationId\"='fixture-org' AND \"userId\"='fixture-user'".to_owned())).await.map_err(|_|())?.ok_or(())?;
            if row.try_get::<i64>("","value").map_err(|_|())? != if duplicate {2}else{1}{return Err(())}
            Ok(())
        }.with_subscriber(guard.subscriber()).await;
        if !guard.safe_and_observed(){return Err(())}
        result
    }.await;
    assert!(
        result.is_ok(),
        "V1 fixture seed failed at {}; details suppressed",
        stage.get()
    );
}
