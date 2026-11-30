//! Native Magpie library/plugin quota reuse, with an optional gateway adapter.
//! Passive reads use Pharos-owned retained observations. Explicit refresh reads
//! the native signed-in sources; no reset/spend, login or migration is called.
//!
//! Contract audited at yetone/magpie 88b65d7584a542222dd6314298a467375c6823af
//! (`internal/provider/quotas.go`, `internal/gateway/gateway.go`, MIT).
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use pharos_api::{MachineObservation, MachineProviderUsage, MachineUsageWindow};
use reqwest::{
    Client, Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::error::ApiError;
use crate::machine_discovery::sample_observation;

const SOURCE: &str = "magpie_account_quota";
const MAX_BODY: usize = 512 * 1024;

/// One local owner's Magpie gateway. The mesh remains the remote trust system;
/// a configured URL cannot silently turn another machine's accounts into local
/// readings. Credentials are deliberately absent from Debug and all errors.
pub struct MagpieQuotaClient {
    transport: QuotaTransport,
    // Serialize reads and cache updates: a delayed earlier response must not
    // repopulate account cards after a later access-refused result.
    last_good: tokio::sync::Mutex<Vec<MachineProviderUsage>>,
}

enum QuotaTransport {
    Gateway { endpoint: Url, http: Client },
    Native(NativeQuota),
}

#[derive(Clone)]
struct NativeQuota {
    executable: PathBuf,
    profile: PathBuf,
    javascript: Option<PathBuf>,
    node: PathBuf,
    work: std::sync::Arc<std::sync::Mutex<()>>,
    snapshot: std::sync::Arc<std::sync::RwLock<Vec<MachineProviderUsage>>>,
}

impl std::fmt::Debug for MagpieQuotaClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MagpieQuotaClient").finish_non_exhaustive()
    }
}

