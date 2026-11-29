//! Unintegrated identity-local ledger for new atomic invitation receipts.
//! v3 schema/legacy migration and authenticated Host wiring remain closed.
use super::super::{IdentityStore, invitations::Invitation};
use crate::maintenance::HostLease;
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, TransactionOptions, SqliteTransactionMode, TransactionTrait};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Debug)]
pub enum LocalLedgerError { Denied, Conflict, Unavailable, Unknown }
#[derive(Clone)]
pub struct LocalAtomicLedger { db: DatabaseConnection, lease: Arc<HostLease> }
fn row(row: QueryResult) -> Result<Invitation,LocalLedgerError> {
    macro_rules! field { ($name:literal) => { row.try_get("",$name).map_err(|_|LocalLedgerError::Unavailable)? }; }
    let expires_ms:i64=field!("expires_ms");
    Ok(Invitation { id:field!("invitation_id"),tenant:field!("tenant"),organization:field!("organization"),
        email:field!("email"),role:field!("role"),framework_id:field!("framework_id"),
        expires:expires_ms.div_euclid(1000),status:field!("status") })
}
fn token_digest(token:&str)->Result<Vec<u8>,LocalLedgerError> {
    if token.len()!=69 || !token.starts_with("phi1_") || !token[5..].bytes().all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x)) { return Err(LocalLedgerError::Denied); }
    Ok(Sha256::digest(token.as_bytes()).to_vec())
}
impl LocalAtomicLedger {
    /// Private until IdentityStore opens only verified v3 and migration has
    /// imported all legacy token digests without loss or ambiguity.
    pub(super) async fn from_checked(identity:&IdentityStore, lease:Arc<HostLease>) -> Result<Self,LocalLedgerError> {
        let db=identity.database();
        let row=db.query_one_raw(Statement::from_string(DbBackend::Sqlite,"PRAGMA user_version".to_owned())).await
            .map_err(|_|LocalLedgerError::Unavailable)?.ok_or(LocalLedgerError::Unavailable)?;
        let version:i64=row.try_get("","user_version").map_err(|_|LocalLedgerError::Unavailable)?;
        if version!=3 { return Err(LocalLedgerError::Unavailable); }
        // Default builds remain closed until the end-to-end fixture and
        // migration acceptance are independently reviewed. The nondefault
        // test feature exercises the same checked store/lease implementation;
        // it never synthesizes a checked identity from a raw connection.
        #[cfg(not(feature="local-invitation-test"))]
        { let _=(db,lease,identity); Err(LocalLedgerError::Unavailable) }
        #[cfg(feature="local-invitation-test")]
        {
            let root=identity.path().parent().ok_or(LocalLedgerError::Unavailable)?;
            if !identity.invitation_v3() || !identity.matches_effect_root(root) || !lease.valid_for_root(root) {
                return Err(LocalLedgerError::Unavailable);
            }
            Ok(Self {db,lease})
        }
    }
    pub async fn lookup(&self,token:&str)->Result<Invitation,LocalLedgerError> {
        let _lease=self.lease.clone();let digest=token_digest(token)?;
        let sql="SELECT invitation_id,tenant,organization,email,role,framework_id,expires_ms,status FROM pharos_invitation_receipts WHERE token_digest=?1 UNION ALL SELECT id AS invitation_id,tenant,organization,email,role,framework_id,expires*1000 AS expires_ms,status FROM pharos_legacy_invitations WHERE token_digest=?1 LIMIT 2";
        let mut results=self.db.query_all_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,vec![digest.into()])).await
            .map_err(|_|LocalLedgerError::Unavailable)?;
        match results.len() {
            0 => Err(LocalLedgerError::Denied),
            1 => row(results.remove(0)),
            _ => Err(LocalLedgerError::Unavailable),
        }
    }
    pub async fn list(&self,tenant:&str)->Result<Vec<Invitation>,LocalLedgerError> {
        let _lease=self.lease.clone();
        let sql="SELECT invitation_id,tenant,organization,email,role,framework_id,expires_ms,status FROM pharos_invitation_receipts WHERE tenant=?1 UNION ALL SELECT id AS invitation_id,tenant,organization,email,role,framework_id,expires*1000 AS expires_ms,status FROM pharos_legacy_invitations WHERE tenant=?1 ORDER BY expires_ms DESC,invitation_id";
        self.db.query_all_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,vec![tenant.to_owned().into()])).await
            .map_err(|_|LocalLedgerError::Unavailable)?.into_iter().map(row).collect()
    }
    /// Atomic single-use claim. Commit failure is never reported as a denial.
    pub async fn claim(&self,token:&str)->Result<Invitation,LocalLedgerError> {
        let _lease=self.lease.clone();let digest=token_digest(token)?;
        let tx=self.db.begin_with_options(TransactionOptions {sqlite_transaction_mode:Some(SqliteTransactionMode::Immediate),..Default::default()}).await.map_err(|_|LocalLedgerError::Unavailable)?;
        // Both tables share the token namespace.  Refuse ambiguous imported or
        // corrupted state instead of choosing one row by query order.
        let count_sql="SELECT (SELECT count(*) FROM pharos_invitation_receipts WHERE token_digest=?1)+(SELECT count(*) FROM pharos_legacy_invitations WHERE token_digest=?1) AS n";
        let count=tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,count_sql,vec![digest.clone().into()])).await;
        let unique=match count { Ok(Some(value))=>value.try_get::<i64>("","n").ok()==Some(1), _=>false };
        if !unique { tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?; return Err(LocalLedgerError::Unavailable); }
        let sql="UPDATE pharos_invitation_receipts SET status='processing' WHERE token_digest=?1 AND status='pending' AND expires_ms>CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+1 RETURNING invitation_id,tenant,organization,email,role,framework_id,expires_ms,status";
        let outcome=tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,vec![digest.clone().into()])).await;
        match outcome {
            Ok(Some(value))=>{
                let item=match row(value) {Ok(item)=>item,Err(_)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;return Err(LocalLedgerError::Unavailable)}};
                tx.commit().await.map_err(|_|LocalLedgerError::Unknown)?;Ok(item)
            }
            Ok(None)=>{
                let legacy="UPDATE pharos_legacy_invitations SET status='processing' WHERE token_digest=?1 AND status='pending' AND expires>CAST(strftime('%s','now') AS INTEGER)+1 RETURNING id AS invitation_id,tenant,organization,email,role,framework_id,expires*1000 AS expires_ms,status";
                match tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,legacy,vec![digest.into()])).await {
                    Ok(Some(value))=>{
                        let item=match row(value) {Ok(item)=>item,Err(_)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;return Err(LocalLedgerError::Unavailable)}};
                        tx.commit().await.map_err(|_|LocalLedgerError::Unknown)?;Ok(item)
                    },
                    Ok(None)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;Err(LocalLedgerError::Conflict)},
                    Err(_)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;Err(LocalLedgerError::Unavailable)},
                }
            }
            Err(_)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;Err(LocalLedgerError::Unavailable)}
        }
    }
    pub async fn finish(&self,id:&str)->Result<(),LocalLedgerError> {
        let _lease=self.lease.clone();
        let tx=self.db.begin_with_options(TransactionOptions {sqlite_transaction_mode:Some(SqliteTransactionMode::Immediate),..Default::default()}).await.map_err(|_|LocalLedgerError::Unavailable)?;
        let count="SELECT (SELECT count(*) FROM pharos_invitation_receipts WHERE invitation_id=?1)+(SELECT count(*) FROM pharos_legacy_invitations WHERE id=?1) AS n";
        let rows=tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,count,vec![id.to_owned().into()])).await;
        if !matches!(rows,Ok(Some(ref value)) if value.try_get::<i64>("","n").ok()==Some(1)) {
            tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;return Err(LocalLedgerError::Unavailable);
        }
        let mut changed=0;
        for sql in ["UPDATE pharos_invitation_receipts SET status='accepted' WHERE invitation_id=?1 AND status='processing'", "UPDATE pharos_legacy_invitations SET status='accepted' WHERE id=?1 AND status='processing'"] {
            match tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,vec![id.to_owned().into()])).await {
                Ok(result)=>changed+=result.rows_affected(),
                Err(_)=>{tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;return Err(LocalLedgerError::Unavailable)},
            }
        }
        if changed != 1 {tx.rollback().await.map_err(|_|LocalLedgerError::Unknown)?;return Err(LocalLedgerError::Conflict);}
        tx.commit().await.map_err(|_|LocalLedgerError::Unknown)
    }
    // Revoke is intentionally absent until the same-transaction checked admin
    // capability is wired; the old out-of-transaction admin check is insufficient.
}

