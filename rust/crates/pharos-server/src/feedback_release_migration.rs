//! Explicit offline migration of the feedback namespace. Never runs on open.
use crate::{Error, Result, TenantRuntime, maintenance::ExclusiveMaintenanceLease};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const LEGACY_SCHEMA: &str = "CREATE TABLE fb_meta(version INTEGER NOT NULL, scan_cursor INTEGER NOT NULL, return_cursor INTEGER NOT NULL, ack_cursor INTEGER NOT NULL);\
 CREATE TABLE fb_submission(receipt TEXT PRIMARY KEY, channel TEXT NOT NULL, actor_kind TEXT NOT NULL, actor_id TEXT NOT NULL, owner TEXT NOT NULL, membership TEXT NOT NULL, request_key TEXT NOT NULL, payload_hash BLOB NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, source_thread TEXT, review_thread TEXT, return_to_thread INTEGER NOT NULL, repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL, repo_id INTEGER NOT NULL, config_revision TEXT NOT NULL, review_required INTEGER NOT NULL, state TEXT NOT NULL, issue_number INTEGER, issue_url TEXT, issue_node_id TEXT, approval_state TEXT NOT NULL DEFAULT 'none', UNIQUE(channel,actor_kind,actor_id,membership,request_key));\
 CREATE TABLE fb_classification(receipt TEXT PRIMARY KEY REFERENCES fb_submission(receipt), security_class TEXT NOT NULL); CREATE TABLE fb_review_views(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), request_id TEXT NOT NULL, principal TEXT NOT NULL, membership TEXT NOT NULL, payload_hash BLOB NOT NULL, PRIMARY KEY(receipt,request_id,principal,membership));\
 CREATE TABLE fb_verified_event(repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL, repo_id INTEGER NOT NULL, issue_number INTEGER NOT NULL, delivery TEXT NOT NULL, event_hash BLOB NOT NULL, kind TEXT NOT NULL, link_cursor TEXT NOT NULL DEFAULT '', link_state TEXT NOT NULL DEFAULT 'pending', PRIMARY KEY(repo_id,delivery), UNIQUE(repo_id,event_hash));\
 CREATE TABLE fb_event_action(repo_id INTEGER NOT NULL, delivery TEXT NOT NULL, action TEXT NOT NULL, PRIMARY KEY(repo_id,delivery), FOREIGN KEY(repo_id,delivery) REFERENCES fb_verified_event(repo_id,delivery)); CREATE TABLE fb_inbound(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), delivery TEXT NOT NULL, event_hash BLOB NOT NULL, kind TEXT NOT NULL, PRIMARY KEY(receipt,delivery));\
 CREATE TABLE fb_return(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), delivery TEXT NOT NULL, state TEXT NOT NULL, PRIMARY KEY(receipt,delivery));";
