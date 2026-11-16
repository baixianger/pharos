//! A private tmux-owned worker for provider HTTP servers.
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
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(25);
const HEALTH_INTERVAL: Duration = Duration::from_secs(10);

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

pub struct TmuxBackend {
    pub spec: WorkerSpec,
    pub worker_executable: PathBuf,
}
impl TmuxBackend {
    fn control_path(&self) -> PathBuf {
        self.spec.state_dir.join("control.sock")
    }
    fn tmux_path(&self) -> PathBuf {
        self.spec.state_dir.join("tmux.sock")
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
impl HttpServerBackend for TmuxBackend {
    type Connection = PrivateEndpoint;
    type Error = io::Error;
    fn instance(&self) -> &str {
        &self.spec.instance
    }
    fn connect_and_check(
        &self,
        _identity: &ServerIdentity,
    ) -> Result<(ServerIdentity, Self::Connection), Self::Error> {
        let endpoint = self.connect()?;
        Ok((endpoint.identity.clone(), endpoint))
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
        let session = format!("owner-{}", uuid::Uuid::new_v4().simple());
        let status = Command::new("tmux")
            .arg("-S")
            .arg(self.tmux_path())
            .args(["new-session", "-d", "-s"])
            .arg(session)
            .arg(&self.worker_executable)
            .arg("--internal-http-worker")
            .arg(&spec_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other("could not start private tmux worker"));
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
impl Drop for RunningServer {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

// During startup, every error must reap only the child we just spawned.
struct StartingChild(Option<Child>);
impl Drop for StartingChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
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
                value
                    .get("version")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|version| version.split('.').next())
                    .and_then(|major| major.parse::<u64>().ok())
                    == Some(2)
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
    let mut command = Command::new(&spec.executable);
    command
        .args(
            spec.arguments
                .iter()
                .map(|arg| arg.replace("{port}", &port.to_string())),
        )
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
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
            .env(password_env, &password);
    }
    let mut guard = StartingChild(Some(command.spawn()?));
    let child = guard.0.as_mut().expect("starting child");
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
        tmux_socket: spec.state_dir.join("tmux.sock"),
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
    let _ = running.child.kill();
    let _ = running.child.wait();
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "managed server health check failed",
    ))
}

/// Called only in the dedicated tmux worker process, never on Tokio's thread.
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
    fs::set_permissions(&control, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut running = launch(&spec)?;
    write_ledger(&spec.state_dir.join("ledger.json"), &running.identity)?;
    let mut next_health = Instant::now() + HEALTH_INTERVAL;
    loop {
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
                        "shutdown" => {
                            if matches!(running.child.try_wait(), Ok(None)) {
                                let _ = running.child.kill();
                            }
                            let _ = running.child.wait();
                            let _ = stream.write_all(b"ok\n");
                            drop(listener);
                            fs::remove_file(&control)?;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if Instant::now() >= next_health {
            let exited = running.child.try_wait()?.is_some();
            if exited || !health(&spec, &running) {
                if !exited {
                    let _ = running.child.kill();
                    let _ = running.child.wait();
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
