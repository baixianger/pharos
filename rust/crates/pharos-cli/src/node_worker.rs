//! Explicit outbound worker. The local journal fences every external send.
pub(crate) mod hitl;
#[cfg(windows)]
mod durable;
pub(crate) mod stream;
pub(crate) mod directory;
use crate::node_audit::{AuditEvent, AuditLog, Decision};
use crate::node_policy::{Capability, CapabilityPolicy};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::os::unix::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawFd};
use url::Url;

const LIMIT: u64 = 65536;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(['\r', '\n']))
        .ok_or("invalid configuration or command")
}
fn private(path: &Path) -> Result<Vec<u8>, &'static str> {
    if !path.is_absolute() {
        return Err("private paths must be absolute");
    }
    #[cfg(unix)]
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "cannot open private file")?;
    #[cfg(windows)]
    let f = pharos_platform::open_private_file(path).map_err(|_| "cannot open private file")?;
    let m = f.metadata().map_err(|_| "cannot inspect private file")?;
    #[cfg(unix)]
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
        || m.len() > LIMIT
    {
        return Err("insecure private file");
    }
    #[cfg(windows)]
    if m.len() > LIMIT { return Err("insecure private file"); }
    let mut data = Vec::new();
    f.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| "cannot read private file")?;
    if data.len() as u64 > LIMIT {
        return Err("private file too large");
    }
    Ok(data)
}
fn read_json(path: &Path) -> Result<Value, &'static str> {
    serde_json::from_slice(&private(path)?).map_err(|_| "invalid private JSON")
}
fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn endpoint(base: &Url, seg: &[&str]) -> Result<Url, &'static str> {
    let mut u = base.clone();
    u.path_segments_mut()
        .map_err(|_| "invalid URL")?
        .pop_if_empty()
        .extend(seg);
    Ok(u)
}
fn http(
    method: &str,
    url: &Url,
    token: &str,
    origin: Option<&str>,
    body: Option<Value>,
    timeout: u64,
) -> Result<Value, &'static str> {
    http_with_host(method, url, token, origin, None, body, timeout)
}
// A loopback base reaches a Server whose Host policy expects the public origin
// (local reverse proxy or Tailscale off); TCP stays on loopback, Host follows origin.
fn http_with_host(
    method: &str,
    url: &Url,
    token: &str,
    origin: Option<&str>,
    host: Option<&str>,
    body: Option<Value>,
    timeout: u64,
) -> Result<Value, &'static str> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(timeout))
        .build();
    let mut req = agent
        .request(method, url.as_str())
        .set("Authorization", &format!("Bearer {token}"));
    if let Some(o) = origin {
        req = req.set("Origin", o);
    }
    if let Some(h) = host {
        req = req.set("Host", h);
    }
    let response = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    }
    .map_err(|error| {
        #[cfg(debug_assertions)]
        {
            let endpoint = if url.path() == "/api/v1/node/hitl/bridge" { "owner" }
                else if url.path().ends_with("/nodes/me/hitl/read/claim") { "server_read_claim" }
                else if url.path().contains("/nodes/me/hitl/read/") && url.path().ends_with("/response") { "server_read_response" }
                else if url.path().ends_with("/nodes/me/hitl/claim") { "server_command_claim" }
                else { "server_other" };
            match &error {
                ureq::Error::Status(code, _) => eprintln!("fixture_http_failure endpoint={endpoint} status={code}"),
                ureq::Error::Transport(transport) => {
                    use std::error::Error as _;
                    let mut source = transport.source();
                    let mut errno = None;
                    while let Some(err) = source {
                        if let Some(io) = err.downcast_ref::<std::io::Error>() { errno = io.raw_os_error(); }
                        source = err.source();
                    }
                    let kind = match transport.kind() {
                        ureq::ErrorKind::InvalidUrl => "InvalidUrl", ureq::ErrorKind::UnknownScheme => "UnknownScheme",
                        ureq::ErrorKind::Dns => "Dns", ureq::ErrorKind::InsecureRequestHttpsOnly => "InsecureRequestHttpsOnly",
                        ureq::ErrorKind::ConnectionFailed => "ConnectionFailed", ureq::ErrorKind::TooManyRedirects => "TooManyRedirects",
                        ureq::ErrorKind::BadStatus => "BadStatus", ureq::ErrorKind::BadHeader => "BadHeader",
                        ureq::ErrorKind::Io => "Io", ureq::ErrorKind::InvalidProxyUrl => "InvalidProxyUrl",
                        ureq::ErrorKind::ProxyConnect => "ProxyConnect", ureq::ErrorKind::ProxyUnauthorized => "ProxyUnauthorized",
                        ureq::ErrorKind::HTTP => "HTTP", _ => "Other",
                    };
                    eprintln!("fixture_http_failure endpoint={endpoint} transport={kind} errno={}", errno.unwrap_or(0));
                }
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = error;
        "request failed or outcome uncertain"
    })?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid response")?;
    if bytes.len() as u64 > LIMIT {
        return Err("response too large");
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid response")
}
// Shared by the independently configured outbound HTTP clients.
fn server_origin(base: &Url, origin: &Url) -> Result<Option<String>, &'static str> {
    let local = matches!(base.host_str(), Some("127.0.0.1" | "::1" | "localhost"));
    let split = local && base.scheme() == "http" && origin.scheme() == "https";
    if (!local && base.scheme() != "https")
        || !matches!(base.scheme(), "http" | "https")
        || (base.origin() != origin.origin() && !split)
        || [base, origin].iter().any(|u| u.host_str().is_none() || u.path() != "/"
            || !u.username().is_empty() || u.password().is_some()
            || u.query().is_some() || u.fragment().is_some())
    { return Err("invalid server origin"); }
    Ok((base.origin() != origin.origin()).then(|| origin[url::Position::BeforeHost..url::Position::AfterPort].to_owned()))
}

fn classify_interrupt_http_error(status:u16, body:&Value)->Result<Value,&'static str> {
    if status==502 && body["error"]["code"]=="unsupportedOperation" && body["error"]["field"]=="interrupt" {
        return Ok(json!({"state":"unsupported", "reason":body["error"]["message"].as_str()}));
    }
    Err("request failed or outcome uncertain")
}

