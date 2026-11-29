//! Operator-initialized invitation store. Tokens are returned only once and stored as digests.
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const APP: i64 = 0x5048494e;
const VERSION: i64 = 1;
const DDL: &str = "CREATE TABLE invitations (id TEXT PRIMARY KEY, token_digest BLOB NOT NULL UNIQUE, tenant TEXT NOT NULL, organization TEXT NOT NULL, email TEXT NOT NULL, role TEXT NOT NULL, framework_id TEXT NOT NULL, expires INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('pending','processing','accepted','revoked')));";
#[derive(Debug)]
pub enum InvitationError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
}
#[derive(Clone)]
pub struct InvitationStore {
    path: PathBuf,
}
#[derive(Debug, Clone)]
pub struct Invitation {
    pub id: String,
    pub tenant: String,
    pub organization: String,
    pub email: String,
    pub role: String,
    pub framework_id: String,
    pub expires: i64,
    pub status: String,
}
fn sql<T>(r: rusqlite::Result<T>) -> Result<T, InvitationError> {
    r.map_err(|_| InvitationError::Unavailable)
}
fn time() -> Result<i64, InvitationError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| InvitationError::Unavailable)?
        .as_secs() as i64)
}
fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
fn schema(c: &Connection) -> Result<Vec<(String, String, String)>, InvitationError> {
    let mut s=sql(c.prepare("SELECT type,name,coalesce(sql,'') FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name"))?;
    let rows = sql(s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| InvitationError::Unavailable)
}
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Invitation> {
    Ok(Invitation {
        id: r.get(0)?,
        tenant: r.get(1)?,
        organization: r.get(2)?,
        email: r.get(3)?,
        role: r.get(4)?,
        framework_id: r.get(5)?,
        expires: r.get(6)?,
        status: r.get(7)?,
    })
}
const FIELDS: &str = "id,tenant,organization,email,role,framework_id,expires,status";
impl InvitationStore {
    pub fn initialize(path: impl AsRef<Path>) -> Result<Self, InvitationError> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = path.as_ref();
        if !path.is_absolute() {
            return Err(InvitationError::Invalid);
        }
        crate::directory(path.parent().ok_or(InvitationError::Invalid)?)
            .map_err(|_| InvitationError::Unavailable)?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| InvitationError::Unavailable)?;
        let mut c = Connection::open(path).map_err(|_| InvitationError::Unavailable)?;
        let tx = sql(c.transaction())?;
        sql(tx.execute_batch(DDL))?;
        sql(tx.pragma_update(None, "application_id", APP))?;
        sql(tx.pragma_update(None, "user_version", VERSION))?;
        sql(tx.commit())?;
        drop(c);
        Self::open(path)
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self, InvitationError> {
        if !path.as_ref().is_absolute() {
            return Err(InvitationError::Invalid);
        }
        let s = Self {
            path: path.as_ref().to_owned(),
        };
        s.connect()?;
        Ok(s)
    }
    fn connect(&self) -> Result<Connection, InvitationError> {
        crate::regular_file(&self.path).map_err(|_| InvitationError::Unavailable)?;
        crate::check_sidecars(&self.path).map_err(|_| InvitationError::Unavailable)?;
        let c =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .map_err(|_| InvitationError::Unavailable)?;
        sql(c.busy_timeout(std::time::Duration::from_secs(5)))?;
        if sql(c.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0)))? != APP
            || sql(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)))? != VERSION
        {
            return Err(InvitationError::Unavailable);
        }
        let expected = Connection::open_in_memory().map_err(|_| InvitationError::Unavailable)?;
        sql(expected.execute_batch(DDL))?;
        if schema(&c)? != schema(&expected)? {
            return Err(InvitationError::Unavailable);
        }
        Ok(c)
    }
    /// All identifiers and role are selected by the authenticated caller, not the invitee.
    pub fn create(
        &self,
        tenant: &str,
        organization: &str,
        email: &str,
        role: &str,
        framework_id: &str,
    ) -> Result<(Invitation, String), InvitationError> {
        if [tenant, organization, framework_id]
            .iter()
            .any(|s| s.is_empty() || s.len() > 512)
            || !matches!(role, "member" | "admin")
            || email.len() > 254
            || email.len() < 3
            || !email.is_ascii()
            || email != email.to_ascii_lowercase()
            || !email.contains('@')
            || email
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(InvitationError::Invalid);
        }
        let mut random = [0u8; 32];
        OsRng.fill_bytes(&mut random);
        let token = format!("phi1_{}", hex::encode(random));
        let invitation = Invitation {
            id: uuid::Uuid::new_v4().to_string(),
            tenant: tenant.into(),
            organization: organization.into(),
            email: email.into(),
            role: role.into(),
            framework_id: framework_id.into(),
            expires: time()? + 24 * 60 * 60,
            status: "pending".into(),
        };
        let mut c = self.connect()?;
        let tx = sql(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let count:i64=sql(tx.query_row("SELECT count(*) FROM invitations WHERE tenant=?1 AND status IN ('pending','processing') AND expires>=?2",params![tenant,time()?],|r|r.get(0)))?;
        if count >= 100 {
            return Err(InvitationError::Conflict);
        }
        sql(tx.execute(
            "INSERT INTO invitations VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'pending')",
            params![
                invitation.id,
                digest(&token),
                tenant,
                organization,
                email,
                role,
                framework_id,
                invitation.expires
            ],
        ))?;
        sql(tx.commit())?;
        Ok((invitation, token))
    }
    pub fn list(&self, tenant: &str) -> Result<Vec<Invitation>, InvitationError> {
        let c = self.connect()?;
        let q =
            format!("SELECT {FIELDS} FROM invitations WHERE tenant=?1 ORDER BY expires DESC,id");
        let mut s = sql(c.prepare(&q))?;
        let rows = sql(s.query_map([tenant], row))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| InvitationError::Unavailable)
    }
    pub fn lookup(&self, token: &str) -> Result<Invitation, InvitationError> {
        if token.len() != 69 || !token.starts_with("phi1_") || hex::decode(&token[5..]).is_err() {
            return Err(InvitationError::Denied);
        }
        let c = self.connect()?;
        let q = format!("SELECT {FIELDS} FROM invitations WHERE token_digest=?1");
        sql(c.query_row(&q, [digest(token)], row).optional())?.ok_or(InvitationError::Denied)
    }
    /// Claim before signup: concurrent or lost-response attempts never create a second account.
    /// A processing invitation may only be resumed by the authenticated matching account.
    pub fn claim(&self, token: &str) -> Result<Invitation, InvitationError> {
        let mut c = self.connect()?;
        let tx = sql(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let q = format!("SELECT {FIELDS} FROM invitations WHERE token_digest=?1");
        let mut item = sql(tx.query_row(&q, [digest(token)], row).optional())?
            .ok_or(InvitationError::Denied)?;
        if item.status != "pending" || item.expires < time()? {
            return Err(InvitationError::Conflict);
        }
        sql(tx.execute(
            "UPDATE invitations SET status='processing' WHERE id=?1",
            [&item.id],
        ))?;
        sql(tx.commit())?;
        item.status = "processing".into();
        Ok(item)
    }
    pub fn finish(&self, id: &str) -> Result<(), InvitationError> {
        let c = self.connect()?;
        let n = sql(c.execute(
            "UPDATE invitations SET status='accepted' WHERE id=?1 AND status='processing'",
            params![id],
        ))?;
        if n != 1 {
            return Err(InvitationError::Conflict);
        }
        Ok(())
    }
    pub fn revoke(&self, tenant: &str, id: &str) -> Result<(), InvitationError> {
        let c = self.connect()?;
        let n=sql(c.execute("UPDATE invitations SET status='revoked' WHERE id=?1 AND tenant=?2 AND status='pending'",params![id,tenant]))?;
        if n != 1 {
            return Err(InvitationError::Denied);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn claims_are_single_use_expiring_and_revocable() {
        let dir = std::env::temp_dir().join(format!("pharos-invite-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("invites.sqlite");
        let store = InvitationStore::initialize(&path).unwrap();
        let (invite, token) = store
            .create(
                "tenant-a",
                "org-a",
                "bob@example.test",
                "member",
                "framework-id",
            )
            .unwrap();
        assert_eq!(store.lookup(&token).unwrap().email, "bob@example.test");
        assert!(store.revoke("tenant-b", &invite.id).is_err());
        assert_eq!(store.claim(&token).unwrap().status, "processing");
        assert!(store.claim(&token).is_err());
        assert!(store.revoke("tenant-a", &invite.id).is_err());
        store.finish(&invite.id).unwrap();
        assert!(store.claim(&token).is_err());
        let (revoked, token2) = store
            .create(
                "tenant-a",
                "org-a",
                "other@example.test",
                "admin",
                "framework-2",
            )
            .unwrap();
        store.revoke("tenant-a", &revoked.id).unwrap();
        assert!(store.claim(&token2).is_err());
        let (expired, token3) = store
            .create(
                "tenant-a",
                "org-a",
                "late@example.test",
                "member",
                "framework-3",
            )
            .unwrap();
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE invitations SET expires=0 WHERE id=?1",
                [&expired.id],
            )
            .unwrap();
        assert!(store.claim(&token3).is_err());
        let bytes = std::fs::read(&path).unwrap();
        for secret in [token, token2, token3] {
            assert!(!bytes.windows(secret.len()).any(|x| x == secret.as_bytes()));
        }
        assert!(
            store
                .create(
                    "tenant-a",
                    "org-a",
                    "x@example.test",
                    "owner",
                    "framework-4"
                )
                .is_err()
        );
        let (_, concurrent_token) = store
            .create(
                "tenant-a",
                "org-a",
                "race@example.test",
                "member",
                "framework-5",
            )
            .unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let store = store.clone();
                let token = concurrent_token.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    store.claim(&token).is_ok()
                })
            })
            .collect();
        barrier.wait();
        assert_eq!(
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .filter(|ok| *ok)
                .count(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
