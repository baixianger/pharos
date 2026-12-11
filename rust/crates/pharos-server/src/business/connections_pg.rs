//! PostgreSQL provider-connection store. Secrets are sealed with AES-256-GCM
//! under a key derived from the host secret, with backend-specific AAD.
use crate::{
    TenantId,
    identity::PgIdentityStore,
    webhooks_store::WebhookSecretKey,
};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value as SeaValue,
};
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const CONNECTION_KEY_DOMAIN: &[u8] = b"pharos-provider-connection-key-v1\0";
const AAD_DOMAIN: &[u8] = b"pharos-provider-v1\0";

#[derive(Clone, Debug)]
pub struct PgConnectionInfo {
    pub id: String,
    pub provider: String,
    pub identity: Value,
    pub created_at_ms: i64,
    pub revoked: bool,
}

pub struct PgConnectionsStore {
    db: DatabaseConnection,
    tenant: String,
    key: Zeroizing<[u8; 32]>,
}
fn stmt(sql: &'static str, values: Vec<SeaValue>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s != "." && s != ".." && !s.chars().any(char::is_control)
}
impl PgConnectionsStore {
    pub async fn open(
        identity: &PgIdentityStore,
        tenant: &TenantId,
        host_key: &WebhookSecretKey,
    ) -> Result<Self, ()> {
        let (database, owner, app, nonce) =
            crate::control::initializer::checked_identity(identity).await.map_err(|_| ())?;
        let db = identity.database();
        let row = db
            .query_one_raw(stmt(
                "SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_connections.manifest",
                vec![],
            ))
            .await
            .map_err(|_| ())?
            .ok_or(())?;
        let format: i32 = row.try_get("", "format_version").map_err(|_| ())?;
        let nonce_db: String = row.try_get("", "nonce").map_err(|_| ())?;
        let database_db: String = row.try_get("", "identity_database").map_err(|_| ())?;
        let owner_db: String = row.try_get("", "owner_role").map_err(|_| ())?;
        let app_db: String = row.try_get("", "app_role").map_err(|_| ())?;
        if format != 1
            || nonce_db != nonce
            || database_db != database
            || owner_db != owner
            || app_db != app
        {
            return Err(());
        }
        let mut hasher = Sha256::new();
        hasher.update(CONNECTION_KEY_DOMAIN);
        hasher.update(host_key.key_bytes());
        Ok(Self {
            db,
            tenant: tenant.as_str().to_owned(),
            key: Zeroizing::new(hasher.finalize().into()),
        })
    }
    /// `jsonb` normalises object key order, so identity text is not stable
    /// enough to bind into the AAD; the secret is bound to tenant, id and
    /// provider instead.
    fn aad(&self, id: &str, provider: &str) -> Vec<u8> {
        let mut aad = AAD_DOMAIN.to_vec();
        for part in [self.tenant.as_str(), id, provider] {
            aad.extend_from_slice(part.as_bytes());
            aad.push(0);
        }
        aad
    }
    fn decrypt(
        &self,
        id: &str,
        provider: &str,
        identity: &str,
        nonce: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<String>, ()> {
        if nonce.len() != 12 {
            return Err(());
        }
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| ())?;
        let plain = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload { msg: ciphertext, aad: &self.aad(id, provider) },
            )
            .map_err(|_| ())?;
        Ok(Zeroizing::new(String::from_utf8(plain).map_err(|_| ())?))
    }
    pub async fn insert(
        &self,
        provider: &str,
        identity: &Value,
        secret: &str,
        now_ms: i64,
    ) -> Result<PgConnectionInfo, ()> {
        if !matches!(provider, "github" | "linear")
            || secret.is_empty()
            || secret.len() > 4096
            || secret.chars().any(char::is_control)
            || !identity.is_object()
            || identity.to_string().len() > 8192
            || now_ms <= 0
        {
            return Err(());
        }
        let id = format!("con_{}", uuid::Uuid::new_v4().simple());
        let identity_text = identity.to_string();
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| ())?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &self.aad(&id, provider),
                },
            )
            .map_err(|_| ())?;
        self.db
            .execute_raw(stmt(
                "INSERT INTO pharos_connections.connections(tenant,id,provider,identity,nonce,ciphertext,created_at) VALUES($1,$2,$3,$4::jsonb,$5,$6,to_timestamp($7::double precision/1000.0))",
                vec![
                    self.tenant.clone().into(),
                    id.clone().into(),
                    provider.into(),
                    identity_text.into(),
                    nonce.to_vec().into(),
                    ciphertext.into(),
                    now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| ())?;
        Ok(PgConnectionInfo { id, provider: provider.into(), identity: identity.clone(), created_at_ms: now_ms, revoked: false })
    }
    pub async fn list(&self) -> Result<Vec<PgConnectionInfo>, ()> {
        let rows = self
            .db
            .query_all_raw(stmt(
                "SELECT id,provider,identity::text AS identity,floor(extract(epoch FROM created_at)*1000)::bigint AS created_ms,revoked_at IS NOT NULL AS revoked FROM pharos_connections.connections WHERE tenant=$1 ORDER BY created_at,id",
                vec![self.tenant.clone().into()],
            ))
            .await
            .map_err(|_| ())?;
        let mut out = Vec::new();
        for row in rows {
            let id: String = row.try_get("", "id").map_err(|_| ())?;
            let provider: String = row.try_get("", "provider").map_err(|_| ())?;
            let identity_text: String = row.try_get("", "identity").map_err(|_| ())?;
            let created_ms: i64 = row.try_get("", "created_ms").map_err(|_| ())?;
            let revoked: bool = row.try_get("", "revoked").map_err(|_| ())?;
            let identity: Value = serde_json::from_str(&identity_text).map_err(|_| ())?;
            if !identity.is_object() || !matches!(provider.as_str(), "github" | "linear") {
                return Err(());
            }
            if !revoked {
                let sealed = self
                    .db
                    .query_one_raw(stmt(
                        "SELECT nonce,ciphertext FROM pharos_connections.connections WHERE tenant=$1 AND id=$2 AND revoked_at IS NULL",
                        vec![self.tenant.clone().into(), id.clone().into()],
                    ))
                    .await
                    .map_err(|_| ())?
                    .ok_or(())?;
                let nonce: Vec<u8> = sealed.try_get("", "nonce").map_err(|_| ())?;
                let ciphertext: Vec<u8> = sealed.try_get("", "ciphertext").map_err(|_| ())?;
                self.decrypt(&id, &provider, &identity_text, &nonce, &ciphertext)?;
            }
            out.push(PgConnectionInfo { id, provider, identity, created_at_ms: created_ms, revoked });
        }
        Ok(out)
    }
    pub async fn load(&self, id: &str) -> Result<(String, Zeroizing<String>), ()> {
        if !valid_id(id) {
            return Err(());
        }
        let row = self
            .db
            .query_one_raw(stmt(
                "SELECT provider,identity::text AS identity,nonce,ciphertext FROM pharos_connections.connections WHERE tenant=$1 AND id=$2 AND revoked_at IS NULL",
                vec![self.tenant.clone().into(), id.into()],
            ))
            .await
            .map_err(|_| ())?
            .ok_or(())?;
        let provider: String = row.try_get("", "provider").map_err(|_| ())?;
        let identity: String = row.try_get("", "identity").map_err(|_| ())?;
        let nonce: Vec<u8> = row.try_get("", "nonce").map_err(|_| ())?;
        let ciphertext: Vec<u8> = row.try_get("", "ciphertext").map_err(|_| ())?;
        let secret = self.decrypt(id, &provider, &identity, &nonce, &ciphertext)?;
        Ok((provider, secret))
    }
    pub async fn revoke(&self, id: &str, now_ms: i64) -> Result<bool, ()> {
        if !valid_id(id) || now_ms <= 0 {
            return Err(());
        }
        let changed = self
            .db
            .execute_raw(stmt(
                "UPDATE pharos_connections.connections SET revoked_at=to_timestamp($3::double precision/1000.0),nonce=''::bytea,ciphertext=''::bytea WHERE tenant=$1 AND id=$2 AND revoked_at IS NULL",
                vec![self.tenant.clone().into(), id.into(), now_ms.into()],
            ))
            .await
            .map_err(|_| ())?
            .rows_affected();
        Ok(changed == 1)
    }
}