fn interrupt_http(url: &Url, token: &str, request_id: &str, interrupt_operation_id: &str) -> Result<Value, &'static str> {
    let agent=ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(60)).build();
    let response = match agent.post(url.as_str()).set("Authorization",&format!("Bearer {token}")).send_json(json!({"requestId":request_id,"interruptOperationId":interrupt_operation_id})) {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let mut bytes=Vec::new();
            response.into_reader().take(LIMIT+1).read_to_end(&mut bytes).map_err(|_| "invalid response")?;
            if bytes.len() as u64 > LIMIT { return Err("response too large"); }
            let body:Value=serde_json::from_slice(&bytes).map_err(|_| "invalid response")?;
            return classify_interrupt_http_error(code, &body);
        }
        Err(_) => return Err("request failed or outcome uncertain"),
    };
    let mut bytes=Vec::new();
    response.into_reader().take(LIMIT+1).read_to_end(&mut bytes).map_err(|_| "invalid response")?;
    if bytes.len() as u64 > LIMIT { return Err("response too large"); }
    serde_json::from_slice(&bytes).map_err(|_| "invalid response")
}
fn cancel_grant_scope(g: &Value) -> Value {
    json!({"base":g["base"],"origin":g["origin"],"tenant":g["tenant"],"nodeId":g["nodeId"],"grantId":g["grantId"],"channelId":g["channelId"],"sessionRef":g["sessionRef"],"sessionId":g["sessionId"],"projectRef":g["projectRef"],"projectPath":g["projectPath"],"ownerBase":g["ownerBase"],"ownerTokenFile":g["ownerTokenFile"],"allowedOperations":g["allowedOperations"],"expiresAt":g["expiresAt"],"revision":g["revision"],"enabled":g["enabled"]})
}
fn interrupt_receipt_state(value: Value, session: &str, request: &str, operation: &str) -> Result<&'static str, &'static str> {
    use pharos_api::{NodeInterruptReceipt,NodeInterruptState,NodeInterruptTerminal};
    let receipt:NodeInterruptReceipt=serde_json::from_value(value).map_err(|_|"invalid interrupt receipt")?;
    if !receipt.validate() || receipt.session_id!=session || receipt.operation_id!=operation || receipt.request_id.as_deref()!=Some(request) {return Err("interrupt identity mismatch");}
    Ok(match (receipt.state,receipt.terminal_status) {
        (NodeInterruptState::Pending,None)=>"pending", (NodeInterruptState::Unknown,None)=>"unknown", (NodeInterruptState::Dispatched,None)=>"dispatched",
        (NodeInterruptState::Terminal,Some(NodeInterruptTerminal::Cancelled))=>"terminal_cancelled", (NodeInterruptState::Terminal,Some(NodeInterruptTerminal::Completed))=>"terminal_completed", (NodeInterruptState::Terminal,Some(NodeInterruptTerminal::Failed))=>"terminal_failed", _=>return Err("invalid interrupt state")
    })
}
struct Worker {
    device: Value,
    grant_path: PathBuf,
    dir: PathBuf,
    base: Url,
    host_header: Option<String>,
    origin: String,
    token: String,
    tenant: String,
    node: String,
    policy_file: Option<PathBuf>,
    audit: AuditLog,
    #[cfg(unix)]
    _lock: File,
    #[cfg(windows)]
    journal: durable::Journal,
    stream: Option<std::sync::Arc<stream::Link>>,
}
impl Worker {
    #[cfg(test)]
    fn open(device_path: &Path, grant_path: &Path, dir: &Path) -> Result<Self, &'static str> {
        Self::open_with_options(device_path, grant_path, dir, None, None)
    }

    fn open_with_options(
        device_path: &Path,
        grant_path: &Path,
        dir: &Path,
        policy_file: Option<&Path>,
        audit_log: Option<&Path>,
    ) -> Result<Self, &'static str> {
        let device = read_json(device_path)?;
        let base = Url::parse(text(&device, "base")?).map_err(|_| "invalid server URL")?;
        let origin = text(&device, "origin")?.to_owned();
        let origin_url = Url::parse(&origin).map_err(|_| "invalid origin")?;
        let local = base
            .host_str()
            .map(|h| h == "127.0.0.1" || h == "::1" || h == "localhost")
            .unwrap_or(false);
        // A loopback base may pair with a distinct HTTPS public origin (same
        // split as `node connect --base-url/--origin`); remote bases must match.
        let split_loopback = local
            && base.scheme() == "http"
            && origin_url.scheme() == "https"
            && origin_url.host_str().is_some()
            && origin_url.username().is_empty()
            && origin_url.password().is_none();
        if (!local && base.scheme() != "https")
            || !matches!(base.scheme(), "http" | "https")
            || (base.origin() != origin_url.origin() && !split_loopback)
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err("invalid server origin");
        }
        let token = text(&device, "credential")?.to_owned();
        let tenant = text(&device, "tenant")?.to_owned();
        let node = text(&device, "nodeId")?.to_owned();
        if !safe_id(&tenant) {
            return Err("invalid tenant");
        }
        if !dir.is_absolute() {
            return Err("journal path must be absolute");
        }
        #[cfg(unix)]
        let m = fs::symlink_metadata(dir).map_err(|_| "journal directory missing")?;
        #[cfg(unix)]
        if !m.is_dir()
            || m.file_type().is_symlink()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
        {
            return Err("insecure journal directory");
        }
        let _policy = match policy_file {
            Some(path) => {
                CapabilityPolicy::load_from_file(path).map_err(|_| "invalid or insecure policy file")?
            }
            None => CapabilityPolicy::new(&[], [Capability::SessionChat])
                .map_err(|_| "failed to build default policy")?,
        };
        let audit_path = match audit_log {
            Some(path) => path.to_path_buf(),
            None => dir.join("audit.jsonl"),
        };
        let audit = AuditLog::open(&audit_path).map_err(|_| "cannot open audit log")?;
        #[cfg(unix)]
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join("worker.lock"))
            .map_err(|_| "cannot open worker lock")?;
        #[cfg(unix)]
        let lm = lock.metadata().map_err(|_| "cannot inspect worker lock")?;
        #[cfg(unix)]
        if !lm.is_file()
            || lm.uid() != unsafe { libc::geteuid() }
            || lm.mode() & 0o077 != 0
            || lm.nlink() != 1
            || unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err("worker already running or insecure lock");
        }
        #[cfg(windows)]
        let journal = durable::Journal::open(dir, "worker.sqlite3", "worker.lock", None, &format!("worker:{tenant}:{node}"))?;
        let host_header = if split_loopback && base.origin() != origin_url.origin() {
            let public_host = origin_url.host_str().ok_or("invalid origin")?;
            Some(match origin_url.port() {
                Some(p) => format!("{public_host}:{p}"),
                None => public_host.to_owned(),
            })
        } else {
            None
        };
        let w = Self {
            device,
            grant_path: grant_path.into(),
            dir: dir.into(),
            base,
            host_header,
            origin,
            token,
            tenant,
            node,
            policy_file: policy_file.map(Path::to_path_buf),
            audit,
            #[cfg(unix)]
            _lock: lock,
            #[cfg(windows)]
            journal,
            stream: None,
        };
        #[cfg(unix)]
        w.cleanup_temps()?;
        w.grant()?;
        Ok(w)
    }

    fn authorize_command(
        &self,
        c: &Value,
        g: &Value,
        cap: Capability,
        stage_op: &str,
    ) -> Result<(), &'static str> {
        self.authorize_command_inner(c, g, cap, stage_op, true)
    }
    fn authorize_command_inner(
        &self, c: &Value, g: &Value, cap: Capability, stage_op: &str, record_allow: bool,
    ) -> Result<(), &'static str> {
        let subject = g["sessionRef"].as_str().unwrap_or(self.node.as_str());
        let policy = match self.policy_file.as_deref() {
            Some(path) => CapabilityPolicy::load_from_file(path).map_err(|_| {
                let _ = self.audit.record(&AuditEvent { actor: stage_op, capability: cap.as_str(), subject, decision: Decision::Denied, reason: Some("invalid or insecure policy file") });
                "invalid or insecure policy file"
            })?,
            None => CapabilityPolicy::new(&[], [Capability::SessionChat]).map_err(|_| "failed to build default policy")?,
        };
        if !policy.allows(cap) {
            let _ = self.audit.record(&AuditEvent {
                actor: stage_op,
                capability: cap.as_str(),
                subject,
                decision: Decision::Denied,
                reason: Some("capability disabled"),
            });
            return Err("capability disabled by node policy");
        }
        if let Some(path_str) = c["cwd"]
            .as_str()
            .or_else(|| c["projectPath"].as_str())
            .or_else(|| g["projectPath"].as_str())
        {
            if let Err(err) = policy.authorize_path(cap, Path::new(path_str)) {
                let reason = err.to_string();
                let _ = self.audit.record(&AuditEvent {
                    actor: stage_op,
                    capability: cap.as_str(),
                    subject,
                    decision: Decision::Denied,
                    reason: Some(&reason),
                });
                return Err("path rejected by node policy");
            }
        }
        if record_allow { self.audit
            .record(&AuditEvent {
                actor: stage_op,
                capability: cap.as_str(),
                subject,
                decision: Decision::Allowed,
                reason: None,
            })
            .map_err(|_| "audit log write failed")?; }
        Ok(())
    }
    fn grant(&self) -> Result<Value, &'static str> {
        let g = read_json(&self.grant_path)?;
        if g["base"] != self.device["base"]
            || g["origin"] != self.device["origin"]
            || g["tenant"] != self.tenant
            || g["nodeId"] != self.node
            || g["enabled"] != true
            || !(g["allowedOperations"] == json!(["session.send"])
                || g["allowedOperations"] == json!(["session.send", "session.cancel"]))
            || g["expiresAt"].as_u64().filter(|x| *x > now()).is_none()
            || g["revision"].as_u64().filter(|x| *x > 0).is_none()
            || !safe_id(text(&g, "grantId")?)
        {
            return Err("grant rejected");
        }
        text(&g, "channelId")?;
        text(&g, "sessionRef")?;
        text(&g, "sessionId")?;
        text(&g, "ownerTokenFile")?;
        let owner = Url::parse(text(&g, "ownerBase")?).map_err(|_| "invalid owner URL")?;
        if owner.scheme() != "http"
            || !matches!(owner.host_str(), Some("127.0.0.1" | "::1" | "localhost"))
            || !owner.username().is_empty()
            || owner.password().is_some()
            || owner.query().is_some()
            || owner.fragment().is_some()
        {
            return Err("owner URL must be loopback HTTP");
        }
        Ok(g)
    }
    fn url(&self, tail: &[&str]) -> Result<Url, &'static str> {
        let mut s = vec!["api", "v1", "tenants", &self.tenant, "nodes", "me"];
        s.extend_from_slice(tail);
        endpoint(&self.base, &s)
    }
    fn call(
        &self,
        method: &str,
        tail: &[&str],
        body: Option<Value>,
    ) -> Result<Value, &'static str> {
        if tail.first() == Some(&"commands") {
            let link = self.stream.as_ref().ok_or("node commands require node connect WebSocket transport")?;
            // Server<->Node commands are WebSocket-only: never fall back to HTTP.
            if !link.connected() {
                return Err("node command path is WebSocket-only; stream disconnected");
            }
            if let ["commands", op, action] = tail {
                let action = match *action {
                    "receipt" => pharos_protocol::node_stream::CommandAction::Receipt,
                    "cancel-control" => pharos_protocol::node_stream::CommandAction::CancelControl,
                    "cancel-report" => pharos_protocol::node_stream::CommandAction::CancelReport,
                    _ => return Err("invalid stream command action"),
                };
                return link.call(op, action, body.unwrap_or(Value::Null));
            }
            return Err("invalid stream command path");
        }
        http_with_host(
            method,
            &self.url(tail)?,
            &self.token,
            Some(
                &Url::parse(&self.origin)
                    .map_err(|_| "invalid origin")?
                    .origin()
                    .ascii_serialization(),
            ),
            self.host_header.as_deref(),
            body,
            30,
        )
    }
    // Called only while holding the exclusive worker lock. Temporary files never
    // represent committed state, so recovery always reads the canonical journal.
    #[cfg(unix)]
    fn cleanup_temps(&self) -> Result<(), &'static str> {
        for entry in fs::read_dir(&self.dir).map_err(|_| "cannot read journal")? {
            let entry = entry.map_err(|_| "cannot read journal")?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(stem) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")) else { continue };
            let mut parts = stem.split('.');
            let Some(op) = parts.next() else { continue };
            if !safe_id(op) && !op.strip_prefix("cancel-").is_some_and(safe_id) { continue; }
            let rest: Vec<_> = parts.collect();
            if !rest.is_empty() && !(rest.len() == 2 && rest.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))) { continue; }
            let metadata = fs::symlink_metadata(entry.path()).map_err(|_| "cannot inspect journal temp")?;
            if metadata.is_file() && !metadata.file_type().is_symlink() && metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0 && metadata.nlink() == 1 {
                fs::remove_file(entry.path()).map_err(|_| "cannot remove journal temp")?;
            }
        }
        Ok(())
    }
    #[cfg(unix)]
    fn save(&self, op: &str, value: &Value) -> Result<(), &'static str> {
        if !safe_id(op) && !op.strip_prefix("cancel-").is_some_and(safe_id) {
            return Err("invalid operation ID");
        }
        let target = self.dir.join(format!("{op}.json"));
        static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let temp = self.dir.join(format!(".{op}.{}.{}.tmp", std::process::id(), TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp)
            .map_err(|_| "journal write blocked")?;
        let bytes = serde_json::to_vec(value).map_err(|_| "journal encoding failed")?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| "journal sync failed")?;
        fs::rename(&temp, &target).map_err(|_| "journal rename failed")?;
        File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(|_| "journal directory sync failed")
    }
    #[cfg(windows)]
    fn save(&self, op: &str, value: &Value) -> Result<(), &'static str> {
        if !safe_id(op) && !op.strip_prefix("cancel-").is_some_and(safe_id) { return Err("invalid operation ID"); }
        self.journal.put_durable(op, value)
    }
    fn journal_get(&self, op: &str) -> Result<Option<Value>, &'static str> {
        #[cfg(windows)] { self.journal.get(op) }
        #[cfg(unix)] { let path = self.dir.join(format!("{op}.json")); if path.exists() { read_json(&path).map(Some) } else { Ok(None) } }
    }
    fn journal_list(&self) -> Result<Vec<(String, Value)>, &'static str> {
        #[cfg(windows)] { self.journal.list() }
        #[cfg(unix)] {
            let mut records = Vec::new();
            for entry in fs::read_dir(&self.dir).map_err(|_| "cannot read journal")? {
                let path = entry.map_err(|_| "cannot read journal")?.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") { continue; }
                let id = path.file_stem().and_then(|s| s.to_str()).ok_or("invalid journal filename")?.to_owned();
                records.push((id, read_json(&path)?));
            }
            Ok(records)
        }
    }
    fn validate(&self, c: &Value, g: &Value) -> Result<(), &'static str> {
        self.validate_scope(c, g, true)
    }
    fn validate_scope(&self, c: &Value, g: &Value, require_live_lease: bool) -> Result<(), &'static str> {
        let op = text(c, "operationId")?;
        let attempt = text(c, "attemptId")?;
        if !safe_id(op)
            || !safe_id(attempt)
            || attempt != op
            || c["nodeId"] != self.node
            || c["channelId"] != g["channelId"]
            || c["grantId"] != g["grantId"]
            || c["grantRevision"] != g["revision"]
            || c["sessionRef"] != g["sessionRef"]
            || c["projectRef"] != g["projectRef"]
            || c["operation"] != "session.send"
            || c["leaseEpoch"].as_u64().filter(|n| *n > 0).is_none()
            || c["leaseExpiresAt"]
                .as_u64()
                .filter(|n| !require_live_lease || *n > now())
                .is_none()
            || c["objective"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 16384)
                .is_none()
        {
            return Err("command rejected");
        }
        Ok(())
    }
    fn receipt(&self, c: &Value, kind: &str, result: Value) -> Result<Value, &'static str> {
        self.call("POST", &["commands",text(c,"operationId")?,"receipt"],Some(receipt_body(c, kind, result)))
    }
    fn uncertain(&self, c: &Value, reason: &str) -> Result<(), &'static str> {
        let op = text(c, "operationId")?;
        let existing = self.journal_get(op)?.ok_or("journal missing")?;
        let scope = existing["executionGrant"].clone();
        self.save(op, &json!({"command":c,"state":"uncertain","reason":reason,"executionGrant":scope}))?;
        self.receipt(c, "uncertain", Value::String(reason.into()))?;
        self.save(op, &json!({"command":c,"state":"done_uncertain","reason":reason,"executionGrant":scope}))?;
        Err("operation outcome uncertain; reconciliation required")
    }
    fn process(&self, c: Value) -> Result<(), &'static str> {
        #[cfg(unix)]
        let _activity = pharos_platform::ClientActivityLease::acquire()
            .map_err(|_| "Node maintenance in progress; command was not started")?;
        let op = text(&c, "operationId")?.to_owned();
        if !safe_id(&op) {
            return Err("invalid operation");
        }
        if let Some(j) = self.journal_get(&op)? {
            let mut old = j["command"].clone();
            let mut new = c.clone();
            for key in ["attemptId", "leaseEpoch", "leaseExpiresAt"] {
                old.as_object_mut().ok_or("invalid journal")?.remove(key);
                new.as_object_mut().ok_or("invalid command")?.remove(key);
            }
            if old != new {
                return Err("operation redelivery mismatch");
            }
            if j["state"] == "done" {
                return Ok(());
            }
            if j["state"] == "accepted" && j["command"] != c {
                let prior_epoch = j["command"]["leaseEpoch"]
                    .as_u64()
                    .ok_or("invalid journal epoch")?;
                if c["leaseEpoch"]
                    .as_u64()
                    .filter(|epoch| *epoch > prior_epoch)
                    .is_none()
                {
                    return Err("stale lease epoch");
                }
                let g = self.grant()?;
                self.validate(&c, &g)?;
                self.save(&op, &json!({"command":c,"state":"accepted"}))?;
            } else if j["command"] != c {
                return Err(
                    "operation already started under another lease; reconciliation required",
                );
            }
            return match j["state"].as_str() {
                Some("pending_receipt") => {
                    self.validate_recovery_scope(&c, &j)?;
                    self.receipt(&c, text(&j, "kind")?, j["result"].clone())?;
                    self.save(&op, &json!({"command":c,"state":"done"}))
                }
                Some("pending_cancel_receipt") => {
                    self.validate_recovery_scope(&c, &j)?;
                    self.cancel_receipt(&c, j["cancelRevision"].as_u64().ok_or("invalid cancellation journal")?)?;
                    self.save(&op, &json!({"command":c,"state":"done"}))
                }
                Some("done") => Ok(()),
                Some("external_start") | Some("uncertain") | Some("done_uncertain") => self.reconcile_request(&j),
                Some("accepted") => self.start(c),
                _ => Err("invalid journal state"),
            };
        }
        let g = self.grant()?;
        self.validate(&c, &g)?;
        self.save(&op, &json!({"command":c,"state":"accepted"}))?;
        self.start(c)
    }
    fn start(&self, mut c: Value) -> Result<(), &'static str> {
        let op = text(&c, "operationId")?.to_owned();
        let g = self.grant()?;
        self.validate(&c, &g)?;
        self.authorize_command_inner(&c, &g, Capability::SessionChat, "session.send", false)?;
        let ack = self.receipt(&c, "started", Value::Null)?;
        let expiry = ack["leaseExpiresAt"]
            .as_u64()
            .filter(|x| *x >= now() + 320)
            .ok_or("started lease too short; reconciliation required")?;
        c["leaseExpiresAt"] = json!(expiry);
        let refreshed = self.grant()?;
        self.validate(&c, &refreshed)?;
        if g != refreshed {
            return Err("grant changed before execution");
        }
        let g = refreshed;
        let owner = Url::parse(text(&g, "ownerBase")?).map_err(|_| "invalid owner URL")?;
        let token_bytes = private(Path::new(text(&g, "ownerTokenFile")?))?;
        let token = std::str::from_utf8(&token_bytes)
            .map_err(|_| "invalid owner token")?
            .trim();
        if token.is_empty() || token.contains(['\r', '\n']) {
            return Err("invalid owner token");
        }
        let url = endpoint(
            &owner,
            &["api", "v1", "sessions", text(&g, "sessionId")?, "messages"],
        )?;
        self.save(&op, &json!({"command":c,"state":"external_start","executionGrant":cancel_grant_scope(&g)}))?;
        if let Err(error) = self.authorize_command(&c, &g, Capability::SessionChat, "session.send") {
            self.save(&op, &json!({"command":c,"state":"accepted"}))?;
            return Err(error);
        }
        let done = std::sync::atomic::AtomicBool::new(false);
        let response = thread::scope(|scope| {
            let monitor = scope.spawn(|| self.monitor_cancel(&c, &g, &done));
            let response = http("POST", &url, token, None, Some(json!({"text":c["objective"],"requestId":op})), 310);
            done.store(true, std::sync::atomic::Ordering::Release);
            let _ = monitor.join();
            response
        });
        let turn = match response {
            Ok(v) => v,
            Err(_) => return self.uncertain(&c, "outcome_unknown"),
        };
        if turn["sessionId"] != g["sessionId"] {
            return self.uncertain(&c, "outcome_unknown");
        }
        let (kind, result) = match turn["status"].as_str() {
            Some("completed") => {
                ("completed", Value::String(completed_result(&c, &turn)))
            }
            Some("cancelled") => {
                let cancel = self.journal_get(&format!("cancel-{op}"))?.ok_or("journal missing")?;
                if !matches!(cancel["state"].as_str(),Some("dispatched"|"terminal_cancelled")) || cancel["command"] != c || turn["turnId"].as_str().filter(|v|!v.is_empty()).is_none() || cancel["turnId"].as_str() != turn["turnId"].as_str() { return self.uncertain(&c, "unattributed_cancellation"); }
                let revision = cancel["cancelRevision"].as_u64().ok_or("invalid cancellation journal")?;
                self.save(&op, &json!({"command":c,"state":"pending_cancel_receipt","cancelRevision":revision,"executionGrant":cancel_grant_scope(&g)}))?;
                self.cancel_receipt(&c, revision)?;
                return self.save(&op, &json!({"command":c,"state":"done"}));
            }
            Some("failed") => ("failed", Value::String("provider_failed".into())),
            Some("needs_human") => return self.uncertain(&c, "needs_human"),
            _ => return self.uncertain(&c, "outcome_unknown"),
        };
        self.save(
            &op,
            &json!({"command":c,"state":"pending_receipt","kind":kind,"result":result,"executionGrant":cancel_grant_scope(&g)}),
        )?;
        self.receipt(&c, kind, result)?;
        self.save(&op, &json!({"command":c,"state":"done"}))
    }
    fn validate_recovery_scope(&self, c: &Value, j: &Value) -> Result<Value, &'static str> {
        let g = self.grant()?;
        self.validate_scope(c, &g, false)?;
        if !j["executionGrant"].as_object().is_some_and(|scope| scope.contains_key("projectPath"))
            || j["executionGrant"] != cancel_grant_scope(&g) {
            return Err("execution grant unavailable or changed");
        }
        self.authorize_command_inner(c, &g, Capability::SessionChat, "session.reconcile", false)?;
        Ok(g)
    }
    // Reconcile only the exact existing request; never resend an uncertain command.
    fn reconcile_request(&self, j: &Value) -> Result<(), &'static str> {
        let c = &j["command"];
        let op = text(c, "operationId")?;
        if j["state"] != "external_start" && j["reason"] != "outcome_unknown" {
            return Err("non-recoverable uncertain outcome");
        }
        let g = self.validate_recovery_scope(c, j)?;
        let owner = Url::parse(text(&g, "ownerBase")?).map_err(|_| "invalid owner URL")?;
        let token_bytes = private(Path::new(text(&g, "ownerTokenFile")?))?;
        let token = std::str::from_utf8(&token_bytes).map_err(|_| "invalid owner token")?.trim();
        if token.is_empty() || token.contains(['\r', '\n']) { return Err("invalid owner token"); }
        let session = text(&g, "sessionId")?;
        let url = endpoint(&owner, &["api", "v1", "sessions", session, "requests", op])?;
        let result = http("GET", &url, token, None, None, 1);
        let current = self.grant()?;
        if current != g { return Err("grant changed during reconciliation"); }
        self.validate_scope(c, &current, false)?;
        self.authorize_command_inner(c, &current, Capability::SessionChat, "session.reconcile", false)?;
        let response = match result { Ok(v) => v, Err(_) => {
            if j["state"] != "done_uncertain" { let _ = self.uncertain(c, "outcome_unknown"); }
            return Ok(());
        }};
        let turn = &response["turn"];
        if response["sessionId"] != session || response["requestId"] != op || response["state"] != "terminal"
            || turn["sessionId"] != session || turn["turnId"].as_str().filter(|v| !v.is_empty()).is_none() {
            if j["state"] != "done_uncertain" { let _ = self.uncertain(c, "outcome_unknown"); }
            return Ok(());
        }
        let (kind, result) = match turn["status"].as_str() {
            Some("completed") => ("completed", Value::String(completed_result(c, turn))),
            Some("failed") => ("failed", Value::String("provider_failed".into())),
            Some("cancelled") => {
                let cancel = self.journal_get(&format!("cancel-{op}")).ok().flatten();
                let Some(cancel) = cancel.filter(|cancel| matches!(cancel["state"].as_str(), Some("dispatched" | "terminal_cancelled"))
                    && cancel["command"] == *c && cancel["turnId"] == turn["turnId"]) else {
                    if j["state"] != "done_uncertain" { let _ = self.uncertain(c, "outcome_unknown"); }
                    return Ok(());
                };
                let revision = cancel["cancelRevision"].as_u64().ok_or("invalid cancellation journal")?;
                self.save(op, &json!({"command":c,"state":"pending_cancel_receipt","cancelRevision":revision,"executionGrant":cancel_grant_scope(&g)}))?;
                self.cancel_receipt(c, revision)?;
                return self.save(op, &json!({"command":c,"state":"done"}));
            }
            _ => { if j["state"] != "done_uncertain" { let _ = self.uncertain(c, "outcome_unknown"); } return Ok(()); }
        };
        self.save(op, &json!({"command":c,"state":"pending_receipt","kind":kind,"result":result,"executionGrant":cancel_grant_scope(&g)}))?;
        self.receipt(c, kind, result)?;
        self.save(op, &json!({"command":c,"state":"done"}))
    }
    fn cancel_receipt(&self, c: &Value, revision: u64) -> Result<(), &'static str> {
        self.call("POST", &["commands",text(c,"operationId")?,"receipt"], Some(json!({"attemptId":c["attemptId"],"leaseEpoch":c["leaseEpoch"],"kind":"cancelled","result":null,"cancelRevision":revision})))?;
        Ok(())
    }
    fn cancel_report(&self, c: &Value, revision: u64, status: &str) -> Result<(), &'static str> {
        if !matches!(status,"unsupported"|"uncertain"|"not_authorized") { return Err("invalid cancellation report"); }
        self.call("POST", &["commands",text(c,"operationId")?,"cancel-report"], Some(json!({"attemptId":c["attemptId"],"leaseEpoch":c["leaseEpoch"],"cancelRevision":revision,"status":status})))?;
        Ok(())
    }
    fn recover_cancel(&self, saved: &Value) -> Result<(), &'static str> {
        let c=&saved["command"];
        let op=text(c,"operationId")?;
        let journal=format!("cancel-{op}");
        let stop_id=text(saved,"interruptOperationId")?;
        if !safe_id(op) || !safe_id(stop_id) {return Err("invalid cancellation identity");}
        let revision=saved["cancelRevision"].as_u64().ok_or("invalid cancellation revision")?;
        let g=self.grant()?;self.validate(c,&g)?;
        if g["allowedOperations"] != json!(["session.send","session.cancel"]) {return Err("cancel grant missing");}
        if saved["executionGrant"] != cancel_grant_scope(&g) {return Err("grant changed since interrupt");}
        let owner=Url::parse(text(&g,"ownerBase")?).map_err(|_|"invalid owner URL")?;
        let session=text(&g,"sessionId")?;
        let url=endpoint(&owner,&["api","v1","sessions",session,"interrupt-operations",stop_id])?;
        let bytes=private(Path::new(text(&g,"ownerTokenFile")?))?;
        let token=std::str::from_utf8(&bytes).map_err(|_|"invalid owner token")?.trim();
        if token.is_empty() || token.contains(['\r','\n']) {return Err("invalid owner token");}
        let reply=http("GET",&url,token,None,None,30);
        if self.grant()? != g || self.validate(c,&g).is_err() {return Err("grant changed during recovery");}
        let (state,turn_id)=match reply {Ok(v)=> {let state=interrupt_receipt_state(v.clone(),session,op,stop_id).unwrap_or("uncertain");(state,v["turnId"].as_str().map(str::to_owned))},Err(_)=>("uncertain",None)};
        self.save(&journal,&json!({"command":c,"state":state,"turnId":turn_id,"cancelRevision":revision,"interruptOperationId":stop_id,"executionGrant":cancel_grant_scope(&g)}))?;
        if matches!(state,"unknown"|"uncertain") {if self.grant()? != g || self.validate(c,&g).is_err() {return Err("grant changed before report");} self.cancel_report(c,revision,"uncertain")?;}
        Ok(())
    }
    fn monitor_cancel(&self, c: &Value, execution_grant: &Value, done: &std::sync::atomic::AtomicBool) {
        let Ok(op) = text(c, "operationId") else { return; };
        let journal = format!("cancel-{op}");
        if !safe_id(op) { return; }
        match self.journal_get(&journal) { Ok(Some(saved)) => { let _=self.recover_cancel(&saved); return; }, Ok(None) => (), Err(_) => return }
        let mut stop_id: Option<String> = None;
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            if let Some(link) = &self.stream {
                if !link.wait_cancel(op, done) { return; }
            }
            let Ok(g) = self.grant() else { return; };
            if &g != execution_grant || self.validate(c, &g).is_err() { return; }
            let control = self.call("POST", &["commands",op,"cancel-control"], Some(json!({"attemptId":c["attemptId"],"leaseEpoch":c["leaseEpoch"]})));
            if let Ok(v) = control {
                if let Some(revision) = v["cancelRevision"].as_u64() {
                    if self.grant().ok().as_ref() != Some(&g) { return; }
                    if done.load(std::sync::atomic::Ordering::Acquire) { return; }
                    if g["allowedOperations"] != json!(["session.send", "session.cancel"]) {
                        if self.save(&journal, &json!({"command":c,"state":"not_authorized","cancelRevision":revision})).is_ok() {
                            let _ = self.cancel_report(c, revision, "not_authorized");
                        }
                        return;
                    }
                    if self.authorize_command_inner(c, &g, Capability::SessionChat, "session.cancel", false).is_err() {
                        if self.save(&journal, &json!({"command":c,"state":"not_authorized","cancelRevision":revision})).is_ok() {
                            let _ = self.cancel_report(c, revision, "not_authorized");
                        }
                        return;
                    }
                    let Ok(owner) = Url::parse(text(&g,"ownerBase").unwrap_or("")) else { return; };
                    let Ok(url) = endpoint(&owner, &["api","v1","sessions",text(&g,"sessionId").unwrap_or(""),"interrupt-request"]) else { return; };
                    let Ok(token_bytes) = private(Path::new(text(&g,"ownerTokenFile").unwrap_or(""))) else { return; };
                    let Ok(token) = std::str::from_utf8(&token_bytes) else { return; };
                    if token.trim().is_empty() || token.trim().contains(['\r','\n']) { return; }
                    if stop_id.is_none() {
                        #[cfg(unix)]
                        let id = {
                            let mut random=[0u8;16];
                            if File::open("/dev/urandom").and_then(|mut f|f.read_exact(&mut random)).is_err() {return;}
                            hex::encode(random)
                        };
                        #[cfg(windows)]
                        let id = uuid::Uuid::new_v4().simple().to_string();
                        stop_id=Some(format!("interrupt-{id}"));
                    }
                    let Some(stop_id)=stop_id.as_ref() else { return; };
                    if self.save(&journal, &json!({"command":c,"state":"external_start","cancelRevision":revision,"interruptOperationId":stop_id,"executionGrant":cancel_grant_scope(&g)})).is_err() { return; }
                    if self.grant().ok().as_ref() != Some(execution_grant) { return; }
                    if self.authorize_command(c, &g, Capability::SessionChat, "session.cancel").is_err() {
                        if self.save(&journal, &json!({"command":c,"state":"not_authorized","cancelRevision":revision})).is_ok() { let _ = self.cancel_report(c, revision, "not_authorized"); }
                        return;
                    }
                    let mut reply = interrupt_http(&url, token.trim(), op, &stop_id);
                    if reply.is_err() {
                        if self.grant().ok().as_ref()!=Some(execution_grant) || self.validate(c,execution_grant).is_err() { return; }
                        let Ok(receipt_url) = endpoint(&owner, &["api","v1","sessions",text(&g,"sessionId").unwrap_or(""),"interrupt-operations",&stop_id]) else { return; };
                        reply = http("GET",&receipt_url,token.trim(),None,None,30);
                    }
                    if self.grant().ok().as_ref()!=Some(execution_grant) || self.validate(c,execution_grant).is_err() { return; }
                    let (state,turn_id,reason) = match reply {
                        Ok(v) if v["state"] == "unsupported" => ("unsupported",None,v["reason"].as_str().map(str::to_owned)),
                        Ok(v) => {let state=interrupt_receipt_state(v.clone(),text(&g,"sessionId").unwrap_or(""),op,stop_id).unwrap_or("uncertain");(state,v["turnId"].as_str().map(str::to_owned),None)},
                        Err(_) => ("uncertain",None,None),
                    };
                    if self.save(&journal, &json!({"command":c,"state":state,"turnId":turn_id,"reason":reason,"cancelRevision":revision,"interruptOperationId":stop_id,"executionGrant":cancel_grant_scope(&g)})).is_err() { return; }
                    if matches!(state,"unsupported"|"uncertain"|"unknown") && self.grant().ok().as_ref()==Some(execution_grant) && self.validate(c,execution_grant).is_ok() { let _ = self.cancel_report(c, revision, if state=="unknown" {"uncertain"} else {state}); }
                    if state != "pending" { return; }
                }
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
    #[cfg(unix)]
    fn has_unresolved_requests(&self) -> bool {
        fs::read_dir(&self.dir).ok().into_iter().flatten().filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|v| v.to_str()) == Some("json") && !e.file_name().to_string_lossy().starts_with("cancel-"))
            .filter_map(|e| read_json(&e.path()).ok())
            .any(|j| {
                let eligible = j["state"] == "external_start"
                    || (matches!(j["state"].as_str(), Some("uncertain" | "done_uncertain")) && j["reason"] == "outcome_unknown")
                    || matches!(j["state"].as_str(), Some("pending_receipt" | "pending_cancel_receipt"));
                eligible && self.validate_recovery_scope(&j["command"], &j).is_ok()
            })
    }
    #[cfg(windows)]
    fn has_unresolved_requests(&self) -> bool {
        let Ok(records) = self.journal_list() else { return true; };
        records.into_iter()
            .filter(|(id, _)| !id.starts_with("cancel-"))
            .map(|(_, j)| j)
            .any(|j| {
                let eligible = j["state"] == "external_start"
                    || (matches!(j["state"].as_str(), Some("uncertain" | "done_uncertain")) && j["reason"] == "outcome_unknown")
                    || matches!(j["state"].as_str(), Some("pending_receipt" | "pending_cancel_receipt"));
                eligible && self.validate_recovery_scope(&j["command"], &j).is_ok()
            })
    }
    fn step(&self) -> Result<(), &'static str> {
        let status = self.call("GET", &[], None)?;
        if status["nodeId"] != self.node {
            return Err("node identity mismatch");
        }
        for (id, j) in self.journal_list()? {
            if id.starts_with("cancel-") {
                if j["interruptOperationId"].as_str().is_some() && matches!(j["state"].as_str(),Some("external_start"|"pending"|"unknown"|"uncertain"|"dispatched")) { let _=self.recover_cancel(&j); continue; }
                if let (Some(status @ ("unsupported"|"uncertain"|"not_authorized")),Some(revision))=(j["state"].as_str(),j["cancelRevision"].as_u64()) {
                    let _ = self.cancel_report(&j["command"],revision,status);
                }
                continue;
            }
            if matches!(j["state"].as_str(), Some("pending_receipt" | "pending_cancel_receipt")) {
                // Leave unauthorized or legacy records intact; a failed WSS receipt
                // remains pending and will be retried on a later pass.
                if self.validate_recovery_scope(&j["command"], &j).is_ok() {
                    let _ = self.process(j["command"].clone());
                }
            } else if j["state"] == "accepted" && j["command"]["leaseExpiresAt"]
                .as_u64().is_some_and(|expiry| expiry > now()) {
                self.process(j["command"].clone())?;
            }
            if matches!(j["state"].as_str(), Some("external_start" | "uncertain" | "done_uncertain")) {
                // A failed or nonterminal lookup must not block other commands.
                let _ = self.reconcile_request(&j);
            }
        }
        let g = self.grant()?;
        self.call("PUT",&["grants",text(&g,"grantId")?],Some(json!({"channelId":g["channelId"],"sessionRef":g["sessionRef"],"projectRef":g["projectRef"],"allowedOperations":["session.send"],"expiresAt":g["expiresAt"],"revision":g["revision"],"enabled":g["enabled"]})))?;
        // Commands arrive only as WebSocket Dispatch frames. No HTTP claim, even offline.
        Ok(())
    }
}
pub(crate) fn run(_args: Vec<String>) -> ExitCode {
    eprintln!("node-worker: HTTP command polling was removed; use pharos node connect with --grant-file and --journal-dir");
    ExitCode::FAILURE
}