impl MagpieQuotaClient {
    pub fn new(origin: &str, token: Option<&str>) -> Result<Self, ApiError> {
        let url =
            Url::parse(origin).map_err(|_| ApiError::invalid_request("invalid Magpie origin"))?;
        let local = url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !local
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || token.is_some_and(|token| token.trim().is_empty())
        {
            return Err(ApiError::invalid_request(
                "Magpie requires a loopback origin; a supplied gateway token must be nonempty",
            ));
        }
        let mut headers = HeaderMap::new();
        if let Some(token) = token {
            let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| ApiError::invalid_request("invalid Magpie gateway credential"))?;
            authorization.set_sensitive(true);
            headers.insert(AUTHORIZATION, authorization);
        }
        let http = Client::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| ApiError::backend_error("initialize Magpie quota reader"))?;
        Ok(Self {
            transport: QuotaTransport::Gateway {
                endpoint: url.join("/v1/magpie/quotas").expect("fixed absolute path"),
                http,
            },
            last_good: tokio::sync::Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn from_env(profile: PathBuf) -> Result<Option<Self>, ApiError> {
        let profile = if profile.is_absolute() {
            profile
        } else {
            std::env::current_dir()
                .map_err(|_| ApiError::backend_error("resolve quota profile"))?
                .join(profile)
        };
        let Some(url) = std::env::var_os("PHAROS_MAGPIE_URL") else {
            let privacy = std::env::var("MAGPIE_NO_ACCOUNTS").unwrap_or_default();
            if !matches!(
                privacy.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false"
            ) {
                return Ok(None);
            }
            let reader = crate::magpie_sessions::MagpieSessionReader::from_env(profile.clone())
                .map_err(ApiError::invalid_request)?;
            return reader
                .map(|reader| {
                    let executable = reader.executable().to_path_buf();
                    let javascript = executable
                        .parent()
                        .map(|path| path.join("pharos-magpie-quota-js/reader.mjs"))
                        .filter(|path| path.is_file());
                    let node = std::env::var_os("PHAROS_NODE")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| {
                            let mut candidates = vec![
                                executable
                                    .parent()
                                    .expect("absolute executable")
                                    .join("node"),
                            ];
                            if let Some(home) = std::env::var_os("HOME") {
                                candidates.push(PathBuf::from(home).join(".local/bin/node"));
                            }
                            candidates.extend([
                                PathBuf::from("/opt/homebrew/bin/node"),
                                PathBuf::from("/usr/local/bin/node"),
                            ]);
                            candidates
                                .into_iter()
                                .find(|path| path.is_file())
                                .unwrap_or_else(|| PathBuf::from("node"))
                        });
                    Self::native(executable, profile, javascript, node)
                })
                .transpose();
        };
        let url = url
            .to_str()
            .ok_or_else(|| ApiError::invalid_request("invalid Magpie origin"))?;
        let token = match std::env::var("PHAROS_MAGPIE_TOKEN") {
            Ok(token) => Some(token),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => {
                return Err(ApiError::invalid_request(
                    "invalid Magpie gateway credential",
                ));
            }
        };
        // Magpie explicitly permits its owning loopback client without a key.
        // A configured key preserves its scope; never substitute another key
        // or retry anonymously after it is refused.
        Self::new(url, token.as_deref()).map(Some)
    }

    /// Embedded readers shipped with Pharos; no Magpie installation or daemon.
    /// Native tokens remain inside the owning helper/CLI and never cross IPC.
    pub fn native(
        executable: PathBuf,
        profile: PathBuf,
        javascript: Option<PathBuf>,
        node: PathBuf,
    ) -> Result<Self, ApiError> {
        if !executable.is_absolute()
            || !executable.is_file()
            || !profile.is_absolute()
            || javascript
                .as_ref()
                .is_some_and(|path| !path.is_absolute() || !path.is_file())
            || (node != std::path::Path::new("node") && (!node.is_absolute() || !node.is_file()))
        {
            return Err(ApiError::invalid_request(
                "native quota readers require valid absolute paths",
            ));
        }
        Ok(Self {
            transport: QuotaTransport::Native(NativeQuota {
                executable,
                profile,
                javascript,
                node,
                work: std::sync::Arc::new(std::sync::Mutex::new(())),
                snapshot: std::sync::Arc::new(std::sync::RwLock::new(Vec::new())),
            }),
            last_good: tokio::sync::Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn is_native(&self) -> bool {
        matches!(self.transport, QuotaTransport::Native(_))
    }

    /// Returns explicit unavailable/stale observations on gateway failure, so
    /// healthy hardware and other providers do not disappear with this source.
    pub async fn read(&self, refresh: bool) -> Vec<MachineProviderUsage> {
        if let QuotaTransport::Native(native) = &self.transport {
            return read_native(native.clone(), refresh).await;
        }
        let mut cached = self.last_good.lock().await;
        match self.fetch(refresh).await {
            Ok(cards) => {
                let mut rows: Vec<_> = cards
                    .into_iter()
                    .filter(|q| q.from.is_empty())
                    .map(map_quota)
                    .collect();
                if rows.is_empty() {
                    rows.push(unavailable("magpie_no_local_account_readings"));
                }
                *cached = rows.clone();
                rows
            }
            Err(reason) => {
                let mut rows = cached.clone();
                // Revoked gateway access must not be disguised as a cached
                // successful read. Do not retain account cards in this case.
                if reason == "magpie_access_refused" {
                    rows.clear();
                    cached.clear();
                }
                if rows.is_empty() {
                    return vec![unavailable(reason)];
                }
                for row in &mut rows {
                    if let Some(observation) = &mut row.observation {
                        if observation.status != "unavailable" {
                            observation.status = "stale".into();
                        }
                        observation.reason = Some(reason.into());
                    }
                    row.status = if row
                        .observation
                        .as_ref()
                        .is_some_and(|o| o.status == "unavailable")
                    {
                        "unavailable".into()
                    } else {
                        "stale".into()
                    };
                    row.error = Some("Magpie quota gateway is unavailable; retained sample has not been refreshed".into());
                }
                rows
            }
        }
    }

    async fn fetch(&self, refresh: bool) -> Result<Vec<Quota>, &'static str> {
        let QuotaTransport::Gateway { endpoint, http } = &self.transport else {
            return Err("magpie_invalid_quota_transport");
        };
        let mut url = endpoint.clone();
        if !refresh {
            url.set_query(Some("kept=1"));
        }
        let mut response = http
            .get(url)
            .send()
            .await
            .map_err(|_| "magpie_gateway_unreachable")?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err("magpie_access_refused");
        }
        if !response.status().is_success() {
            return Err("magpie_gateway_http_error");
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BODY as u64)
        {
            return Err("magpie_response_too_large");
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "magpie_response_incomplete")?
        {
            if body.len() + chunk.len() > MAX_BODY {
                return Err("magpie_response_too_large");
            }
            body.extend_from_slice(&chunk);
        }
        let report: Report =
            serde_json::from_slice(&body).map_err(|_| "magpie_invalid_quota_response")?;
        if report.object != "list" {
            return Err("magpie_invalid_quota_response");
        }
        Ok(report.data)
    }
}

const COMMUNITY_REVISION: &str = "62645eceb78daf84e95e41acb1ddaf02b403daae";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NativeReport {
    payload_version: u32,
    upstream_revision: String,
    object: String,
    data: Vec<Quota>,
    failures: std::collections::HashMap<String, String>,
}

fn parse_native(
    bytes: &[u8],
    revision: &str,
    providers: &[&str],
) -> Result<NativeReport, &'static str> {
    if bytes.len() > MAX_BODY {
        return Err("native_quota_response_too_large");
    }
    let report: NativeReport =
        serde_json::from_slice(bytes).map_err(|_| "native_quota_invalid_response")?;
    if report.payload_version != 1
        || report.upstream_revision != revision
        || report.object != "list"
        || report.data.len() > 200
        || report.data.iter().any(|q| {
            !providers.contains(&q.provider.as_str())
                || q.kind != "subscription"
                || !q.from.is_empty()
        })
        || report.failures.iter().any(|(id, reason)| {
            !providers.contains(&id.as_str())
                || !matches!(
                    reason.as_str(),
                    "native_sign_in_unavailable"
                        | "native_sign_in_changed"
                        | "native_access_refused"
                        | "native_quota_read_failed"
                        | "native_quota_provider_unsupported"
                )
        })
    {
        return Err("native_quota_invalid_response");
    }
    Ok(report)
}

