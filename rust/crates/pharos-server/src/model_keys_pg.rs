//! Tenant model keys on the checked PostgreSQL identity pool.
//! Secrets are AES-256-GCM sealed with the host key and a backend-specific AAD;
//! revocation overwrites the ciphertext instead of leaving it hidden.
use crate::identity::PgIdentityStore;
use crate::model_keys_store::{
    month_of, KeySummary, ModelKeyEncryptionKey, ModelKeysError, Plan, TenantModelKey, Usage,
};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DbBackend, Statement, TransactionTrait, Value,
};
use rand::{RngCore, rngs::OsRng};
use zeroize::Zeroizing;

const MAX_KEYS_PER_TENANT: i64 = 10;
const MAX_KEY_BYTES: usize = 4096;

type Res<T> = std::result::Result<T, ModelKeysError>;

fn stmt(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
fn plain(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn aad(tenant: &str, key_id: &str, provider: &str) -> Vec<u8> {
    format!("pharos-pg-model-key-v1\0{tenant}\0{key_id}\0{provider}").into_bytes()
}

pub struct PgModelKeysStore {
    identity: PgIdentityStore,
    key: ModelKeyEncryptionKey,
}
impl PgModelKeysStore {
    /// Validate the manifest and the four relations before any secret is read.
    pub async fn open(identity: &PgIdentityStore, key: ModelKeyEncryptionKey) -> Res<Self> {
        let (database, owner, app, nonce) = crate::control::initializer::checked_identity(identity)
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        let db = identity.database();
        for relation in [
            "pharos_model_keys.manifest",
            "pharos_model_keys.keys",
            "pharos_model_keys.usage",
            "pharos_model_keys.plans",
        ] {
            let row = db
                .query_one_raw(stmt(
                    "SELECT to_regclass($1) IS NOT NULL AS value",
                    vec![relation.into()],
                ))
                .await
                .map_err(|_| ModelKeysError::Unavailable)?
                .ok_or(ModelKeysError::Unavailable)?;
            if !row
                .try_get::<bool>("", "value")
                .map_err(|_| ModelKeysError::Unavailable)?
            {
                return Err(ModelKeysError::Unavailable);
            }
        }
        let row = db
            .query_one_raw(stmt(
                "SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_model_keys.manifest",
                vec![],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?
            .ok_or(ModelKeysError::Unavailable)?;
        let version: i32 = row.try_get("", "format_version").map_err(|_| ModelKeysError::Unavailable)?;
        let actual: (String, String, String, String) = (
            row.try_get("", "identity_database").map_err(|_| ModelKeysError::Unavailable)?,
            row.try_get("", "owner_role").map_err(|_| ModelKeysError::Unavailable)?,
            row.try_get("", "app_role").map_err(|_| ModelKeysError::Unavailable)?,
            row.try_get("", "nonce").map_err(|_| ModelKeysError::Unavailable)?,
        );
        if version != 1 || actual != (database, owner, app, nonce) {
            return Err(ModelKeysError::Unavailable);
        }
        Ok(Self { identity: identity.clone(), key })
    }

    fn cipher(&self) -> Res<Aes256Gcm> {
        Aes256Gcm::new_from_slice(self.key.bytes()).map_err(|_| ModelKeysError::Unavailable)
    }

    pub async fn put_key(
        &self,
        tenant: &str,
        provider: &str,
        label: &str,
        secret: &str,
        created_by: &str,
        now_ms: i64,
    ) -> Res<String> {
        if !plain(tenant, 256)
            || !plain(provider, 64)
            || !plain(label, 128)
            || !plain(created_by, 512)
            || secret.is_empty()
            || secret.len() > MAX_KEY_BYTES
            || secret.chars().any(char::is_control)
        {
            return Err(ModelKeysError::Invalid("key fields"));
        }
        let key_id = format!("mk_{}", uuid::Uuid::new_v4().simple());
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let ciphertext = self
            .cipher()?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload { msg: secret.as_bytes(), aad: &aad(tenant, &key_id, provider) },
            )
            .map_err(|_| ModelKeysError::Unavailable)?;
        let tx = self.identity.database().begin().await.map_err(|_| ModelKeysError::Unavailable)?;
        let active = tx
            .query_one_raw(stmt(
                "SELECT count(*) AS value FROM pharos_model_keys.keys WHERE tenant_id=$1 AND revoked_at IS NULL",
                vec![tenant.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?
            .ok_or(ModelKeysError::Unavailable)?
            .try_get::<i64>("", "value")
            .map_err(|_| ModelKeysError::Unavailable)?;
        if active >= MAX_KEYS_PER_TENANT {
            let _ = tx.rollback().await;
            return Err(ModelKeysError::Limit);
        }
        let inserted = tx
            .execute_raw(stmt(
                "INSERT INTO pharos_model_keys.keys(tenant_id,key_id,provider,label,nonce,ciphertext,created_by,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
                vec![
                    tenant.into(),
                    key_id.clone().into(),
                    provider.into(),
                    label.into(),
                    nonce.to_vec().into(),
                    ciphertext.into(),
                    created_by.into(),
                    now_ms.into(),
                ],
            ))
            .await;
        match inserted {
            Ok(_) => tx.commit().await.map_err(|_| ModelKeysError::Unavailable)?,
            Err(_) => {
                let _ = tx.rollback().await;
                return Err(ModelKeysError::Unavailable);
            }
        }
        Ok(key_id)
    }

    pub async fn list_keys(&self, tenant: &str) -> Res<Vec<KeySummary>> {
        if !plain(tenant, 256) {
            return Err(ModelKeysError::Invalid("tenant"));
        }
        let rows = self
            .identity
            .database()
            .query_all_raw(stmt(
                "SELECT key_id,provider,label,created_at,revoked_at FROM pharos_model_keys.keys WHERE tenant_id=$1 ORDER BY created_at,key_id",
                vec![tenant.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        rows.iter()
            .map(|row| {
                Ok(KeySummary {
                    key_id: row.try_get("", "key_id").map_err(|_| ModelKeysError::Unavailable)?,
                    provider: row.try_get("", "provider").map_err(|_| ModelKeysError::Unavailable)?,
                    label: row.try_get("", "label").map_err(|_| ModelKeysError::Unavailable)?,
                    created_at: row.try_get("", "created_at").map_err(|_| ModelKeysError::Unavailable)?,
                    revoked: row
                        .try_get::<Option<i64>>("", "revoked_at")
                        .map_err(|_| ModelKeysError::Unavailable)?
                        .is_some(),
                })
            })
            .collect()
    }

    pub async fn revoke_key(&self, tenant: &str, key_id: &str, now_ms: i64) -> Res<()> {
        if !plain(tenant, 256) || !plain(key_id, 256) {
            return Err(ModelKeysError::Invalid("key id"));
        }
        let changed = self
            .identity
            .database()
            .execute_raw(stmt(
                "UPDATE pharos_model_keys.keys SET revoked_at=$3,ciphertext=''::bytea WHERE tenant_id=$1 AND key_id=$2 AND revoked_at IS NULL",
                vec![tenant.into(), key_id.into(), now_ms.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?
            .rows_affected();
        if changed != 1 {
            return Err(ModelKeysError::NotFound);
        }
        Ok(())
    }

    pub async fn load_key(&self, tenant: &str, key_id: &str) -> Res<(String, TenantModelKey)> {
        if !plain(tenant, 256) || !plain(key_id, 256) {
            return Err(ModelKeysError::NotFound);
        }
        let row = self
            .identity
            .database()
            .query_one_raw(stmt(
                "SELECT provider,nonce,ciphertext FROM pharos_model_keys.keys WHERE tenant_id=$1 AND key_id=$2 AND revoked_at IS NULL",
                vec![tenant.into(), key_id.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?
            .ok_or(ModelKeysError::NotFound)?;
        let provider: String = row.try_get("", "provider").map_err(|_| ModelKeysError::Unavailable)?;
        let nonce: Vec<u8> = row.try_get("", "nonce").map_err(|_| ModelKeysError::Unavailable)?;
        let ciphertext: Vec<u8> = row.try_get("", "ciphertext").map_err(|_| ModelKeysError::Unavailable)?;
        if nonce.len() != 12 {
            return Err(ModelKeysError::Unavailable);
        }
        let plaintext = Zeroizing::new(
            self.cipher()?
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload { msg: &ciphertext, aad: &aad(tenant, key_id, &provider) },
                )
                .map_err(|_| ModelKeysError::Unavailable)?,
        );
        let secret = String::from_utf8(plaintext.to_vec()).map_err(|_| ModelKeysError::Unavailable)?;
        Ok((provider, TenantModelKey::from_secret(secret)))
    }

    /// The caller's tenant role, read only when the tenant lifecycle is ready.
    pub async fn role(&self, tenant: &str, principal: &str) -> Res<Option<String>> {
        if !plain(tenant, 256) || !plain(principal, 512) {
            return Err(ModelKeysError::Invalid("role lookup"));
        }
        let row = self
            .identity
            .database()
            .query_one_raw(stmt(
                "SELECT m.role FROM pharos_identity.member m JOIN pharos_control.tenant_mappings t ON m.\"organizationId\"=t.organization_id JOIN pharos_business.tenant_lifecycle l ON l.tenant_id=t.tenant_id AND l.organization_id=t.organization_id WHERE t.tenant_id=$1 AND m.\"userId\"=$2 AND l.state='ready' LIMIT 2",
                vec![tenant.into(), principal.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        Ok(row.and_then(|row| row.try_get::<String>("", "role").ok()))
    }

    pub async fn plan(&self, tenant: &str) -> Res<Plan> {
        if !plain(tenant, 256) {
            return Err(ModelKeysError::Invalid("tenant"));
        }
        let row = self
            .identity
            .database()
            .query_one_raw(stmt(
                "SELECT plan FROM pharos_model_keys.plans WHERE tenant_id=$1",
                vec![tenant.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        Ok(match row.and_then(|row| row.try_get::<String>("", "plan").ok()).as_deref() {
            Some("paid") => Plan::Paid,
            _ => Plan::Free,
        })
    }

    /// Add one turn to the tenant's current month. Runs/tokens stay zero until
    /// the provider reports them; the published usage view only exposes turns.
    pub async fn record_turn(&self, tenant: &str, now_ms: i64, input_tokens: i64, output_tokens: i64) -> Res<()> {
        if !plain(tenant, 256) || input_tokens < 0 || output_tokens < 0 {
            return Err(ModelKeysError::Invalid("tenant"));
        }
        self.identity
            .database()
            .execute_raw(stmt(
                "INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) VALUES($1,$2,0,1,$3,$4) ON CONFLICT(tenant_id,month) DO UPDATE SET turns=pharos_model_keys.usage.turns+1, input_tokens=pharos_model_keys.usage.input_tokens+EXCLUDED.input_tokens, output_tokens=pharos_model_keys.usage.output_tokens+EXCLUDED.output_tokens",
                vec![tenant.into(), month_of(now_ms).into(), input_tokens.into(), output_tokens.into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        Ok(())
    }

    pub async fn usage(&self, tenant: &str, now_ms: i64) -> Res<Usage> {
        if !plain(tenant, 256) {
            return Err(ModelKeysError::Invalid("tenant"));
        }
        let row = self
            .identity
            .database()
            .query_one_raw(stmt(
                "SELECT runs,turns,input_tokens,output_tokens FROM pharos_model_keys.usage WHERE tenant_id=$1 AND month=$2",
                vec![tenant.into(), month_of(now_ms).into()],
            ))
            .await
            .map_err(|_| ModelKeysError::Unavailable)?;
        let Some(row) = row else { return Ok(Usage::default()) };
        Ok(Usage {
            runs: row.try_get::<i64>("", "runs").map_err(|_| ModelKeysError::Unavailable)? as u64,
            turns: row.try_get::<i64>("", "turns").map_err(|_| ModelKeysError::Unavailable)? as u64,
            input_tokens: row.try_get::<i64>("", "input_tokens").map_err(|_| ModelKeysError::Unavailable)? as u64,
            output_tokens: row.try_get::<i64>("", "output_tokens").map_err(|_| ModelKeysError::Unavailable)? as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aad_is_backend_specific_and_fields_cannot_collide() {
        let a = aad("tenant-a", "mk_1", "opencode-go");
        let b = aad("tenant-a", "mk_1", "openai");
        assert_ne!(a, b);
        assert_ne!(aad("tenant-a", "mk_1", "opencode-go"), aad("tenant-b", "mk_1", "opencode-go"));
        assert!(a.starts_with(b"pharos-pg-model-key-v1\0"));
    }
    #[test]
    fn plain_fields_reject_controls_and_oversize() {
        assert!(plain("tenant-a", 256));
        assert!(!plain("", 256));
        assert!(!plain("a\nb", 256));
        assert!(!plain(&"x".repeat(257), 256));
    }
}