fn receipt_body(command: &Value, kind: &str, result: Value) -> Value {
    json!({"attemptId":command["attemptId"],"leaseEpoch":command["leaseEpoch"],"kind":kind,"result":result})
}

// Preserve the full result when its serialized receipt fits the HTTP body budget.
// The journal stores exactly what will be retried after restart.
fn completed_result(command: &Value, turn: &Value) -> String {
    const SUMMARY_BYTES: usize = 2000;
    const RECEIPT_LIMIT: usize = 16 * 1024;
    let answer = turn["assistantText"].as_array().and_then(|parts| {
        parts.iter().map(Value::as_str).collect::<Option<Vec<_>>>()
    }).map(|parts| parts.join("\n"));
    let Some(answer) = answer.filter(|answer| !answer.is_empty()) else {
        return "[Completed; provider returned no readable result]".into();
    };
    if answer.len() < RECEIPT_LIMIT
        && serde_json::to_vec(&receipt_body(command, "completed", Value::String(answer.clone())))
            .is_ok_and(|bytes| bytes.len() <= RECEIPT_LIMIT)
    {
        return answer;
    }
    let mut end = answer.len().min(SUMMARY_BYTES);
    while !answer.is_char_boundary(end) {
        end -= 1;
    }
    format!("[Completed; result truncated from {} bytes]\n{}", answer.len(), &answer[..end])
}

