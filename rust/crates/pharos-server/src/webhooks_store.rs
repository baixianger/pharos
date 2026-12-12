//! Per-tenant encrypted webhook & routine store (ADR-0013).
//!
//! Stores channel webhook configurations (with AES-256-GCM encrypted secrets
//! bound via AAD to `(tenant_id, channel_id, hook_id)`), atomic per-minute &
//! UTC-day usage counters, append-only non-secret audit entries, webhook event
//! statuses, and channel routines (cron/webhook/github/linear).
//!
//! Includes a dedicated companion PostgreSQL store (`pub mod pg`) in its own
//! non-sealed schema `pharos_webhooks`.

pub use crate::WebhookAuthMode as AuthMode;
use crate::{Error, Result, TenantRuntime};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use chrono::{Datelike, TimeZone};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const WEBHOOKS_APP: i64 = 0x50485748; // "PHWH"
const WEBHOOKS_VERSION: i64 = 1;

pub const DEFAULT_MAX_BODY_BYTES: u64 = 256 * 1024;
pub const MAX_ALLOWED_BODY_BYTES: u64 = 256 * 1024;
pub const DEFAULT_RATE_PER_MINUTE: u32 = 60;
pub const MAX_RATE_PER_MINUTE: u32 = 10_000;
pub const DEFAULT_DAILY_LIMIT: u32 = 1_000;
pub const MAX_DAILY_LIMIT: u32 = 1_000_000;

pub const AUDIT_EVENT_TYPES: &[&str] = &[
    "created",
    "rotated",
    "revoked",
    "sig_failed",
    "admission_pending",
    "rate_limited",
    "daily_limited",
    "woken",
    "duplicate",
];

pub const ROUTINE_TRIGGER_KINDS: &[&str] = &["cron", "webhook", "github", "linear"];

const SQLITE_SCHEMA: &str = "
CREATE TABLE channel_webhooks (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    hook_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    auth_mode TEXT NOT NULL,
    secret_nonce BLOB NOT NULL,
    secret_ciphertext BLOB NOT NULL,
    max_body_bytes INTEGER NOT NULL,
    rate_per_minute INTEGER NOT NULL,
    daily_limit INTEGER NOT NULL,
    enabled INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_channel_webhooks_tc ON channel_webhooks (tenant_id, channel_id, created_at);

CREATE TABLE webhook_usage_windows (
    tenant_id TEXT NOT NULL,
    hook_id TEXT NOT NULL,
    window_minute INTEGER NOT NULL,
    minute_count INTEGER NOT NULL,
    day_utc INTEGER NOT NULL,
    day_count INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, hook_id)
) STRICT;

CREATE TABLE webhook_audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    hook_id TEXT NOT NULL,
    actor_principal TEXT,
    event_type TEXT NOT NULL,
    event_id TEXT,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_webhook_audit_tch ON webhook_audit (tenant_id, channel_id, hook_id, seq);

CREATE TABLE webhook_events (
    tenant_id TEXT NOT NULL,
    hook_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    delivery_id TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, hook_id, event_id)
) STRICT;
CREATE INDEX idx_webhook_events_delivery ON webhook_events (tenant_id, hook_id, delivery_id, created_at);

CREATE TABLE channel_routines (
    tenant_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    routine_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    trigger_kind TEXT NOT NULL,
    trigger_ref TEXT,
    cron_expr TEXT,
    timezone TEXT NOT NULL,
    instruction TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    next_run_at_ms INTEGER,
    last_run_at_ms INTEGER,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_channel_routines_tc ON channel_routines (tenant_id, channel_id, created_at);
CREATE INDEX idx_channel_routines_due ON channel_routines (tenant_id, trigger_kind, enabled, next_run_at_ms);
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhooksError {
    Invalid(String),
    NotFound,
    Conflict,
    Denied,
    Unavailable,
}

impl fmt::Display for WebhooksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg) => write!(f, "invalid: {msg}"),
            Self::NotFound => write!(f, "not found"),
            Self::Conflict => write!(f, "conflict"),
            Self::Denied => write!(f, "denied"),
            Self::Unavailable => write!(f, "unavailable"),
        }
    }
}

impl std::error::Error for WebhooksError {}

impl From<Error> for WebhooksError {
    fn from(e: Error) -> Self {
        match e {
            Error::InvalidPath | Error::InvalidTenantId => Self::Invalid("invalid path".into()),
            Error::NotFound => Self::NotFound,
            Error::Conflict => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

impl From<rusqlite::Error> for WebhooksError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

/// 32-byte host encryption key for channel webhook secrets (zeroized on drop).
#[derive(Clone)]
pub struct WebhookSecretKey(Zeroizing<[u8; 32]>);

impl WebhookSecretKey {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Raw key bytes for deriving other, domain-separated keys from the same
    /// host secret. Crate-internal: never expose this outside the process.
    pub(crate) fn key_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn derive_from_host_secret(host_secret: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"pharos-webhook-secret-key-v1\0");
        hasher.update(host_secret.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        Self(Zeroizing::new(digest))
    }

    fn seal(
        &self,
        tenant_id: &str,
        channel_id: &str,
        hook_id: &str,
        plaintext: &[u8],
    ) -> std::result::Result<(Vec<u8>, Vec<u8>), WebhooksError> {
        let cipher =
            Aes256Gcm::new_from_slice(self.0.as_ref()).map_err(|_| WebhooksError::Unavailable)?;
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let aad = build_aad(tenant_id, channel_id, hook_id)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| WebhooksError::Unavailable)?;
        Ok((nonce.to_vec(), ciphertext))
    }

    fn open(
        &self,
        tenant_id: &str,
        channel_id: &str,
        hook_id: &str,
        nonce: &[u8],
        ciphertext: &[u8],
    ) -> std::result::Result<Zeroizing<Vec<u8>>, WebhooksError> {
        if nonce.len() != 12 {
            return Err(WebhooksError::Unavailable);
        }
        let cipher =
            Aes256Gcm::new_from_slice(self.0.as_ref()).map_err(|_| WebhooksError::Unavailable)?;
        let aad = build_aad(tenant_id, channel_id, hook_id)?;
        let plain = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| WebhooksError::Unavailable)?;
        Ok(Zeroizing::new(plain))
    }
}

impl fmt::Debug for WebhookSecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebhookSecretKey([REDACTED])")
    }
}

fn build_aad(
    tenant_id: &str,
    channel_id: &str,
    hook_id: &str,
) -> std::result::Result<Vec<u8>, WebhooksError> {
    validate_id(tenant_id, "tenant_id")?;
    validate_id(channel_id, "channel_id")?;
    validate_id(hook_id, "hook_id")?;
    let mut out = b"pharos-channel-webhook-secret-v1\0".to_vec();
    for part in [tenant_id.as_bytes(), channel_id.as_bytes(), hook_id.as_bytes()] {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part);
    }
    Ok(out)
}

fn generate_webhook_secret() -> Zeroizing<String> {
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(raw.as_mut());
    Zeroizing::new(format!("phw1_{}", hex::encode(*raw)))
}

fn validate_id(value: &str, field: &str) -> std::result::Result<(), WebhooksError> {
    if value.is_empty()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || value.contains('/')
        || value.contains('\\')
    {
        return Err(WebhooksError::Invalid(format!("invalid {field}")));
    }
    Ok(())
}

fn validate_name(value: &str) -> std::result::Result<String, WebhooksError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(WebhooksError::Invalid("invalid name".into()));
    }
    Ok(trimmed.to_owned())
}

fn validate_instruction(value: &str) -> std::result::Result<String, WebhooksError> {
    if value.trim().is_empty()
        || value.len() > 4096
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(WebhooksError::Invalid("invalid instruction".into()));
    }
    Ok(value.to_owned())
}

fn validate_audit_event_type(value: &str) -> std::result::Result<(), WebhooksError> {
    if !AUDIT_EVENT_TYPES.contains(&value) {
        return Err(WebhooksError::Invalid("invalid audit event type".into()));
    }
    Ok(())
}