async fn read_native(native: NativeQuota, refresh: bool) -> Vec<MachineProviderUsage> {
    if !refresh
        && let Ok(rows) = native.snapshot.read()
        && !rows.is_empty()
    {
        let mut rows = rows.clone();
        for row in &mut rows {
            if let Some(obs) = &mut row.observation
                && matches!(obs.status.as_str(), "available" | "partial")
            {
                let aged = sample_observation(&obs.source, obs.sampled_at.as_deref(), true, false);
                if aged.status == "stale" {
                    obs.status = aged.status;
                    if obs.reason.is_none() {
                        obs.reason = aged.reason;
                    }
                    row.status = "stale".into();
                }
            }
        }
        return rows;
    }
    // The work owns this lock, not the cancellable async caller. A timed-out
    // caller cannot start another writer over a still-running native helper.
    tokio::task::spawn_blocking(move || {
        let Ok(_work) = native.work.try_lock() else {
            let cached = native
                .snapshot
                .read()
                .map(|rows| rows.clone())
                .unwrap_or_default();
            let mut rows = Vec::new();
            append_native(
                &mut rows,
                Err("native_quota_reader_busy"),
                &["claude", "codex", "cursor", "antigravity"],
                &cached,
            );
            return rows;
        };
        let cached = native
            .snapshot
            .read()
            .map(|rows| rows.clone())
            .unwrap_or_default();
        let input = serde_json::to_vec(&serde_json::json!({"payloadVersion":1,"refresh":refresh}))
            .expect("fixed request");
        let rows = std::thread::scope(|scope| {
            let go = scope.spawn(|| {
                let mut command = Command::new(&native.executable);
                command
                    .arg("--quota-profile")
                    .arg(native.profile.join("native"));
                crate::magpie_sessions::read_helper(command, &input, Duration::from_secs(25))
                    .map_err(|_| "native_quota_helper_unavailable")
                    .and_then(|bytes| {
                        parse_native(
                            &bytes,
                            crate::magpie_sessions::MAGPIE_REVISION,
                            &["claude", "codex"],
                        )
                    })
            });
            let javascript = scope.spawn(|| {
                let script = native
                    .javascript
                    .as_ref()
                    .ok_or("native_quota_js_reader_not_installed")?;
                let mut command = Command::new(&native.node);
                command
                    .arg(script)
                    .arg("--profile")
                    // Preserve the established private JS cache across the bundle rename.
                    .arg(native.profile.join("cursor"));
                crate::magpie_sessions::read_helper(command, &input, Duration::from_secs(35))
                    .map_err(|_| "native_quota_js_reader_unavailable")
                    .and_then(|bytes| {
                        parse_native(&bytes, COMMUNITY_REVISION, &["cursor", "antigravity"])
                    })
            });
            let mut rows = Vec::new();
            append_native(
                &mut rows,
                go.join().unwrap_or(Err("native_quota_helper_unavailable")),
                &["claude", "codex"],
                &cached,
            );
            append_native(
                &mut rows,
                javascript
                    .join()
                    .unwrap_or(Err("native_quota_js_reader_unavailable")),
                &["cursor", "antigravity"],
                &cached,
            );
            rows
        });
        if let Ok(mut snapshot) = native.snapshot.write() {
            *snapshot = rows.clone();
        }
        rows
    })
    .await
    .unwrap_or_else(|_| {
        vec![
            native_unavailable("claude", "native_quota_helper_unavailable"),
            native_unavailable("codex", "native_quota_helper_unavailable"),
            native_unavailable("cursor", "native_quota_js_reader_unavailable"),
            native_unavailable("antigravity", "native_quota_js_reader_unavailable"),
        ]
    })
}