#[cfg(test)]
mod tests {
    use super::*;
    use better_auth::seaorm::sea_orm::{ConnectOptions, Database};
    use std::os::unix::fs::PermissionsExt;

    // A real SQLite fixture exercises only the new ledger against imported
    // rows.  It does not claim to exercise migration, BetterAuth or HTTP.
    #[tokio::test]
    async fn imported_pending_link_remains_single_use_and_ambiguous_digest_fails_closed() {
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let path=root.path().join("identity.sqlite");
        std::fs::File::create(&path).unwrap();
        let mut options=ConnectOptions::new(format!("sqlite://{}?mode=rw",path.display()));
        options.max_connections(1);
        let first=Database::connect(options.clone()).await.unwrap();
        let second=Database::connect(options).await.unwrap();
        first.execute_unprepared(include_str!("receipt_schema.sql")).await.unwrap();
        first.execute_unprepared(include_str!("legacy_schema.sql")).await.unwrap();
        let lease=Arc::new(HostLease::acquire(root.path()).unwrap());
        let a=LocalAtomicLedger {db:first.clone(),lease:lease.clone()};
        let b=LocalAtomicLedger {db:second,lease};
        let token=format!("phi1_{}", "01".repeat(32));
        let digest=token_digest(&token).unwrap();
        first.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO pharos_legacy_invitations VALUES ('old',?1,'tenant','org','a@example.invalid','member','framework',4102444800,'pending')",
            vec![digest.clone().into()])).await.unwrap();
        assert_eq!(a.lookup(&token).await.unwrap().id,"old");
        let (left,right)=tokio::join!(a.claim(&token),b.claim(&token));
        assert_eq!(usize::from(left.is_ok())+usize::from(right.is_ok()),1);
        assert!(matches!((&left,&right),(Ok(_),Err(LocalLedgerError::Conflict)) | (Err(LocalLedgerError::Conflict),Ok(_))));
        a.finish("old").await.unwrap();
        assert_eq!(a.lookup(&token).await.unwrap().status,"accepted");
        // An impossible but security-relevant cross-table collision must not
        // select whichever table happens to be queried first.
        first.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO pharos_invitation_receipts VALUES ('tenant','owner',?1,'member','org',?2,?3,'a@example.invalid','member','pending','f2','new',4102444800000,'v1',?4,?5)",
            vec![vec![1u8;32].into(),vec![2u8;32].into(),digest.into(),vec![3u8;12].into(),vec![4u8;16].into()])).await.unwrap();
        assert!(matches!(a.lookup(&token).await,Err(LocalLedgerError::Unavailable)));
        assert!(matches!(a.claim(&token).await,Err(LocalLedgerError::Unavailable)));
    }

    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn cancelled_claim_waiter_retains_sqlite_operation_until_drain() {
        use better_auth::plugins::organization::InvitationTaskOwner;
        use std::{any::Any,time::Duration};
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let path=root.path().join("identity.sqlite");std::fs::File::create(&path).unwrap();
        let mut options=ConnectOptions::new(format!("sqlite://{}?mode=rw",path.display()));options.max_connections(1);
        let first=Database::connect(options.clone()).await.unwrap();let second=Database::connect(options).await.unwrap();
        first.execute_unprepared(include_str!("receipt_schema.sql")).await.unwrap();
        first.execute_unprepared(include_str!("legacy_schema.sql")).await.unwrap();
        let token=format!("phi1_{}","02".repeat(32));let digest=token_digest(&token).unwrap();
        first.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO pharos_legacy_invitations VALUES ('old',?1,'tenant','org','a@example.invalid','member','framework',4102444800,'pending')",vec![digest.into()])).await.unwrap();
        let lease=Arc::new(HostLease::acquire(root.path()).unwrap());
        let ledger=LocalAtomicLedger {db:second,lease:lease.clone()};
        drop(lease);
        let hold=first.begin_with_options(TransactionOptions {sqlite_transaction_mode:Some(SqliteTransactionMode::Immediate),..Default::default()}).await.unwrap();
        let owner=InvitationTaskOwner::new().unwrap();let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();
        let receipt=owner.start_trusted(async move {
            let _=entered_tx.send(());
            Ok(Box::new(ledger.claim(&token).await) as Box<dyn Any+Send>)
        }).unwrap();
        entered_rx.await.unwrap();drop(receipt);
        assert!(crate::maintenance::ExclusiveMaintenanceLease::acquire(root.path()).is_err());
        let first_wait=owner.begin_shutdown().unwrap();let mut waiting=Box::pin(first_wait.wait());
        assert!(tokio::time::timeout(Duration::from_millis(50),&mut waiting).await.is_err());drop(waiting);
        let second_wait=owner.begin_shutdown().unwrap();let mut waiting=Box::pin(second_wait.wait());
        assert!(tokio::time::timeout(Duration::from_millis(50),&mut waiting).await.is_err());
        hold.rollback().await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(5),waiting).await.unwrap());
        let row=first.query_one_raw(Statement::from_string(DbBackend::Sqlite,"SELECT status FROM pharos_legacy_invitations WHERE id='old'")).await.unwrap().unwrap();
        assert_eq!(row.try_get::<String>("","status").unwrap(),"processing");
        drop(owner);
        assert!(crate::maintenance::ExclusiveMaintenanceLease::acquire(root.path()).is_ok());
    }
}