fn validate_hook_limits(
    max_body_bytes: u64,
    rate_per_minute: u32,
    daily_limit: u32,
) -> std::result::Result<(), WebhooksError> {
    if !(1..=MAX_ALLOWED_BODY_BYTES).contains(&max_body_bytes) {
        return Err(WebhooksError::Invalid("invalid max_body_bytes".into()));
    }
    if !(1..=MAX_RATE_PER_MINUTE).contains(&rate_per_minute) {
        return Err(WebhooksError::Invalid("invalid rate_per_minute".into()));
    }
    if !(1..=MAX_DAILY_LIMIT).contains(&daily_limit) {
        return Err(WebhooksError::Invalid("invalid daily_limit".into()));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookSummary {
    pub tenant_id: String,
    pub channel_id: String,
    pub hook_id: String,
    pub name: String,
    pub auth_mode: String,
    pub max_body_bytes: u64,
    pub rate_per_minute: u32,
    pub daily_limit: u32,
    pub enabled: bool,
    pub created_by: String,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CreateWebhookResult {
    pub hook: WebhookSummary,
    pub secret: String,
}

impl fmt::Debug for CreateWebhookResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateWebhookResult")
            .field("hook", &self.hook)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RotateWebhookResult {
    pub hook_id: String,
    pub secret: String,
}

impl fmt::Debug for RotateWebhookResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RotateWebhookResult")
            .field("hook_id", &self.hook_id)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub struct CreateWebhookRequest<'a> {
    pub channel_id: &'a str,
    pub name: &'a str,
    pub auth_mode: AuthMode,
    pub max_body_bytes: Option<u64>,
    pub rate_per_minute: Option<u32>,
    pub daily_limit: Option<u32>,
    pub created_by: &'a str,
    pub now_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderBinding {
    pub provider: String,
    pub connection_id: String,
}

pub struct LoadedWebhook {
    pub summary: WebhookSummary,
    pub auth_mode: AuthMode,
    pub secret: Zeroizing<Vec<u8>>,
    /// Opaque credential revision, changed on every rotation.
    pub revision: Vec<u8>,
}

impl fmt::Debug for LoadedWebhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedWebhook")
            .field("summary", &self.summary)
            .field("auth_mode", &self.auth_mode)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimitResult {
    Allowed,
    MinuteLimitExceeded,
    DayLimitExceeded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookAuditEntry {
    pub seq: i64,
    pub tenant_id: String,
    pub channel_id: String,
    pub hook_id: String,
    pub actor_principal: Option<String>,
    pub event_type: String,
    pub event_id: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookEventRecord {
    pub tenant_id: String,
    pub hook_id: String,
    pub event_id: String,
    pub delivery_id: String,
    pub status: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRecord {
    pub tenant_id: String,
    pub channel_id: String,
    pub routine_id: String,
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

pub struct CreateRoutineRequest<'a> {
    pub channel_id: &'a str,
    pub name: &'a str,
    pub trigger_kind: &'a str,
    pub trigger_ref: Option<&'a str>,
    pub cron_expr: Option<&'a str>,
    pub timezone: Option<&'a str>,
    pub instruction: &'a str,
    pub enabled: bool,
    pub created_by: &'a str,
    pub now_ms: i64,
}

pub struct UpdateRoutineRequest<'a> {
    pub name: Option<&'a str>,
    pub trigger_ref: Option<Option<&'a str>>,
    pub cron_expr: Option<&'a str>,
    pub timezone: Option<&'a str>,
    pub instruction: Option<&'a str>,
    pub enabled: Option<bool>,
    pub now_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueRoutine {
    pub routine: RoutineRecord,
    pub scheduled_slot_ms: i64,
}

/// Parsed 5-field standard wall-clock cron schedule: `minute hour dom month dow`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: [bool; 60],
    hours: [bool; 24],
    doms: [bool; 32],
    dom_wildcard: bool,
    months: [bool; 13],
    dows: [bool; 7],
    dow_wildcard: bool,
}

impl CronSchedule {
    pub fn parse(expr: &str) -> std::result::Result<Self, WebhooksError> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(WebhooksError::Invalid(
                "cron expression must have 5 fields".into(),
            ));
        }
        let (min_set, _) = parse_cron_field(fields[0], 0, 59, false)?;
        let (hour_set, _) = parse_cron_field(fields[1], 0, 23, false)?;
        let (dom_set, dom_wild) = parse_cron_field(fields[2], 1, 31, false)?;
        let (month_set, _) = parse_cron_field(fields[3], 1, 12, false)?;
        let (dow_set, dow_wild) = parse_cron_field(fields[4], 0, 7, true)?;

        let mut minutes = [false; 60];
        for v in min_set {
            minutes[v as usize] = true;
        }
        let mut hours = [false; 24];
        for v in hour_set {
            hours[v as usize] = true;
        }
        let mut doms = [false; 32];
        for v in dom_set {
            doms[v as usize] = true;
        }
        let mut months = [false; 13];
        for v in month_set {
            months[v as usize] = true;
        }
        let mut dows = [false; 7];
        for v in dow_set {
            let norm = if v == 7 { 0 } else { v };
            dows[norm as usize] = true;
        }
        Ok(Self {
            minutes,
            hours,
            doms,
            dom_wildcard: dom_wild,
            months,
            dows,
            dow_wildcard: dow_wild,
        })
    }

    fn matches_day(&self, month: u8, dom: u8, dow: u8) -> bool {
        if !self.months[month as usize] {
            return false;
        }
        let dom_match = self.doms[dom as usize];
        let dow_match = self.dows[dow as usize];
        match (self.dom_wildcard, self.dow_wildcard) {
            (true, true) => true,
            (true, false) => dow_match,
            (false, true) => dom_match,
            (false, false) => dom_match || dow_match,
        }
    }
}

fn parse_cron_field(
    field: &str,
    min: u8,
    max: u8,
    allow_sunday_seven: bool,
) -> std::result::Result<(Vec<u8>, bool), WebhooksError> {
    if field.is_empty() {
        return Err(WebhooksError::Invalid("empty cron field".into()));
    }
    let wildcard = field == "*";
    let mut values = Vec::new();
    for part in field.split(',') {
        if part.is_empty() {
            return Err(WebhooksError::Invalid("empty cron list item".into()));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let s: u8 = rhs
                    .parse()
                    .map_err(|_| WebhooksError::Invalid("invalid cron step".into()))?;
                if s == 0 {
                    return Err(WebhooksError::Invalid("cron step must be >= 1".into()));
                }
                (lhs, s)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, if allow_sunday_seven { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let start = parse_cron_num(a, min, max)?;
            let end = parse_cron_num(b, min, max)?;
            if start > end {
                return Err(WebhooksError::Invalid("cron range start > end".into()));
            }
            (start, end)
        } else {
            let n = parse_cron_num(range_part, min, max)?;
            if part.contains('/') {
                (n, if allow_sunday_seven { 6 } else { max })
            } else {
                (n, n)
            }
        };
        let mut cur = start;
        while cur <= end {
            values.push(cur);
            match cur.checked_add(step) {
                Some(next) => cur = next,
                None => break,
            }
        }
    }
    if values.is_empty() {
        return Err(WebhooksError::Invalid("cron field matched no values".into()));
    }
    Ok((values, wildcard))
}

fn parse_cron_num(s: &str, min: u8, max: u8) -> std::result::Result<u8, WebhooksError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(WebhooksError::Invalid("invalid cron number".into()));
    }
    let v: u8 = s
        .parse()
        .map_err(|_| WebhooksError::Invalid("cron number out of range".into()))?;
    if v < min || v > max {
        return Err(WebhooksError::Invalid("cron number out of bounds".into()));
    }
    Ok(v)
}

/// Convert Unix days since 1970-01-01 to `(year, month 1..=12, day 1..=31, dow 0=Sun..=6=Sat)`.
/// Uses Howard Hinnant's civil-from-days algorithm.
fn utc_date_from_days(z: i64) -> (i64, u8, u8, u8) {
    // 1970-01-01 was Thursday (4).
    let dow = (z + 4).rem_euclid(7) as u8;
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = mp + if mp < 10 { 3 } else { -9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u8, d as u8, dow)
}

/// Compute the next UTC firing timestamp in ms strictly after `after_ms`,
/// bounded to 366 days ahead.
pub fn next_fire_ms(expr: &str, after_ms: i64) -> std::result::Result<i64, WebhooksError> {
    let sched = CronSchedule::parse(expr)?;
    let start_minute = after_ms.div_euclid(60_000).saturating_add(1);
    let max_minutes: i64 = 366 * 24 * 60;
    let end_minute = start_minute.saturating_add(max_minutes);

    let mut cur_min = start_minute;
    while cur_min < end_minute {
        let day = cur_min.div_euclid(1440);
        let (_, month, dom, dow) = utc_date_from_days(day);
        if !sched.matches_day(month, dom, dow) {
            cur_min = (day + 1) * 1440;
            continue;
        }
        let minute_of_day = cur_min.rem_euclid(1440);
        let hour = (minute_of_day / 60) as usize;
        if !sched.hours[hour] {
            cur_min = day * 1440 + ((hour as i64) + 1) * 60;
            continue;
        }
        let minute = (minute_of_day % 60) as usize;
        if sched.minutes[minute] {
            return Ok(cur_min * 60_000);
        }
        cur_min += 1;
    }
    Err(WebhooksError::Invalid(
        "no matching cron fire time within 366 days".into(),
    ))
}

/// Trim and validate against the bundled IANA database, preserving the supplied name.
pub(crate) fn normalize_timezone(timezone: Option<&str>) -> std::result::Result<&str, WebhooksError> {
    let name = timezone.unwrap_or("UTC").trim();
    let name = if name.is_empty() { "UTC" } else { name };
    name.parse::<chrono_tz::Tz>()
        .map_err(|_| WebhooksError::Invalid("invalid IANA timezone".into()))?;
    Ok(name)
}

/// Next UTC instant strictly after `after_ms`, interpreting cron as local wall time.
/// Spring gaps resolve to the first valid local minute after the gap on the same
/// date (02:30 -> 03:00, not 03:30). Overlaps use only the earlier UTC occurrence;
/// once it has passed, the later occurrence is never eligible. Resolve afresh with
/// the bundled IANA DST rules on every call, including claims and timezone edits.
pub fn next_fire_ms_in_tz(
    expr: &str,
    timezone: &str,
    after_ms: i64,
) -> std::result::Result<i64, WebhooksError> {
    let name = normalize_timezone(Some(timezone))?;
    if name == "UTC" {
        return next_fire_ms(expr, after_ms);
    }
    let tz: chrono_tz::Tz = name
        .parse()
        .map_err(|_| WebhooksError::Invalid("invalid IANA timezone".into()))?;
    let sched = CronSchedule::parse(expr)?;
    let after = chrono::DateTime::from_timestamp_millis(after_ms)
        .ok_or_else(|| WebhooksError::Invalid("cron timestamp out of range".into()))?;
    let end_ms = after_ms.saturating_add(366 * 86_400_000);
    let mut date = after.with_timezone(&tz).date_naive();
    // Include both endpoint dates; UTC filtering enforces the 366-day bound.
    for _ in 0..=367 {
        if sched.matches_day(
            date.month() as u8,
            date.day() as u8,
            date.weekday().num_days_from_sunday() as u8,
        ) {
            let mut next = None;
            for hour in 0..24 {
                if !sched.hours[hour] {
                    continue;
                }
                for minute in 0..60 {
                    if !sched.minutes[minute] {
                        continue;
                    }
                    let mut local = date.and_hms_opt(hour as u32, minute as u32, 0).unwrap();
                    // A missing date has no valid time on that day and is skipped.
                    let instant = loop {
                        if let Some(instant) = tz.from_local_datetime(&local).earliest() {
                            break Some(instant.timestamp_millis());
                        }
                        match local.checked_add_signed(chrono::TimeDelta::minutes(1)) {
                            Some(later) if later.date() == date => local = later,
                            _ => break None,
                        }
                    };
                    if let Some(ms) = instant {
                        if ms > after_ms && ms <= end_ms {
                            next = Some(next.map_or(ms, |prev: i64| prev.min(ms)));
                        }
                    }
                }
            }
            if let Some(ms) = next {
                return Ok(ms);
            }
        }
        date = date
            .succ_opt()
            .ok_or_else(|| WebhooksError::Invalid("cron date out of range".into()))?;
    }
    Err(WebhooksError::Invalid(
        "no matching cron fire time within 366 days".into(),
    ))
}

impl TenantRuntime {
    pub fn webhooks_db_path(&self) -> PathBuf {
        self.root
            .join("tenants")
            .join(self.id.as_str())
            .join("webhooks.sqlite3")
    }
}

fn open_webhooks_db(path: &Path) -> Result<Connection> {
    crate::regular_file(path)?;
    crate::check_sidecars(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let actual_app: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if actual_app != WEBHOOKS_APP || version != WEBHOOKS_VERSION {
        return Err(Error::UnsupportedDatabase);
    }
    // Additive migration: retain reservations across process restarts and upgrades.
    conn.execute_batch("CREATE TABLE IF NOT EXISTS webhook_admissions (
        tenant_id TEXT NOT NULL, hook_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
        body_digest BLOB NOT NULL, created_at INTEGER NOT NULL,
        PRIMARY KEY (tenant_id, hook_id, delivery_id)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS provider_webhook_bindings (
        tenant_id TEXT NOT NULL, hook_id TEXT NOT NULL, provider TEXT NOT NULL,
        connection_id TEXT NOT NULL, PRIMARY KEY (tenant_id, hook_id)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS github_recovery_requests (
        tenant_id TEXT NOT NULL, request_key TEXT NOT NULL, connection_id TEXT NOT NULL,
        hook_id TEXT NOT NULL, delivery_id TEXT NOT NULL, status TEXT NOT NULL,
        PRIMARY KEY (tenant_id, request_key)
    ) STRICT;")?;
    Ok(conn)
}

pub struct WebhooksStore {
    db: Connection,
    tenant_id: String,
    key: WebhookSecretKey,
}

/// Serializes a validated admission against hook rotation and revocation.
pub struct WebhookAdmission<'a> { store: &'a WebhooksStore }
impl Drop for WebhookAdmission<'_> {
    fn drop(&mut self) { let _ = self.store.db.execute_batch("ROLLBACK"); }
}

impl WebhooksStore {
    pub fn open_or_init(
        runtime: &TenantRuntime,
        key: WebhookSecretKey,
    ) -> std::result::Result<Self, WebhooksError> {
        runtime.open_database()?;
        let path = runtime.webhooks_db_path();
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match crate::create_db(&path, WEBHOOKS_APP, WEBHOOKS_VERSION, SQLITE_SCHEMA) {
                    Ok(()) => {}
                    Err(Error::Io(io)) if io.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) => return Err(WebhooksError::from(Error::Io(e))),
        }
        let db = open_webhooks_db(&path)?;
        Ok(Self {
            db,
            tenant_id: runtime.id().as_str().to_owned(),
            key,
        })
    }

    pub fn open_if_exists(
        runtime: &TenantRuntime,
        key: WebhookSecretKey,
    ) -> std::result::Result<Option<Self>, WebhooksError> {
        runtime.open_database()?;
        let path = runtime.webhooks_db_path();
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let db = open_webhooks_db(&path)?;
                Ok(Some(Self {
                    db,
                    tenant_id: runtime.id().as_str().to_owned(),
                    key,
                }))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(WebhooksError::from(Error::Io(e))),
        }
    }

    pub fn tenant_id(&self) -> &str {
        &self.tenant_id
    }

    pub fn create_webhook(
        &mut self,
        req: CreateWebhookRequest<'_>,
    ) -> std::result::Result<CreateWebhookResult, WebhooksError> {
        self.create_webhook_inner(req, None)
    }

    pub fn create_provider_webhook(
        &mut self, req: CreateWebhookRequest<'_>, provider: &str, connection_id: &str,
    ) -> std::result::Result<CreateWebhookResult, WebhooksError> {
        if !matches!(provider, "github" | "linear") { return Err(WebhooksError::Invalid("unsupported provider".into())); }
        validate_id(connection_id, "connection_id")?;
        self.create_webhook_inner(req, Some((provider, connection_id)))
    }

    fn create_webhook_inner(
        &mut self, req: CreateWebhookRequest<'_>, provider: Option<(&str, &str)>,
    ) -> std::result::Result<CreateWebhookResult, WebhooksError> {
        validate_id(req.channel_id, "channel_id")?;
        validate_id(req.created_by, "created_by")?;
        let name = validate_name(req.name)?;
        let provider_max = match provider.map(|p| p.0) {
            Some("github") => 25 * 1024 * 1024,
            Some("linear") => 1024 * 1024,
            _ => DEFAULT_MAX_BODY_BYTES,
        };
        let max_body_bytes = req.max_body_bytes.unwrap_or(provider_max);
        let rate_per_minute = req.rate_per_minute.unwrap_or(DEFAULT_RATE_PER_MINUTE);
        let daily_limit = req.daily_limit.unwrap_or(DEFAULT_DAILY_LIMIT);
        if max_body_bytes == 0 || max_body_bytes > provider_max { return Err(WebhooksError::Invalid("invalid max_body_bytes".into())); }
        validate_hook_limits(max_body_bytes.min(MAX_ALLOWED_BODY_BYTES), rate_per_minute, daily_limit)?;

        let hook_id = format!("wh_{}", Uuid::new_v4().simple());
        let plaintext = generate_webhook_secret();
        let (nonce, ciphertext) =
            self.key
                .seal(&self.tenant_id, req.channel_id, &hook_id, plaintext.as_bytes())?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO channel_webhooks (
                tenant_id, channel_id, hook_id, name, auth_mode,
                secret_nonce, secret_ciphertext, max_body_bytes,
                rate_per_minute, daily_limit, enabled, created_by, revoked_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, NULL, ?12)",
            params![
                self.tenant_id,
                req.channel_id,
                hook_id,
                name,
                req.auth_mode.as_str(),
                nonce,
                ciphertext,
                max_body_bytes as i64,
                i64::from(rate_per_minute),
                i64::from(daily_limit),
                req.created_by,
                req.now_ms
            ],
        )?;
        if let Some((provider, connection_id)) = provider {
            tx.execute("INSERT INTO provider_webhook_bindings (tenant_id, hook_id, provider, connection_id) VALUES (?1, ?2, ?3, ?4)",
                params![self.tenant_id, hook_id, provider, connection_id])?;
        }
        tx.execute(
            "INSERT INTO webhook_audit (
                tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'created', NULL, ?5)",
            params![self.tenant_id, req.channel_id, hook_id, req.created_by, req.now_ms],
        )?;
        tx.commit()?;

        let summary = WebhookSummary {
            tenant_id: self.tenant_id.clone(),
            channel_id: req.channel_id.to_owned(),
            hook_id,
            name,
            auth_mode: req.auth_mode.as_str().to_owned(),
            max_body_bytes,
            rate_per_minute,
            daily_limit,
            enabled: true,
            created_by: req.created_by.to_owned(),
            revoked_at: None,
            created_at: req.now_ms,
        };
        Ok(CreateWebhookResult {
            hook: summary,
            secret: (*plaintext).clone(),
        })
    }

    pub fn list_webhooks(
        &self,
        channel_id: &str,
    ) -> std::result::Result<Vec<WebhookSummary>, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        let mut stmt = self.db.prepare(
            "SELECT tenant_id, channel_id, hook_id, name, auth_mode,
                    max_body_bytes, rate_per_minute, daily_limit, enabled,
                    created_by, revoked_at, created_at
             FROM channel_webhooks
             WHERE tenant_id = ?1 AND channel_id = ?2
             ORDER BY created_at ASC, hook_id ASC",
        )?;
        let rows = stmt
            .query_map(params![self.tenant_id, channel_id], map_webhook_summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_webhook_summary(
        &self,
        hook_id: &str,
    ) -> std::result::Result<Option<WebhookSummary>, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        self.db
            .query_row(
                "SELECT tenant_id, channel_id, hook_id, name, auth_mode,
                        max_body_bytes, rate_per_minute, daily_limit, enabled,
                        created_by, revoked_at, created_at
                 FROM channel_webhooks
                 WHERE tenant_id = ?1 AND hook_id = ?2",
                params![self.tenant_id, hook_id],
                map_webhook_summary,
            )
            .optional()
            .map_err(WebhooksError::from)
    }

    /// Persist an operator redelivery request before the external call. A retry
    /// with the same key never repeats a potentially successful GitHub action.
    pub fn reserve_github_recovery(&mut self, request_key: &str, connection: &str, hook: &str, delivery: &str) -> std::result::Result<Option<String>, WebhooksError> {
        for (v, name) in [(request_key, "request_key"), (connection, "connection"), (hook, "hook"), (delivery, "delivery")] { validate_id(v, name)?; }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<(String, String, String, String)> = tx.query_row(
            "SELECT connection_id, hook_id, delivery_id, status FROM github_recovery_requests WHERE tenant_id = ?1 AND request_key = ?2",
            params![self.tenant_id, request_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
        if let Some((c, h, d, status)) = prior {
            if c != connection || h != hook || d != delivery { return Err(WebhooksError::Conflict); }
            tx.commit()?;
            return Ok(Some(status));
        }
        tx.execute("INSERT INTO github_recovery_requests VALUES (?1, ?2, ?3, ?4, ?5, 'outcomeUnknown')",
            params![self.tenant_id, request_key, connection, hook, delivery])?;
        tx.commit()?;
        Ok(None)
    }
    pub fn finish_github_recovery(&mut self, request_key: &str, status: &str) -> std::result::Result<(), WebhooksError> {
        if !matches!(status, "requested" | "providerRejected") { return Err(WebhooksError::Invalid("invalid recovery status".into())); }
        self.db.execute("UPDATE github_recovery_requests SET status = ?1 WHERE tenant_id = ?2 AND request_key = ?3",
            params![status, self.tenant_id, request_key])?;
        Ok(())
    }

    pub fn admission_guard<'a>(&'a self, hook_id: &str, revision: &[u8]) -> std::result::Result<WebhookAdmission<'a>, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let current: rusqlite::Result<Option<Vec<u8>>> = self.db.query_row(
            "SELECT secret_nonce FROM channel_webhooks WHERE tenant_id = ?1 AND hook_id = ?2 AND enabled = 1 AND revoked_at IS NULL",
            params![self.tenant_id, hook_id], |r| r.get(0)).optional();
        match current {
            Ok(Some(nonce)) if nonce == revision => Ok(WebhookAdmission { store: self }),
            Ok(Some(_)) => { let _ = self.db.execute_batch("ROLLBACK"); Err(WebhooksError::Conflict) },
            Ok(None) => { let _ = self.db.execute_batch("ROLLBACK"); Err(WebhooksError::NotFound) },
            Err(e) => { let _ = self.db.execute_batch("ROLLBACK"); Err(e.into()) },
        }
    }

    pub fn provider_binding(&self, hook_id: &str) -> std::result::Result<Option<ProviderBinding>, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        self.db.query_row("SELECT provider, connection_id FROM provider_webhook_bindings WHERE tenant_id = ?1 AND hook_id = ?2", params![self.tenant_id, hook_id],
            |r| Ok(ProviderBinding { provider: r.get(0)?, connection_id: r.get(1)? })).optional().map_err(WebhooksError::from)
    }

    pub fn load_active_webhook(
        &self,
        hook_id: &str,
    ) -> std::result::Result<Option<LoadedWebhook>, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        let row: Option<(WebhookSummary, Vec<u8>, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT tenant_id, channel_id, hook_id, name, auth_mode,
                        max_body_bytes, rate_per_minute, daily_limit, enabled,
                        created_by, revoked_at, created_at, secret_nonce, secret_ciphertext
                 FROM channel_webhooks
                 WHERE tenant_id = ?1 AND hook_id = ?2 AND enabled = 1 AND revoked_at IS NULL",
                params![self.tenant_id, hook_id],
                |r| {
                    let summary = map_webhook_summary(r)?;
                    let nonce: Vec<u8> = r.get(12)?;
                    let ct: Vec<u8> = r.get(13)?;
                    Ok((summary, nonce, ct))
                },
            )
            .optional()?;
        let Some((summary, nonce, ct)) = row else {
            return Ok(None);
        };
        let auth_mode = AuthMode::parse(&summary.auth_mode).ok_or(WebhooksError::Unavailable)?;
        let secret =
            self.key
                .open(&summary.tenant_id, &summary.channel_id, &summary.hook_id, &nonce, &ct)?;
        Ok(Some(LoadedWebhook {
            summary,
            auth_mode,
            secret,
            revision: nonce,
        }))
    }

    pub fn rotate_webhook(
        &mut self,
        channel_id: &str,
        hook_id: &str,
        actor_principal: &str,
        now_ms: i64,
    ) -> std::result::Result<RotateWebhookResult, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(hook_id, "hook_id")?;
        validate_id(actor_principal, "actor_principal")?;
        let plaintext = generate_webhook_secret();
        let (nonce, ciphertext) =
            self.key
                .seal(&self.tenant_id, channel_id, hook_id, plaintext.as_bytes())?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: Option<(i64, Option<i64>)> = tx
            .query_row(
                "SELECT enabled, revoked_at FROM channel_webhooks
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND hook_id = ?3",
                params![self.tenant_id, channel_id, hook_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match active {
            None => return Err(WebhooksError::NotFound),
            Some((enabled, revoked_at)) if enabled == 0 || revoked_at.is_some() => {
                return Err(WebhooksError::Conflict);
            }
            Some(_) => {}
        }
        tx.execute(
            "UPDATE channel_webhooks SET secret_nonce = ?1, secret_ciphertext = ?2
             WHERE tenant_id = ?3 AND channel_id = ?4 AND hook_id = ?5",
            params![nonce, ciphertext, self.tenant_id, channel_id, hook_id],
        )?;
        tx.execute(
            "INSERT INTO webhook_audit (
                tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'rotated', NULL, ?5)",
            params![self.tenant_id, channel_id, hook_id, actor_principal, now_ms],
        )?;
        tx.commit()?;
        Ok(RotateWebhookResult {
            hook_id: hook_id.to_owned(),
            secret: (*plaintext).clone(),
        })
    }

    pub fn revoke_webhook(
        &mut self,
        channel_id: &str,
        hook_id: &str,
        actor_principal: &str,
        now_ms: i64,
    ) -> std::result::Result<(), WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(hook_id, "hook_id")?;
        validate_id(actor_principal, "actor_principal")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE channel_webhooks SET enabled = 0, revoked_at = COALESCE(revoked_at, ?1)
             WHERE tenant_id = ?2 AND channel_id = ?3 AND hook_id = ?4",
            params![now_ms, self.tenant_id, channel_id, hook_id],
        )?;
        if updated == 0 {
            return Err(WebhooksError::NotFound);
        }
        tx.execute(
            "INSERT INTO webhook_audit (
                tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'revoked', NULL, ?5)",
            params![self.tenant_id, channel_id, hook_id, actor_principal, now_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Read-only check of whether current minute or UTC day window is already full.
    pub fn peek_usage_limit(
        &self,
        hook_id: &str,
        now_ms: i64,
    ) -> std::result::Result<RateLimitResult, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        let (enabled, revoked_at, rate_per_minute, daily_limit): (i64, Option<i64>, i64, i64) =
            self.db
                .query_row(
                    "SELECT enabled, revoked_at, rate_per_minute, daily_limit
                     FROM channel_webhooks
                     WHERE tenant_id = ?1 AND hook_id = ?2",
                    params![self.tenant_id, hook_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or(WebhooksError::NotFound)?;
        if enabled == 0 || revoked_at.is_some() {
            return Err(WebhooksError::NotFound);
        }
        let usage: Option<(i64, i64, i64, i64)> = self
            .db
            .query_row(
                "SELECT window_minute, minute_count, day_utc, day_count
                 FROM webhook_usage_windows
                 WHERE tenant_id = ?1 AND hook_id = ?2",
                params![self.tenant_id, hook_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let cur_min = now_ms.div_euclid(60_000);
        let cur_day = now_ms.div_euclid(86_400_000);
        let (min_count, day_count) = match usage {
            Some((pm, pmc, pd, pdc)) => (
                if pm == cur_min { pmc } else { 0 },
                if pd == cur_day { pdc } else { 0 },
            ),
            None => (0, 0),
        };
        if min_count >= rate_per_minute {
            return Ok(RateLimitResult::MinuteLimitExceeded);
        }
        if day_count >= daily_limit {
            return Ok(RateLimitResult::DayLimitExceeded);
        }
        Ok(RateLimitResult::Allowed)
    }

    /// Reserve an authenticated delivery once. The nonce fences a request that
    /// authenticated before a concurrent rotation or revocation committed.
    pub fn reserve_delivery(
        &mut self, hook_id: &str, delivery_id: &str, body_digest: &[u8],
        revision: &[u8], now_ms: i64,
    ) -> std::result::Result<RateLimitResult, WebhooksError> {
        validate_id(delivery_id, "delivery_id")?;
        self.charge_usage(hook_id, now_ms, Some((delivery_id, body_digest, revision)))
    }

    /// Atomically check & increment per-minute and UTC-day usage inside `BEGIN IMMEDIATE`.
    pub fn check_and_increment_usage(
        &mut self,
        hook_id: &str,
        now_ms: i64,
    ) -> std::result::Result<RateLimitResult, WebhooksError> {
        self.charge_usage(hook_id, now_ms, None)
    }

    fn charge_usage(
        &mut self, hook_id: &str, now_ms: i64,
        delivery: Option<(&str, &[u8], &[u8])>,
    ) -> std::result::Result<RateLimitResult, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (enabled, revoked_at, rate_per_minute, daily_limit): (i64, Option<i64>, i64, i64) = tx
            .query_row(
                "SELECT enabled, revoked_at, rate_per_minute, daily_limit
                 FROM channel_webhooks
                 WHERE tenant_id = ?1 AND hook_id = ?2",
                params![self.tenant_id, hook_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or(WebhooksError::NotFound)?;
        if enabled == 0 || revoked_at.is_some() {
            return Err(WebhooksError::NotFound);
        }

        if let Some((delivery_id, digest, revision)) = delivery {
            let current: Vec<u8> = tx.query_row(
                "SELECT secret_nonce FROM channel_webhooks WHERE tenant_id = ?1 AND hook_id = ?2",
                params![self.tenant_id, hook_id], |r| r.get(0))?;
            if current != revision { return Err(WebhooksError::Conflict); }
            let prior: Option<Vec<u8>> = tx.query_row(
                "SELECT body_digest FROM webhook_admissions WHERE tenant_id = ?1 AND hook_id = ?2 AND delivery_id = ?3",
                params![self.tenant_id, hook_id, delivery_id], |r| r.get(0)).optional()?;
            if let Some(prior) = prior {
                if prior != digest { return Err(WebhooksError::Conflict); }
                tx.commit()?;
                return Ok(RateLimitResult::Allowed);
            }
        }
        let cur_min = now_ms.div_euclid(60_000);
        let cur_day = now_ms.div_euclid(86_400_000);
        let usage: Option<(i64, i64, i64, i64)> = tx
            .query_row(
                "SELECT window_minute, minute_count, day_utc, day_count
                 FROM webhook_usage_windows
                 WHERE tenant_id = ?1 AND hook_id = ?2",
                params![self.tenant_id, hook_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let (min_count, day_count) = match usage {
            Some((pm, pmc, pd, pdc)) => (
                if pm == cur_min { pmc } else { 0 },
                if pd == cur_day { pdc } else { 0 },
            ),
            None => (0, 0),
        };
        if min_count >= rate_per_minute {
            tx.commit()?;
            return Ok(RateLimitResult::MinuteLimitExceeded);
        }
        if day_count >= daily_limit {
            tx.commit()?;
            return Ok(RateLimitResult::DayLimitExceeded);
        }

        tx.execute(
            "INSERT INTO webhook_usage_windows (
                tenant_id, hook_id, window_minute, minute_count, day_utc, day_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(tenant_id, hook_id) DO UPDATE SET
                window_minute = excluded.window_minute,
                minute_count = excluded.minute_count,
                day_utc = excluded.day_utc,
                day_count = excluded.day_count",
            params![
                self.tenant_id,
                hook_id,
                cur_min,
                min_count + 1,
                cur_day,
                day_count + 1
            ],
        )?;
        if let Some((delivery_id, digest, _)) = delivery {
            tx.execute("INSERT INTO webhook_admissions (tenant_id, hook_id, delivery_id, body_digest, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.tenant_id, hook_id, delivery_id, digest, now_ms])?;
            // Durable uncertainty: the coordinator may or may not have committed
            // when the process dies before the follow-up event update.
            let event_id = format!("evt_{}", Uuid::new_v4().simple());
            tx.execute("INSERT INTO webhook_events (tenant_id, hook_id, event_id, delivery_id, status, created_at) VALUES (?1, ?2, ?3, ?4, 'admission_pending', ?5)",
                params![self.tenant_id, hook_id, event_id, delivery_id, now_ms])?;
            tx.execute("INSERT INTO webhook_audit (tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at) SELECT tenant_id, channel_id, hook_id, NULL, 'admission_pending', ?1, ?2 FROM channel_webhooks WHERE tenant_id = ?3 AND hook_id = ?4",
                params![event_id, now_ms, self.tenant_id, hook_id])?;
        }
        tx.commit()?;
        Ok(RateLimitResult::Allowed)
    }

    pub fn record_audit(
        &mut self,
        channel_id: &str,
        hook_id: &str,
        actor_principal: Option<&str>,
        event_type: &str,
        event_id: Option<&str>,
        now_ms: i64,
    ) -> std::result::Result<(), WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(hook_id, "hook_id")?;
        if let Some(p) = actor_principal {
            validate_id(p, "actor_principal")?;
        }
        if let Some(eid) = event_id {
            validate_id(eid, "event_id")?;
        }
        validate_audit_event_type(event_type)?;
        self.db.execute(
            "INSERT INTO webhook_audit (
                tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                self.tenant_id,
                channel_id,
                hook_id,
                actor_principal,
                event_type,
                event_id,
                now_ms
            ],
        )?;
        Ok(())
    }

    pub fn list_audit(
        &self,
        channel_id: &str,
        hook_id: &str,
        limit: u32,
    ) -> std::result::Result<Vec<WebhookAuditEntry>, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(hook_id, "hook_id")?;
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM channel_webhooks WHERE tenant_id = ?1 AND channel_id = ?2 AND hook_id = ?3)",
            params![self.tenant_id, channel_id, hook_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(WebhooksError::NotFound);
        }
        let bounded = limit.clamp(1, 500) as i64;
        let mut stmt = self.db.prepare(
            "SELECT seq, tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
             FROM webhook_audit
             WHERE tenant_id = ?1 AND channel_id = ?2 AND hook_id = ?3
             ORDER BY seq DESC
             LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![self.tenant_id, channel_id, hook_id, bounded], |r| {
                Ok(WebhookAuditEntry {
                    seq: r.get(0)?,
                    tenant_id: r.get(1)?,
                    channel_id: r.get(2)?,
                    hook_id: r.get(3)?,
                    actor_principal: r.get(4)?,
                    event_type: r.get(5)?,
                    event_id: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn record_event_and_audit(
        &mut self,
        channel_id: &str,
        hook_id: &str,
        delivery_id: &str,
        duplicate: bool,
        now_ms: i64,
    ) -> std::result::Result<WebhookEventRecord, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(hook_id, "hook_id")?;
        validate_id(delivery_id, "delivery_id")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let existing: Option<(String, String, i64)> = tx
                .query_row(
                    "SELECT event_id, status, created_at
                     FROM webhook_events
                     WHERE tenant_id = ?1 AND hook_id = ?2 AND delivery_id = ?3
                     ORDER BY created_at ASC LIMIT 1",
                    params![self.tenant_id, hook_id, delivery_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((event_id, status, created_at)) = existing {
                let was_pending = status == "admission_pending";
                if was_pending {
                    tx.execute("UPDATE webhook_events SET status = 'woken' WHERE tenant_id = ?1 AND hook_id = ?2 AND event_id = ?3",
                        params![self.tenant_id, hook_id, event_id])?;
                }
                let status = if was_pending { "woken".to_owned() } else { status };
                let audit_type = if duplicate && !was_pending { "duplicate" } else { "woken" };
                tx.execute(
                    "INSERT INTO webhook_audit (
                        tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
                    ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)",
                    params![self.tenant_id, channel_id, hook_id, audit_type, event_id, now_ms],
                )?;
                tx.commit()?;
                return Ok(WebhookEventRecord {
                    tenant_id: self.tenant_id.clone(),
                    hook_id: hook_id.to_owned(),
                    event_id,
                    delivery_id: delivery_id.to_owned(),
                    status,
                    created_at,
                });
            }
        }
        let event_id = format!("evt_{}", Uuid::new_v4().simple());
        // A duplicate with no event row reconciles a previous accepted wake.
        let status = "woken";
        tx.execute(
            "INSERT INTO webhook_events (
                tenant_id, hook_id, event_id, delivery_id, status, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                self.tenant_id,
                hook_id,
                event_id,
                delivery_id,
                status,
                now_ms
            ],
        )?;
        tx.execute(
            "INSERT INTO webhook_audit (
                tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
            ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)",
            params![self.tenant_id, channel_id, hook_id, status, event_id, now_ms],
        )?;
        tx.commit()?;
        Ok(WebhookEventRecord {
            tenant_id: self.tenant_id.clone(),
            hook_id: hook_id.to_owned(),
            event_id,
            delivery_id: delivery_id.to_owned(),
            status: status.to_owned(),
            created_at: now_ms,
        })
    }

    pub fn get_event(
        &self,
        hook_id: &str,
        event_id: &str,
    ) -> std::result::Result<Option<WebhookEventRecord>, WebhooksError> {
        validate_id(hook_id, "hook_id")?;
        validate_id(event_id, "event_id")?;
        self.db
            .query_row(
                "SELECT tenant_id, hook_id, event_id, delivery_id, status, created_at
                 FROM webhook_events
                 WHERE tenant_id = ?1 AND hook_id = ?2 AND event_id = ?3",
                params![self.tenant_id, hook_id, event_id],
                |r| {
                    Ok(WebhookEventRecord {
                        tenant_id: r.get(0)?,
                        hook_id: r.get(1)?,
                        event_id: r.get(2)?,
                        delivery_id: r.get(3)?,
                        status: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(WebhooksError::from)
    }

    pub fn create_routine(
        &mut self,
        req: CreateRoutineRequest<'_>,
    ) -> std::result::Result<RoutineRecord, WebhooksError> {
        validate_id(req.channel_id, "channel_id")?;
        validate_id(req.created_by, "created_by")?;
        let name = validate_name(req.name)?;
        if !ROUTINE_TRIGGER_KINDS.contains(&req.trigger_kind) {
            return Err(WebhooksError::Invalid("invalid trigger_kind".into()));
        }
        if req.trigger_kind == "linear" {
            return Err(WebhooksError::Invalid("linear event routines are not supported".into()));
        }
        let instruction = validate_instruction(req.instruction)?;
        if let Some(tref) = req.trigger_ref {
            validate_id(tref, "trigger_ref")?;
        }
        let tz = normalize_timezone(req.timezone)?;

        let (cron_expr, next_run_at_ms) = if req.trigger_kind == "cron" {
            let expr = req
                .cron_expr
                .ok_or_else(|| WebhooksError::Invalid("cron_expr required".into()))?
                .trim()
                .to_owned();
            let next = next_fire_ms_in_tz(&expr, tz, req.now_ms)?;
            (Some(expr), if req.enabled { Some(next) } else { None })
        } else {
            if req.cron_expr.is_some() {
                return Err(WebhooksError::Invalid(
                    "cron_expr only allowed for cron trigger".into(),
                ));
            }
            (None, None)
        };

        let routine_id = format!("rtn_{}", Uuid::new_v4().simple());
        self.db.execute(
            "INSERT INTO channel_routines (
                tenant_id, channel_id, routine_id, name, trigger_kind, trigger_ref,
                cron_expr, timezone, instruction, enabled, next_run_at_ms, last_run_at_ms,
                created_by, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, ?12, ?13)",
            params![
                self.tenant_id,
                req.channel_id,
                routine_id,
                name,
                req.trigger_kind,
                req.trigger_ref,
                cron_expr,
                tz,
                instruction,
                i64::from(req.enabled),
                next_run_at_ms,
                req.created_by,
                req.now_ms
            ],
        )?;
        Ok(RoutineRecord {
            tenant_id: self.tenant_id.clone(),
            channel_id: req.channel_id.to_owned(),
            routine_id,
            name,
            trigger_kind: req.trigger_kind.to_owned(),
            trigger_ref: req.trigger_ref.map(str::to_owned),
            cron_expr,
            timezone: tz.to_owned(),
            instruction,
            enabled: req.enabled,
            next_run_at_ms,
            last_run_at_ms: None,
            created_by: req.created_by.to_owned(),
            created_at: req.now_ms,
        })
    }

    pub fn list_routines(
        &self,
        channel_id: &str,
    ) -> std::result::Result<Vec<RoutineRecord>, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        let mut stmt = self.db.prepare(
            "SELECT tenant_id, channel_id, routine_id, name, trigger_kind, trigger_ref,
                    cron_expr, timezone, instruction, enabled, next_run_at_ms, last_run_at_ms,
                    created_by, created_at
             FROM channel_routines
             WHERE tenant_id = ?1 AND channel_id = ?2
             ORDER BY created_at ASC, routine_id ASC",
        )?;
        let rows = stmt
            .query_map(params![self.tenant_id, channel_id], map_routine)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn update_routine(
        &mut self,
        channel_id: &str,
        routine_id: &str,
        req: UpdateRoutineRequest<'_>,
    ) -> std::result::Result<RoutineRecord, WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(routine_id, "routine_id")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut cur: RoutineRecord = tx
            .query_row(
                "SELECT tenant_id, channel_id, routine_id, name, trigger_kind, trigger_ref,
                        cron_expr, timezone, instruction, enabled, next_run_at_ms, last_run_at_ms,
                        created_by, created_at
                 FROM channel_routines
                 WHERE tenant_id = ?1 AND channel_id = ?2 AND routine_id = ?3",
                params![self.tenant_id, channel_id, routine_id],
                map_routine,
            )
            .optional()?
            .ok_or(WebhooksError::NotFound)?;

        // Existing unsupported event routines can be disabled or deleted, but
        // must not be presented as configurable or runnable.
        if cur.trigger_kind == "linear" && req.enabled != Some(false) {
            return Err(WebhooksError::Invalid("linear event routines are not supported".into()));
        }
        if let Some(name) = req.name {
            cur.name = validate_name(name)?;
        }
        if let Some(tref) = req.trigger_ref {
            if let Some(v) = tref {
                validate_id(v, "trigger_ref")?;
            }
            cur.trigger_ref = tref.map(str::to_owned);
        }
        let mut schedule_changed = false;
        if let Some(tz) = req.timezone {
            cur.timezone = normalize_timezone(Some(tz))?.to_owned();
            schedule_changed = true;
        }
        if let Some(inst) = req.instruction {
            cur.instruction = validate_instruction(inst)?;
        }
        if let Some(expr) = req.cron_expr {
            if cur.trigger_kind != "cron" {
                return Err(WebhooksError::Invalid(
                    "cron_expr only allowed for cron trigger".into(),
                ));
            }
            let trimmed = expr.trim().to_owned();
            CronSchedule::parse(&trimmed)?;
            cur.cron_expr = Some(trimmed);
            schedule_changed = true;
        }
        if let Some(enabled) = req.enabled {
            if cur.enabled != enabled {
                cur.enabled = enabled;
                schedule_changed = true;
            }
        }
        if cur.trigger_kind == "cron" && schedule_changed {
            cur.next_run_at_ms = if cur.enabled {
                let expr = cur.cron_expr.as_deref().ok_or(WebhooksError::Unavailable)?;
                Some(next_fire_ms_in_tz(expr, &cur.timezone, req.now_ms)?)
            } else {
                None
            };
        }

        tx.execute(
            "UPDATE channel_routines
             SET name = ?1, trigger_ref = ?2, cron_expr = ?3, timezone = ?4,
                 instruction = ?5, enabled = ?6, next_run_at_ms = ?7
             WHERE tenant_id = ?8 AND channel_id = ?9 AND routine_id = ?10",
            params![
                cur.name,
                cur.trigger_ref,
                cur.cron_expr,
                cur.timezone,
                cur.instruction,
                i64::from(cur.enabled),
                cur.next_run_at_ms,
                self.tenant_id,
                channel_id,
                routine_id
            ],
        )?;
        tx.commit()?;
        Ok(cur)
    }

    pub fn delete_routine(
        &mut self,
        channel_id: &str,
        routine_id: &str,
    ) -> std::result::Result<(), WebhooksError> {
        validate_id(channel_id, "channel_id")?;
        validate_id(routine_id, "routine_id")?;
        let deleted = self.db.execute(
            "DELETE FROM channel_routines WHERE tenant_id = ?1 AND channel_id = ?2 AND routine_id = ?3",
            params![self.tenant_id, channel_id, routine_id],
        )?;
        if deleted == 0 {
            return Err(WebhooksError::NotFound);
        }
        Ok(())
    }

    /// Read one channel's due slots. Admission is durable before acknowledge advances them.
    pub fn due_routines(&self, channel: &str, now_ms: i64) -> std::result::Result<Vec<DueRoutine>, WebhooksError> {
        validate_id(channel, "channel_id")?;
        let mut stmt = self.db.prepare("SELECT tenant_id, channel_id, routine_id, name, trigger_kind, trigger_ref, cron_expr, timezone, instruction, enabled, next_run_at_ms, last_run_at_ms, created_by, created_at FROM channel_routines WHERE tenant_id=?1 AND channel_id=?2 AND trigger_kind='cron' AND enabled=1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms<=?3 ORDER BY next_run_at_ms,routine_id")?;
        let due = stmt.query_map(params![self.tenant_id,channel,now_ms], map_routine)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(due.into_iter().map(|routine| DueRoutine { scheduled_slot_ms: routine.next_run_at_ms.expect("due slot"), routine }).collect())
    }

    /// CAS makes duplicate admission/recovery harmless; a failed enqueue leaves the slot due.
    pub fn acknowledge_routine(&mut self, entry: &DueRoutine, now_ms: i64) -> std::result::Result<(), WebhooksError> {
        if entry.routine.tenant_id != self.tenant_id { return Err(WebhooksError::NotFound); }
        let next_ms = entry.routine.cron_expr.as_deref()
            .map(|expr| next_fire_ms_in_tz(expr, &entry.routine.timezone, now_ms)).transpose()?;
        self.db.execute("UPDATE channel_routines SET last_run_at_ms=?1,next_run_at_ms=?2 WHERE tenant_id=?3 AND channel_id=?4 AND routine_id=?5 AND enabled=1 AND next_run_at_ms=?6", params![now_ms,next_ms,self.tenant_id,entry.routine.channel_id,entry.routine.routine_id,entry.scheduled_slot_ms])?;
        Ok(())
    }

}

fn map_webhook_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<WebhookSummary> {
    Ok(WebhookSummary {
        tenant_id: r.get(0)?,
        channel_id: r.get(1)?,
        hook_id: r.get(2)?,
        name: r.get(3)?,
        auth_mode: r.get(4)?,
        max_body_bytes: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(DEFAULT_MAX_BODY_BYTES),
        rate_per_minute: u32::try_from(r.get::<_, i64>(6)?).unwrap_or(DEFAULT_RATE_PER_MINUTE),
        daily_limit: u32::try_from(r.get::<_, i64>(7)?).unwrap_or(DEFAULT_DAILY_LIMIT),
        enabled: r.get::<_, i64>(8)? != 0,
        created_by: r.get(9)?,
        revoked_at: r.get(10)?,
        created_at: r.get(11)?,
    })
}

fn map_routine(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineRecord> {
    Ok(RoutineRecord {
        tenant_id: r.get(0)?,
        channel_id: r.get(1)?,
        routine_id: r.get(2)?,
        name: r.get(3)?,
        trigger_kind: r.get(4)?,
        trigger_ref: r.get(5)?,
        cron_expr: r.get(6)?,
        timezone: r.get(7)?,
        instruction: r.get(8)?,
        enabled: r.get::<_, i64>(9)? != 0,
        next_run_at_ms: r.get(10)?,
        last_run_at_ms: r.get(11)?,
        created_by: r.get(12)?,
        created_at: r.get(13)?,
    })
}

/// Companion PostgreSQL store in dedicated non-sealed schema `pharos_webhooks`.
pub mod pg {
    use super::*;
    use better_auth::seaorm::sea_orm::{
        ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait, Value,
    };

    pub const DEFAULT_APP_ROLE: &str = "pharos_identity_app";

    pub const PG_WEBHOOKS_SCHEMA_DDL: &str = r#"
CREATE SCHEMA IF NOT EXISTS pharos_webhooks;

CREATE TABLE IF NOT EXISTS pharos_webhooks.channel_webhooks (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    hook_id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    auth_mode TEXT NOT NULL,
    secret_nonce BYTEA NOT NULL,
    secret_ciphertext BYTEA NOT NULL,
    max_body_bytes BIGINT NOT NULL,
    rate_per_minute BIGINT NOT NULL,
    daily_limit BIGINT NOT NULL,
    enabled BOOLEAN NOT NULL,
    created_by TEXT COLLATE "C" NOT NULL,
    revoked_at BIGINT,
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pharos_webhooks_tc
    ON pharos_webhooks.channel_webhooks (tenant_id, channel_id, created_at);

CREATE TABLE IF NOT EXISTS pharos_webhooks.webhook_usage_windows (
    tenant_id TEXT COLLATE "C" NOT NULL,
    hook_id TEXT COLLATE "C" NOT NULL,
    window_minute BIGINT NOT NULL,
    minute_count BIGINT NOT NULL,
    day_utc BIGINT NOT NULL,
    day_count BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, hook_id)
);

CREATE TABLE IF NOT EXISTS pharos_webhooks.webhook_audit (
    seq BIGSERIAL PRIMARY KEY,
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    hook_id TEXT COLLATE "C" NOT NULL,
    actor_principal TEXT COLLATE "C",
    event_type TEXT NOT NULL,
    event_id TEXT COLLATE "C",
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pharos_webhooks_audit_tch
    ON pharos_webhooks.webhook_audit (tenant_id, channel_id, hook_id, seq);

CREATE TABLE IF NOT EXISTS pharos_webhooks.webhook_events (
    tenant_id TEXT COLLATE "C" NOT NULL,
    hook_id TEXT COLLATE "C" NOT NULL,
    event_id TEXT COLLATE "C" NOT NULL,
    delivery_id TEXT COLLATE "C" NOT NULL,
    status TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, hook_id, event_id)
);

CREATE INDEX IF NOT EXISTS idx_pharos_webhooks_events_delivery
    ON pharos_webhooks.webhook_events (tenant_id, hook_id, delivery_id, created_at);

CREATE TABLE IF NOT EXISTS pharos_webhooks.channel_routines (
    tenant_id TEXT COLLATE "C" NOT NULL,
    channel_id TEXT COLLATE "C" NOT NULL,
    routine_id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    trigger_kind TEXT NOT NULL,
    trigger_ref TEXT COLLATE "C",
    cron_expr TEXT,
    timezone TEXT NOT NULL,
    instruction TEXT NOT NULL,
    enabled BOOLEAN NOT NULL,
    next_run_at_ms BIGINT,
    last_run_at_ms BIGINT,
    created_by TEXT COLLATE "C" NOT NULL,
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pharos_webhooks_routines_due
    ON pharos_webhooks.channel_routines (tenant_id, trigger_kind, enabled, next_run_at_ms);
"#;

    fn quote_ident(ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }

    pub fn grants_ddl(app_role: &str) -> String {
        let role = quote_ident(app_role);
        format!(
            "GRANT USAGE ON SCHEMA pharos_webhooks TO {role};\n\
             GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA pharos_webhooks TO {role};\n\
             GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA pharos_webhooks TO {role};"
        )
    }

    fn stmt(sql: &str, values: Vec<Value>) -> Statement {
        Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
    }

    pub struct PgWebhooksStore {
        db: DatabaseConnection,
        key: WebhookSecretKey,
    }

    impl PgWebhooksStore {
        pub fn new(db: DatabaseConnection, key: WebhookSecretKey) -> Self {
            Self { db, key }
        }

        pub async fn ensure_schema(
            &self,
            app_role: Option<&str>,
        ) -> std::result::Result<(), WebhooksError> {
            let role = app_role.unwrap_or(DEFAULT_APP_ROLE);
            if role.trim().is_empty() || role.chars().any(char::is_control) {
                return Err(WebhooksError::Invalid("invalid app role".into()));
            }
            let tx = self.db.begin().await.map_err(|_| WebhooksError::Unavailable)?;
            for chunk in PG_WEBHOOKS_SCHEMA_DDL.split(';') {
                let trimmed = chunk.trim();
                if !trimmed.is_empty() {
                    tx.execute_unprepared(trimmed)
                        .await
                        .map_err(|_| WebhooksError::Unavailable)?;
                }
            }
            for chunk in grants_ddl(role).split(';') {
                let trimmed = chunk.trim();
                if !trimmed.is_empty() {
                    tx.execute_unprepared(trimmed)
                        .await
                        .map_err(|_| WebhooksError::Unavailable)?;
                }
            }
            tx.commit().await.map_err(|_| WebhooksError::Unavailable)?;
            Ok(())
        }

        pub async fn create_webhook(
            &self,
            tenant_id: &str,
            req: CreateWebhookRequest<'_>,
        ) -> std::result::Result<CreateWebhookResult, WebhooksError> {
            validate_id(tenant_id, "tenant_id")?;
            validate_id(req.channel_id, "channel_id")?;
            validate_id(req.created_by, "created_by")?;
            let name = validate_name(req.name)?;
            let max_body_bytes = req.max_body_bytes.unwrap_or(DEFAULT_MAX_BODY_BYTES);
            let rate_per_minute = req.rate_per_minute.unwrap_or(DEFAULT_RATE_PER_MINUTE);
            let daily_limit = req.daily_limit.unwrap_or(DEFAULT_DAILY_LIMIT);
            validate_hook_limits(max_body_bytes, rate_per_minute, daily_limit)?;

            let hook_id = format!("wh_{}", Uuid::new_v4().simple());
            let plaintext = generate_webhook_secret();
            let (nonce, ciphertext) =
                self.key
                    .seal(tenant_id, req.channel_id, &hook_id, plaintext.as_bytes())?;

            let tx = self.db.begin().await.map_err(|_| WebhooksError::Unavailable)?;
            tx.execute_raw(stmt(
                "INSERT INTO pharos_webhooks.channel_webhooks (
                    tenant_id, channel_id, hook_id, name, auth_mode,
                    secret_nonce, secret_ciphertext, max_body_bytes,
                    rate_per_minute, daily_limit, enabled, created_by, revoked_at, created_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, true, $11, NULL, $12)",
                vec![
                    tenant_id.to_owned().into(),
                    req.channel_id.to_owned().into(),
                    hook_id.clone().into(),
                    name.clone().into(),
                    req.auth_mode.as_str().to_owned().into(),
                    nonce.into(),
                    ciphertext.into(),
                    (max_body_bytes as i64).into(),
                    i64::from(rate_per_minute).into(),
                    i64::from(daily_limit).into(),
                    req.created_by.to_owned().into(),
                    req.now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| WebhooksError::Unavailable)?;
            tx.execute_raw(stmt(
                "INSERT INTO pharos_webhooks.webhook_audit (
                    tenant_id, channel_id, hook_id, actor_principal, event_type, event_id, created_at
                ) VALUES ($1, $2, $3, $4, 'created', NULL, $5)",
                vec![
                    tenant_id.to_owned().into(),
                    req.channel_id.to_owned().into(),
                    hook_id.clone().into(),
                    req.created_by.to_owned().into(),
                    req.now_ms.into(),
                ],
            ))
            .await
            .map_err(|_| WebhooksError::Unavailable)?;
            tx.commit().await.map_err(|_| WebhooksError::Unavailable)?;

            Ok(CreateWebhookResult {
                hook: WebhookSummary {
                    tenant_id: tenant_id.to_owned(),
                    channel_id: req.channel_id.to_owned(),
                    hook_id,
                    name,
                    auth_mode: req.auth_mode.as_str().to_owned(),
                    max_body_bytes,
                    rate_per_minute,
                    daily_limit,
                    enabled: true,
                    created_by: req.created_by.to_owned(),
                    revoked_at: None,
                    created_at: req.now_ms,
                },
                secret: (*plaintext).clone(),
            })
        }

        pub async fn check_and_increment_usage(
            &self,
            tenant_id: &str,
            hook_id: &str,
            now_ms: i64,
        ) -> std::result::Result<RateLimitResult, WebhooksError> {
            validate_id(tenant_id, "tenant_id")?;
            validate_id(hook_id, "hook_id")?;
            let tx = self.db.begin().await.map_err(|_| WebhooksError::Unavailable)?;
            let row = tx
                .query_one_raw(stmt(
                    "SELECT enabled, revoked_at, rate_per_minute, daily_limit
                     FROM pharos_webhooks.channel_webhooks
                     WHERE tenant_id = $1 AND hook_id = $2
                     FOR UPDATE",
                    vec![tenant_id.to_owned().into(), hook_id.to_owned().into()],
                ))
                .await
                .map_err(|_| WebhooksError::Unavailable)?
                .ok_or(WebhooksError::NotFound)?;
            let enabled: bool = row.try_get("", "enabled").map_err(|_| WebhooksError::Unavailable)?;
            let revoked_at: Option<i64> =
                row.try_get("", "revoked_at").map_err(|_| WebhooksError::Unavailable)?;
            let rate_per_minute: i64 =
                row.try_get("", "rate_per_minute").map_err(|_| WebhooksError::Unavailable)?;
            let daily_limit: i64 =
                row.try_get("", "daily_limit").map_err(|_| WebhooksError::Unavailable)?;
            if !enabled || revoked_at.is_some() {
                return Err(WebhooksError::NotFound);
            }

            let cur_min = now_ms.div_euclid(60_000);
            let cur_day = now_ms.div_euclid(86_400_000);
            let usage = tx
                .query_one_raw(stmt(
                    "SELECT window_minute, minute_count, day_utc, day_count
                     FROM pharos_webhooks.webhook_usage_windows
                     WHERE tenant_id = $1 AND hook_id = $2
                     FOR UPDATE",
                    vec![tenant_id.to_owned().into(), hook_id.to_owned().into()],
                ))
                .await
                .map_err(|_| WebhooksError::Unavailable)?;
            let (min_count, day_count) = match usage {
                Some(u) => {
                    let pm: i64 = u.try_get("", "window_minute").map_err(|_| WebhooksError::Unavailable)?;
                    let pmc: i64 = u.try_get("", "minute_count").map_err(|_| WebhooksError::Unavailable)?;
                    let pd: i64 = u.try_get("", "day_utc").map_err(|_| WebhooksError::Unavailable)?;
                    let pdc: i64 = u.try_get("", "day_count").map_err(|_| WebhooksError::Unavailable)?;
                    (if pm == cur_min { pmc } else { 0 }, if pd == cur_day { pdc } else { 0 })
                }
                None => (0, 0),
            };
            if min_count >= rate_per_minute {
                tx.commit().await.map_err(|_| WebhooksError::Unavailable)?;
                return Ok(RateLimitResult::MinuteLimitExceeded);
            }
            if day_count >= daily_limit {
                tx.commit().await.map_err(|_| WebhooksError::Unavailable)?;
                return Ok(RateLimitResult::DayLimitExceeded);
            }
            tx.execute_raw(stmt(
                "INSERT INTO pharos_webhooks.webhook_usage_windows (
                    tenant_id, hook_id, window_minute, minute_count, day_utc, day_count
                 ) VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (tenant_id, hook_id) DO UPDATE SET
                    window_minute = EXCLUDED.window_minute,
                    minute_count = EXCLUDED.minute_count,
                    day_utc = EXCLUDED.day_utc,
                    day_count = EXCLUDED.day_count",
                vec![
                    tenant_id.to_owned().into(),
                    hook_id.to_owned().into(),
                    cur_min.into(),
                    (min_count + 1).into(),
                    cur_day.into(),
                    (day_count + 1).into(),
                ],
            ))
            .await
            .map_err(|_| WebhooksError::Unavailable)?;
            tx.commit().await.map_err(|_| WebhooksError::Unavailable)?;
            Ok(RateLimitResult::Allowed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    use std::os::unix::fs::PermissionsExt;

    fn temp_runtime() -> (tempfile::TempDir, TenantRuntime) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = TenantCatalog::initialize(dir.path().join("catalog")).unwrap();
        let tid = TenantId::parse("tenant-wh").unwrap();
        let rt = catalog.bootstrap(&tid).unwrap();
        (dir, rt)
    }

    #[test]
    fn create_list_rotate_revoke_and_aad_encrypt_webhooks() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key.clone()).unwrap();

        let created = store
            .create_webhook(CreateWebhookRequest {
                channel_id: "chan-1",
                name: "CI Deploy",
                auth_mode: AuthMode::HmacSha256,
                max_body_bytes: Some(8192),
                rate_per_minute: Some(5),
                daily_limit: Some(20),
                created_by: "user-1",
                now_ms: 1_000,
            })
            .unwrap();
        assert!(created.secret.starts_with("phw1_"));
        assert!(!format!("{created:?}").contains(&created.secret));
        assert!(!format!("{key:?}").contains("host-secret"));

        let list = store.list_webhooks("chan-1").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], created.hook);

        let loaded = store.load_active_webhook(&created.hook.hook_id).unwrap().unwrap();
        assert_eq!(&*loaded.secret, created.secret.as_bytes());

        // Wrong key cannot decrypt secret.
        let wrong_store = WebhooksStore::open_or_init(
            &rt,
            WebhookSecretKey::derive_from_host_secret("wrong-host-secret"),
        )
        .unwrap();
        assert!(wrong_store.load_active_webhook(&created.hook.hook_id).is_err());

        // Rotate invalidates old secret and records audit without secret.
        let rotated = store
            .rotate_webhook("chan-1", &created.hook.hook_id, "user-1", 2_000)
            .unwrap();
        assert_ne!(rotated.secret, created.secret);
        assert!(!format!("{rotated:?}").contains(&rotated.secret));
        let reloaded = store.load_active_webhook(&created.hook.hook_id).unwrap().unwrap();
        assert_eq!(&*reloaded.secret, rotated.secret.as_bytes());

        // Revoke disables hook immediately.
        store
            .revoke_webhook("chan-1", &created.hook.hook_id, "user-1", 3_000)
            .unwrap();
        assert!(store
            .load_active_webhook(&created.hook.hook_id)
            .unwrap()
            .is_none());
        assert_eq!(
            store.rotate_webhook("chan-1", &created.hook.hook_id, "user-1", 4_000),
            Err(WebhooksError::Conflict)
        );

        let audit = store.list_audit("chan-1", &created.hook.hook_id, 50).unwrap();
        let types: Vec<&str> = audit.iter().map(|a| a.event_type.as_str()).collect();
        assert_eq!(types, vec!["revoked", "rotated", "created"]);
        let audit_json = serde_json::to_string(&audit).unwrap();
        assert!(!audit_json.contains(&created.secret));
        assert!(!audit_json.contains(&rotated.secret));
    }

    #[test]
    fn provider_binding_persists_with_encrypted_hook_and_fences_revision() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key.clone()).unwrap();
        let created = store.create_provider_webhook(CreateWebhookRequest {
            channel_id: "chan-1", name: "GitHub", auth_mode: AuthMode::HmacSha256,
            max_body_bytes: None, rate_per_minute: None, daily_limit: None,
            created_by: "user-1", now_ms: 0,
        }, "github", "connection-1").unwrap();
        assert_eq!(created.hook.max_body_bytes, 25 * 1024 * 1024);
        let hook = created.hook.hook_id;
        let loaded = store.load_active_webhook(&hook).unwrap().unwrap();
        assert_eq!(&*loaded.secret, created.secret.as_bytes());
        drop(store);
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        let binding = store.provider_binding(&hook).unwrap().unwrap();
        assert_eq!((binding.provider.as_str(), binding.connection_id.as_str()), ("github", "connection-1"));
        { let _guard = store.admission_guard(&hook, &loaded.revision).unwrap(); }
        store.rotate_webhook("chan-1", &hook, "user-1", 1).unwrap();
        assert!(matches!(store.admission_guard(&hook, &loaded.revision), Err(WebhooksError::Conflict)));
        let current = store.load_active_webhook(&hook).unwrap().unwrap();
        store.revoke_webhook("chan-1", &hook, "user-1", 2).unwrap();
        assert!(matches!(store.admission_guard(&hook, &current.revision), Err(WebhooksError::NotFound)));
    }

    #[test]
    fn github_recovery_reservation_survives_restart_without_replay() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key.clone()).unwrap();
        assert_eq!(store.reserve_github_recovery("request-1", "connection-1", "42", "73").unwrap(), None);
        drop(store);
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        assert_eq!(store.reserve_github_recovery("request-1", "connection-1", "42", "73").unwrap(), Some("outcomeUnknown".into()));
        assert_eq!(store.reserve_github_recovery("request-1", "connection-1", "42", "74"), Err(WebhooksError::Conflict));
        store.finish_github_recovery("request-1", "requested").unwrap();
        assert_eq!(store.reserve_github_recovery("request-1", "connection-1", "42", "73").unwrap(), Some("requested".into()));
        assert_eq!(store.reserve_github_recovery("request-2", "connection-1", "42", "73").unwrap(), None);
    }

    #[test]
    fn reservation_is_retry_safe_and_fences_rotation_and_revocation() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key.clone()).unwrap();
        let hook = store.create_webhook(CreateWebhookRequest {
            channel_id: "chan-1", name: "Limited", auth_mode: AuthMode::HeaderSecret,
            max_body_bytes: None, rate_per_minute: Some(1), daily_limit: Some(1),
            created_by: "user-1", now_ms: 0,
        }).unwrap().hook.hook_id;
        let loaded = store.load_active_webhook(&hook).unwrap().unwrap();
        assert_eq!(store.reserve_delivery(&hook, "delivery-1", b"digest", &loaded.revision, 1).unwrap(), RateLimitResult::Allowed);
        let pending = store.list_audit("chan-1", &hook, 10).unwrap();
        assert_eq!(pending[0].event_type, "admission_pending");
        let event_id = pending[0].event_id.as_ref().unwrap();
        assert_eq!(store.get_event(&hook, event_id).unwrap().unwrap().status, "admission_pending");
        drop(store);
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        assert_eq!(store.reserve_delivery(&hook, "delivery-1", b"digest", &loaded.revision, 2).unwrap(), RateLimitResult::Allowed);
        let reconciled = store.record_event_and_audit("chan-1", &hook, "delivery-1", true, 2).unwrap();
        assert_eq!(reconciled.status, "woken");
        assert_eq!(store.reserve_delivery(&hook, "delivery-1", b"different", &loaded.revision, 2), Err(WebhooksError::Conflict));
        assert_eq!(store.reserve_delivery(&hook, "delivery-2", b"digest", &loaded.revision, 2).unwrap(), RateLimitResult::MinuteLimitExceeded);
        store.rotate_webhook("chan-1", &hook, "user-1", 3).unwrap();
        assert_eq!(store.reserve_delivery(&hook, "delivery-1", b"digest", &loaded.revision, 4), Err(WebhooksError::Conflict));
        let current = store.load_active_webhook(&hook).unwrap().unwrap();
        store.revoke_webhook("chan-1", &hook, "user-1", 5).unwrap();
        assert_eq!(store.reserve_delivery(&hook, "delivery-1", b"digest", &current.revision, 6), Err(WebhooksError::NotFound));
    }

    #[test]
    fn rate_and_daily_limits_roll_over_atomically() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        let created = store
            .create_webhook(CreateWebhookRequest {
                channel_id: "chan-1",
                name: "Limited",
                auth_mode: AuthMode::HeaderSecret,
                max_body_bytes: None,
                rate_per_minute: Some(2),
                daily_limit: Some(3),
                created_by: "user-1",
                now_ms: 0,
            })
            .unwrap();
        let hid = &created.hook.hook_id;

        // Minute 0: 2 allowed, 3rd hits per-minute cap.
        assert_eq!(store.check_and_increment_usage(hid, 1_000).unwrap(), RateLimitResult::Allowed);
        assert_eq!(store.check_and_increment_usage(hid, 2_000).unwrap(), RateLimitResult::Allowed);
        assert_eq!(
            store.check_and_increment_usage(hid, 3_000).unwrap(),
            RateLimitResult::MinuteLimitExceeded
        );

        // Minute 1: minute rolls over, 3rd daily call allowed, 4th hits daily cap.
        assert_eq!(store.check_and_increment_usage(hid, 61_000).unwrap(), RateLimitResult::Allowed);
        assert_eq!(
            store.check_and_increment_usage(hid, 62_000).unwrap(),
            RateLimitResult::DayLimitExceeded
        );

        // Next UTC day: both minute and daily counters roll over.
        assert_eq!(
            store.check_and_increment_usage(hid, 86_400_000 + 1_000).unwrap(),
            RateLimitResult::Allowed
        );
    }

    #[test]
    fn cron_parser_next_fire_and_single_claim_work_deterministically() {
        // 2026-11-27T00:00:00Z
        let t0 = 1_795_737_600_000i64;
        assert_eq!(next_fire_ms("*/15 * * * *", t0).unwrap(), t0 + 15 * 60_000);
        assert_eq!(next_fire_ms("0 0 * * *", t0).unwrap(), t0 + 86_400_000);
        assert_eq!(next_fire_ms("30 1-3 * * *", t0).unwrap(), t0 + 90 * 60_000);
        assert_eq!(next_fire_ms("0 12 * * 5", t0 - 1_000).unwrap(), t0 + 12 * 3_600_000); // 2026-11-27 is Friday (5)
        assert!(CronSchedule::parse("bad cron").is_err());
        assert!(CronSchedule::parse("60 * * * *").is_err());
        assert!(CronSchedule::parse("0 */0 * * *").is_err());

        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        let r = store
            .create_routine(CreateRoutineRequest {
                channel_id: "chan-1",
                name: "Hourly Check",
                trigger_kind: "cron",
                trigger_ref: None,
                cron_expr: Some("0 * * * *"),
                timezone: Some("UTC"),
                instruction: "Summarize open tasks.",
                enabled: true,
                created_by: "user-1",
                now_ms: t0,
            })
            .unwrap();
        let first_slot = t0 + 3_600_000;
        assert_eq!(r.next_run_at_ms, Some(first_slot));

        // Before slot: nothing claimed.
        assert!(store.due_routines("chan-1", first_slot - 1).unwrap().is_empty());

        // Reading the due slot does not consume it; admission acknowledgement advances it.
        let claimed = store.due_routines("chan-1", first_slot).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].scheduled_slot_ms, first_slot);
        assert_eq!(claimed[0].routine.next_run_at_ms, Some(first_slot));
        // Failed admission does not consume the slot, and other channels cannot take it.
        assert_eq!(store.due_routines("chan-1", first_slot).unwrap().len(), 1);
        assert!(store.due_routines("other", first_slot).unwrap().is_empty());
        store.acknowledge_routine(&claimed[0], first_slot).unwrap();
        store.acknowledge_routine(&claimed[0], first_slot).unwrap();
        assert_eq!(store.list_routines("chan-1").unwrap()[0].next_run_at_ms, Some(first_slot + 3_600_000));

        // Immediate retry at same timestamp claims nothing!
        assert!(store.due_routines("chan-1", first_slot).unwrap().is_empty());
    }

    #[test]
    fn cron_iana_weekdays_and_europe_dst_offsets() {
        let cases = [
            (
                "30 9 * * 1-5",
                "America/New_York",
                "2026-03-05T00:00:00Z",
                1772721000000,
            ),
            (
                "30 9 * * 1-5",
                "America/New_York",
                "2026-03-06T14:30:00Z",
                1773063000000,
            ),
            (
                "30 9 * * 1-5",
                "America/New_York",
                "2026-10-30T00:00:00Z",
                1793367000000,
            ),
            (
                "30 9 * * 1-5",
                "America/New_York",
                "2026-11-02T00:00:00Z",
                1793629800000,
            ),
            (
                "0 8 * * *",
                "Europe/Copenhagen",
                "2026-03-28T00:00:00Z",
                1774681200000,
            ),
            (
                "0 8 * * *",
                "Europe/Copenhagen",
                "2026-03-29T00:00:00Z",
                1774764000000,
            ),
            (
                "0 8 * * *",
                "Europe/Copenhagen",
                "2026-10-24T00:00:00Z",
                1792821600000,
            ),
            (
                "0 8 * * *",
                "Europe/Copenhagen",
                "2026-10-25T00:00:00Z",
                1792911600000,
            ),
        ];
        for (expr, tz, after, expected) in cases {
            let after = chrono::DateTime::parse_from_rfc3339(after)
                .unwrap()
                .timestamp_millis();
            assert_eq!(
                next_fire_ms_in_tz(expr, tz, after).unwrap(),
                expected,
                "{expr} {tz} {after}"
            );
        }
    }

    #[test]
    fn cron_iana_gaps_and_first_overlap_only() {
        for (tz, expr, after, first, next, second) in [
            (
                "America/New_York",
                "30 2 * * *",
                1772953140000,
                1772953200000,
                1773037800000,
                None,
            ),
            (
                "Europe/Copenhagen",
                "30 2 * * *",
                1774745940000,
                1774746000000,
                1774830600000,
                None,
            ),
            (
                "America/New_York",
                "30 1 * * *",
                1793509200000,
                1793511000000,
                1793601000000,
                Some(1793514600000),
            ),
            (
                "Europe/Copenhagen",
                "30 2 * * *",
                1792886400000,
                1792888200000,
                1792978200000,
                Some(1792891800000),
            ),
        ] {
            assert_eq!(next_fire_ms_in_tz(expr, tz, after).unwrap(), first, "{tz}");
            assert_eq!(next_fire_ms_in_tz(expr, tz, first).unwrap(), next, "{tz}");
            if let Some(second) = second {
                assert_eq!(
                    next_fire_ms_in_tz(expr, tz, second).unwrap(),
                    next,
                    "{tz} repeated hour"
                );
            }
        }
    }

    fn cron_timezone_create<'a>(timezone: Option<&'a str>, now_ms: i64) -> CreateRoutineRequest<'a> {
        CreateRoutineRequest {
            channel_id: "chan-tz",
            name: "Timezone check",
            trigger_kind: "cron",
            trigger_ref: None,
            cron_expr: Some("30 9 * * 1-5"),
            timezone,
            instruction: "Check tasks.",
            enabled: true,
            created_by: "user-1",
            now_ms,
        }
    }

    fn cron_timezone_patch(timezone: Option<&str>, now_ms: i64) -> UpdateRoutineRequest<'_> {
        UpdateRoutineRequest {
            name: None,
            trigger_ref: None,
            cron_expr: None,
            timezone,
            instruction: None,
            enabled: None,
            now_ms,
        }
    }

    #[test]
    fn cron_timezone_defaults_validation_patch_and_claim() {
        let (_dir, rt) = temp_runtime();
        let key = WebhookSecretKey::derive_from_host_secret("host-secret-fixture");
        let mut store = WebhooksStore::open_or_init(&rt, key).unwrap();
        let t0 = 1772668800000; // 2026-03-05T00:00:00Z
        for tz in [
            None,
            Some(""),
            Some(" \t "),
            Some("UTC"),
            Some(" UTC "),
            Some("Etc/UTC"),
        ] {
            let r = store.create_routine(cron_timezone_create(tz, t0)).unwrap();
            assert_eq!(
                r.timezone,
                if tz == Some("Etc/UTC") {
                    "Etc/UTC"
                } else {
                    "UTC"
                }
            );
            assert_eq!(r.next_run_at_ms, Some(t0 + 9 * 3600000 + 30 * 60000));
            store.delete_routine("chan-tz", &r.routine_id).unwrap();
        }
        let r = store
            .create_routine(cron_timezone_create(None, t0))
            .unwrap();
        for bad in ["Not/AZone", "UTC-5", "GMT+1"] {
            assert!(matches!(
                store.create_routine(cron_timezone_create(Some(bad), t0)),
                Err(WebhooksError::Invalid(_))
            ));
            assert!(matches!(
                store.update_routine("chan-tz", &r.routine_id, cron_timezone_patch(Some(bad), t0)),
                Err(WebhooksError::Invalid(_))
            ));
        }
        // Names are accepted exactly when the bundled IANA database recognizes them.
        assert_eq!(
            normalize_timezone(Some("EST")).is_ok(),
            "EST".parse::<chrono_tz::Tz>().is_ok()
        );
        let patched = store
            .update_routine(
                "chan-tz",
                &r.routine_id,
                cron_timezone_patch(Some(" America/New_York "), t0),
            )
            .unwrap();
        assert_eq!(patched.timezone, "America/New_York");
        assert_eq!(patched.next_run_at_ms, Some(1772721000000));
        assert_eq!(store.list_routines("chan-tz").unwrap()[0], patched);
        let thursday = store.due_routines("chan-tz", 1772721000000).unwrap();
        assert_eq!(thursday.len(), 1);
        store.acknowledge_routine(&thursday[0], 1772721000000).unwrap();
        assert_eq!(store.list_routines("chan-tz").unwrap()[0].next_run_at_ms, Some(1772807400000));
        // Claim Friday's pre-DST slot; Monday must use the new EDT offset.
        let claims = store.due_routines("chan-tz", 1772807400000).unwrap();
        assert_eq!(claims.len(), 1);
        store.acknowledge_routine(&claims[0], 1772807400000).unwrap();
        assert_eq!(store.list_routines("chan-tz").unwrap()[0].next_run_at_ms, Some(1773063000000));
        assert!(store.due_routines("chan-tz", 1772807400000).unwrap().is_empty());
        let reset = store
            .update_routine("chan-tz", &r.routine_id, cron_timezone_patch(Some(" "), t0))
            .unwrap();
        assert_eq!(reset.timezone, "UTC");
        assert_eq!(reset.next_run_at_ms, Some(t0 + 34200000));
    }

    #[test]
    fn pg_webhooks_schema_and_grants_match_companion_conventions() {
        for needle in [
            "CREATE SCHEMA IF NOT EXISTS pharos_webhooks",
            "pharos_webhooks.channel_webhooks",
            "pharos_webhooks.webhook_usage_windows",
            "pharos_webhooks.webhook_audit",
            "pharos_webhooks.webhook_events",
            "pharos_webhooks.channel_routines",
        ] {
            assert!(pg::PG_WEBHOOKS_SCHEMA_DDL.contains(needle), "missing {needle}");
        }
        let grants = pg::grants_ddl(pg::DEFAULT_APP_ROLE);
        assert!(grants.contains("GRANT USAGE ON SCHEMA pharos_webhooks TO \"pharos_identity_app\""));
        assert!(grants.contains(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA pharos_webhooks TO \"pharos_identity_app\""
        ));
        assert!(grants.contains(
            "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA pharos_webhooks TO \"pharos_identity_app\""
        ));
    }
}