#[cfg(all(test, unix))]
mod cancellation_tests {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicBool;

    // Command peers speak the same typed frames as the WebSocket reader; owner REST stays separate.
    struct CommandPeer {
        attachment: Option<stream::Attachment>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Drop for CommandPeer {
        fn drop(&mut self) {
            self.attachment.take();
            self.thread.take().unwrap().join().unwrap();
        }
    }
    fn command_peer(
        worker: &mut Worker,
        mut handle: impl FnMut(&str, pharos_protocol::node_stream::CommandAction, Value) -> Option<Value> + Send + 'static,
    ) -> CommandPeer {
        use pharos_protocol::node_stream::{CommandAction, NodeStreamClientFrame};
        let link = std::sync::Arc::new(stream::Link::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let attachment = link.attach(tx);
        worker.stream = Some(link.clone());
        let peer = thread::spawn(move || {
            while let Ok(frame) = rx.recv() {
                let (id, op, action, body) = match frame {
                    NodeStreamClientFrame::CommandRequest {request_id, operation_id, action, body} => (request_id, operation_id, action, body),
                    NodeStreamClientFrame::OperationReceipt {operation_id, result:Some(v), ..} => (v["requestId"].as_str().unwrap().to_owned(), operation_id, CommandAction::Receipt, v["commandReceipt"].clone()),
                    _ => panic!("unexpected command frame"),
                };
                link.result(&id, handle(&op, action, body));
            }
        });
        CommandPeer {attachment:Some(attachment), thread:Some(peer)}
    }

    #[test]
    fn reconciliation_queries_exact_request_and_fences_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        for (name, value) in [("device", device.to_string()), ("grant", grant.to_string()), ("token", "owner".into())] {
            let path=tmp.path().join(name); fs::write(&path,value).unwrap(); fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let dir=tmp.path().join("journal"); fs::create_dir(&dir).unwrap(); fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        let mut w=Worker::open_with_options(&tmp.path().join("device"), &tmp.path().join("grant"), &dir, None, None).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":1,"objective":"hello"});
        let legacy=json!({"command":c,"state":"done_uncertain"});
        assert!(w.reconcile_request(&legacy).is_err());
        let mut changed=cancel_grant_scope(&grant); changed["sessionId"]=json!("other");
        assert!(w.reconcile_request(&json!({"command":c,"state":"done_uncertain","executionGrant":changed})).is_err());
        let server=thread::spawn(move || {
            for response in [json!({"sessionId":"wrong","requestId":"op","state":"terminal","turn":{"sessionId":"session","turnId":"t","status":"completed"}}),
                json!({"sessionId":"session","requestId":"wrong","state":"terminal","turn":{"sessionId":"session","turnId":"t","status":"completed"}}),
                json!({"sessionId":"session","requestId":"op","state":"running"}),
                json!({"sessionId":"session","requestId":"op","state":"terminal","turn":{"sessionId":"session","turnId":"t","status":"completed","assistantText":["result"]}})] {
                let (mut stream,_)=listener.accept().unwrap(); let mut buf=[0;4096]; let n=stream.read(&mut buf).unwrap();
                assert!(String::from_utf8_lossy(&buf[..n]).starts_with("GET /api/v1/sessions/session/requests/op "));
                let body=response.to_string(); write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let peer=command_peer(&mut w, |op, action, body| {
            assert_eq!(op,"op"); assert!(matches!(action, pharos_protocol::node_stream::CommandAction::Receipt));
            assert_eq!(body["kind"],"completed"); assert_eq!(body["result"],"result"); Some(json!({"ok":true}))
        });
        let j=json!({"command":c,"state":"done_uncertain","reason":"outcome_unknown","executionGrant":cancel_grant_scope(&grant)});
        w.save("op", &j).unwrap();
        w.reconcile_request(&j).unwrap(); assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"done_uncertain");
        w.reconcile_request(&j).unwrap(); assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"done_uncertain");
        w.reconcile_request(&j).unwrap(); assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"done_uncertain");
        w.reconcile_request(&j).unwrap(); assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"done");
        server.join().unwrap(); drop(peer);
    }

