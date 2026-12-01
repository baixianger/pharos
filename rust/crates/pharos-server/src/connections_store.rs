//! Tenant-scoped provider credentials. Identity is established by the HTTP
//! verifier before insertion; a stored verification is historical, not health.
use crate::{TenantRuntime, webhooks_store::WebhookSecretKey};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

const APP: i64 = 0x5048434e;
const SCHEMA: &str = "CREATE TABLE connections(id TEXT PRIMARY KEY, tenant TEXT NOT NULL, provider TEXT NOT NULL, identity TEXT NOT NULL, nonce BLOB NOT NULL, ciphertext BLOB NOT NULL, created_at INTEGER NOT NULL, revoked_at INTEGER) STRICT;";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub id: String,
    pub provider: String,
    pub identity: serde_json::Value,
    pub created_at: i64,
    pub revoked: bool,
}
pub struct ConnectionsStore {
    db: Connection,
    tenant: String,
    key: Zeroizing<[u8; 32]>,
}
impl ConnectionsStore {
    pub fn open(rt: &TenantRuntime, host_key: &WebhookSecretKey) -> Result<Self, ()> {
        rt.open_database().map_err(|_| ())?;
        let path = rt
            .model_keys_db_path()
            .with_file_name("connections.sqlite3");
        Self::open_path(&path, rt.id().as_str(), host_key)
    }
    fn open_path(path: &Path, tenant: &str, host_key: &WebhookSecretKey) -> Result<Self, ()> {
        if !path.is_absolute() || tenant.is_empty() || tenant.chars().any(char::is_control) {
            return Err(());
        }
        if !path.exists() {
            match crate::create_db(path, APP, 1, SCHEMA) {
                Ok(()) => (),
                Err(crate::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(_) => return Err(()),
            }
        }
        crate::regular_file(path).map_err(|_| ())?;
        crate::check_sidecars(path).map_err(|_| ())?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| ())?;
        db.busy_timeout(Duration::from_secs(5)).map_err(|_| ())?;
        let app: i64 = db
            .pragma_query_value(None, "application_id", |r| r.get(0))
            .map_err(|_| ())?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|_| ())?;
        if app != APP || version != 1 {
            return Err(());
        }
        let schema: String = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='connections'",
                [],
                |r| r.get(0),
            )
            .map_err(|_| ())?;
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )
            .map_err(|_| ())?;
        if count != 1 || schema.trim_end_matches(';') != SCHEMA.trim_end_matches(';') {
            return Err(());
        }
        db.pragma_update(None, "secure_delete", true)
            .map_err(|_| ())?;
        let mut h = Sha256::new();
        h.update(b"pharos-provider-connection-key-v1\0");
        h.update(host_key.key_bytes());
        Ok(Self {
            db,
            tenant: tenant.into(),
            key: Zeroizing::new(h.finalize().into()),
        })
    }
    fn aad(&self, id: &str, provider: &str, identity: &str) -> Vec<u8> {
        format!(
            "pharos-provider-v1\0{}\0{}\0{}\0{}",
            self.tenant, id, provider, identity
        )
        .into_bytes()
    }
    /// Call only after provider verification; never include a credential in identity.
    pub fn insert(
        &mut self,
        provider: &str,
        identity: &serde_json::Value,
        secret: &str,
        now: i64,
    ) -> Result<ConnectionInfo, ()> {
        if !matches!(provider, "github" | "linear")
            || secret.is_empty()
            || secret.len() > 4096
            || secret.chars().any(char::is_control)
        {
            return Err(());
        }
        let identity = identity.to_string();
        if identity.len() > 8192 {
            return Err(());
        }
        let id = format!("con_{}", Uuid::new_v4().simple());
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| ())?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &self.aad(&id, provider, &identity),
                },
            )
            .map_err(|_| ())?;
        self.db
            .execute(
                "INSERT INTO connections VALUES(?1,?2,?3,?4,?5,?6,?7,NULL)",
                params![
                    id,
                    self.tenant,
                    provider,
                    identity,
                    nonce.to_vec(),
                    ciphertext,
                    now
                ],
            )
            .map_err(|_| ())?;
        Ok(ConnectionInfo {
            id,
            provider: provider.into(),
            identity: serde_json::from_str(&identity).map_err(|_| ())?,
            created_at: now,
            revoked: false,
        })
    }
    pub fn list(&self) -> Result<Vec<ConnectionInfo>, ()> {
        let mut st=self.db.prepare("SELECT id,provider,identity,created_at,revoked_at FROM connections WHERE tenant=?1 ORDER BY created_at,id").map_err(|_| ())?;
        let rows = st
            .query_map(params![self.tenant], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })
            .map_err(|_| ())?;
        rows.map(|r| {
            let (id, provider, identity, created_at, revoked) = r.map_err(|_| ())?;
            let parsed: serde_json::Value = serde_json::from_str(&identity).map_err(|_| ())?;
            if !parsed.is_object() || (!matches!(provider.as_str(), "github" | "linear")) {
                return Err(());
            }
            if revoked.is_none() {
                self.load(&id)?;
            }
            Ok(ConnectionInfo {
                id,
                provider,
                identity: parsed,
                created_at,
                revoked: revoked.is_some(),
            })
        })
        .collect()
    }
    pub fn load(&self, id: &str) -> Result<(String, Zeroizing<String>), ()> {
        let (provider,identity,nonce,ct):(String,String,Vec<u8>,Vec<u8>)=self.db.query_row("SELECT provider,identity,nonce,ciphertext FROM connections WHERE tenant=?1 AND id=?2 AND revoked_at IS NULL",params![self.tenant,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|_| ())?.ok_or(())?;
        if nonce.len() != 12 {
            return Err(());
        }
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| ())?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ct,
                        aad: &self.aad(id, &provider, &identity),
                    },
                )
                .map_err(|_| ())?,
        );
        Ok((
            provider,
            Zeroizing::new(String::from_utf8(plain.to_vec()).map_err(|_| ())?),
        ))
    }
    /// Serialize an admitted effect with local revocation. Keep the guard alive
    /// until the inbox commits; an already revoked credential cannot enter.
    pub fn admission_guard(&self, id: &str) -> Result<ConnectionAdmission<'_>, ()> {
        self.db.execute_batch("BEGIN IMMEDIATE").map_err(|_| ())?;
        let active = self
            .db
            .query_row(
                "SELECT count(*) FROM connections WHERE tenant=?1 AND id=?2 AND revoked_at IS NULL",
                params![self.tenant, id],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|_| ());
        if active != Ok(1) {
            let _ = self.db.execute_batch("ROLLBACK");
            return Err(());
        }
        Ok(ConnectionAdmission { store: self })
    }
    pub fn revoke(&mut self, id: &str, now: i64) -> Result<bool, ()> {
        Ok(self.db.execute("UPDATE connections SET revoked_at=?3,nonce=x'',ciphertext=x'' WHERE tenant=?1 AND id=?2 AND revoked_at IS NULL",params![self.tenant,id,now]).map_err(|_| ())? == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_is_encrypted_tenant_bound_and_revoke_removes_access() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connection.sqlite3");
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-for-test");
        let mut a = ConnectionsStore::open_path(&path, "tenant-a", &key).unwrap();
        let secret = "private-test-credential-never-in-plaintext";
        let info = a
            .insert(
                "linear",
                &serde_json::json!({"organizationId":"org"}),
                secret,
                1,
            )
            .unwrap();
        assert_eq!(&*a.load(&info.id).unwrap().1, secret);
        assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains(secret));
        let b = ConnectionsStore::open_path(&path, "tenant-b", &key).unwrap();
        assert!(b.load(&info.id).is_err());
        assert!(!format!("{:?}", a.list().unwrap()).contains(secret));
        assert!(a.revoke(&info.id, 2).unwrap());
        assert!(a.load(&info.id).is_err());
        assert!(!a.revoke(&info.id, 3).unwrap());
        assert!(a.list().unwrap()[0].revoked);
        let tampered = a
            .insert("github", &serde_json::json!({"repositoryId":1}), secret, 4)
            .unwrap();
        a.db.execute(
            "UPDATE connections SET identity=?2 WHERE id=?1",
            params![tampered.id, r#"{"repositoryId":2}"#],
        )
        .unwrap();
        assert!(a.load(&tampered.id).is_err());
        assert!(a.list().is_err());
    }
    #[test]
    fn altered_schema_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connection.sqlite3");
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-for-test");
        {
            let store = ConnectionsStore::open_path(&path, "tenant", &key).unwrap();
            store
                .db
                .execute_batch("CREATE TABLE unexpected(value TEXT)")
                .unwrap();
        }
        assert!(ConnectionsStore::open_path(&path, "tenant", &key).is_err());
    }
}

/// Holds the SQLite writer lock while a connection-authorized effect commits.
pub struct ConnectionAdmission<'a> {
    store: &'a ConnectionsStore,
}
impl Drop for ConnectionAdmission<'_> {
    fn drop(&mut self) {
        let _ = self.store.db.execute_batch("ROLLBACK");
    }
}
