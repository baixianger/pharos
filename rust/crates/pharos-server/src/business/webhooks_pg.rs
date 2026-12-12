//! PostgreSQL channel-webhook store: creation returns the secret once, sealed
//! with the host webhook key under a channel/hook-specific AAD.
use crate::{TenantId, identity::PgIdentityStore, webhooks_store::WebhookSecretKey, WebhookAuthMode};
use aes_gcm::{Aes256Gcm, Nonce, aead::{Aead, KeyInit, Payload}};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait, Value as SeaValue};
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
        if format != 2 || nonce_db != nonce || database_db != database || owner_db != owner || app_db != app {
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
    /// Record the outcome of turning a verified delivery into Super Agent work.
    /// Statuses are durable evidence only; they never gate signature checks.
    pub async fn record_admission(
        identity: &PgIdentityStore,
        tenant: &str,
        channel: &str,
        hook: &str,
        event: &str,
        status: &str,
        audit_event: &str,
        now_ms: i64,
    ) -> Result<(), ()> {
        if !id_ok(tenant) || !id_ok(channel) || !id_ok(hook) || !id_ok(event) || !name_ok(status) || !name_ok(audit_event) || now_ms <= 0 {
            return Err(());
        }
        let db = identity.database();
        db.execute_raw(stmt("UPDATE pharos_webhooks.webhook_events SET status=$4 WHERE tenant_id=$1 AND hook_id=$2 AND event_id=$3", vec![tenant.into(), hook.into(), event.into(), status.into()])).await.map_err(|_| ())?;
        db.execute_raw(stmt("INSERT INTO pharos_webhooks.webhook_audit(tenant_id,channel_id,hook_id,actor_principal,event_type,event_id,created_at) VALUES($1,$2,$3,NULL,$4,$5,$6)", vec![tenant.into(), channel.into(), hook.into(), audit_event.into(), event.into(), now_ms.into()])).await.map_err(|_| ())?;
        Ok(())
    }
    pub async fn hook_json(&self, channel: &str, hook: &str) -> Result<Value, ()> {
        let rows = self.list(channel).await?;
        rows.into_iter().find(|h| h.hook_id == hook).map(|h| serde_json::json!({"hookId":h.hook_id,"channelId":h.channel_id,"name":h.name,"authMode":h.auth_mode,"maxBodyBytes":h.max_body_bytes,"ratePerMinute":h.rate_per_minute,"dailyLimit":h.daily_limit,"enabled":h.enabled,"createdBy":h.created_by,"revokedAt":h.revoked_at,"createdAt":h.created_at})).ok_or(())
    }
}


/// Shared manifest fence: routines and hooks both refuse to operate unless the
/// component manifest matches the checked identity pool.
async fn checked_webhooks_database(identity: &PgIdentityStore) -> Result<DatabaseConnection, ()> {
    let (database, owner, app, nonce) =
        crate::control::initializer::checked_identity(identity).await.map_err(|_| ())?;
    let db = identity.database();
    let row = db.query_one_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_webhooks.manifest", vec![])).await.map_err(|_| ())?.ok_or(())?;
    let format: i32 = row.try_get("", "format_version").map_err(|_| ())?;
    let nonce_db: String = row.try_get("", "nonce").map_err(|_| ())?;
    let database_db: String = row.try_get("", "identity_database").map_err(|_| ())?;
    let owner_db: String = row.try_get("", "owner_role").map_err(|_| ())?;
    let app_db: String = row.try_get("", "app_role").map_err(|_| ())?;
    if format != 2 || nonce_db != nonce || database_db != database || owner_db != owner || app_db != app {
        return Err(());
    }
    Ok(db)
}

