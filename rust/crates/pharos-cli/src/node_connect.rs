//! Outbound WSS Execution Node agent (`pharos node connect`, ADR-0008 / ADR-0009).
//!
//! Uses an RFC 6455 WebSocket client over loopback TCP or certificate-validated
//! TLS. Local `CapabilityPolicy` and `AuditLog` are re-evaluated on
//! every dispatched operation; Server-mirrored summaries are strictly advisory.

use crate::node_audit::{AuditEvent, AuditLog, Decision};
use crate::node_policy::{Capability, CapabilityPolicy, PolicyError};
use crate::tenant_commands::{default_node_policy_path, load_or_default_policy, private_read};
use base64::Engine as _;
use pharos_protocol::node_stream::{
    NODE_STREAM_PROTOCOL_VERSION, NodeCapability, NodeCapabilityPolicySummary, NodeDesktopArtifact,
    NodeDesktopControlRequest, NodeDesktopControlResult, NodeOperationKind, NodeStreamClientFrame,
    NodeStreamErrorCode, NodeStreamServerFrame,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

mod authorized_directories;
mod operation_journal;
mod session_relay;
mod session_events;
mod connection_status;
mod worktree_authority;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_FS_ENTRIES: usize = 500;
const RECEIPT_CACHE_CAP: usize = 1024;
const DEFAULT_SHELL_TIMEOUT_MS: u64 = 30_000;
const MAX_SHELL_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_SHELL_MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_SHELL_OUTPUT_BYTES: usize = 1024 * 1024;

pub const HELP: &str = "pharos node connect [--tenant ID] [--node-dir ABS] [--enroll-only] (first run opens browser and enrolls; --enroll-only returns before streaming; reconnect reuses saved Node credential); explicit: --base-url URL --origin ORIGIN --tenant ID --device-file ABS [--policy-file ABS] [--audit-log ABS] [--owner-base|--node-base URL --owner-token-file|--node-token-file ABS] [--grant-file ABS --journal-dir ABS] [--status-file ABS] [--once] [--max-reconnects N]";

#[derive(Debug, Clone)]
pub struct ConnectConfig {
    pub base_url: Url,
    pub origin: Url,
    pub tenant: String,
    pub device_file: PathBuf,
    pub policy_file: PathBuf,
    pub audit_log: Option<PathBuf>,
    pub owner_base: Option<Url>,
    pub owner_token_file: Option<PathBuf>,
    pub grant_file: Option<PathBuf>,
    pub journal_dir: Option<PathBuf>,
    pub once: bool,
    pub max_reconnects: Option<usize>,
    pub status_file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct DeviceIdentity {
    node_id: String,
    credential: String,
}

#[derive(Debug, Clone)]
struct OwnerEndpoint {
    base: Url,
    token_file: PathBuf,
}

struct ReceiptCache {
    order: VecDeque<String>,
    map: HashMap<String, NodeStreamClientFrame>,
}

impl ReceiptCache {
    fn new() -> Self {
        Self {
            order: VecDeque::new(),
            map: HashMap::new(),
        }
    }

    fn get(&self, op_id: &str) -> Option<&NodeStreamClientFrame> {
        self.map.get(op_id)
    }

    fn insert(&mut self, op_id: String, frame: NodeStreamClientFrame) {
        if self.map.contains_key(&op_id) {
            self.map.insert(op_id, frame);
            return;
        }
        if self.order.len() >= RECEIPT_CACHE_CAP {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            }
        }
        self.order.push_back(op_id.clone());
        self.map.insert(op_id, frame);
    }
}

pub fn execute(args: Vec<String>) -> Result<Value, String> {
    let config = parse_args(args)?;
    run_with_config(config)
}

fn parse_args(args: Vec<String>) -> Result<ConnectConfig, String> {
    let mut opts: HashMap<String, String> = HashMap::new();
    let mut once = false;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--once" {
            if once {
                return Err("duplicate --once".into());
            }
            once = true;
            continue;
        }
        if !arg.starts_with("--") || opts.contains_key(&arg) {
            return Err("invalid or duplicate option".into());
        }
        let val = it.next().ok_or("missing option value")?;
        if arg == "--once" {
            return Err("unexpected value".into());
        }
        if val.starts_with("--") {
            return Err("missing option value".into());
        }
        opts.insert(arg, val);
    }
    let allowed = [
        "--base-url",
        "--origin",
        "--tenant",
        "--device-file",
        "--policy-file",
        "--audit-log",
        "--owner-base",
        "--owner-token-file",
        "--node-base",
        "--node-token-file",
        "--max-reconnects",
        "--grant-file",
        "--journal-dir",
        "--status-file",
    ];
    if opts.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option".into());
    }
    // Prefer canonical --owner-* keys; --node-* are terminology aliases.
    if let Some(v) = opts.remove("--node-base") {
        if opts.contains_key("--owner-base") {
            return Err("--node-base and --owner-base conflict".into());
        }
        opts.insert("--owner-base".into(), v);
    }
    if let Some(v) = opts.remove("--node-token-file") {
        if opts.contains_key("--owner-token-file") {
            return Err("--node-token-file and --owner-token-file conflict".into());
        }
        opts.insert("--owner-token-file".into(), v);
    }
    let get = |k: &str| -> Result<&str, String> {
        opts.get(k)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| format!("missing {k}"))
    };

    let base_url = Url::parse(get("--base-url")?).map_err(|_| "invalid --base-url")?;
    let origin = Url::parse(get("--origin")?).map_err(|_| "invalid --origin")?;
    if !matches!(origin.scheme(), "http" | "https")
        || origin.host_str().is_none()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err("invalid --origin".into());
    }
    let tenant = get("--tenant")?.to_string();
    if tenant.is_empty()
        || tenant.len() > 128
        || !tenant
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid --tenant".into());
    }
    let device_file = PathBuf::from(get("--device-file")?);
    if !device_file.is_absolute() {
        return Err("device file must be absolute".into());
    }
    let policy_file = match opts.get("--policy-file") {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if !p.is_absolute() {
                return Err("policy file must be absolute".into());
            }
            p
        }
        None => default_node_policy_path()?,
    };
    let audit_log = match opts.get("--audit-log") {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if !p.is_absolute() {
                return Err("audit log path must be absolute".into());
            }
            Some(p)
        }
        None => None,
    };
    let owner_base = match opts.get("--owner-base") {
        Some(raw) => Some(validate_loopback_owner_url(raw)?),
        None => None,
    };
    let owner_token_file = match opts.get("--owner-token-file") {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if !p.is_absolute() {
                return Err("node token file must be absolute".into());
            }
            Some(p)
        }
        None => None,
    };
    if owner_base.is_some() != owner_token_file.is_some() {
        return Err(
            "--owner-base/--node-base and --owner-token-file/--node-token-file must be provided together"
                .into(),
        );
    }
    let max_reconnects = match opts.get("--max-reconnects") {
        Some(raw) => Some(
            raw.parse::<usize>()
                .map_err(|_| "invalid --max-reconnects")?,
        ),
        None => None,
    };

    let grant_file = opts.get("--grant-file").map(PathBuf::from);
    let status_file = opts.get("--status-file").map(PathBuf::from);
    if status_file.as_ref().is_some_and(|p| !p.is_absolute()) { return Err("status file must be absolute".into()); }
    let journal_dir = opts.get("--journal-dir").map(PathBuf::from);
    if grant_file.is_some() != journal_dir.is_some() { return Err("--grant-file and --journal-dir must be provided together".into()); }
    Ok(ConnectConfig {
        grant_file,
        journal_dir,
        base_url,
        origin,
        tenant,
        device_file,
        policy_file,
        audit_log,
        owner_base,
        owner_token_file,
        once,
        max_reconnects,
        status_file,
    })
}

fn validate_loopback_owner_url(raw: &str) -> Result<Url, String> {
    let owner = Url::parse(raw).map_err(|_| "invalid --owner-base")?;
    if owner.scheme() != "http"
        || !matches!(owner.host_str(), Some("127.0.0.1" | "::1" | "localhost"))
        || !owner.username().is_empty()
        || owner.password().is_some()
        || owner.query().is_some()
        || owner.fragment().is_some()
    {
        return Err("--owner-base must be loopback HTTP".into());
    }
    Ok(owner)
}

fn load_device_identity(config: &ConnectConfig) -> Result<DeviceIdentity, String> {
    let raw = private_read(&config.device_file, true)?;
    let data: Value = serde_json::from_slice(&raw).map_err(|_| "invalid device file")?;

    let device_base = data["base"]
        .as_str()
        .ok_or("invalid device file: missing base")?;
    let parsed_device_base = Url::parse(device_base).map_err(|_| "invalid device base URL")?;
    if !urls_match_endpoint(&parsed_device_base, &config.base_url) {
        return Err("device file belongs to another server base URL".into());
    }
    let device_origin = data["origin"]
        .as_str()
        .ok_or("invalid device file: missing origin")?;
    let parsed_device_origin =
        Url::parse(device_origin).map_err(|_| "invalid device origin URL")?;
    if parsed_device_origin.origin() != config.origin.origin() {
        return Err("device file belongs to another origin".into());
    }
    if data["tenant"].as_str() != Some(config.tenant.as_str()) {
        return Err("device file belongs to another tenant".into());
    }
    let node_id = data["nodeId"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains(['\r', '\n']))
        .ok_or("invalid device file: missing nodeId")?
        .to_string();
    let credential = data["credential"]
        .as_str()
        .filter(|s| s.starts_with("phn1_") && !s.contains(['\r', '\n']))
        .ok_or("invalid device file: missing phn1_ credential")?
        .to_string();
    Ok(DeviceIdentity {
        node_id,
        credential,
    })
}

