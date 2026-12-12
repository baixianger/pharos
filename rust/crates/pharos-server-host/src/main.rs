//! Standalone Server entry point. Bootstrap never opens a network listener.
mod maintenance_commands;

use pharos_server::bootstrap::{BootstrapOwner, initialize_new};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

fn usage() -> ! {
    eprintln!(
        "usage: pharos-server-host serve|serve-local DATA_ROOT WEB_ROOT SECRET_FILE LOOPBACK_ADDR [WORKER_CONFIG_FILE]\n       pharos-server-host bootstrap|bootstrap-local NEW_ROOT SECRET_FILE PASSWORD_FILE EMAIL NAME ORG_NAME ORG_SLUG\n       pharos-server-host migrate-pg-identity-v2 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host migrate-pg-business-v9 DATA_ROOT PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host init-pg PRIVATE_CONFIG_FILE\n       pharos-server-host init-pg-component PRIVATE_CONFIG_FILE business|agents|superagent|human|model-keys|connections|webhooks|nodes|projects|directory|generic-human|generic-agent\n       pharos-server-host migrate-sqlite-identity PRIVATE_CONFIG_FILE SQLITE_IDENTITY --old-writers-stopped\n       pharos-server-host migrate-sqlite-tenant PRIVATE_CONFIG_FILE SQLITE_ROOT --old-writers-stopped\n       pharos-server-host migrate-sqlite-collaboration PRIVATE_CONFIG_FILE SQLITE_ROOT --old-writers-stopped\n       pharos-server-host migrate-superagent-v4 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host migrate-superagent-v5 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host migrate-superagent-v6 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host migrate-superagent-v7 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host maintain-origins PRIVATE_CONFIG_FILE --older-than-days N [--dry-run]\n       pharos-server-host migrate-model-keys-v2 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host migrate-webhooks-v2 PRIVATE_CONFIG_FILE --old-writers-stopped\n       pharos-server-host provision-sa-agent PRIVATE_CONFIG_FILE TENANT CHANNEL MODEL [--token-file PATH]\n       pharos-server-host bootstrap-pg|bootstrap-pg-local SECRET_FILE PASSWORD_FILE EMAIL NAME ORG_NAME ORG_SLUG PRIVATE_PG_CONFIG_FILE\n       pharos-server-host serve-pg|serve-pg-local WEB_ROOT SECRET_FILE LOOPBACK_ADDR PRIVATE_PG_CONFIG_FILE [WORKER_CONFIG_FILE]\n       pharos-server-host restore-local-invitation-backup identity-v2|invitations-v1 BACKUP NEW_OUTPUT\n       pharos-server-host migrate-node-store DATA_ROOT NEW_BACKUP_FILE --old-binaries-stopped\n       pharos-server-host migrate-projects|migrate-collaboration-v3|migrate-collaboration-v4|migrate-collaboration-v5 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped\n       pharos-server-host migrate-coordinator DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped\n       pharos-server-host migrate-feedback DATA_ROOT TENANT_ID NEW_BACKUP_FILE PRIVATE_CLASSIFICATIONS_JSON --old-binaries-stopped\n       pharos-server-host migrate-feedback-v2 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped\n       pharos-server-host migrate-native-human-v2 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped\n       pharos-server-host init-invitations DATA_ROOT\n       pharos-server-host init-collaboration|init-agent-registry|init-feedback DATA_ROOT TENANT_ID\n       pharos-server-host init-native-human|init-coordinator|init-directory|init-product-feedback DATA_ROOT TENANT_ID --old-binaries-stopped"
    );
    std::process::exit(2)
}
fn read_private(path: &Path, minimum: usize) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    if !path.is_absolute() {
        return Err("credential path must be absolute".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let m = file.metadata()?;
    if !m.file_type().is_file()
        || m.permissions().mode() & 0o077 != 0
        || m.uid() != unsafe { libc::geteuid() }
        || m.len() > 8192
    {
        return Err("credential must be an owned private regular file".into());
    }
    let mut secret = String::new();
    file.read_to_string(&mut secret)?;
    let secret = secret.trim_end_matches(['\r', '\n']);
    if secret.len() < minimum || secret.contains(['\r', '\n', '\0']) {
        return Err("invalid private credential file".into());
    }
    Ok(secret.to_owned())
}

fn create_token_file(path:&Path)->Result<std::fs::File,Box<dyn std::error::Error>>{
    use std::os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt};
    if !path.is_absolute(){return Err("token file path must be absolute".into())}
    let file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let m=file.metadata()?;
    if !m.file_type().is_file()||m.permissions().mode()&0o077!=0||m.uid()!=unsafe{libc::geteuid()}{
        return Err("token file must be a new owned private regular file".into())
    }
    Ok(file)
}

