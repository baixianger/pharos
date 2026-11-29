//! Candidate ledger operations; integrate only after sealed initializer/catalog review.
use crate::{
    identity::PgIdentityStore,
    nodes::{Challenge, NodeBinding, NodeError},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait, Value,
};
use ed25519_dalek::{Signature, VerifyingKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum QuotaPhase {
    Begin,
    Settings,
    GuardInsert,
    GuardLock,
    Clock,
    DeleteExpired,
    Count,
    InsertChallenge,
    Commit,
    Rollback,
}
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum QuotaFailure {
    AcquireTimeout,
    AcquireClosed,
    PoolTimedOut,
    PoolClosed,
    LockUnavailable,
    StatementCanceled,
    DatabaseOther,
    Other,
    Elapsed,
}
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) struct QuotaDiagnostic {
    pub phase: QuotaPhase,
    pub failure: Option<QuotaFailure>,
    pub rollback_failed: bool,
}
#[cfg(test)]
impl Default for QuotaDiagnostic {
    fn default() -> Self {
        Self {
            phase: QuotaPhase::Begin,
            failure: None,
            rollback_failed: false,
        }
    }
}
#[cfg(test)]
tokio::task_local! { pub(super) static QUOTA_DIAGNOSTIC: std::sync::Arc<std::sync::Mutex<QuotaDiagnostic>>; }
#[cfg(test)]
fn diagnostic_phase(phase: QuotaPhase) {
    let _ = QUOTA_DIAGNOSTIC.try_with(|d| {
        if let Ok(mut d) = d.lock() {
            if d.failure.is_none() {
                d.phase = phase;
            }
        }
    });
}
#[cfg(test)]
fn diagnostic_failure(failure: QuotaFailure) {
    let _ = QUOTA_DIAGNOSTIC.try_with(|d| {
        if let Ok(mut d) = d.lock() {
            if d.failure.is_none() {
                d.failure = Some(failure);
            }
        }
    });
}
#[cfg(test)]
fn diagnostic_rollback_failure() {
    let _ = QUOTA_DIAGNOSTIC.try_with(|d| {
        if let Ok(mut d) = d.lock() {
            d.rollback_failed = true;
        }
    });
}
#[cfg(test)]
fn diagnostic_db_error(error: &better_auth::seaorm::sea_orm::DbErr) {
    use better_auth::seaorm::sea_orm::{ConnAcquireErr, DbErr, RuntimeErr, SqlxError};
    let class = match error {
        DbErr::ConnectionAcquire(ConnAcquireErr::Timeout) => QuotaFailure::AcquireTimeout,
        DbErr::ConnectionAcquire(ConnAcquireErr::ConnectionClosed) => QuotaFailure::AcquireClosed,
        DbErr::Conn(RuntimeErr::SqlxError(e))
        | DbErr::Exec(RuntimeErr::SqlxError(e))
        | DbErr::Query(RuntimeErr::SqlxError(e)) => match e.as_ref() {
            SqlxError::PoolTimedOut => QuotaFailure::PoolTimedOut,
            SqlxError::PoolClosed => QuotaFailure::PoolClosed,
            SqlxError::Database(db) => match db.code().as_deref() {
                Some("55P03") => QuotaFailure::LockUnavailable,
                Some("57014") => QuotaFailure::StatementCanceled,
                _ => QuotaFailure::DatabaseOther,
            },
            _ => QuotaFailure::Other,
        },
        _ => QuotaFailure::Other,
    };
    diagnostic_failure(class);
}
macro_rules! quota_phase {
    ($p:ident) => {
        #[cfg(test)]
        diagnostic_phase(QuotaPhase::$p);
    };
}
macro_rules! quota_elapsed {
    () => {
        #[cfg(test)]
        diagnostic_failure(QuotaFailure::Elapsed);
    };
}
macro_rules! quota_error {
    ($e:expr) => {
        #[cfg(test)]
        diagnostic_db_error(&$e);
    };
}
type Result<T> = std::result::Result<T, NodeError>;
#[derive(Clone)]
pub struct PgNodeStore {
    db: DatabaseConnection,
    identity_binding: std::sync::Arc<()>,
    identity: PgIdentityStore,
    challenge_admission: std::sync::Arc<ChallengeAdmission>,
}