fn urls_match_endpoint(a: &Url, b: &Url) -> bool {
    let scheme_ok = matches!(
        (a.scheme(), b.scheme()),
        ("http", "http")
            | ("http", "ws")
            | ("ws", "http")
            | ("ws", "ws")
            | ("https", "https")
            | ("https", "wss")
            | ("wss", "https")
            | ("wss", "wss")
    );
    scheme_ok
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

pub fn run_with_config(config: ConnectConfig) -> Result<Value, String> {
    let identity = load_device_identity(&config)?;
    let audit_path = match &config.audit_log {
        Some(p) => p.clone(),
        None => config
            .device_file
            .parent()
            .ok_or("invalid device file path")?
            .join("node-audit.jsonl"),
    };
    let audit = std::sync::Arc::new(
        AuditLog::open(&audit_path).map_err(|e| format!("cannot open audit log: {e}"))?,
    );
    let owner = match (&config.owner_base, &config.owner_token_file) {
        (Some(base), Some(token_file)) => Some(OwnerEndpoint {
            base: base.clone(),
            token_file: token_file.clone(),
        }),
        _ => None,
    };

    let hosted_worker = match (&config.grant_file, &config.journal_dir) {
        (Some(grant), Some(journal)) => Some(crate::node_worker::stream::StreamWorker::open(&config.device_file, grant, journal, &config.policy_file)?),
        _ => None,
    };
    let scope = serde_json::to_string(&(config.base_url.as_str(), config.origin.as_str(), &config.tenant, &identity.node_id)).map_err(|e| e.to_string())?;
    let journal = match operation_journal::Journal::open_scoped(&config.device_file, scope) {
        Ok(journal) => Some(std::sync::Arc::new(std::sync::Mutex::new(journal))),
        Err(error) => { eprintln!("owner operation journal unavailable: {error}"); None }
    };
    let cache = std::sync::Arc::new(std::sync::Mutex::new(ReceiptCache::new()));
    let in_flight = std::sync::Arc::new(std::sync::Mutex::new(HashSet::new()));
    let mut failure_streak = 0usize;
    let mut backoff = RECONNECT_BASE_BACKOFF;
    let mut completed_sessions = 0usize;
    let mut total_operations = 0usize;

    loop {
        let session_started = Instant::now();
        let current_identity = match load_device_identity(&config) {
            Ok(value) => value,
            Err(error) => {
                if config.once {
                    return Err(error);
                }
                eprintln!("Node credential reload failed: {error}");
                std::thread::sleep(backoff);
                backoff = next_reconnect_backoff(backoff);
                continue;
            }
        };
        // A re-enrolled identity must not use another node's operation journal.
        // Other stream lanes remain available until the process is restarted.
        let session_journal = if current_identity.node_id == identity.node_id { journal.clone() } else { None };
        match run_single_session(
            &config,
            &current_identity,
            &audit,
            owner.as_ref(),
            &cache,
            &session_journal,
            &in_flight,
            hosted_worker.as_ref(),
        ) {
            Ok(ops) => {
                completed_sessions += 1;
                total_operations += ops;
                failure_streak = 0;
                if config.once {
                    return Ok(json!({
                        "nodeId": identity.node_id,
                        "sessions": completed_sessions,
                        "operations": total_operations,
                        "disconnected": true,
                    }));
                }
                if session_started.elapsed() >= Duration::from_secs(30) {
                    backoff = RECONNECT_BASE_BACKOFF;
                } else {
                    backoff = next_reconnect_backoff(backoff);
                }
                eprintln!("Node stream closed; reconnecting");
                std::thread::sleep(backoff);
                continue;
            }
            Err(err) => {
                eprintln!("Node stream failed: {err}");
                if config.once {
                    return Err(err);
                }
                failure_streak = failure_streak.saturating_add(1);
                if let Some(max) = config.max_reconnects
                    && failure_streak > max
                {
                    return Ok(json!({
                        "nodeId": identity.node_id,
                        "sessions": completed_sessions,
                        "operations": total_operations,
                        "disconnected": true,
                        "reconnectsExhausted": true,
                        "failureStreak": failure_streak,
                    }));
                }
                std::thread::sleep(backoff);
                backoff = next_reconnect_backoff(backoff);
            }
        }
    }
}

const RECONNECT_BASE_BACKOFF: Duration = Duration::from_millis(200);
const RECONNECT_MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Exponential backoff with optional jitter (ADR-0024 / tokio-tungstenite practice).
/// Pass `jitter_ms = 0` in tests for a deterministic curve.
fn next_reconnect_backoff_with_jitter(current: Duration, jitter_ms: u64) -> Duration {
    let doubled = current.saturating_mul(2).max(RECONNECT_BASE_BACKOFF);
    let capped = std::cmp::min(doubled, RECONNECT_MAX_BACKOFF);
    let max_jitter = (capped.as_millis() as u64 / 4).max(1);
    capped.saturating_add(Duration::from_millis(jitter_ms.min(max_jitter)))
}

fn next_reconnect_backoff(current: Duration) -> Duration {
    let capped = std::cmp::min(
        current.saturating_mul(2).max(RECONNECT_BASE_BACKOFF),
        RECONNECT_MAX_BACKOFF,
    );
    let max_jitter = (capped.as_millis() as u64 / 4).max(1);
    // Full-ish jitter: 0..=25% of the capped delay (OS entropy; never logged).
    let jitter = {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        std::time::Instant::now().hash(&mut h);
        std::process::id().hash(&mut h);
        (h.finish() % (max_jitter + 1)) as u64
    };
    next_reconnect_backoff_with_jitter(current, jitter)
}

fn run_single_session(
    config: &ConnectConfig,
    identity: &DeviceIdentity,
    audit: &std::sync::Arc<AuditLog>,
    owner: Option<&OwnerEndpoint>,
    cache: &std::sync::Arc<std::sync::Mutex<ReceiptCache>>,
    journal: &Option<std::sync::Arc<std::sync::Mutex<operation_journal::Journal>>>,
    in_flight: &std::sync::Arc<std::sync::Mutex<HashSet<String>>>,
    hosted_worker: Option<&crate::node_worker::stream::StreamWorker>,
) -> Result<usize, String> {
    let status = connection_status::Status::new(config.status_file.as_deref())?;
    let mut ws = WsClient::connect(
        &config.base_url,
        &config.origin,
        &config.tenant,
        &identity.credential,
    )?;

    // Expect Welcome first (with bounded wait).
    let welcome = ws
        .read_text_frame(Duration::from_secs(10))?
        .ok_or("server closed before Welcome")?;
    let welcome_frame: NodeStreamServerFrame =
        serde_json::from_str(&welcome).map_err(|_| "invalid Welcome frame")?;
    let heartbeat_ms = match welcome_frame {
        NodeStreamServerFrame::Welcome {
            heartbeat_interval_ms,
        } => heartbeat_interval_ms.max(1_000),
        _ => return Err("expected Welcome frame from server".into()),
    };

    let last_policy = load_or_default_policy(&config.policy_file)?;
    let mut last_summary = build_policy_summary(&last_policy);
    ws.send_json(&NodeStreamClientFrame::Hello {
        protocol_version: NODE_STREAM_PROTOCOL_VERSION,
        node_id: identity.node_id.clone(),
        policy_summary: last_summary.clone(),
    })?;

    let mut journal_cursor = 0usize;
    let mut last_journal_replay = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
    let mut ops_handled = 0usize;
    let mut last_policy_check = Instant::now();
    let mut last_machine_mirror = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);
    // Force a native quota refresh on connect, then at most every 5 minutes.
    let mut last_quota_refresh = Instant::now()
        .checked_sub(Duration::from_secs(600))
        .unwrap_or_else(Instant::now);
    let policy_poll_interval = Duration::from_millis(heartbeat_ms.min(1_000));
    let machine_mirror_interval = Duration::from_secs(30);
    let quota_refresh_interval = Duration::from_secs(300);
    // Set by WatchMachineUsage / cleared by UnwatchMachineUsage. None keeps the 30s full mirror.
    let mut watch_usage_interval: Option<Duration> = None;
    let mut last_usage_flush = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);

    let (ack_tx, ack_rx) = std::sync::mpsc::channel::<(String, u64)>();
    if let Some(owner) = owner.cloned() {
        std::thread::spawn(move || {
            while let Ok((session_id, observed_at_ms)) = ack_rx.recv() {
                if let Err(error) = call_owner_json(
                    &owner,
                    "POST",
                    &["api", "v1", "sessions", "status", "outbound"],
                    Some(json!({ "sessionId": session_id, "observedAtMs": observed_at_ms })),
                ) {
                    eprintln!("Node status acknowledgement failed: {error}");
                }
            }
        });
    }
    let (dispatch_tx, dispatch_rx) = std::sync::mpsc::channel::<NodeStreamClientFrame>();
    let (event_tx, event_rx) = std::sync::mpsc::sync_channel::<NodeStreamClientFrame>(64);
    let mut event_watches = session_events::Watches::new(event_tx);
    let _hosted_attachment = hosted_worker.map(|w| w.attach(dispatch_tx.clone(), &identity.node_id, &identity.credential));
    let (collection_tx, collection_rx) = std::sync::mpsc::sync_channel::<(bool, bool, bool)>(1);
    let (report_tx, report_rx) = std::sync::mpsc::channel::<Vec<NodeStreamClientFrame>>();
    if let Some(owner) = owner.cloned() {
        let node_id = identity.node_id.clone();
        std::thread::spawn(move || {
            let _ = call_owner_json(
                &owner,
                "POST",
                &["api", "v1", "sessions", "status", "outbound", "replay"],
                Some(json!({})),
            );
            while let Ok((usage, inventory, refresh_quota)) = collection_rx.recv() {
                let mut reports = Vec::new();
                let _ = flush_outbound_agent_status(&owner, &mut reports);
                if usage {
                    let _ = flush_machine_usage(&owner, &node_id, &mut reports, refresh_quota);
                }
                if inventory {
                    let _ = flush_machine_inventory_and_projects(&owner, &node_id, &mut reports);
                }
                if report_tx.send(reports).is_err() {
                    break;
                }
            }
        });
    }

    loop {
        // Bounded replay continues after a reconnect, including operations that
        // finish on an older connection after this session has started.
        if last_journal_replay.elapsed() >= Duration::from_secs(1) {
            last_journal_replay = Instant::now();
            if let Some(j) = journal.as_ref() {
                match j.lock().map_err(|_| "operation journal lock failed".to_string()).and_then(|j| j.next_receipt(&mut journal_cursor)) {
                    Ok(Some(receipt)) => ws.send_json(&receipt)?,
                    Ok(None) => (),
                    Err(error) => eprintln!("operation receipt replay failed: {error}"),
                }
            }
        }
        if last_policy_check.elapsed() >= policy_poll_interval {
            last_policy_check = Instant::now();
            if let Ok(fresh_policy) = load_or_default_policy(&config.policy_file) {
                let fresh_summary = build_policy_summary(&fresh_policy);
                if fresh_summary.authorized_roots != last_summary.authorized_roots
                    || fresh_summary.enabled_capabilities != last_summary.enabled_capabilities
                    || fresh_summary.enabled_agents != last_summary.enabled_agents
                {
                    last_summary = fresh_summary.clone();
                    ws.send_json(&NodeStreamClientFrame::PolicyUpdate {
                        policy_summary: fresh_summary,
                    })?;
                }
            }
        }

        for frame in event_rx.try_iter() {
            if load_or_default_policy(&config.policy_file).is_ok_and(|p| p.allows(Capability::SessionChat)) { ws.send_json(&frame)?; }
            else { event_watches.clear(); }
        }
        for frame in dispatch_rx.try_iter() {
            ws.send_json(&frame)?;
        }
        for reports in report_rx.try_iter() {
            for report in reports {
                ws.send_json(&report)?;
            }
        }
        let slow_due = last_machine_mirror.elapsed() >= machine_mirror_interval;
        let usage_due = watch_usage_interval
            .map_or(slow_due, |interval| last_usage_flush.elapsed() >= interval);
        let refresh_quota = usage_due && last_quota_refresh.elapsed() >= quota_refresh_interval;
        if (slow_due || usage_due)
            && collection_tx
                .try_send((usage_due, slow_due, refresh_quota))
                .is_ok()
        {
            if slow_due {
                last_machine_mirror = Instant::now();
            }
            if usage_due {
                last_usage_flush = Instant::now();
            }
            if refresh_quota {
                last_quota_refresh = Instant::now();
            }
        }

        match ws.read_next_message(Duration::from_millis(250))? {
            WsEvent::Timeout => continue,
            WsEvent::Closed => break,
            WsEvent::Text(raw) => {
                let frame: NodeStreamServerFrame =
                    serde_json::from_str(&raw).map_err(|_| "invalid server frame")?;
                match frame {
                    NodeStreamServerFrame::WatchSessionEvents { subscription_id, session_id } => {
                        if let Some(closed) = event_watches.watch(subscription_id, session_id, owner.cloned(), config.policy_file.clone()) { ws.send_json(&closed)?; }
                    }
                    NodeStreamServerFrame::UnwatchSessionEvents { subscription_id } => event_watches.unwatch(&subscription_id),
                    NodeStreamServerFrame::Welcome { .. } => {}
                    NodeStreamServerFrame::Ping { ts } => {
                        ws.send_json(&NodeStreamClientFrame::Pong { ts })?;
                        status.heartbeat(heartbeat_ms)?;
                    }
                    NodeStreamServerFrame::WatchMachineUsage { interval_ms } => {
                        let interval = Duration::from_millis(interval_ms.clamp(2_000, 5_000));
                        watch_usage_interval = Some(interval);
                        // First sample on the next loop turn, then every clamped interval.
                        last_usage_flush = Instant::now()
                            .checked_sub(interval)
                            .unwrap_or_else(Instant::now);
                    }
                    NodeStreamServerFrame::UnwatchMachineUsage {} => {
                        watch_usage_interval = None;
                    }
                    NodeStreamServerFrame::ReportAck {
                        report_kind,
                        report_id,
                        accepted,
                        reason,
                    } => {
                        if accepted && report_kind == "agentStatus" {
                            if let Some((session_id, timestamp)) = report_id.rsplit_once(':') {
                                if let Ok(observed_at_ms) = timestamp.parse::<u64>() {
                                    let _ = ack_tx.send((session_id.to_owned(), observed_at_ms));
                                }
                            }
                        } else if !accepted {
                            eprintln!(
                                "Node report rejected: kind={report_kind}, reason={}",
                                reason.as_deref().unwrap_or("unknown")
                            );
                        }
                    }
                    NodeStreamServerFrame::CommandResult { request_id, result } => {
                        if let Some(worker) = hosted_worker { worker.link.result(&request_id, result); }
                    }
                    NodeStreamServerFrame::OperationReceiptAck { operation_id, receipt } => {
                        if let Some(j) = journal.as_ref() {
                            if let Ok(mut j) = j.lock() {
                                if let Err(error) = j.acknowledge(&operation_id, &receipt) { eprintln!("operation acknowledgement persistence failed: {error}"); }
                            }
                        }
                    }
                    NodeStreamServerFrame::Cancel { operation_id } => {
                        if let Some(worker) = hosted_worker { worker.link.cancel(&operation_id); }
                    }
                    NodeStreamServerFrame::Dispatch {
                        operation_id,
                        idempotency_key,
                        kind,
                        payload,
                    } => {
                        if kind == NodeOperationKind::SessionCancel {
                            if let Some(worker) = hosted_worker { worker.link.cancel(&operation_id); }
                            continue;
                        }
                        if kind == NodeOperationKind::SessionSend {
                            if payload["operationId"].as_str() == Some(operation_id.as_str()) {
                                if let Some(worker) = hosted_worker { worker.dispatch(payload); }
                            }
                            continue;
                        }
                        ws.send_json(&NodeStreamClientFrame::OperationAck {
                            operation_id: operation_id.clone(),
                        })?;
                        let durable = matches!(kind, NodeOperationKind::FsBrowse | NodeOperationKind::ProjectCreate | NodeOperationKind::SessionCreate | NodeOperationKind::ShellExec);
                        if durable {
                            let decision = journal.as_ref().ok_or_else(|| "journal unavailable".to_string())
                                .and_then(|j| j.lock().map_err(|_| "journal lock failed".to_string()))
                                .and_then(|mut j| j.begin(&operation_id, &idempotency_key, kind, &payload));
                            let decision = match decision {
                                Ok(decision) => decision,
                                Err(error) => { eprintln!("owner operation refused: {error}"); ws.send_json(&error_receipt(&operation_id, NodeStreamErrorCode::OutcomeUnknown, "operation journal unavailable"))?; continue; }
                            };
                            match decision {
                                operation_journal::Begin::Execute => (),
                                operation_journal::Begin::Pending => continue,
                                operation_journal::Begin::Receipt(receipt) => { ws.send_json(&receipt)?; continue; },
                                operation_journal::Begin::Conflict => { ws.send_json(&error_receipt(&operation_id, NodeStreamErrorCode::InvalidRequest, "operation identity conflict"))?; continue; }
                            }
                        }
                        let (cached, start) = {
                            let cache_guard =
                                cache.lock().map_err(|_| "receipt cache lock failed")?;
                            let cached = if durable { None } else { cache_guard.get(&operation_id).cloned() };
                            let start = if cached.is_none() {
                                in_flight
                                    .lock()
                                    .map_err(|_| "operation lock failed")?
                                    .insert(operation_id.clone())
                            } else {
                                false
                            };
                            (cached, start)
                        };
                        if let Some(cached) = cached {
                            ws.send_json(&cached)?;
                            continue;
                        }
                        if !start {
                            continue;
                        }
                        let policy_file = config.policy_file.clone();
                        let desktop_dir = config
                            .device_file
                            .parent()
                            .unwrap_or(Path::new("/"))
                            .join("desktop-artifacts");
                        let audit = audit.clone();
                        let owner = owner.cloned();
                        let node_id = identity.node_id.clone();
                        let cache = cache.clone();
                        let journal = journal.clone();
                        let in_flight = in_flight.clone();
                        let mut output = dispatch_tx.clone();
                        std::thread::spawn(move || {
                            let receipt = match load_or_default_policy(&policy_file) {
                                Ok(policy) => execute_dispatch(
                                    &policy,
                                    &audit,
                                    owner.as_ref(),
                                    &mut output,
                                    &operation_id,
                                    kind,
                                    &payload,
                                    &desktop_dir,
                                )
                                .unwrap_or_else(|err| {
                                    error_receipt(
                                        &operation_id,
                                        NodeStreamErrorCode::ExecutionFailed,
                                        err,
                                    )
                                }),
                                Err(err) => {
                                    let _ = audit.record(&AuditEvent {
                                        actor: &operation_id,
                                        capability: kind.as_str(),
                                        subject: &node_id,
                                        decision: Decision::Denied,
                                        reason: Some(&err),
                                    });
                                    error_receipt(
                                        &operation_id,
                                        NodeStreamErrorCode::InvalidRequest,
                                        err,
                                    )
                                }
                            };
                            if durable {
                                let saved = journal.as_ref().ok_or_else(|| "operation journal unavailable".to_string()).and_then(|j| j.lock().map_err(|_| "operation journal lock failed".to_string())).and_then(|mut j| j.complete(&operation_id, receipt.clone()));
                                if let Err(error) = saved { eprintln!("operation receipt persistence failed: {error}"); return; }
                            } else if let Ok(mut cache) = cache.lock() {
                                cache.insert(operation_id.clone(), receipt.clone());
                            }
                            if let Ok(mut in_flight) = in_flight.lock() {
                                in_flight.remove(&operation_id);
                            }
                            let _ = output.send(receipt);
                        });
                        ops_handled += 1;
                    }
                }
            }
        }
    }
    Ok(ops_handled)
}

