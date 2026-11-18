//! Direct reuse of Magpie's supported quota gateway; no vendor parsers or auth
//! files are duplicated here. Ordinary reads request `kept=1`; only an explicit
//! refresh asks Magpie for its normal on-demand report. Never call reset/spend,
//! configuration, login or account-migration endpoints.
//!
//! Contract audited at yetone/magpie 88b65d7584a542222dd6314298a467375c6823af
//! (`internal/provider/quotas.go`, `internal/gateway/gateway.go`, MIT).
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
    endpoint: Url,
    http: Client,
    // Serialize reads and cache updates: a delayed earlier response must not
    // repopulate account cards after a later access-refused result.
    last_good: tokio::sync::Mutex<Vec<MachineProviderUsage>>,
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
            endpoint: url.join("/v1/magpie/quotas").expect("fixed absolute path"),
            http,
            last_good: tokio::sync::Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn from_env() -> Result<Option<Self>, ApiError> {
        let Some(url) = std::env::var_os("PHAROS_MAGPIE_URL") else {
            return Ok(None);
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

    /// Returns explicit unavailable/stale observations on gateway failure, so
    /// healthy hardware and other providers do not disappear with this source.
    pub async fn read(&self, refresh: bool) -> Vec<MachineProviderUsage> {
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
        let mut url = self.endpoint.clone();
        if !refresh {
            url.set_query(Some("kept=1"));
        }
        let mut response = self
            .http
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
    let sample_time = [quota.read_at.as_ref(), quota.as_of.as_ref()]
        .into_iter()
        .flatten()
        .map(|s| OffsetDateTime::parse(s, &Rfc3339).map(|at| (at, s)))
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .filter(|times| {
            times
                .iter()
                .all(|(at, _)| *at <= OffsetDateTime::now_utc() + time::Duration::seconds(5))
        })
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