fn append_native(
    rows: &mut Vec<MachineProviderUsage>,
    report: Result<NativeReport, &'static str>,
    providers: &[&str],
    cached: &[MachineProviderUsage],
) {
    match report {
        Ok(report) => {
            let mut mapped: Vec<_> = report.data.into_iter().map(map_quota).collect();
            for row in &mut mapped {
                if let Some(reason) = row.provider.as_ref().and_then(|id| report.failures.get(id)) {
                    // Account revocation/change must clear even a contradictory
                    // cache payload. A transient failure keeps dated values.
                    if reason != "native_quota_read_failed" {
                        *row =
                            native_unavailable(row.provider.as_deref().unwrap_or_default(), reason);
                    } else if let Some(observation) = &mut row.observation
                        && observation.status != "unavailable"
                    {
                        observation.status = "stale".into();
                        row.status = "stale".into();
                        observation.reason = Some(reason.clone());
                    }
                }
            }
            for provider in providers {
                if !mapped
                    .iter()
                    .any(|row| row.provider.as_deref() == Some(provider))
                {
                    mapped.push(native_unavailable(
                        provider,
                        report
                            .failures
                            .get(*provider)
                            .map(String::as_str)
                            .unwrap_or("native_quota_not_read"),
                    ));
                }
            }
            rows.extend(mapped);
        }
        Err(reason) => {
            for provider in providers {
                let mut retained: Vec<_> = cached
                    .iter()
                    .filter(|row| row.provider.as_deref() == Some(provider))
                    .cloned()
                    .collect();
                if retained.is_empty() {
                    retained.push(native_unavailable(provider, reason));
                }
                for row in &mut retained {
                    if let Some(observation) = &mut row.observation {
                        if observation.status != "unavailable" {
                            observation.status = "stale".into();
                            row.status = "stale".into();
                        }
                        observation.reason = Some(reason.into());
                    }
                }
                rows.extend(retained);
            }
        }
    }
}

fn native_unavailable(provider: &str, reason: &str) -> MachineProviderUsage {
    let mut row = unavailable(reason);
    row.id = format!("magpie:{provider}:unavailable");
    row.name = match provider {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "cursor" => "Cursor",
        "antigravity" => "Antigravity",
        _ => provider,
    }
    .into();
    row.provider = Some(provider.into());
    row.quota_kind = Some("subscription".into());
    row.error = Some(
        match reason {
            "native_sign_in_unavailable" => "Native sign-in unavailable",
            "native_sign_in_changed" => "Account changed",
            "native_access_refused" => "Access refused",
            "native_quota_provider_unsupported" => "Quota unsupported",
            "native_quota_not_read" => "Quota not refreshed",
            "native_quota_reader_busy" => "Reader busy",
            "native_quota_helper_unavailable" => "Native reader unavailable",
            "native_quota_js_reader_not_installed" | "native_quota_js_reader_unavailable" => {
                "Quota bundle unavailable"
            }
            _ => "Quota unavailable",
        }
        .into(),
    );
    row
}