    #[test]
    fn pending_recovery_rechecks_grant_policy_and_ignores_cancel_journal() {
        let tmp=tempfile::tempdir().unwrap(); let base="http://127.0.0.1:12345/";
        let device=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        for (name,value) in [("device",device.to_string()),("grant",grant.to_string()),("token","owner".into())] { let p=tmp.path().join(name); fs::write(&p,value).unwrap(); fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap(); }
        let dir=tmp.path().join("journal"); fs::create_dir(&dir).unwrap(); fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        let policy=tmp.path().join("policy"); CapabilityPolicy::new(&[],[Capability::SessionChat]).unwrap().save_to_file(&policy).unwrap();
        let mut w=Worker::open_with_options(&tmp.path().join("device"),&tmp.path().join("grant"),&dir,Some(&policy),None).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":1,"objective":"hello"});
        let peer=command_peer(&mut w, |_,_,_| panic!("recovery must not send receipt"));
        for state in ["pending_receipt","pending_cancel_receipt"] {
            let pending=json!({"command":c,"state":state,"kind":"completed","result":"ok","cancelRevision":1,"executionGrant":cancel_grant_scope(&grant)});
            w.save("op",&pending).unwrap();
            CapabilityPolicy::new(&[],[Capability::FsBrowse]).unwrap().save_to_file(&policy).unwrap();
            assert!(w.process(c.clone()).is_err());
            CapabilityPolicy::new(&[],[Capability::SessionChat]).unwrap().save_to_file(&policy).unwrap();
            let mut changed=grant.clone(); changed["projectPath"]=json!("/changed");
            fs::write(tmp.path().join("grant"),changed.to_string()).unwrap();
            assert!(w.process(c.clone()).is_err());
            fs::write(tmp.path().join("grant"),grant.to_string()).unwrap();
            let mut legacy=pending.clone(); legacy["executionGrant"].as_object_mut().unwrap().remove("projectPath");
            w.save("op",&legacy).unwrap(); assert!(w.process(c.clone()).is_err());
        }
        w.save("op",&json!({"command":c,"state":"done"})).unwrap();
        w.save("cancel-op",&json!({"command":c,"state":"external_start","executionGrant":cancel_grant_scope(&grant)})).unwrap();
        assert!(!w.has_unresolved_requests());
        w.save("op",&json!({"command":c,"state":"done_uncertain","reason":"needs_human","executionGrant":cancel_grant_scope(&grant)})).unwrap();
        assert!(!w.has_unresolved_requests());
        assert!(w.reconcile_request(&read_json(&dir.join("op.json")).unwrap()).is_err());
        drop(peer);
        let peer=command_peer(&mut w, |_,_,body| { assert_eq!(body["kind"],"uncertain"); assert_eq!(body["result"],"needs_human"); Some(json!({"ok":true})) });
        assert!(w.uncertain(&c,"needs_human").is_err());
        assert_eq!(read_json(&dir.join("op.json")).unwrap()["reason"],"needs_human");
        assert!(!w.has_unresolved_requests());
        drop(peer);
    }

    #[test]
    fn policy_reload_and_crash_temp_preserve_canonical_fence() {
        let tmp = tempfile::tempdir().unwrap();
        let base = "http://127.0.0.1:12345/";
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        for (name, value) in [("device", device.to_string()), ("grant", grant.to_string()), ("token", "owner".into())] {
            let path=tmp.path().join(name); fs::write(&path,value).unwrap(); fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let dir=tmp.path().join("journal"); fs::create_dir(&dir).unwrap(); fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        let policy=tmp.path().join("policy");
        CapabilityPolicy::new(&[], [Capability::SessionChat]).unwrap().save_to_file(&policy).unwrap();
        let w=Worker::open_with_options(&tmp.path().join("device"), &tmp.path().join("grant"), &dir, Some(&policy), None).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":now()+3600,"objective":"hello"});
        assert!(w.authorize_command(&c,&grant,Capability::SessionChat,"session.send").is_ok());
        CapabilityPolicy::new(&[], [Capability::FsBrowse]).unwrap().save_to_file(&policy).unwrap();
        assert!(w.authorize_command(&c,&grant,Capability::SessionChat,"session.send").is_err());
        assert!(w.authorize_command(&c,&grant,Capability::SessionChat,"session.cancel").is_err());
        w.save("op", &json!({"command":c,"state":"external_start"})).unwrap();
        drop(w);
        let residue=dir.join(".op.tmp"); fs::write(&residue,b"partial").unwrap(); fs::set_permissions(&residue,fs::Permissions::from_mode(0o600)).unwrap();
        let w=Worker::open_with_options(&tmp.path().join("device"), &tmp.path().join("grant"), &dir, Some(&policy), None).unwrap();
        assert!(!residue.exists());
        assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"external_start");
        assert!(w.process(c).is_err());
        assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"external_start");
        w.save("op", &json!({"state":"uncertain"})).unwrap();
    }

    #[test]
    fn completed_results_are_bounded_and_explain_missing_or_truncated_output() {
        let command = json!({"attemptId":"op","leaseEpoch":1});
        assert_eq!(completed_result(&command, &json!({"assistantText":["ok"]})), "ok");
        let medium = "ordinary output ".repeat(600);
        assert_eq!(completed_result(&command, &json!({"assistantText":[medium]})), medium);
        assert!(completed_result(&command, &json!({"assistantText":[]})).contains("no readable result"));
        assert!(completed_result(&command, &json!({"assistantText":[5]})).contains("no readable result"));
        let result = completed_result(&command, &json!({"assistantText":["界".repeat(6000)]}));
        assert!(result.contains("result truncated from 18000 bytes"));
        assert!(result.len() < 2100);
        let escaped = completed_result(&command, &json!({"assistantText":["\u{0001}".repeat(4000)]}));
        assert!(escaped.contains("result truncated"));
        assert!(serde_json::to_vec(&receipt_body(&command, "completed", Value::String(escaped))).unwrap().len() <= 16 * 1024);
    }

    #[test]
    fn completed_receipt_is_retried_after_lost_response_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let private_write = |path: &Path, bytes: &[u8]| { fs::write(path, bytes).unwrap(); fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap(); };
        private_write(&dir.path().join("device"), device.to_string().as_bytes());
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":dir.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        private_write(&dir.path().join("grant"), grant.to_string().as_bytes());
        fs::create_dir(dir.path().join("journal")).unwrap();
        fs::set_permissions(dir.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();
        let command = json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":1,"objective":"hello"});
        let result = completed_result(&command, &json!({"assistantText":["large output ".repeat(2000)]}));
        let mut worker = Worker::open(&dir.path().join("device"), &dir.path().join("grant"), &dir.path().join("journal")).unwrap();
        let expected = result.clone();
        let peer = command_peer(&mut worker, move |_, _, body| {
            assert_eq!(body["kind"], "completed"); assert_eq!(body["result"], expected); None
        });
        worker.save("op", &json!({"command":command,"state":"pending_receipt","kind":"completed","result":result,"executionGrant":cancel_grant_scope(&grant)})).unwrap();
        assert!(worker.process(command.clone()).is_err()); drop(peer); drop(worker);
        let mut reopened = Worker::open(&dir.path().join("device"), &dir.path().join("grant"), &dir.path().join("journal")).unwrap();
        let peer = command_peer(&mut reopened, |_, _, body| {assert_eq!(body["kind"], "completed"); Some(json!({"ok":true}))});
        reopened.process(command).unwrap();
        assert_eq!(read_json(&dir.path().join("journal/op.json")).unwrap()["state"], "done");
        // No command HTTP request was made, including the lost-ack recovery.
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        drop(peer);
    }

