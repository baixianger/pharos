//! Per-tenant model keys, monthly usage metering and plan quotas (ADR-0012).
//!
//! * Keys a tenant brings (BYOK) are stored AES-256-GCM encrypted. The
//!   additional authenticated data binds each ciphertext to
//!   `(tenant_id, key_id, provider)`, so a ciphertext copied to another tenant,
//!   another key row or another provider fails to decrypt. A key is shown to the
//!   caller once, when it is stored; listings never contain it.
//! * Usage is counted per tenant per UTC month. The billing unit is not decided
//!   yet (ADR-0012, open item), so runs, model turns and tokens are all
//!   recorded; the quota below is enforced on model turns, the simplest unit
//!   that a worker can count exactly.
//! * Plans: `free` may only use the tenant's own key; `paid` may also use the
//!   platform key up to a monthly turn quota. Decision logic is the pure
//!   function [`decide`], so it can be tested and reviewed without a database.
//!
//! The store takes an explicit path and tenant id; `open_for_runtime` adds the
//! tenant-runtime convenience. It is used by the worker's SQLite path
//! (`pharos-server-host/src/worker.rs`, `ModelKeysAccess`) and by the tenant
//! HTTP surface (`pharos-server-http/src/model_keys_manage.rs`). The PostgreSQL
//! worker path does not consult it yet.
//!
//! Limit: the encryption key comes from the host (derive it from a registry
//! secret, never from tenant input). Losing it makes stored keys unrecoverable,
//! which is the intended failure mode.

use crate::{Error, Result, TenantRuntime};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const MODEL_KEYS_APP: i64 = 0x50484d4b; // "PHMK"
const MODEL_KEYS_VERSION: i64 = 1;
const MAX_KEY_BYTES: usize = 4096;
const MAX_KEYS_PER_TENANT: i64 = 20;
/// Default monthly platform-key model turns for the `paid` plan, used only when
/// the host supplies no value. The real figure is a system parameter
/// ([`PlanLimits`]) set by the operator, not a constant to edit in code.
pub const PAID_MONTHLY_TURN_QUOTA: u64 = 5_000;
const MAX_CONFIGURED_TURN_QUOTA: u64 = 1_000_000_000;

/// Operator-set limits applied to every tenant. Held by the store so each
/// admission decision uses the current configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanLimits {
    pub paid_monthly_turns: u64,
}

impl PlanLimits {
    /// Rejects zero (it would silently disable the paid plan) and absurd values.
    pub fn new(paid_monthly_turns: u64) -> std::result::Result<Self, ModelKeysError> {
        if paid_monthly_turns == 0 || paid_monthly_turns > MAX_CONFIGURED_TURN_QUOTA {
            return Err(ModelKeysError::Invalid("plan limits"));
        }
        Ok(Self { paid_monthly_turns })
    }
}

/// Environment variable naming the paid plan's monthly platform-key turn limit.
pub const PAID_TURN_LIMIT_ENV: &str = "PHAROS_PAID_MONTHLY_TURN_LIMIT";

impl PlanLimits {
    /// Read the system parameter. Unset means the default; a set but invalid
    /// value is an error, so a typo never silently falls back to a different
    /// limit.
    pub fn from_env() -> std::result::Result<Self, ModelKeysError> {
        Self::parse_optional(std::env::var(PAID_TURN_LIMIT_ENV).ok().as_deref())
    }

    /// The parsing rule behind [`PlanLimits::from_env`], separated so it can be
    /// tested without touching the process environment.
    pub fn parse_optional(value: Option<&str>) -> std::result::Result<Self, ModelKeysError> {
        match value {
            None => Ok(Self::default()),
            Some(text) => {
                let turns: u64 = text
                    .trim()
                    .parse()
                    .map_err(|_| ModelKeysError::Invalid("plan limits"))?;
                Self::new(turns)
            }
        }
    }
}

impl Default for PlanLimits {
    fn default() -> Self {
        Self {
            paid_monthly_turns: PAID_MONTHLY_TURN_QUOTA,
        }
    }
}

const SCHEMA: &str = "
CREATE TABLE tenant_model_keys (
    tenant_id TEXT NOT NULL,
    key_id TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    label TEXT NOT NULL,
    nonce BLOB NOT NULL,
    ciphertext BLOB NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    revoked_at INTEGER
) STRICT;
CREATE INDEX idx_tenant_model_keys_tenant ON tenant_model_keys (tenant_id, created_at);

CREATE TABLE model_usage_months (
    tenant_id TEXT NOT NULL,
    month INTEGER NOT NULL,
    runs INTEGER NOT NULL,
    turns INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, month)
) STRICT;