fn execute_dispatch(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    owner: Option<&OwnerEndpoint>,
    ws: &mut impl ReportSink,
    operation_id: &str,
    kind: NodeOperationKind,
    payload: &Value,
    desktop_dir: &Path,
) -> Result<NodeStreamClientFrame, String> {
    #[cfg(unix)]
    let _activity = pharos_platform::ClientActivityLease::acquire()
        .map_err(|_| "Node maintenance in progress; operation was not started")?;
    match kind {
        NodeOperationKind::SessionSend | NodeOperationKind::SessionCancel => Err("hosted commands require the journalled worker".into()),
        NodeOperationKind::SessionRelay => Ok(session_relay::execute(policy, audit, owner, operation_id, payload)),
        NodeOperationKind::FsBrowse => Ok(handle_fs_browse(policy, audit, operation_id, payload)),
        NodeOperationKind::ProjectCreate => {
            Ok(handle_project_create(policy, audit, operation_id, payload))
        }
        NodeOperationKind::SessionCreate => Ok(handle_session_create(
            policy,
            audit,
            owner,
            operation_id,
            payload,
        )),
        NodeOperationKind::SessionChat => Ok(handle_session_chat(
            policy,
            audit,
            owner,
            operation_id,
            payload,
        )),
        NodeOperationKind::ShellExec => handle_shell_exec(policy, audit, ws, operation_id, payload),
        NodeOperationKind::DesktopControl => Ok(handle_desktop_control(
            policy,
            audit,
            operation_id,
            payload,
            desktop_dir,
        )),
    }
}

const DESKTOP_OUTPUT_LIMIT: usize = 256 * 1024;
const DESKTOP_COMMANDS: &[&str] = &[
    "snapshot",
    "find",
    "screenshot",
    "get",
    "is",
    "click",
    "double-click",
    "triple-click",
    "right-click",
    "type",
    "set-value",
    "clear",
    "focus",
    "select",
    "toggle",
    "check",
    "uncheck",
    "expand",
    "collapse",
    "scroll",
    "scroll-to",
    "press",
    "hover",
    "drag",
    "mouse-move",
    "mouse-click",
    "mouse-wheel",
    "launch",
    "close-app",
    "list-windows",
    "list-displays",
    "list-apps",
    "focus-window",
    "resize-window",
    "move-window",
    "minimize",
    "maximize",
    "restore",
    "list-surfaces",
    "open-system-surface",
    "list-notifications",
    "wait",
    "status",
    "permissions",
    "version",
    "clipboard-get",
    "clipboard-set",
];

fn desktop_binary() -> Result<PathBuf, String> {
    let candidate = if let Some(value) = std::env::var_os("PHAROS_AGENT_DESKTOP_BIN") {
        PathBuf::from(value)
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|path| path.is_absolute())
            .map(|path| path.join(if cfg!(windows) { "agent-desktop.exe" } else { "agent-desktop" }))
            .find(|path| executable_file(path))
            .unwrap_or_else(|| PathBuf::from("/opt/homebrew/bin/agent-desktop"))
    };
    if !candidate.is_absolute() || !executable_file(&candidate) {
        return Err("agent-desktop binary must be an absolute executable file".into());
    }
    fs::canonicalize(candidate).map_err(|e| format!("cannot resolve agent-desktop: {e}"))
}

#[cfg(unix)]
fn create_desktop_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}
#[cfg(windows)]
fn create_desktop_dir(path: &Path) -> std::io::Result<()> {
    pharos_platform::create_private_dir(path)
}
#[cfg(unix)]
fn desktop_dir_private(_path: &Path, meta: &fs::Metadata) -> bool { meta.permissions().mode() & 0o077 == 0 }
#[cfg(windows)]
fn desktop_dir_private(path: &Path, _meta: &fs::Metadata) -> bool { pharos_platform::verify_private_dir(path).is_ok() }

fn executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    { fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0) }
    #[cfg(windows)]
    { fs::metadata(path).is_ok_and(|meta| meta.is_file()) }
}

// Own the actual process on Unix, and a gated Job-backed wrapper on Windows.
struct OperationChild {
    #[cfg(unix)] child: std::process::Child,
    #[cfg(windows)] owned: pharos_platform::owned_process::OwnedChild,
}
impl OperationChild {
    fn spawn(command: &mut Command, clear_env: bool) -> std::io::Result<Self> {
        #[cfg(unix)]
        { let _ = clear_env; Ok(Self { child: command.spawn()? }) }
        #[cfg(windows)]
        {
            let exe = std::env::current_exe()?;
            let owned = pharos_platform::owned_process::spawn_owned(|gate| {
                let mut wrapper = Command::new(exe);
                wrapper.arg("--internal-owned-child").arg(gate)
                    .arg(command.get_program()).args(command.get_args());
                if let Some(cwd) = command.get_current_dir() { wrapper.current_dir(cwd); }
                if clear_env { wrapper.env_clear(); }
                for (key, value) in command.get_envs() {
                    if let Some(value) = value { wrapper.env(key, value); } else { wrapper.env_remove(key); }
                }
                wrapper.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                wrapper
            })?;
            Ok(Self { owned })
        }
    }
    fn child(&mut self) -> &mut std::process::Child {
        #[cfg(unix)] { &mut self.child }
        #[cfg(windows)] { self.owned.child_mut() }
    }
    #[cfg(windows)]
    fn close_tree(&mut self) -> std::io::Result<()> {
        self.owned.close(Instant::now() + Duration::from_secs(5))
    }
}

#[cfg(windows)]
fn windows_shell() -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if n == 0 { return Err(std::io::Error::last_os_error()); }
    if n >= buffer.len() { return Err(std::io::Error::other("system directory too long")); }
    buffer.truncate(n);
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)).join("cmd.exe"))
}

fn handle_desktop_control(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    operation_id: &str,
    payload: &Value,
    desktop_dir: &Path,
) -> NodeStreamClientFrame {
    handle_desktop_control_with_binary(policy, audit, operation_id, payload, desktop_dir, None)
}

fn handle_desktop_control_with_binary(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    operation_id: &str,
    payload: &Value,
    desktop_dir: &Path,
    binary_override: Option<&Path>,
) -> NodeStreamClientFrame {
    let request: NodeDesktopControlRequest = match serde_json::from_value(payload.clone()) {
        Ok(request) => request,
        Err(_) => {
            return desktop_denied(
                audit,
                operation_id,
                "",
                NodeStreamErrorCode::InvalidRequest,
                "invalid desktop request",
            );
        }
    };
    if !policy.allows(Capability::DesktopControl) {
        return desktop_denied(
            audit,
            operation_id,
            &request.command,
            NodeStreamErrorCode::CapabilityDisabled,
            "desktop.control is disabled",
        );
    }
    if !DESKTOP_COMMANDS.contains(&request.command.as_str())
        || request.args.len() > 64
        || request.args.iter().any(|arg| {
            arg.len() > 4096
                || arg.contains('\0')
                || [
                    "--request",
                    "--guide",
                    "--trace",
                    "--screenshot",
                    "--help",
                    "--session",
                    "--agent-id",
                ]
                .iter()
                .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
                || arg == "-h"
        })
        || request
            .timeout_ms
            .is_some_and(|timeout| timeout == 0 || timeout > 120_000)
    {
        return desktop_denied(
            audit,
            operation_id,
            &request.command,
            NodeStreamErrorCode::InvalidRequest,
            "desktop command or arguments are not allowed",
        );
    }
    if request.command == "launch"
        && request.args.iter().any(|arg| {
            ["--arg", "--env", "--cwd", "--cdp"]
                .iter()
                .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
        })
    {
        return desktop_denied(
            audit,
            operation_id,
            &request.command,
            NodeStreamErrorCode::InvalidRequest,
            "launch arguments are not allowed",
        );
    }
    // Screenshot accepts only these options. The Node chooses the output path.
    if request.command == "screenshot" {
        let mut args = request.args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--app" | "--window-id" | "--screen" => {
                    if args.next().is_none_or(|value| value.starts_with('-')) {
                        return desktop_denied(
                            audit,
                            operation_id,
                            &request.command,
                            NodeStreamErrorCode::InvalidRequest,
                            "invalid screenshot options",
                        );
                    }
                }
                "--verbose" | "-v" | "--headed" => {}
                _ => {
                    return desktop_denied(
                        audit,
                        operation_id,
                        &request.command,
                        NodeStreamErrorCode::InvalidRequest,
                        "screenshot paths are chosen by the Node",
                    );
                }
            }
        }
    }
    let binary = match binary_override
        .map(|path| {
            if path.is_absolute() && executable_file(path) {
                Ok(path.to_path_buf())
            } else {
                Err("invalid agent-desktop binary".to_string())
            }
        })
        .unwrap_or_else(desktop_binary)
    {
        Ok(binary) => binary,
        Err(error) => {
            return desktop_denied(
                audit,
                operation_id,
                &request.command,
                NodeStreamErrorCode::ExecutionFailed,
                &error,
            );
        }
    };
    let artifact_path = if request.command == "screenshot" {
        if let Err(error) = create_desktop_dir(desktop_dir)
        {
            return desktop_denied(
                audit,
                operation_id,
                &request.command,
                NodeStreamErrorCode::ExecutionFailed,
                &error.to_string(),
            );
        }
        let dir = match fs::canonicalize(desktop_dir) {
            Ok(dir)
                if fs::symlink_metadata(desktop_dir).is_ok_and(|meta| {
                    meta.is_dir()
                        && !meta.file_type().is_symlink()
                        && desktop_dir_private(desktop_dir, &meta)
                }) =>
            {
                dir
            }
            _ => {
                return desktop_denied(
                    audit,
                    operation_id,
                    &request.command,
                    NodeStreamErrorCode::ExecutionFailed,
                    "invalid desktop artifact directory",
                );
            }
        };
        let name = format!(
            "screenshot-{}-{}.png",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        Some(dir.join(name))
    } else {
        None
    };
    if audit
        .record(&AuditEvent {
            actor: operation_id,
            capability: Capability::DesktopControl.as_str(),
            subject: &request.command,
            decision: Decision::Allowed,
            reason: None,
        })
        .is_err()
    {
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::ExecutionFailed,
            "audit log write failed",
        );
    }
    let started = Instant::now();
    let mut command = Command::new(binary);
    command.arg(&request.command).args(&request.args);
    if let Some(path) = &artifact_path {
        command.arg(path);
    }
    #[cfg(unix)]
    command.process_group(0);
    command.env_clear();
    #[cfg(unix)]
    command.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key) { command.env(key, value); }
    }
    #[cfg(unix)]
    for key in ["HOME", "USER", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match OperationChild::spawn(&mut command, true)
    {
        Ok(child) => child,
        Err(error) => {
            return error_receipt(
                operation_id,
                NodeStreamErrorCode::ExecutionFailed,
                format!("spawn failed: {error}"),
            );
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let pipes: [(&str, Option<Box<dyn Read + Send>>); 2] = [
        (
            "stdout",
            child.child()
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
        (
            "stderr",
            child.child()
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
    ];
    for (name, pipe) in pipes {
        if let Some(mut pipe) = pipe {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let mut truncated = false;
                let mut buffer = [0u8; 8192];
                while let Ok(count) = pipe.read(&mut buffer) {
                    if count == 0 {
                        break;
                    }
                    let take = count.min(DESKTOP_OUTPUT_LIMIT.saturating_sub(bytes.len()));
                    bytes.extend_from_slice(&buffer[..take]);
                    truncated |= take < count;
                }
                let _ = tx.send((name, bytes, truncated));
            });
        }
    }
    drop(tx);
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(30_000));
    let (exit_code, timed_out) = loop {
        match child.child().try_wait() {
            Ok(Some(status)) => break (status.code().unwrap_or(-1), false),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Ok(None) => {
                // The operation owns its process group, including child helpers.
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.child().id() as i32), libc::SIGKILL);
                }
                #[cfg(unix)]
                let _ = child.child().wait();
                break (-1, true);
            }
            Err(error) => {
                return error_receipt(
                    operation_id,
                    NodeStreamErrorCode::ExecutionFailed,
                    error.to_string(),
                );
            }
        }
    };
    #[cfg(windows)]
    if child.close_tree().is_err() {
        return error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "cannot stop desktop process tree");
    }
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut truncated = false;
    for _ in 0..2 {
        if let Ok((name, bytes, was_truncated)) = rx.recv_timeout(Duration::from_millis(100)) {
            let mut value = String::from_utf8_lossy(&bytes).into_owned();
            if value.len() > DESKTOP_OUTPUT_LIMIT {
                let mut end = DESKTOP_OUTPUT_LIMIT;
                while !value.is_char_boundary(end) {
                    end -= 1;
                }
                value.truncate(end);
                truncated = true;
            }
            if name == "stdout" {
                stdout = value;
            } else {
                stderr = value;
            }
            truncated |= was_truncated;
        }
    }
    let artifact = artifact_path.and_then(|path| {
        fs::symlink_metadata(&path)
            .ok()
            .filter(|meta| meta.is_file() && !meta.file_type().is_symlink())
            .map(|meta| NodeDesktopArtifact {
                path: path.to_string_lossy().into_owned(),
                byte_size: meta.len(),
            })
    });
    let mut result = NodeDesktopControlResult {
        exit_code,
        stdout_json: serde_json::from_str(&stdout).ok(),
        stdout,
        stderr,
        duration_ms: started.elapsed().as_millis() as u64,
        timed_out,
        truncated,
        artifact,
    };
    // JSON escaping and parsed JSON can duplicate output. Keep the receipt below the stream frame limit.
    if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > 3 * 1024 * 1024) {
        result.stdout_json = None;
    }
    ok_receipt(
        operation_id,
        serde_json::to_value(result).expect("desktop result serializes"),
    )
}

