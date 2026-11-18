//! Private, in-process supervision for provider HTTP server children.
//!
//! The launch description contains no credentials. A generated password or
//! provider-announced launch token lives in the worker and is sent only over
//! its mode-0600 local socket. This module never prints HTTP payloads or URLs.
use crate::http_host::{HttpServerBackend, ServerIdentity, observe_start_time, write_ledger};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(25);
const HEALTH_INTERVAL: Duration = Duration::from_secs(10);

/// The gated child never executes the provider until its parent has recorded
/// its identity. EOF means the parent died before committing the ledger.
pub fn run_guarded_child_if_requested() -> io::Result<bool> {
    let mut args = std::env::args_os();
    let _ = args.next();
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--internal-http-child")) {
        return Ok(false);
    }
    let executable = args.next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "missing provider executable")
    })?;
    let mut gate = [0u8; 1];
    if std::io::stdin().read_exact(&mut gate).is_err() || gate != *b"G" {
        return Ok(true);
    }
    Err(Command::new(executable)
        .args(args)
        .stdin(Stdio::null())
        .exec())
}

/// Short, deterministic Unix-socket directory for this private state root.
/// The persisted application home remains the source of session data.
pub fn runtime_state_dir(owner_root: &Path, provider: &str, instance: &str) -> io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    fs::create_dir_all(owner_root)?;
    let owner_root = owner_root.canonicalize()?;
    let uid = fs::metadata(&owner_root)?.uid();
    let mut digest = Sha256::new();
    digest.update(owner_root.as_os_str().as_bytes());
    digest.update([0]);
    digest.update(provider.as_bytes());
    digest.update([0]);
    digest.update(instance.as_bytes());
    let hash = digest.finalize();
    let suffix = hash[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let path = PathBuf::from("/tmp").join(format!("pharos-http-{uid}-{suffix}"));
    match fs::create_dir(&path) {
        Ok(()) => fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "managed runtime directory is not private",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    Ok(path)
}

/// Protocol-specific configuration is supplied by the owning adapter.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HealthProtocol {
    /// An OpenCode 2 compatible JSON `/api/info` endpoint with Basic auth.
    JsonBasic {
        path: String,
        password_env: String,
        username: String,
    },
    /// A DSH-like local launch URL and authenticated JSON-RPC session listing.
    LaunchTokenRpc {
        startup_marker: String,
        method: String,
        args: serde_json::Value,
    },
}

/// No credential values may be placed in this file or in process arguments.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerSpec {
    pub instance: String,
    pub state_dir: PathBuf,
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub working_dir: PathBuf,
    /// When set, HOME and DSH_HOME point inside this private tree.
    pub isolated_home: Option<PathBuf>,
    /// Copy environment variables by name only; values never enter the ledger.
    #[serde(default)]
    pub env_aliases: Vec<(String, String)>,
    pub protocol: HealthProtocol,
}

/// A credential-bearing endpoint. Do not derive Debug or print this value.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateEndpoint {
    pub identity: ServerIdentity,
    pub credential: String,
}

pub struct ManagedBackend {
    pub spec: WorkerSpec,
    lease: Arc<OwnerLease>,
    idle_timeout: Duration,
}
struct OwnerLease {
    control: PathBuf,
    owned: AtomicBool,
    running: Arc<AtomicBool>,
    borrowers: AtomicUsize,
}
static OWNERS: OnceLock<Mutex<std::collections::HashMap<PathBuf, Weak<OwnerLease>>>> =
    OnceLock::new();