/// Opaque same-pool evidence, never a public NodeBinding or bearer token.
#[derive(Clone)]
pub(crate) struct PgNodeProof {
    digest: Vec<u8>,
    node: NodeBinding,
    binding: std::sync::Arc<()>,
}
impl PgNodeProof {
    pub(crate) fn matches(&self, identity: &PgIdentityStore) -> bool {
        std::sync::Arc::ptr_eq(&self.binding, &identity.identity_binding())
    }
    pub(crate) fn snapshot(&self) -> &NodeBinding { &self.node }
    /// Locks exactly the authenticated credential until the enclosing effect ends.
    pub(crate) async fn lock_current(&self, tx: &DatabaseTransaction) -> Result<NodeBinding> {
        let rows = tx.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE digest=$1 AND NOT revoked FOR SHARE", vec![self.digest.clone().into()]))
            .await.map_err(|_| NodeError::Unavailable)?;
        match rows.as_slice() { [row] => binding(row), [] => Err(NodeError::Denied), _ => Err(NodeError::Unavailable) }
    }
}

/// Authentication evidence only; every later effect must lock and revalidate
/// the exact digest, membership and binding in its own checked transaction.
#[derive(Clone)]
pub struct PgCheckedNode { binding: NodeBinding, digest: Vec<u8>, identity: PgIdentityStore }
impl PgCheckedNode { pub fn binding(&self)->&NodeBinding { &self.binding } }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NodeCredentialError { InvalidCredential, Denied, Unavailable }
pub type PgNodeAuthority = PgNodeStore;