fn read_classifications(
    path: &Path,
) -> Result<std::collections::HashMap<String, String>, Box<dyn std::error::Error>> {
    use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    const LIMIT: u64 = 1024 * 1024;
    struct Unique(std::collections::HashMap<String, String>);
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct UniqueVisitor;
            impl<'de> Visitor<'de> for UniqueVisitor {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a classification object with unique receipt keys")
                }
                fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
                    let mut values = std::collections::HashMap::new();
                    while let Some((key, value)) = map.next_entry::<String, String>()? {
                        if values.insert(key, value).is_some() {
                            return Err(serde::de::Error::custom("duplicate receipt key"));
                        }
                    }
                    Ok(Unique(values))
                }
            }
            d.deserialize_map(UniqueVisitor)
        }
    }
    if !path.is_absolute() {
        return Err("classification path must be absolute".into());
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file()
        || metadata.permissions().mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err("classification file must be an owned private regular file".into());
    }
    if metadata.len() > LIMIT {
        return Err("classification file exceeds 1 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT as usize {
        return Err("classification file exceeds 1 MiB".into());
    }
    let parsed: Unique = serde_json::from_slice(&bytes)
        .map_err(|_| "invalid classification JSON or duplicate receipt")?;
    Ok(parsed.0)
}

fn argument(args: &mut impl Iterator<Item = std::ffi::OsString>) -> std::ffi::OsString {
    args.next().unwrap_or_else(|| usage())
}

