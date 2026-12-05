//! Cloud enrollment records; authentication and live tenant authorization are host obligations.
#[cfg(feature = "identity")]
pub(crate) mod pg_node;
#[cfg(feature = "identity")]
pub use pg_node::{PgNodeStore, PgNodeAuthority, PgCheckedNode, NodeCredentialError, PgNodePeerReader};
#[cfg(feature = "identity")]
mod ledger;
#[cfg(feature = "identity")]
pub use ledger::NodeLedger;
use ed25519_dalek::{Signature, VerifyingKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const APP: i64 = 0x50484e44;
const VERSION: i64 = 2;
const LEGACY_DDL: &str = "CREATE TABLE challenges (id TEXT PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, origin TEXT NOT NULL, nonce TEXT NOT NULL, expires INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0); CREATE TABLE credentials (digest BLOB PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, node_id TEXT NOT NULL, local_id TEXT NOT NULL, public_key TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0, UNIQUE(tenant,principal,node_id));";
const DDL: &str = "CREATE TABLE challenges (id TEXT PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, origin TEXT NOT NULL, nonce TEXT NOT NULL, expires INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0); CREATE TABLE credentials (digest BLOB PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, node_id TEXT NOT NULL, local_id TEXT NOT NULL, public_key TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0, membership_id TEXT NOT NULL, UNIQUE(tenant,principal,node_id));";
#[derive(Debug)]
pub enum NodeError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
}
#[derive(Clone)]
pub struct NodeStore {
    path: PathBuf,
}
#[derive(Debug, Clone)]
pub struct Challenge {
    pub id: String,
    pub nonce: String,
    pub expires_at: i64,
}
#[derive(Debug, Clone)]
pub struct NodeBinding {
    pub tenant: String,
    pub principal: String,
    pub node_id: String,
    pub local_node_id: String,
    pub membership_id: String,
}
/// Resolve an unambiguous peer from a single active-binding snapshot.
pub fn same_owner_peer(requester: &NodeBinding, peer: &str, bindings: &[NodeBinding]) -> Result<NodeBinding, NodeError> {
    fn canonical(id: &str) -> bool {
        id.strip_prefix("ed25519:").is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
    }
    if !canonical(&requester.node_id) || !canonical(peer) || requester.node_id == peer { return Err(NodeError::Denied); }
    let ours: Vec<_> = bindings.iter().filter(|b| b.tenant == requester.tenant && b.node_id == requester.node_id).collect();
    let targets: Vec<_> = bindings.iter().filter(|b| b.tenant == requester.tenant && b.node_id == peer).collect();
    let ([ours], [target]) = (ours.as_slice(), targets.as_slice()) else { return Err(NodeError::Denied) };
    if ours.principal != requester.principal || ours.membership_id != requester.membership_id || ours.local_node_id != requester.local_node_id || target.principal != requester.principal || target.membership_id != requester.membership_id || target.local_node_id == requester.local_node_id { return Err(NodeError::Denied); }
    for id in [&ours.local_node_id, &target.local_node_id] {
        if id.is_empty() || bindings.iter().filter(|b| b.tenant == requester.tenant && &b.local_node_id == id).count() != 1 { return Err(NodeError::Denied); }
    }
    Ok((*target).clone())
}
/// Return a bounded, fully validated peer inventory, never a partial allowlist.
pub fn same_owner_peers(requester: &NodeBinding, bindings: &[NodeBinding]) -> Result<Vec<NodeBinding>, NodeError> {
    let peers: Vec<_> = bindings.iter().filter(|b| b.tenant == requester.tenant && b.principal == requester.principal && b.node_id != requester.node_id).collect();
    if peers.len() > 256 { return Err(NodeError::Unavailable); }
    let mut result = Vec::with_capacity(peers.len());
    for peer in peers { result.push(same_owner_peer(requester, &peer.node_id, bindings)?); }
    // Even an empty inventory must validate the requester's unique binding and local ID.
    let own: Vec<_> = bindings.iter().filter(|b| b.tenant == requester.tenant && b.node_id == requester.node_id).collect();
    if own.len() != 1 || own[0].principal != requester.principal || own[0].membership_id != requester.membership_id || own[0].local_node_id != requester.local_node_id || !requester.node_id.strip_prefix("ed25519:").is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))) || requester.local_node_id.is_empty() || bindings.iter().filter(|b| b.tenant == requester.tenant && b.local_node_id == requester.local_node_id).count() != 1 { return Err(NodeError::Denied); }
    Ok(result)
}
fn now() -> Result<i64, NodeError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| NodeError::Unavailable)?
        .as_secs() as i64)
}
fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}
fn digest(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}
fn sql<T>(r: rusqlite::Result<T>) -> Result<T, NodeError> {
    r.map_err(|_| NodeError::Unavailable)
}
impl NodeStore {
    /// Explicit offline migration. The backup is a new private SQLite file;
    /// old credentials are retained as revoked and must be re-enrolled.
    pub fn migrate_v1(path: impl AsRef<Path>, backup: impl AsRef<Path>) -> Result<(), NodeError> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = path.as_ref();
        let backup = backup.as_ref();
        if !path.is_absolute() || !backup.is_absolute() || path == backup {
            return Err(NodeError::Invalid);
        }
        crate::regular_file(path).map_err(|_| NodeError::Unavailable)?;
        crate::check_sidecars(path).map_err(|_| NodeError::Unavailable)?;
        crate::directory(backup.parent().ok_or(NodeError::Invalid)?)
            .map_err(|_| NodeError::Unavailable)?;
        let mut c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| NodeError::Unavailable)?;
        sql(c.busy_timeout(std::time::Duration::from_secs(5)))?;
        if sql(c.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0)))? != APP
            || sql(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)))? != 1
        {
            return Err(NodeError::Invalid);
        }
        let expected = Connection::open_in_memory().map_err(|_| NodeError::Unavailable)?;
        sql(expected.execute_batch(LEGACY_DDL))?;
        if schema(&c)? != schema(&expected)? {
            return Err(NodeError::Invalid);
        }
        let integrity: String = sql(c.pragma_query_value(None, "quick_check", |r| r.get(0)))?;
        if integrity != "ok" {
            return Err(NodeError::Unavailable);
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(backup)
            .map_err(|_| NodeError::Unavailable)?;
        let backup_str = backup.to_str().ok_or(NodeError::Invalid)?;
        sql(c.execute("VACUUM INTO ?1", [backup_str]))?;
        std::fs::File::open(backup)
            .and_then(|f| f.sync_all())
            .map_err(|_| NodeError::Unavailable)?;
        std::fs::File::open(backup.parent().ok_or(NodeError::Invalid)?)
            .and_then(|f| f.sync_all())
            .map_err(|_| NodeError::Unavailable)?;
        let saved = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| NodeError::Unavailable)?;
        let check: String = sql(saved.pragma_query_value(None, "integrity_check", |r| r.get(0)))?;
        if check != "ok"
            || schema(&saved)? != schema(&expected)?
            || sql(saved.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0)))? != APP
            || sql(saved.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)))? != 1
        {
            return Err(NodeError::Unavailable);
        }
        drop(saved);
        sql(c.execute("ATTACH DATABASE ?1 AS saved", [backup_str]))?;
        let tx = sql(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
        if schema(&tx)? != schema(&expected)?
            || sql(tx.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0)))? != APP
            || sql(tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)))? != 1
        {
            return Err(NodeError::Conflict);
        }
        // Refuse to migrate if any writer changed either table after backup.
        for table in ["credentials", "challenges"] {
            let q = format!(
                "SELECT EXISTS(SELECT * FROM main.{table} EXCEPT SELECT * FROM saved.{table}) OR EXISTS(SELECT * FROM saved.{table} EXCEPT SELECT * FROM main.{table})"
            );
            if sql(tx.query_row(&q, [], |r| r.get::<_, bool>(0)))? {
                return Err(NodeError::Conflict);
            }
        }
        sql(tx.execute_batch("ALTER TABLE credentials RENAME TO old_credentials; CREATE TABLE credentials (digest BLOB PRIMARY KEY, tenant TEXT NOT NULL, principal TEXT NOT NULL, node_id TEXT NOT NULL, local_id TEXT NOT NULL, public_key TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0, membership_id TEXT NOT NULL, UNIQUE(tenant,principal,node_id)); INSERT INTO credentials SELECT digest,tenant,principal,node_id,local_id,public_key,1,'' FROM old_credentials; DROP TABLE old_credentials; UPDATE challenges SET consumed=1;"))?;
        sql(tx.pragma_update(None, "user_version", VERSION))?;
        sql(tx.commit())?;
        sql(c.execute_batch("DETACH DATABASE saved"))?;
        drop(c);
        Self::open(path)?;
        Ok(())
    }
    pub fn initialize(path: impl AsRef<Path>) -> Result<Self, NodeError> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = path.as_ref();
        if !path.is_absolute() {
            return Err(NodeError::Invalid);
        }
        crate::directory(path.parent().ok_or(NodeError::Invalid)?)
            .map_err(|_| NodeError::Unavailable)?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| NodeError::Unavailable)?;
        let mut c = Connection::open(path).map_err(|_| NodeError::Unavailable)?;
        let tx = sql(c.transaction())?;
        sql(tx.execute_batch(DDL))?;
        sql(tx.pragma_update(None, "application_id", APP))?;
        sql(tx.pragma_update(None, "user_version", VERSION))?;
        sql(tx.commit())?;
        Self::open(path)
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self, NodeError> {
        if !path.as_ref().is_absolute() {
            return Err(NodeError::Invalid);
        }
        let s = Self {
            path: path.as_ref().to_owned(),
        };
        s.connect()?;
        Ok(s)
    }
    fn connect(&self) -> Result<Connection, NodeError> {
        crate::regular_file(&self.path).map_err(|_| NodeError::Unavailable)?;
        crate::check_sidecars(&self.path).map_err(|_| NodeError::Unavailable)?;
        let c =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .map_err(|_| NodeError::Unavailable)?;
        sql(c.busy_timeout(std::time::Duration::from_secs(5)))?;
        if sql(c.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0)))? != APP
            || sql(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)))? != VERSION
        {
            return Err(NodeError::Unavailable);
        }
        let expected = Connection::open_in_memory().map_err(|_| NodeError::Unavailable)?;
        sql(expected.execute_batch(DDL))?;
        if schema(&c)? != schema(&expected)? {
            return Err(NodeError::Unavailable);
        }
        Ok(c)
    }
    /// Caller must authenticate and authorize principal for tenant on every call.
    pub fn challenge(
        &self,
        tenant: &str,
        principal: &str,
        origin: &str,
    ) -> Result<Challenge, NodeError> {
        if [tenant, principal, origin]
            .iter()
            .any(|s| s.is_empty() || s.len() > 512)
        {
            return Err(NodeError::Invalid);
        }
        let mut c = self.connect()?;
        let tx = sql(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let time = now()?;
        sql(tx.execute("DELETE FROM challenges WHERE expires < ?1", [time]))?;
        let count: i64 = sql(tx.query_row(
            "SELECT count(*) FROM challenges WHERE tenant=?1 AND principal=?2 AND consumed=0",
            params![tenant, principal],
            |r| r.get(0),
        ))?;
        if count >= 10 {
            return Err(NodeError::Conflict);
        }
        let challenge = Challenge {
            id: uuid::Uuid::new_v4().to_string(),
            nonce: random_hex(),
            expires_at: time + 60,
        };
        sql(tx.execute("INSERT INTO challenges(id,tenant,principal,origin,nonce,expires) VALUES(?1,?2,?3,?4,?5,?6)",params![challenge.id,tenant,principal,origin,challenge.nonce,challenge.expires_at]))?;
        sql(tx.commit())?;
        Ok(challenge)
    }
    pub fn enroll(
        &self,
        tenant: &str,
        principal: &str,
        origin: &str,
        proof: &EnrollmentProof,
        signature: &str,
        membership_id: &str,
    ) -> Result<(NodeBinding, String), NodeError> {
        if membership_id.is_empty()
            || membership_id.len() > 512
            || proof.version != 1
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
        let mut c = self.connect()?;
        let tx = sql(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let time = now()?;
        let updated=sql(tx.execute("UPDATE challenges SET consumed=1 WHERE id=?1 AND tenant=?2 AND principal=?3 AND origin=?4 AND nonce=?5 AND expires=?6 AND expires>=?7 AND consumed=0",params![proof.challenge_id,tenant,principal,origin,proof.nonce,proof.expires_at,time]))?;
        if updated != 1 {
            return Err(NodeError::Denied);
        }
        let node_id = format!("ed25519:{}", proof.public_key);
        let token = format!("phn1_{}", random_hex());
        let existing: Option<i64> = sql(tx
            .query_row(
                "SELECT revoked FROM credentials WHERE tenant=?1 AND principal=?2 AND node_id=?3",
                params![tenant, principal, node_id],
                |r| r.get(0),
            )
            .optional())?;
        if existing == Some(0) {
            return Err(NodeError::Conflict);
        }
        if existing.is_some() {
            sql(tx.execute(
                "DELETE FROM credentials WHERE tenant=?1 AND principal=?2 AND node_id=?3",
                params![tenant, principal, node_id],
            ))?;
        }
        sql(tx.execute("INSERT INTO credentials(digest,tenant,principal,node_id,local_id,public_key,membership_id) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![digest(&token),tenant,principal,node_id,proof.local_node_id,proof.public_key,membership_id]))?;
        sql(tx.commit())?;
        Ok((
            NodeBinding {
                tenant: tenant.into(),
                principal: principal.into(),
                node_id,
                local_node_id: proof.local_node_id.clone(),
                membership_id: membership_id.into(),
            },
            token,
        ))
    }
    pub fn credential(&self, token: &str) -> Result<NodeBinding, NodeError> {
        if token.len() != 69 || !token.starts_with("phn1_") || hex::decode(&token[5..]).is_err() {
            return Err(NodeError::Denied);
        }
        let c = self.connect()?;
        sql(c.query_row("SELECT tenant,principal,node_id,local_id,membership_id FROM credentials WHERE digest=?1 AND revoked=0",[digest(token)],|r|Ok(NodeBinding{tenant:r.get(0)?,principal:r.get(1)?,node_id:r.get(2)?,local_node_id:r.get(3)?,membership_id:r.get(4)?})).optional())?.ok_or(NodeError::Denied)
    }
    /// Read the exact credential and active inventory in one SQLite snapshot.
    pub fn credential_snapshot(&self, token: &str) -> Result<(NodeBinding, Vec<NodeBinding>), NodeError> {
        if token.len() != 69 || !token.starts_with("phn1_") || hex::decode(&token[5..]).is_err() { return Err(NodeError::Denied); }
        let mut c = self.connect()?;
        let tx = sql(c.transaction())?;
        let current = sql(tx.query_row("SELECT tenant,principal,node_id,local_id,membership_id FROM credentials WHERE digest=?1 AND revoked=0", [digest(token)], |r| Ok(NodeBinding{tenant:r.get(0)?,principal:r.get(1)?,node_id:r.get(2)?,local_node_id:r.get(3)?,membership_id:r.get(4)?})).optional())?.ok_or(NodeError::Denied)?;
        let bindings = {
            let mut statement = sql(tx.prepare("SELECT tenant,principal,node_id,local_id,membership_id FROM credentials WHERE tenant=?1 AND revoked=0 ORDER BY node_id,principal"))?;
            let rows = sql(statement.query_map([&current.tenant], |r| Ok(NodeBinding{tenant:r.get(0)?,principal:r.get(1)?,node_id:r.get(2)?,local_node_id:r.get(3)?,membership_id:r.get(4)?})))?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|NodeError::Unavailable)?
        };
        sql(tx.commit())?;
        Ok((current,bindings))
    }
    /// Find the active binding for dispatch. Callers must also verify that its
    /// membership instance is current before granting any operation.
    pub fn active_binding(&self, tenant: &str, node_id: &str) -> Result<NodeBinding, NodeError> {
        let c = self.connect()?;
        let mut stmt = sql(c.prepare("SELECT tenant,principal,node_id,local_id,membership_id FROM credentials WHERE tenant=?1 AND node_id=?2 AND revoked=0 LIMIT 2"))?;
        let mut rows = sql(stmt.query(params![tenant, node_id]))?;
        let binding = match sql(rows.next())? {
            Some(r) => NodeBinding {
                tenant: sql(r.get(0))?,
                principal: sql(r.get(1))?,
                node_id: sql(r.get(2))?,
                local_node_id: sql(r.get(3))?,
                membership_id: sql(r.get(4))?,
            },
            None => return Err(NodeError::Denied),
        };
        // A node key enrolled by multiple principals is ambiguous.
        if sql(rows.next())?.is_some() {
            return Err(NodeError::Conflict);
        }
        Ok(binding)
    }
    /// Credential-free inventory for an authenticated directory adapter. Each
    /// returned binding still requires a current membership-instance check.
    pub fn active_bindings(&self, tenant: &str) -> Result<Vec<NodeBinding>, NodeError> {
        if tenant.is_empty() || tenant.len() > 512 {
            return Err(NodeError::Invalid);
        }
        let c = self.connect()?;
        let mut statement = sql(c.prepare("SELECT tenant,principal,node_id,local_id,membership_id FROM credentials WHERE tenant=?1 AND revoked=0 ORDER BY node_id,principal"))?;
        let rows = sql(statement.query_map([tenant], |r| {
            Ok(NodeBinding {
                tenant: r.get(0)?,
                principal: r.get(1)?,
                node_id: r.get(2)?,
                local_node_id: r.get(3)?,
                membership_id: r.get(4)?,
            })
        }))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| NodeError::Unavailable)
    }
    pub fn revoke(&self, tenant: &str, principal: &str, node_id: &str) -> Result<(), NodeError> {
        let c = self.connect()?;
        let n=sql(c.execute("UPDATE credentials SET revoked=1 WHERE tenant=?1 AND principal=?2 AND node_id=?3 AND revoked=0",params![tenant,principal,node_id]))?;
        if n != 1 {
            return Err(NodeError::Denied);
        }
        Ok(())
    }
}

fn schema(c: &Connection) -> Result<Vec<(String, String, String)>, NodeError> {
    let mut statement = sql(c.prepare("SELECT type,name,coalesce(sql,'') FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name"))?;
    let rows = sql(statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| NodeError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn migration_backs_up_and_revokes_legacy_credentials() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let dir =
            std::env::temp_dir().join(format!("pharos-node-migration-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("nodes.sqlite");
        let backup = dir.join("before.sqlite");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(LEGACY_DDL).unwrap();
        db.pragma_update(None, "application_id", APP).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        let token = format!("phn1_{}", "ab".repeat(32));
        db.execute("INSERT INTO credentials(digest,tenant,principal,node_id,local_id,public_key) VALUES (?1,'tenant','user','node','local','key')", [digest(&token)]).unwrap();
        drop(db);
        assert!(NodeStore::open(&path).is_err());
        NodeStore::migrate_v1(&path, &backup).unwrap();
        let store = NodeStore::open(&path).unwrap();
        assert!(store.credential(&token).is_err());
        let saved = Connection::open(&backup).unwrap();
        let revoked: i64 = saved
            .query_row("SELECT revoked FROM credentials", [], |r| r.get(0))
            .unwrap();
        assert_eq!(revoked, 0);
        assert_eq!(
            std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(NodeStore::migrate_v1(&path, &backup).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn signed_enrollment_is_single_use_and_revocable_by_owner() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-node-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = NodeStore::initialize(dir.join("nodes.sqlite")).unwrap();
        let challenge = store
            .challenge("tenant-a", "alice", "https://example.test")
            .unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let proof = EnrollmentProof {
            version: 1,
            server_origin: "https://example.test".into(),
            tenant: "tenant-a".into(),
            principal: "alice".into(),
            challenge_id: challenge.id,
            nonce: challenge.nonce,
            expires_at: challenge.expires_at,
            local_node_id: "synthetic-uuid".into(),
            public_key: hex::encode(key.verifying_key().as_bytes()),
        };
        let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
        let mut invalid = proof.clone();
        invalid.public_key = "ff".repeat(32);
        assert!(
            store
                .enroll(
                    "tenant-a",
                    "alice",
                    "https://example.test",
                    &invalid,
                    &signature,
                    "member-instance"
                )
                .is_err()
        );
        let mut forged = proof.clone();
        forged.tenant = "tenant-b".into();
        assert!(
            store
                .enroll(
                    "tenant-b",
                    "alice",
                    "https://example.test",
                    &forged,
                    &signature,
                    "member-instance"
                )
                .is_err()
        );
        assert!(
            store
                .enroll(
                    "tenant-a",
                    "alice",
                    "https://example.test",
                    &proof,
                    &"00".repeat(64),
                    "member-instance"
                )
                .is_err()
        );
        let (binding, token) = store
            .enroll(
                "tenant-a",
                "alice",
                "https://example.test",
                &proof,
                &signature,
                "member-instance",
            )
            .unwrap();
        assert!(
            store
                .enroll(
                    "tenant-a",
                    "alice",
                    "https://example.test",
                    &proof,
                    &signature,
                    "member-instance"
                )
                .is_err()
        );
        assert!(store.revoke("tenant-a", "bob", &binding.node_id).is_err());
        assert_eq!(store.credential(&token).unwrap().node_id, binding.node_id);
        let c = store.connect().unwrap();
        let stored: Vec<u8> = c
            .query_row("SELECT digest FROM credentials", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, Sha256::digest(token.as_bytes()).to_vec());
        for path in [dir.join("nodes.sqlite"), dir.join("nodes.sqlite-wal")] {
            if path.exists() {
                let bytes = std::fs::read(path).unwrap();
                assert!(
                    !bytes
                        .windows(token.len())
                        .any(|window| window == token.as_bytes())
                );
            }
        }

        store.revoke("tenant-a", "alice", &binding.node_id).unwrap();
        assert!(store.credential(&token).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn concurrent_once_expiry_and_independent_user_tenant() {
        use std::{
            os::unix::fs::PermissionsExt,
            sync::{Arc, Barrier},
        };
        let dir = std::env::temp_dir().join(format!("pharos-node-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = Arc::new(NodeStore::initialize(dir.join("nodes.sqlite")).unwrap());
        let key = SigningKey::from_bytes(&[8; 32]);
        let make = |tenant: &str, principal: &str| {
            let c = store
                .challenge(tenant, principal, "https://example.test")
                .unwrap();
            EnrollmentProof {
                version: 1,
                server_origin: "https://example.test".into(),
                tenant: tenant.into(),
                principal: principal.into(),
                challenge_id: c.id,
                nonce: c.nonce,
                expires_at: c.expires_at,
                local_node_id: "synthetic".into(),
                public_key: hex::encode(key.verifying_key().as_bytes()),
            }
        };
        let proof = make("tenant-a", "alice");
        let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
        let barrier = Arc::new(Barrier::new(3));
        let mut workers = Vec::new();
        for _ in 0..2 {
            let store = store.clone();
            let barrier = barrier.clone();
            let proof = proof.clone();
            let signature = signature.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                store.enroll(
                    "tenant-a",
                    "alice",
                    "https://example.test",
                    &proof,
                    &signature,
                    "member-instance",
                )
            }));
        }
        barrier.wait();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        let (alice, alice_token) = results.into_iter().find_map(Result::ok).unwrap();
        let other_tenant = make("tenant-b", "alice");
        let sig = hex::encode(
            key.sign(&other_tenant.canonical_bytes().unwrap())
                .to_bytes(),
        );
        let (_, other_tenant_token) = store
            .enroll(
                "tenant-b",
                "alice",
                "https://example.test",
                &other_tenant,
                &sig,
                "member-instance",
            )
            .unwrap();
        let other_user = make("tenant-a", "bob");
        let sig = hex::encode(key.sign(&other_user.canonical_bytes().unwrap()).to_bytes());
        let (_, other_user_token) = store
            .enroll(
                "tenant-a",
                "bob",
                "https://example.test",
                &other_user,
                &sig,
                "member-instance",
            )
            .unwrap();
        store.revoke("tenant-a", "alice", &alice.node_id).unwrap();
        assert!(store.credential(&alice_token).is_err());
        assert!(store.credential(&other_tenant_token).is_ok());
        assert!(store.credential(&other_user_token).is_ok());
        store.revoke("tenant-b", "alice", &alice.node_id).unwrap();
        assert!(store.credential(&other_tenant_token).is_err());
        assert!(store.credential(&other_user_token).is_ok());
        store.revoke("tenant-a", "bob", &alice.node_id).unwrap();
        assert!(store.credential(&other_user_token).is_err());
        let mut expired = make("tenant-a", "alice");
        expired.expires_at = now().unwrap() - 1;
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE challenges SET expires=?1 WHERE id=?2",
                params![expired.expires_at, expired.challenge_id],
            )
            .unwrap();
        let sig = hex::encode(key.sign(&expired.canonical_bytes().unwrap()).to_bytes());
        assert!(
            store
                .enroll(
                    "tenant-a",
                    "alice",
                    "https://example.test",
                    &expired,
                    &sig,
                    "member-instance"
                )
                .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
#[cfg(feature = "identity")]
pub(crate) use pg_node::{LockedNodeWitness,NodeDiscovery,NodeFenceError};

#[cfg(test)]
mod peer_authorization_tests {
    use super::*;
    fn binding(id: char, local: &str) -> NodeBinding { NodeBinding { tenant:"tenant".into(), principal:"owner".into(), node_id:format!("ed25519:{}", id.to_string().repeat(64)), local_node_id:local.into(), membership_id:"member".into() } }
    #[test]
    fn same_owner_peer_fails_closed_for_ambiguous_or_foreign_bindings() {
        let a=binding('a',"local-a"); let b=binding('b',"local-b");
        assert_eq!(same_owner_peer(&a,&b.node_id,&[a.clone(),b.clone()]).unwrap().node_id,b.node_id);
        assert!(same_owner_peer(&a,&a.node_id,&[a.clone()]).is_err());
        assert!(same_owner_peer(&a,"ed25519:BAD",&[a.clone(),b.clone()]).is_err());
        assert!(same_owner_peer(&a,&b.node_id,&[a.clone()]).is_err());
        let mut foreign=b.clone();foreign.principal="other".into();
        assert!(same_owner_peer(&a,&b.node_id,&[a.clone(),foreign.clone()]).is_err());
        assert!(same_owner_peer(&a,&b.node_id,&[a.clone(),b.clone(),foreign]).is_err());
        let mut stale=b.clone();stale.membership_id="old".into();
        assert!(same_owner_peer(&a,&b.node_id,&[a.clone(),stale]).is_err());
        let mut duplicate=binding('c',"local-b");duplicate.principal="other".into();
        assert!(same_owner_peer(&a,&b.node_id,&[a.clone(),b.clone(),duplicate]).is_err());
        let mut old=a.clone();old.local_node_id="changed".into();
        assert!(same_owner_peer(&a,&b.node_id,&[old,b.clone()]).is_err());
    }
}