// Bounds waiters per store and serializes only challenge transactions before
// they enter the shared one-connection pool. Database locks remain authoritative
// across stores/processes; unrelated users of the pool can still cause failure.
struct ChallengeAdmission {
    capacity: std::sync::Arc<tokio::sync::Semaphore>,
    lane: std::sync::Arc<tokio::sync::Semaphore>,
}
impl ChallengeAdmission {
    fn new(capacity: usize) -> Self {
        Self { capacity: std::sync::Arc::new(tokio::sync::Semaphore::new(capacity)), lane: std::sync::Arc::new(tokio::sync::Semaphore::new(1)) }
    }
    async fn enter(&self, wait: Duration) -> Result<(tokio::sync::OwnedSemaphorePermit, tokio::sync::OwnedSemaphorePermit)> {
        let capacity = self.capacity.clone().try_acquire_owned().map_err(|_| NodeError::Unavailable)?;
        let lane = tokio::time::timeout(wait, self.lane.clone().acquire_owned()).await
            .map_err(|_| NodeError::Unavailable)?.map_err(|_| NodeError::Unavailable)?;
        Ok((capacity, lane))
    }
}
fn stmt(sql: &str, args: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, args)
}
fn random_hex() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    hex::encode(b)
}
fn digest(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}
fn binding(row: &QueryResult) -> Result<NodeBinding> {
    Ok(NodeBinding {
        tenant: row
            .try_get("", "tenant")
            .map_err(|_| NodeError::Unavailable)?,
        principal: row
            .try_get("", "principal")
            .map_err(|_| NodeError::Unavailable)?,
        node_id: row
            .try_get("", "node_id")
            .map_err(|_| NodeError::Unavailable)?,
        local_node_id: row
            .try_get("", "local_id")
            .map_err(|_| NodeError::Unavailable)?,
        membership_id: row
            .try_get("", "membership_id")
            .map_err(|_| NodeError::Unavailable)?,
    })
}
async fn query<C: ConnectionTrait>(c: &C, sql: &str, args: Vec<Value>) -> Result<Vec<QueryResult>> {
    tokio::time::timeout(Duration::from_secs(30), c.query_all_raw(stmt(sql, args)))
        .await
        .map_err(|_| {
            quota_elapsed!();
            NodeError::Unavailable
        })?
        .map_err(|_e| {
            quota_error!(_e);
            NodeError::Unavailable
        })
}
async fn execute<C: ConnectionTrait>(c: &C, sql: &str, args: Vec<Value>) -> Result<u64> {
    Ok(
        tokio::time::timeout(Duration::from_secs(30), c.execute_raw(stmt(sql, args)))
            .await
            .map_err(|_| {
                quota_elapsed!();
                NodeError::Unavailable
            })?
            .map_err(|_e| {
                quota_error!(_e);
                NodeError::Unavailable
            })?
            .rows_affected(),
    )
}
async fn rollback(tx: DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), tx.rollback())
        .await
        .map_err(|_| NodeError::Unavailable)?
        .map_err(|_| NodeError::Unavailable)
}
async fn commit(tx: DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), tx.commit())
        .await
        .map_err(|_| {
            quota_elapsed!();
            NodeError::Unavailable
        })?
        .map_err(|_e| {
            quota_error!(_e);
            NodeError::Unavailable
        })
}
async fn lock_scope(tx: &DatabaseTransaction, tenant: &str, principal: &str) -> Result<i64> {
    let args = || vec![tenant.into(), principal.into()];
    quota_phase!(GuardInsert);
    execute(
        tx,
        "INSERT INTO pharos_nodes.guards(tenant,principal) VALUES($1,$2) ON CONFLICT DO NOTHING",
        args(),
    )
    .await?;
    quota_phase!(GuardLock);
    let rows = query(
        tx,
        "SELECT tenant FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",
        args(),
    )
    .await?;
    if rows.len() != 1 {
        return Err(NodeError::Unavailable);
    }
    quota_phase!(Clock);
    let clock = query(
        tx,
        "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now",
        vec![],
    )
    .await?;
    if clock.len() != 1 {
        return Err(NodeError::Unavailable);
    }
    clock[0]
        .try_get("", "now")
        .map_err(|_| NodeError::Unavailable)
}
async fn require_identity_v2(tx:&DatabaseTransaction)->Result<()> {
    let rows=query(tx,"SELECT 1 AS ok FROM pharos_identity.pharos_identity_manifest m JOIN pg_catalog.pg_namespace n ON n.nspname='pharos_identity' JOIN pg_catalog.pg_class r ON r.relnamespace=n.oid AND r.relname='member' JOIN pg_catalog.pg_constraint c ON c.conrelid=r.oid AND c.conname='member_organization_user_unique' JOIN pg_catalog.pg_index i ON i.indexrelid=c.conindid WHERE m.format_version=2 AND (SELECT count(*) FROM pharos_identity.pharos_identity_manifest)=1 AND c.contype='u' AND c.convalidated AND c.conenforced AND NOT c.condeferrable AND i.indisvalid AND i.indisready AND i.indislive AND i.indisunique AND i.indimmediate AND NOT i.indnullsnotdistinct AND c.conkey=ARRAY[(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='organizationId'),(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='userId')]::smallint[]",vec![]).await?;
    if rows.len()!=1{return Err(NodeError::Unavailable)}Ok(())
}
struct TenantMemberFence { tenant:String, principal:String, session:String, member:String }
async fn discover_member(db:&DatabaseConnection, session:&crate::identity::PgAuthenticatedSession,tenant:&str)->Result<TenantMemberFence> {
    // Discovery is only a fence. The transaction independently checks the
    // exact current row, session, mapping and identity v2 unique constraint.
    let rows=query(db,"SELECT m.id FROM pharos_control.tenant_mappings t JOIN pharos_identity.member m ON m.\"organizationId\"=t.organization_id AND m.\"userId\"=$2 WHERE t.tenant_id=$1 ORDER BY m.id LIMIT 2",vec![tenant.into(),session.principal().into()]).await?;
    if rows.len()!=1{return Err(NodeError::Denied)}
    Ok(TenantMemberFence{tenant:tenant.into(),principal:session.principal().into(),session:session.session_id().into(),member:rows[0].try_get("","id").map_err(|_|NodeError::Unavailable)?})
}
async fn lock_human(tx:&DatabaseTransaction, session:&crate::identity::PgAuthenticatedSession, tenant:&str, fence:&TenantMemberFence)->Result<String> {
    if fence.tenant!=tenant||fence.principal!=session.principal()||fence.session!=session.session_id(){return Err(NodeError::Denied)}
    require_identity_v2(tx).await?;
    let rows=query(tx,"SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",vec![tenant.into()]).await?;
    if rows.len()!=1{return Err(NodeError::Denied)}let org:String=rows[0].try_get("","organization_id").map_err(|_|NodeError::Unavailable)?;
    let active=query(tx,"SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![session.session_id().into(),session.principal().into()]).await?;
    if active.len()!=1{return Err(NodeError::Denied)}
    let members=query(tx,"SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.clone().into(),session.principal().into()]).await?;
    if members.len()!=1{return Err(NodeError::Denied)}let role:String=members[0].try_get("","role").map_err(|_|NodeError::Unavailable)?;
    if role.split(',').map(str::trim).any(|r|!matches!(r,"owner"|"admin"|"member")){return Err(NodeError::Denied)}
    let life=query(tx,"SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON (m.tenant_id,m.organization_id)=(t.tenant_id,t.organization_id) JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce=t.identity_nonce WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.state='ready' AND i.format_version=2 FOR UPDATE OF t",vec![tenant.into(),org.into()]).await?;
    if life.len()!=1{return Err(NodeError::Denied)}
    let member:String=members[0].try_get("","id").map_err(|_|NodeError::Unavailable)?;
    if member!=fence.member{return Err(NodeError::Denied)}Ok(member)
}
async fn ensure_session_live(tx:&DatabaseTransaction,session:&crate::identity::PgAuthenticatedSession)->Result<()> {
    let rows=query(tx,"SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp()",vec![session.session_id().into(),session.principal().into()]).await?;
    if rows.len()!=1{return Err(NodeError::Denied)}Ok(())
}
fn node_v2_measured()->bool { crate::business::measured_pg::node() }
impl PgNodeStore {
    pub async fn initialize(migration_url: &str, identity: &PgIdentityStore) -> Result<()> {
        if !node_v2_measured(){return Err(NodeError::Unavailable)}
        crate::control::initializer::initialize(
            crate::control::initializer::ComponentKind::Node,
            identity,
            crate::control::initializer::MigrationCredential(migration_url),
        )
        .await
        .map_err(|_| NodeError::Unavailable)
    }
    pub async fn open(identity: &PgIdentityStore) -> Result<Self> {
        if !node_v2_measured(){return Err(NodeError::Unavailable)}
        tokio::time::timeout(Duration::from_secs(30), async {
            let (database, owner, app, nonce) =
                crate::control::initializer::checked_identity(identity)
                    .await
                    .map_err(|_| NodeError::Unavailable)?;
            crate::control::PgControlStore::open(identity).await.map_err(|_|NodeError::Unavailable)?;
            let db = identity.database();
            super::catalog::validate(&db, &owner, &app, &database, &nonce).await?;
            Ok(Self { db, identity_binding: identity.identity_binding(), identity: identity.clone(), challenge_admission: std::sync::Arc::new(ChallengeAdmission::new(32)) })
        })
        .await
        .map_err(|_| NodeError::Unavailable)?
    }
    /// Dedicated synthetic fixture only: still validates the exact physical
    /// catalog and checked identity, but does not open the production gate.
    #[cfg(test)]
    pub(super) async fn fixture_open(identity:&PgIdentityStore)->Result<Self> {
        let (database,owner,app,nonce)=crate::control::initializer::checked_identity(identity).await.map_err(|_|NodeError::Unavailable)?;
        crate::control::PgControlStore::open(identity).await.map_err(|_|NodeError::Unavailable)?;
        let db=identity.database();super::catalog::validate(&db,&owner,&app,&database,&nonce).await?;
        Ok(Self{db,identity_binding:identity.identity_binding(),identity:identity.clone(),challenge_admission:std::sync::Arc::new(ChallengeAdmission::new(32))})
    }
    pub async fn challenge(
        &self,
        session: &crate::identity::PgAuthenticatedSession,
        tenant: &crate::TenantId,
        origin: &str,
    ) -> Result<Challenge> {
        if !session.matches(&self.identity){return Err(NodeError::Denied)}
        let principal=session.principal(); let tenant=tenant.as_str();
        let member_fence=discover_member(&self.db,session,tenant).await?;
        if [tenant, principal, origin]
            .iter()
            .any(|s| s.is_empty() || s.len() > 512)
        {
            return Err(NodeError::Invalid);
        }
        // At most 32 admitted operations (including the active one); excess
        // or 25s of queueing returns Unavailable before any database effect.
        // Existing transaction and commit deadlines remain unchanged.
        let _admission = self.challenge_admission.enter(Duration::from_secs(25)).await?;
        quota_phase!(Begin);
        let tx = tokio::time::timeout(Duration::from_secs(30), self.db.begin())
            .await
            .map_err(|_| {
                quota_elapsed!();
                NodeError::Unavailable
            })?
            .map_err(|_e| {
                quota_error!(_e);
                NodeError::Unavailable
            })?;
        let result=tokio::time::timeout(Duration::from_secs(30), async {
   quota_phase!(Settings);
   execute(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'", vec![]).await?;
   execute(&tx, "SET LOCAL lock_timeout = '5s'", vec![]).await?;
   let membership_id=lock_human(&tx,session,tenant,&member_fence).await?;
   let now=lock_scope(&tx,tenant,principal).await?;
   ensure_session_live(&tx,session).await?;
   quota_phase!(DeleteExpired);
   execute(&tx,"DELETE FROM pharos_nodes.challenges WHERE expires < $1 AND tenant=$2 AND principal=$3",vec![now.into(),tenant.into(),principal.into()]).await?;
   quota_phase!(Count);
   let rows=query(&tx,"SELECT count(*)::bigint AS n FROM pharos_nodes.challenges WHERE tenant=$1 AND principal=$2 AND NOT consumed",vec![tenant.into(),principal.into()]).await?;
   let n:i64=rows.first().ok_or(NodeError::Unavailable)?.try_get("","n").map_err(|_|NodeError::Unavailable)?;
   if n>=10{return Err(NodeError::Conflict)}
   let challenge=Challenge{id:uuid::Uuid::new_v4().to_string(),nonce:random_hex(),expires_at:now.checked_add(60).ok_or(NodeError::Unavailable)?};
   quota_phase!(InsertChallenge);
   execute(&tx,"INSERT INTO pharos_nodes.challenges(id,tenant,principal,origin,nonce,expires,membership_id) VALUES($1,$2,$3,$4,$5,$6,$7)",vec![challenge.id.clone().into(),tenant.into(),principal.into(),origin.into(),challenge.nonce.clone().into(),challenge.expires_at.into(),membership_id.into()]).await?;
   Ok(challenge)
  }).await.unwrap_or_else(|_| { quota_elapsed!(); Err(NodeError::Unavailable) });
        match result {
            Ok(v) => {
                quota_phase!(Commit);
                if let Err(e) = commit(tx).await {
                    #[cfg(test)]
                    diagnostic_failure(QuotaFailure::Other);
                    return Err(e);
                }
                Ok(v)
            }
            Err(e) => {
                quota_phase!(Rollback);
                if let Err(e) = rollback(tx).await {
                    #[cfg(test)]
                    diagnostic_rollback_failure();
                    return Err(e);
                }
                Err(e)
            }
        }
    }
    pub async fn enroll(
        &self,
        session: &crate::identity::PgAuthenticatedSession,
        tenant: &crate::TenantId,
        origin: &str,
        proof: &EnrollmentProof,
        signature: &str,
    ) -> Result<(NodeBinding, String)> {
        self.enroll_inner(session,tenant,origin,proof,signature,format!("phn1_{}",random_hex())).await
    }
    #[cfg(any(test,feature="superagent-test"))]
    pub(super) async fn enroll_synthetic(&self,session:&crate::identity::PgAuthenticatedSession,tenant:&crate::TenantId,origin:&str,proof:&EnrollmentProof,signature:&str,token:String)->Result<(NodeBinding,String)> {
        if token.len()!=69||!token.starts_with("phn1_")||hex::decode(&token[5..]).is_err(){return Err(NodeError::Invalid)}
        self.enroll_inner(session,tenant,origin,proof,signature,token).await
    }
    /// Synthetic-only fixture entry; requires real checked session, challenge and signature.
    #[cfg(feature="superagent-test")]
    pub async fn enroll_fixture(&self,session:&crate::identity::PgAuthenticatedSession,tenant:&crate::TenantId,origin:&str,proof:&EnrollmentProof,signature:&str)->Result<(NodeBinding,String)> {
        self.enroll_synthetic(session,tenant,origin,proof,signature,format!("phn1_{}","a".repeat(64))).await
    }
    async fn enroll_inner(&self,session:&crate::identity::PgAuthenticatedSession,tenant:&crate::TenantId,origin:&str,proof:&EnrollmentProof,signature:&str,token:String)->Result<(NodeBinding,String)> {
        if !session.matches(&self.identity){return Err(NodeError::Denied)}
        let principal=session.principal(); let tenant=tenant.as_str();
        let member_fence=discover_member(&self.db,session,tenant).await?;
        if proof.version != 1
            || proof.tenant != tenant
            || proof.principal != principal
            || proof.server_origin != origin
            || proof.local_node_id.is_empty()
            || proof.local_node_id.len() > 256
            || proof.public_key.len() != 64
        {
            return Err(NodeError::Invalid);
        }
        let bytes = hex::decode(&proof.public_key).map_err(|_| NodeError::Invalid)?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| NodeError::Invalid)?;
        if hex::encode(key) != proof.public_key {
            return Err(NodeError::Invalid);
        }
        let vk = VerifyingKey::from_bytes(&key).map_err(|_| NodeError::Invalid)?;
        let sig = hex::decode(signature).map_err(|_| NodeError::Invalid)?;
        let sig = Signature::from_slice(&sig).map_err(|_| NodeError::Invalid)?;
        vk.verify_strict(
            &proof.canonical_bytes().map_err(|_| NodeError::Invalid)?,
            &sig,
        )
        .map_err(|_| NodeError::Denied)?;
        let tx = tokio::time::timeout(Duration::from_secs(30), self.db.begin())
            .await
            .map_err(|_| NodeError::Unavailable)?
            .map_err(|_| NodeError::Unavailable)?;
        let result=tokio::time::timeout(Duration::from_secs(30), async {
   execute(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'", vec![]).await?;
   execute(&tx, "SET LOCAL lock_timeout = '5s'", vec![]).await?;
   let membership_id=lock_human(&tx,session,tenant,&member_fence).await?;
   let _now=lock_scope(&tx,tenant,principal).await?;
   ensure_session_live(&tx,session).await?;
   let changed=execute(&tx,"UPDATE pharos_nodes.challenges SET consumed=true WHERE id=$1 AND tenant=$2 AND principal=$3 AND origin=$4 AND nonce=$5 AND expires=$6 AND expires >= floor(extract(epoch FROM clock_timestamp()))::bigint AND membership_id=$7 AND NOT consumed",vec![proof.challenge_id.clone().into(),tenant.into(),principal.into(),origin.into(),proof.nonce.clone().into(),proof.expires_at.into(),membership_id.clone().into()]).await?;
   if changed!=1{return Err(NodeError::Denied)}
   let node_id=format!("ed25519:{}",proof.public_key);
   let existing=query(&tx,"SELECT revoked FROM pharos_nodes.credentials WHERE tenant=$1 AND principal=$2 AND node_id=$3",vec![tenant.into(),principal.into(),node_id.clone().into()]).await?;
   if let Some(row)=existing.first(){let revoked:bool=row.try_get("","revoked").map_err(|_|NodeError::Unavailable)?;if !revoked{return Err(NodeError::Conflict)} execute(&tx,"DELETE FROM pharos_nodes.credentials WHERE tenant=$1 AND principal=$2 AND node_id=$3",vec![tenant.into(),principal.into(),node_id.clone().into()]).await?;}
   execute(&tx,"INSERT INTO pharos_nodes.credentials(digest,tenant,principal,node_id,local_id,public_key,membership_id) VALUES($1,$2,$3,$4,$5,$6,$7)",vec![digest(&token).into(),tenant.into(),principal.into(),node_id.clone().into(),proof.local_node_id.clone().into(),proof.public_key.clone().into(),membership_id.clone().into()]).await?;
   Ok((NodeBinding{tenant:tenant.into(),principal:principal.into(),node_id,local_node_id:proof.local_node_id.clone(),membership_id},token))
  }).await.unwrap_or(Err(NodeError::Unavailable));
        match result {
            Ok(v) => {
                commit(tx).await?;
                Ok(v)
            }
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    /// Authenticate without leaking a mutable or caller-constructible authority.
    pub(crate) async fn credential_proof(&self, token: &str) -> Result<PgNodeProof> {
        let node = self.credential(token).await?;
        Ok(PgNodeProof { digest: digest(token).to_vec(), node, binding: self.identity_binding.clone() })
    }

    pub async fn credential_in_tenant(&self,token:&str,tenant:&crate::TenantId)->std::result::Result<PgCheckedNode,NodeCredentialError> {
        use NodeCredentialError as E;
        if token.len()!=69||!token.starts_with("phn1_")||hex::decode(&token[5..]).is_err(){return Err(E::InvalidCredential)}
        let hash=digest(token);let rows=query(&self.db,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE digest=$1 AND NOT revoked",vec![hash.clone().into()]).await.map_err(|_|E::Unavailable)?;
        let discovered=match rows.as_slice(){[]=>return Err(E::InvalidCredential),[row]=>binding(row).map_err(|_|E::Unavailable)?,_=>return Err(E::Unavailable)};
        if discovered.tenant!=tenant.as_str(){return Err(E::Denied)}
        let tx=tokio::time::timeout(Duration::from_secs(10),self.db.begin()).await.map_err(|_|E::Unavailable)?.map_err(|_|E::Unavailable)?;
        let work=tokio::time::timeout(Duration::from_secs(30),async {
            execute(&tx,"SET LOCAL lock_timeout = '5s'",vec![]).await.map_err(|_|E::Unavailable)?;
            require_identity_v2(&tx).await.map_err(|_|E::Unavailable)?;
            let mapping=query(&tx,"SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",vec![tenant.as_str().into()]).await.map_err(|_|E::Unavailable)?;
            if mapping.len()!=1{return Err(E::Denied)}let org:String=mapping[0].try_get("","organization_id").map_err(|_|E::Unavailable)?;
            let members=query(&tx,"SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.clone().into(),discovered.principal.clone().into()]).await.map_err(|_|E::Unavailable)?;
            if members.len()!=1{return Err(E::Denied)}let id:String=members[0].try_get("","id").map_err(|_|E::Unavailable)?;let role:String=members[0].try_get("","role").map_err(|_|E::Unavailable)?;
            if id!=discovered.membership_id || role.split(',').map(str::trim).any(|r|!matches!(r,"owner"|"admin"|"member")){return Err(E::Denied)}
            let life=query(&tx,"SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON (m.tenant_id,m.organization_id)=(t.tenant_id,t.organization_id) JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce=t.identity_nonce WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.state='ready' AND i.format_version=2 FOR UPDATE OF t",vec![tenant.as_str().into(),org.into()]).await.map_err(|_|E::Unavailable)?;if life.len()!=1{return Err(E::Denied)}
            let guard=query(&tx,"SELECT principal FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",vec![tenant.as_str().into(),discovered.principal.clone().into()]).await.map_err(|_|E::Unavailable)?;if guard.len()!=1{return Err(E::Denied)}
            let exact=query(&tx,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE digest=$1 AND tenant=$2 AND principal=$3 AND node_id=$4 AND membership_id=$5 AND NOT revoked FOR SHARE",vec![hash.clone().into(),tenant.as_str().into(),discovered.principal.clone().into(),discovered.node_id.clone().into(),discovered.membership_id.clone().into()]).await.map_err(|_|E::Unavailable)?;
            if exact.len()!=1{return Err(E::Denied)}let actual=binding(&exact[0]).map_err(|_|E::Unavailable)?;if actual.local_node_id!=discovered.local_node_id{return Err(E::Denied)}
            Ok(PgCheckedNode{binding:actual,digest:hash,identity:self.identity.clone()})
        }).await.unwrap_or(Err(E::Unavailable));
        match work {Ok(proof)=>{commit(tx).await.map_err(|_|E::Unavailable)?;Ok(proof)},Err(e)=>{rollback(tx).await.map_err(|_|E::Unavailable)?;Err(e)}}
    }
    pub(crate) async fn credential(&self, token: &str) -> Result<NodeBinding> {
        if token.len() != 69 || !token.starts_with("phn1_") || hex::decode(&token[5..]).is_err() {
            return Err(NodeError::Denied);
        }
        let rows=query(&self.db,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE digest=$1 AND NOT revoked",vec![digest(token).into()]).await?;
        match rows.as_slice() {
            [row] => binding(row),
            [] => Err(NodeError::Denied),
            _ => Err(NodeError::Unavailable),
        }
    }
    pub(crate) async fn active_binding(&self, tenant: &str, node_id: &str) -> Result<NodeBinding> {
        let rows=query(&self.db,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE tenant=$1 AND node_id=$2 AND NOT revoked LIMIT 2",vec![tenant.into(),node_id.into()]).await?;
        match rows.as_slice() {
            [row] => binding(row),
            [] => Err(NodeError::Denied),
            _ => Err(NodeError::Conflict),
        }
    }
    pub(crate) async fn active_bindings(&self, tenant: &str) -> Result<Vec<NodeBinding>> {
        if tenant.is_empty() || tenant.len() > 512 {
            return Err(NodeError::Invalid);
        }
        query(&self.db,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE tenant=$1 AND NOT revoked ORDER BY node_id,principal",vec![tenant.into()]).await?.iter().map(binding).collect()
    }
    pub async fn revoke(&self, session:&crate::identity::PgAuthenticatedSession, tenant:&crate::TenantId, node_id:&str) -> Result<()> {
        if !session.matches(&self.identity){return Err(NodeError::Denied)}
        let principal=session.principal(); let tenant=tenant.as_str();
        let member_fence=discover_member(&self.db,session,tenant).await?;
        let tx = tokio::time::timeout(Duration::from_secs(30), self.db.begin())
            .await
            .map_err(|_| NodeError::Unavailable)?
            .map_err(|_| NodeError::Unavailable)?;
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            execute(&tx, "SET LOCAL idle_in_transaction_session_timeout = '15s'", vec![]).await?;
            execute(&tx, "SET LOCAL lock_timeout = '5s'", vec![]).await?;
            let membership_id=lock_human(&tx,session,tenant,&member_fence).await?;
            let guard = query(&tx, "SELECT tenant FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE", vec![tenant.into(), principal.into()]).await?;
            if guard.is_empty() { return Err(NodeError::Denied); }
            if guard.len() != 1 { return Err(NodeError::Unavailable); }
            ensure_session_live(&tx,session).await?;
            let n=execute(&tx,"UPDATE pharos_nodes.credentials SET revoked=true WHERE tenant=$1 AND principal=$2 AND node_id=$3 AND membership_id=$4 AND NOT revoked",vec![tenant.into(),principal.into(),node_id.into(),membership_id.into()]).await?;
            if n == 1 { Ok(()) } else { Err(NodeError::Denied) }
        }).await.unwrap_or(Err(NodeError::Unavailable));
        match result {
            Ok(()) => commit(tx).await,
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod challenge_admission_tests {
    use super::*;
    use std::sync::Arc;

    async fn wait_capacity(admission: &ChallengeAdmission, expected: usize) {
        tokio::time::timeout(Duration::from_secs(1), async {
            while admission.capacity.available_permits() != expected {
                tokio::task::yield_now().await;
            }
        }).await.expect("admission waiter did not reach barrier");
    }

    #[tokio::test]
    async fn capacity_overflow_rejects_without_waiting_or_leaking() {
        let admission = Arc::new(ChallengeAdmission::new(2));
        let active = admission.enter(Duration::from_secs(1)).await.unwrap();
        let waiter = tokio::spawn({ let a = admission.clone(); async move { a.enter(Duration::from_secs(5)).await } });
        wait_capacity(&admission, 0).await;
        assert_eq!(admission.lane.available_permits(), 0);
        assert!(admission.enter(Duration::from_secs(1)).await.is_err());
        assert_eq!(admission.capacity.available_permits(), 0);
        drop(active);
        let acquired = tokio::time::timeout(Duration::from_secs(1), waiter).await.unwrap().unwrap().unwrap();
        assert_eq!(admission.capacity.available_permits(), 1);
        drop(acquired);
        assert_eq!(admission.capacity.available_permits(), 2);
        assert_eq!(admission.lane.available_permits(), 1);
    }

    #[tokio::test]
    async fn lane_wait_timeout_returns_capacity_while_active_remains() {
        let admission = ChallengeAdmission::new(2);
        let active = admission.enter(Duration::from_secs(1)).await.unwrap();
        assert!(admission.enter(Duration::from_millis(20)).await.is_err());
        assert_eq!(admission.capacity.available_permits(), 1);
        assert_eq!(admission.lane.available_permits(), 0);
        drop(active);
        assert_eq!(admission.capacity.available_permits(), 2);
        assert_eq!(admission.lane.available_permits(), 1);
    }

    #[tokio::test]
    async fn cancelled_waiter_releases_capacity_and_task_terminates() {
        let admission = Arc::new(ChallengeAdmission::new(2));
        let active = admission.enter(Duration::from_secs(1)).await.unwrap();
        let waiter = tokio::spawn({ let a = admission.clone(); async move { a.enter(Duration::from_secs(5)).await } });
        wait_capacity(&admission, 0).await;
        waiter.abort();
        let joined = tokio::time::timeout(Duration::from_secs(1), waiter).await.unwrap();
        assert!(joined.unwrap_err().is_cancelled());
        assert_eq!(admission.capacity.available_permits(), 1);
        assert_eq!(admission.lane.available_permits(), 0);
        drop(active);
        assert_eq!(admission.capacity.available_permits(), 2);
        assert_eq!(admission.lane.available_permits(), 1);
    }

    #[tokio::test]
    async fn closed_lane_releases_waiter_and_capacity() {
        let admission = Arc::new(ChallengeAdmission::new(2));
        let active = admission.enter(Duration::from_secs(1)).await.unwrap();
        let waiter = tokio::spawn({ let a = admission.clone(); async move { a.enter(Duration::from_secs(5)).await } });
        wait_capacity(&admission, 0).await;
        admission.lane.close();
        let result = tokio::time::timeout(Duration::from_secs(1), waiter).await.unwrap().unwrap();
        assert!(result.is_err());
        assert_eq!(admission.capacity.available_permits(), 1);
        drop(active);
        assert_eq!(admission.capacity.available_permits(), 2);
        assert!(admission.lane.is_closed());
    }

    #[tokio::test]
    async fn closed_capacity_rejects_without_acquiring_lane() {
        let admission = ChallengeAdmission::new(2);
        admission.capacity.close();
        assert!(admission.enter(Duration::from_secs(1)).await.is_err());
        assert_eq!(admission.capacity.available_permits(), 2);
        assert_eq!(admission.lane.available_permits(), 1);
        assert!(admission.capacity.is_closed());
    }
}

#[cfg(test)]
#[path="fixture_barrier.rs"]
pub(super) mod fixture_barrier;
