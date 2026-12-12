//! Explicit offline business-v8 to v9 migration. Never runs at startup.
use super::*;
use crate::{identity::PgIdentityStore,maintenance::ExclusiveMaintenanceLease};
use std::path::Path;

/// The operator must stop every writer, including writers on other hosts, before
/// acquiring the local maintenance lease. The transaction preserves all rows.
pub(in crate::business) async fn migrate_v8_to_v9(checked:&PgIdentityStore,migration_url:&str,root:&Path,lease:&ExclusiveMaintenanceLease)->Result<()> {
    if !lease.valid_for_root(root) {return Err(Error::Denied)}
    let id=crate::control::initializer::checked_identity(checked).await.map_err(|_|Error::Unavailable)?;
    let migration=crate::identity::control_connect(migration_url,false).await.map_err(|_|Error::Unavailable)?;
    let tx=tokio::time::timeout(std::time::Duration::from_secs(10),migration.begin()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
    let work:Result<()>=tokio::time::timeout(std::time::Duration::from_secs(45),async {
        let identity=tx.query_one_raw(stmt("SELECT (current_database()=$1 AND current_user=$2 AND session_user=$2 AND i.instance_nonce=$3 AND i.owner_role=$2 AND i.app_role=$4 AND i.format_version=2) AS ok FROM pharos_identity.pharos_identity_manifest i",vec![id.0.clone().into(),id.1.clone().into(),id.3.clone().into(),id.2.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !identity.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)? {return Err(Error::Denied)}
        let role=tx.query_one_raw(stmt("SELECT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls OR EXISTS(SELECT 1 FROM pg_catalog.pg_roles x WHERE x.rolname<>current_user AND x.rolname<>'pg_database_owner' AND pg_catalog.pg_has_role(current_user,x.oid,'MEMBER'))) AS bad FROM pg_catalog.pg_roles r WHERE r.rolname=current_user",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if role.try_get::<bool>("","bad").map_err(|_|Error::Unavailable)? {return Err(Error::Denied)}
        let locked=tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(1346914633,7) AS ok",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !locked.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)? {return Err(Error::Unavailable)}
        tx.execute_unprepared("SET LOCAL lock_timeout='2s'; LOCK TABLE pharos_business.manifest,pharos_business.tenant_lifecycle,pharos_business.channels,pharos_business.channel_members,pharos_business.threads,pharos_business.tasks,pharos_business.messages,pharos_business.receipts,pharos_business.outbox,pharos_business.worker_grants,pharos_business.worker_attempts,pharos_business.worker_reviews IN ACCESS EXCLUSIVE MODE NOWAIT").await.map_err(|_|Error::Unavailable)?;
        crate::business::catalog::validate_v8(&tx,&id.1,&id.2).await?;
        let manifest=tx.query_one_raw(stmt("SELECT (count(*)=1 AND bool_and(format_version=8 AND identity_nonce=$1::text::uuid AND identity_database=$2 AND owner_role=$3 AND app_role=$4)) AS ok FROM pharos_business.manifest",vec![id.3.clone().into(),id.0.clone().into(),id.1.clone().into(),id.2.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        if !manifest.try_get::<bool>("","ok").map_err(|_|Error::Unavailable)? {return Err(Error::Denied)}
        tx.execute_unprepared("ALTER TABLE pharos_business.threads ADD COLUMN root_message_id text COLLATE \"C\"; ALTER TABLE pharos_business.threads ADD CONSTRAINT threads_root_message_fk FOREIGN KEY (tenant_id,channel_id,root_message_id) REFERENCES pharos_business.messages(tenant_id,channel_id,message_id); ALTER TABLE pharos_business.threads ADD CONSTRAINT threads_root_message_unique UNIQUE (tenant_id,channel_id,root_message_id); ALTER TABLE pharos_business.manifest DROP CONSTRAINT manifest_format_version_check; UPDATE pharos_business.manifest SET format_version=10; ALTER TABLE pharos_business.manifest ADD CONSTRAINT manifest_format_version_check CHECK(format_version=10); ALTER TABLE pharos_business.messages ADD COLUMN client_kind text, ADD COLUMN client_instance text, ADD COLUMN node_id text, ADD CONSTRAINT messages_origin_check CHECK ((client_kind IS NULL OR client_kind IN ('web','desktop','ios','android','node','unknown')) AND (client_instance IS NULL OR char_length(client_instance) BETWEEN 1 AND 128) AND (node_id IS NULL OR char_length(node_id) BETWEEN 1 AND 256))").await.map_err(|_|Error::Unavailable)?;
        crate::business::catalog::validate(&tx,&id.1,&id.2).await?;
        Ok(())
    }).await.unwrap_or(Err(Error::Unavailable));
    match work {
        Ok(())=>tokio::time::timeout(std::time::Duration::from_secs(15),tx.commit()).await.map_err(|_|Error::UnknownCommit)?.map_err(|_|Error::UnknownCommit),
        Err(e)=>{tokio::time::timeout(std::time::Duration::from_secs(5),tx.rollback()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;Err(e)}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::instrument::WithSubscriber;
    #[tokio::test]
    #[ignore="requires fresh owned PG18 database and private two-role config"]
    async fn offline_v8_upgrade_checks_catalog_and_preserves_rows() {
        let path=std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").unwrap();
        let config:serde_json::Value=serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let app=config["app_url"].as_str().unwrap();let migration=config["migration_url"].as_str().unwrap();
        let mut needles=vec![app.to_owned(),migration.to_owned()];
        for value in [app,migration] {if let Some(password)=url::Url::parse(value).unwrap().password(){needles.push(password.to_owned());}}
        let guard=crate::identity::PgSecretGuard::new(needles);
        let stage=std::cell::Cell::new("identity");
        let result:std::result::Result<(),()>=async {
            let identity=PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
            stage.set("control");
            crate::control::PgControlStore::initialize(migration,&identity).await.map_err(|_|())?;
            stage.set("identity binding");
            let id=crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?;
            let owner=crate::identity::control_connect(migration,false).await.map_err(|_|())?;
            let tx=owner.begin().await.map_err(|_|())?;
            stage.set("v8 ddl");
            tx.execute_unprepared(include_str!("schema_v8.sql")).await.map_err(|_|())?;
            tx.execute_raw(stmt("INSERT INTO pharos_business.manifest(format_version,identity_nonce,identity_database,owner_role,app_role) VALUES(8,$1::text::uuid,$2,$3,$4)",vec![id.3.clone().into(),id.0.clone().into(),id.1.clone().into(),id.2.clone().into()])).await.map_err(|_|())?;
            stage.set("v8 grants");
            let role=format!("\"{}\"",id.2.replace('"',"\"\""));
            for grant in ["USAGE ON SCHEMA pharos_business","SELECT ON pharos_business.manifest","SELECT, INSERT ON pharos_business.tenant_lifecycle","UPDATE (lock_marker) ON pharos_business.tenant_lifecycle","SELECT, INSERT ON pharos_business.channels, pharos_business.channel_members, pharos_business.threads, pharos_business.tasks, pharos_business.messages, pharos_business.receipts, pharos_business.outbox","UPDATE (next_event) ON pharos_business.channels","UPDATE (lock_marker,active,role) ON pharos_business.channel_members","UPDATE (lock_marker) ON pharos_business.threads","UPDATE (lock_marker) ON pharos_business.messages","SELECT, INSERT ON pharos_business.worker_grants, pharos_business.worker_attempts, pharos_business.worker_reviews","UPDATE (lock_marker,session_ref,project_ref,expires_at,revision,enabled) ON pharos_business.worker_grants","UPDATE (state,lease_epoch,lease_expires,result) ON pharos_business.worker_attempts","UPDATE (state,revision,result) ON pharos_business.tasks"] {tx.execute_unprepared(&format!("GRANT {grant} TO {role}")).await.map_err(|_|())?;}
            tx.execute_raw(stmt("INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES('fixture','org',$1,'ready')",vec![id.3.clone().into()])).await.map_err(|_|())?;
            tx.execute_unprepared("INSERT INTO pharos_business.channels(tenant_id,channel_id,title) VALUES('fixture','channel','before'); INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,body,author_principal,author_membership,author_kind,author_actor_id,commit_cursor) VALUES('fixture','channel','message','preserved','principal','member','human','principal',1)").await.map_err(|_|())?;
            stage.set("v8 catalog");
            crate::business::catalog::validate_v8(&tx,&id.1,&id.2).await.map_err(|_|())?;tx.commit().await.map_err(|_|())?;
            if std::env::var_os("PHAROS_TEST_PREPARE_ONLY").as_deref()==Some(std::ffi::OsStr::new("1")) {return Ok(())}
            stage.set("maintenance lease");
            let root=tempfile::tempdir().map_err(|_|())?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).map_err(|_|())?;
            let lease=ExclusiveMaintenanceLease::acquire(root.path()).map_err(|_|())?;
            stage.set("drift refusal");
            owner.execute_unprepared("ALTER TABLE pharos_business.channels ADD CONSTRAINT fixture_migration_drift CHECK(length(title)>0)").await.map_err(|_|())?;
            if migrate_v8_to_v9(&identity,migration,root.path(),&lease).await.is_ok(){return Err(())}
            let row=owner.query_one_raw(stmt("SELECT format_version FROM pharos_business.manifest",vec![])).await.map_err(|_|())?.ok_or(())?;
            if row.try_get::<i32>("","format_version").map_err(|_|())?!=8{return Err(())}
            owner.execute_unprepared("ALTER TABLE pharos_business.channels DROP CONSTRAINT fixture_migration_drift").await.map_err(|_|())?;
            stage.set("upgrade");
            migrate_v8_to_v9(&identity,migration,root.path(),&lease).await.map_err(|_|())?;
            stage.set("verification");
            let row=owner.query_one_raw(stmt("SELECT (SELECT format_version FROM pharos_business.manifest) AS version,(SELECT body FROM pharos_business.messages WHERE message_id='message') AS body",vec![])).await.map_err(|_|())?.ok_or(())?;
            if row.try_get::<i32>("","version").map_err(|_|())?!=9 || row.try_get::<String>("","body").map_err(|_|())? != "preserved" {return Err(())}
            if migrate_v8_to_v9(&identity,migration,root.path(),&lease).await.is_ok(){return Err(())}
            Ok(())
        }.with_subscriber(guard.subscriber()).await;
        assert!(guard.safe_and_observed() && result.is_ok(),"isolated migration fixture failed at {}; details suppressed",stage.get());
    }
}