fn spawn_sqlite_maintenance(root: &std::path::Path) {
    let mut roots = vec![root.to_path_buf()];
    if let Ok(extra) = std::env::var("PHAROS_SQLITE_MAINTENANCE_DIRS") {
        roots.extend(extra.split(':').filter(|v| !v.is_empty()).map(std::path::PathBuf::from));
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        loop {
            let roots = roots.clone();
            let _ = tokio::task::spawn_blocking(move || {
                for root in roots {
                    let _ = pharos_chat::sqlite_maintenance::maintain_tree(&root, &pharos_chat::sqlite_maintenance::Options::default());
                }
            }).await;
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
    });
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let command = argument(&mut args);
    let local = matches!(
        command.to_str(),
        Some("serve-local" | "bootstrap-local" | "serve-pg-local" | "bootstrap-pg-local")
    );
    let origin = if local {
        std::env::var("PHAROS_PUBLIC_ORIGIN")
            .map_err(|_| "local origin with explicit port required")?
    } else {
        std::env::var("PHAROS_PUBLIC_ORIGIN")
            .unwrap_or_else(|_| pharos_server_host::DEFAULT_PUBLIC_ORIGIN.into())
    };
    let host_config = if local {
        pharos_server_host::HostConfig::local_loopback(&origin)?
    } else {
        pharos_server_host::HostConfig::new(&origin)?
    };
    match command.to_str() {
        Some("migrate-local-invitation-v3") => {
            return Err("Local invitation v3 migration is unavailable: this shipping host cannot serve v3; no files were opened or changed".into());
        }
        Some("restore-local-invitation-backup") => {
            use pharos_server::identity::local_atomic::{restore_to_new,BackupKind};
            let kind=argument(&mut args).into_string().map_err(|_|"invalid backup kind")?;
            let backup=PathBuf::from(argument(&mut args));let output=PathBuf::from(argument(&mut args));
            if args.next().is_some() {usage();}
            let kind=match kind.as_str() {"identity-v2"=>BackupKind::IdentityV2,"invitations-v1"=>BackupKind::InvitationsV1,_=>usage()};
            restore_to_new(&backup,&output,kind).await.map_err(|_|"Backup restore was not verified; retain output for inspection")?;
            println!("Backup verified into a new file; no live database was replaced");
        }
        Some("migrate-pg-business-v9") => {
            let root=PathBuf::from(argument(&mut args)); let config=PathBuf::from(argument(&mut args));
            if argument(&mut args)!="--old-writers-stopped" || args.next().is_some() {usage()}
            let private=read_private(&config,2)?;
            let config:serde_json::Value=serde_json::from_str(&private).map_err(|_|"invalid private configuration")?;
            let app=config.get("app_url").and_then(|v|v.as_str()).ok_or("invalid private configuration")?;
            let migration=config.get("migration_url").and_then(|v|v.as_str()).ok_or("invalid private configuration")?;
            let lease=pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
            let checked=pharos_server::identity::PgIdentityStore::open(app).await.map_err(|_|"business migration identity validation failed")?;
            match pharos_server::business::migrate_business_v8_offline(&checked,migration,&root,&lease).await {
                Ok(())=>println!("Business v9 migration completed"),
                Err(pharos_server::business::BusinessError::UnknownCommit)=>return Err("Migration outcome unknown; inspect database catalog and version before retry".into()),
                Err(_)=>return Err("Business migration not confirmed; inspect database catalog and version before retry".into()),
            }
        }
        Some("init-pg") => {
            // Fresh-schema setup only. Every component's measured source gate and
            // exact catalog check still applies; an existing namespace is never adopted.
            let config = PathBuf::from(argument(&mut args));
            if args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::initialize(migration, app).await
                .map_err(|_| "identity initialization rejected; inspect the target before retrying")?;
            pharos_server::control::PgControlStore::initialize(migration, &identity).await
                .map_err(|_| "control initialization rejected; identity exists, inspect before retrying")?;
            for component in [
                pharos_server::business::MeasuredComponent::Business,
                pharos_server::business::MeasuredComponent::Agents,
                pharos_server::business::MeasuredComponent::SuperAgent,
                pharos_server::business::MeasuredComponent::Human,
                pharos_server::business::MeasuredComponent::ModelKeys,
                pharos_server::business::MeasuredComponent::Connections,
                pharos_server::business::MeasuredComponent::Webhooks,
            ] {
                pharos_server::business::initialize_measured_component(&identity, migration, component).await
                    .map_err(|_| "component initialization rejected; inspect the target before retrying")?;
            }
            pharos_server::business::initialize_generic_human(&identity, migration).await
                .map_err(|_| "generic human initialization rejected; inspect the target before retrying")?;
            pharos_server::business::initialize_generic_agent(&identity, migration).await
                .map_err(|_| "generic agent initialization rejected; inspect the target before retrying")?;
            pharos_server::nodes::PgNodeStore::initialize(migration, &identity).await
                .map_err(|_| "node store initialization rejected; inspect the target before retrying")?;
            pharos_server::control::PgControlStore::open(&identity).await.map_err(|_| "control unavailable")?;
            pharos_server::business::initialize_projects(&identity, migration).await
                .map_err(|_| "project store initialization rejected; inspect the target before retrying")?;
            pharos_server::business::initialize_directory(&identity, migration).await
                .map_err(|_| "directory store initialization rejected; inspect the target before retrying")?;
            // Reopen as the application role: proves ACLs and catalog binding, not
            // just the migration-role transaction that created them.
            let checked = pharos_server::identity::PgIdentityStore::open(app).await.map_err(|_| "identity reopen rejected")?;
            pharos_server::control::PgControlStore::open(&checked).await.map_err(|_| "control reopen rejected")?;
            pharos_server::business::BusinessLedger::open_postgres(&checked).await.map_err(|_| "business reopen rejected")?;
            println!("PostgreSQL identity, control, business, agents, Super Agent, human, model keys, nodes, generic human and generic agent stores initialized and reopened");
        }
        Some("init-pg-component") => {
            // Adds one missing measured component to an already initialized store.
            // The component initializer still refuses an existing namespace.
            let config = PathBuf::from(argument(&mut args));
            let component = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid component name")?;
            if args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable; run init-pg first")?;
            match component.as_str() {
                "business" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::Business).await.map_err(|_| "component initialization rejected")?,
                "agents" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::Agents).await.map_err(|_| "component initialization rejected")?,
                "superagent" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::SuperAgent).await.map_err(|_| "component initialization rejected")?,
                "human" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::Human).await.map_err(|_| "component initialization rejected")?,
                "model-keys" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::ModelKeys).await.map_err(|_| "component initialization rejected")?,
                "connections" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::Connections).await.map_err(|_| "component initialization rejected")?,
                "webhooks" => pharos_server::business::initialize_measured_component(&identity, migration, pharos_server::business::MeasuredComponent::Webhooks).await.map_err(|_| "component initialization rejected")?,
                "generic-human" => pharos_server::business::initialize_generic_human(&identity, migration).await.map_err(|_| "component initialization rejected")?,
                "generic-agent" => pharos_server::business::initialize_generic_agent(&identity, migration).await.map_err(|_| "component initialization rejected")?,
                "nodes" => pharos_server::nodes::PgNodeStore::initialize(migration, &identity).await.map_err(|_| "component initialization rejected")?,
                "projects" => pharos_server::business::initialize_projects(&identity, migration).await.map_err(|_| "component initialization rejected")?,
                "directory" => pharos_server::business::initialize_directory(&identity, migration).await.map_err(|_| "component initialization rejected")?,
                _ => usage(),
            }
            println!("PostgreSQL component {component} initialized");
        }
        Some("migrate-sqlite-identity") => {
            // Copies framework rows into an empty checked PostgreSQL identity store.
            // Sessions and pending device codes are not copied; the source is read only.
            let config = PathBuf::from(argument(&mut args));
            let source = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable; run init-pg first")?;
            let report = pharos_server::identity::migrate_sqlite_identity(&identity, &source).await
                .map_err(|e| { if std::env::var_os("PHAROS_MIGRATE_TRACE").is_some() { eprintln!("migrate error: {e:?}"); } "identity migration rejected; target must be empty and source v2" })?;
            println!("{}", serde_json::json!({
                "users":report.users,"accounts":report.accounts,
                "organizations":report.organizations,"members":report.members,
                "teams":report.teams,"teamMembers":report.team_members
            }));
        }
        Some("migrate-sqlite-tenant") => {
            // Reserves the organization's PG tenant and marks its lifecycle ready,
            // using the identity rows copied by migrate-sqlite-identity.
            let config = PathBuf::from(argument(&mut args));
            let source = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable; run init-pg first")?;
            let read = |db: &std::path::Path, sql: &str| -> Result<String, Box<dyn std::error::Error>> {
                let connection = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                Ok(connection.query_row(sql, [], |row| row.get::<_, String>(0))?)
            };
            let org = read(&source.join("mapping.sqlite"), "SELECT org_id FROM mappings WHERE state='ready' ORDER BY org_id LIMIT 1")?;
            let principal = read(&source.join("identity.sqlite"), "SELECT \"userId\" FROM member WHERE role IN ('owner','admin') ORDER BY id LIMIT 1")?;
            let control = pharos_server::control::PgControlStore::open(&identity).await
                .map_err(|_| "PostgreSQL control unavailable")?;
            let mapping = control.reserve_org(&principal, &org, "migrate-tenant-v1").await
                .map_err(|_| "tenant reservation rejected")?;
            pharos_server::business::provision_tenant_offline(&identity, &org, &mapping.tenant_id).await
                .map_err(|_| "tenant lifecycle provisioning rejected")?;
            let ready = pharos_server::business::ready_tenants(&identity, &principal).await
                .map_err(|_| "ready tenant read-back failed")?;
            if !ready.iter().any(|(o, t)| o == &org && t == mapping.tenant_id.as_str()) {
                return Err("tenant read-back mismatch".into());
            }
            println!("{}", serde_json::json!({"org":org,"tenant":mapping.tenant_id.as_str()}));
        }
        Some("migrate-sqlite-collaboration") => {
            // Copies channels, members, threads and messages into the reserved tenant.
            let config = PathBuf::from(argument(&mut args));
            let source = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable; run init-pg first")?;
            let read = |db: &std::path::Path, sql: &str| -> Result<String, Box<dyn std::error::Error>> {
                let connection = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                Ok(connection.query_row(sql, [], |row| row.get::<_, String>(0))?)
            };
            let org = read(&source.join("mapping.sqlite"), "SELECT org_id FROM mappings WHERE state='ready' ORDER BY org_id LIMIT 1")?;
            let principal = read(&source.join("identity.sqlite"), "SELECT \"userId\" FROM member WHERE role IN ('owner','admin') ORDER BY id LIMIT 1")?;
            let control = pharos_server::control::PgControlStore::open(&identity).await
                .map_err(|_| "PostgreSQL control unavailable")?;
            let mapping = control.reserve_org(&principal, &org, "migrate-tenant-v1").await
                .map_err(|_| "tenant reservation rejected")?;
            let report = pharos_server::business::migrate_collaboration_into_tenant(&identity, &mapping.tenant_id, &source).await
                .map_err(|_| "collaboration migration rejected; target tenant must be empty")?;
            println!("{}", serde_json::json!({
                "tenant":mapping.tenant_id.as_str(),"channels":report.channels,
                "members":report.members,"threads":report.threads,"messages":report.messages,"tasks":report.tasks
            }));
        }
        Some("migrate-webhooks-v2") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_webhooks_v1_offline(&identity, migration).await
                .map_err(|_| "webhooks v2 migration rejected; source must be v1 with every writer stopped")?;
            println!("Webhooks v2 migration completed");
        }
        Some("migrate-model-keys-v2") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_model_keys_v1_offline(&identity, migration).await
                .map_err(|_| "model-keys v2 migration rejected; source must be v1 with every writer stopped")?;
            println!("Model-keys v2 migration completed");
        }
        Some("maintain-origins") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--older-than-days" { usage(); }
            let days: i64 = argument(&mut args).into_string().ok().and_then(|v| v.parse().ok()).ok_or("invalid --older-than-days")?;
            let dry_run = args.next().as_deref() == Some(std::ffi::OsStr::new("--dry-run"));
            if !dry_run && args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            match pharos_server::business::maintain_client_origins(&identity, migration, days, dry_run).await {
                Ok((m, r, o)) => println!("origin maintenance: message={m} run={r} orphan={o}{}", if dry_run { " (dry run, rolled back)" } else { "" }),
                Err(_) => return Err("origin maintenance rejected".into()),
            }
        }
        Some("migrate-superagent-v7") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_superagent_v6_offline(&identity, migration).await
                .map_err(|_| "superagent v7 migration rejected; source must be v6 with every writer stopped")?;
            println!("Superagent v7 migration completed");
        }
        Some("migrate-superagent-v6") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_superagent_v5_offline(&identity, migration).await
                .map_err(|_| "superagent v6 migration rejected; source must be v5 with every writer stopped")?;
            println!("Superagent v6 migration completed");
        }
        Some("migrate-superagent-v5") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_superagent_v4_offline(&identity, migration).await
                .map_err(|_| "superagent v5 migration rejected; source must be v4 with every writer stopped")?;
            println!("Superagent v5 migration completed");
        }
        Some("migrate-superagent-v4") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let migration = config.get("migration_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            pharos_server::business::migrate_superagent_v3_offline(&identity, migration).await
                .map_err(|_| "superagent migration rejected; source must be v3 with every writer stopped")?;
            println!("Superagent v4 migration completed");
        }
        Some("provision-sa-agent") => {
            let config = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args).into_string().map_err(|_| "invalid tenant")?;
            let channel = argument(&mut args).into_string().map_err(|_| "invalid channel")?;
            let model = argument(&mut args).into_string().map_err(|_| "invalid model")?;
            let token_file = match args.next() {
                None => None,
                Some(flag) if flag == "--token-file" => {
                    let path = PathBuf::from(argument(&mut args));
                    if args.next().is_some() { usage(); }
                    Some(path)
                }
                Some(_) => usage(),
            };
            let private = read_private(&config, 2)?;
            let config: serde_json::Value = serde_json::from_str(&private).map_err(|_| "invalid private configuration")?;
            let app = config.get("app_url").and_then(|v| v.as_str()).ok_or("invalid private configuration")?;
            let identity = pharos_server::identity::PgIdentityStore::open(app).await
                .map_err(|_| "PostgreSQL identity unavailable")?;
            let tenant = pharos_server::TenantId::parse(&tenant).map_err(|_| "invalid tenant")?;
            let mut token_output = match token_file.as_ref() {
                Some(path) => Some(create_token_file(path)?),
                None => None,
            };
            let provisioned = pharos_server::business::provision_superagent_agent(&identity, &tenant, &channel, &model, 86400).await;
            let (agent, token) = match provisioned {
                Ok(value) => value,
                Err(_) => {
                    if let Some(path) = token_file.as_ref() { let _ = std::fs::remove_file(path); }
                    return Err("Super Agent provisioning rejected".into());
                }
            };
            if let Some(mut file) = token_output.take() {
                use std::io::Write;
                if file.write_all(token.as_bytes()).and_then(|_| file.sync_all()).is_err() {
                    drop(file);
                    if let Some(path) = token_file.as_ref() { let _ = std::fs::remove_file(path); }
                    return Err("Super Agent token file could not be written; revoke the agent before retrying".into());
                }
            }
            println!("{}", serde_json::json!({"agent":agent,"tokenPrefix":"pha1_","tokenLength":token.len(),"tokenFile":token_file.as_ref().map(|p| p.display().to_string())}));
        }
        Some("migrate-pg-identity-v2") => {
            let config = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-writers-stopped" || args.next().is_some() { usage(); }
            let mut interrupt=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
            let mut terminate=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let mut migration = pharos_server::identity::OfflineIdentityMigration::start(&config).await?;
            let cancellation=migration.cancellation_handle();
            let monitor=tokio::spawn(async move {
                tokio::select! { _=interrupt.recv()=>{}, _=terminate.recv()=>{} }
                cancellation.cancel();
                eprintln!("cancellation requested; holding resources until child exits");
            });
            let mut reported = false;
            loop {
                use pharos_server::identity::OfflineMigrationStatus as Status;
                match migration.poll().await {
                    Status::Running=>{},
                    Status::CleanupUnknown=>{if !reported {eprintln!("backup child cleanup pending; holding migration resources");reported=true;}},
                    Status::Completed | Status::Failed=>{
                        let result=migration.finalize().await;
                        monitor.abort(); let _=monitor.await;
                        return result.map_err(Into::into);
                    },
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
        Some("init-native-human" | "init-coordinator" | "init-directory") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            let _lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let runtime =
                pharos_server::TenantCatalog::open(root.join("catalog"))?.resolve(&tenant)?;
            match command.to_str() {
                Some("init-native-human") => {
                    runtime
                        .initialize_native_human_queue_v2()
                        .map_err(|_| "native human queue initialization failed")?;
                }
                Some("init-directory") => {
                    pharos_server::tenant_directory::Directory::initialize(&runtime)?;
                }
                Some("init-coordinator") => {
                    #[cfg(feature = "worker")]
                    {
                        pharos_server::superagent::Coordinator::initialize(&runtime)?;
                    }
                    #[cfg(not(feature = "worker"))]
                    {
                        return Err("worker feature not built".into());
                    }
                }
                _ => unreachable!(),
            }
            println!("Store initialized for {}", tenant.as_str());
        }
        Some("init-product-feedback") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            let _lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let runtime =
                pharos_server::TenantCatalog::open(root.join("catalog"))?.resolve(&tenant)?;
            pharos_server::product_feedback::initialize(&runtime)?;
            println!("Product feedback store initialized");
        }
        Some("init-agent-registry" | "init-feedback") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            if args.next().is_some() {
                usage();
            }
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
            let runtime = catalog.resolve(&tenant)?;
            match command.to_str() {
                Some("init-agent-registry") => {
                    pharos_server::agents::Registry::initialize(&runtime)?;
                }
                Some("init-feedback") => {
                    pharos_server::feedback::Ledger::initialize(&runtime)?;
                }
                _ => unreachable!(),
            }
            println!("Store initialized for {}", tenant.as_str());
        }
        Some("init-invitations") => {
            let root = PathBuf::from(argument(&mut args));
            if args.next().is_some() {
                usage();
            }
            pharos_server::bootstrap::open_ready(&root).await?;
            pharos_server::identity::invitations::InvitationStore::initialize(
                root.join("invitations.sqlite"),
            )
            .map_err(|_| "invitation store initialization failed")?;
            println!("Invitation store initialized");
        }
        Some("init-collaboration") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            if args.next().is_some() {
                usage();
            }
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
            let runtime = catalog.resolve(&tenant)?;
            runtime
                .initialize_collaboration()
                .map_err(|_| "collaboration store initialization failed")?;
            println!(
                "Collaboration store initialized for {tenant}",
                tenant = tenant.as_str()
            );
        }
        Some("migrate-feedback-v2") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let runtime =
                pharos_server::TenantCatalog::open(root.join("catalog"))?.resolve(&tenant)?;
            pharos_server::feedback_release_migration::migrate_v2_offline(
                &runtime, &backup, &lease,
            )?;
            println!("Feedback store migrated; backup retained");
        }
        Some("migrate-feedback") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            let decisions_file = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            let decisions = read_classifications(&decisions_file)?;
            let decisions = decisions
                .into_iter()
                .map(|(id, value)| {
                    let class = match value.as_str() {
                        "public_feedback" => pharos_server::feedback::SecurityClass::PublicFeedback,
                        "private_security" => {
                            pharos_server::feedback::SecurityClass::PrivateSecurity
                        }
                        _ => return Err("invalid feedback classification"),
                    };
                    Ok((id, class))
                })
                .collect::<Result<std::collections::HashMap<_, _>, &str>>()?;
            let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
            let tenant = pharos_server::TenantId::parse(&tenant)?;
            let runtime =
                pharos_server::TenantCatalog::open(root.join("catalog"))?.resolve(&tenant)?;
            pharos_server::feedback_migration::migrate_v1_offline(
                &runtime, &backup, &lease, &decisions,
            )?;
            println!("Feedback store migrated; backup retained");
        }
        Some("migrate-coordinator") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            let acknowledged = argument(&mut args);
            if acknowledged != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            #[cfg(feature = "worker")]
            {
                let lease = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root)?;
                let tenant = pharos_server::TenantId::parse(&tenant)?;
                let catalog = pharos_server::TenantCatalog::open(root.join("catalog"))?;
                let runtime = catalog.resolve(&tenant)?;
                pharos_server::superagent::migration::migrate_v2(&runtime, &backup, &lease)?;
                println!(
                    "Coordinator store migrated for {}; backup retained",
                    tenant.as_str()
                );
            }
            #[cfg(not(feature = "worker"))]
            {
                let _ = (root, tenant, backup);
                return Err("worker feature not built".into());
            }
        }
        Some("migrate-native-human-v2") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args).into_string().map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() { usage(); }
            maintenance_commands::migrate_native_human(&root, &tenant, &backup)?;
            println!("Native human store migrated; backup retained");
        }
        Some("migrate-node-store") => {
            let root = PathBuf::from(argument(&mut args));
            let backup = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            maintenance_commands::migrate_nodes(&root, &backup)?;
            println!("Node store upgraded; existing Node credentials require re-enrollment");
        }
        Some("migrate-collaboration") => return Err("choose migrate-collaboration-v3, migrate-collaboration-v4 or migrate-collaboration-v5; each requires a new backup".into()),
        Some("migrate-collaboration-v3" | "migrate-collaboration-v4" | "migrate-collaboration-v5") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            if command.to_str() == Some("migrate-collaboration-v3") {
                maintenance_commands::migrate_chat(&root, &tenant, &backup)?;
            } else if command.to_str() == Some("migrate-collaboration-v4") {
                maintenance_commands::migrate_chat_v4(&root, &tenant, &backup)?;
            } else {
                maintenance_commands::migrate_chat_v5(&root, &tenant, &backup)?;
            }
            println!("Collaboration store migrated; backup retained");
        }
        Some("migrate-projects") => {
            let root = PathBuf::from(argument(&mut args));
            let tenant = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid tenant")?;
            let backup = PathBuf::from(argument(&mut args));
            if argument(&mut args) != "--old-binaries-stopped" || args.next().is_some() {
                usage();
            }
            maintenance_commands::migrate_projects(&root, &tenant, &backup)?;
            println!("Project store migrated; backup retained");
        }
        Some("serve" | "serve-local") => {
            let root = PathBuf::from(argument(&mut args));
            spawn_sqlite_maintenance(&root);
            let web = PathBuf::from(argument(&mut args));
            let secret_file = PathBuf::from(argument(&mut args));
            let addr: SocketAddr = argument(&mut args).to_string_lossy().parse()?;
            let worker_file = args.next();
            if args.next().is_some()
                || !addr.ip().is_loopback()
                || addr.port() == 0
                || (local && !host_config.matches_local_listener(addr))
            {
                usage();
            }
            #[allow(unused_mut)]
            let mut selected_config = host_config.clone();
            if let Some(path) = std::env::var_os("PHAROS_HOST_POSTGRES_URL_FILE") {
                selected_config = selected_config.with_postgres_url(read_private(&PathBuf::from(path), 1)?);
            }
            selected_config.native_human_enabled =
                match std::env::var("PHAROS_NATIVE_HUMAN_ENABLED") {
                    Ok(value) if value == "true" => true,
                    Ok(value) if value == "false" => false,
                    Err(std::env::VarError::NotPresent) => false,
                    _ => return Err("PHAROS_NATIVE_HUMAN_ENABLED must be true or false".into()),
                };
            selected_config.native_human_ephemeral_enabled =
                match std::env::var("PHAROS_NATIVE_HUMAN_EPHEMERAL_ENABLED") {
                    Ok(value) if value == "true" => true,
                    Ok(value) if value == "false" => false,
                    Err(std::env::VarError::NotPresent) => false,
                    _ => return Err("PHAROS_NATIVE_HUMAN_EPHEMERAL_ENABLED must be true or false".into()),
                };
            if let Some(path) = worker_file {
                #[cfg(feature = "worker")]
                {
                    selected_config.worker = Some(pharos_server_host::worker::WorkerConfig::load(
                        &PathBuf::from(path),
                    )?);
                }
                #[cfg(not(feature = "worker"))]
                {
                    let _ = path;
                    return Err(
                        "worker configuration supplied but worker feature is disabled".into(),
                    );
                }
            }
            #[cfg(feature = "worker")]
            match selected_config.worker.as_ref() {
                None => eprintln!("worker disabled: configuration missing"),
                Some(c) if !c.enabled => eprintln!("worker disabled by configuration"),
                Some(_) => eprintln!("worker enabled; validating configuration"),
            }
            #[cfg(not(feature = "worker"))]
            eprintln!("worker disabled: feature not built");
            let secret = read_private(&secret_file, 32)?;
            let listener = tokio::net::TcpListener::bind(addr).await?;
            let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&selected_config);
            let app = pharos_server_host::router(root, web, secret, selected_config)
                .await
                .map_err(|_| "Server configuration or store could not be opened")?;
            pharos_server_host::host_lifecycle::serve_host(listener, app, lifecycle)
                .await.map_err(|error| -> Box<dyn std::error::Error> { error })?;
        }
        Some("serve-pg" | "serve-pg-local") => {
            let web = PathBuf::from(argument(&mut args));
            let secret_file = PathBuf::from(argument(&mut args));
            let addr: SocketAddr = argument(&mut args).to_string_lossy().parse()?;
            let config_file = PathBuf::from(argument(&mut args));
            let worker_file = args.next();
            if args.next().is_some()
                || !addr.ip().is_loopback()
                || addr.port() == 0
                || (local && !host_config.matches_local_listener(addr))
            {
                usage();
            }
            #[allow(unused_mut)]
            let mut selected_config = host_config.clone();
            if let Some(path) = worker_file {
                #[cfg(feature = "worker")]
                {
                    selected_config.worker = Some(pharos_server_host::worker::WorkerConfig::load(
                        &PathBuf::from(path),
                    )?);
                }
                #[cfg(not(feature = "worker"))]
                {
                    let _ = path;
                    return Err(
                        "worker configuration supplied but worker feature is disabled".into(),
                    );
                }
            }
            #[cfg(feature = "worker")]
            match selected_config.worker.as_ref() {
                None => eprintln!("superagent owner disabled: worker configuration missing"),
                Some(_) => eprintln!("superagent owner profiles enabled"),
            }
            let private = read_private(&config_file, 2)?;
            let pg: serde_json::Value = serde_json::from_str(&private)
                .map_err(|_| "invalid private configuration")?;
            let app_url = pg
                .get("app_url")
                .and_then(|v| v.as_str())
                .ok_or("invalid private configuration")?
                .to_owned();
            let secret = read_private(&secret_file, 32)?;
            let listener = tokio::net::TcpListener::bind(addr).await?;
            let lifecycle =
                pharos_server_host::host_lifecycle::HostLifecycle::from_config(&selected_config);
            let app = pharos_server_host::pg_host::router(secret, &selected_config, app_url, web)
                .await
                .map_err(|_| "PostgreSQL host stores or authority unavailable")?;
            pharos_server_host::host_lifecycle::serve_host(listener, app, lifecycle)
                .await.map_err(|error| -> Box<dyn std::error::Error> { error })?;
        }
        Some("bootstrap-pg" | "bootstrap-pg-local") => {
            let secret_file = PathBuf::from(argument(&mut args));
            let password_file = PathBuf::from(argument(&mut args));
            let email = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid email")?;
            let name = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid name")?;
            let org_name = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid organization name")?;
            let org_slug = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid organization slug")?;
            let config_file = PathBuf::from(argument(&mut args));
            if args.next().is_some() {
                usage();
            }
            let private = read_private(&config_file, 2)?;
            let pg: serde_json::Value = serde_json::from_str(&private)
                .map_err(|_| "invalid private configuration")?;
            let app_url = pg
                .get("app_url")
                .and_then(|v| v.as_str())
                .ok_or("invalid private configuration")?;
            let secret = read_private(&secret_file, 32)?;
            let password = read_private(&password_file, 8)?;
            let owner = BootstrapOwner {
                email: &email,
                name: &name,
                password: &password,
                organization_name: &org_name,
                organization_slug: &org_slug,
            };
            let identity = pharos_server::identity::PgIdentityStore::open(app_url)
                .await
                .map_err(|_| "PostgreSQL identity unavailable; run init-pg first")?;
            let status = pharos_server::bootstrap::initialize_pg_owner(
                &identity,
                pharos_server_host::auth_config(secret, &host_config),
                owner,
            )
            .await
            .map_err(|_| "PostgreSQL owner bootstrap failed; inspect stores before retrying")?;
            println!("{}", serde_json::to_string(&status)?);
        }
        Some("bootstrap" | "bootstrap-local") => {
            let root = PathBuf::from(argument(&mut args));
            let secret_file = PathBuf::from(argument(&mut args));
            let password_file = PathBuf::from(argument(&mut args));
            let email = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid email")?;
            let name = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid name")?;
            let org_name = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid organization name")?;
            let org_slug = argument(&mut args)
                .into_string()
                .map_err(|_| "invalid organization slug")?;
            if args.next().is_some() {
                usage();
            }
            let secret = read_private(&secret_file, 32)?;
            let password = read_private(&password_file, 8)?;
            let owner = BootstrapOwner {
                email: &email,
                name: &name,
                password: &password,
                organization_name: &org_name,
                organization_slug: &org_slug,
            };
            let status = initialize_new(
                &root,
                pharos_server_host::auth_config(secret, &host_config),
                owner,
            )
            .await?;
            println!("{}", serde_json::to_string(&status)?);
        }
        _ => usage(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{read_classifications, read_private};
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
    #[test]
    fn credential_file_rejects_public_mode_and_symlink() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("secret");
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        writeln!(f, "synthetic-test-secret-32-bytes-long").unwrap();
        assert!(read_private(&path, 32).is_ok());
        let link = root.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(read_private(&link, 32).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private(&path, 32).is_err());
    }
    #[test]
    fn classifications_accept_multiline_and_reject_ambiguous_or_unsafe_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("classifications.json");
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        write!(
            f,
            "{{\n  \"one\": \"public_feedback\",\n  \"two\": \"private_security\"\n}}\n"
        )
        .unwrap();
        assert_eq!(read_classifications(&path).unwrap().len(), 2);
        std::fs::write(
            &path,
            "{\"one\":\"public_feedback\",\"one\":\"private_security\"}",
        )
        .unwrap();
        assert!(read_classifications(&path).is_err());
        std::fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
        assert!(
            read_classifications(&path)
                .unwrap_err()
                .to_string()
                .contains("exceeds 1 MiB")
        );
        let link = root.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(read_classifications(&link).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_classifications(&path).is_err());
    }
}