impl ManagedBackend {
    pub fn new(spec: WorkerSpec) -> Self {
        let control = spec.state_dir.join("control.sock");
        let mut owners = OWNERS
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .expect("owner registry");
        let lease = owners
            .get(&control)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let lease = Arc::new(OwnerLease {
                    control: control.clone(),
                    owned: AtomicBool::new(false),
                    running: Arc::new(AtomicBool::new(false)),
                    borrowers: AtomicUsize::new(0),
                });
                owners.insert(control, Arc::downgrade(&lease));
                lease
            });
        lease.borrowers.fetch_add(1, Ordering::AcqRel);
        Self {
            spec,
            lease,
            idle_timeout: Duration::from_secs(30),
        }
    }
    fn control_path(&self) -> PathBuf {
        self.spec.state_dir.join("control.sock")
    }
    pub fn connect(&self) -> io::Result<PrivateEndpoint> {
        let mut socket = UnixStream::connect(self.control_path())?;
        socket.set_read_timeout(Some(CHECK_TIMEOUT + Duration::from_secs(1)))?;
        socket.set_write_timeout(Some(CHECK_TIMEOUT))?;
        socket.write_all(b"status\n")?;
        let mut line = String::new();
        BufReader::new(socket)
            .take(64 * 1024)
            .read_line(&mut line)?;
        serde_json::from_str(&line)
            .map_err(|_| io::Error::other("invalid managed server control response"))
    }
}
impl OwnerLease {
    fn shutdown(&self) {
        if self.owned.load(Ordering::Acquire)
            && let Ok(mut socket) = UnixStream::connect(&self.control)
        {
            let _ = socket.set_write_timeout(Some(CHECK_TIMEOUT));
            let _ = socket.set_read_timeout(Some(START_TIMEOUT + CHECK_TIMEOUT));
            if socket.write_all(b"shutdown\n").is_ok() {
                let mut response = [0u8; 16];
                let _ = socket.read(&mut response);
            }
        }
    }
}
impl Drop for OwnerLease {
    fn drop(&mut self) {
        self.shutdown();
    }
}
impl Drop for ManagedBackend {
    fn drop(&mut self) {
        if self.lease.borrowers.fetch_sub(1, Ordering::AcqRel) == 1
            && self.lease.owned.load(Ordering::Acquire)
        {
            // Timer references are not borrowers. Every final borrower gets
            // its own full idle period, even while an older timer is alive.
            // Active borrowers and newer timers retain the same lease, so an
            // older timer cannot trigger shutdown by releasing its reference.
            let lease = self.lease.clone();
            let idle_timeout = self.idle_timeout;
            let _ = std::thread::Builder::new()
                .name("pharos-http-idle".into())
                .spawn(move || {
                    std::thread::sleep(idle_timeout);
                    drop(lease);
                });
        }
    }
}
/// Stop this process's owned children on orderly Pharos shutdown, bypassing
/// idle timers. Never sends a command to another owner's server.
pub fn shutdown_owned_servers() {
    let Some(owners) = OWNERS.get() else { return };
    let leases: Vec<Arc<OwnerLease>> = owners
        .lock()
        .map(|map| map.values().filter_map(Weak::upgrade).collect())
        .unwrap_or_default();
    for lease in leases {
        lease.shutdown();
    }
}
impl HttpServerBackend for ManagedBackend {
    type Connection = PrivateEndpoint;
    type Error = io::Error;
    fn instance(&self) -> &str {
        &self.spec.instance
    }
    fn supports_guarded_start(&self) -> bool {
        true
    }
    fn owner_thread_running(&self) -> bool {
        self.lease.running.load(Ordering::Acquire)
    }
    fn connect_and_check(
        &self,
        _identity: &ServerIdentity,
    ) -> Result<(ServerIdentity, Self::Connection), Self::Error> {
        let endpoint = self.connect()?;
        if endpoint.identity.worker_pid != std::process::id() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "managed instance belongs to another live Pharos process",
            ));
        }
        Ok((endpoint.identity.clone(), endpoint))
    }
    fn clear_stale_control(&self) -> io::Result<()> {
        match fs::remove_file(self.control_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
    fn reap_owned_orphan(&self, identity: &ServerIdentity) -> io::Result<bool> {
        use crate::http_host::identity_matches;
        if !identity_matches(identity.server_pid, &identity.server_started)? {
            return Ok(true);
        }
        let output = Command::new("ps")
            .args([
                "-p",
                &identity.server_pid.to_string(),
                "-o",
                "pgid=",
                "-o",
                "command=",
            ])
            .output()?;
        if !output.status.success() {
            return Ok(false);
        }
        let row = String::from_utf8(output.stdout).map_err(io::Error::other)?;
        let row = row.trim();
        let Some((group, command)) = row.split_once(char::is_whitespace) else {
            return Ok(false);
        };
        let Some(binary) = self
            .spec
            .executable
            .file_name()
            .and_then(|name| name.to_str())
        else {
            return Ok(false);
        };
        if group.parse::<u32>().ok() != Some(identity.server_pid)
            || !command.contains(binary)
            || !self
                .spec
                .arguments
                .iter()
                .all(|arg| command.contains(&arg.replace("{port}", &identity.port.to_string())))
            || !identity_matches(identity.server_pid, &identity.server_started)?
        {
            return Ok(false);
        }
        let group = format!("-{}", identity.server_pid);
        let status = Command::new("kill")
            .args(["-TERM", "--", &group])
            .status()?;
        if !status.success() {
            return Ok(false);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !identity_matches(identity.server_pid, &identity.server_started)? {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Recheck the leader before escalation; never signal a reused group.
        if identity_matches(identity.server_pid, &identity.server_started)? {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &group])
                .status()?;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !identity_matches(identity.server_pid, &identity.server_started)? {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(false)
    }
    fn start_owned(&self) -> Result<(ServerIdentity, Self::Connection), Self::Error> {
        fs::create_dir_all(&self.spec.state_dir)?;
        fs::set_permissions(&self.spec.state_dir, fs::Permissions::from_mode(0o700))?;
        let spec_path = self.spec.state_dir.join("launch.json");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&spec_path)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer(&mut file, &self.spec).map_err(io::Error::other)?;
        file.sync_all()?;
        self.lease.owned.store(true, Ordering::Release);
        self.lease.running.store(true, Ordering::Release);
        let running = self.lease.running.clone();
        let started = std::thread::Builder::new()
            .name("pharos-http-supervisor".into())
            .spawn(move || {
                struct RunningFlag(Arc<AtomicBool>);
                impl Drop for RunningFlag {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _running = RunningFlag(running);
                let _ = run_worker(&spec_path);
            });
        if let Err(error) = started {
            self.lease.running.store(false, Ordering::Release);
            return Err(error);
        }
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(endpoint) = self.connect() {
                return Ok((endpoint.identity.clone(), endpoint));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "managed server did not become ready",
        ))
    }
}

struct RunningServer {
    child: Child,
    identity: ServerIdentity,
    credential: String,
}
fn stop_child_group(child: &mut Child) {
    let group = format!("-{}", child.id());
    if matches!(child.try_wait(), Ok(None)) {
        let _ = Command::new("kill")
            .args(["-TERM", "--", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let group_exists = || {
            Command::new("kill")
                .args(["-0", "--", &group])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && group_exists() {
            std::thread::sleep(Duration::from_millis(50));
        }
        // Do not reap the group leader before escalation: its PID cannot be
        // reused while the child remains unreaped, even if it has exited.
        if group_exists() {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &group])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    let _ = child.wait();
}
impl Drop for RunningServer {
    fn drop(&mut self) {
        stop_child_group(&mut self.child);
    }
}

// During startup, every error must reap only the child we just spawned.
struct StartingChild(Option<Child>);
impl Drop for StartingChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            stop_child_group(&mut child);
        }
    }
}

fn choose_port() -> io::Result<u16> {
    for _ in 0..16 {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        if !matches!(port, 0 | 3080 | 8787 | 18791) {
            return Ok(port);
        }
    }
    Err(io::Error::other("could not allocate an allowed local port"))
}

fn health(spec: &WorkerSpec, running: &RunningServer) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };
    let base = format!("http://127.0.0.1:{}", running.identity.port);
    match &spec.protocol {
        HealthProtocol::JsonBasic { path, username, .. } => client
            .get(format!("{base}{path}"))
            .basic_auth(username, Some(&running.credential))
            .send()
            .ok()
            .filter(|response| response.status().is_success())
            .and_then(|response| response.json::<serde_json::Value>().ok())
            .is_some_and(|value| {
                let version = value
                    .get("version")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if path == "/global/health" {
                    let nums: Vec<u64> =
                        version.split('.').filter_map(|n| n.parse().ok()).collect();
                    value.get("healthy").and_then(serde_json::Value::as_bool) == Some(true)
                        && nums.len() == 3
                        && (nums[0], nums[1], nums[2]) >= (1, 14, 19)
                        && nums[0] == 1
                } else {
                    version
                        .split('.')
                        .next()
                        .and_then(|major| major.parse::<u64>().ok())
                        == Some(2)
                }
            }),
        HealthProtocol::LaunchTokenRpc { method, args, .. } => {
            // Never expose this token-bearing URL via errors or logs.
            let response = client
                .get(format!("{base}/connect"))
                .query(&[
                    ("token", running.credential.as_str()),
                    ("interactions", "answer"),
                ])
                .send();
            let Some(cookie) = response
                .ok()
                .and_then(|response| response.headers().get(reqwest::header::SET_COOKIE).cloned())
            else {
                return false;
            };
            let Ok(cookie) = cookie.to_str() else {
                return false;
            };
            let cookie = cookie.split(';').next().unwrap_or("");
            let body = serde_json::json!({"type":"client-request","rpcId":"health","method":method,"payload":{"args":args}});
            client
                .post(format!("{base}/api/{method}"))
                .header(reqwest::header::COOKIE, cookie)
                .json(&body)
                .send()
                .ok()
                .filter(|response| response.status().is_success())
                .and_then(|response| response.json::<serde_json::Value>().ok())
                .is_some_and(|value| {
                    value
                        .pointer("/result/ok")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                })
        }
    }
}