CREATE TABLE tenant_plans (
    tenant_id TEXT PRIMARY KEY NOT NULL,
    plan TEXT NOT NULL CHECK (plan IN ('free', 'paid')),
    updated_at INTEGER NOT NULL
) STRICT;
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelKeysError {
    Invalid(&'static str),
    NotFound,
    Limit,
    Unavailable,
}

impl fmt::Display for ModelKeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(what) => write!(f, "invalid {what}"),
            Self::NotFound => f.write_str("not found"),
            Self::Limit => f.write_str("limit reached"),
            Self::Unavailable => f.write_str("unavailable"),
        }
    }
}

impl std::error::Error for ModelKeysError {}

impl From<rusqlite::Error> for ModelKeysError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

impl From<Error> for ModelKeysError {
    fn from(_: Error) -> Self {
        Self::Unavailable
    }
}

type Res<T> = std::result::Result<T, ModelKeysError>;

/// 32-byte host key for tenant model keys (zeroized on drop, never printed).
#[derive(Clone)]
pub struct ModelKeyEncryptionKey(Zeroizing<[u8; 32]>);

impl ModelKeyEncryptionKey {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Derive from the host's webhook key, which already comes from the host
    /// secret. The domain tag makes the two keys unrelated, so the host runs on
    /// one secret and a leak of one derived key does not reveal the other.
    pub fn derive_from_webhook_key(webhook_key: &crate::webhooks_store::WebhookSecretKey) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"pharos-tenant-model-key-from-webhook-key-v1\0");
        hasher.update(webhook_key.key_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        Self(Zeroizing::new(digest))
    }

    /// A single SHA-256 is not a password KDF: pass a high-entropy host secret
    /// (for example a random 32-byte value from the credential registry), never
    /// a human-chosen passphrase.
    /// The PostgreSQL store encrypts with the same 32-byte key but a distinct
    /// AAD, so a ciphertext cannot be moved between the two backends.
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn derive_from_host_secret(host_secret: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"pharos-tenant-model-key-v1\0");
        hasher.update(host_secret.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        Self(Zeroizing::new(digest))
    }
}

impl fmt::Debug for ModelKeyEncryptionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelKeyEncryptionKey([REDACTED])")
    }
}

/// A decrypted tenant key. `Debug` is redacted so logging a load result cannot
/// print the secret; read it deliberately with [`TenantModelKey::expose`].
pub struct TenantModelKey(Zeroizing<String>);
impl TenantModelKey {
    pub(crate) fn from_secret(secret: String) -> Self { Self(Zeroizing::new(secret)) }
}

impl TenantModelKey {
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for TenantModelKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TenantModelKey([REDACTED])")
    }
}

fn plain(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.chars().any(char::is_control)
        && !value.contains(['/', '\\'])
}

fn aad(tenant_id: &str, key_id: &str, provider: &str) -> Vec<u8> {
    let mut out = b"pharos-tenant-model-key-aad-v1\0".to_vec();
    for part in [tenant_id, key_id, provider] {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part.as_bytes());
    }
    out
}

/// Where a model call's credentials come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// The tenant's own key: the tenant bears the cost and the data flow.
    Tenant,
    /// The platform's key: metered and plan-limited.
    Platform,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Free,
    Paid,
}