fn desktop_denied(
    audit: &AuditLog,
    operation_id: &str,
    subject: &str,
    code: NodeStreamErrorCode,
    reason: &str,
) -> NodeStreamClientFrame {
    let _ = audit.record(&AuditEvent {
        actor: operation_id,
        capability: Capability::DesktopControl.as_str(),
        subject,
        decision: Decision::Denied,
        reason: Some(reason),
    });
    error_receipt(operation_id, code, reason)
}

fn authorize_and_audit(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    operation_id: &str,
    cap: Capability,
    raw_path: &str,
) -> Result<PathBuf, NodeStreamClientFrame> {
    if raw_path.is_empty() || raw_path.contains('\0') {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: cap.as_str(),
            subject: raw_path,
            decision: Decision::Denied,
            reason: Some("invalid path"),
        });
        return Err(error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidPath,
            "path must be non-empty without NUL bytes",
        ));
    }
    match policy.authorize_path(cap, Path::new(raw_path)) {
        Ok(canonical) => {
            if audit
                .record(&AuditEvent {
                    actor: operation_id,
                    capability: cap.as_str(),
                    subject: &canonical.to_string_lossy(),
                    decision: Decision::Allowed,
                    reason: None,
                })
                .is_err()
            {
                return Err(error_receipt(
                    operation_id,
                    NodeStreamErrorCode::ExecutionFailed,
                    "audit log write failed",
                ));
            }
            Ok(canonical)
        }
        Err(err) => {
            let code = map_policy_error(&err);
            let reason = err.to_string();
            let _ = audit.record(&AuditEvent {
                actor: operation_id,
                capability: cap.as_str(),
                subject: raw_path,
                decision: Decision::Denied,
                reason: Some(&reason),
            });
            Err(error_receipt(operation_id, code, reason))
        }
    }
}

fn map_policy_error(err: &PolicyError) -> NodeStreamErrorCode {
    match err {
        PolicyError::CapabilityDisabled(_) => NodeStreamErrorCode::CapabilityDisabled,
        PolicyError::OutsideRoots => NodeStreamErrorCode::OutsideAuthorizedRoots,
        PolicyError::NotAbsolute
        | PolicyError::ParentTraversal
        | PolicyError::BadRoot
        | PolicyError::Unresolvable => NodeStreamErrorCode::InvalidPath,
        PolicyError::BadConfig => NodeStreamErrorCode::InvalidRequest,
    }
}

fn directory_error_code(error: &std::io::Error) -> NodeStreamErrorCode {
    #[cfg(unix)]
    match error.raw_os_error() {
        Some(libc::ELOOP) => NodeStreamErrorCode::OutsideAuthorizedRoots,
        Some(libc::ENOTDIR) => NodeStreamErrorCode::InvalidPath,
        _ if error.kind() == std::io::ErrorKind::InvalidInput => NodeStreamErrorCode::InvalidPath,
        _ => NodeStreamErrorCode::ExecutionFailed,
    }
    #[cfg(windows)]
    match error.kind() {
        std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotADirectory => NodeStreamErrorCode::InvalidPath,
        std::io::ErrorKind::PermissionDenied => NodeStreamErrorCode::OutsideAuthorizedRoots,
        _ => NodeStreamErrorCode::ExecutionFailed,
    }
}

fn handle_fs_browse(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    operation_id: &str,
    payload: &Value,
) -> NodeStreamClientFrame {
    let Some(path) = payload.get("path").and_then(Value::as_str) else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::FsBrowse.as_str(),
            subject: "",
            decision: Decision::Denied,
            reason: Some("missing path"),
        });
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing path",
        );
    };
    let canonical =
        match authorize_and_audit(policy, audit, operation_id, Capability::FsBrowse, path) {
            Ok(p) => p,
            Err(receipt) => return receipt,
        };

    let Some(root) = policy.roots().iter().find(|r| canonical.starts_with(r)) else {
        return error_receipt(operation_id, NodeStreamErrorCode::OutsideAuthorizedRoots, format!("path is outside authorized roots: {}", canonical.display()));
    };
    let mut entries = match authorized_directories::browse(root, &canonical) {
        Ok(entries) => entries,
        Err(err) => return error_receipt(operation_id, directory_error_code(&err), format!("cannot browse directory: {err}")),
    };
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let truncated = entries.len() > MAX_FS_ENTRIES;
    entries.truncate(MAX_FS_ENTRIES);
    let json_entries: Vec<Value> = entries
        .into_iter()
        .map(|(name, kind, path)| json!({ "name": name, "kind": kind, "path": path }))
        .collect();
    ok_receipt(
        operation_id,
        json!({
            "path": canonical.to_string_lossy(),
            "entries": json_entries,
            "truncated": truncated,
        }),
    )
}

fn handle_project_create(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    operation_id: &str,
    payload: &Value,
) -> NodeStreamClientFrame {
    let Some(path) = payload.get("path").and_then(Value::as_str) else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::ProjectCreate.as_str(),
            subject: "",
            decision: Decision::Denied,
            reason: Some("missing path"),
        });
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing path",
        );
    };
    let canonical =
        match authorize_and_audit(policy, audit, operation_id, Capability::ProjectCreate, path) {
            Ok(p) => p,
            Err(receipt) => return receipt,
        };

    let Some(root) = policy.roots().iter().find(|r| canonical.starts_with(r)) else {
        return error_receipt(operation_id, NodeStreamErrorCode::OutsideAuthorizedRoots, format!("path is outside authorized roots: {}", canonical.display()));
    };
    let created = match authorized_directories::create(root, &canonical) {
        Ok(created) => created,
        Err(err) => return error_receipt(operation_id, directory_error_code(&err), format!("cannot create directory: {err}")),
    };

    ok_receipt(
        operation_id,
        json!({
            "projectPath": canonical.to_string_lossy(),
            "created": created,
        }),
    )
}

fn handle_session_create(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    owner: Option<&OwnerEndpoint>,
    operation_id: &str,
    payload: &Value,
) -> NodeStreamClientFrame {
    let mut payload = payload.clone();
    let Some(fields) = payload.as_object_mut() else {
        return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session creation request");
    };
    for (old, new) in [("projectPath", "workspacePath"), ("agentType", "provider")] {
        if let Some(value) = fields.remove(old) {
            if fields.insert(new.to_owned(), value).is_some() {
                return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "conflicting session fields");
            }
        }
    }
    if fields.keys().any(|key| !["workspacePath", "provider", "hostId", "providerInstanceId", "agentPreset", "permissionPreset", "mode", "model", "target"].contains(&key.as_str())) {
        return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "unknown session creation field");
    }
    if let Some(target) = fields.get("target").filter(|v| !v.is_null()) {
        let valid = target.as_object().is_some_and(|target| {
            let allowed: &[&str] = match target.get("kind").and_then(Value::as_str) {
                Some("directory") => &["kind", "path"],
                Some("worktree") => &["kind", "path", "repo", "baseBranch", "branchName"],
                _ => return false,
            };
            target.keys().all(|key| allowed.contains(&key.as_str()))
        });
        if !valid { return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session target"); }
    }
    let mut request: pharos_api::CreateSessionRequest = match serde_json::from_value(payload) {
        Ok(request) => request,
        Err(_) => return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session creation request"),
    };
    if request.provider.is_none() || request.host_id.as_deref().is_some_and(|host| host != "local") {
        return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session provider or host");
    }
    let cwd = match request.resolved_workspace_path() {
        Ok(path) => path,
        Err(_) => return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "invalid session workspace"),
    };
    let canonical =
        match authorize_and_audit(policy, audit, operation_id, Capability::SessionCreate, &cwd) {
            Ok(p) => p,
            Err(receipt) => return receipt,
        };
    if let Some(target) = &mut request.target {
        let (target_path, repo) = match target {
            pharos_api::NewSessionTarget::Directory { path } => (path, None),
            pharos_api::NewSessionTarget::Worktree { path, repo, .. } => (path, Some(repo)),
        };
        let target_canonical = match authorize_and_audit(policy, audit, operation_id, Capability::SessionCreate, target_path) {
            Ok(path) => path,
            Err(receipt) => return receipt,
        };
        if target_canonical != canonical {
            return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "workspace and target differ");
        }
        *target_path = target_canonical.to_string_lossy().into_owned();
        if let Some(repo) = repo {
            let repo_canonical = match authorize_and_audit(policy, audit, operation_id, Capability::SessionCreate, repo) {
                Ok(path) => path,
                Err(receipt) => return receipt,
            };
            let common_dir = match worktree_authority::common_dir(&repo_canonical) {
                Ok(path) => path,
                Err(_) => return error_receipt(operation_id, NodeStreamErrorCode::InvalidRequest, "cannot resolve Git common directory"),
            };
            if let Err(receipt) = authorize_and_audit(policy, audit, operation_id, Capability::SessionCreate, &common_dir.to_string_lossy()) {
                return receipt;
            }
            *repo = repo_canonical.to_string_lossy().into_owned();
        }
    }
    let Some(owner) = owner else {
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::ExecutionFailed,
            "node daemon not configured (--owner-base / --owner-token-file)",
        );
    };
    request.workspace_path = canonical.to_string_lossy().into_owned();
    request.host_id = Some("local".into());
    let forward = serde_json::to_value(request).expect("session request serializes");
    match session_relay::post_owner(owner, &["api", "v1", "sessions"], forward) {
        Ok(val) => ok_receipt(operation_id, val),
        // A named pre-dispatch refusal proves nothing was created.
        Err(session_relay::OwnerFailure::Refused(_)) => error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "the requested provider is not configured on this Node",
        ),
        // The owner may have created the session before a response was lost.
        Err(_) => error_receipt(operation_id, NodeStreamErrorCode::OutcomeUnknown, "session creation outcome unknown"),
    }
}

fn handle_session_chat(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    owner: Option<&OwnerEndpoint>,
    operation_id: &str,
    payload: &Value,
) -> NodeStreamClientFrame {
    let Some(session_id) = payload
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\', '\0']))
    else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::SessionChat.as_str(),
            subject: "",
            decision: Decision::Denied,
            reason: Some("missing or invalid sessionId"),
        });
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing or invalid sessionId",
        );
    };
    let Some(text) = payload
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::SessionChat.as_str(),
            subject: session_id,
            decision: Decision::Denied,
            reason: Some("missing text"),
        });
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing text",
        );
    };

    if let Some(cwd) = payload
        .get("projectPath")
        .and_then(Value::as_str)
        .or_else(|| payload.get("cwd").and_then(Value::as_str))
    {
        if let Err(receipt) =
            authorize_and_audit(policy, audit, operation_id, Capability::SessionChat, cwd)
        {
            return receipt;
        }
    } else if !policy.allows(Capability::SessionChat) {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::SessionChat.as_str(),
            subject: session_id,
            decision: Decision::Denied,
            reason: Some("capability session.chat is disabled"),
        });
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::CapabilityDisabled,
            "capability session.chat is disabled",
        );
    } else if audit
        .record(&AuditEvent {
            actor: operation_id,
            capability: Capability::SessionChat.as_str(),
            subject: session_id,
            decision: Decision::Allowed,
            reason: None,
        })
        .is_err()
    {
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::ExecutionFailed,
            "audit log write failed",
        );
    }

    let Some(owner) = owner else {
        return error_receipt(
            operation_id,
            NodeStreamErrorCode::ExecutionFailed,
            "node daemon not configured (--owner-base / --owner-token-file)",
        );
    };
    match call_owner_json(
        owner,
        "POST",
        &["api", "v1", "sessions", session_id, "messages"],
        Some(json!({ "text": text, "requestId": operation_id })),
    ) {
        Ok(val) => ok_receipt(operation_id, val),
        // A timeout, broken response, or even an HTTP error can occur after the
        // owner accepted the request. Never tell the caller it is safe to retry.
        Err(_) => error_receipt(
            operation_id,
            NodeStreamErrorCode::OutcomeUnknown,
            "owner outcome unknown; look up the original request receipt",
        ),
    }
}