fn launch(spec: &WorkerSpec) -> io::Result<RunningServer> {
    let port = choose_port()?;
    let password = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--internal-http-child")
        .arg(&spec.executable)
        .args(
            spec.arguments
                .iter()
                .map(|arg| arg.replace("{port}", &port.to_string())),
        )
        .current_dir(&spec.working_dir)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    command.process_group(0);
    if let Some(home) = &spec.isolated_home {
        fs::create_dir_all(home)?;
        // Do not inherit connection details or credentials for a user's
        // separately running DSH Host.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("DSH_") {
                command.env_remove(key);
            }
        }
        command
            .env("HOME", home)
            .env("DSH_HOME", home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"));
    }
    command.env_remove("PHAROS_WEB_TOKEN");
    for (source, destination) in &spec.env_aliases {
        if std::env::var_os(destination).is_none()
            && let Some(value) = std::env::var_os(source)
        {
            command.env(destination, value);
        }
    }
    if let HealthProtocol::JsonBasic { password_env, .. } = &spec.protocol {
        // Avoid inherited v1/v2 password precedence silently overriding ours.
        command
            .env_remove("OPENCODE_PASSWORD")
            .env_remove("OPENCODE_SERVER_PASSWORD")
            .env_remove("OPENCODE_SERVER_USERNAME")
            .env(password_env, &password);
    }
    let mut guard = StartingChild(Some(command.spawn()?));
    let child = guard.0.as_mut().expect("starting child");
    let worker_pid = std::process::id();
    let server_pid = child.id();
    let identity = ServerIdentity {
        instance: spec.instance.clone(),
        worker_pid,
        worker_started: observe_start_time(worker_pid)?
            .ok_or_else(|| io::Error::other("worker identity missing"))?,
        server_pid,
        server_started: observe_start_time(server_pid)?
            .ok_or_else(|| io::Error::other("server identity missing"))?,
        port,
        control_socket: spec.state_dir.join("control.sock"),
    };
    // The child waits on a private pipe before exec. If the parent crashes
    // before this identity is durable, EOF causes it to exit without starting
    // the provider, closing the unrecorded-child crash window.
    write_ledger(&spec.state_dir.join("ledger.json"), &identity)?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("child start gate unavailable"))?
        .write_all(b"G")?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("server stdout unavailable"))?;
    let (tx, rx) = mpsc::channel();
    let marker = match &spec.protocol {
        HealthProtocol::LaunchTokenRpc { startup_marker, .. } => Some(startup_marker.clone()),
        _ => None,
    };
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(marker) = &marker
                && let Some(rest) = line.split_once(marker).map(|(_, rest)| rest)
                && let Some((announced_port, token)) = rest.split_once("/?token=")
                && announced_port.parse::<u16>().ok() == Some(port)
                && let Some(token) = token.split_whitespace().next()
                && !token.is_empty()
            {
                let _ = tx.send(token.to_owned());
            }
        }
    });
    let credential = match &spec.protocol {
        HealthProtocol::JsonBasic { .. } => password,
        HealthProtocol::LaunchTokenRpc { .. } => match rx.recv_timeout(START_TIMEOUT) {
            Ok(token) => token,
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "managed server did not announce its endpoint",
                ));
            }
        },
    };
    let child = guard.0.take().expect("starting child");
    let mut running = RunningServer {
        child,
        identity,
        credential,
    };
    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline {
        if running.child.try_wait()?.is_some() {
            return Err(io::Error::other("managed server exited during startup"));
        }
        if health(spec, &running) {
            return Ok(running);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    stop_child_group(&mut running.child);
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "managed server health check failed",
    ))
}