fn schema(db: &Connection) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='fb_' OR substr(tbl_name,1,3)='fb_' ORDER BY type,name")?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
/// Offline v2-to-v3 reservation schema upgrade. No HumanRequest decision is copied.
pub fn migrate_v2_offline(
    rt: &TenantRuntime,
    backup: &Path,
    lease: &ExclusiveMaintenanceLease,
) -> Result<()> {
    if !lease.valid_for(rt) || !backup.is_absolute() {
        return Err(Error::InvalidPath);
    }
    let parent = backup.parent().ok_or(Error::InvalidPath)?;
    crate::directory(parent)?;
    let mut db = rt.open_database()?;
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(LEGACY_SCHEMA)?;
    if schema(&db)? != schema(&expected)? {
        return Err(Error::UnsupportedDatabase);
    }
    let version: Option<i64> = db
        .query_row("SELECT version FROM fb_meta", [], |r| r.get(0))
        .optional()?;
    let integrity: String = db.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if version != Some(2) || integrity != "ok" {
        return Err(Error::UnsupportedDatabase);
    }
    let name = backup.to_str().ok_or(Error::InvalidPath)?;
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(backup)?;
    f.sync_all()?;
    db.execute("VACUUM INTO ?1", [name])?;
    File::open(backup)?.sync_all()?;
    File::open(parent)?.sync_all()?;
    let saved = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let check: String = saved.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if check != "ok" {
        return Err(Error::UnsupportedDatabase);
    }
    drop(saved);
    db.execute("ATTACH DATABASE ?1 AS saved", [name])?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !lease.valid_for(rt) {
        return Err(Error::Conflict);
    }
    let different:bool=tx.query_row("SELECT EXISTS(SELECT type,name,tbl_name,sql FROM main.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM saved.sqlite_master) OR EXISTS(SELECT type,name,tbl_name,sql FROM saved.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM main.sqlite_master)",[],|r|r.get(0))?;
    if different {
        return Err(Error::Conflict);
    }
    let tables = {
        let mut q=tx.prepare("SELECT name FROM main.sqlite_master WHERE type='table' AND (name NOT LIKE 'sqlite_%' OR name='sqlite_sequence')")?;
        let rows = q.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for table in tables {
        let name = format!("\"{}\"", table.replace('"', "\"\""));
        let sql = format!(
            "SELECT (SELECT count(*) FROM main.{name}) != (SELECT count(*) FROM saved.{name}) OR EXISTS(SELECT * FROM main.{name} EXCEPT SELECT * FROM saved.{name}) OR EXISTS(SELECT * FROM saved.{name} EXCEPT SELECT * FROM main.{name})"
        );
        if tx.query_row(&sql, [], |r| r.get::<_, bool>(0))? {
            return Err(Error::Conflict);
        }
    }
    // Ambiguous external effects and pending ACKs need separate operator
    // reconciliation before changing their hash-bound review identity.
    let unknown:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_submission s LEFT JOIN fb_classification f ON f.receipt=s.receipt WHERE f.receipt IS NULL OR f.security_class NOT IN ('public_feedback','private_security')) OR EXISTS(SELECT 1 FROM fb_classification f LEFT JOIN fb_submission s ON s.receipt=f.receipt WHERE s.receipt IS NULL)",[],|r|r.get(0))?;
    if unknown {
        return Err(Error::Conflict);
    }
    let unsafe_rows: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_submission WHERE state IN ('external_start','uncertain') OR approval_state='pending')", [], |r| r.get(0))?;
    if unsafe_rows {
        return Err(Error::Conflict);
    }
    tx.execute_batch("CREATE TABLE fb_security_attempt(attempt_id TEXT PRIMARY KEY, receipt TEXT NOT NULL REFERENCES fb_submission(receipt), channel TEXT NOT NULL, requester TEXT NOT NULL, membership TEXT NOT NULL, request_key TEXT NOT NULL, review_thread TEXT NOT NULL, previous_request TEXT, payload_hash BLOB NOT NULL, config_revision TEXT NOT NULL, human_request TEXT, active INTEGER NOT NULL, UNIQUE(receipt,requester,membership,request_key)); CREATE UNIQUE INDEX fb_security_active ON fb_security_attempt(receipt) WHERE active=1;")?;
    tx.execute("UPDATE fb_meta SET version=3 WHERE version=2", [])?;
    let check: String = tx.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    if check != "ok" || !lease.valid_for(rt) {
        return Err(Error::Conflict);
    }
    tx.commit()?;
    db.execute_batch("DETACH DATABASE saved")?;
    drop(db);
    crate::feedback::Ledger::open(rt)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn backup_and_restore_preserve_v2_before_attempt_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let rt = catalog
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let db = rt.open_database().unwrap();
        db.execute_batch(LEGACY_SCHEMA).unwrap();
        db.execute("INSERT INTO fb_meta VALUES(2,0,0,0)", [])
            .unwrap();
        drop(db);
        let lease = ExclusiveMaintenanceLease::acquire(dir.path()).unwrap();
        let backup = dir.path().join("v2.sqlite");
        migrate_v2_offline(&rt, &backup, &lease).unwrap();
        assert!(crate::feedback::Ledger::open(&rt).is_ok());
        let restored = dir.path().join("restore.sqlite");
        std::fs::copy(&backup, &restored).unwrap();
        let db = Connection::open_with_flags(restored, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
        let v: i64 = db
            .query_row("SELECT version FROM fb_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 2);
        assert!(migrate_v2_offline(&rt, &backup, &lease).is_err());
    }
}

#[cfg(test)]
mod unsafe_tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn refuses_missing_classification_and_ambiguous_effect() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let rt = catalog
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let db = rt.open_database().unwrap();
        db.execute_batch(LEGACY_SCHEMA).unwrap();
        db.execute("INSERT INTO fb_meta VALUES(2,0,0,0)", [])
            .unwrap();
        db.execute("INSERT INTO fb_submission(receipt,channel,actor_kind,actor_id,owner,membership,request_key,payload_hash,title,body,source_thread,review_thread,return_to_thread,repo_owner,repo_name,repo_id,config_revision,review_required,state) VALUES('r','c','user','u','u','m','k',zeroblob(32),'Title','Body',NULL,NULL,0,'pai','pharos',1,'v1',0,'accepted')",[]).unwrap();
        drop(db);
        let lease = ExclusiveMaintenanceLease::acquire(dir.path()).unwrap();
        assert!(migrate_v2_offline(&rt, &dir.path().join("missing.sqlite"), &lease).is_err());
        let db = rt.open_database().unwrap();
        db.execute(
            "INSERT INTO fb_classification VALUES('r','public_feedback')",
            [],
        )
        .unwrap();
        db.execute("UPDATE fb_submission SET state='uncertain'", [])
            .unwrap();
        drop(db);
        assert!(migrate_v2_offline(&rt, &dir.path().join("uncertain.sqlite"), &lease).is_err());
        let db = rt.open_database().unwrap();
        let version: i64 = db
            .query_row("SELECT version FROM fb_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);
    }
}
