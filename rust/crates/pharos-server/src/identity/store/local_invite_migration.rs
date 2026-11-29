//! Offline Local identity v2 -> v3 invitation migration candidate.
//! This module is not wired into a CLI or normal open; it has not been tested.
use super::*;
use crate::maintenance::ExclusiveMaintenanceLease;
use rusqlite::TransactionBehavior;
use std::fs::{File,OpenOptions};

#[derive(Debug)]
pub enum MigrationError { Refused, UnknownRollback, UnknownCommit }

/// Restores to a new private file only; it never replaces the source or an
/// existing live database. The retained output must be reviewed and installed
/// by a separately authorized offline operator workflow.
#[allow(dead_code)]
pub enum BackupKind { IdentityV2, InvitationsV1 }
#[allow(dead_code)]
pub async fn restore_to_new(backup:&Path, output:&Path, kind:BackupKind)->Result<(),MigrationError> {
    if !backup.is_absolute() || !output.is_absolute() || backup==output {return Err(MigrationError::Refused);}
    let held=open_pinned(backup).map_err(|_|MigrationError::Refused)?;
    crate::check_sidecars(backup).map_err(|_|MigrationError::Refused)?;
    let mut db=Connection::open_with_flags(backup,OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_|MigrationError::Refused)?;
    match kind {
        BackupKind::IdentityV2=>{
            validate_file(backup).map_err(|_|MigrationError::Refused)?;
            let stored: String = db
                .query_row(
                    "SELECT schema_snapshot FROM pharos_identity_manifest WHERE format_version = 2 AND framework_revision = ?1 AND plugins = ?2",
                    params![REVISION, PLUGINS],
                    |r| r.get(0),
                )
                .map_err(|_| MigrationError::Refused)?;
            if snapshot_sync(&db).map_err(|_|MigrationError::Refused)? != stored {
                return Err(MigrationError::Refused);
            }
        }
        BackupKind::InvitationsV1=>{
            let app:i64=db.pragma_query_value(None,"application_id",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
            let version:i64=db.pragma_query_value(None,"user_version",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
            const DDL:&str="CREATE TABLE invitations (id TEXT PRIMARY KEY, token_digest BLOB NOT NULL UNIQUE, tenant TEXT NOT NULL, organization TEXT NOT NULL, email TEXT NOT NULL, role TEXT NOT NULL, framework_id TEXT NOT NULL, expires INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('pending','processing','accepted','revoked')))";
            let schema_ok:bool=db.query_row("SELECT count(*)=1 AND min(type)='table' AND min(name)='invitations' AND min(sql)=?1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[DDL],|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
            if app!=0x5048494e || version!=1 || !schema_ok {return Err(MigrationError::Refused);}
        }
    }
    let integrity:String=db.pragma_query_value(None,"integrity_check",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    if integrity!="ok" || check_pinned(backup,&held).is_err() {return Err(MigrationError::Refused);}
    let restored=snapshot_backup(&db,output)?;
    let output_name=output.to_str().ok_or(MigrationError::Refused)?;
    db.execute("ATTACH DATABASE ?1 AS restored",[output_name]).map_err(|_|MigrationError::Refused)?;
    let tx=db.transaction().map_err(|_|MigrationError::Refused)?;
    let check=(|| -> Result<(),MigrationError> {
        compare_database(&tx,"main","restored")?;
        for pragma in ["application_id","user_version"] {
            let left:i64=tx.pragma_query_value(Some("main"),pragma,|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
            let right:i64=tx.pragma_query_value(Some("restored"),pragma,|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
            if left!=right {return Err(MigrationError::Refused);}
        }
        let integrity:String=tx.pragma_query_value(Some("restored"),"integrity_check",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
        if integrity!="ok" || check_pinned(backup,&held).is_err() || check_pinned(output,&restored).is_err() {return Err(MigrationError::Refused);}
        Ok(())
    })();
    // This is a read-only verification transaction; a rollback failure still
    // leaves the new output unaccepted and retained for inspection.
    tx.rollback().map_err(|_|MigrationError::UnknownRollback)?;
    check
}

// Inputs are operator-selected new backup paths. Existing backups are never
// adopted. Old binaries which do not honor the lease must already be stopped.
pub async fn migrate(root:&Path, identity_backup:&Path, invitation_backup:&Path,
    lease:&ExclusiveMaintenanceLease) -> Result<(),MigrationError> {
    if !lease.valid_for_root(root) || !identity_backup.is_absolute() || !invitation_backup.is_absolute()
        || identity_backup==invitation_backup { return Err(MigrationError::Refused); }
    let identity=root.join("identity.sqlite"); let legacy=root.join("invitations.sqlite");
    let checked=IdentityStore::open(&identity).await.map_err(|_|MigrationError::Refused)?;
    drop(checked);
    let expected_v2=expected_snapshot().await.map_err(|_|MigrationError::Refused)?;
    let expected_v3=expected_v3().await?;
    super::super::invitations::InvitationStore::open(&legacy).map_err(|_|MigrationError::Refused)?;
    // SQLITE_OPEN_NOFOLLOW rejects non-realpath paths (macOS /var -> /private/var).
    let identity=std::fs::canonicalize(&identity).map_err(|_|MigrationError::Refused)?;
    let legacy=std::fs::canonicalize(&legacy).map_err(|_|MigrationError::Refused)?;
    let identity_pin=open_pinned(&identity).map_err(|_|MigrationError::Refused)?;
    let legacy_pin=open_pinned(&legacy).map_err(|_|MigrationError::Refused)?;
    let mut db=Connection::open_with_flags(&identity,OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|_|MigrationError::Refused)?;
    let old=Connection::open_with_flags(&legacy,OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|_|MigrationError::Refused)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(|_|MigrationError::Refused)?;
    old.busy_timeout(Duration::from_secs(5)).map_err(|_|MigrationError::Refused)?;
    let identity_backup_pin=snapshot_backup(&db,identity_backup)?;
    let invitation_backup_pin=snapshot_backup(&old,invitation_backup)?; drop(old);
    let identity_backup=std::fs::canonicalize(identity_backup).map_err(|_|MigrationError::Refused)?;
    let invitation_backup=std::fs::canonicalize(invitation_backup).map_err(|_|MigrationError::Refused)?;
    check_pinned(&identity,&identity_pin).map_err(|_|MigrationError::Refused)?;
    check_pinned(&legacy,&legacy_pin).map_err(|_|MigrationError::Refused)?;
    for (path,alias) in [(&identity_backup,"saved_identity"),(&legacy,"legacy"),(&invitation_backup,"saved_legacy")] {
        let path=path.to_str().ok_or(MigrationError::Refused)?;
        db.execute(&format!("ATTACH DATABASE ?1 AS {alias}"),[path]).map_err(|_|MigrationError::Refused)?;
    }
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|MigrationError::Refused)?;
    let work=(|| -> Result<(),MigrationError> {
    if !lease.valid_for_root(root) || check_pinned(&identity,&identity_pin).is_err() || check_pinned(&legacy,&legacy_pin).is_err()
        || tx.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).map_err(|_|MigrationError::Refused)? != 2 {
        return Err(MigrationError::Refused);
    }
    compare_database(&tx,"main","saved_identity")?;
    compare_database(&tx,"legacy","saved_legacy")?;
    for schema in ["saved_identity","saved_legacy"] {
        let integrity:String=tx.pragma_query_value(Some(schema),"integrity_check",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
        if integrity!="ok" {return Err(MigrationError::Refused);}
    }
    const LEGACY_DDL:&str="CREATE TABLE invitations (id TEXT PRIMARY KEY, token_digest BLOB NOT NULL UNIQUE, tenant TEXT NOT NULL, organization TEXT NOT NULL, email TEXT NOT NULL, role TEXT NOT NULL, framework_id TEXT NOT NULL, expires INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('pending','processing','accepted','revoked')))";
    let legacy_schema_ok:bool=tx.query_row("SELECT count(*)=1 AND min(type)='table' AND min(name)='invitations' AND min(sql)=?1 FROM legacy.sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[LEGACY_DDL],|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    let legacy_app:i64=tx.pragma_query_value(Some("legacy"),"application_id",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    let legacy_version:i64=tx.pragma_query_value(Some("legacy"),"user_version",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    if !legacy_schema_ok || legacy_app!=0x5048494e || legacy_version!=1 {return Err(MigrationError::Refused);}
    let manifest_ok:bool=tx.query_row("SELECT count(*)=1 AND min(format_version)=2 AND min(framework_revision)=?1 AND min(plugins)=?2 AND min(schema_snapshot)=?3 FROM pharos_identity_manifest",params![REVISION,PLUGINS,expected_v2],|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    if !manifest_ok || snapshot_sync(&tx).map_err(|_|MigrationError::Refused)? != expected_v2
        || check_pinned(&identity_backup,&identity_backup_pin).is_err()
        || check_pinned(&invitation_backup,&invitation_backup_pin).is_err() {
        return Err(MigrationError::Refused);
    }
    tx.execute_batch(include_str!("../local_atomic/receipt_schema.sql")).map_err(|_|MigrationError::Refused)?;
    tx.execute_batch(include_str!("../local_atomic/legacy_schema.sql")).map_err(|_|MigrationError::Refused)?;
    tx.execute_batch(include_str!("../local_atomic/member_unique.sql")).map_err(|_|MigrationError::Refused)?;
    tx.execute_batch("INSERT INTO main.pharos_legacy_invitations SELECT id,token_digest,tenant,organization,email,role,framework_id,expires,status FROM legacy.invitations")
        .map_err(|_|MigrationError::Refused)?;
    let changed:bool=tx.query_row("SELECT (SELECT count(*) FROM legacy.invitations)!=(SELECT count(*) FROM main.pharos_legacy_invitations) OR EXISTS(SELECT id,token_digest,tenant,organization,email,role,framework_id,expires,status FROM legacy.invitations EXCEPT SELECT id,token_digest,tenant,organization,email,role,framework_id,expires,status FROM main.pharos_legacy_invitations) OR EXISTS(SELECT id,token_digest,tenant,organization,email,role,framework_id,expires,status FROM main.pharos_legacy_invitations EXCEPT SELECT id,token_digest,tenant,organization,email,role,framework_id,expires,status FROM legacy.invitations)",[],|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    if changed { return Err(MigrationError::Refused); }
    let snapshot=snapshot_sync(&tx).map_err(|_|MigrationError::Refused)?;
    if snapshot!=expected_v3 { return Err(MigrationError::Refused); }
    let updated=tx.execute("UPDATE pharos_identity_manifest SET format_version=3,schema_snapshot=?1 WHERE format_version=2 AND framework_revision=?2 AND plugins=?3",params![snapshot,REVISION,PLUGINS]).map_err(|_|MigrationError::Refused)?;
    if updated!=1 || !lease.valid_for_root(root) { return Err(MigrationError::Refused); }
    tx.pragma_update(None,"user_version",3).map_err(|_|MigrationError::Refused)?;
    let integrity:String=tx.pragma_query_value(None,"integrity_check",|r|r.get(0)).map_err(|_|MigrationError::Refused)?;
    let fk_invalid=tx.prepare("PRAGMA main.foreign_key_check").map_err(|_|MigrationError::Refused)?
        .query([]).map_err(|_|MigrationError::Refused)?.next().map_err(|_|MigrationError::Refused)?.is_some();
    if integrity!="ok" || fk_invalid || !lease.valid_for_root(root)
        || check_pinned(&identity,&identity_pin).is_err() || check_pinned(&legacy,&legacy_pin).is_err()
        || check_pinned(&identity_backup,&identity_backup_pin).is_err()
        || check_pinned(&invitation_backup,&invitation_backup_pin).is_err() { return Err(MigrationError::Refused); }
    Ok(())
    })();
    if let Err(error)=work {
        tx.rollback().map_err(|_|MigrationError::UnknownRollback)?;
        return Err(error);
    }
    tx.commit().map_err(|_|MigrationError::UnknownCommit)?;
    Ok(())
}
pub(super) async fn expected_v3()->Result<String,MigrationError> {
    let db=Database::connect("sqlite::memory:").await.map_err(|_|MigrationError::Refused)?;
    schema::create_auth_tables(&db).await.map_err(|_|MigrationError::Refused)?;
    db.execute_unprepared("CREATE TABLE pharos_identity_manifest (format_version INTEGER NOT NULL, framework_revision TEXT NOT NULL, plugins TEXT NOT NULL, schema_snapshot TEXT NOT NULL)").await.map_err(|_|MigrationError::Refused)?;
    db.execute_unprepared(include_str!("../local_atomic/receipt_schema.sql")).await.map_err(|_|MigrationError::Refused)?;
    db.execute_unprepared(include_str!("../local_atomic/legacy_schema.sql")).await.map_err(|_|MigrationError::Refused)?;
    db.execute_unprepared(include_str!("../local_atomic/member_unique.sql")).await.map_err(|_|MigrationError::Refused)?;
    let result=snapshot_async(&db).await.map_err(|_|MigrationError::Refused)?;
    db.close().await.map_err(|_|MigrationError::Refused)?;
    Ok(result)
}
fn snapshot_backup(db:&Connection,path:&Path)->Result<File,MigrationError> {
    let parent=path.parent().ok_or(MigrationError::Refused)?;
    crate::directory(parent).map_err(|_|MigrationError::Refused)?;
    // Resolve through intermediate symlinks (macOS /var -> /private/var) before
    // O_NOFOLLOW create / VACUUM INTO so the final path is a realpath.
    let parent=std::fs::canonicalize(parent).map_err(|_|MigrationError::Refused)?;
    let name=path.file_name().ok_or(MigrationError::Refused)?;
    let path=parent.join(name);
    let file=OpenOptions::new().write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(&path).map_err(|_|MigrationError::Refused)?;
    file.sync_all().map_err(|_|MigrationError::Refused)?;
    let vacuum_name=path.to_str().ok_or(MigrationError::Refused)?;
    db.execute("VACUUM INTO ?1",[vacuum_name]).map_err(|_|MigrationError::Refused)?;
    check_pinned(&path,&file).map_err(|_|MigrationError::Refused)?;
    file.sync_all().map_err(|_|MigrationError::Refused)?;
    File::open(&parent).and_then(|d|d.sync_all()).map_err(|_|MigrationError::Refused)?;
    Ok(file)
}
fn compare_database(db:&Connection,left:&str,right:&str)->Result<(),MigrationError> {
    let schema=format!("SELECT EXISTS(SELECT type,name,tbl_name,sql FROM {left}.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM {right}.sqlite_master) OR EXISTS(SELECT type,name,tbl_name,sql FROM {right}.sqlite_master EXCEPT SELECT type,name,tbl_name,sql FROM {left}.sqlite_master)");
    if db.query_row(&schema,[],|r|r.get::<_,bool>(0)).map_err(|_|MigrationError::Refused)? {return Err(MigrationError::Refused);}
    let mut q=db.prepare(&format!("SELECT name FROM {left}.sqlite_master WHERE type='table'")).map_err(|_|MigrationError::Refused)?;
    let names=q.query_map([],|r|r.get::<_,String>(0)).map_err(|_|MigrationError::Refused)?.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|MigrationError::Refused)?;
    for name in names {
        let name=format!("\"{}\"",name.replace('"',"\"\""));
        if row_multiset(db,left,&name)? != row_multiset(db,right,&name)? {return Err(MigrationError::Refused);}
    }
    Ok(())
}

// Preserve duplicate multiplicities and SQLite storage classes. Bound memory:
// an oversized store is refused for an operator-assisted migration, never
// silently reduced to a set comparison.
struct SensitiveRows(std::collections::BTreeMap<Vec<u8>,u64>);
impl PartialEq for SensitiveRows {
    fn eq(&self, other:&Self)->bool {self.0==other.0}
}
impl std::fmt::Debug for SensitiveRows {
    fn fmt(&self, f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str("SensitiveRows([redacted])")}
}
impl Drop for SensitiveRows {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for (mut key,_) in std::mem::take(&mut self.0) {key.zeroize();}
    }
}
fn row_multiset(db:&Connection, schema:&str, quoted_table:&str)
    ->Result<SensitiveRows,MigrationError> {
    use rusqlite::types::ValueRef;
    use zeroize::{Zeroize,Zeroizing};
    let mut stmt=db.prepare(&format!("SELECT * FROM {schema}.{quoted_table}")).map_err(|_|MigrationError::Refused)?;
    let columns=stmt.column_count();
    let mut rows=stmt.query([]).map_err(|_|MigrationError::Refused)?;
    let mut counts=SensitiveRows(std::collections::BTreeMap::new());
    let mut total=0usize;let mut count=0usize;
    while let Some(row)=rows.next().map_err(|_|MigrationError::Refused)? {
        count=count.checked_add(1).ok_or(MigrationError::Refused)?;
        if count>1_000_000 {return Err(MigrationError::Refused);}
        let mut key=Zeroizing::new(Vec::new());
        for i in 0..columns {
            let value=row.get_ref(i).map_err(|_|MigrationError::Refused)?;
            match value {
                ValueRef::Null=>key.push(0),
                ValueRef::Integer(n)=>{key.push(1);key.extend_from_slice(&n.to_be_bytes());},
                ValueRef::Real(n)=>{key.push(2);key.extend_from_slice(&n.to_bits().to_be_bytes());},
                ValueRef::Text(v)|ValueRef::Blob(v)=>{
                    let tag=if matches!(value,ValueRef::Text(_)){3}else{4};
                    if v.len()>16*1024*1024 {return Err(MigrationError::Refused);}
                    key.push(tag);key.extend_from_slice(&(v.len() as u64).to_be_bytes());key.extend_from_slice(v);
                }
            }
            if key.len()>16*1024*1024 {return Err(MigrationError::Refused);}
        }
        total=total.checked_add(key.len()).ok_or(MigrationError::Refused)?;
        if total>128*1024*1024 {return Err(MigrationError::Refused);}
        if let Some(existing)=counts.0.get_mut(key.as_slice()) {
            *existing+=1;
            key.zeroize();
        } else {
            counts.0.insert(std::mem::take(&mut *key),1u64);
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use sha2::Digest;

    // Root's isolated driver supplies a private evidence parent. Retain each
    // generated synthetic fixture even on panic so independent inspection can
    // distinguish migration, backup and restore artifacts. No token is logged.
    fn fixture_root(prefix:&str)->(std::path::PathBuf,Option<tempfile::TempDir>) {
        if let Some(parent)=std::env::var_os("PHAROS_TEST_MIGRATION_EVIDENCE_PARENT") {
            let parent=std::path::PathBuf::from(parent);
            assert!(parent.is_absolute());
            crate::directory(&parent).unwrap();
            let dir=tempfile::Builder::new().prefix(prefix).tempdir_in(parent).unwrap();
            (dir.keep(),None)
        } else {
            let dir=tempfile::tempdir().unwrap();
            (dir.path().to_owned(),Some(dir))
        }
    }

    #[tokio::test]
    async fn v3_reference_schema_declares_member_uniqueness() {
        let snapshot=expected_v3().await.unwrap();
        assert!(snapshot.contains("CREATE UNIQUE INDEX member_organization_user_unique"));
        // The v2 reference stays unchanged so existing v2 databases still open.
        assert!(!expected_snapshot().await.unwrap().contains("member_organization_user_unique"));
    }

    #[test]
    fn comparison_distinguishes_duplicate_multiplicity_and_storage_type() {
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE a(v); CREATE TABLE b(v); INSERT INTO a VALUES ('A'),('A'),('B'); INSERT INTO b VALUES ('A'),('B'),('B');").unwrap();
        assert_ne!(row_multiset(&db,"main","\"a\"").unwrap(),row_multiset(&db,"main","\"b\"").unwrap());
        db.execute_batch("DELETE FROM b; INSERT INTO b VALUES ('B'),('A'),('A');").unwrap();
        assert_eq!(row_multiset(&db,"main","\"a\"").unwrap(),row_multiset(&db,"main","\"b\"").unwrap());
        db.execute_batch("DELETE FROM a; DELETE FROM b; INSERT INTO a VALUES (1); INSERT INTO b VALUES (1.0);").unwrap();
        assert_ne!(row_multiset(&db,"main","\"a\"").unwrap(),row_multiset(&db,"main","\"b\"").unwrap());
    }

    #[tokio::test]
    async fn pending_legacy_digest_survives_offline_migration_without_fabricated_receipt() {
        let (root,_retained)=fixture_root("local-invitation-");
        let dir=root.as_path();
        std::fs::set_permissions(dir,std::fs::Permissions::from_mode(0o700)).unwrap();
        let identity=IdentityStore::initialize(dir.join("identity.sqlite")).await.unwrap();
        drop(identity);
        let old=super::super::super::invitations::InvitationStore::initialize(dir.join("invitations.sqlite")).unwrap();
        let (invitation,token)=old.create("tenant-a","org-a","member@example.invalid","member","framework-a").unwrap();
        let digest=sha2::Sha256::digest(token.as_bytes()).to_vec();
        drop(old);
        let lease=ExclusiveMaintenanceLease::acquire(dir).unwrap();
        let backup1=dir.join("identity-v2-backup.sqlite");
        let backup2=dir.join("invitations-v1-backup.sqlite");
        migrate(dir,&backup1,&backup2,&lease).await.unwrap();
        let db=Connection::open_with_flags(dir.join("identity.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let row:(Vec<u8>,String)=db.query_row("SELECT token_digest,status FROM pharos_legacy_invitations WHERE id=?1",[invitation.id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert!(row.0==digest);
        assert_eq!(row.1,"pending");
        assert_eq!(db.query_row("SELECT count(*) FROM pharos_invitation_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),3);
        assert!(backup1.is_file() && backup2.is_file());
        drop(db);
        let v3=Connection::open_with_flags(dir.join("identity.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let v3_snapshot=dir.join("identity-v3-before-drift.sqlite");
        drop(snapshot_backup(&v3,&v3_snapshot).unwrap());
        drop(v3);
        let restored_identity=dir.join("identity-v2-restored.sqlite");
        let restored_invitations=dir.join("invitations-v1-restored.sqlite");
        restore_to_new(&backup1,&restored_identity,BackupKind::IdentityV2).await.unwrap();
        restore_to_new(&backup2,&restored_invitations,BackupKind::InvitationsV1).await.unwrap();
        drop(IdentityStore::open(&restored_identity).await.unwrap());
        assert_eq!(super::super::super::invitations::InvitationStore::open(&restored_invitations).unwrap().lookup(&token).unwrap().status,"pending");
        assert!(restore_to_new(&backup1,&restored_identity,BackupKind::IdentityV2).await.is_err());
        validate_v3_file(&dir.join("identity.sqlite")).unwrap();
        drop(IdentityStore::open_v3_checked(&dir.join("identity.sqlite")).await.unwrap());
        assert!(IdentityStore::open(dir.join("identity.sqlite")).await.unwrap().invitation_v3());
        let checked=connect(&dir.join("identity.sqlite")).await.unwrap();
        validate_v3_connection(&checked).await.unwrap();
        checked.execute_unprepared("DROP TABLE pharos_invitation_receipts").await.unwrap();
        assert!(validate_v3_connection(&checked).await.is_err());
        checked.close().await.unwrap();
        // The strict runtime must reject the deliberately damaged v3 schema.
        assert!(IdentityStore::open(dir.join("identity.sqlite")).await.is_err());
    }

    #[tokio::test]
    async fn invalid_legacy_row_rolls_back_identity_and_keeps_both_backups() {
        let (root,_retained)=fixture_root("local-invitation-");
        let dir=root.as_path();
        std::fs::set_permissions(dir,std::fs::Permissions::from_mode(0o700)).unwrap();
        drop(IdentityStore::initialize(dir.join("identity.sqlite")).await.unwrap());
        let old=super::super::super::invitations::InvitationStore::initialize(dir.join("invitations.sqlite")).unwrap();
        let (invitation,_)=old.create("tenant-a","org-a","member@example.invalid","member","framework-a").unwrap();
        drop(old);
        let legacy=Connection::open(dir.join("invitations.sqlite")).unwrap();
        legacy.execute("UPDATE invitations SET role='unexpected' WHERE id=?1",[invitation.id]).unwrap();
        drop(legacy);
        let lease=ExclusiveMaintenanceLease::acquire(dir).unwrap();
        let backup1=dir.join("identity-v2-backup.sqlite");
        let backup2=dir.join("invitations-v1-backup.sqlite");
        assert!(matches!(migrate(dir,&backup1,&backup2,&lease).await,Err(MigrationError::Refused)));
        assert!(backup1.is_file() && backup2.is_file());
        let db=Connection::open_with_flags(dir.join("identity.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),2);
        assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN ('pharos_legacy_invitations','pharos_invitation_receipts')",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        drop(db);
        assert!(IdentityStore::open(dir.join("identity.sqlite")).await.is_ok());
    }
}