#[derive(Deserialize)]
struct Report {
    object: String,
    data: Vec<Quota>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Quota {
    provider: String,
    name: String,
    kind: String,
    #[serde(default)]
    plan: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    windows: Vec<Span>,
    #[serde(default)]
    balance: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    as_of: Option<String>,
    #[serde(default)]
    read_at: Option<String>,
    #[serde(default)]
    read_deferred: bool,
    #[serde(default)]
    from: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Span {
    name: String,
    #[serde(default)]
    used: Option<f64>,
    #[serde(default)]
    resets_at: Option<String>,
    #[serde(default)]
    unlimited: bool,
    #[serde(default)]
    text: bool,
    #[serde(default)]
    display: String,
    #[serde(default)]
    lane: String,
    #[serde(default)]
    pool: String,
    #[serde(default)]
    amount: Option<f64>,
    #[serde(default)]
    limit: Option<f64>,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    balance: Option<f64>,
}

fn nonempty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}
fn finite_nonnegative(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

impl Span {
    fn has_invalid_fields(&self) -> bool {
        self.resets_at
            .as_ref()
            .is_some_and(|s| OffsetDateTime::parse(s, &Rfc3339).is_err())
            || (!self.text
                && !self.unlimited
                && self.balance.is_none()
                && self
                    .used
                    .is_some_and(|n| !n.is_finite() || !(0.0..=100.0).contains(&n)))
            || self.amount.is_some_and(|n| {
                !finite_nonnegative(n) || self.unit.is_empty() || self.limit.is_none()
            })
            || self
                .limit
                .is_some_and(|n| !finite_nonnegative(n) || n <= 0.0 || self.unit.is_empty())
            || self
                .balance
                .is_some_and(|n| !finite_nonnegative(n) || self.unit.is_empty())
    }
}

fn map_span(span: Span) -> Option<MachineUsageWindow> {
    let mut window = MachineUsageWindow {
        label: nonempty(span.name)?,
        group: nonempty(span.lane),
        resets_at: span
            .resets_at
            .filter(|s| OffsetDateTime::parse(s, &Rfc3339).is_ok()),
        unlimited: span.unlimited.then_some(true),
        display: nonempty(span.display),
        unit: nonempty(span.unit),
        ..Default::default()
    };
    // Text, unlimited and wallet balances explicitly say Used is not a
    // percentage. Magpie serializes a zero there; do not turn that into 0%.
    if !span.text && !span.unlimited && span.balance.is_none() {
        window.used_percent = span
            .used
            .filter(|n| n.is_finite() && (0.0..=100.0).contains(n));
    }
    if !span.text && window.unit.is_some() {
        window.limit_amount = span.limit.filter(|n| finite_nonnegative(*n) && *n > 0.0);
        if window.limit_amount.is_some() {
            // Upstream Amount is a Go float with omitempty: a missing amount
            // alongside a known positive counted limit is exactly zero.
            window.used_amount = span.amount.or(Some(0.0)).filter(|n| finite_nonnegative(*n));
        }
        window.balance = span.balance.filter(|n| finite_nonnegative(*n));
    }
    // Pool is shared quota provenance, distinct from a named lane.
    window.shared_pool = nonempty(span.pool);
    (window.used_percent.is_some()
        || window.used_amount.is_some()
        || window.balance.is_some()
        || window.unlimited == Some(true)
        || window.display.is_some())
    .then_some(window)
}

fn map_quota(quota: Quota) -> MachineProviderUsage {
    let identity = serde_json::to_vec(&(&quota.provider, &quota.kind, &quota.user, &quota.name))
        .expect("strings serialize");
    let id = format!("magpie:{:x}", Sha256::digest(identity));
    let sample_times = [quota.read_at.as_ref(), quota.as_of.as_ref()]
        .into_iter()
        .flatten()
        .map(|s| OffsetDateTime::parse(s, &Rfc3339).map(|at| (at, s)))
        .collect::<Result<Vec<_>, _>>()
        .ok();
    let future_sample = sample_times.as_ref().is_some_and(|times| {
        times
            .iter()
            .any(|(at, _)| *at > OffsetDateTime::now_utc() + time::Duration::seconds(5))
    });
    let sample_time = sample_times
        .filter(|_| !future_sample)
        .and_then(|times| times.into_iter().min_by_key(|(at, _)| *at))
        .map(|(_, s)| s.clone());
    let source_windows = quota.windows.len();
    let invalid_fields = quota.windows.iter().any(Span::has_invalid_fields);
    let mut windows: Vec<_> = quota.windows.into_iter().filter_map(map_span).collect();
    let mut balance = nonempty(quota.balance);
    let mut observation = sample_observation(
        SOURCE,
        sample_time.as_deref(),
        !windows.is_empty() || balance.is_some(),
        invalid_fields || source_windows != windows.len(),
    );
    let failed = !quota.error.is_empty();
    if failed
        || quota.provider.is_empty()
        || !matches!(quota.kind.as_str(), "subscription" | "plan" | "balance")
    {
        observation.status = "unavailable".into();
        observation.reason = Some(
            if failed {
                "magpie_account_read_failed"
            } else {
                "magpie_unsupported_quota_card"
            }
            .into(),
        );
    } else if future_sample {
        observation.reason = Some("sample_time_in_future".into());
    } else if (quota.read_deferred || quota.as_of.is_some()) && observation.status != "unavailable"
    {
        observation.status = "stale".into();
        observation.reason = Some(
            if quota.read_deferred {
                "magpie_account_read_deferred"
            } else {
                "magpie_retained_account_reading"
            }
            .into(),
        );
    }
    if observation.status == "unavailable" {
        windows.clear();
        balance = None;
    }
    let status = match observation.status.as_str() {
        "stale" => "stale",
        "unavailable" => "unavailable",
        _ => "connected",
    }
    .to_owned();
    MachineProviderUsage {
        observation: Some(observation),
        id,
        name: quota.name,
        provider: Some(quota.provider),
        quota_kind: Some(quota.kind),
        balance,
        account_label: nonempty(quota.user),
        plan: nonempty(quota.plan),
        installed: false,
        logged_in: (status != "unavailable").then_some(true),
        status,
        windows,
        session_count: None,
        tokens_used: None,
        // Provider error text may contain credentials/URLs. Return a stable
        // category, never reflect the raw vendor response or reqwest error.
        error: failed.then(|| "Magpie reports an unsuccessful account reading".into()),
    }
}

fn unavailable(reason: &str) -> MachineProviderUsage {
    MachineProviderUsage {
        observation: Some(MachineObservation {
            status: "unavailable".into(),
            source: SOURCE.into(),
            sampled_at: None,
            reason: Some(reason.into()),
        }),
        id: "magpie:unavailable".into(),
        name: "Magpie account quota".into(),
        provider: None,
        quota_kind: None,
        balance: None,
        account_label: None,
        plan: None,
        installed: false,
        logged_in: None,
        status: "unavailable".into(),
        windows: Vec::new(),
        session_count: None,
        tokens_used: None,
        error: Some("No local account quota reading is available from Magpie".into()),
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use serde_json::json;

    fn report() -> serde_json::Value {
        json!({"payloadVersion":1,"upstreamRevision":crate::magpie_sessions::MAGPIE_REVISION,"object":"list","data":[{"provider":"codex","name":"Codex","kind":"subscription","user":"fixture","readAt":OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),"windows":[{"name":"5 hours","used":23.0}]}],"failures":{"claude":"native_sign_in_unavailable"}})
    }

    #[tokio::test]
    async fn cached_native_read_does_not_launch_helper() {
        let cached = unavailable("cached_observation");
        let native = NativeQuota {
            executable: "/missing-helper".into(),
            profile: "/unused".into(),
            javascript: None,
            node: "node".into(),
            work: std::sync::Arc::new(std::sync::Mutex::new(())),
            snapshot: std::sync::Arc::new(std::sync::RwLock::new(vec![cached])),
        };
        let rows = read_native(native, false).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]
                .observation
                .as_ref()
                .and_then(|item| item.reason.as_deref()),
            Some("cached_observation")
        );
    }

