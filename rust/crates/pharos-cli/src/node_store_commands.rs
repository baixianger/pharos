//! Explicit offline Node Lifecycle store migration.
use std::path::Path;
use std::process::ExitCode;

pub(crate) fn run(args: Vec<String>) -> ExitCode {
    if args.first().is_some_and(|s|s=="prepare-upgrade") {
        return prepare_upgrade(&args[1..]);
    }
    let result = (|| -> Result<(), String> {
        let mut it = args.iter();
        let kind = it
            .next()
            .map(String::as_str)
            .ok_or("migration kind required")?;
        if !matches!(
            kind,
            "migrate-lifecycle" | "migrate-lifecycle-v2" | "migrate-lifecycle-v3" | "migrate-lifecycle-v4" | "migrate-approvals" | "migrate-questions"
        ) {
            return Err("usage: pharos node-store migrate-lifecycle|migrate-lifecycle-v2|migrate-lifecycle-v3|migrate-lifecycle-v4|migrate-approvals|migrate-questions --db ABSOLUTE --backup NEW_ABSOLUTE --confirm-stopped".into());
        }
        let (mut db, mut backup, mut stopped) = (None, None, false);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--db" if db.is_none() => db = it.next(),
                "--backup" if backup.is_none() => backup = it.next(),
                "--confirm-stopped" if !stopped => stopped = true,
                _ => return Err("invalid migration arguments".into()),
            }
        }
        if !stopped {
            return Err("stop the old Node with its service manager and verify no old process has the database open, then pass --confirm-stopped; old binaries do not honor the new lease".into());
        }
        let db = Path::new(db.ok_or("database path required")?);
        let backup = Path::new(backup.ok_or("new backup path required")?);
        match kind {
            "migrate-lifecycle" => pharos_daemon::migrate_node_lifecycle_v1(db, backup),
            "migrate-lifecycle-v2" => pharos_daemon::migrate_node_lifecycle_v2(db, backup),
            "migrate-lifecycle-v3" => pharos_daemon::migrate_node_lifecycle_v3(db, backup),
            "migrate-lifecycle-v4" => pharos_daemon::migrate_node_lifecycle_v4(db, backup),
            "migrate-approvals" => pharos_daemon::migrate_approval_v1(db, backup),
            "migrate-questions" => pharos_daemon::migrate_question_v1(db, backup),
            _ => unreachable!(),
        }
    })();
    match result {
        Ok(()) => {
            println!("Migration completed; the source-version backup was preserved.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("node-store: {error}");
            ExitCode::FAILURE
        }
    }
}

fn prepare_upgrade(args: &[String]) -> ExitCode {
    let result=(|| -> Result<serde_json::Value,()> {
        let mut it=args.iter(); let (mut db,mut backup,mut stopped)=(None,None,false);
        while let Some(arg)=it.next() { match arg.as_str() {
            "--db" if db.is_none()=>db=it.next(), "--backup" if backup.is_none()=>backup=it.next(),
            "--confirm-stopped" if !stopped=>stopped=true, _=>return Err(()),
        }}
        if !stopped { return Err(()); }
        let db=Path::new(db.ok_or(())?); let backup=Path::new(backup.ok_or(())?);
        let status=pharos_daemon::prepare_node_lifecycle_upgrade(db,backup).map_err(|_|())?;
        Ok(serde_json::json!({"version":5,"migrated":status=="migrated","backup":if status=="migrated" {Some(backup.to_string_lossy().to_string())}else{None},"status":status}))
    })();
    match result {
        Ok(value)=>{println!("{value}");ExitCode::SUCCESS},
        Err(())=>{println!("{}",serde_json::json!({"status":"error","version":null,"migrated":false,"backup":null}));ExitCode::FAILURE},
    }
}