#[derive(Clone, Debug)]
pub struct PgRoutineInfo {
    pub routine_id: String,
    pub channel_id: String,
    pub name: String,
    pub trigger_kind: String,
    pub trigger_ref: Option<String>,
    pub cron_expr: Option<String>,
    pub timezone: String,
    pub instruction: String,
    pub enabled: bool,
    pub next_run_at_ms: Option<i64>,
    pub last_run_at_ms: Option<i64>,
    pub created_by: String,
    pub created_at: i64,
}
#[derive(Clone, Debug)]
pub struct PgRoutineClaim {
    pub routine_id: String,
    pub channel_id: String,
    pub slot_ms: i64,
    pub payload: String,
    pub digest: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutineError {
    Invalid,
    NotFound,
    Denied,
    Conflict,
    Unavailable,
}
pub struct RoutinePatch<'a> {
    pub name: Option<&'a str>,
    pub trigger_ref: Option<Option<&'a str>>,
    pub cron_expr: Option<&'a str>,
    /// `None` preserves, `Some(None)`/`Some("")` reset to UTC, `Some(Some(tz))` replaces.
    pub timezone: Option<Option<&'a str>>,
    pub instruction: Option<&'a str>,
    pub enabled: Option<bool>,
}
fn routine_tz(value: Option<&str>) -> Result<String, RoutineError> {
    let name = value.unwrap_or("UTC").trim();
    let name = if name.is_empty() { "UTC" } else { name };
    name.parse::<chrono_tz::Tz>().map_err(|_| RoutineError::Invalid)?;
    Ok(name.to_owned())
}
fn routine_instruction(value: &str) -> Result<String, RoutineError> {
    if value.trim().is_empty()
        || value.len() > 4096
        || value.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(RoutineError::Invalid);
    }
    Ok(value.to_owned())
}
fn routine_name(value: &str) -> Result<String, RoutineError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(RoutineError::Invalid);
    }
    Ok(trimmed.to_owned())
}
fn next_fire(expr: &str, timezone: &str, now_ms: i64) -> Result<i64, RoutineError> {
    crate::webhooks_store::next_fire_ms_in_tz(expr, timezone, now_ms).map_err(|_| RoutineError::Invalid)
}
/// Cron routines live in the same measured component as hooks; this view holds
/// no webhook secret and therefore needs no host key.
pub struct PgRoutines {
    db: DatabaseConnection,
    tenant: String,
}
async fn authorize_routine_owner(tx: &better_auth::seaorm::sea_orm::DatabaseTransaction, tenant: &str, channel: &str, actor: &str) -> Result<(), RoutineError> {
    // Lock the channel first, then the membership rows, so a concurrent
    // demotion or channel deletion cannot pass an earlier snapshot.
    let live = tx.query_one_raw(stmt(
        "SELECT 1 AS ok FROM pharos_business.channels c WHERE c.tenant_id=$1 AND c.channel_id=$2 AND NOT c.deleted FOR SHARE",
        vec![tenant.into(), channel.into()],
    )).await.map_err(|_| RoutineError::Unavailable)?;
    if live.is_none() { return Err(RoutineError::Denied); }
    let admin = tx.query_one_raw(stmt(
        "SELECT 1 AS ok FROM pharos_control.tenant_mappings t JOIN pharos_identity.member m ON m.\"organizationId\"=t.organization_id WHERE t.tenant_id=$1 AND m.\"userId\"=$2 AND EXISTS(SELECT 1 FROM unnest(string_to_array(m.role,',')) r WHERE btrim(r) IN ('owner','admin')) FOR SHARE OF m",
        vec![tenant.into(), actor.into()],
    )).await.map_err(|_| RoutineError::Unavailable)?;
    if admin.is_some() { return Ok(()); }
    let owner = tx.query_one_raw(stmt(
        "SELECT 1 AS ok FROM pharos_business.channel_members m WHERE m.tenant_id=$1 AND m.channel_id=$2 AND m.principal_id=$3 AND m.active AND EXISTS(SELECT 1 FROM unnest(string_to_array(m.role,',')) r WHERE btrim(r)='owner') FOR SHARE",
        vec![tenant.into(), channel.into(), actor.into()],
    )).await.map_err(|_| RoutineError::Unavailable)?;
    if owner.is_none() { return Err(RoutineError::Denied); }
    Ok(())
}
impl PgRoutines {
    pub async fn open(identity: &PgIdentityStore, tenant: &TenantId) -> Result<Self, RoutineError> {
        let db = checked_webhooks_database(identity).await.map_err(|_| RoutineError::Unavailable)?;
        Ok(Self { db, tenant: tenant.as_str().to_owned() })
    }
    pub async fn create(
        &self,
        channel: &str,
        name: &str,
        trigger_kind: &str,
        trigger_ref: Option<&str>,
        cron_expr: Option<&str>,
        timezone: Option<&str>,
        instruction: &str,
        enabled: bool,
        created_by: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<PgRoutineInfo, RoutineError> {
        if !id_ok(channel) || !id_ok(created_by) || now_ms <= 0 || !crate::webhooks_store::ROUTINE_TRIGGER_KINDS.contains(&trigger_kind) {
            return Err(RoutineError::Invalid);
        }
        if trigger_kind == "linear" {
            return Err(RoutineError::Invalid);
        }
        let name = routine_name(name)?;
        let instruction = routine_instruction(instruction)?;
        if let Some(reference) = trigger_ref {
            if !id_ok(reference) {
                return Err(RoutineError::Invalid);
            }
        }
        let timezone = routine_tz(timezone)?;
        let (cron_expr, next_run_at_ms) = if trigger_kind == "cron" {
            let expr = cron_expr.ok_or(RoutineError::Invalid)?.trim().to_owned();
            let next = next_fire(&expr, &timezone, now_ms)?;
            (Some(expr), enabled.then_some(next))
        } else {
            if cron_expr.is_some() {
                return Err(RoutineError::Invalid);
            }
            (None, None)
        };
        let routine_id = format!("rtn_{}", uuid::Uuid::new_v4().simple());
        let tx = self.db.begin().await.map_err(|_| RoutineError::Unavailable)?;
        authorize_routine_owner(&tx, &self.tenant, channel, actor).await?;
        tx.execute_raw(stmt(
            "INSERT INTO pharos_webhooks.channel_routines(tenant_id,channel_id,routine_id,name,trigger_kind,trigger_ref,cron_expr,timezone,instruction,enabled,next_run_at_ms,last_run_at_ms,created_by,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,NULL,$12,$13)",
            vec![self.tenant.clone().into(), channel.into(), routine_id.clone().into(), name.clone().into(), trigger_kind.into(), trigger_ref.map(str::to_owned).into(), cron_expr.clone().into(), timezone.clone().into(), instruction.clone().into(), enabled.into(), next_run_at_ms.into(), created_by.into(), now_ms.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
        Ok(PgRoutineInfo { routine_id, channel_id: channel.into(), name, trigger_kind: trigger_kind.into(), trigger_ref: trigger_ref.map(str::to_owned), cron_expr, timezone, instruction, enabled, next_run_at_ms, last_run_at_ms: None, created_by: created_by.into(), created_at: now_ms })
    }
    pub async fn list(&self, channel: &str) -> Result<Vec<PgRoutineInfo>, RoutineError> {
        if !id_ok(channel) {
            return Err(RoutineError::Invalid);
        }
        let rows = self.db.query_all_raw(stmt(
            "SELECT routine_id,channel_id,name,trigger_kind,trigger_ref,cron_expr,timezone,instruction,enabled,next_run_at_ms,last_run_at_ms,created_by,created_at FROM pharos_webhooks.channel_routines WHERE tenant_id=$1 AND channel_id=$2 ORDER BY created_at,routine_id LIMIT 201",
            vec![self.tenant.clone().into(), channel.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        if rows.len() > 200 {
            return Err(RoutineError::Unavailable);
        }
        rows.iter().map(routine_from_row).collect()
    }
    /// One transaction keeps schedule edits serialized against worker acknowledgements.
    pub async fn update(&self, channel: &str, routine: &str, patch: RoutinePatch<'_>, actor: &str, now_ms: i64) -> Result<PgRoutineInfo, RoutineError> {
        if !id_ok(channel) || !id_ok(routine) || now_ms <= 0 {
            return Err(RoutineError::Invalid);
        }
        let tx = self.db.begin().await.map_err(|_| RoutineError::Unavailable)?;
        authorize_routine_owner(&tx, &self.tenant, channel, actor).await?;
        let current = tx.query_one_raw(stmt(
            "SELECT routine_id,channel_id,name,trigger_kind,trigger_ref,cron_expr,timezone,instruction,enabled,next_run_at_ms,last_run_at_ms,created_by,created_at FROM pharos_webhooks.channel_routines WHERE tenant_id=$1 AND channel_id=$2 AND routine_id=$3 FOR UPDATE",
            vec![self.tenant.clone().into(), channel.into(), routine.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?.ok_or(RoutineError::NotFound)?;
        let mut info = routine_from_row(&current)?;
        if info.trigger_kind == "linear" && patch.enabled != Some(false) {
            return Err(RoutineError::Invalid);
        }
        if let Some(name) = patch.name {
            info.name = routine_name(name)?;
        }
        if let Some(reference) = patch.trigger_ref {
            if let Some(value) = reference {
                if !id_ok(value) {
                    return Err(RoutineError::Invalid);
                }
            }
            info.trigger_ref = reference.map(str::to_owned);
        }
        if let Some(instruction) = patch.instruction {
            info.instruction = routine_instruction(instruction)?;
        }
        let mut schedule_changed = false;
        if let Some(timezone) = patch.timezone {
            info.timezone = routine_tz(timezone)?;
            schedule_changed = true;
        }
        if let Some(expr) = patch.cron_expr {
            if info.trigger_kind != "cron" {
                return Err(RoutineError::Invalid);
            }
            let trimmed = expr.trim().to_owned();
            next_fire(&trimmed, &info.timezone, now_ms)?;
            info.cron_expr = Some(trimmed);
            schedule_changed = true;
        }
        if let Some(enabled) = patch.enabled {
            if info.enabled != enabled {
                info.enabled = enabled;
                schedule_changed = true;
            }
        }
        if info.trigger_kind == "cron" && schedule_changed {
            info.next_run_at_ms = if info.enabled {
                Some(next_fire(info.cron_expr.as_deref().ok_or(RoutineError::Unavailable)?, &info.timezone, now_ms)?)
            } else {
                None
            };
        }
        tx.execute_raw(stmt(
            "UPDATE pharos_webhooks.channel_routines SET name=$1,trigger_ref=$2,cron_expr=$3,timezone=$4,instruction=$5,enabled=$6,next_run_at_ms=$7 WHERE tenant_id=$8 AND channel_id=$9 AND routine_id=$10",
            vec![info.name.clone().into(), info.trigger_ref.clone().into(), info.cron_expr.clone().into(), info.timezone.clone().into(), info.instruction.clone().into(), info.enabled.into(), info.next_run_at_ms.into(), self.tenant.clone().into(), channel.into(), routine.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        // An edit or disable invalidates any not-yet-admitted slot payload.
        tx.execute_raw(stmt("UPDATE pharos_webhooks.routine_claims SET state='cancelled' WHERE tenant_id=$1 AND routine_id=$2 AND state='pending'",vec![self.tenant.clone().into(), routine.into()])).await.map_err(|_| RoutineError::Unavailable)?;
        tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
        Ok(info)
    }
    pub async fn delete(&self, channel: &str, routine: &str, actor: &str) -> Result<(), RoutineError> {
        if !id_ok(channel) || !id_ok(routine) {
            return Err(RoutineError::Invalid);
        }
        let tx = self.db.begin().await.map_err(|_| RoutineError::Unavailable)?;
        authorize_routine_owner(&tx, &self.tenant, channel, actor).await?;
        tx.execute_raw(stmt("UPDATE pharos_webhooks.routine_claims SET state='cancelled' WHERE tenant_id=$1 AND routine_id=$2 AND state='pending'",vec![self.tenant.clone().into(), routine.into()])).await.map_err(|_| RoutineError::Unavailable)?;
        let changed = tx.execute_raw(stmt(
            "DELETE FROM pharos_webhooks.channel_routines WHERE tenant_id=$1 AND channel_id=$2 AND routine_id=$3",
            vec![self.tenant.clone().into(), channel.into(), routine.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?.rows_affected();
        if changed == 0 {
            return Err(RoutineError::NotFound);
        }
        tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
        Ok(())
    }
    /// Read due slots; the worker admits a run before acknowledging, so a failed
    /// admission leaves the same slot retryable.
    /// Atomically claim one due cron slot. An existing pending claim is
    /// retried first; otherwise the routine is locked, its creator's authority
    /// is revalidated, an immutable payload is persisted, and the schedule is
    /// advanced in the same transaction. A concurrent edit cannot change the
    /// admitted instruction, and a lost response leaves a retryable claim.
    pub async fn claim_due(&self, channel: &str, now_ms: i64) -> Result<Option<PgRoutineClaim>, RoutineError> {
        if !id_ok(channel) || now_ms <= 0 {
            return Err(RoutineError::Invalid);
        }
        let tx = self.db.begin().await.map_err(|_| RoutineError::Unavailable)?;
        // Lock the channel before the routine/claims rows so claims and routine
        // mutations share one lock order (channel -> routine -> claims).
        let live_channel = tx.query_one_raw(stmt(
            "SELECT 1 AS ok FROM pharos_business.channels WHERE tenant_id=$1 AND channel_id=$2 AND NOT deleted FOR SHARE",
            vec![self.tenant.clone().into(), channel.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        if live_channel.is_none() {
            return Err(RoutineError::Denied);
        }
        loop {
            let pending = tx.query_one_raw(stmt(
                "SELECT routine_id,channel_id,slot_ms,payload,digest FROM pharos_webhooks.routine_claims WHERE tenant_id=$1 AND channel_id=$2 AND state='pending' ORDER BY slot_ms,routine_id LIMIT 1",
                vec![self.tenant.clone().into(), channel.into()],
            )).await.map_err(|_| RoutineError::Unavailable)?;
            let Some(row) = pending else { break };
            let claim = PgRoutineClaim {
                routine_id: row.try_get("", "routine_id").map_err(|_| RoutineError::Unavailable)?,
                channel_id: row.try_get("", "channel_id").map_err(|_| RoutineError::Unavailable)?,
                slot_ms: row.try_get("", "slot_ms").map_err(|_| RoutineError::Unavailable)?,
                payload: row.try_get("", "payload").map_err(|_| RoutineError::Unavailable)?,
                digest: row.try_get("", "digest").map_err(|_| RoutineError::Unavailable)?,
            };
            // Disable/delete/creator loss cancels an unadmitted slot instead of
            // executing the old instruction later.
            let live = tx.query_one_raw(stmt(
                "SELECT enabled,created_by FROM pharos_webhooks.channel_routines WHERE tenant_id=$1 AND channel_id=$2 AND routine_id=$3 FOR UPDATE",
                vec![self.tenant.clone().into(), channel.into(), claim.routine_id.clone().into()],
            )).await.map_err(|_| RoutineError::Unavailable)?;
            let mut valid = false;
            if let Some(routine) = live {
                let enabled: bool = routine.try_get("", "enabled").map_err(|_| RoutineError::Unavailable)?;
                let creator: String = routine.try_get("", "created_by").map_err(|_| RoutineError::Unavailable)?;
                valid = enabled && authorize_routine_owner(&tx, &self.tenant, channel, &creator).await.is_ok();
            }
            if valid {
                tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
                return Ok(Some(claim));
            }
            tx.execute_raw(stmt(
                "UPDATE pharos_webhooks.routine_claims SET state='cancelled' WHERE tenant_id=$1 AND routine_id=$2 AND slot_ms=$3 AND state='pending'",
                vec![self.tenant.clone().into(), claim.routine_id.clone().into(), claim.slot_ms.into()],
            )).await.map_err(|_| RoutineError::Unavailable)?;
        }
        let row = tx.query_one_raw(stmt(
            "SELECT routine_id,channel_id,name,instruction,cron_expr,timezone,next_run_at_ms,created_by FROM pharos_webhooks.channel_routines WHERE tenant_id=$1 AND channel_id=$2 AND trigger_kind='cron' AND enabled AND next_run_at_ms IS NOT NULL AND next_run_at_ms<=$3 ORDER BY next_run_at_ms,routine_id LIMIT 1 FOR UPDATE",
            vec![self.tenant.clone().into(), channel.into(), now_ms.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        let Some(row) = row else {
            tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
            return Ok(None);
        };
        let routine_id: String = row.try_get("", "routine_id").map_err(|_| RoutineError::Unavailable)?;
        let channel_id: String = row.try_get("", "channel_id").map_err(|_| RoutineError::Unavailable)?;
        let name: String = row.try_get("", "name").map_err(|_| RoutineError::Unavailable)?;
        let instruction: String = row.try_get("", "instruction").map_err(|_| RoutineError::Unavailable)?;
        let expr: String = row.try_get("", "cron_expr").map_err(|_| RoutineError::Unavailable)?;
        let timezone: String = row.try_get("", "timezone").map_err(|_| RoutineError::Unavailable)?;
        let slot: i64 = row.try_get("", "next_run_at_ms").map_err(|_| RoutineError::Unavailable)?;
        let created_by: String = row.try_get("", "created_by").map_err(|_| RoutineError::Unavailable)?;
        // A creator who lost owner/admin authority must not keep scheduling
        // agent work: disable the routine and skip this slot.
        if authorize_routine_owner(&tx, &self.tenant, channel, &created_by).await.is_err() {
            tx.execute_raw(stmt("UPDATE pharos_webhooks.channel_routines SET enabled=false,next_run_at_ms=NULL WHERE tenant_id=$1 AND channel_id=$2 AND routine_id=$3",vec![self.tenant.clone().into(), channel.into(), routine_id.clone().into()])).await.map_err(|_| RoutineError::Unavailable)?;
            tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
            return Ok(None);
        }
        let next = next_fire(&expr, &timezone, now_ms)?;
        let payload = serde_json::json!({"provider":"routine","origin":format!("routine:{routine_id}"),"routineId":routine_id,"routineName":name,"scheduledSlotMs":slot,"instruction":instruction,"payloadOmitted":false}).to_string();
        let digest = hex::encode(Sha256::digest(payload.as_bytes()));
        tx.execute_raw(stmt(
            "INSERT INTO pharos_webhooks.routine_claims(tenant_id,channel_id,routine_id,slot_ms,payload,digest,state,created_at) VALUES($1,$2,$3,$4,$5,$6,'pending',$7) ON CONFLICT(tenant_id,routine_id,slot_ms) DO NOTHING",
            vec![self.tenant.clone().into(), channel.into(), routine_id.clone().into(), slot.into(), payload.clone().into(), digest.clone().into(), now_ms.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        let advanced = tx.execute_raw(stmt(
            "UPDATE pharos_webhooks.channel_routines SET last_run_at_ms=$1,next_run_at_ms=$2 WHERE tenant_id=$3 AND channel_id=$4 AND routine_id=$5 AND enabled AND next_run_at_ms=$6",
            vec![now_ms.into(), next.into(), self.tenant.clone().into(), channel.into(), routine_id.clone().into(), slot.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?.rows_affected();
        if advanced != 1 {
            return Err(RoutineError::Conflict);
        }
        tx.commit().await.map_err(|_| RoutineError::Unavailable)?;
        Ok(Some(PgRoutineClaim { routine_id, channel_id, slot_ms: slot, payload, digest }))
    }
    /// Mark the exact claim admitted; a replay keeps the immutable payload.
    pub async fn mark_admitted(&self, claim: &PgRoutineClaim, now_ms: i64) -> Result<(), RoutineError> {
        if claim.slot_ms <= 0 || now_ms <= 0 {
            return Err(RoutineError::Invalid);
        }
        self.db.execute_raw(stmt(
            "UPDATE pharos_webhooks.routine_claims SET state='admitted',admitted_at=$1 WHERE tenant_id=$2 AND routine_id=$3 AND slot_ms=$4 AND state='pending'",
            vec![now_ms.into(), self.tenant.clone().into(), claim.routine_id.clone().into(), claim.slot_ms.into()],
        )).await.map_err(|_| RoutineError::Unavailable)?;
        Ok(())
    }
}
fn routine_from_row(row: &better_auth::seaorm::sea_orm::QueryResult) -> Result<PgRoutineInfo, RoutineError> {
    Ok(PgRoutineInfo {
        routine_id: row.try_get("", "routine_id").map_err(|_| RoutineError::Unavailable)?,
        channel_id: row.try_get("", "channel_id").map_err(|_| RoutineError::Unavailable)?,
        name: row.try_get("", "name").map_err(|_| RoutineError::Unavailable)?,
        trigger_kind: row.try_get("", "trigger_kind").map_err(|_| RoutineError::Unavailable)?,
        trigger_ref: row.try_get("", "trigger_ref").map_err(|_| RoutineError::Unavailable)?,
        cron_expr: row.try_get("", "cron_expr").map_err(|_| RoutineError::Unavailable)?,
        timezone: row.try_get("", "timezone").map_err(|_| RoutineError::Unavailable)?,
        instruction: row.try_get("", "instruction").map_err(|_| RoutineError::Unavailable)?,
        enabled: row.try_get("", "enabled").map_err(|_| RoutineError::Unavailable)?,
        next_run_at_ms: row.try_get("", "next_run_at_ms").map_err(|_| RoutineError::Unavailable)?,
        last_run_at_ms: row.try_get("", "last_run_at_ms").map_err(|_| RoutineError::Unavailable)?,
        created_by: row.try_get("", "created_by").map_err(|_| RoutineError::Unavailable)?,
        created_at: row.try_get("", "created_at").map_err(|_| RoutineError::Unavailable)?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveError { NotFound, Unauthorized, TooLarge, RateLimited, Unavailable }
#[derive(Clone, Debug)]
pub struct ReceivedEvent { pub event_id: String, pub hook_id: String, pub channel_id: String, pub tenant_id: String, pub delivery_id: String }

fn hmac_verify(secret: &str, header: &str, body: &[u8], now_ms: i64) -> bool {
    use hmac::{Hmac, Mac};
    let mut parts = header.split(',');
    let (Some(t), Some(v1)) = (parts.next(), parts.next()) else { return false; };
    if parts.next().is_some() { return false; }
    let Some(t) = t.strip_prefix("t=").and_then(|v| v.parse::<i64>().ok()) else { return false; };
    let Some(v1) = v1.strip_prefix("v1=") else { return false; };
    if (now_ms - t).abs() > 300_000 { return false; }
    let Ok(sig) = hex::decode(v1) else { return false; };
    let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()) else { return false; };
    mac.update(format!("{t}.").as_bytes());
    mac.update(body);
    mac.verify_slice(&sig).is_ok()
}
impl PgWebhooksStore {
    pub async fn receive(
        identity: &PgIdentityStore,
        key: &WebhookSecretKey,
        hook_id: &str,
        body: &[u8],
        signature: Option<&str>,
        header_secret: Option<&str>,
        event_hint: Option<&str>,
        delivery_hint: Option<&str>,
        now_ms: i64,
    ) -> Result<ReceivedEvent, ReceiveError> {
        if !id_ok(hook_id) || now_ms <= 0 {
            return Err(ReceiveError::NotFound);
        }
        let db = identity.database();
        let (database, owner, app, nonce) =
            crate::control::initializer::checked_identity(identity).await.map_err(|_| ReceiveError::Unavailable)?;
        let manifest = db.query_one_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_webhooks.manifest", vec![])).await.map_err(|_| ReceiveError::Unavailable)?.ok_or(ReceiveError::Unavailable)?;
        let format: i32 = manifest.try_get("", "format_version").map_err(|_| ReceiveError::Unavailable)?;
        let manifest_nonce: String = manifest.try_get("", "nonce").map_err(|_| ReceiveError::Unavailable)?;
        let manifest_db: String = manifest.try_get("", "identity_database").map_err(|_| ReceiveError::Unavailable)?;
        let manifest_owner: String = manifest.try_get("", "owner_role").map_err(|_| ReceiveError::Unavailable)?;
        let manifest_app: String = manifest.try_get("", "app_role").map_err(|_| ReceiveError::Unavailable)?;
        if format != 2 || manifest_nonce != nonce || manifest_db != database || manifest_owner != owner || manifest_app != app {
            return Err(ReceiveError::Unavailable);
        }
        let row = db.query_one_raw(stmt("SELECT tenant_id,channel_id,auth_mode,secret_nonce,secret_ciphertext,max_body_bytes,rate_per_minute,daily_limit,enabled,revoked_at FROM pharos_webhooks.channel_webhooks WHERE hook_id=$1", vec![hook_id.into()])).await.map_err(|_| ReceiveError::Unavailable)?.ok_or(ReceiveError::NotFound)?;
        let tenant: String = row.try_get("", "tenant_id").map_err(|_| ReceiveError::Unavailable)?;
        let channel: String = row.try_get("", "channel_id").map_err(|_| ReceiveError::Unavailable)?;
        let auth_mode: String = row.try_get("", "auth_mode").map_err(|_| ReceiveError::Unavailable)?;
        let nonce: Vec<u8> = row.try_get("", "secret_nonce").map_err(|_| ReceiveError::Unavailable)?;
        let ciphertext: Vec<u8> = row.try_get("", "secret_ciphertext").map_err(|_| ReceiveError::Unavailable)?;
        let max_body: i64 = row.try_get("", "max_body_bytes").map_err(|_| ReceiveError::Unavailable)?;
        let rate: i64 = row.try_get("", "rate_per_minute").map_err(|_| ReceiveError::Unavailable)?;
        let daily: i64 = row.try_get("", "daily_limit").map_err(|_| ReceiveError::Unavailable)?;
        let enabled: bool = row.try_get("", "enabled").map_err(|_| ReceiveError::Unavailable)?;
        let revoked: Option<i64> = row.try_get("", "revoked_at").map_err(|_| ReceiveError::Unavailable)?;
        if !enabled || revoked.is_some() {
            return Err(ReceiveError::NotFound);
        }
        if body.len() as i64 > max_body {
            return Err(ReceiveError::TooLarge);
        }
        if nonce.len() != 12 {
            return Err(ReceiveError::Unavailable);
        }
        let cipher = Aes256Gcm::new_from_slice(key.key_bytes()).map_err(|_| ReceiveError::Unavailable)?;
        let secret = cipher.decrypt(Nonce::from_slice(&nonce), Payload { msg: &ciphertext, aad: &aad(&tenant, &channel, hook_id) }).map_err(|_| ReceiveError::Unavailable)?;
        let secret = String::from_utf8(secret).map_err(|_| ReceiveError::Unavailable)?;
        let accepted = match auth_mode.as_str() {
            "hmac_sha256" => signature.is_some_and(|h| hmac_verify(&secret, h, body, now_ms)),
            "header_secret" => header_secret.is_some_and(|h| h.as_bytes() == secret.as_bytes()),
            _ => false,
        };
        if !accepted {
            return Err(ReceiveError::Unauthorized);
        }
        let window = now_ms / 60_000;
        let day = now_ms / 86_400_000;
        let usage = db.query_one_raw(stmt("INSERT INTO pharos_webhooks.webhook_usage_windows(tenant_id,hook_id,window_minute,minute_count,day_utc,day_count) VALUES($1,$2,$3,1,$4,1) ON CONFLICT(tenant_id,hook_id) DO UPDATE SET window_minute=excluded.window_minute,minute_count=CASE WHEN pharos_webhooks.webhook_usage_windows.window_minute=excluded.window_minute THEN pharos_webhooks.webhook_usage_windows.minute_count+1 ELSE 1 END,day_utc=excluded.day_utc,day_count=CASE WHEN pharos_webhooks.webhook_usage_windows.day_utc=excluded.day_utc THEN pharos_webhooks.webhook_usage_windows.day_count+1 ELSE 1 END RETURNING minute_count,day_count", vec![tenant.clone().into(), hook_id.into(), window.into(), day.into()])).await.map_err(|_| ReceiveError::Unavailable)?.ok_or(ReceiveError::Unavailable)?;
        let minute_count: i64 = usage.try_get("", "minute_count").map_err(|_| ReceiveError::Unavailable)?;
        let day_count: i64 = usage.try_get("", "day_count").map_err(|_| ReceiveError::Unavailable)?;
        if minute_count > rate || day_count > daily {
            return Err(ReceiveError::RateLimited);
        }
        let event_id = event_hint.map(str::to_owned).unwrap_or_else(|| format!("evt_{}", uuid::Uuid::new_v4().simple()));
        let delivery_id = delivery_hint.map(str::to_owned).unwrap_or_else(|| format!("dlv_{}", uuid::Uuid::new_v4().simple()));
        db.execute_raw(stmt("INSERT INTO pharos_webhooks.webhook_events(tenant_id,hook_id,event_id,delivery_id,status,created_at) VALUES($1,$2,$3,$4,'accepted',$5) ON CONFLICT(tenant_id,hook_id,event_id) DO NOTHING", vec![tenant.clone().into(), hook_id.into(), event_id.clone().into(), delivery_id.clone().into(), now_ms.into()])).await.map_err(|_| ReceiveError::Unavailable)?;
        db.execute_raw(stmt("INSERT INTO pharos_webhooks.webhook_audit(tenant_id,channel_id,hook_id,actor_principal,event_type,event_id,created_at) VALUES($1,$2,$3,NULL,'accepted',$4,$5)", vec![tenant.clone().into(), channel.clone().into(), hook_id.into(), event_id.clone().into(), now_ms.into()])).await.map_err(|_| ReceiveError::Unavailable)?;
        Ok(ReceivedEvent { event_id, hook_id: hook_id.to_owned(), channel_id: channel, tenant_id: tenant, delivery_id })
    }
}

#[cfg(test)]
mod routine_tests {
    use super::*;
    #[test]
    fn timezone_defaults_and_rejects_unknown_names() {
        assert_eq!(routine_tz(None).unwrap(), "UTC");
        assert_eq!(routine_tz(Some("  ")).unwrap(), "UTC");
        assert_eq!(routine_tz(Some(" Europe/Copenhagen ")).unwrap(), "Europe/Copenhagen");
        assert_eq!(routine_tz(Some("Nowhere/Nope")), Err(RoutineError::Invalid));
        assert_eq!(routine_tz(Some("UTC-5")), Err(RoutineError::Invalid));
    }
    #[test]
    fn cron_fire_uses_the_named_zone() {
        // 2026-12-11T00:00:00Z; 09:00 Copenhagen is 08:00Z in December.
        assert_eq!(next_fire("0 9 * * *", "Europe/Copenhagen", 1_796_947_200_000).unwrap(), 1_796_976_000_000);
        assert_eq!(next_fire("0 9 * * *", "UTC", 1_796_947_200_000).unwrap(), 1_796_979_600_000);
    }
}