impl Plan {
    fn as_str(self) -> &'static str {
        match self {
            Plan::Free => "free",
            Plan::Paid => "paid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// Free plans cannot use the platform key.
    PlatformKeyNotInPlan,
    /// The monthly platform turn quota is used up.
    QuotaExhausted,
}

/// Pure admission rule. A tenant's own key is never blocked by quota: the
/// limit exists to bound the platform's cost.
pub fn decide(plan: Plan, source: KeySource, turns_this_month: u64) -> Decision {
    decide_with(plan, source, turns_this_month, &PlanLimits::default())
}

/// [`decide`] with the operator's configured limits.
pub fn decide_with(
    plan: Plan,
    source: KeySource,
    turns_this_month: u64,
    limits: &PlanLimits,
) -> Decision {
    match (source, plan) {
        (KeySource::Tenant, _) => Decision::Allowed,
        (KeySource::Platform, Plan::Free) => Decision::PlatformKeyNotInPlan,
        (KeySource::Platform, Plan::Paid) => {
            if turns_this_month >= limits.paid_monthly_turns {
                Decision::QuotaExhausted
            } else {
                Decision::Allowed
            }
        }
    }
}

/// UTC month number `year * 12 + (month - 1)` for a Unix millisecond timestamp.
pub fn month_of(unix_ms: i64) -> i64 {
    let days = unix_ms.div_euclid(86_400_000);
    // Civil-from-days (Howard Hinnant), valid for the proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    year * 12 + (month - 1)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeySummary {
    pub key_id: String,
    pub provider: String,
    pub label: String,
    pub created_at: i64,
    pub revoked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub runs: u64,
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

pub struct ModelKeysStore {
    db: Connection,
    tenant_id: String,
    key: ModelKeyEncryptionKey,
    limits: PlanLimits,
}

fn open_db(path: &Path) -> Result<Connection> {
    crate::regular_file(path)?;
    crate::check_sidecars(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let app: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app != MODEL_KEYS_APP || version != MODEL_KEYS_VERSION {
        return Err(Error::UnsupportedDatabase);
    }
    // Freed pages are zeroed, so a revoked key's old ciphertext does not linger
    // in the file's free space.
    conn.pragma_update(None, "secure_delete", true)?;
    Ok(conn)
}

impl TenantRuntime {
    /// The tenant's model-key database, next to its other private stores.
    pub fn model_keys_db_path(&self) -> PathBuf {
        self.root
            .join("tenants")
            .join(self.id.as_str())
            .join("model_keys.sqlite3")
    }
}

impl ModelKeysStore {
    /// Open (creating when absent) the store inside a tenant's private directory.
    pub fn open_for_runtime(runtime: &TenantRuntime, key: ModelKeyEncryptionKey) -> Res<Self> {
        runtime
            .open_database()
            .map_err(|_| ModelKeysError::Unavailable)?;
        Self::open_or_init(&runtime.model_keys_db_path(), runtime.id().as_str(), key)
    }

    /// Open the store only if it already exists, so a read never creates a file.
    pub fn open_if_exists_for_runtime(
        runtime: &TenantRuntime,
        key: ModelKeyEncryptionKey,
    ) -> Res<Option<Self>> {
        runtime
            .open_database()
            .map_err(|_| ModelKeysError::Unavailable)?;
        let path = runtime.model_keys_db_path();
        match fs::symlink_metadata(&path) {
            Ok(_) => Ok(Some(Self {
                db: open_db(&path)?,
                tenant_id: runtime.id().as_str().to_owned(),
                key,
                limits: PlanLimits::default(),
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(ModelKeysError::Unavailable),
        }
    }

    /// `path` is the tenant's own database file. It is created 0600 when absent.
    pub fn open_or_init(
        path: &Path,
        tenant_id: &str,
        key: ModelKeyEncryptionKey,
    ) -> Res<Self> {
        if !path.is_absolute() || !plain(tenant_id, 256) {
            return Err(ModelKeysError::Invalid("path or tenant"));
        }
        match fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match crate::create_db(path, MODEL_KEYS_APP, MODEL_KEYS_VERSION, SCHEMA) {
                    Ok(()) => {}
                    Err(Error::Io(io)) if io.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Err(_) => return Err(ModelKeysError::Unavailable),
        }
        Ok(Self {
            db: open_db(path)?,
            tenant_id: tenant_id.to_owned(),
            key,
            limits: PlanLimits::default(),
        })
    }

    /// Apply the operator's configured limits (default: [`PlanLimits::default`]).
    pub fn with_limits(mut self, limits: PlanLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn limits(&self) -> &PlanLimits {
        &self.limits
    }

    /// Store a tenant's key. `provider` must already be checked against the
    /// worker's fixed provider list by the caller.
    pub fn put_key(
        &mut self,
        provider: &str,
        label: &str,
        secret: &str,
        created_by: &str,
        now_ms: i64,
    ) -> Res<String> {
        // Labels are free text for people ("prod/main" is fine); only control
        // characters and length are restricted.
        let label_ok = !label.is_empty() && label.len() <= 128 && !label.chars().any(char::is_control);
        if !plain(provider, 64)
            || !label_ok
            || !plain(created_by, 512)
            || secret.is_empty()
            || secret.len() > MAX_KEY_BYTES
            || secret.chars().any(char::is_control)
        {
            return Err(ModelKeysError::Invalid("key fields"));
        }
        let key_id = format!("mk_{}", Uuid::new_v4().simple());
        let cipher =
            Aes256Gcm::new_from_slice(self.key.0.as_ref()).map_err(|_| ModelKeysError::Unavailable)?;
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &aad(&self.tenant_id, &key_id, provider),
                },
            )
            .map_err(|_| ModelKeysError::Unavailable)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: i64 = tx.query_row(
            "SELECT count(*) FROM tenant_model_keys WHERE tenant_id = ?1 AND revoked_at IS NULL",
            params![self.tenant_id],
            |r| r.get(0),
        )?;
        if active >= MAX_KEYS_PER_TENANT {
            return Err(ModelKeysError::Limit);
        }
        tx.execute(
            "INSERT INTO tenant_model_keys
                (tenant_id, key_id, provider, label, nonce, ciphertext, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                self.tenant_id,
                key_id,
                provider,
                label,
                nonce.to_vec(),
                ciphertext,
                created_by,
                now_ms
            ],
        )?;
        tx.commit()?;
        Ok(key_id)
    }

    /// Decrypt one active key. Returns `NotFound` for a missing, revoked or
    /// other-tenant key id alike, and `Unavailable` if decryption fails.
    pub fn load_key(&self, key_id: &str) -> Res<(String, TenantModelKey)> {
        if !plain(key_id, 256) {
            return Err(ModelKeysError::NotFound);
        }
        let row: Option<(String, Vec<u8>, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT provider, nonce, ciphertext FROM tenant_model_keys
                 WHERE tenant_id = ?1 AND key_id = ?2 AND revoked_at IS NULL",
                params![self.tenant_id, key_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (provider, nonce, ciphertext) = row.ok_or(ModelKeysError::NotFound)?;
        if nonce.len() != 12 {
            return Err(ModelKeysError::Unavailable);
        }
        let cipher =
            Aes256Gcm::new_from_slice(self.key.0.as_ref()).map_err(|_| ModelKeysError::Unavailable)?;
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: &aad(&self.tenant_id, key_id, &provider),
                    },
                )
                .map_err(|_| ModelKeysError::Unavailable)?,
        );
        let secret = String::from_utf8(plaintext.to_vec()).map_err(|_| ModelKeysError::Unavailable)?;
        Ok((provider, TenantModelKey(Zeroizing::new(secret))))
    }

    pub fn list_keys(&self) -> Res<Vec<KeySummary>> {
        let mut statement = self.db.prepare(
            "SELECT key_id, provider, label, created_at, revoked_at FROM tenant_model_keys
             WHERE tenant_id = ?1 ORDER BY created_at, key_id",
        )?;
        let rows = statement
            .query_map(params![self.tenant_id], |r| {
                Ok(KeySummary {
                    key_id: r.get(0)?,
                    provider: r.get(1)?,
                    label: r.get(2)?,
                    created_at: r.get(3)?,
                    revoked: r.get::<_, Option<i64>>(4)?.is_some(),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Revoke a key and overwrite its stored ciphertext so the secret is gone,
    /// not merely hidden.
    pub fn revoke_key(&mut self, key_id: &str, now_ms: i64) -> Res<()> {
        if !plain(key_id, 256) {
            return Err(ModelKeysError::NotFound);
        }
        let changed = self.db.execute(
            "UPDATE tenant_model_keys SET revoked_at = ?3, nonce = x'', ciphertext = x''
             WHERE tenant_id = ?1 AND key_id = ?2 AND revoked_at IS NULL",
            params![self.tenant_id, key_id, now_ms],
        )?;
        if changed == 0 {
            return Err(ModelKeysError::NotFound);
        }
        Ok(())
    }

    pub fn set_plan(&mut self, plan: Plan, now_ms: i64) -> Res<()> {
        self.db.execute(
            "INSERT INTO tenant_plans (tenant_id, plan, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(tenant_id) DO UPDATE SET plan = excluded.plan, updated_at = excluded.updated_at",
            params![self.tenant_id, plan.as_str(), now_ms],
        )?;
        Ok(())
    }

    /// A tenant with no plan row is `free`.
    pub fn plan(&self) -> Res<Plan> {
        let plan: Option<String> = self
            .db
            .query_row(
                "SELECT plan FROM tenant_plans WHERE tenant_id = ?1",
                params![self.tenant_id],
                |r| r.get(0),
            )
            .optional()?;
        match plan.as_deref() {
            None | Some("free") => Ok(Plan::Free),
            Some("paid") => Ok(Plan::Paid),
            Some(_) => Err(ModelKeysError::Unavailable),
        }
    }

    pub fn usage(&self, month: i64) -> Res<Usage> {
        let row: Option<(i64, i64, i64, i64)> = self
            .db
            .query_row(
                "SELECT runs, turns, input_tokens, output_tokens FROM model_usage_months
                 WHERE tenant_id = ?1 AND month = ?2",
                params![self.tenant_id, month],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let to_u64 = |v: i64| v.max(0) as u64;
        Ok(row.map_or(Usage::default(), |(runs, turns, input, output)| Usage {
            runs: to_u64(runs),
            turns: to_u64(turns),
            input_tokens: to_u64(input),
            output_tokens: to_u64(output),
        }))
    }

    /// Add usage for a month. Counts only ever increase.
    pub fn record_usage(&mut self, month: i64, added: Usage) -> Res<()> {
        let clamp = |v: u64| v.min(i64::MAX as u64 / 4) as i64;
        self.db.execute(
            "INSERT INTO model_usage_months
                (tenant_id, month, runs, turns, input_tokens, output_tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(tenant_id, month) DO UPDATE SET
                runs = MIN(runs + excluded.runs, 4611686018427387903),
                turns = MIN(turns + excluded.turns, 4611686018427387903),
                input_tokens = MIN(input_tokens + excluded.input_tokens, 4611686018427387903),
                output_tokens = MIN(output_tokens + excluded.output_tokens, 4611686018427387903)",
            params![
                self.tenant_id,
                month,
                clamp(added.runs),
                clamp(added.turns),
                clamp(added.input_tokens),
                clamp(added.output_tokens)
            ],
        )?;
        Ok(())
    }

    /// Advisory admission check only: it reads the counters without reserving a
    /// turn, so concurrent callers can all pass at the quota edge. Workers should
    /// call [`ModelKeysStore::reserve_turn`] instead.
    pub fn admit(&self, source: KeySource, now_ms: i64) -> Res<Decision> {
        let turns = self.usage(month_of(now_ms))?.turns;
        Ok(decide_with(self.plan()?, source, turns, &self.limits))
    }

    /// Check the plan and count one model turn in a single immediate transaction,
    /// so two concurrent turns cannot both take the last slot of a quota. The
    /// turn is counted only when it is allowed; a refused turn changes nothing.
    pub fn reserve_turn(&mut self, source: KeySource, now_ms: i64) -> Res<Decision> {
        let month = month_of(now_ms);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let plan: Option<String> = tx
            .query_row(
                "SELECT plan FROM tenant_plans WHERE tenant_id = ?1",
                params![self.tenant_id],
                |r| r.get(0),
            )
            .optional()?;
        let plan = match plan.as_deref() {
            None | Some("free") => Plan::Free,
            Some("paid") => Plan::Paid,
            Some(_) => return Err(ModelKeysError::Unavailable),
        };
        let used: Option<i64> = tx
            .query_row(
                "SELECT turns FROM model_usage_months WHERE tenant_id = ?1 AND month = ?2",
                params![self.tenant_id, month],
                |r| r.get(0),
            )
            .optional()?;
        let decision = decide_with(plan, source, used.unwrap_or(0).max(0) as u64, &self.limits);
        if decision == Decision::Allowed {
            tx.execute(
                "INSERT INTO model_usage_months
                    (tenant_id, month, runs, turns, input_tokens, output_tokens)
                 VALUES (?1, ?2, 0, 1, 0, 0)
                 ON CONFLICT(tenant_id, month) DO UPDATE SET
                    turns = MIN(turns + 1, 4611686018427387903)",
                params![self.tenant_id, month],
            )?;
        }
        tx.commit()?;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn encryption_key() -> ModelKeyEncryptionKey {
        ModelKeyEncryptionKey::derive_from_host_secret("host-secret-for-tests")
    }

    fn store_in(dir: &Path, tenant: &str) -> ModelKeysStore {
        ModelKeysStore::open_or_init(&dir.join("model_keys.sqlite3"), tenant, encryption_key())
            .unwrap()
    }

    fn dir() -> (tempfile::TempDir, std::path::PathBuf) {
        let guard = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(guard.path()).unwrap();
        (guard, base)
    }

    #[test]
    fn key_round_trips_and_is_not_stored_in_clear() {
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a");
        let id = store
            .put_key("openai", "main", "sk-test-0123456789", "alice", NOW)
            .unwrap();
        let (provider, secret) = store.load_key(&id).unwrap();
        assert_eq!(provider, "openai");
        assert_eq!(secret.expose(), "sk-test-0123456789");
        assert!(!format!("{secret:?}").contains("sk-test"));
        let raw = fs::read(base.join("model_keys.sqlite3")).unwrap();
        assert!(!raw.windows(18).any(|w| w == b"sk-test-0123456789"));
        let listed = store.list_keys().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].label, "main");
        assert!(!listed[0].revoked);
    }

    #[test]
    fn keys_of_one_tenant_are_invisible_to_another() {
        let (_guard, base) = dir();
        let mut a = store_in(&base, "tenant-a");
        let id = a.put_key("openai", "a-key", "sk-a-secret-value", "alice", NOW).unwrap();
        // Same file, different tenant id: the row is filtered out.
        let b = store_in(&base, "tenant-b");
        assert_eq!(b.load_key(&id).unwrap_err(), ModelKeysError::NotFound);
        assert!(b.list_keys().unwrap().is_empty());
    }

    #[test]
    fn ciphertext_moved_to_another_row_or_tenant_does_not_decrypt() {
        let (_guard, base) = dir();
        let mut a = store_in(&base, "tenant-a");
        let first = a.put_key("openai", "one", "sk-one-secret-value", "alice", NOW).unwrap();
        let second = a.put_key("openai", "two", "sk-two-secret-value", "alice", NOW + 1).unwrap();
        // Swap the ciphertext of the two rows directly in the database.
        let path = base.join("model_keys.sqlite3");
        let conn = Connection::open(&path).unwrap();
        let (n1, c1): (Vec<u8>, Vec<u8>) = conn
            .query_row(
                "SELECT nonce, ciphertext FROM tenant_model_keys WHERE key_id = ?1",
                params![first],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        conn.execute(
            "UPDATE tenant_model_keys SET nonce = ?1, ciphertext = ?2 WHERE key_id = ?3",
            params![n1, c1, second],
        )
        .unwrap();
        drop(conn);
        assert_eq!(a.load_key(&second).unwrap_err(), ModelKeysError::Unavailable);
        assert!(a.load_key(&first).is_ok());
        // The same ciphertext presented as another tenant's row, or under another
        // provider, also fails: both are bound into the AAD.
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE tenant_model_keys SET tenant_id = 'tenant-b' WHERE key_id = ?1",
            params![first],
        )
        .unwrap();
        drop(conn);
        let b = ModelKeysStore::open_or_init(&path, "tenant-b", encryption_key()).unwrap();
        assert_eq!(b.load_key(&first).unwrap_err(), ModelKeysError::Unavailable);
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE tenant_model_keys SET tenant_id = 'tenant-a', provider = 'other' WHERE key_id = ?1",
            params![first],
        )
        .unwrap();
        drop(conn);
        assert_eq!(a.load_key(&first).unwrap_err(), ModelKeysError::Unavailable);
        // A different host key cannot read anything.
        let other = ModelKeysStore::open_or_init(
            &path,
            "tenant-a",
            ModelKeyEncryptionKey::derive_from_host_secret("another-host-secret"),
        )
        .unwrap();
        assert_eq!(other.load_key(&first).unwrap_err(), ModelKeysError::Unavailable);
    }

    #[test]
    fn revoking_destroys_the_ciphertext() {
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a");
        let id = store.put_key("openai", "main", "sk-revoke-me-please", "alice", NOW).unwrap();
        store.revoke_key(&id, NOW + 5).unwrap();
        assert_eq!(store.load_key(&id).unwrap_err(), ModelKeysError::NotFound);
        assert_eq!(store.revoke_key(&id, NOW + 6).unwrap_err(), ModelKeysError::NotFound);
        assert!(store.list_keys().unwrap()[0].revoked);
        let conn = Connection::open(base.join("model_keys.sqlite3")).unwrap();
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = conn
            .query_row(
                "SELECT nonce, ciphertext FROM tenant_model_keys WHERE key_id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(nonce.is_empty() && ciphertext.is_empty());
    }

    #[test]
    fn revoked_ciphertext_does_not_remain_in_the_file() {
        let (_guard, base) = dir();
        let path = base.join("model_keys.sqlite3");
        let mut store = store_in(&base, "tenant-a");
        let id = store.put_key("openai", "main", "sk-erase-me-from-disk", "alice", NOW).unwrap();
        let ciphertext: Vec<u8> = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT ciphertext FROM tenant_model_keys WHERE key_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(ciphertext.len() >= 16);
        let present = |bytes: &[u8], needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(present(&fs::read(&path).unwrap(), &ciphertext));
        store.revoke_key(&id, NOW + 1).unwrap();
        // secure_delete zeroes the freed space, so the old bytes are gone from the file.
        assert!(!present(&fs::read(&path).unwrap(), &ciphertext));
    }

    #[test]
    fn reserved_turns_stop_exactly_at_the_quota_and_refusals_change_nothing() {
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a");
        let month = month_of(NOW);
        // Free plan: platform turns are refused and not counted.
        assert_eq!(
            store.reserve_turn(KeySource::Platform, NOW).unwrap(),
            Decision::PlatformKeyNotInPlan
        );
        assert_eq!(store.usage(month).unwrap().turns, 0);
        // The tenant's own key is allowed and counted.
        assert_eq!(store.reserve_turn(KeySource::Tenant, NOW).unwrap(), Decision::Allowed);
        assert_eq!(store.usage(month).unwrap().turns, 1);
        // Paid plan: stop exactly at the quota.
        store.set_plan(Plan::Paid, NOW).unwrap();
        store
            .record_usage(month, Usage { turns: PAID_MONTHLY_TURN_QUOTA - 2, ..Usage::default() })
            .unwrap();
        // One turn is already counted from the tenant key above, so one slot remains.
        assert_eq!(store.reserve_turn(KeySource::Platform, NOW).unwrap(), Decision::Allowed);
        assert_eq!(store.usage(month).unwrap().turns, PAID_MONTHLY_TURN_QUOTA);
        assert_eq!(
            store.reserve_turn(KeySource::Platform, NOW).unwrap(),
            Decision::QuotaExhausted
        );
        assert_eq!(store.usage(month).unwrap().turns, PAID_MONTHLY_TURN_QUOTA);
        // Counters never overflow: a huge addition saturates instead of failing.
        store
            .record_usage(month, Usage { turns: u64::MAX, ..Usage::default() })
            .unwrap();
        store
            .record_usage(month, Usage { turns: u64::MAX, ..Usage::default() })
            .unwrap();
        assert!(store.usage(month).unwrap().turns > PAID_MONTHLY_TURN_QUOTA);
    }

    #[test]
    fn invalid_inputs_and_key_count_limit_are_refused() {
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a");
        assert!(store.put_key("", "l", "secret", "a", NOW).is_err());
        assert!(store.put_key("openai", "l", "", "a", NOW).is_err());
        assert!(store.put_key("openai", "l", "bad\nkey", "a", NOW).is_err());
        assert!(store.put_key("openai", "l", &"k".repeat(MAX_KEY_BYTES + 1), "a", NOW).is_err());
        assert!(store.put_key("open/ai", "l", "secret", "a", NOW).is_err());
        // A provider is a fixed identifier, but a label is free text.
        assert!(store.put_key("openai", "prod/main", "sk-label-with-slash", "a", NOW).is_ok());
        assert!(store.put_key("openai", "bad\u{7}label", "sk-label-with-bell", "a", NOW).is_err());
        // prod/main already occupies one slot; fill the remaining capacity with unique labels.
        for i in 0..(MAX_KEYS_PER_TENANT - 1) {
            store
                .put_key("openai", &format!("l-{i}"), &format!("sk-{i}-secret"), "a", NOW + i)
                .unwrap();
        }
        assert_eq!(
            store.put_key("openai", "l-overflow", "sk-one-too-many", "a", NOW + 99).unwrap_err(),
            ModelKeysError::Limit
        );
    }

    #[test]
    fn admission_rule_matches_the_plan_table() {
        assert_eq!(decide(Plan::Free, KeySource::Tenant, 0), Decision::Allowed);
        assert_eq!(decide(Plan::Free, KeySource::Tenant, u64::MAX), Decision::Allowed);
        assert_eq!(decide(Plan::Free, KeySource::Platform, 0), Decision::PlatformKeyNotInPlan);
        assert_eq!(decide(Plan::Paid, KeySource::Platform, 0), Decision::Allowed);
        assert_eq!(
            decide(Plan::Paid, KeySource::Platform, PAID_MONTHLY_TURN_QUOTA - 1),
            Decision::Allowed
        );
        assert_eq!(
            decide(Plan::Paid, KeySource::Platform, PAID_MONTHLY_TURN_QUOTA),
            Decision::QuotaExhausted
        );
        assert_eq!(decide(Plan::Paid, KeySource::Tenant, u64::MAX), Decision::Allowed);
    }

    #[test]
    fn limits_parse_from_text_and_bad_values_never_fall_back() {
        assert_eq!(
            PlanLimits::parse_optional(None).unwrap().paid_monthly_turns,
            PAID_MONTHLY_TURN_QUOTA
        );
        assert_eq!(PlanLimits::parse_optional(Some("12000")).unwrap().paid_monthly_turns, 12_000);
        assert_eq!(PlanLimits::parse_optional(Some(" 7 \n")).unwrap().paid_monthly_turns, 7);
        for bad in ["", "abc", "0", "-5", "1.5", "99999999999"] {
            assert!(PlanLimits::parse_optional(Some(bad)).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn derived_keys_are_domain_separated() {
        let webhook = crate::webhooks_store::WebhookSecretKey::derive_from_host_secret("one-host-secret");
        let from_webhook = ModelKeyEncryptionKey::derive_from_webhook_key(&webhook);
        let from_host = ModelKeyEncryptionKey::derive_from_host_secret("one-host-secret");
        // Same root secret, different purposes: the keys must not coincide.
        assert_ne!(*from_webhook.0, *from_host.0);
        assert_ne!(*from_webhook.0, *webhook.key_bytes());
        // Deterministic for the same input.
        let again = ModelKeyEncryptionKey::derive_from_webhook_key(&webhook);
        assert_eq!(*from_webhook.0, *again.0);
    }

    #[test]
    fn the_quota_is_a_configured_parameter_not_a_constant() {
        assert!(PlanLimits::new(0).is_err());
        assert!(PlanLimits::new(MAX_CONFIGURED_TURN_QUOTA + 1).is_err());
        let limits = PlanLimits::new(3).unwrap();
        assert_eq!(decide_with(Plan::Paid, KeySource::Platform, 2, &limits), Decision::Allowed);
        assert_eq!(
            decide_with(Plan::Paid, KeySource::Platform, 3, &limits),
            Decision::QuotaExhausted
        );
        // The same turn count is fine under the default limit.
        assert_eq!(decide(Plan::Paid, KeySource::Platform, 3), Decision::Allowed);
        // A store applies the configured limit to real reservations.
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a").with_limits(limits);
        store.set_plan(Plan::Paid, NOW).unwrap();
        for _ in 0..3 {
            assert_eq!(store.reserve_turn(KeySource::Platform, NOW).unwrap(), Decision::Allowed);
        }
        assert_eq!(
            store.reserve_turn(KeySource::Platform, NOW).unwrap(),
            Decision::QuotaExhausted
        );
        assert_eq!(store.limits().paid_monthly_turns, 3);
    }

    #[test]
    fn usage_accumulates_per_month_and_drives_admission() {
        let (_guard, base) = dir();
        let mut store = store_in(&base, "tenant-a");
        assert_eq!(store.plan().unwrap(), Plan::Free);
        assert_eq!(store.admit(KeySource::Platform, NOW).unwrap(), Decision::PlatformKeyNotInPlan);
        store.set_plan(Plan::Paid, NOW).unwrap();
        assert_eq!(store.plan().unwrap(), Plan::Paid);
        let month = month_of(NOW);
        store
            .record_usage(month, Usage { runs: 1, turns: 3, input_tokens: 100, output_tokens: 40 })
            .unwrap();
        store
            .record_usage(month, Usage { runs: 1, turns: 2, input_tokens: 10, output_tokens: 5 })
            .unwrap();
        assert_eq!(
            store.usage(month).unwrap(),
            Usage { runs: 2, turns: 5, input_tokens: 110, output_tokens: 45 }
        );
        assert_eq!(store.admit(KeySource::Platform, NOW).unwrap(), Decision::Allowed);
        store
            .record_usage(month, Usage { turns: PAID_MONTHLY_TURN_QUOTA, ..Usage::default() })
            .unwrap();
        assert_eq!(store.admit(KeySource::Platform, NOW).unwrap(), Decision::QuotaExhausted);
        // The next month starts from zero; the tenant's own key was never blocked.
        let next_month_ms = NOW + 40 * 86_400_000;
        assert_eq!(store.admit(KeySource::Platform, next_month_ms).unwrap(), Decision::Allowed);
        assert_eq!(store.admit(KeySource::Tenant, NOW).unwrap(), Decision::Allowed);
        // Usage of one tenant never counts toward another.
        let other = store_in(&base, "tenant-b");
        assert_eq!(other.usage(month).unwrap(), Usage::default());
    }

    #[test]
    fn month_numbers_are_calendar_months() {
        // 2026-11-27 00:00 UTC and 2026-12-01 00:00 UTC.
        let nov = 1_795_737_600_000_i64;
        assert_eq!(month_of(nov), 2026 * 12 + 10);
        assert_eq!(month_of(nov + 4 * 86_400_000), 2026 * 12 + 11);
        // The Unix epoch is January 1970; one day earlier is December 1969.
        assert_eq!(month_of(0), 1970 * 12);
        assert_eq!(month_of(-86_400_000), 1969 * 12 + 11);
        // Leap day belongs to February.
        assert_eq!(month_of(951_782_400_000), 2000 * 12 + 1);
    }

    #[test]
    fn database_is_private_and_foreign_files_are_not_adopted() {
        use std::os::unix::fs::PermissionsExt;
        let (_guard, base) = dir();
        let _ = store_in(&base, "tenant-a");
        let mode = fs::metadata(base.join("model_keys.sqlite3")).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        // A SQLite file with a different application id is refused.
        let foreign = base.join("foreign.sqlite3");
        let conn = Connection::open(&foreign).unwrap();
        conn.pragma_update(None, "application_id", 7_i64).unwrap();
        conn.execute_batch("CREATE TABLE t (x INTEGER);").unwrap();
        drop(conn);
        fs::set_permissions(&foreign, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(ModelKeysStore::open_or_init(&foreign, "tenant-a", encryption_key()).is_err());
        // Relative paths are refused.
        assert!(ModelKeysStore::open_or_init(Path::new("rel.sqlite3"), "tenant-a", encryption_key()).is_err());
    }
}