fn handle_shell_exec(
    policy: &CapabilityPolicy,
    audit: &AuditLog,
    ws: &mut impl ReportSink,
    operation_id: &str,
    payload: &Value,
) -> Result<NodeStreamClientFrame, String> {
    let Some(cwd) = payload.get("cwd").and_then(Value::as_str) else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::ShellExec.as_str(),
            subject: "",
            decision: Decision::Denied,
            reason: Some("missing cwd"),
        });
        return Ok(error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing cwd",
        ));
    };
    let Some(command) = payload
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        let _ = audit.record(&AuditEvent {
            actor: operation_id,
            capability: Capability::ShellExec.as_str(),
            subject: cwd,
            decision: Decision::Denied,
            reason: Some("missing command"),
        });
        return Ok(error_receipt(
            operation_id,
            NodeStreamErrorCode::InvalidRequest,
            "missing command",
        ));
    };
    let canonical_cwd =
        match authorize_and_audit(policy, audit, operation_id, Capability::ShellExec, cwd) {
            Ok(p) => p,
            Err(receipt) => return Ok(receipt),
        };

    let timeout_ms = payload
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_SHELL_TIMEOUT_MS)
        .clamp(1, MAX_SHELL_TIMEOUT_MS);
    let max_output_bytes = payload
        .get("maxOutputBytes")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_SHELL_MAX_OUTPUT_BYTES)
        .clamp(1, MAX_SHELL_OUTPUT_BYTES);

    let mut cmd = if let Some(args_val) = payload.get("args") {
        let Some(arr) = args_val.as_array() else {
            return Ok(error_receipt(
                operation_id,
                NodeStreamErrorCode::InvalidRequest,
                "args must be an array of strings",
            ));
        };
        let mut args = Vec::with_capacity(arr.len());
        for a in arr {
            let Some(s) = a.as_str() else {
                return Ok(error_receipt(
                    operation_id,
                    NodeStreamErrorCode::InvalidRequest,
                    "args entries must be strings",
                ));
            };
            args.push(s.to_string());
        }
        let mut c = Command::new(command);
        c.args(args);
        c
    } else {
        #[cfg(unix)]
        let c = { let mut c = Command::new("/bin/sh"); c.arg("-c").arg(command); c };
        #[cfg(windows)]
        let c = {
            let shell = match windows_shell() {
                Ok(shell) => shell,
                Err(_) => return Ok(error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "cannot locate system shell")),
            };
            let mut c = Command::new(shell); c.arg("/D").arg("/S").arg("/C").arg(command); c
        };
        c
    };
    cmd.current_dir(&canonical_cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match OperationChild::spawn(&mut cmd, false) {
        Ok(c) => c,
        Err(err) => {
            return Ok(error_receipt(
                operation_id,
                NodeStreamErrorCode::ExecutionFailed,
                format!("spawn failed: {err}"),
            ));
        }
    };

    let stdout_pipe = child.child().stdout.take();
    let stderr_pipe = child.child().stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<(&'static str, Vec<u8>)>();
    let t_out = stdout_pipe.map(|mut p| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = p.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(("stdout", buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        })
    });
    let t_err = stderr_pipe.map(|mut p| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = p.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(("stderr", buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        })
    });
    drop(tx);

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut seq = 0u64;
    let mut stdout_acc = String::new();
    let mut stderr_acc = String::new();
    let mut total_bytes = 0usize;
    let mut truncated = false;
    let mut timed_out = false;
    let mut exit_status: Option<i32> = None;

    loop {
        while let Ok((stream, chunk)) = rx.try_recv() {
            if total_bytes < max_output_bytes {
                let remaining = max_output_bytes - total_bytes;
                let take = chunk.len().min(remaining);
                if take < chunk.len() {
                    truncated = true;
                }
                total_bytes += take;
                let text = String::from_utf8_lossy(&chunk[..take]).into_owned();
                if stream == "stdout" {
                    stdout_acc.push_str(&text);
                } else {
                    stderr_acc.push_str(&text);
                }
                let _ = ws.send_json(&NodeStreamClientFrame::StreamChunk {
                    operation_id: operation_id.to_string(),
                    seq,
                    stream: stream.to_string(),
                    data: text,
                });
                seq += 1;
            } else {
                truncated = true;
            }
        }

        if exit_status.is_none() {
            match child.child().try_wait() {
                Ok(Some(status)) => {
                    exit_status = Some(status.code().unwrap_or(-1));
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        #[cfg(unix)]
                        { let _ = child.child().kill(); let _ = child.child().wait(); }
                        exit_status = Some(-1);
                    }
                }
                Err(_) => {
                    exit_status = Some(-1);
                }
            }
        }

        if exit_status.is_some() {
            #[cfg(windows)]
            if child.close_tree().is_err() {
                return Ok(error_receipt(operation_id, NodeStreamErrorCode::ExecutionFailed, "cannot stop shell process tree"));
            }
            // Drain remaining pipe data briefly after process exit.
            while let Ok((stream, chunk)) = rx.recv_timeout(Duration::from_millis(50)) {
                if total_bytes < max_output_bytes {
                    let remaining = max_output_bytes - total_bytes;
                    let take = chunk.len().min(remaining);
                    if take < chunk.len() {
                        truncated = true;
                    }
                    total_bytes += take;
                    let text = String::from_utf8_lossy(&chunk[..take]).into_owned();
                    if stream == "stdout" {
                        stdout_acc.push_str(&text);
                    } else {
                        stderr_acc.push_str(&text);
                    }
                    let _ = ws.send_json(&NodeStreamClientFrame::StreamChunk {
                        operation_id: operation_id.to_string(),
                        seq,
                        stream: stream.to_string(),
                        data: text,
                    });
                    seq += 1;
                } else {
                    truncated = true;
                }
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    if let Some(h) = t_out {
        let _ = h.join();
    }
    if let Some(h) = t_err {
        let _ = h.join();
    }

    Ok(bounded_shell_receipt(operation_id, exit_status.unwrap_or(-1), &stdout_acc, &stderr_acc, truncated, timed_out))
}

// A JSON string can expand up to sixfold (e.g. NUL becomes \u0000).
// Bound the serialized frame, not the pre-encoding output bytes.
fn bounded_shell_receipt(operation_id: &str, exit_code: i32, stdout: &str, stderr: &str, truncated: bool, timed_out: bool) -> NodeStreamClientFrame {
    const BUDGET: usize = MAX_FRAME_BYTES - 64 * 1024;
    fn prefix(s: &str, mut n: usize) -> &str {
        n = n.min(s.len());
        while !s.is_char_boundary(n) { n -= 1; }
        &s[..n]
    }
    let make = |n: usize, shortened: bool| {
        let out = prefix(stdout, n);
        let err = prefix(stderr, n.saturating_sub(stdout.len()));
        ok_receipt(operation_id, json!({"exitCode":exit_code,"stdout":out,"stderr":err,"truncated":truncated || shortened,"timedOut":timed_out}))
    };
    let total = stdout.len().saturating_add(stderr.len());
    let complete = make(total, false);
    if serde_json::to_vec(&complete).is_ok_and(|v| v.len() <= BUDGET) { return complete; }
    let (mut lo, mut hi) = (0, total);
    while lo < hi {
        let mid = lo + (hi - lo + 1) / 2;
        if serde_json::to_vec(&make(mid, true)).is_ok_and(|v| v.len() <= BUDGET) { lo = mid; } else { hi = mid - 1; }
    }
    make(lo, true)
}

fn mirror_observed_at_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

trait ReportSink {
    fn send_json(&mut self, frame: &NodeStreamClientFrame) -> Result<(), String>;
}

impl ReportSink for WsClient {
    fn send_json(&mut self, frame: &NodeStreamClientFrame) -> Result<(), String> {
        WsClient::send_json(self, frame)
    }
}

impl ReportSink for std::sync::mpsc::Sender<NodeStreamClientFrame> {
    fn send_json(&mut self, frame: &NodeStreamClientFrame) -> Result<(), String> {
        let _ = self.send(frame.clone());
        Ok(())
    }
}

impl ReportSink for Vec<NodeStreamClientFrame> {
    fn send_json(&mut self, frame: &NodeStreamClientFrame) -> Result<(), String> {
        self.push(frame.clone());
        Ok(())
    }
}

/// Sample local machine usage and mirror it to Server over WSS.
/// `refresh_quota` asks the owner for a native quota resample; hardware metrics do not need it.
fn flush_machine_usage(
    owner: &OwnerEndpoint,
    enrolled_node_id: &str,
    ws: &mut impl ReportSink,
    refresh_quota: bool,
) -> Result<(), String> {
    let observed_at_ms = mirror_observed_at_ms();
    let mut usage = call_owner_json_query(
        owner,
        "GET",
        &["api", "v1", "machines", "local", "usage"],
        if refresh_quota {
            &[("refresh", "1")]
        } else {
            &[]
        },
        None,
    ).map_err(|error| {
        eprintln!("Node usage collection failed: {error}");
        error
    })?;
    if let Some(obj) = usage.as_object_mut() {
        obj.insert("machineId".into(), json!(enrolled_node_id));
    }
    let snapshot = serde_json::from_value::<pharos_protocol::session_intent::MachineUsageSnapshot>(usage)
        .map_err(|_| {
            eprintln!("Node usage collection failed: invalid usage snapshot");
            "invalid usage snapshot".to_string()
        })?;
    ws.send_json(&NodeStreamClientFrame::MachineUsage {
        observed_at_ms,
        snapshot,
    })
}

/// Read a stable owner snapshot in bounded pages so a large owner response
/// never exceeds the HTTP response limit before transport truncation.
fn collect_owner_inventory(
    owner: &OwnerEndpoint,
) -> Result<(pharos_api::MachineSessionsResponse, bool, String), String> {
    let mut cursor: Option<String> = None;
    let mut snapshot_id: Option<String> = None;
    let mut source_complete = false;
    let mut as_of = String::new();
    let mut result: Option<pharos_api::MachineSessionsResponse> = None;
    let mut total = 0usize;
    let mut bytes = 0usize;
    let mut full = false;
    loop {
        let mut query = vec![("limit", "100")];
        if let Some(ref cursor) = cursor {
            query.push(("cursor", cursor));
        }
        let value = call_owner_json_query(
            owner,
            "GET",
            &["api", "v1", "machines", "local", "sessions"],
            &query,
            None,
        )?;
        let page: pharos_api::OwnerMachineSessionsPage =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        if snapshot_id
            .as_ref()
            .is_some_and(|id| id != &page.snapshot_id)
        {
            return Err("owner inventory snapshot changed".into());
        }
        if snapshot_id.is_none() {
            source_complete = page.source_complete;
            as_of = page.as_of.clone();
        } else if source_complete != page.source_complete || as_of != page.as_of {
            return Err("owner inventory metadata changed".into());
        }
        if result.as_ref().is_some_and(|inventory| {
            inventory.machine_id != page.machine_id
                || inventory.observation != page.observation
                || inventory.inventory_stale != page.inventory_stale
                || inventory.stale_providers != page.stale_providers
        }) {
            return Err("owner inventory source metadata changed".into());
        }
        snapshot_id = Some(page.snapshot_id);
        let inventory = result.get_or_insert_with(|| pharos_api::MachineSessionsResponse {
            observation: page.observation,
            machine_id: page.machine_id,
            inventory_stale: page.inventory_stale,
            stale_providers: page.stale_providers,
            sessions: Vec::new(),
            total_sessions: None,
        });
        for row in page.sessions {
            total += 1;
            let row_bytes = serde_json::to_vec(&row)
                .map_err(|error| error.to_string())?
                .len()
                + 1;
            if !full && bytes + row_bytes < 7 * 1024 * 1024 {
                bytes += row_bytes;
                inventory.sessions.push(row);
            } else {
                full = true;
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let mut inventory = result.ok_or("owner inventory returned no page")?;
    if total > inventory.sessions.len() {
        inventory.total_sessions = Some(total);
    }
    Ok((inventory, source_complete, as_of))
}

fn inventory_pages(
    mut inventory: pharos_api::MachineSessionsResponse,
    node_id: &str,
    source_complete: bool,
    as_of: &str,
) -> Result<Vec<Value>, String> {
    let rows = std::mem::take(&mut inventory.sessions);
    inventory.machine_id = node_id.to_owned();
    let mut pages = Vec::new();
    // Reserve room for the snapshot metadata added to every page.
    let base_bytes = serde_json::to_vec(&inventory)
        .map_err(|error| error.to_string())?
        .len()
        + as_of.len()
        + 80;
    let mut bytes = base_bytes;
    for mut row in rows {
        row.machine_id = node_id.to_owned();
        let size = serde_json::to_vec(&row)
            .map_err(|error| error.to_string())?
            .len()
            + 1;
        if base_bytes + size > pharos_api::MACHINE_INVENTORY_MAX_BYTES {
            return Err("one inventory row exceeds the transport limit".into());
        }
        if bytes + size > pharos_api::MACHINE_INVENTORY_MAX_BYTES {
            let mut page = serde_json::to_value(&inventory).map_err(|error| error.to_string())?;
            page["sourceComplete"] = json!(source_complete);
            page["asOf"] = json!(as_of);
            pages.push(page);
            inventory.sessions.clear();
            bytes = base_bytes;
        }
        bytes += size;
        inventory.sessions.push(row);
    }
    let mut page = serde_json::to_value(inventory).map_err(|error| error.to_string())?;
    page["sourceComplete"] = json!(source_complete);
    page["asOf"] = json!(as_of);
    pages.push(page);
    Ok(pages)
}

/// Session inventory and discovered projects. Slow path only — not the live usage watch.
fn flush_machine_inventory_and_projects(
    owner: &OwnerEndpoint,
    enrolled_node_id: &str,
    ws: &mut impl ReportSink,
) -> Result<(), String> {
    let observed_at_ms = mirror_observed_at_ms();
    match collect_owner_inventory(owner).and_then(|(inventory, source_complete, as_of)| {
        inventory_pages(inventory, enrolled_node_id, source_complete, &as_of)
    }) {
        Ok(pages) => {
            let count = pages.len();
            for (page_index, inventory) in pages.into_iter().enumerate() {
                ws.send_json(&NodeStreamClientFrame::MachineInventoryPage {
                    observed_at_ms,
                    page_index: page_index as u32,
                    is_last: page_index + 1 == count,
                    inventory,
                })?;
            }
        }
        Err(error) => eprintln!("Node inventory collection failed: {error}"),
    }
    // Older owners without project discovery answer 404; skip silently.
    if let Ok(projects) = call_owner_json(
        owner,
        "GET",
        &["api", "v1", "machines", "local", "projects"],
        None,
    ) && let Ok(mut snapshot) =
        serde_json::from_value::<pharos_protocol::session_intent::MachineProjectsSnapshot>(projects)
    {
        snapshot.machine_id = enrolled_node_id.to_owned();
        ws.send_json(&NodeStreamClientFrame::MachineProjects {
            observed_at_ms,
            snapshot,
        })?;
    }
    Ok(())
}

/// Pull accepted Node display-status observations and emit `agentStatus` frames.
fn flush_outbound_agent_status(
    owner: &OwnerEndpoint,
    ws: &mut impl ReportSink,
) -> Result<(), String> {
    let body = call_owner_json(
        owner,
        "GET",
        &["api", "v1", "sessions", "status", "outbound"],
        None,
    )?;
    let Some(items) = body.get("items").and_then(|v| v.as_array()) else {
        return Ok(());
    };
    for item in items {
        let Some(session_id) = item
            .get("sessionId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(state) = item.get("state").and_then(|v| v.as_str()).filter(|s| {
            matches!(
                *s,
                "idle" | "working" | "waiting_human" | "offline" | "unknown"
            )
        }) else {
            continue;
        };
        let Some(observed_at_ms) = item.get("observedAtMs").and_then(|v| v.as_u64()) else {
            continue;
        };
        let observed_at_ms = observed_at_ms as i64;
        let context_used_tokens = item.get("contextUsedTokens").and_then(|v| v.as_u64());
        let context_window_tokens = item.get("contextWindowTokens").and_then(|v| v.as_u64());
        let context_percent = item
            .get("contextPercent")
            .and_then(|v| v.as_u64())
            .and_then(|v| u8::try_from(v).ok());
        ws.send_json(&NodeStreamClientFrame::AgentStatus {
            pharos_session_id: session_id.to_owned(),
            state: state.to_owned(),
            observed_at_ms,
            context_used_tokens,
            context_window_tokens,
            context_percent,
        })?;
    }
    Ok(())
}

fn call_owner_json(
    owner: &OwnerEndpoint,
    method: &str,
    segments: &[&str],
    body: Option<Value>,
) -> Result<Value, String> {
    call_owner_json_query(owner, method, segments, &[], body)
}

fn call_owner_json_query(
    owner: &OwnerEndpoint,
    method: &str,
    segments: &[&str],
    query: &[(&str, &str)],
    body: Option<Value>,
) -> Result<Value, String> {
    let token_raw = private_read(&owner.token_file, true)?;
    let token = std::str::from_utf8(&token_raw)
        .map_err(|_| "invalid owner token encoding")?
        .trim();
    if token.is_empty() || token.contains(['\r', '\n']) {
        return Err("invalid owner token".into());
    }
    let mut url = owner.base.clone();
    url.path_segments_mut()
        .map_err(|_| "invalid owner base URL")?
        .pop_if_empty()
        .extend(segments);
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    if query.is_empty() {
        url.set_query(None);
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(60))
        .build();
    let req = agent
        .request(method, url.as_str())
        .set("Authorization", &format!("Bearer {token}"));
    let resp = match body {
        Some(v) => req.send_json(v),
        None => req.call(),
    }
    .map_err(|err| format!("node HTTP error: {err}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "failed reading owner response")?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("node response too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid JSON from node daemon".into())
}

fn ok_receipt(operation_id: &str, result: Value) -> NodeStreamClientFrame {
    NodeStreamClientFrame::OperationReceipt {
        operation_id: operation_id.to_string(),
        ok: true,
        result: Some(result),
        error_code: None,
        error_message: None,
    }
}

fn error_receipt(
    operation_id: &str,
    code: NodeStreamErrorCode,
    message: impl Into<String>,
) -> NodeStreamClientFrame {
    NodeStreamClientFrame::OperationReceipt {
        operation_id: operation_id.to_string(),
        ok: false,
        result: None,
        error_code: Some(code),
        error_message: Some(message.into()),
    }
}

fn to_node_capability(cap: Capability) -> NodeCapability {
    match cap {
        Capability::FsBrowse => NodeCapability::FsBrowse,
        Capability::ProjectCreate => NodeCapability::ProjectCreate,
        Capability::SessionCreate => NodeCapability::SessionCreate,
        Capability::SessionChat => NodeCapability::SessionChat,
        Capability::ShellExec => NodeCapability::ShellExec,
        Capability::DesktopControl => NodeCapability::DesktopControl,
    }
}

fn build_policy_summary(policy: &CapabilityPolicy) -> NodeCapabilityPolicySummary {
    let authorized_roots = policy
        .roots()
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let enabled_capabilities = Capability::ALL
        .into_iter()
        .filter(|cap| policy.allows(*cap))
        .map(to_node_capability)
        .collect();
    let updated_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    NodeCapabilityPolicySummary {
        authorized_roots,
        enabled_capabilities,
        enabled_agents: detect_local_agents(),
        updated_at_ms,
    }
}

fn detect_local_agents() -> Vec<String> {
    let candidates = [
        (
            "claude",
            &["/opt/homebrew/bin/claude", "/usr/local/bin/claude"][..],
        ),
        (
            "codex",
            &["/opt/homebrew/bin/codex", "/usr/local/bin/codex"][..],
        ),
        (
            "opencode",
            &[
                "/opt/homebrew/bin/opencode",
                "/Applications/OpenCode.app/Contents/Resources/opencode-cli",
            ][..],
        ),
        (
            "dsh",
            &[
                "/opt/homebrew/bin/dsh",
                "/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh",
            ][..],
        ),
        ("agy", &["/opt/homebrew/bin/agy", "/usr/local/bin/agy"][..]),
    ];
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut found = HashSet::new();
    let mut out = Vec::new();
    for (name, fallbacks) in candidates {
        let in_path = path_dirs.iter().any(|dir| dir.join(name).is_file());
        let in_fallback = fallbacks.iter().any(|p| Path::new(p).is_file());
        if (in_path || in_fallback) && found.insert(name) {
            out.push(name.to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Minimal self-contained RFC 6455 WebSocket client + RFC 3174 SHA-1
// ---------------------------------------------------------------------------

enum WsEvent {
    Text(String),
    Closed,
    Timeout,
}

enum WsTransport {
    Plain(TcpStream),
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl WsTransport {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.set_read_timeout(timeout),
            Self::Tls(stream) => stream.sock.set_read_timeout(timeout),
        }
    }
}

impl Read for WsTransport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for WsTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

struct WsClient {
    stream: WsTransport,
    buf: Vec<u8>,
}

impl WsClient {
    fn connect(
        base_url: &Url,
        origin: &Url,
        tenant: &str,
        credential: &str,
    ) -> Result<Self, String> {
        let secure = match base_url.scheme() {
            "https" | "wss" => true,
            "http" | "ws" => false,
            other => return Err(format!("unsupported URL scheme: {other}")),
        };
        let host = base_url.host_str().ok_or("missing host in --base-url")?;
        let loopback = matches!(host, "127.0.0.1" | "[::1]" | "::1" | "localhost");
        if !secure && !loopback {
            return Err("plaintext Node stream requires a loopback address".into());
        }
        let port = base_url.port().unwrap_or(if secure { 443 } else { 80 });
        let lookup_host = host.trim_start_matches('[').trim_end_matches(']');
        let addresses = (lookup_host, port)
            .to_socket_addrs()
            .map_err(|err| format!("WebSocket address lookup failed: {err}"))?;
        let mut last_error = None;
        let mut socket = None;
        for address in addresses.filter(|address| secure || address.ip().is_loopback()) {
            match TcpStream::connect_timeout(&address, Duration::from_secs(10)) {
                Ok(connection) => { socket = Some(connection); break; }
                Err(error) => last_error = Some(error),
            }
        }
        let socket = socket.ok_or_else(|| format!(
            "WebSocket TCP connect failed: {}",
            last_error.map(|error| error.to_string()).unwrap_or_else(|| "no permitted address".into())
        ))?;
        let _ = socket.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = socket.set_write_timeout(Some(Duration::from_secs(10)));
        let mut stream = if secure {
            let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = rustls::crypto::ring::default_provider();
            let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
                .with_safe_default_protocol_versions()
                .map_err(|err| format!("TLS configuration failed: {err}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(lookup_host.to_owned())
                .map_err(|_| "invalid TLS server name")?;
            let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), name)
                .map_err(|err| format!("TLS connection setup failed: {err}"))?;
            let mut tls = rustls::StreamOwned::new(connection, socket);
            while tls.conn.is_handshaking() {
                tls.conn.complete_io(&mut tls.sock)
                    .map_err(|err| format!("TLS handshake failed: {err}"))?;
            }
            WsTransport::Tls(tls)
        } else {
            WsTransport::Plain(socket)
        };

        let mut key_bytes = [0u8; 16];
        fill_random(&mut key_bytes)?;
        let ws_key = base64::engine::general_purpose::STANDARD.encode(key_bytes);

        let base_path = base_url.path().trim_end_matches('/');
        let req_path = format!("{base_path}/api/v1/tenants/{tenant}/nodes/me/stream");
        // Loopback HTTP tunnels (Tailscale Serve / local reverse proxy) still need the
        // public Host; TCP stays on 127.0.0.1 while Host matches PHAROS_PUBLIC_ORIGIN.
        let host_header = if !secure && loopback {
            let public_host = origin.host_str().ok_or("missing host in --origin")?;
            match origin.port() {
                Some(p) => format!("{public_host}:{p}"),
                None => public_host.to_string(),
            }
        } else if base_url.port().is_some() {
            format!("{host}:{port}")
        } else {
            host.to_string()
        };
        let origin_header = origin.origin().ascii_serialization();
        let request = format!(
            "GET {req_path} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Authorization: Bearer {credential}\r\n\
             Origin: {origin_header}\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .and_then(|_| stream.flush())
            .map_err(|err| format!("WebSocket handshake write failed: {err}"))?;

        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            if buf.len() >= MAX_HTTP_HEADER_BYTES {
                return Err("WebSocket handshake response headers too large".into());
            }
            let n = stream
                .read(&mut chunk)
                .map_err(|err| format!("WebSocket handshake read failed: {err}"))?;
            if n == 0 {
                return Err("server closed connection during WebSocket handshake".into());
            }
            buf.extend_from_slice(&chunk[..n]);
        };

        let header_text = std::str::from_utf8(&buf[..header_end])
            .map_err(|_| "invalid UTF-8 in WebSocket handshake response")?;
        let mut lines = header_text.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        if !status_line.starts_with("HTTP/1.1 101") {
            return Err(format!("WebSocket upgrade rejected: {status_line}"));
        }
        let mut upgrade_ok = false;
        let mut connection_ok = false;
        let mut accept_header: Option<String> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let name = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match name.as_str() {
                    "upgrade" if val.eq_ignore_ascii_case("websocket") => upgrade_ok = true,
                    "connection"
                        if val
                            .split(',')
                            .any(|p| p.trim().eq_ignore_ascii_case("upgrade")) =>
                    {
                        connection_ok = true
                    }
                    "sec-websocket-accept" => accept_header = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        let expected_accept = websocket_accept(&ws_key);
        if !upgrade_ok || !connection_ok || accept_header.as_deref() != Some(&expected_accept) {
            return Err("invalid Sec-WebSocket-Accept or upgrade headers".into());
        }

        let leftover = buf.split_off(header_end);
        Ok(Self {
            stream,
            buf: leftover,
        })
    }

    fn send_json(&mut self, frame: &NodeStreamClientFrame) -> Result<(), String> {
        let json = serde_json::to_string(frame).map_err(|e| e.to_string())?;
        self.write_frame(0x1, json.as_bytes())
    }

    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        if payload.len() > MAX_FRAME_BYTES {
            return Err("outgoing frame exceeds maximum size".into());
        }
        let mut out = Vec::with_capacity(14 + payload.len());
        out.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len <= 125 {
            out.push(0x80 | (len as u8));
        } else if len <= 65_535 {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mut mask = [0u8; 4];
        fill_random(&mut mask)?;
        out.extend_from_slice(&mask);
        for (idx, b) in payload.iter().enumerate() {
            out.push(*b ^ mask[idx & 3]);
        }
        self.stream
            .write_all(&out)
            .and_then(|_| self.stream.flush())
            .map_err(|err| format!("WebSocket write failed: {err}"))
    }

    fn read_text_frame(&mut self, timeout: Duration) -> Result<Option<String>, String> {
        match self.read_next_message(timeout)? {
            WsEvent::Text(s) => Ok(Some(s)),
            WsEvent::Closed => Ok(None),
            WsEvent::Timeout => Err("timed out waiting for WebSocket frame".into()),
        }
    }

    fn read_next_message(&mut self, timeout: Duration) -> Result<WsEvent, String> {
        let _ = self.stream.set_read_timeout(Some(timeout));
        let mut fragmented: Option<Vec<u8>> = None;
        loop {
            if let Some((fin, opcode, payload)) = self.try_parse_frame()? {
                match opcode {
                    0x8 => {
                        let _ = self.write_frame(0x8, &[]);
                        return Ok(WsEvent::Closed);
                    }
                    0x9 => {
                        self.write_frame(0xA, &payload)?;
                        continue;
                    }
                    0xA => continue,
                    0x1 => {
                        if fin {
                            let s = String::from_utf8(payload)
                                .map_err(|_| "invalid UTF-8 in text frame")?;
                            return Ok(WsEvent::Text(s));
                        }
                        fragmented = Some(payload);
                    }
                    0x0 => {
                        let Some(acc) = fragmented.as_mut() else {
                            return Err("unexpected continuation frame".into());
                        };
                        if acc.len() + payload.len() > MAX_FRAME_BYTES {
                            return Err("fragmented WebSocket frame too large".into());
                        }
                        acc.extend_from_slice(&payload);
                        if fin {
                            let full = fragmented.take().unwrap();
                            let s = String::from_utf8(full)
                                .map_err(|_| "invalid UTF-8 in text frame")?;
                            return Ok(WsEvent::Text(s));
                        }
                    }
                    other => return Err(format!("unsupported WebSocket opcode: {other}")),
                }
            }
            let mut tmp = [0u8; 4096];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(WsEvent::Closed),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if fragmented.is_none() && self.buf.is_empty() {
                        return Ok(WsEvent::Timeout);
                    }
                }
                Err(err) => return Err(format!("WebSocket read failed: {err}")),
            }
        }
    }

    fn try_parse_frame(&mut self) -> Result<Option<(bool, u8, Vec<u8>)>, String> {
        if self.buf.len() < 2 {
            return Ok(None);
        }
        let b0 = self.buf[0];
        let b1 = self.buf[1];
        let fin = (b0 & 0x80) != 0;
        let opcode = b0 & 0x0f;
        let masked = (b1 & 0x80) != 0;
        if masked {
            return Err("server-to-client WebSocket frame must not be masked".into());
        }
        let mut offset = 2usize;
        let len7 = (b1 & 0x7f) as usize;
        let payload_len = if len7 <= 125 {
            len7
        } else if len7 == 126 {
            if self.buf.len() < 4 {
                return Ok(None);
            }
            offset = 4;
            u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize
        } else {
            if self.buf.len() < 10 {
                return Ok(None);
            }
            offset = 10;
            let raw = u64::from_be_bytes(self.buf[2..10].try_into().unwrap());
            usize::try_from(raw).map_err(|_| "frame length overflow")?
        };
        if payload_len > MAX_FRAME_BYTES {
            return Err("incoming WebSocket frame exceeds max limit".into());
        }
        if self.buf.len() < offset + payload_len {
            return Ok(None);
        }
        let payload = self.buf[offset..offset + payload_len].to_vec();
        self.buf.drain(..offset + payload_len);
        Ok(Some((fin, opcode, payload)))
    }
}

fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|_| "cannot obtain operating system random bytes".into())
}

pub(crate) fn websocket_accept(key: &str) -> String {
    let mut input = Vec::with_capacity(key.len() + WS_GUID.len());
    input.extend_from_slice(key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1(&input);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

/// Clean RFC 3174 SHA-1 implementation used solely for RFC 6455 Sec-WebSocket-Accept.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::get;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    #[test]
    fn shell_receipt_bounds_json_escaped_output_and_preserves_utf8() {
        let output = "\0".repeat(1024 * 1024);
        let frame = bounded_shell_receipt("op", 0, &output, "尾", false, false);
        let bytes = serde_json::to_vec(&frame).unwrap();
        assert!(bytes.len() <= MAX_FRAME_BYTES - 64 * 1024);
        let NodeStreamClientFrame::OperationReceipt { result: Some(result), .. } = frame else { panic!("expected receipt") };
        assert_eq!(result["truncated"], true);
        assert!(result["stdout"].as_str().unwrap().len() < output.len());
        let utf8 = "界".repeat(400_000);
        let frame = bounded_shell_receipt("op", 0, &utf8, "", false, false);
        assert!(serde_json::to_vec(&frame).unwrap().len() <= MAX_FRAME_BYTES - 64 * 1024);
        let NodeStreamClientFrame::OperationReceipt { result: Some(result), .. } = frame else { panic!("expected receipt") };
        assert!(utf8.starts_with(result["stdout"].as_str().unwrap()));
        let mixed = bounded_shell_receipt("op", 1, &"\0".repeat(500_000), &"\0".repeat(500_000), false, false);
        assert!(serde_json::to_vec(&mixed).unwrap().len() <= MAX_FRAME_BYTES - 64 * 1024);
        let NodeStreamClientFrame::OperationReceipt { result: Some(result), .. } = mixed else { panic!("expected receipt") };
        assert_eq!(result["truncated"], true);
        assert_eq!(result["stdout"].as_str().unwrap().len(), 500_000);
        assert!(result["stderr"].as_str().unwrap().len() < 500_000);
    }
    #[cfg(unix)]
    #[test]
    fn usage_collection_reports_invalid_owner_snapshot() {
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join("token");
        fs::write(&token, "test-token").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
        });
        let owner = OwnerEndpoint { base: Url::parse(&format!("http://{address}")).unwrap(), token_file: token };
        let mut reports = Vec::new();
        assert_eq!(flush_machine_usage(&owner, "node", &mut reports, false), Err("invalid usage snapshot".into()));
        assert!(reports.is_empty());
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn inventory_rejects_source_metadata_changes_between_pages() {
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join("token");
        fs::write(&token, "test-token").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for (cursor, reason) in [(Some("next"), "unknown"), (None, "failed")] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                socket.read(&mut request).unwrap();
                let body = json!({
                    "machineId": "local", "snapshotId": "same", "asOf": "now",
                    "nextCursor": cursor, "sourceComplete": false,
                    "observation": {"status": "partial", "source": "native", "reason": reason},
                    "inventoryStale": false, "staleProviders": [], "sessions": []
                }).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
        });
        let owner = OwnerEndpoint { base: Url::parse(&format!("http://{address}")).unwrap(), token_file: token };
        assert_eq!(collect_owner_inventory(&owner), Err("owner inventory source metadata changed".into()));
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn session_create_translates_body_to_owner_contract() {
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(Command::new("git").args(["init", "-q"]).arg(&root).status().unwrap().success());
        let policy = CapabilityPolicy::new(&[root.clone()], [Capability::SessionCreate]).unwrap();
        let audit = AuditLog::open(&root.join("audit")).unwrap();
        let token = root.join("token");
        fs::write(&token, "test-token").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") { break pos + 4; }
            };
            let headers = String::from_utf8_lossy(&bytes[..header_end]);
            assert!(headers.starts_with("POST /api/v1/sessions "));
            let length: usize = headers.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse().unwrap())
            }).unwrap();
            while bytes.len() < header_end + length {
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let body: Value = serde_json::from_slice(&bytes[header_end..header_end + length]).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
            body
        });
        let owner = OwnerEndpoint { base: Url::parse(&format!("http://{address}")).unwrap(), token_file: token };
        let result = handle_session_create(&policy, &audit, Some(&owner), "op", &json!({
            "projectPath": root.join("new"), "agentType": "codex", "mode": "read-only", "model": "model-x",
            "providerInstanceId": "instance", "agentPreset": "preset", "permissionPreset": "safe",
            "target": {"kind":"worktree", "repo":root, "path":root.join("new"), "baseBranch":"main"}
        }));
        assert!(matches!(result, NodeStreamClientFrame::OperationReceipt { ok: true, .. }));
        assert_eq!(server.join().unwrap(), json!({
            "workspacePath": root.join("new"), "hostId": "local", "provider": "codex", "mode": "read-only", "model": "model-x",
            "providerInstanceId": "instance", "agentPreset": "preset", "permissionPreset": "safe",
            "target": {"kind":"worktree", "repo":root, "path":root.join("new"), "baseBranch":"main"}
        }));
        let rejected = handle_session_create(&policy, &audit, Some(&owner), "op2", &json!({
            "projectPath": root, "agentType": "codex", "title": "unsupported"
        }));
        assert!(matches!(rejected, NodeStreamClientFrame::OperationReceipt { ok: false, error_code: Some(NodeStreamErrorCode::InvalidRequest), .. }));
    }

    #[cfg(unix)]
    #[test]
    fn session_create_worktree_requires_both_repo_and_destination_under_authorized_roots() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let outside = outside.path().canonicalize().unwrap();
        assert!(Command::new("git").args(["init", "-q"]).arg(&root).status().unwrap().success());
        let policy = CapabilityPolicy::new(&[root.clone()], [Capability::SessionCreate]).unwrap();
        let audit = AuditLog::open(&root.join("audit")).unwrap();
        let call = |repo: &Path, destination: &Path| handle_session_create(&policy, &audit, None, "worktree", &json!({
            "provider":"codex", "target":{"kind":"worktree", "repo":repo, "path":destination}
        }));
        assert!(matches!(call(&outside, &root.join("new")), NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::OutsideAuthorizedRoots), .. }));
        assert!(matches!(call(&root, &outside.join("new")), NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::OutsideAuthorizedRoots), .. }));
        assert!(matches!(call(&root, &root.join("new")), NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::ExecutionFailed), .. }));
    }

    #[cfg(unix)]
    #[test]
    fn session_create_rejects_git_common_dir_outside_authorized_root() {
        let allowed = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let allowed = allowed.path().canonicalize().unwrap();
        let outside = outside.path().canonicalize().unwrap();
        assert!(Command::new("git").args(["init", "-q"]).arg(&outside).status().unwrap().success());
        assert!(Command::new("git").arg("-C").arg(&outside).args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-qm", "fixture"]).status().unwrap().success());
        let linked = allowed.join("checkout");
        assert!(Command::new("git").arg("-C").arg(&outside).args(["worktree", "add", "-q", "-b", "fixture-linked"]).arg(&linked).status().unwrap().success());
        let policy = CapabilityPolicy::new(&[allowed.clone()], [Capability::SessionCreate]).unwrap();
        let audit = AuditLog::open(&allowed.join("audit")).unwrap();
        let result = handle_session_create(&policy, &audit, None, "linked", &json!({"provider":"codex",
            "target":{"kind":"worktree", "repo":linked, "path":allowed.join("new")}}));
        assert!(matches!(result, NodeStreamClientFrame::OperationReceipt { ok:false, error_code:Some(NodeStreamErrorCode::OutsideAuthorizedRoots), .. }));
    }

    #[test]
    fn tls_failure_does_not_send_websocket_credentials_in_plaintext() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut first = [0u8; 4096];
            let n = socket.read(&mut first).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            first[..n].to_vec()
        });
        let base = Url::parse(&format!("https://localhost:{}", address.port())).unwrap();
        let error = WsClient::connect(&base, &base, "tenant", "secret-credential")
            .err().expect("plaintext server must fail TLS");
        assert!(error.contains("TLS handshake failed"), "{error}");
        let sent = server.join().unwrap();
        assert!(!sent.windows(b"secret-credential".len()).any(|w| w == b"secret-credential"));
        assert!(!sent.starts_with(b"GET "));
    }

    #[test]
    fn rejects_plaintext_remote_before_connect() {
        let remote = Url::parse("ws://192.0.2.1:8080").unwrap();
        let origin = Url::parse("https://example.test").unwrap();
        let error = WsClient::connect(&remote, &origin, "tenant", "credential")
            .err()
            .expect("remote plaintext must fail");
        assert!(error.contains("loopback"));
    }

    #[test]
    fn inventory_mirror_keeps_newest_prefix_within_wire_budget() {
        let sessions: Vec<_> = (0..1000)
            .rev()
            .map(|index| {
                json!({
                    "sessionId": index.to_string(),
                    "machineId": "local",
                    "agentType": "codex",
                    "workspacePath": "/work",
                    "title": "quoted \" title".repeat(75),
                    "status": "idle",
                    "updatedAt": "2026-11-30T00:00:00Z",
                    "avatarSeed": "seed"
                })
            })
            .collect();
        let inventory: pharos_api::MachineSessionsResponse = serde_json::from_value(json!({
            "machineId": "local",
            "inventoryStale": false,
            "sessions": sessions,
            "totalSessions": 1200
        }))
        .unwrap();
        let pages =
            inventory_pages(inventory.clone(), "enrolled", false, "2026-11-30T00:00:00Z").unwrap();
        assert!(pages.len() > 1);
        assert_eq!(
            pages
                .iter()
                .map(|page| page["sessions"].as_array().unwrap().len())
                .sum::<usize>(),
            sessions.len()
        );
        assert!(
            pages
                .iter()
                .all(|page| serde_json::to_vec(page).unwrap().len()
                    <= pharos_api::MACHINE_INVENTORY_MAX_BYTES
                    && page["sourceComplete"] == false
                    && page["totalSessions"] == 1200)
        );
        let rows: Vec<_> = pages
            .iter()
            .flat_map(|page| page["sessions"].as_array().unwrap())
            .collect();
        for (row, source) in rows.iter().zip(sessions) {
            assert_eq!(row["sessionId"], source["sessionId"]);
            assert_eq!(row["machineId"], "enrolled");
        }
    }

    #[test]
    fn websocket_nonce_and_mask_use_system_entropy() {
        let mut nonce = [0u8; 16];
        let mut second = [0u8; 16];
        fill_random(&mut nonce).unwrap();
        fill_random(&mut second).unwrap();
        assert_ne!(nonce, second);
    }

    #[cfg(windows)]
    #[test]
    fn windows_directory_errors_are_not_interpreted_as_unix_errno() {
        let not_found = std::io::Error::from_raw_os_error(2);
        assert_eq!(directory_error_code(&not_found), NodeStreamErrorCode::ExecutionFailed);
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "reparse");
        assert_eq!(directory_error_code(&denied), NodeStreamErrorCode::OutsideAuthorizedRoots);
    }

    #[test]
    fn rfc6455_websocket_accept_vector() {
        assert_eq!(
            websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn reconnect_backoff_doubles_until_cap() {
        let mut backoff = RECONNECT_BASE_BACKOFF;
        backoff = next_reconnect_backoff_with_jitter(backoff, 0);
        assert_eq!(backoff, Duration::from_millis(400));
        for _ in 0..20 {
            backoff = next_reconnect_backoff_with_jitter(backoff, 0);
        }
        assert_eq!(backoff, RECONNECT_MAX_BACKOFF);
    }

    #[test]
    fn reconnect_backoff_jitter_stays_within_band() {
        let base = Duration::from_secs(1);
        for jitter in [0u64, 1, 100, 250, 10_000] {
            let next = next_reconnect_backoff_with_jitter(base, jitter);
            assert!(next >= Duration::from_secs(2));
            assert!(next <= RECONNECT_MAX_BACKOFF.saturating_add(Duration::from_secs(8)));
        }
    }

    #[test]
    fn receipt_cache_survives_across_logical_reconnects() {
        let mut cache = ReceiptCache::new();
        cache.insert("op-1".into(), NodeStreamClientFrame::Pong { ts: 1 });
        // Simulate reconnect by reusing the same cache instance (run_with_config does this).
        assert!(cache.get("op-1").is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn node_connect_enforces_policy_roots_shell_opt_in_and_audit_log() {
        let dir = tempfile::tempdir().unwrap();
        let base_dir = fs::canonicalize(dir.path()).unwrap();
        let root = base_dir.join("authorized");
        let outside = base_dir.join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("hello.txt"), b"hi").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape_link")).unwrap();

        let policy_path = base_dir.join("node-policy.json");
        let policy = CapabilityPolicy::with_defaults(&[root.clone()]).unwrap();
        policy.save_to_file(&policy_path).unwrap();

        let audit_path = base_dir.join("audit.jsonl");
        let receipts: Arc<Mutex<Vec<NodeStreamClientFrame>>> = Arc::new(Mutex::new(Vec::new()));
        let receipts_srv = receipts.clone();

        let root_for_srv = root.clone();
        let outside_for_srv = outside.clone();
        let policy_for_srv = policy_path.clone();

        let app = Router::new().route(
            "/api/v1/tenants/tenant-a/nodes/me/stream",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
                let receipts_srv = receipts_srv.clone();
                let root_for_srv = root_for_srv.clone();
                let outside_for_srv = outside_for_srv.clone();
                let policy_for_srv = policy_for_srv.clone();
                async move {
                    assert_eq!(
                        headers.get("authorization").and_then(|v| v.to_str().ok()),
                        Some("Bearer phn1_synthetic_cred")
                    );
                    assert!(headers.get("cookie").is_none());
                    ws.on_upgrade(move |mut socket: WebSocket| async move {
                        let welcome = serde_json::to_string(&NodeStreamServerFrame::Welcome {
                            heartbeat_interval_ms: 5_000,
                        })
                        .unwrap();
                        socket.send(Message::Text(welcome.into())).await.unwrap();

                        // Expect Hello
                        let hello_msg = match socket.recv().await.unwrap().unwrap() {
                            Message::Text(t) => t,
                            other => panic!("expected text hello, got {other:?}"),
                        };
                        let hello: NodeStreamClientFrame =
                            serde_json::from_str(&hello_msg).unwrap();
                        match hello {
                            NodeStreamClientFrame::Hello {
                                protocol_version,
                                node_id,
                                policy_summary,
                            } => {
                                assert_eq!(protocol_version, NODE_STREAM_PROTOCOL_VERSION);
                                assert_eq!(node_id, "ed25519:testnode");
                                assert_eq!(
                                    policy_summary.authorized_roots,
                                    vec![root_for_srv.to_string_lossy().into_owned()]
                                );
                                assert!(!policy_summary
                                    .enabled_capabilities
                                    .contains(&NodeCapability::ShellExec));
                            }
                            other => panic!("unexpected frame: {other:?}"),
                        }

                        let dispatches = vec![
                            (
                                "op-browse-ok",
                                NodeOperationKind::FsBrowse,
                                json!({"path": root_for_srv.to_string_lossy()}),
                            ),
                            (
                                "op-browse-escape",
                                NodeOperationKind::FsBrowse,
                                json!({"path": root_for_srv.join("escape_link").to_string_lossy()}),
                            ),
                            (
                                "op-proj-outside",
                                NodeOperationKind::ProjectCreate,
                                json!({"path": outside_for_srv.join("new_proj").to_string_lossy()}),
                            ),
                            (
                                "op-proj-ok",
                                NodeOperationKind::ProjectCreate,
                                json!({"path": root_for_srv.join("proj_ok").to_string_lossy()}),
                            ),
                            (
                                "op-shell-denied",
                                NodeOperationKind::ShellExec,
                                json!({"cwd": root_for_srv.to_string_lossy(), "command": "echo denied"}),
                            ),
                        ];

                        for (op_id, kind, payload) in dispatches {
                            let msg = serde_json::to_string(&NodeStreamServerFrame::Dispatch {
                                operation_id: op_id.into(),
                                idempotency_key: format!("idem-{op_id}"),
                                kind,
                                payload,
                            })
                            .unwrap();
                            socket.send(Message::Text(msg.into())).await.unwrap();
                            loop {
                                let raw = match socket.recv().await.unwrap().unwrap() {
                                    Message::Text(t) => t,
                                    Message::Ping(p) => {
                                        let _ = socket.send(Message::Pong(p)).await;
                                        continue;
                                    }
                                    other => panic!("unexpected ws message: {other:?}"),
                                };
                                let frame: NodeStreamClientFrame =
                                    serde_json::from_str(&raw).unwrap();
                                receipts_srv.lock().unwrap().push(frame.clone());
                                if let NodeStreamClientFrame::OperationReceipt { ref operation_id, .. } = frame {
                                    let ack = NodeStreamServerFrame::OperationReceiptAck { operation_id: operation_id.clone(), receipt: frame.clone() };
                                    socket.send(Message::Text(serde_json::to_string(&ack).unwrap().into())).await.unwrap();
                                    if operation_id == op_id { break; }
                                }
                            }
                        }

                        // Enable shell.exec explicitly in node-policy.json, then dispatch shell.exec.
                        let mut updated = CapabilityPolicy::load_from_file(&policy_for_srv).unwrap();
                        updated.enable(Capability::ShellExec);
                        updated.save_to_file(&policy_for_srv).unwrap();

                        let shell_ok_msg = serde_json::to_string(&NodeStreamServerFrame::Dispatch {
                            operation_id: "op-shell-ok".into(),
                            idempotency_key: "idem-shell-ok".into(),
                            kind: NodeOperationKind::ShellExec,
                            payload: json!({
                                "cwd": root_for_srv.to_string_lossy(),
                                "command": "printf 'hello-shell'"
                            }),
                        })
                        .unwrap();
                        socket.send(Message::Text(shell_ok_msg.into())).await.unwrap();
                        loop {
                            let raw = match socket.recv().await.unwrap().unwrap() {
                                Message::Text(t) => t,
                                _ => continue,
                            };
                            let frame: NodeStreamClientFrame =
                                serde_json::from_str(&raw).unwrap();
                            receipts_srv.lock().unwrap().push(frame.clone());
                            if let NodeStreamClientFrame::OperationReceipt { ref operation_id, .. } = frame {
                                let ack = NodeStreamServerFrame::OperationReceiptAck { operation_id: operation_id.clone(), receipt: frame.clone() };
                                socket.send(Message::Text(serde_json::to_string(&ack).unwrap().into())).await.unwrap();
                                if operation_id == "op-shell-ok" { break; }
                            }
                        }

                        // Keep the transport alive until the client observes
                        // Close and acknowledges it. Dropping immediately can
                        // reset an in-flight policy update before the client
                        // has read our final ack/Close frames.
                        socket.send(Message::Close(None)).await.unwrap();
                        tokio::time::timeout(Duration::from_secs(5), async {
                            while let Some(message) = socket.recv().await {
                                if matches!(message.unwrap(), Message::Close(_)) {
                                    return;
                                }
                            }
                            panic!("client disconnected before close acknowledgement");
                        }).await.expect("client close acknowledgement timed out");
                    })
                    .into_response()
                }
            }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let base_url = format!("http://{addr}");
        let device_file = base_dir.join("device.json");
        fs::write(
            &device_file,
            json!({
                "bindingVersion": 1,
                "base": base_url,
                "origin": base_url,
                "tenant": "tenant-a",
                "nodeId": "ed25519:testnode",
                "credential": "phn1_synthetic_cred"
            })
            .to_string(),
        )
        .unwrap();
        fs::set_permissions(&device_file, fs::Permissions::from_mode(0o600)).unwrap();

        let args = vec![
            "--base-url".into(),
            base_url.clone(),
            "--origin".into(),
            base_url,
            "--tenant".into(),
            "tenant-a".into(),
            "--device-file".into(),
            device_file.display().to_string(),
            "--policy-file".into(),
            policy_path.display().to_string(),
            "--audit-log".into(),
            audit_path.display().to_string(),
            "--once".into(),
        ];

        let cli_res = tokio::task::spawn_blocking(move || execute(args))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cli_res["operations"], 6);
        assert_eq!(cli_res["disconnected"], true);

        srv_task.abort();

        // Check outside directory was NOT created and authorized project WAS created.
        assert!(!outside.join("new_proj").exists());
        assert!(root.join("proj_ok").is_dir());

        let frames = receipts.lock().unwrap();
        let find_receipt = |id: &str| -> (bool, Option<Value>, Option<NodeStreamErrorCode>) {
            frames
                .iter()
                .find_map(|f| match f {
                    NodeStreamClientFrame::OperationReceipt {
                        operation_id,
                        ok,
                        result,
                        error_code,
                        ..
                    } if operation_id == id => Some((*ok, result.clone(), *error_code)),
                    _ => None,
                })
                .unwrap()
        };

        let (ok, res, _) = find_receipt("op-browse-ok");
        assert!(ok);
        let entries = res.unwrap()["entries"].as_array().unwrap().clone();
        assert!(entries.iter().any(|e| e["name"] == "hello.txt"));
        // Symlink pointing outside roots is filtered out of browse entries.
        assert!(!entries.iter().any(|e| e["name"] == "escape_link"));

        let (ok, _, err_code) = find_receipt("op-browse-escape");
        assert!(!ok);
        assert_eq!(err_code, Some(NodeStreamErrorCode::OutsideAuthorizedRoots));

        let (ok, _, err_code) = find_receipt("op-proj-outside");
        assert!(!ok);
        assert_eq!(err_code, Some(NodeStreamErrorCode::OutsideAuthorizedRoots));

        let (ok, res, _) = find_receipt("op-proj-ok");
        assert!(ok);
        assert_eq!(res.unwrap()["created"], true);

        let (ok, _, err_code) = find_receipt("op-shell-denied");
        assert!(!ok);
        assert_eq!(err_code, Some(NodeStreamErrorCode::CapabilityDisabled));

        let (ok, res, _) = find_receipt("op-shell-ok");
        assert!(ok);
        assert_eq!(res.unwrap()["stdout"], "hello-shell");
        assert!(frames.iter().any(|f| matches!(
            f,
            NodeStreamClientFrame::StreamChunk { operation_id, data, .. }
            if operation_id == "op-shell-ok" && data == "hello-shell"
        )));

        // Verify audit.jsonl recorded every operation decision cleanly.
        let audit_text = fs::read_to_string(&audit_path).unwrap();
        let audit_rows: Vec<Value> = audit_text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(audit_rows.len(), 6);
        assert_eq!(audit_rows[0]["actor"], "op-browse-ok");
        assert_eq!(audit_rows[0]["decision"], "allowed");
        assert_eq!(audit_rows[1]["actor"], "op-browse-escape");
        assert_eq!(audit_rows[1]["decision"], "denied");
        assert_eq!(audit_rows[2]["actor"], "op-proj-outside");
        assert_eq!(audit_rows[2]["decision"], "denied");
        assert_eq!(audit_rows[3]["actor"], "op-proj-ok");
        assert_eq!(audit_rows[3]["decision"], "allowed");
        assert_eq!(audit_rows[4]["actor"], "op-shell-denied");
        assert_eq!(audit_rows[4]["decision"], "denied");
        assert_eq!(audit_rows[5]["actor"], "op-shell-ok");
        assert_eq!(audit_rows[5]["decision"], "allowed");
    }
}

#[cfg(all(test, unix))]
mod desktop_tests {
    use super::*;

    fn receipt(frame: NodeStreamClientFrame) -> (bool, Option<Value>, Option<NodeStreamErrorCode>) {
        match frame {
            NodeStreamClientFrame::OperationReceipt {
                ok,
                result,
                error_code,
                ..
            } => (ok, result, error_code),
            _ => panic!("expected receipt"),
        }
    }

    #[test]
    fn desktop_policy_validation_execution_and_audit() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("agent-desktop");
        fs::write(&binary, "#!/bin/sh\ncase \"$1\" in\nversion) printf '{\"version\":\"fake\"}' ;;\nwait) sleep 1 ;;\nsnapshot) head -c 300000 /dev/zero | tr '\\000' x ;;\nscreenshot) shift; printf png > \"$1\" ;;\nesac\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let audit_path = dir.path().join("audit.jsonl");
        let audit = AuditLog::open(&audit_path).unwrap();
        let mut policy = CapabilityPolicy::with_defaults(&[]).unwrap();
        let artifacts = dir.path().join("artifacts");
        let call = |policy: &CapabilityPolicy, payload: Value| {
            receipt(handle_desktop_control_with_binary(
                policy,
                &audit,
                "op",
                &payload,
                &artifacts,
                Some(&binary),
            ))
        };
        assert_eq!(
            call(&policy, json!({"command":"version"})).2,
            Some(NodeStreamErrorCode::CapabilityDisabled)
        );
        policy.enable(Capability::DesktopControl);
        for payload in [
            json!({"command":"sandbox"}),
            json!({"command":"permissions","args":["--request"]}),
            json!({"command":"permissions","args":["--guide"]}),
            json!({"command":"screenshot","args":["/tmp/escape.png"]}),
            json!({"command":"launch","args":["--env=SECRET=value"]}),
            json!({"command":"snapshot","args":["--session", "foreign"]}),
        ] {
            assert_eq!(
                call(&policy, payload).2,
                Some(NodeStreamErrorCode::InvalidRequest)
            );
        }
        let (_, result, _) = call(&policy, json!({"command":"version"}));
        assert_eq!(result.unwrap()["stdoutJson"]["version"], "fake");
        let (_, result, _) = call(&policy, json!({"command":"wait","timeoutMs":20}));
        assert_eq!(result.unwrap()["timedOut"], true);
        let (_, result, _) = call(&policy, json!({"command":"snapshot"}));
        let result = result.unwrap();
        assert_eq!(result["truncated"], true);
        assert_eq!(
            result["stdout"].as_str().unwrap().len(),
            DESKTOP_OUTPUT_LIMIT
        );
        let (_, result, _) = call(&policy, json!({"command":"screenshot"}));
        let result = result.unwrap();
        let path = PathBuf::from(result["artifact"]["path"].as_str().unwrap());
        assert!(path.starts_with(fs::canonicalize(&artifacts).unwrap()));
        assert_eq!(result["artifact"]["byteSize"], 3);
        let rows: Vec<Value> = fs::read_to_string(audit_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 11);
        assert_eq!(rows[0]["decision"], "denied");
        assert_eq!(rows[7]["capability"], "desktop.control");
        assert_eq!(rows[7]["decision"], "allowed");
    }

    #[test]
    #[ignore = "requires local agent-desktop and macOS permissions"]
    fn real_agent_desktop_permissions_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let audit = AuditLog::open(&dir.path().join("audit.jsonl")).unwrap();
        let mut policy = CapabilityPolicy::with_defaults(&[]).unwrap();
        policy.enable(Capability::DesktopControl);
        for command in ["permissions", "version"] {
            let (ok, result, error) = receipt(handle_desktop_control(
                &policy,
                &audit,
                command,
                &json!({"command":command}),
                &dir.path().join("artifacts"),
            ));
            assert!(ok, "{error:?}");
            let result = result.unwrap();
            println!("{command}: {}", result["stdout"]);
            assert_eq!(result["exitCode"], 0);
        }
    }
}