/// Run in a blocking supervisor thread, never on Tokio's worker thread.
pub fn run_worker(spec_path: &Path) -> io::Result<()> {
    let spec: WorkerSpec =
        serde_json::from_slice(&fs::read(spec_path)?).map_err(io::Error::other)?;
    let control = spec.state_dir.join("control.sock");
    // Only remove a socket created in our own private state directory.
    if control.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "managed control socket already exists",
        ));
    }
    let listener = UnixListener::bind(&control)?;
    struct SocketCleanup(PathBuf);
    impl Drop for SocketCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = SocketCleanup(control.clone());
    fs::set_permissions(&control, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut running = launch(&spec)?;
    write_ledger(&spec.state_dir.join("ledger.json"), &running.identity)?;
    let mut next_health = Instant::now() + HEALTH_INTERVAL;
    loop {
        let mut health_failed = false;
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(CHECK_TIMEOUT));
                let mut request = String::new();
                if BufReader::new(&mut stream)
                    .take(128)
                    .read_line(&mut request)
                    .is_ok()
                {
                    match request.trim() {
                        "status" if health(&spec, &running) => {
                            let reply = PrivateEndpoint {
                                identity: running.identity.clone(),
                                credential: running.credential.clone(),
                            };
                            let _ = serde_json::to_writer(&mut stream, &reply);
                            let _ = stream.write_all(b"\n");
                        }
                        "status" => health_failed = true,
                        "shutdown" => {
                            stop_child_group(&mut running.child);
                            let _ = stream.write_all(b"ok\n");
                            drop(listener);
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if health_failed || Instant::now() >= next_health {
            let exited = running.child.try_wait()?.is_some();
            if exited || health_failed || !health(&spec, &running) {
                if !exited {
                    stop_child_group(&mut running.child);
                }
                // Keep the owner alive if the provider needs several attempts
                // to restart. The control socket remains reserved, so another
                // Pharos process cannot start a competing server.
                running = loop {
                    match launch(&spec) {
                        Ok(server) => break server,
                        Err(_) => std::thread::sleep(Duration::from_secs(2)),
                    }
                };
                write_ledger(&spec.state_dir.join("ledger.json"), &running.identity)?;
            }
            next_health = Instant::now() + HEALTH_INTERVAL;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reborrowed_server_gets_a_full_idle_period_after_its_last_release() {
        let root = std::env::temp_dir().join(format!("pharos-idle-{}", uuid::Uuid::new_v4()));
        let spec = WorkerSpec {
            instance: "idle-reborrow-test".into(),
            state_dir: root.clone(),
            executable: root.clone(),
            arguments: Vec::new(),
            working_dir: root,
            isolated_home: None,
            env_aliases: Vec::new(),
            protocol: HealthProtocol::JsonBasic {
                path: "/api/info".into(),
                password_env: "OPENCODE_PASSWORD".into(),
                username: "opencode".into(),
            },
        };
        let mut first = ManagedBackend::new(spec.clone());
        first.idle_timeout = Duration::from_millis(300);
        first.lease.owned.store(true, Ordering::Release);
        let lease = Arc::downgrade(&first.lease);
        drop(first);

        std::thread::sleep(Duration::from_millis(150));
        let mut second = ManagedBackend::new(spec);
        second.idle_timeout = Duration::from_millis(300);
        assert!(Weak::ptr_eq(&lease, &Arc::downgrade(&second.lease)));
        drop(second);

        std::thread::sleep(Duration::from_millis(200));
        assert!(
            lease.upgrade().is_some(),
            "the first idle timer must not close a recently released server"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while lease.upgrade().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lease.upgrade().is_none(), "the idle owner must be released");
    }
}