    #[test]
    fn native_scope_revision_and_remote_origin_are_checked_before_mapping() {
        let valid = report();
        assert!(
            parse_native(
                &serde_json::to_vec(&valid).unwrap(),
                crate::magpie_sessions::MAGPIE_REVISION,
                &["claude", "codex"]
            )
            .is_ok()
        );
        for mutation in [
            json!({"upstreamRevision":"different"}),
            json!({"payloadVersion":2}),
            json!({"object":"other"}),
            json!({"failures":{"copilot":"native_quota_read_failed"}}),
        ] {
            let mut input = valid.clone();
            input
                .as_object_mut()
                .unwrap()
                .extend(mutation.as_object().unwrap().clone());
            assert!(
                parse_native(
                    &serde_json::to_vec(&input).unwrap(),
                    crate::magpie_sessions::MAGPIE_REVISION,
                    &["claude", "codex"]
                )
                .is_err()
            );
        }
        let mut foreign = valid;
        foreign["data"][0]["from"] = json!("another-machine");
        assert!(
            parse_native(
                &serde_json::to_vec(&foreign).unwrap(),
                crate::magpie_sessions::MAGPIE_REVISION,
                &["claude", "codex"]
            )
            .is_err()
        );
    }

    #[test]
    fn native_failed_refresh_retains_dated_values_but_refused_access_clears_them() {
        let mut input = report();
        input["failures"]["codex"] = json!("native_quota_read_failed");
        let parsed = parse_native(
            &serde_json::to_vec(&input).unwrap(),
            crate::magpie_sessions::MAGPIE_REVISION,
            &["claude", "codex"],
        )
        .unwrap();
        let mut rows = vec![];
        append_native(&mut rows, Ok(parsed), &["claude", "codex"], &[]);
        let quota = rows
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(quota.status, "stale");
        assert_eq!(quota.windows[0].used_percent, Some(23.0));
        assert_eq!(
            quota.observation.as_ref().unwrap().sampled_at.as_deref(),
            input["data"][0]["readAt"].as_str()
        );
        input["data"][0]["readAt"] = json!("2099-01-01T00:00:00Z");
        let parsed = parse_native(
            &serde_json::to_vec(&input).unwrap(),
            crate::magpie_sessions::MAGPIE_REVISION,
            &["claude", "codex"],
        )
        .unwrap();
        let mut invalid = vec![];
        append_native(&mut invalid, Ok(parsed), &["claude", "codex"], &[]);
        let invalid = invalid
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(invalid.status, "unavailable");
        assert_eq!(
            invalid.observation.as_ref().unwrap().reason.as_deref(),
            Some("sample_time_in_future")
        );
        input["failures"]["codex"] = json!("native_access_refused");
        let parsed = parse_native(
            &serde_json::to_vec(&input).unwrap(),
            crate::magpie_sessions::MAGPIE_REVISION,
            &["claude", "codex"],
        )
        .unwrap();
        rows.clear();
        append_native(&mut rows, Ok(parsed), &["claude", "codex"], &[]);
        let quota = rows
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(quota.status, "unavailable");
        assert!(quota.windows.is_empty());
        assert!(quota.account_label.is_none());
        assert!(quota.logged_in.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn actual_native_process_preserves_passive_time_refresh_scope_and_healthy_sources() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("native-fixture.py");
        std::fs::write(&executable, format!(r#"#!/usr/bin/env python3
import sys,json,datetime,pathlib
assert sys.argv[1]=='--quota-profile'
r=json.load(sys.stdin)
assert set(r)=={{'payloadVersion','refresh'}} and r['payloadVersion']==1
p=pathlib.Path(sys.argv[2]);p.mkdir(parents=True,exist_ok=True)
with (p/'requests').open('a') as f:f.write(str(r['refresh'])+'\n')
if (p/'fail').exists():raise SystemExit(17)
at=datetime.datetime.now(datetime.timezone.utc).isoformat() if r['refresh'] else '2000-01-01T00:00:00Z'
q={{'provider':'codex','name':'Codex','kind':'subscription','readAt':at,'windows':[{{'name':'5 hours','used':17.0}}]}}
if not r['refresh']:q['asOf']=at
print(json.dumps({{'payloadVersion':1,'upstreamRevision':'{}','object':'list','data':[q],'failures':{{'claude':'native_sign_in_unavailable'}}}}))
"#, crate::magpie_sessions::MAGPIE_REVISION)).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let profile = root.path().join("profile");
        let client =
            MagpieQuotaClient::native(executable, profile.clone(), None, PathBuf::from("node"))
                .unwrap();
        let passive = client.read(false).await;
        let codex = passive
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(
            codex.observation.as_ref().unwrap().sampled_at.as_deref(),
            Some("2000-01-01T00:00:00Z")
        );
        assert_eq!(codex.status, "stale");
        let fresh = client.read(true).await;
        let codex = fresh
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(codex.status, "connected");
        let time = codex.observation.as_ref().unwrap().sampled_at.clone();
        assert_eq!(
            fresh
                .iter()
                .find(|row| row.provider.as_deref() == Some("cursor"))
                .unwrap()
                .status,
            "unavailable"
        );
        std::fs::write(profile.join("native/fail"), b"fixture").unwrap();
        let cached = client.read(false).await;
        assert_eq!(
            cached
                .iter()
                .find(|row| row.provider.as_deref() == Some("codex"))
                .unwrap()
                .status,
            "connected"
        );
        let retained = client.read(true).await;
        let codex = retained
            .iter()
            .find(|row| row.provider.as_deref() == Some("codex"))
            .unwrap();
        assert_eq!(codex.status, "stale");
        assert_eq!(codex.observation.as_ref().unwrap().sampled_at, time);
        assert_eq!(
            std::fs::read_to_string(profile.join("native/requests")).unwrap(),
            "False\nTrue\nTrue\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_native_read_keeps_source_ownership_until_helpers_finish() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("cancel-fixture.py");
        let payload = serde_json::to_string(&report()).unwrap();
        std::fs::write(&executable, format!(r#"#!/usr/bin/env python3
import sys,json,pathlib,time
r=json.load(sys.stdin);p=pathlib.Path(sys.argv[2]);p.mkdir(parents=True,exist_ok=True)
with (p/'requests').open('a') as f:f.write(str(r['refresh'])+'\n')
if r['refresh']:
 (p/'started').write_text('started')
 time.sleep(0.8)
 value=json.loads({payload:?})
 (p/'cache').write_text(json.dumps(value))
else:
 value=json.loads((p/'cache').read_text()) if (p/'cache').exists() else {{'payloadVersion':1,'upstreamRevision':'{revision}','object':'list','data':[],'failures':{{}}}}
print(json.dumps(value))
"#,revision=crate::magpie_sessions::MAGPIE_REVISION)).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let profile = root.path().join("profile");
        let client = std::sync::Arc::new(
            MagpieQuotaClient::native(executable, profile.clone(), None, PathBuf::from("node"))
                .unwrap(),
        );
        let active = client.clone();
        let request = tokio::spawn(async move { active.read(true).await });
        let started = std::time::Instant::now();
        while !profile.join("native/started").exists() {
            assert!(started.elapsed() < Duration::from_secs(3));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        let pending = client.read(false).await;
        assert!(
            pending
                .iter()
                .all(|row| row.observation.as_ref().unwrap().reason.as_deref()
                    == Some("native_quota_reader_busy"))
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("native/requests")).unwrap(),
            "True\n"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
        let completed = client.read(false).await;
        assert!(
            completed
                .iter()
                .any(|row| row.provider.as_deref() == Some("codex") && !row.windows.is_empty())
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("native/requests")).unwrap(),
            "True\n"
        );
    }

    #[test]
    fn native_provider_windows_preserve_percent_labels_and_resets() {
        let now = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        for provider in ["claude", "codex", "cursor", "antigravity"] {
            let card: Quota = serde_json::from_value(json!({
                "provider": provider, "name": provider, "kind": "subscription", "readAt": now,
                "windows": [
                    {"name": "5h", "used": 27.5, "resetsAt": "2026-12-01T10:00:00Z"},
                    {"name": "Weekly", "used": 61, "resetsAt": "2026-12-04T10:00:00Z"}
                ]
            }))
            .unwrap();
            let mapped = map_quota(card);
            assert_eq!(mapped.windows.len(), 2, "{provider}");
            assert_eq!(mapped.windows[0].label, "5h");
            assert_eq!(mapped.windows[0].used_percent, Some(27.5));
            assert_eq!(mapped.windows[1].used_percent, Some(61.0));
            assert_eq!(
                mapped.windows[1].resets_at.as_deref(),
                Some("2026-12-04T10:00:00Z")
            );
            assert_eq!(mapped.observation.unwrap().status, "available");
        }
    }

    #[test]
    fn agy_quota_preserves_pool_windows_without_inventing_account_identity_or_plan() {
        let input = json!({"payloadVersion":1,"upstreamRevision":COMMUNITY_REVISION,"object":"list","data":[{"provider":"antigravity","name":"Antigravity","kind":"subscription","readAt":OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),"windows":[{"name":"5 hours","used":12.0,"pool":"Gemini"}]}],"failures":{}});
        let parsed = parse_native(
            &serde_json::to_vec(&input).unwrap(),
            COMMUNITY_REVISION,
            &["cursor", "antigravity"],
        )
        .unwrap();
        let mut rows = Vec::new();
        append_native(&mut rows, Ok(parsed), &["cursor", "antigravity"], &[]);
        let row = rows
            .iter()
            .find(|row| row.provider.as_deref() == Some("antigravity"))
            .unwrap();
        assert!(row.account_label.is_none());
        assert!(row.plan.is_none());
        assert!(row.session_count.is_none());
        assert!(row.tokens_used.is_none());
        assert_eq!(row.windows[0].used_percent, Some(12.0));
        assert_eq!(row.windows[0].shared_pool.as_deref(), Some("Gemini"));
        assert_eq!(row.observation.as_ref().unwrap().status, "available");
    }
}