    #[test]
    fn step_isolates_legacy_and_retries_receipt_on_same_connection() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let tmp=tempfile::tempdir().unwrap();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());
        let device=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        for (name,value) in [("device",device.to_string()),("grant",grant.to_string()),("token","owner".into())] { let p=tmp.path().join(name); fs::write(&p,value).unwrap(); fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap(); }
        let dir=tmp.path().join("journal"); fs::create_dir(&dir).unwrap(); fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        let mut w=Worker::open(&tmp.path().join("device"),&tmp.path().join("grant"),&dir).unwrap();
        let command=|op| json!({"operationId":op,"attemptId":op,"nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":1,"objective":"hello"});
        let c=command("op"); let legacy=command("legacy");
        w.save("legacy",&json!({"command":legacy,"state":"pending_receipt","kind":"completed","result":"old"})).unwrap();
        w.save("op",&json!({"command":c,"state":"pending_receipt","kind":"completed","result":"ok","executionGrant":cancel_grant_scope(&grant)})).unwrap();
        let server=thread::spawn(move || { for _ in 0..4 {
            let (mut stream,_)=listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut data=Vec::new(); let mut buf=[0;4096];
            let header_end=loop { let n=stream.read(&mut buf).unwrap(); assert!(n>0); data.extend_from_slice(&buf[..n]); if let Some(i)=data.windows(4).position(|w| w==b"\r\n\r\n") { break i+4; } };
            let headers=String::from_utf8_lossy(&data[..header_end]);
            let length=headers.lines().find_map(|line| line.split_once(':').and_then(|(name,value)| name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap()))).unwrap_or(0);
            let is_get=headers.starts_with("GET /api/v1/tenants/tenant/nodes/me ");
            if !is_get { assert!(headers.starts_with("PUT /api/v1/tenants/tenant/nodes/me/grants/grant ")); }
            while data.len() < header_end+length { let n=stream.read(&mut buf).unwrap(); assert!(n>0); data.extend_from_slice(&buf[..n]); }
            let body=if is_get {"{\"nodeId\":\"node\"}"} else {"{}"};
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }});
        let attempts=Arc::new(AtomicUsize::new(0)); let count=attempts.clone();
        let peer=command_peer(&mut w,move |op,_,body| { assert_eq!(op,"op"); assert_eq!(body["kind"],"completed"); if count.fetch_add(1,Ordering::SeqCst)==0 {None} else {Some(json!({"ok":true}))} });
        assert!(w.has_unresolved_requests()); w.step().unwrap();
        assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"pending_receipt");
        assert!(w.has_unresolved_requests()); w.step().unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst),2);
        assert_eq!(read_json(&dir.join("op.json")).unwrap()["state"],"done");
        assert_eq!(read_json(&dir.join("legacy.json")).unwrap()["state"],"pending_receipt");
        assert!(!w.has_unresolved_requests()); server.join().unwrap(); drop(peer);
    }

    #[test]
    fn lost_interrupt_ack_then_restart_uses_only_exact_get() {
        use std::sync::{Arc,Mutex,atomic::{AtomicUsize,Ordering}};
        let dir=tempfile::tempdir().unwrap();let listener=TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());let expiry=now()+3600;
        let device=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":dir.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let private_write=|p:&Path,v:&[u8]| {fs::write(p,v).unwrap();fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap();};
        private_write(&dir.path().join("device"),device.to_string().as_bytes());private_write(&dir.path().join("grant"),grant.to_string().as_bytes());private_write(&dir.path().join("token"),b"owner-token");
        fs::create_dir(dir.path().join("journal")).unwrap();fs::set_permissions(dir.path().join("journal"),fs::Permissions::from_mode(0o700)).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        let stop=Arc::new(AtomicBool::new(false));let posts=Arc::new(AtomicUsize::new(0));let gets=Arc::new(AtomicUsize::new(0));let stop_id=Arc::new(Mutex::new(String::new()));
        let (ss,sp,sg,si)=(stop.clone(),posts.clone(),gets.clone(),stop_id.clone());
        let server=thread::spawn(move || {
            while !ss.load(Ordering::Acquire) {
                let (mut stream,_)=match listener.accept(){Ok(x)=>x,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{thread::sleep(Duration::from_millis(2));continue},Err(_)=>break};
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();let mut raw=Vec::new();let mut buf=[0u8;4096];
                let (end,len)=loop {let Ok(n)=stream.read(&mut buf) else {break (0,0)};if n==0 {break (0,0)} raw.extend_from_slice(&buf[..n]);if let Some(i)=raw.windows(4).position(|v|v==b"\r\n\r\n") {let h=String::from_utf8_lossy(&raw[..i]);let n=h.lines().find_map(|l|l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|n|n.parse::<usize>().ok())).unwrap_or(0);break(i+4,n)}};
                if end==0 {continue} while raw.len()<end+len {let Ok(n)=stream.read(&mut buf) else {break};if n==0 {break} raw.extend_from_slice(&buf[..n]);}
                let line=String::from_utf8_lossy(&raw[..end]).lines().next().unwrap().to_owned();let body:Value=serde_json::from_slice(&raw[end..]).unwrap_or(Value::Null);
                if line.contains("/interrupt-request ") {sp.fetch_add(1,Ordering::SeqCst);assert_eq!(body["requestId"],"op");*si.lock().unwrap()=body["interruptOperationId"].as_str().unwrap().to_owned();continue}
                let response=if line.contains("/interrupt-operations/") {sg.fetch_add(1,Ordering::SeqCst);let id=si.lock().unwrap().clone();assert!(line.contains(&id));json!({"sessionId":"session","requestId":"op","operationId":id,"turnId":"t","state":"unknown","terminalStatus":null})}
                else if line.contains("/cancel-control ") {json!({"cancelRevision":4})} else if line.contains("/cancel-report ") {assert_eq!(body["status"],"uncertain");json!({"ok":true})}
                else if line.starts_with("GET /api/v1/tenants/tenant/nodes/me ") {json!({"nodeId":"node"})} else if line.contains("/grants/grant ") {json!({"ok":true})} else if line.contains("/commands/claim ") {json!({"command":null})} else {panic!("unexpected path")};
                let body=response.to_string();write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let mut worker=Worker::open(&dir.path().join("device"),&dir.path().join("grant"),&dir.path().join("journal")).unwrap();let peer=command_peer(&mut worker,|_, action, _| Some(match action { pharos_protocol::node_stream::CommandAction::CancelControl=>json!({"cancelRevision":4}), _=>json!({"ok":true}) }));worker.stream.as_ref().unwrap().cancel("op");worker.monitor_cancel(&c,&grant,&AtomicBool::new(false));drop(peer);drop(worker);
        let mut reopened=Worker::open(&dir.path().join("device"),&dir.path().join("grant"),&dir.path().join("journal")).unwrap();let _peer=command_peer(&mut reopened,|_,_,_|Some(json!({"ok":true})));reopened.step().unwrap();
        assert_eq!(posts.load(Ordering::SeqCst),1);assert_eq!(gets.load(Ordering::SeqCst),2);
        assert_eq!(read_json(&dir.path().join("journal/cancel-op.json")).unwrap()["state"],"unknown");
        stop.store(true,Ordering::Release);server.join().unwrap();
    }

    #[test]
    fn restart_reconciles_exact_saved_stop_by_get_without_post() {
        let dir=tempfile::tempdir().unwrap();let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());let expiry=now()+3600;
        let device=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":dir.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let private_write=|p:&Path,v:&[u8]| {fs::write(p,v).unwrap();fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap();};
        private_write(&dir.path().join("device"),device.to_string().as_bytes());private_write(&dir.path().join("grant"),grant.to_string().as_bytes());private_write(&dir.path().join("token"),b"owner-token");
        fs::create_dir(dir.path().join("journal")).unwrap();fs::set_permissions(dir.path().join("journal"),fs::Permissions::from_mode(0o700)).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        let saved=json!({"command":c,"state":"external_start","cancelRevision":4,"interruptOperationId":"separate-stop","executionGrant":cancel_grant_scope(&grant)});
        let server=thread::spawn(move || {let (mut stream,_)=listener.accept().unwrap();let mut buf=[0u8;4096];let n=stream.read(&mut buf).unwrap();let request=String::from_utf8_lossy(&buf[..n]);assert!(request.starts_with("GET /api/v1/sessions/session/interrupt-operations/separate-stop "));let body=json!({"sessionId":"session","operationId":"separate-stop","requestId":"op","turnId":"t","state":"terminal","terminalStatus":"completed"}).to_string();write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();});
        let worker=Worker::open(&dir.path().join("device"),&dir.path().join("grant"),&dir.path().join("journal")).unwrap();
        worker.save("cancel-op",&saved).unwrap();drop(worker);
        let reopened=Worker::open(&dir.path().join("device"),&dir.path().join("grant"),&dir.path().join("journal")).unwrap();
        reopened.recover_cancel(&read_json(&dir.path().join("journal/cancel-op.json")).unwrap()).unwrap();
        assert_eq!(read_json(&dir.path().join("journal/cancel-op.json")).unwrap()["state"],"terminal_completed");server.join().unwrap();
    }

    #[test]
    fn interrupt_receipts_require_exact_scope_and_distinct_terminal_states() {
        let receipt=|state:&str,terminal:Value| json!({"sessionId":"s","operationId":"o","requestId":"r","turnId": if state=="pending" {Value::Null} else {json!("t")},"state":state,"terminalStatus":terminal});
        for (state,terminal,expected) in [("pending",Value::Null,"pending"),("unknown",Value::Null,"unknown"),("dispatched",Value::Null,"dispatched"),("terminal",json!("cancelled"),"terminal_cancelled"),("terminal",json!("completed"),"terminal_completed"),("terminal",json!("failed"),"terminal_failed")] {
            let v=receipt(state,terminal);assert_eq!(interrupt_receipt_state(v.clone(),"s","r","o").unwrap(),expected);
            assert!(interrupt_receipt_state(v.clone(),"other","r","o").is_err());assert!(interrupt_receipt_state(v.clone(),"s","other","o").is_err());assert!(interrupt_receipt_state(v,"s","r","other").is_err());
        }
        assert!(interrupt_receipt_state(receipt("terminal",Value::Null),"s","r","o").is_err());
        let full_length="x".repeat(128);
        assert!(safe_id(&full_length));
        assert!(format!("cancel-{full_length}").strip_prefix("cancel-").is_some_and(safe_id));
    }

    #[test]
    fn missing_cancel_grant_reports_and_replays_without_provider_interrupt() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let tmp=tempfile::tempdir().unwrap();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());
        let expiry=now()+3600;
        let device=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant=json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private=|p:&Path,b:&[u8]| { fs::write(p,b).unwrap(); fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap(); };
        write_private(&tmp.path().join("device"),device.to_string().as_bytes());
        write_private(&tmp.path().join("grant"),grant.to_string().as_bytes());
        write_private(&tmp.path().join("token"),b"owner-token");
        fs::create_dir(tmp.path().join("journal")).unwrap();
        fs::set_permissions(tmp.path().join("journal"),fs::Permissions::from_mode(0o700)).unwrap();
        let c=json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        let stop=Arc::new(AtomicBool::new(false));
        let reports=Arc::new(AtomicUsize::new(0));
        let interrupts=Arc::new(AtomicUsize::new(0));
        let (server_stop,server_reports,server_interrupts)=(stop.clone(),reports.clone(),interrupts.clone());
        let server=thread::spawn(move || {
            while !server_stop.load(Ordering::Acquire) {
                let (mut stream,_) = match listener.accept() {
                    Ok(v)=>v,
                    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock => { thread::sleep(Duration::from_millis(2)); continue; },
                    Err(e)=>panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                let mut raw=Vec::new(); let mut buf=[0u8;4096];
                let (end,len)=loop {
                    let n=stream.read(&mut buf).unwrap(); if n==0 { break (0,0); } raw.extend_from_slice(&buf[..n]);
                    if let Some(pos)=raw.windows(4).position(|w|w==b"\r\n\r\n") {
                        let head=String::from_utf8_lossy(&raw[..pos]);
                        let len=head.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v|v.parse::<usize>().ok())).unwrap_or(0);
                        break (pos+4,len);
                    }
                };
                if end==0 { continue; }
                while raw.len()<end+len { let n=stream.read(&mut buf).unwrap(); if n==0 { break; } raw.extend_from_slice(&buf[..n]); }
                let head=String::from_utf8_lossy(&raw[..end]); let first=head.lines().next().unwrap();
                let body:Value=serde_json::from_slice(&raw[end..end+len]).unwrap_or(Value::Null);
                let response=if first.contains("/cancel-control ") { json!({"cancelRevision":4}) }
                else if first.contains("/cancel-report ") { assert_eq!(body["status"],"not_authorized"); assert_eq!(body["cancelRevision"],4); server_reports.fetch_add(1,Ordering::SeqCst); json!({"ok":true}) }
                else if first.contains("/interrupt-request ") { server_interrupts.fetch_add(1,Ordering::SeqCst); json!({"state":"dispatched"}) }
                else if first.starts_with("GET /api/v1/tenants/tenant/nodes/me ") { json!({"nodeId":"node"}) }
                else if first.contains("/grants/grant ") { json!({"ok":true}) }
                else if first.contains("/commands/claim ") { json!({"command":null}) }
                else { panic!("unexpected request: {first}") };
                let body=response.to_string();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let mut worker=Worker::open(&tmp.path().join("device"),&tmp.path().join("grant"),&tmp.path().join("journal")).unwrap();
        let counts=reports.clone();
        let peer=command_peer(&mut worker,move |_,action,body| {Some(match action { pharos_protocol::node_stream::CommandAction::CancelControl=>json!({"cancelRevision":4}), pharos_protocol::node_stream::CommandAction::CancelReport=>{assert_eq!(body["status"],"not_authorized");counts.fetch_add(1,Ordering::SeqCst);json!({"ok":true})}, _=>panic!("unexpected receipt") })});
        worker.stream.as_ref().unwrap().cancel("op");
        worker.monitor_cancel(&c,&grant,&AtomicBool::new(false));
        assert_eq!(read_json(&tmp.path().join("journal/cancel-op.json")).unwrap()["state"],"not_authorized");
        drop(peer);drop(worker);
        let mut reopened=Worker::open(&tmp.path().join("device"),&tmp.path().join("grant"),&tmp.path().join("journal")).unwrap();
        let counts=reports.clone();
        let _peer=command_peer(&mut reopened,move |_,_,body| {assert_eq!(body["status"],"not_authorized");counts.fetch_add(1,Ordering::SeqCst);Some(json!({"ok":true}))});
        reopened.step().unwrap();
        stop.store(true,Ordering::Release); server.join().unwrap();
        assert_eq!(reports.load(Ordering::SeqCst),2);
        assert_eq!(interrupts.load(Ordering::SeqCst),0);
    }

    #[test]
    fn explicit_provider_unsupported_is_not_reported_as_transport_uncertainty() {
        // Deterministic classification (no socket race).
        let body:Value=serde_json::from_str(r#"{"error":{"code":"unsupportedOperation","field":"interrupt","message":"no cancellation was sent"}}"#).unwrap();
        let classified = classify_interrupt_http_error(502,&body).unwrap();
        assert_eq!(classified["state"],"unsupported");
        assert_eq!(classified["reason"],"no cancellation was sent");
        assert!(classify_interrupt_http_error(502,&json!({"error":{"code":"other"}})).is_err());
        assert!(classify_interrupt_http_error(500,&body).is_err());

        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let url=Url::parse(&format!("http://{}/interrupt",listener.local_addr().unwrap())).unwrap();
        let server=thread::spawn(move || {
            let (mut stream,_)=listener.accept().unwrap();
            // Let the client finish writing the POST before we answer+close.
            thread::sleep(Duration::from_millis(50));
            let mut buf=[0u8;4096];
            let _=stream.set_read_timeout(Some(Duration::from_millis(50)));
            let _=stream.read(&mut buf);
            let body=r#"{"error":{"code":"unsupportedOperation","field":"interrupt"}}"#;
            write!(stream,"HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let result=interrupt_http(&url,"token","request","interrupt-request").unwrap();
        assert_eq!(result["state"],"unsupported"); server.join().unwrap();
    }

    #[test]
    fn replacement_grant_during_control_never_interrupts_new_session() {
        let tmp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let expiry = now() + 3600;
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"test-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"original","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private = |path: &Path, value: &[u8]| { fs::write(path, value).unwrap(); fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap(); };
        write_private(&tmp.path().join("device"), device.to_string().as_bytes());
        write_private(&tmp.path().join("grant"), grant.to_string().as_bytes());
        write_private(&tmp.path().join("token"), b"owner-token");
        fs::create_dir(tmp.path().join("journal")).unwrap();
        fs::set_permissions(tmp.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();
        let mut worker = Worker::open(&tmp.path().join("device"), &tmp.path().join("grant"), &tmp.path().join("journal")).unwrap();
        let c = json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        let grant_path = tmp.path().join("grant");
        let mut replacement = grant.clone();
        replacement["sessionId"] = json!("new-session");
        let peer=command_peer(&mut worker,move |_, action, _| {
            assert_eq!(action,pharos_protocol::node_stream::CommandAction::CancelControl);
            fs::write(&grant_path,replacement.to_string()).unwrap();
            Some(json!({"cancelRevision":4}))
        });
        worker.stream.as_ref().unwrap().cancel("op");
        worker.monitor_cancel(&c, &grant, &AtomicBool::new(false));
        drop(peer);
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
        assert!(!tmp.path().join("journal/cancel-op.json").exists());
    }

    #[test]
    fn standalone_http_worker_is_disabled_before_opening_files_or_network() { assert_ne!(run(vec!["--once".into()]), ExitCode::SUCCESS); }
    #[test]
    fn commands_never_use_http_without_a_stream_or_after_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let private = |name: &str, value: Value| {
            let p = dir.path().join(name);
            fs::write(&p, value.to_string()).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        private("device", json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"test-token"}));
        private("grant", json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":dir.path().join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true}));
        fs::create_dir(dir.path().join("journal")).unwrap();
        fs::set_permissions(dir.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();
        let mut worker = Worker::open(&dir.path().join("device"), &dir.path().join("grant"), &dir.path().join("journal")).unwrap();
        let reject = |worker: &Worker| {
            for tail in [vec!["commands", "claim"], vec!["commands", "op", "receipt"], vec!["commands", "op", "cancel-control"], vec!["commands", "op", "cancel-report"]] {
                assert!(worker.call("POST", &tail, Some(json!({}))).is_err());
            }
            assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        };
        reject(&worker);
        let peer = command_peer(&mut worker, |_, _, _| Some(json!({"ok":true})));
        assert!(worker.call("POST", &["commands", "claim"], Some(json!({}))).is_err());
        assert_eq!(worker.call("POST", &["commands", "op", "receipt"], Some(json!({}))).unwrap()["ok"], true);
        drop(peer);
        reject(&worker);
    }
    #[test]
    fn stream_cancel_stops_inflight_send_and_emits_one_terminal_receipt() { running_cancel(true); }
    fn running_cancel(stream_mode: bool) {
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        let tmp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let expiry = now() + 3600;
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private = |p: &Path, b: &[u8]| { fs::write(p,b).unwrap(); fs::set_permissions(p,fs::Permissions::from_mode(0o600)).unwrap(); };
        write_private(&tmp.path().join("device"), device.to_string().as_bytes());
        write_private(&tmp.path().join("grant"), grant.to_string().as_bytes());
        write_private(&tmp.path().join("token"), b"owner-token");
        fs::create_dir(tmp.path().join("journal")).unwrap();
        fs::set_permissions(tmp.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();
        let mut worker = Worker::open(&tmp.path().join("device"), &tmp.path().join("grant"), &tmp.path().join("journal")).unwrap();
        let command = json!({"operationId":"op","attemptId":"op","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        let stopped = Arc::new(AtomicBool::new(false));
        let interrupted = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let receipts = Arc::new(AtomicUsize::new(0));
        let link=std::sync::Arc::new(stream::Link::default());
        let mut attachment=None;
        let mut receipt_peer=None;
        if stream_mode {
            let (tx,rx)=std::sync::mpsc::channel();attachment=Some(link.attach(tx));worker.stream=Some(link.clone());
            let peer=link.clone();let counted=receipts.clone();
            receipt_peer=Some(thread::spawn(move || {
                use pharos_protocol::node_stream::{NodeStreamClientFrame,CommandAction};
                while let Ok(frame)=rx.recv() {
                    let (request_id,operation_id,action,body)=match frame {
                        NodeStreamClientFrame::CommandRequest {request_id,operation_id,action,body} => (request_id,operation_id,action,body),
                        NodeStreamClientFrame::OperationReceipt {operation_id,result:Some(value),..} => (value["requestId"].as_str().unwrap().to_owned(),operation_id,CommandAction::Receipt,value["commandReceipt"].clone()),
                        _ => panic!("unexpected stream frame"),
                    };
                    assert_eq!(operation_id,"op");
                    let reply=match action {
                        CommandAction::Receipt if body["kind"]=="started" => json!({"leaseExpiresAt":expiry}),
                        CommandAction::Receipt => { assert_eq!(body["kind"],"cancelled");assert_eq!(body["cancelRevision"],4);counted.fetch_add(1,Ordering::SeqCst);json!({"ok":true}) },
                        CommandAction::CancelControl => json!({"cancelRevision":4}),
                        _ => panic!("unexpected cancellation report"),
                    };
                    peer.result(&request_id,Some(reply));
                }
            }));
        }
        let server_link=link.clone();
        let (server_stop, server_interrupted, server_calls, server_receipts) = (stopped.clone(), interrupted.clone(), calls.clone(), receipts.clone());
        let journal_dir = tmp.path().join("journal");
        let server = thread::spawn(move || {
            let mut handlers = Vec::new();
            while !server_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream,_)) => {
                        // Accept is nonblocking; force the accepted stream back to
                        // blocking so request reads do not spuriously WouldBlock.
                        stream.set_nonblocking(false).unwrap();
                        let (interrupted,calls,receipts) = (server_interrupted.clone(),server_calls.clone(),server_receipts.clone());
                        let journal_dir=journal_dir.clone();
                        let server_link=server_link.clone();
                        handlers.push(thread::spawn(move || {
                            let mut raw = Vec::new(); let mut buf = [0u8;4096];
                            let (end,len) = loop {
                                let n = stream.read(&mut buf).unwrap(); if n == 0 { return; } raw.extend_from_slice(&buf[..n]);
                                if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                                    let head = String::from_utf8_lossy(&raw[..pos]);
                                    let len = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0);
                                    break (pos+4,len);
                                }
                            };
                            while raw.len() < end+len { let n=stream.read(&mut buf).unwrap(); if n==0 { return; } raw.extend_from_slice(&buf[..n]); }
                            let head=String::from_utf8_lossy(&raw[..end]); let first=head.lines().next().unwrap();
                            let body: Value=serde_json::from_slice(&raw[end..end+len]).unwrap_or(Value::Null);
                            let response = if first.contains("/cancel-control ") { json!({"cancelRevision":4}) }
                            else if first.contains("/interrupt-request ") { assert_eq!(body["requestId"],"op"); let operation=body["interruptOperationId"].as_str().unwrap(); calls.fetch_add(1,Ordering::SeqCst); interrupted.store(true,Ordering::Release); json!({"sessionId":"session","operationId":operation,"requestId":"op","state":"dispatched","turnId":"turn_1","terminalStatus":null}) }
                            else if first.contains("/messages ") { if stream_mode { server_link.cancel("op");server_link.cancel("op"); } let deadline=std::time::Instant::now()+Duration::from_secs(5); while !interrupted.load(Ordering::Acquire) && std::time::Instant::now()<deadline { thread::sleep(Duration::from_millis(10)); } assert!(interrupted.load(Ordering::Acquire)); while std::time::Instant::now()<deadline && !read_json(&journal_dir.join("cancel-op.json")).is_ok_and(|v|v["state"]=="dispatched") { thread::sleep(Duration::from_millis(10)); } assert!(read_json(&journal_dir.join("cancel-op.json")).is_ok_and(|v|v["state"]=="dispatched")); json!({"sessionId":"session","turnId":"turn_1","status":"cancelled","assistantText":[]}) }
                            else if first.contains("/receipt ") { if body["kind"]=="started" { json!({"leaseExpiresAt":expiry}) } else { assert_eq!(body["kind"],"cancelled"); assert_eq!(body["cancelRevision"],4); receipts.fetch_add(1,Ordering::SeqCst); json!({"ok":true}) } }
                            else { panic!("unexpected path {first}") };
                            let body=response.to_string(); write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                        }));
                    }
                    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                    Err(e) => panic!("{e}"),
                }
            }
            for h in handlers { h.join().unwrap(); }
        });
        worker.start(command).unwrap();
        drop(attachment);if let Some(peer)=receipt_peer { peer.join().unwrap(); }
        stopped.store(true,Ordering::Release);
        server.join().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst),1);
        assert_eq!(receipts.load(Ordering::SeqCst),1);
        assert_eq!(read_json(&tmp.path().join("journal/op.json")).unwrap()["state"],"done");
    }

    #[test]
    fn policy_file_disabling_session_chat_blocks_owner_and_writes_denied_audit() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let tmp = tempfile::tempdir().unwrap();
        let owner_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        owner_listener.set_nonblocking(true).unwrap();
        let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
        let server_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        server_listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", server_listener.local_addr().unwrap());
        let expiry = now() + 3600;
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque-sess","sessionId":"session","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private = |p: &Path, b: &[u8]| {
            fs::write(p, b).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write_private(&tmp.path().join("device"), device.to_string().as_bytes());
        write_private(&tmp.path().join("grant"), grant.to_string().as_bytes());
        write_private(&tmp.path().join("token"), b"owner-token");
        fs::create_dir(tmp.path().join("journal")).unwrap();
        fs::set_permissions(tmp.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();

        let policy_path = tmp.path().join("policy.json");
        let policy = CapabilityPolicy::new(&[], [Capability::FsBrowse]).unwrap();
        policy.save_to_file(&policy_path).unwrap();

        let command = json!({"operationId":"op1","attemptId":"op1","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque-sess","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});

        let stopped = Arc::new(AtomicBool::new(false));
        let owner_hits = Arc::new(AtomicUsize::new(0));
        let receipt_hits = Arc::new(AtomicUsize::new(0));
        let (s_stop, o_hits) = (stopped.clone(), owner_hits.clone());
        let owner_srv = thread::spawn(move || {
            while !s_stop.load(Ordering::Acquire) {
                match owner_listener.accept() {
                    Ok(_) => {
                        o_hits.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let (s_stop2, r_hits, cmd_clone) = (stopped.clone(), receipt_hits.clone(), command.clone());
        let server_srv = thread::spawn(move || {
            while !s_stop2.load(Ordering::Acquire) {
                match server_listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut raw = Vec::new();
                        let mut buf = [0u8; 4096];
                        let (end, len) = loop {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break (0, 0);
                            }
                            raw.extend_from_slice(&buf[..n]);
                            if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&raw[..pos]);
                                let len = head
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length: ")
                                            .and_then(|v| v.parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                break (pos + 4, len);
                            }
                        };
                        if end == 0 {
                            continue;
                        }
                        while raw.len() < end + len {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&buf[..n]);
                        }
                        let head = String::from_utf8_lossy(&raw[..end]);
                        let first = head.lines().next().unwrap();
                        let reply = if first.starts_with("GET /api/v1/tenants/tenant/nodes/me ") {
                            json!({"nodeId":"node"})
                        } else if first.contains("/grants/grant ") {
                            json!({"ok":true})
                        } else if first.contains("/commands/claim ") {
                            json!({"command":cmd_clone})
                        } else if first.contains("/receipt ") {
                            r_hits.fetch_add(1, Ordering::SeqCst);
                            json!({"leaseExpiresAt":expiry})
                        } else {
                            panic!("unexpected server call: {first}");
                        };
                        let body = reply.to_string();
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });

        let worker=Worker::open_with_options(&tmp.path().join("device"),&tmp.path().join("grant"),&tmp.path().join("journal"),Some(&policy_path),None).unwrap();
        let result=worker.start(command);
        stopped.store(true, Ordering::Release);
        owner_srv.join().unwrap();
        server_srv.join().unwrap();

        assert!(result.is_err());
        assert_eq!(owner_hits.load(Ordering::SeqCst), 0);
        assert_eq!(receipt_hits.load(Ordering::SeqCst), 0);
        let audit_text = fs::read_to_string(tmp.path().join("journal/audit.jsonl")).unwrap();
        let entry: Value = serde_json::from_str(audit_text.lines().next().unwrap()).unwrap();
        assert_eq!(entry["actor"], "session.send");
        assert_eq!(entry["capability"], "session.chat");
        assert_eq!(entry["subject"], "opaque-sess");
        assert_eq!(entry["decision"], "denied");
        assert_eq!(entry["reason"], "capability disabled");
    }

    #[test]
    fn policy_file_allows_authorized_root_and_rejects_outside_root_without_owner_http() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = fs::canonicalize(tmp.path()).unwrap();
        let allowed_root = base_dir.join("allowed-repo");
        let outside_dir = base_dir.join("outside-repo");
        fs::create_dir(&allowed_root).unwrap();
        fs::create_dir(&outside_dir).unwrap();

        let owner_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        owner_listener.set_nonblocking(true).unwrap();
        let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
        let server_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        server_listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", server_listener.local_addr().unwrap());
        let expiry = now() + 3600;
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque-sess","sessionId":"session","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":base_dir.join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private = |p: &Path, b: &[u8]| {
            fs::write(p, b).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write_private(&base_dir.join("device"), device.to_string().as_bytes());
        write_private(&base_dir.join("grant"), grant.to_string().as_bytes());
        write_private(&base_dir.join("token"), b"owner-token");
        fs::create_dir(base_dir.join("journal")).unwrap();
        fs::set_permissions(base_dir.join("journal"), fs::Permissions::from_mode(0o700)).unwrap();

        let policy_path = base_dir.join("policy.json");
        let policy = CapabilityPolicy::with_defaults(&[allowed_root.clone()]).unwrap();
        policy.save_to_file(&policy_path).unwrap();
        let audit_path = base_dir.join("custom-audit.jsonl");

        let stopped = Arc::new(AtomicBool::new(false));
        let owner_hits = Arc::new(AtomicUsize::new(0));
        let (s_stop, o_hits) = (stopped.clone(), owner_hits.clone());
        let owner_srv = thread::spawn(move || {
            while !s_stop.load(Ordering::Acquire) {
                match owner_listener.accept() {
                    Ok((mut stream, _)) => {
                        o_hits.fetch_add(1, Ordering::SeqCst);
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf);
                        let body = json!({"sessionId":"session","status":"completed","assistantText":["ok"]}).to_string();
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let s_stop2 = stopped.clone();
        let server_srv = thread::spawn(move || {
            while !s_stop2.load(Ordering::Acquire) {
                match server_listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut raw = Vec::new();
                        let mut buf = [0u8; 4096];
                        let (end, len) = loop {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break (0, 0);
                            }
                            raw.extend_from_slice(&buf[..n]);
                            if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&raw[..pos]);
                                let len = head
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length: ")
                                            .and_then(|v| v.parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                break (pos + 4, len);
                            }
                        };
                        if end == 0 {
                            continue;
                        }
                        while raw.len() < end + len {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&buf[..n]);
                        }
                        let head = String::from_utf8_lossy(&raw[..end]);
                        let first = head.lines().next().unwrap();
                        let body: Value = serde_json::from_slice(&raw[end..end + len]).unwrap_or(Value::Null);
                        let reply = if first.contains("/cancel-control ") {
                            json!({"cancelRevision":null})
                        } else if first.contains("/receipt ") {
                            if body["kind"] == "started" {
                                json!({"leaseExpiresAt":expiry})
                            } else {
                                json!({"ok":true})
                            }
                        } else {
                            panic!("unexpected server call: {first}");
                        };
                        let s = reply.to_string();
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",s.len(),s).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });

        let mut worker = Worker::open_with_options(
            &base_dir.join("device"),
            &base_dir.join("grant"),
            &base_dir.join("journal"),
            Some(&policy_path),
            Some(&audit_path),
        )
        .unwrap();

        let _peer=command_peer(&mut worker,move |_,_,_|Some(json!({"leaseExpiresAt":expiry,"ok":true})));
        // 1. Command outside authorized roots is refused before owner HTTP.
        let outside_cmd = json!({"operationId":"op-out","attemptId":"op-out","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque-sess","projectRef":null,"cwd":outside_dir,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        assert_eq!(worker.start(outside_cmd), Err("path rejected by node policy"));
        assert_eq!(owner_hits.load(Ordering::SeqCst), 0);

        // 2. Command inside authorized root succeeds and hits owner HTTP.
        let inside_cmd = json!({"operationId":"op-in","attemptId":"op-in","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque-sess","projectRef":null,"cwd":allowed_root.join("subdir"),"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});
        worker.start(inside_cmd).unwrap();
        assert_eq!(owner_hits.load(Ordering::SeqCst), 1);

        stopped.store(true, Ordering::Release);
        owner_srv.join().unwrap();
        server_srv.join().unwrap();

        let audit_text = fs::read_to_string(&audit_path).unwrap();
        let entries: Vec<Value> = audit_text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["decision"], "denied");
        assert_eq!(entries[0]["reason"], "path is outside the authorized roots");
        assert_eq!(entries[1]["decision"], "allowed");
        assert!(entries[1]["reason"].is_null());
    }

    #[test]
    fn monitor_cancel_policy_denial_blocks_owner_interrupt_and_writes_audit() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let tmp = tempfile::tempdir().unwrap();
        let owner_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        owner_listener.set_nonblocking(true).unwrap();
        let owner_base = format!("http://{}/", owner_listener.local_addr().unwrap());
        let server_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        server_listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", server_listener.local_addr().unwrap());
        let expiry = now() + 3600;
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"device-token"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque-sess","sessionId":"session","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":tmp.path().join("token"),"allowedOperations":["session.send","session.cancel"],"expiresAt":expiry,"revision":1,"enabled":true});
        let write_private = |p: &Path, b: &[u8]| {
            fs::write(p, b).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write_private(&tmp.path().join("device"), device.to_string().as_bytes());
        write_private(&tmp.path().join("grant"), grant.to_string().as_bytes());
        write_private(&tmp.path().join("token"), b"owner-token");
        fs::create_dir(tmp.path().join("journal")).unwrap();
        fs::set_permissions(tmp.path().join("journal"), fs::Permissions::from_mode(0o700)).unwrap();

        let policy_path = tmp.path().join("policy.json");
        CapabilityPolicy::new(&[], [Capability::FsBrowse])
            .unwrap()
            .save_to_file(&policy_path)
            .unwrap();

        let mut worker = Worker::open_with_options(
            &tmp.path().join("device"),
            &tmp.path().join("grant"),
            &tmp.path().join("journal"),
            Some(&policy_path),
            None,
        )
        .unwrap();
        let cmd = json!({"operationId":"op-cancel","attemptId":"op-cancel","nodeId":"node","channelId":"channel","grantId":"grant","grantRevision":1,"sessionRef":"opaque-sess","projectRef":null,"operation":"session.send","leaseEpoch":1,"leaseExpiresAt":expiry,"objective":"hello"});

        let stopped = Arc::new(AtomicBool::new(false));
        let owner_hits = Arc::new(AtomicUsize::new(0));
        let report_hits = Arc::new(AtomicUsize::new(0));
        let (s_stop, o_hits) = (stopped.clone(), owner_hits.clone());
        let owner_srv = thread::spawn(move || {
            while !s_stop.load(Ordering::Acquire) {
                match owner_listener.accept() {
                    Ok(_) => {
                        o_hits.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let (s_stop2, r_hits) = (stopped.clone(), report_hits.clone());
        let server_srv = thread::spawn(move || {
            while !s_stop2.load(Ordering::Acquire) {
                match server_listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut raw = Vec::new();
                        let mut buf = [0u8; 4096];
                        let (end, len) = loop {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break (0, 0);
                            }
                            raw.extend_from_slice(&buf[..n]);
                            if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&raw[..pos]);
                                let len = head
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length: ")
                                            .and_then(|v| v.parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                break (pos + 4, len);
                            }
                        };
                        if end == 0 {
                            continue;
                        }
                        while raw.len() < end + len {
                            let n = stream.read(&mut buf).unwrap();
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&buf[..n]);
                        }
                        let head = String::from_utf8_lossy(&raw[..end]);
                        let first = head.lines().next().unwrap();
                        let body: Value = serde_json::from_slice(&raw[end..end + len]).unwrap_or(Value::Null);
                        let reply = if first.contains("/cancel-control ") {
                            json!({"cancelRevision":7})
                        } else if first.contains("/cancel-report ") {
                            assert_eq!(body["status"], "not_authorized");
                            r_hits.fetch_add(1, Ordering::SeqCst);
                            json!({"ok":true})
                        } else {
                            panic!("unexpected server call: {first}");
                        };
                        let s = reply.to_string();
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",s.len(),s).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });

        let counts=report_hits.clone();
        let _peer=command_peer(&mut worker,move |_,action,body| {Some(match action {pharos_protocol::node_stream::CommandAction::CancelControl=>json!({"cancelRevision":7}),pharos_protocol::node_stream::CommandAction::CancelReport=>{assert_eq!(body["status"],"not_authorized");counts.fetch_add(1,Ordering::SeqCst);json!({"ok":true})},_=>panic!("unexpected receipt")})});
        worker.stream.as_ref().unwrap().cancel("op-cancel");
        worker.monitor_cancel(&cmd, &grant, &AtomicBool::new(false));
        stopped.store(true, Ordering::Release);
        owner_srv.join().unwrap();
        server_srv.join().unwrap();

        assert_eq!(owner_hits.load(Ordering::SeqCst), 0);
        assert_eq!(report_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            read_json(&tmp.path().join("journal/cancel-op-cancel.json")).unwrap()["state"],
            "not_authorized"
        );
        let audit_text = fs::read_to_string(tmp.path().join("journal/audit.jsonl")).unwrap();
        let entry: Value = serde_json::from_str(audit_text.lines().next().unwrap()).unwrap();
        assert_eq!(entry["actor"], "session.cancel");
        assert_eq!(entry["capability"], "session.chat");
        assert_eq!(entry["decision"], "denied");
        assert_eq!(entry["reason"], "capability disabled");
    }
}
