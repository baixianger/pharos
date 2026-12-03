use pharos_server::{TenantCatalog, TenantId, maintenance::HostLease};
use rusqlite::Connection;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pharos-server-host"))
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn projects_and_node_migrations_require_exclusive_lease_and_preserve_restorable_backups() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().to_str().unwrap();
    let cat = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let tenant = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let db = tenant.open_database().unwrap();
    db.execute_batch("DROP TABLE project_create_receipts; DROP TABLE project_locations; DROP TABLE projects; PRAGMA user_version=1; CREATE TABLE previous_data(value TEXT); INSERT INTO previous_data VALUES ('preserved');").unwrap();
    drop(db);
    let node_path = dir.path().join("nodes.sqlite");
    let db = Connection::open(&node_path).unwrap();
    fs::set_permissions(&node_path, fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch("PRAGMA application_id=1346915908; PRAGMA user_version=1; CREATE TABLE challenges (id TEXT PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, origin TEXT NOT NULL, nonce TEXT NOT NULL, expires INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0); CREATE TABLE credentials (digest BLOB PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, node_id TEXT NOT NULL, local_id TEXT NOT NULL, public_key TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0, UNIQUE(tenant,principal,node_id)); INSERT INTO credentials VALUES (X'01','tenant-a','owner','node-a','local','key',0);").unwrap();
    drop(db);
    let pb = dir.path().join("projects-backup.sqlite");
    let nb = dir.path().join("nodes-backup.sqlite");
    let p = pb.to_str().unwrap();
    let n = nb.to_str().unwrap();
    assert!(
        !run(&["migrate-projects", root, "tenant-a", p])
            .status
            .success()
    );
    assert!(!run(&["migrate-node-store", root, n]).status.success());
    assert!(
        !run(&[
            "migrate-projects",
            root,
            "foreign",
            p,
            "--old-binaries-stopped"
        ])
        .status
        .success()
    );
    assert!(!pb.exists() && !nb.exists());
    let lock = HostLease::acquire(dir.path()).unwrap();
    assert!(
        !run(&[
            "migrate-projects",
            root,
            "tenant-a",
            p,
            "--old-binaries-stopped"
        ])
        .status
        .success()
    );
    assert!(
        !run(&["migrate-node-store", root, n, "--old-binaries-stopped"])
            .status
            .success()
    );
    assert!(!pb.exists() && !nb.exists());
    drop(lock);
    let out = run(&[
        "migrate-projects",
        root,
        "tenant-a",
        p,
        "--old-binaries-stopped",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = run(&["migrate-node-store", root, n, "--old-binaries-stopped"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(tenant.projects().is_ok());
    let backup = Connection::open(&pb).unwrap();
    assert_eq!(
        backup
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        backup
            .query_row("SELECT value FROM previous_data", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "preserved"
    );
    let restored = dir.path().join("restored-projects.sqlite");
    backup
        .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
        .unwrap();
    let check = Connection::open(restored).unwrap();
    assert_eq!(
        check
            .query_row("SELECT value FROM previous_data", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "preserved"
    );
    let backup = Connection::open(&nb).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT revoked FROM credentials", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let restored = dir.path().join("restored-nodes.sqlite");
    backup
        .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
        .unwrap();
    let check = Connection::open(restored).unwrap();
    assert_eq!(
        check
            .query_row("SELECT revoked FROM credentials", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let migrated = Connection::open(&node_path).unwrap();
    assert_eq!(
        migrated
            .query_row("SELECT revoked FROM credentials", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(
        !run(&[
            "migrate-projects",
            root,
            "tenant-a",
            p,
            "--old-binaries-stopped"
        ])
        .status
        .success()
    );
}

#[test]
fn collaboration_cli_migrates_v2b_to_v4_with_separate_backups() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().to_str().unwrap();
    let cat = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let tenant = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let path = dir
        .path()
        .join("catalog/tenants/tenant-a/collaboration.sqlite3");
    let db = Connection::open(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch(include_str!("fixtures/hosted-v2b.sql"))
        .unwrap();
    drop(db);
    let backup = dir.path().join("chat-backup.sqlite");
    let b = backup.to_str().unwrap();
    let lock = HostLease::acquire(dir.path()).unwrap();
    assert!(
        !run(&[
            "migrate-collaboration-v3",
            root,
            "tenant-a",
            b,
            "--old-binaries-stopped"
        ])
        .status
        .success()
    );
    assert!(!backup.exists());
    drop(lock);
    let out = run(&[
        "migrate-collaboration-v3",
        root,
        "tenant-a",
        b,
        "--old-binaries-stopped",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM guest_provenance WHERE origin='legacy_migration'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM hosted_roles WHERE member_key='actor'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT revision FROM hosted_tasks WHERE thread_id='thread'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        7
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM hosted_cancel_reports WHERE operation_id='operation'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "uncertain"
    );
    let saved = Connection::open(&backup).unwrap();
    assert_eq!(
        saved
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let restored = dir.path().join("restored-chat.sqlite");
    saved
        .execute("VACUUM INTO ?1", [restored.to_str().unwrap()])
        .unwrap();
    let restored = Connection::open(restored).unwrap();
    assert_eq!(
        restored
            .query_row(
                "SELECT count(*) FROM hosted_roles WHERE member_key='actor'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT revision FROM hosted_tasks WHERE thread_id='thread'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        7
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT status FROM hosted_cancel_reports WHERE operation_id='operation'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "uncertain"
    );

    assert_eq!(
        restored
            .query_row(
                "SELECT text FROM chat_messages WHERE id='message'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "History"
    );
    drop(db);
    let backup_v4 = dir.path().join("chat-v3-backup.sqlite");
    let b4 = backup_v4.to_str().unwrap();
    assert!(!run(&["migrate-collaboration", root, "tenant-a", b4, "--old-binaries-stopped"]).status.success());
    let lease = HostLease::acquire(dir.path()).unwrap();
    assert!(!run(&["migrate-collaboration-v4", root, "tenant-a", b4, "--old-binaries-stopped"]).status.success());
    assert!(!backup_v4.exists());
    drop(lease);
    let out = run(&["migrate-collaboration-v4", root, "tenant-a", b4, "--old-binaries-stopped"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(tenant.collaboration().is_ok());
    let saved_v3 = Connection::open(&backup_v4).unwrap();
    assert_eq!(saved_v3.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 3);
    let restored_v3 = dir.path().join("restored-v3.sqlite");
    saved_v3.execute("VACUUM INTO ?1", [restored_v3.to_str().unwrap()]).unwrap();
    assert_eq!(Connection::open(restored_v3).unwrap().pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 3);
    assert!(!run(&["migrate-collaboration-v4", root, "tenant-a", b4, "--old-binaries-stopped"]).status.success());
}

#[test]
fn native_human_v1_to_v2_is_explicit_fenced_and_restorable() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().to_str().unwrap();
    let cat = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let tenant = cat.bootstrap(&TenantId::parse("tenant-native").unwrap()).unwrap();
    drop(tenant.initialize_native_human_queue().unwrap());
    let backup = dir.path().join("native-v1-backup.sqlite");
    let b = backup.to_str().unwrap();
    assert!(!run(&["migrate-native-human-v2",root,"tenant-native",b]).status.success());
    let host = HostLease::acquire(dir.path()).unwrap();
    assert!(!run(&["migrate-native-human-v2",root,"tenant-native",b,"--old-binaries-stopped"]).status.success());
    assert!(!backup.exists());
    drop(host);
    assert!(run(&["migrate-native-human-v2",root,"tenant-native",b,"--old-binaries-stopped"]).status.success());
    tenant.native_human_queue_v2().unwrap();
    let saved=Connection::open(&backup).unwrap();
    assert_eq!(saved.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    let restored=dir.path().join("native-restored.sqlite");
    saved.execute("VACUUM INTO ?1",[restored.to_str().unwrap()]).unwrap();
    assert_eq!(Connection::open(restored).unwrap().pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    assert!(!run(&["migrate-native-human-v2",root,"tenant-native",b,"--old-binaries-stopped"]).status.success());
}

#[test]
fn native_human_seeded_v1_backup_restores_and_v2_preserves_durable_rows() {
    let dir=tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700)).unwrap();
    let root=dir.path().to_str().unwrap();
    let cat=TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let tenant=cat.bootstrap(&TenantId::parse("tenant-native").unwrap()).unwrap();
    drop(tenant.initialize_native_human_queue().unwrap());
    let path=dir.path().join("catalog/tenants/tenant-native/native-human-transit.sqlite3");
    let db=Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO hitl_grants VALUES('tenant-native','node','grant',1,'channel','session','owner','member',9999999999,1,1,1,1); INSERT INTO hitl_cards VALUES('tenant-native','node','grant',1,'channel','session','approval','card-a',1,'finger-a',10); INSERT INTO hitl_cards VALUES('tenant-native','node','grant',1,'channel','session','approval','card-b',1,'finger-b',10); INSERT INTO hitl_transit VALUES('tenant-native','channel','node','session','grant',1,'owner','member','approval','card-a',1,'finger-a','queued-op',9999999999,'{\"decision\":\"allowedOnce\"}','queued',0,0); INSERT INTO hitl_transit VALUES('tenant-native','channel','node','session','grant',1,'owner','member','approval','card-b',1,'finger-b','started-op',9999999999,NULL,'started',1,20);").unwrap();
    drop(db);
    let backup=dir.path().join("seeded-native-backup.sqlite");
    let result=run(&["migrate-native-human-v2",root,"tenant-native",backup.to_str().unwrap(),"--old-binaries-stopped"]);
    assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
    let queue=pharos_server::native_human_queue::Queue::open(&backup).unwrap(); drop(queue);
    let old=Connection::open(&backup).unwrap(); let migrated=Connection::open(&path).unwrap();
    for table in ["hitl_grants","hitl_cards","hitl_transit"] {
        migrated.execute("ATTACH DATABASE ?1 AS saved",[backup.to_str().unwrap()]).unwrap();
        let n:i64=migrated.query_row(&format!("SELECT (SELECT count(*) FROM main.{table}) + (SELECT count(*) FROM saved.{table})"),[],|r|r.get(0)).unwrap();
        assert!(n>0);
        let columns=match table {"hitl_grants"=>"tenant,node,grant_id,revision,channel,session_ref,owner,owner_membership,expires_at,enabled,can_read,can_answer,server_durable", "hitl_cards"=>"tenant,node,grant_id,grant_revision,channel,session_ref,kind,interaction,revision,fingerprint,observed_at", _=>"tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,expires_at,payload,state,epoch,lease_until"};
        let diff:i64=migrated.query_row(&format!("SELECT (SELECT count(*) FROM (SELECT {columns} FROM main.{table} EXCEPT SELECT {columns} FROM saved.{table})) + (SELECT count(*) FROM (SELECT {columns} FROM saved.{table} EXCEPT SELECT {columns} FROM main.{table}))"),[],|r|r.get(0)).unwrap();
        assert_eq!(diff,0); migrated.execute_batch("DETACH DATABASE saved").unwrap();
    }
    assert_eq!(old.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    assert!(migrated.execute("UPDATE hitl_transit SET transit_mode='ephemeral', payload='forbidden' WHERE operation='queued-op'",[]).is_err());
    tenant.native_human_queue_v2().unwrap();
}

// Reuse the captured v2b fixture; transform only the three documented v2
// additions, following guest_migration.rs's exact legacy template definitions.
fn collaboration_old_template(variant: u8) -> String {
    let sql = include_str!("fixtures/hosted-v2b.sql");
    assert!(variant == 1 || variant == 2);
    let mut output = String::new();
    for line in sql.lines() {
        if variant == 1 && (line.starts_with("CREATE TABLE hosted_cancel_reports ")
            || line.starts_with("CREATE TABLE human_requests ")
            || line.starts_with("CREATE TABLE human_decisions ")
            || line.starts_with("INSERT INTO hosted_cancel_reports ")) { continue; }
        let line = if variant == 1 && line == "PRAGMA user_version=2;" {
            "PRAGMA user_version=1;".to_owned()
        } else if variant == 2 && line.starts_with("CREATE TABLE hosted_cancel_reports ") {
            line.replace("'unsupported','uncertain','not_authorized'", "'unsupported','uncertain'")
        } else { line.to_owned() };
        output.push_str(&line); output.push('\n');
    }
    output
}

fn sql_identifier(name: &str) -> String { format!("\"{}\"", name.replace('"', "\"\"")) }

// Enumerate the old snapshot's own tables and old columns. This deliberately
// permits v4 to add columns/tables but checks every pre-existing value and row.
fn assert_collaboration_preserved(db: &Connection, backup: &std::path::Path, include_sequences: bool) {
    db.execute("ATTACH DATABASE ?1 AS prior", [backup.to_str().unwrap()]).unwrap();
    let tables: Vec<String> = {
        let mut q = db.prepare("SELECT name FROM prior.sqlite_schema WHERE type='table' AND (name NOT LIKE 'sqlite_%' OR name='sqlite_sequence') ORDER BY name").unwrap();
        let rows = q.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap(); rows
    };
    assert!(tables.iter().any(|t| t == "attachments"));
    assert!(tables.iter().any(|t| t == "hosted_message_authors"));
    for table in &tables {
        if table == "sqlite_sequence" && !include_sequences { continue; }
        let columns: Vec<String> = {
            let mut q = db.prepare("SELECT name FROM pragma_table_info(?1, 'prior') ORDER BY cid").unwrap();
            let rows = q.query_map([table], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap(); rows
        };
        assert!(!columns.is_empty(), "no columns for {table}");
        let cols = columns.iter().map(|x| sql_identifier(x)).collect::<Vec<_>>().join(",");
        let name = sql_identifier(table);
        let count_sql = format!("SELECT (SELECT count(*) FROM main.{name}) - (SELECT count(*) FROM prior.{name})");
        assert_eq!(db.query_row(&count_sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0, "row count changed in {table}");
        let sql = format!("SELECT (SELECT count(*) FROM (SELECT {cols},count(*) FROM main.{name} GROUP BY {cols} EXCEPT SELECT {cols},count(*) FROM prior.{name} GROUP BY {cols})) + (SELECT count(*) FROM (SELECT {cols},count(*) FROM prior.{name} GROUP BY {cols} EXCEPT SELECT {cols},count(*) FROM main.{name} GROUP BY {cols}))");
        assert_eq!(db.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0, "data changed in {table}");
    }
    db.execute_batch("DETACH DATABASE prior").unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
}

fn seed_legacy_rows(db: &Connection, variant: u8) {
    db.execute("INSERT INTO hosted_message_authors VALUES ('message','actor','opaque-session')", []).unwrap();
    db.execute("INSERT INTO attachments VALUES ('attachment','old.txt','text/plain',4,'synthetic/old.txt',1)", []).unwrap();
    if variant == 2 {
        db.execute("INSERT INTO human_requests VALUES('old','channel','thread','actor','hr-key','{}','product_feedback_evidence','thread','1','hash',2,'answered',1)", []).unwrap();
        db.execute("INSERT INTO human_decisions VALUES('old-decision','old',1,'actor','decision-key','{}','pending',1)", []).unwrap();
    }
}

fn collaboration_template_two_stage(variant: u8) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().to_str().unwrap();
    let cat = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
    let tenant = cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let path = dir.path().join("catalog/tenants/tenant-a/collaboration.sqlite3");
    let db = Connection::open(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch(&collaboration_old_template(variant)).unwrap();
    seed_legacy_rows(&db, variant);
    drop(db);
    let backup_old = dir.path().join("old.sqlite");
    let backup_v3 = dir.path().join("v3.sqlite");
    let result = run(&["migrate-collaboration-v3",root,"tenant-a",backup_old.to_str().unwrap(),"--old-binaries-stopped"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let old = Connection::open(&backup_old).unwrap();
    assert_eq!(old.pragma_query_value(None,"user_version",|r| r.get::<_,i64>(0)).unwrap(),i64::from(variant));
    assert_eq!(old.query_row("PRAGMA integrity_check",[],|r| r.get::<_,String>(0)).unwrap(),"ok");
    assert_eq!(old.query_row("SELECT text FROM chat_messages WHERE id='message'",[],|r| r.get::<_,String>(0)).unwrap(),"History");
    assert_eq!(old.query_row("SELECT revision FROM hosted_tasks WHERE thread_id='thread'",[],|r| r.get::<_,i64>(0)).unwrap(),7);
    assert_eq!(old.query_row("SELECT session_ref FROM hosted_message_authors WHERE message_id='message'",[],|r| r.get::<_,String>(0)).unwrap(),"opaque-session");
    if variant == 2 {
        assert_eq!(old.query_row("SELECT status FROM hosted_cancel_reports WHERE operation_id='operation'",[],|r| r.get::<_,String>(0)).unwrap(),"uncertain");
        assert_eq!(old.query_row("SELECT delivery FROM human_decisions WHERE id='old-decision'",[],|r| r.get::<_,String>(0)).unwrap(),"pending");
    }
    drop(old);
    let result = run(&["migrate-collaboration-v4",root,"tenant-a",backup_v3.to_str().unwrap(),"--old-binaries-stopped"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(tenant.collaboration().is_ok());
    let final_db = Connection::open(&path).unwrap();
    assert_eq!(final_db.pragma_query_value(None,"user_version",|r| r.get::<_,i64>(0)).unwrap(),4);
    assert_eq!(final_db.query_row("PRAGMA integrity_check",[],|r| r.get::<_,String>(0)).unwrap(),"ok");
    assert_eq!(final_db.query_row("SELECT text FROM chat_messages WHERE id='message'",[],|r| r.get::<_,String>(0)).unwrap(),"History");
    assert_eq!(final_db.query_row("SELECT revision FROM hosted_tasks WHERE thread_id='thread'",[],|r| r.get::<_,i64>(0)).unwrap(),7);
    if variant == 2 {
        assert_eq!(final_db.query_row("SELECT status FROM hosted_cancel_reports WHERE operation_id='operation'",[],|r| r.get::<_,String>(0)).unwrap(),"uncertain");
        assert_eq!(final_db.query_row("SELECT delivery FROM human_decisions WHERE id='old-decision'",[],|r| r.get::<_,String>(0)).unwrap(),"pending");
        assert_eq!(final_db.query_row("SELECT count(*) FROM human_requests WHERE id='old' AND initiator_principal_id IS NULL AND initiator_membership_id IS NULL",[],|r| r.get::<_,i64>(0)).unwrap(),1);
    }
    assert_collaboration_preserved(&final_db, &backup_old, false);
    assert_collaboration_preserved(&final_db, &backup_v3, false);
    drop(final_db);
    let v3 = Connection::open(&backup_v3).unwrap();
    assert_eq!(v3.pragma_query_value(None,"user_version",|r| r.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(v3.query_row("SELECT text FROM chat_messages WHERE id='message'",[],|r| r.get::<_,String>(0)).unwrap(),"History");
    drop(v3);
    // Reopen each backup on a fresh synthetic tenant. The real CLI's strict
    // schema validator must accept that old snapshot with another new backup.
    for (snapshot, command) in [(&backup_old,"migrate-collaboration-v3"),(&backup_v3,"migrate-collaboration-v4")] {
        let restored = tempfile::tempdir().unwrap();
        fs::set_permissions(restored.path(),fs::Permissions::from_mode(0o700)).unwrap();
        let restored_cat = TenantCatalog::initialize(restored.path().join("catalog")).unwrap();
        restored_cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
        let restored_path = restored.path().join("catalog/tenants/tenant-a/collaboration.sqlite3");
        fs::copy(snapshot,&restored_path).unwrap();
        fs::set_permissions(&restored_path,fs::Permissions::from_mode(0o600)).unwrap();
        let again = restored.path().join("new-backup.sqlite");
        let out = run(&[command,restored.path().to_str().unwrap(),"tenant-a",again.to_str().unwrap(),"--old-binaries-stopped"]);
        assert!(out.status.success(), "restored {command}: {}", String::from_utf8_lossy(&out.stderr));
    }
    // Unknown variant must be refused before creating a backup or changing data.
    let unknown = tempfile::tempdir().unwrap();
    fs::set_permissions(unknown.path(),fs::Permissions::from_mode(0o700)).unwrap();
    let unknown_cat = TenantCatalog::initialize(unknown.path().join("catalog")).unwrap();
    unknown_cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let unknown_path = unknown.path().join("catalog/tenants/tenant-a/collaboration.sqlite3");
    let db = Connection::open(&unknown_path).unwrap();
    fs::set_permissions(&unknown_path,fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch(&collaboration_old_template(variant)).unwrap();
    seed_legacy_rows(&db, variant);
    db.execute_batch("ALTER TABLE hosted_tasks ADD COLUMN unexpected TEXT;").unwrap();
    let before_unknown = unknown.path().join("unknown-before.sqlite");
    db.execute("VACUUM INTO ?1", [before_unknown.to_str().unwrap()]).unwrap();
    drop(db);
    let rejected = unknown.path().join("should-not-exist.sqlite");
    assert!(!run(&["migrate-collaboration-v3",unknown.path().to_str().unwrap(),"tenant-a",rejected.to_str().unwrap(),"--old-binaries-stopped"]).status.success());
    assert!(!rejected.exists());
    let db = Connection::open(&unknown_path).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r| r.get::<_,i64>(0)).unwrap(),i64::from(variant));
    assert_eq!(db.query_row("SELECT text FROM chat_messages WHERE id='message'",[],|r| r.get::<_,String>(0)).unwrap(),"History");
    db.execute("ATTACH DATABASE ?1 AS prior", [before_unknown.to_str().unwrap()]).unwrap();
    let schema_diff: i64 = db.query_row("SELECT (SELECT count(*) FROM (SELECT type,name,tbl_name,sql FROM main.sqlite_schema EXCEPT SELECT type,name,tbl_name,sql FROM prior.sqlite_schema)) + (SELECT count(*) FROM (SELECT type,name,tbl_name,sql FROM prior.sqlite_schema EXCEPT SELECT type,name,tbl_name,sql FROM main.sqlite_schema))",[],|r|r.get(0)).unwrap();
    assert_eq!(schema_diff, 0, "unknown schema mutated");
    let prior_application: i64 = db.pragma_query_value(Some("prior"),"application_id",|r|r.get(0)).unwrap();
    let application: i64 = db.pragma_query_value(None,"application_id",|r|r.get(0)).unwrap();
    assert_eq!(application, prior_application);
    let prior_version: i64 = db.pragma_query_value(Some("prior"),"user_version",|r|r.get(0)).unwrap();
    assert_eq!(prior_version, i64::from(variant));
    db.execute_batch("DETACH DATABASE prior").unwrap();
    assert_collaboration_preserved(&db, &before_unknown, true);
}

#[test]
fn collaboration_cli_v1_two_stage_backup_and_unknown_rejection() { collaboration_template_two_stage(1); }
#[test]
fn collaboration_cli_v2a_two_stage_backup_and_unknown_rejection() { collaboration_template_two_stage(2); }

#[test]
fn unsupported_invitation_upgrade_never_opens_or_modifies_the_root() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let secret = dir.path().join("secret");
    let password = dir.path().join("password");
    fs::write(&secret, "synthetic-test-secret-at-least-32-bytes").unwrap();
    fs::write(&password, "SyntheticPassword123!").unwrap();
    for path in [&secret, &password] { fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap(); }
    let bootstrap = Command::new(env!("CARGO_BIN_EXE_pharos-server-host"))
        .env("PHAROS_PUBLIC_ORIGIN", "http://127.0.0.1:52256")
        .args(["bootstrap-local", root.to_str().unwrap(), secret.to_str().unwrap(), password.to_str().unwrap(), "upgrade@example.test", "Owner", "Test", "upgrade-test"])
        .output().unwrap();
    assert!(bootstrap.status.success(), "{}", String::from_utf8_lossy(&bootstrap.stderr));
    fn files(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut result = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { result.extend(files(&path)); } else { result.push((path.clone(), fs::read(&path).unwrap())); }
        }
        result.sort_by(|a,b| a.0.cmp(&b.0));
        result
    }
    let before = files(&root);
    assert!(!before.is_empty());
    let identity_backup = dir.path().join("identity-backup");
    let invitation_backup = dir.path().join("invitation-backup");
    let output = run(&["migrate-local-invitation-v3", root.to_str().unwrap(), identity_backup.to_str().unwrap(), invitation_backup.to_str().unwrap(), "--old-binaries-stopped"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot serve v3"));
    assert_eq!(files(&root), before);
    assert!(!identity_backup.exists() && !invitation_backup.exists());
}
