//! PostgreSQL channel-webhook store: creation returns the secret once, sealed
//! with the host webhook key under a channel/hook-specific AAD.
use crate::{TenantId, identity::PgIdentityStore, webhooks_store::WebhookSecretKey, WebhookAuthMode};
use aes_gcm::{Aes256Gcm, Nonce, aead::{Aead, KeyInit, Payload}};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value as SeaValue};
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const AAD_DOMAIN: &[u8] = b"pharos-channel-webhook-secret-v1\0";
const DEFAULT_MAX_BODY: u64 = 256 * 1024;
const DEFAULT_RATE: u32 = 60;
const DEFAULT_DAILY: u32 = 1_000;
const MAX_BODY: u64 = 256 * 1024;
const MAX_RATE: u32 = 10_000;
const MAX_DAILY: u32 = 1_000_000;

#[derive(Clone, Debug)]
pub struct PgHookInfo {
    pub hook_id: String,
    pub channel_id: String,
    pub name: String,
    pub auth_mode: String,
    pub max_body_bytes: i64,
    pub rate_per_minute: i64,
    pub daily_limit: i64,
    pub enabled: bool,
    pub created_by: String,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
}
pub struct PgWebhooksStore {
    db: DatabaseConnection,
    tenant: String,
    key: WebhookSecretKey,
}
fn stmt(sql: &'static str, values: Vec<SeaValue>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= 128 && !s.chars().any(char::is_control)
}
fn aad(tenant: &str, channel: &str, hook: &str) -> Vec<u8> {
    let mut out = AAD_DOMAIN.to_vec();
    for part in [tenant.as_bytes(), channel.as_bytes(), hook.as_bytes()] {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}
impl PgWebhooksStore {
    pub async fn open(identity: &PgIdentityStore, tenant: &TenantId, key: &WebhookSecretKey) -> Result<Self, ()> {
        let (database, owner, app, nonce) =
            crate::control::initializer::checked_identity(identity).await.map_err(|_| ())?;
        let db = identity.database();
        let row = db.query_one_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_webhooks.manifest", vec![])).await.map_err(|_| ())?.ok_or(())?;
        let format: i32 = row.try_get("", "format_version").map_err(|_| ())?;
        let nonce_db: String = row.try_get("", "nonce").map_err(|_| ())?;
        let database_db: String = row.try_get("", "identity_database").map_err(|_| ())?;
        let owner_db: String = row.try_get("", "owner_role").map_err(|_| ())?;
        let app_db: String = row.try_get("", "app_role").map_err(|_| ())?;
        if format != 1 || nonce_db != nonce || database_db != database || owner_db != owner || app_db != app {
            return Err(());
        }
        Ok(Self { db, tenant: tenant.as_str().to_owned(), key: key.clone() })
    }
    fn seal(&self, channel: &str, hook: &str, plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), ()> {
        let cipher = Aes256Gcm::new_from_slice(self.key.key_bytes()).map_err(|_| ())?;
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad: &aad(&self.tenant, channel, hook) }).map_err(|_| ())?;
        Ok((nonce.to_vec(), ciphertext))
    }
    pub async fn create(&self, channel: &str, name: &str, auth_mode: WebhookAuthMode, max_body: Option<u64>, rate: Option<u32>, daily: Option<u32>, created_by: &str, now_ms: i64) -> Result<(PgHookInfo, Zeroizing<String>), ()> {
        if !id_ok(channel) || !name_ok(name) || !id_ok(created_by) || now_ms <= 0 {
            return Err(());
        }
        let max_body = max_body.unwrap_or(DEFAULT_MAX_BODY);
        let rate = rate.unwrap_or(DEFAULT_RATE);
        let daily = daily.unwrap_or(DEFAULT_DAILY);
        if !(1..=MAX_BODY).contains(&max_body) || !(1..=MAX_RATE).contains(&rate) || !(1..=MAX_DAILY).contains(&daily) {
            return Err(());
        }
        let hook_id = format!("wh_{}", uuid::Uuid::new_v4().simple());
        let mut raw = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(raw.as_mut());
        let secret = Zeroizing::new(format!("phw1_{}", hex::encode(raw.as_ref())));
        let (nonce, ciphertext) = self.seal(channel, &hook_id, secret.as_bytes())?;
        self.db.execute_raw(stmt(
            "INSERT INTO pharos_webhooks.channel_webhooks(tenant_id,channel_id,hook_id,name,auth_mode,secret_nonce,secret_ciphertext,max_body_bytes,rate_per_minute,daily_limit,enabled,created_by,revoked_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,true,$11,NULL,$12)",
            vec![self.tenant.clone().into(), channel.into(), hook_id.clone().into(), name.into(), auth_mode.as_str().into(), nonce.into(), ciphertext.into(), (max_body as i64).into(), (rate as i64).into(), (daily as i64).into(), created_by.into(), now_ms.into()],
        )).await.map_err(|_| ())?;
        self.db.execute_raw(stmt(
            "INSERT INTO pharos_webhooks.webhook_audit(tenant_id,channel_id,hook_id,actor_principal,event_type,event_id,created_at) VALUES($1,$2,$3,$4,'created',NULL,$5)",
            vec![self.tenant.clone().into(), channel.into(), hook_id.clone().into(), created_by.into(), now_ms.into()],
        )).await.map_err(|_| ())?;
        Ok((PgHookInfo { hook_id, channel_id: channel.into(), name: name.into(), auth_mode: auth_mode.as_str().into(), max_body_bytes: max_body as i64, rate_per_minute: rate as i64, daily_limit: daily as i64, enabled: true, created_by: created_by.into(), revoked_at: None, created_at: now_ms }, secret))
    }
    pub async fn list(&self, channel: &str) -> Result<Vec<PgHookInfo>, ()> {
        if !id_ok(channel) {
            return Err(());
        }
        let rows = self.db.query_all_raw(stmt(
            "SELECT hook_id,channel_id,name,auth_mode,max_body_bytes,rate_per_minute,daily_limit,enabled,created_by,revoked_at,created_at FROM pharos_webhooks.channel_webhooks WHERE tenant_id=$1 AND channel_id=$2 ORDER BY created_at,hook_id LIMIT 201",
            vec![self.tenant.clone().into(), channel.into()],
        )).await.map_err(|_| ())?;
        if rows.len() > 200 {
            return Err(());
        }
        let mut out = Vec::new();
        for row in rows {
            out.push(PgHookInfo {
                hook_id: row.try_get("", "hook_id").map_err(|_| ())?,
                channel_id: row.try_get("", "channel_id").map_err(|_| ())?,
                name: row.try_get("", "name").map_err(|_| ())?,
                auth_mode: row.try_get("", "auth_mode").map_err(|_| ())?,
                max_body_bytes: row.try_get("", "max_body_bytes").map_err(|_| ())?,
                rate_per_minute: row.try_get("", "rate_per_minute").map_err(|_| ())?,
                daily_limit: row.try_get("", "daily_limit").map_err(|_| ())?,
                enabled: row.try_get("", "enabled").map_err(|_| ())?,
                created_by: row.try_get("", "created_by").map_err(|_| ())?,
                revoked_at: row.try_get("", "revoked_at").map_err(|_| ())?,
                created_at: row.try_get("", "created_at").map_err(|_| ())?,
            });
        }
        Ok(out)
    }
    pub async fn revoke(&self, channel: &str, hook: &str, now_ms: i64) -> Result<bool, ()> {
        if !id_ok(channel) || !id_ok(hook) || now_ms <= 0 {
            return Err(());
        }
        let changed = self.db.execute_raw(stmt(
            "UPDATE pharos_webhooks.channel_webhooks SET revoked_at=$4,enabled=false,secret_nonce=''::bytea,secret_ciphertext=''::bytea WHERE tenant_id=$1 AND channel_id=$2 AND hook_id=$3 AND revoked_at IS NULL",
            vec![self.tenant.clone().into(), channel.into(), hook.into(), now_ms.into()],
        )).await.map_err(|_| ())?.rows_affected();
        Ok(changed == 1)
    }
    pub async fn hook_json(&self, channel: &str, hook: &str) -> Result<Value, ()> {
        let rows = self.list(channel).await?;
        rows.into_iter().find(|h| h.hook_id == hook).map(|h| serde_json::json!({"hookId":h.hook_id,"channelId":h.channel_id,"name":h.name,"authMode":h.auth_mode,"maxBodyBytes":h.max_body_bytes,"ratePerMinute":h.rate_per_minute,"dailyLimit":h.daily_limit,"enabled":h.enabled,"createdBy":h.created_by,"revokedAt":h.revoked_at,"createdAt":h.created_at})).ok_or(())
    }
}
