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
#[cfg(unix)]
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
    let mut command = Command::new(executable);
    command.args(args).stdin(Stdio::null());
    #[cfg(unix)]
    { Err(command.exec()) }
    #[cfg(windows)]
    {
        // The parent attached this gated wrapper to its private job before G.
        // Windows cannot exec; descendants inherit that job without breakaway.
        let status = command.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
    #[cfg(not(any(unix, windows)))]
    { Err(io::Error::new(io::ErrorKind::Unsupported, "provider process unavailable")) }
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
    supervisor: Mutex<SupervisorState>,
    group: SharedGroup,
}
#[derive(Default)]
struct SupervisorState {
    handle: Option<std::thread::JoinHandle<io::Result<WorkerExit>>>,
    result: Option<Result<OwnedShutdownReport, OwnedShutdownError>>,
    acknowledged: bool,
    previous: Option<Result<WorkerExit, OwnedShutdownError>>,
}
impl SupervisorState {
    fn retire_finished(&mut self) -> io::Result<()> {
        if self
            .handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "supervisor already owned",
            ));
        }
        if let Some(handle) = self.handle.take() {
            self.previous = Some(match handle.join() {
                Ok(Ok(exit)) => Ok(exit),
                Ok(Err(_)) => Err(OwnedShutdownError::WorkerError),
                Err(_) => Err(OwnedShutdownError::WorkerPanic),
            });
        }
        Ok(())
    }
}
/// Result of stopping one process-owned provider supervisor. Group reaping is
/// reported only from the joined worker’s checked group receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnedShutdownReport {
    pub control_acknowledged: bool,
    pub supervisor_finished: bool,
    pub provider_group_reaped: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnedShutdownError {
    NotOwned,
    Shared,
    Busy,
    Timeout,
    Control,
    BadAck,
    WorkerError,
    WorkerPanic,
}

// All descriptors here refer only to this instance's already owned control socket.
fn wait_socket(
    fd: std::os::fd::RawFd,
    events: libc::c_short,
    deadline: Instant,
) -> Result<(), OwnedShutdownError> {
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(OwnedShutdownError::Timeout)?;
        let millis = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let mut pollfd = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: pollfd is valid for one entry and the descriptor is owned by the caller.
        let rc = unsafe { libc::poll(&mut pollfd, 1, millis) };
        if rc > 0 {
            if pollfd.revents & (libc::POLLNVAL | libc::POLLERR) != 0 {
                return Err(OwnedShutdownError::Control);
            }
            if pollfd.revents & libc::POLLHUP != 0 && events & libc::POLLIN == 0 {
                return Err(OwnedShutdownError::Control);
            }
            if pollfd.revents & (events | libc::POLLHUP) != 0 {
                return Ok(());
            }
            return Err(OwnedShutdownError::Control);
        }
        if rc == 0 {
            return Err(OwnedShutdownError::Timeout);
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(OwnedShutdownError::Control);
        }
    }
}
fn connect_owned_socket(path: &Path, deadline: Instant) -> Result<UnixStream, OwnedShutdownError> {
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = (path, deadline);
        return Err(OwnedShutdownError::Control);
    }
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: socket has no pointer inputs; a successful descriptor is immediately owned.
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if raw < 0 {
        return Err(OwnedShutdownError::Control);
    }
    // SAFETY: raw is a fresh successful socket descriptor with no other owner.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: fcntl reads and updates flags on the owned descriptor only.
    // SAFETY: this fresh descriptor is exclusively owned and the flags are valid.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(OwnedShutdownError::Control);
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let enabled: libc::c_int = 1;
        // SAFETY: enabled points to a valid integer for the duration of setsockopt.
        if unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                &enabled as *const _ as *const _,
                std::mem::size_of_val(&enabled) as libc::socklen_t,
            )
        } < 0
        {
            return Err(OwnedShutdownError::Control);
        }
    }
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(OwnedShutdownError::Control);
    }
    // SAFETY: zero is a valid initial representation of sockaddr_un.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err(OwnedShutdownError::Control);
    }
    address.sun_family = libc::AF_UNIX as _;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        address.sun_len = std::mem::size_of::<libc::sockaddr_un>() as u8;
    }
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes.iter()) {
        *slot = *byte as _;
    }
    // SAFETY: address is initialized, NUL-terminated, and its full size is provided.
    let rc = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            &address as *const _ as *const libc::sockaddr,
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if rc < 0 {
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::EINPROGRESS) | Some(libc::EAGAIN)
        ) {
            return Err(OwnedShutdownError::Control);
        }
        wait_socket(fd.as_raw_fd(), libc::POLLOUT, deadline)?;
        let mut socket_error: libc::c_int = 0;
        let mut len = std::mem::size_of_val(&socket_error) as libc::socklen_t;
        // SAFETY: socket_error and len are valid writable buffers of the advertised size.
        if unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                &mut socket_error as *mut _ as *mut _,
                &mut len,
            )
        } < 0
            || socket_error != 0
        {
            return Err(OwnedShutdownError::Control);
        }
    }
    if Instant::now() >= deadline {
        return Err(OwnedShutdownError::Timeout);
    }
    Ok(UnixStream::from(fd))
}
fn shutdown_control(path: &Path, deadline: Instant) -> Result<(), OwnedShutdownError> {
    use std::os::fd::AsRawFd;
    let mut socket = connect_owned_socket(path, deadline)?;
    let mut sent = 0;
    while sent < b"shutdown\n".len() {
        wait_socket(socket.as_raw_fd(), libc::POLLOUT, deadline)?;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let send_flags = libc::MSG_NOSIGNAL;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let send_flags = 0;
        let bytes = &b"shutdown\n"[sent..];
        // SAFETY: the socket is owned, and bytes points to a valid buffer of the supplied length.
        let n = unsafe {
            libc::send(
                socket.as_raw_fd(),
                bytes.as_ptr().cast(),
                bytes.len(),
                send_flags,
            )
        };
        if n > 0 {
            sent += n as usize;
            continue;
        }
        if n == 0 {
            return Err(OwnedShutdownError::Control);
        }
        let e = io::Error::last_os_error();
        if !matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ) {
            return Err(OwnedShutdownError::Control);
        }
    }
    let mut reply = [0u8; 3];
    let mut read = 0;
    while read < reply.len() {
        wait_socket(socket.as_raw_fd(), libc::POLLIN, deadline)?;
        match socket.read(&mut reply[read..]) {
            Ok(0) => return Err(OwnedShutdownError::BadAck),
            Ok(n) => read += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(OwnedShutdownError::Control),
        }
    }
    if reply != *b"ok\n" {
        return Err(OwnedShutdownError::BadAck);
    }
    loop {
        wait_socket(socket.as_raw_fd(), libc::POLLIN, deadline)?;
        let mut extra = [0u8; 1];
        match socket.read(&mut extra) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(OwnedShutdownError::BadAck),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(OwnedShutdownError::Control),
        }
    }
}

struct OwnerEntry {
    lease: Weak<OwnerLease>,
    group: Weak<GroupSlot>,
}
static OWNERS: OnceLock<Mutex<std::collections::HashMap<PathBuf, OwnerEntry>>> = OnceLock::new();
/// A weak, generation-bound reference to an existing process-owned instance.
/// It neither creates a borrower nor extends the lease or idle timer lifetime.
pub struct OwnedInstanceHandle {
    lease: Weak<OwnerLease>,
    generation: usize,
}
impl OwnedInstanceHandle {
    /// Resolve exactly the state directory used when the backend was created.
    /// This performs no filesystem lookup or creation and accepts no PID.
    pub fn for_state_dir(state_dir: &Path) -> Result<Self, OwnedShutdownError> {
        let owners = OWNERS.get().ok_or(OwnedShutdownError::NotOwned)?;
        let lease = owners
            .lock()
            .map_err(|_| OwnedShutdownError::Busy)?
            .get(&state_dir.join("control.sock"))
            .and_then(|entry| entry.lease.upgrade())
            .ok_or(OwnedShutdownError::NotOwned)?;
        let state = lease
            .supervisor
            .try_lock()
            .map_err(|_| OwnedShutdownError::Busy)?;
        if !lease.owned.load(Ordering::Acquire) || state.handle.is_none() {
            return Err(OwnedShutdownError::NotOwned);
        }
        let generation = lease.group.generation.load(Ordering::Acquire);
        drop(state);
        Ok(Self {
            lease: Arc::downgrade(&lease),
            generation,
        })
    }
    pub fn shutdown_owned(
        &self,
        timeout: Duration,
    ) -> Result<OwnedShutdownReport, OwnedShutdownError> {
        self.lease
            .upgrade()
            .ok_or(OwnedShutdownError::NotOwned)?
            .shutdown_checked(timeout, Some(self.generation))
    }
}
impl ManagedBackend {
    pub fn new(spec: WorkerSpec) -> Self {
        let control = spec.state_dir.join("control.sock");
        let mut owners = OWNERS
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .expect("owner registry");
        let lease = owners
            .get(&control)
            .and_then(|entry| entry.lease.upgrade())
            .unwrap_or_else(|| {
                let group = owners
                    .get(&control)
                    .and_then(|entry| entry.group.upgrade())
                    .unwrap_or_else(|| Arc::new(GroupSlot::default()));
                let lease = Arc::new(OwnerLease {
                    control: control.clone(),
                    owned: AtomicBool::new(false),
                    running: Arc::new(AtomicBool::new(false)),
                    borrowers: AtomicUsize::new(0),
                    supervisor: Mutex::new(SupervisorState::default()),
                    group: group.clone(),
                });
                owners.insert(
                    control,
                    OwnerEntry {
                        lease: Arc::downgrade(&lease),
                        group: Arc::downgrade(&group),
                    },
                );
                lease
            });
        drop(owners);
        {
            let _gate = lease.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            lease.borrowers.fetch_add(1, Ordering::AcqRel);
        }
        Self {
            spec,
            lease,
            idle_timeout: Duration::from_secs(30),
        }
    }
    /// Stop this backend's process-owned supervisor.
    pub fn shutdown_owned(
        &self,
        timeout: Duration,
    ) -> Result<OwnedShutdownReport, OwnedShutdownError> {
        self.lease.shutdown_checked(timeout, None)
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
    fn shutdown_checked(
        &self,
        timeout: Duration,
        expected_generation: Option<usize>,
    ) -> Result<OwnedShutdownReport, OwnedShutdownError> {
        if !self.owned.load(Ordering::Acquire) {
            return Err(OwnedShutdownError::NotOwned);
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(OwnedShutdownError::Timeout)?;
        let mut state = self
            .supervisor
            .try_lock()
            .map_err(|_| OwnedShutdownError::Busy)?;
        if self.borrowers.load(Ordering::Acquire) != 1 {
            return Err(OwnedShutdownError::Shared);
        }
        if expected_generation
            .is_some_and(|generation| self.group.generation.load(Ordering::Acquire) != generation)
        {
            return Err(OwnedShutdownError::NotOwned);
        }
        if let Some(result) = state.result {
            return result;
        }
        let handle = state.handle.as_ref().ok_or(OwnedShutdownError::NotOwned)?;
        self.group.cancel.store(true, Ordering::Release);
        if !state.acknowledged && !handle.is_finished() {
            match shutdown_control(&self.control, deadline) {
                Ok(()) => state.acknowledged = true,
                Err(error) => {
                    // Keep the handle on failed control; a later call can join a
                    // completed worker and recover its actual checked receipt.
                    if !state.handle.as_ref().expect("checked handle").is_finished() {
                        return Err(error);
                    }
                }
            }
        }
        while !state.handle.as_ref().expect("checked handle").is_finished() {
            if Instant::now() >= deadline {
                return Err(OwnedShutdownError::Timeout);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let result = match state.handle.take().expect("checked handle").join() {
            Ok(Ok(exit)) if state.acknowledged || exit.receipt.is_some() => {
                Ok(OwnedShutdownReport {
                    control_acknowledged: state.acknowledged,
                    supervisor_finished: true,
                    provider_group_reaped: exit.receipt.map(|_| true),
                })
            }
            Ok(Ok(_)) => Err(OwnedShutdownError::BadAck),
            Ok(Err(_)) => Err(OwnedShutdownError::WorkerError),
            Err(_) => Err(OwnedShutdownError::WorkerPanic),
        };
        state.result = Some(result);
        result
    }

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
        let final_borrower = {
            let _gate = self
                .lease
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.lease.borrowers.fetch_sub(1, Ordering::AcqRel) == 1
        };
        if final_borrower && self.lease.owned.load(Ordering::Acquire) {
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
        .map(|map| {
            map.values()
                .filter_map(|entry| entry.lease.upgrade())
                .collect()
        })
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
        let mut supervisor = self
            .lease
            .supervisor
            .lock()
            .map_err(|_| io::Error::other("supervisor registry unavailable"))?;
        supervisor.retire_finished()?;
        let generation = Generation::claim(self.lease.group.clone())?;
        reset_generation(&self.lease.group)?;
        self.lease
            .group
            .generation
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                value.checked_add(1)
            })
            .map_err(|_| io::Error::other("supervisor generation exhausted"))?;
        self.lease.owned.store(false, Ordering::Release);
        self.lease.running.store(false, Ordering::Release);
        let spec_path = self.spec.state_dir.join("launch.json");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&spec_path)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer(&mut file, &self.spec).map_err(io::Error::other)?;
        file.sync_all()?;
        let running = self.lease.running.clone();
        let group = self.lease.group.clone();
        supervisor.result = None;
        supervisor.acknowledged = false;
        let (go, ready) = mpsc::sync_channel::<()>(0);
        let started = std::thread::Builder::new()
            .name("pharos-http-supervisor".into())
            .spawn(move || {
                let _generation = generation;
                struct RunningFlag(Arc<AtomicBool>);
                impl Drop for RunningFlag {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                ready
                    .recv()
                    .map_err(|_| io::Error::other("supervisor start cancelled"))?;
                let _running = RunningFlag(running);
                run_worker_with_group(&spec_path, group)
            });
        match started {
            Ok(handle) => {
                supervisor.handle = Some(handle);
                self.lease.owned.store(true, Ordering::Release);
                self.lease.running.store(true, Ordering::Release);
                if go.send(()).is_err() {
                    self.lease.running.store(false, Ordering::Release);
                    return Err(io::Error::other("supervisor start failed"));
                }
            }
            Err(error) => return Err(error),
        }
        drop(supervisor);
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

#[cfg(windows)]
#[path = "http_worker/windows_process.rs"]
mod windows_process;
#[cfg(windows)]
use windows_process::{CheckedOwnedGroup, GroupCheckError};

// The owner slot retains the exact child even if startup fails or the worker panics.
// The caller must retain this object after every failure and retry cleanup.
#[cfg(unix)]
struct CheckedOwnedGroup {
    child: Child,
    pgid: libc::pid_t,
    phase: CheckedGroupPhase,
    leader_status: Option<std::process::ExitStatus>,
}
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckedGroupPhase {
    Active,
    Signalled,
    LeaderReaped,
    Gone,
}
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupCheckError {
    Timeout,
    Permission,
    System,
}
#[cfg(unix)]
fn group_errno(error: &io::Error) -> Result<bool, GroupCheckError> {
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(false),
        Some(libc::EPERM) => Err(GroupCheckError::Permission),
        _ => Err(GroupCheckError::System),
    }
}
#[cfg(unix)]
impl CheckedOwnedGroup {
    fn new(child: Child) -> Result<Self, (Child, io::Error)> {
        let pgid = match libc::pid_t::try_from(child.id()) {
            Ok(value) if value > 0 => value,
            _ => return Err((child, io::Error::other("child ID invalid"))),
        };
        Ok(Self {
            child,
            pgid,
            phase: CheckedGroupPhase::Active,
            leader_status: None,
        })
    }
    fn signal(&self, signal: libc::c_int) -> Result<bool, GroupCheckError> {
        if matches!(
            self.phase,
            CheckedGroupPhase::LeaderReaped | CheckedGroupPhase::Gone
        ) && signal != 0
        {
            return Err(GroupCheckError::System);
        }
        // SAFETY: pgid comes only from our still-owned child created as group leader;
        // positive pid was checked before negation. After wait only signal 0 is allowed.
        let rc = unsafe { libc::kill(-self.pgid, signal) };
        if rc == 0 {
            Ok(true)
        } else {
            group_errno(&io::Error::last_os_error())
        }
    }
    // An error from a pre-wait group signal/probe is not proof of absence.
    // XNU may return EPERM when only the unreaped zombie leader remains.
    fn try_reap_after_signal_error(
        &mut self,
        error: GroupCheckError,
    ) -> Result<(), GroupCheckError> {
        match self.child.try_wait().map_err(|_| GroupCheckError::System)? {
            Some(status) => {
                self.leader_status = Some(status);
                self.phase = CheckedGroupPhase::LeaderReaped;
                Ok(())
            }
            None => Err(error),
        }
    }
    fn close(&mut self, deadline: Instant) -> Result<(), GroupCheckError> {
        if self.phase == CheckedGroupPhase::Gone {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(GroupCheckError::Timeout);
        }
        if self.phase == CheckedGroupPhase::Active {
            let term_error = self.signal(libc::SIGTERM).err();
            // Retain the unreaped leader throughout the grace period.
            let grace = (Instant::now() + Duration::from_millis(100)).min(deadline);
            while Instant::now() < grace {
                std::thread::sleep(Duration::from_millis(5));
            }
            if Instant::now() >= deadline {
                return Err(GroupCheckError::Timeout);
            }
            let probe = self.signal(0);
            let probe_error = probe.as_ref().err().copied();
            // An inconclusive probe still permits a KILL attempt while we own
            // the unreaped leader; never treat EPERM as absence.
            let kill_error = if probe != Ok(false) {
                self.signal(libc::SIGKILL).err()
            } else {
                None
            };
            if let Some(error) = kill_error.or(probe_error).or(term_error) {
                // If still alive, return the error with the same Child and
                // Active phase so a later authorized retry can try again.
                self.try_reap_after_signal_error(error)?;
            } else {
                self.phase = CheckedGroupPhase::Signalled;
            }
        }
        if self.phase == CheckedGroupPhase::Signalled {
            loop {
                if Instant::now() >= deadline {
                    return Err(GroupCheckError::Timeout);
                }
                match self.child.try_wait().map_err(|_| GroupCheckError::System)? {
                    Some(status) => {
                        self.leader_status = Some(status);
                        self.phase = CheckedGroupPhase::LeaderReaped;
                        break;
                    }
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        }
        while Instant::now() < deadline {
            // Only signal 0 is allowed after the leader has been reaped.
            if !self.signal(0)? {
                self.phase = CheckedGroupPhase::Gone;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(GroupCheckError::Timeout)
    }
}

#[derive(Default)]
struct GroupSlot {
    owner: Mutex<Option<OwnedGroup>>,
    receipt: Mutex<Option<GroupReceipt>>,
    active: AtomicBool,
    cancel: AtomicBool,
    generation: AtomicUsize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct GroupReceipt {
    leader_status: std::process::ExitStatus,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct WorkerExit {
    receipt: Option<GroupReceipt>,
}
type SharedGroup = Arc<GroupSlot>;
struct Generation(SharedGroup);
impl Generation {
    fn claim(group: SharedGroup) -> io::Result<Self> {
        group
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "previous supervisor still owns group",
                )
            })?;
        Ok(Self(group))
    }
}
impl Drop for Generation {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}
enum OwnedGroup {
    Checked(CheckedOwnedGroup),
    // An invalid child ID is not safe to signal as a process group. Retain it
    // rather than discard the only handle; replacement remains blocked.
    Invalid(Child),
}
fn close_owned(slot: &SharedGroup) -> io::Result<()> {
    let mut owner = slot.owner.lock().unwrap_or_else(|e| e.into_inner());
    match owner.as_mut() {
        None => return Ok(()),
        Some(OwnedGroup::Invalid(child)) => {
            let _ = child.id();
            return Err(io::Error::other("owned child has invalid group ID"));
        }
        Some(OwnedGroup::Checked(group)) => {
            group
                .close(Instant::now() + Duration::from_secs(5))
                .map_err(|e| io::Error::other(format!("owned group cleanup failed: {e:?}")))?;
            let leader_status = group
                .leader_status
                .ok_or_else(|| io::Error::other("missing leader status"))?;
            *slot.receipt.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(GroupReceipt { leader_status });
        }
    }
    *owner = None;
    Ok(())
}
// Called only while holding the exclusive generation reservation.
fn reset_generation(slot: &SharedGroup) -> io::Result<()> {
    slot.cancel.store(false, Ordering::Release);
    close_owned(slot)?;
    *slot.receipt.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}
struct WorkerCleanup(SharedGroup);
impl Drop for WorkerCleanup {
    fn drop(&mut self) {
        // Keep this worker (including the standalone wrapper) alive with its
        // exact child until checked cleanup succeeds. Errors are not evidence
        // of absence; a later attempt must keep the same owner.
        while close_owned(&self.0).is_err() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
struct RunningServer {
    identity: ServerIdentity,
    credential: String,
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

fn cancelled(slot: &SharedGroup) -> bool {
    slot.cancel.load(Ordering::Acquire)
}
fn check_cancel(slot: &SharedGroup) -> io::Result<()> {
    if cancelled(slot) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "supervisor shutdown requested",
        ))
    } else {
        Ok(())
    }
}
fn cancellable_pause(slot: &SharedGroup, duration: Duration) -> io::Result<()> {
    let deadline = Instant::now() + duration;
    loop {
        check_cancel(slot)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
}
fn wait_start_token(slot: &SharedGroup, rx: &mpsc::Receiver<String>) -> io::Result<String> {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        check_cancel(slot)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "managed server did not announce its endpoint",
            ));
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(token) => return Ok(token),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("managed server announcement closed"));
            }
        }
    }
}
fn launch(spec: &WorkerSpec, slot: &SharedGroup) -> io::Result<RunningServer> {
    check_cancel(slot)?;
    close_owned(slot)?;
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
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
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
    // Keep daemon credentials out of providers, including stale launch environments.
    command.env_remove("PHAROS_TOKEN");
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
    check_cancel(slot)?;
    let child = command.spawn()?;
    let mut owner = slot.owner.lock().unwrap_or_else(|e| e.into_inner());
    *owner = Some(match CheckedOwnedGroup::new(child) {
        Ok(group) => OwnedGroup::Checked(group),
        Err((child, error)) => {
            *owner = Some(OwnedGroup::Invalid(child));
            return Err(error);
        }
    });
    *slot.receipt.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let Some(OwnedGroup::Checked(group)) = owner.as_mut() else {
        unreachable!()
    };
    let child = &mut group.child;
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
    drop(owner);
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
        HealthProtocol::LaunchTokenRpc { .. } => wait_start_token(slot, &rx)?,
    };
    let running = RunningServer {
        identity,
        credential,
    };
    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline {
        check_cancel(slot)?;
        if health(spec, &running) {
            check_cancel(slot)?;
            return Ok(running);
        }
        cancellable_pause(slot, Duration::from_millis(200))?;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "managed server health check failed",
    ))
}

/// Run in a blocking supervisor thread, never on Tokio's worker thread.
pub fn run_worker(spec_path: &Path) -> io::Result<()> {
    let group = Arc::new(GroupSlot::default());
    let _generation = Generation::claim(group.clone())?;
    run_worker_with_group(spec_path, group).map(|_| ())
}
fn run_worker_with_group(spec_path: &Path, slot: SharedGroup) -> io::Result<WorkerExit> {
    worker_with_cleanup(slot, |slot| run_worker_body(spec_path, slot))
}
fn worker_with_cleanup(
    slot: SharedGroup,
    run: impl FnOnce(&SharedGroup) -> io::Result<()>,
) -> io::Result<WorkerExit> {
    let cleanup = WorkerCleanup(slot.clone());
    let result = run(&slot);
    drop(cleanup);
    result.map(|()| WorkerExit {
        receipt: slot
            .receipt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
    })
}
fn run_worker_body(spec_path: &Path, slot: &SharedGroup) -> io::Result<()> {
    let spec: WorkerSpec =
        serde_json::from_slice(&fs::read(spec_path)?).map_err(io::Error::other)?;
    run_worker_loop(&spec, slot, launch, health)
}
fn run_worker_loop(
    spec: &WorkerSpec,
    slot: &SharedGroup,
    mut launch_server: impl FnMut(&WorkerSpec, &SharedGroup) -> io::Result<RunningServer>,
    mut check_health: impl FnMut(&WorkerSpec, &RunningServer) -> bool,
) -> io::Result<()> {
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
    let mut running = match launch_server(spec, slot) {
        Ok(running) => running,
        Err(error) if error.kind() == io::ErrorKind::Interrupted && cancelled(slot) => {
            close_owned(slot)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    write_ledger(&spec.state_dir.join("ledger.json"), &running.identity)?;
    let mut next_health = Instant::now() + HEALTH_INTERVAL;
    loop {
        if cancelled(slot) {
            close_owned(slot)?;
            return Ok(());
        }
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
                        "status" if check_health(spec, &running) => {
                            let reply = PrivateEndpoint {
                                identity: running.identity.clone(),
                                credential: running.credential.clone(),
                            };
                            let _ = serde_json::to_writer(&mut stream, &reply);
                            let _ = stream.write_all(b"\n");
                        }
                        "status" => health_failed = true,
                        "shutdown" => {
                            close_owned(slot)?;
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
            if health_failed || !check_health(spec, &running) {
                close_owned(slot)?;
                // Keep the owner alive if the provider needs several attempts
                // to restart. The control socket remains reserved, so another
                // Pharos process cannot start a competing server.
                running = loop {
                    if cancelled(slot) {
                        close_owned(slot)?;
                        return Ok(());
                    }
                    match launch_server(spec, slot) {
                        Ok(server) if !cancelled(slot) => break server,
                        Ok(_) => {
                            close_owned(slot)?;
                            return Ok(());
                        }
                        Err(_) if cancelled(slot) => {
                            close_owned(slot)?;
                            return Ok(());
                        }
                        Err(_) => {
                            if cancellable_pause(slot, Duration::from_secs(2)).is_err() {
                                close_owned(slot)?;
                                return Ok(());
                            }
                        }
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

    struct TestGroup(CheckedOwnedGroup);
    impl Drop for TestGroup {
        fn drop(&mut self) {
            if self
                .0
                .close(Instant::now() + Duration::from_secs(3))
                .is_err()
                && matches!(
                    self.0.phase,
                    CheckedGroupPhase::Active | CheckedGroupPhase::Signalled
                )
            {
                // Only this test's held, unreaped leader; never count this fallback
                // as checked group cleanup or signal an already reaped PGID.
                let _ = self.0.child.kill();
                let _ = self.0.child.wait();
            }
        }
    }
    fn test_group(ignore_term: bool) -> TestGroup {
        let script = if ignore_term {
            "trap '' TERM; printf 'ready\\n'; while :; do :; done"
        } else {
            "printf 'ready\\n'; while :; do :; done"
        };
        use std::os::fd::AsRawFd;
        let child = Command::new("/bin/sh")
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Ownership guard exists before any fallible readiness operation.
        let mut group = match CheckedOwnedGroup::new(child) {
            Ok(group) => TestGroup(group),
            Err((mut child, _)) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("test child identity invalid");
            }
        };
        let mut stdout = group
            .0
            .child
            .stdout
            .take()
            .expect("test readiness pipe missing");
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut line = Vec::new();
        while line.len() < 64 {
            wait_socket(stdout.as_raw_fd(), libc::POLLIN, deadline)
                .expect("test readiness deadline");
            let mut byte = [0u8; 1];
            match stdout.read(&mut byte) {
                Ok(0) => panic!("test child closed readiness pipe"),
                Ok(_) => {
                    line.push(byte[0]);
                    if byte[0] == b'\n' {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => panic!("test readiness read failed"),
            }
        }
        assert!(line == b"ready\n", "test child readiness invalid");
        group
    }
    #[test]
    fn shared_owner_retains_child_after_error_and_panic_then_retries() {
        struct SlotGuard(SharedGroup);
        impl Drop for SlotGuard {
            fn drop(&mut self) {
                if close_owned(&self.0).is_err() {
                    let mut slot = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(OwnedGroup::Checked(group)) = slot.as_mut() {
                        if matches!(
                            group.phase,
                            CheckedGroupPhase::Active | CheckedGroupPhase::Signalled
                        ) {
                            let _ = group.child.kill();
                            let _ = group.child.wait();
                        }
                    }
                }
            }
        }
        let child = Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .process_group(0)
            .spawn()
            .unwrap();
        let id = child.id();
        let group = CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
        let slot: SharedGroup = Arc::new(GroupSlot {
            owner: Mutex::new(Some(OwnedGroup::Checked(group))),
            receipt: Mutex::new(None),
            active: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            generation: AtomicUsize::new(0),
        });
        let _guard = SlotGuard(slot.clone());
        let worker_slot = slot.clone();
        let result = std::panic::catch_unwind(move || {
            let mut owner = worker_slot.owner.lock().unwrap();
            let Some(OwnedGroup::Checked(group)) = owner.as_mut() else {
                panic!("missing child")
            };
            assert_eq!(group.close(Instant::now()), Err(GroupCheckError::Timeout));
            panic!("simulated worker panic");
        });
        assert!(result.is_err());
        {
            let owner = slot.owner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(OwnedGroup::Checked(group)) = owner.as_ref() else {
                panic!("missing child")
            };
            assert_eq!(group.child.id(), id);
        }
        close_owned(&slot).unwrap();
        assert!(
            slot.owner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none()
        );
    }
    #[test]
    fn checked_group_real_children_normal_and_term_ignored() {
        use std::os::unix::process::ExitStatusExt;
        for ignore_term in [false, true] {
            let mut group = test_group(ignore_term);
            assert_eq!(
                group.0.close(Instant::now() + Duration::from_secs(3)),
                Ok(())
            );
            assert_eq!(group.0.phase, CheckedGroupPhase::Gone);
            assert_eq!(
                group
                    .0
                    .leader_status
                    .as_ref()
                    .and_then(ExitStatusExt::signal),
                Some(if ignore_term {
                    libc::SIGKILL
                } else {
                    libc::SIGTERM
                })
            );
            assert_eq!(group.0.signal(libc::SIGTERM), Err(GroupCheckError::System));
        }
    }
    #[test]
    fn checked_group_timeout_retains_child_and_non_target_is_untouched() {
        let mut target = test_group(true);
        let mut other = test_group(true);
        let original_child_id = target.0.child.id();
        assert_eq!(
            target.0.close(Instant::now()),
            Err(GroupCheckError::Timeout)
        );
        assert_eq!(target.0.phase, CheckedGroupPhase::Active);
        assert_eq!(target.0.child.id(), original_child_id);
        assert_eq!(other.0.signal(0), Ok(true));
        assert_eq!(
            target.0.close(Instant::now() + Duration::from_secs(3)),
            Ok(())
        );
        assert_eq!(target.0.child.id(), original_child_id);
        assert_eq!(target.0.signal(libc::SIGKILL), Err(GroupCheckError::System));
        assert_eq!(other.0.signal(0), Ok(true));
        assert_eq!(
            other.0.close(Instant::now() + Duration::from_secs(3)),
            Ok(())
        );
    }
    #[test]
    fn checked_group_pre_wait_eperm_can_resolve_only_after_real_reap() {
        use std::os::unix::process::ExitStatusExt;
        let mut group = test_group(false);
        assert_eq!(group.0.signal(libc::SIGTERM), Ok(true));
        std::thread::sleep(Duration::from_millis(250));
        #[cfg(target_os = "macos")]
        assert_eq!(group.0.signal(0), Err(GroupCheckError::Permission));
        // Inject the observed pre-wait EPERM even where another OS reports a
        // visible zombie as success. Only the actual wait may advance state.
        group
            .0
            .try_reap_after_signal_error(GroupCheckError::Permission)
            .unwrap();
        assert_eq!(group.0.phase, CheckedGroupPhase::LeaderReaped);
        assert_eq!(
            group
                .0
                .leader_status
                .as_ref()
                .and_then(ExitStatusExt::signal),
            Some(libc::SIGTERM)
        );
        assert_eq!(
            group.0.close(Instant::now() + Duration::from_secs(2)),
            Ok(())
        );
        assert_eq!(group.0.phase, CheckedGroupPhase::Gone);
    }
    #[test]
    fn checked_group_injected_eperm_while_alive_retains_child() {
        let mut group = test_group(true);
        let child_id = group.0.child.id();
        assert_eq!(
            group
                .0
                .try_reap_after_signal_error(GroupCheckError::Permission),
            Err(GroupCheckError::Permission)
        );
        assert_eq!(group.0.phase, CheckedGroupPhase::Active);
        assert_eq!(group.0.child.id(), child_id);
        assert!(group.0.leader_status.is_none());
        assert_eq!(
            group.0.close(Instant::now() + Duration::from_secs(3)),
            Ok(())
        );
    }
    #[test]
    fn checked_group_errno_classification_is_fail_closed() {
        assert_eq!(
            group_errno(&io::Error::from_raw_os_error(libc::ESRCH)),
            Ok(false)
        );
        assert_eq!(
            group_errno(&io::Error::from_raw_os_error(libc::EPERM)),
            Err(GroupCheckError::Permission)
        );
        assert_eq!(
            group_errno(&io::Error::from_raw_os_error(libc::EINVAL)),
            Err(GroupCheckError::System)
        );
    }
    fn owned_test_backend() -> (ManagedBackend, PathBuf) {
        use std::os::unix::fs::DirBuilderExt;
        // macOS sockaddr_un has a short sun_path; the default TMPDIR may not fit.
        let root = PathBuf::from("/tmp").join(format!("pharos-shutdown-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let spec = WorkerSpec {
            instance: "shutdown-test".into(),
            state_dir: root.clone(),
            executable: root.clone(),
            arguments: vec![],
            working_dir: root.clone(),
            isolated_home: None,
            env_aliases: vec![],
            protocol: HealthProtocol::JsonBasic {
                path: "/health".into(),
                password_env: "TEST_PASSWORD".into(),
                username: "fixture".into(),
            },
        };
        (ManagedBackend::new(spec), root)
    }
    #[test]
    fn expired_lease_reuses_live_worker_slot_and_blocks_new_generation() {
        let (backend, root) = owned_test_backend();
        let spec = backend.spec.clone();
        let group = backend.lease.group.clone();
        let old_lease = Arc::downgrade(&backend.lease);
        let generation = Generation::claim(group.clone()).unwrap();
        let child = Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .process_group(0)
            .spawn()
            .unwrap();
        let id = child.id();
        let checked =
            CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
        *group.owner.lock().unwrap() = Some(OwnedGroup::Checked(checked));
        struct TestWorker {
            finish: Option<mpsc::Sender<()>>,
            handle: Option<std::thread::JoinHandle<()>>,
        }
        impl TestWorker {
            fn finish(&mut self) -> bool {
                if let Some(finish) = self.finish.take() {
                    let _ = finish.send(());
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while !self.handle.as_ref().unwrap().is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if self.handle.as_ref().unwrap().is_finished() {
                    self.handle.take().unwrap().join().is_ok()
                } else {
                    false
                }
            }
        }
        impl Drop for TestWorker {
            fn drop(&mut self) {
                if self.handle.is_some() {
                    let _ = self.finish();
                }
            }
        }
        let (ready_tx, ready_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let worker_group = group.clone();
        let worker = std::thread::spawn(move || {
            let _generation = generation;
            let _cleanup = WorkerCleanup(worker_group);
            ready_tx.send(()).unwrap();
            let _ = finish_rx.recv_timeout(Duration::from_secs(5));
        });
        let mut worker = TestWorker {
            finish: Some(finish_tx),
            handle: Some(worker),
        };
        ready_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker did not become ready");
        drop(backend);
        assert!(old_lease.upgrade().is_none());
        let new_backend = ManagedBackend::new(spec);
        assert!(Arc::ptr_eq(&group, &new_backend.lease.group));
        let error = new_backend
            .start_owned()
            .err()
            .expect("old worker must block launch");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        {
            let owner = group.owner.lock().unwrap();
            let Some(OwnedGroup::Checked(checked)) = owner.as_ref() else {
                panic!("owner lost")
            };
            assert_eq!(checked.child.id(), id);
        }
        assert!(
            worker.finish(),
            "worker cleanup did not finish within deadline"
        );
        assert!(group.owner.lock().unwrap().is_none());
        assert!(Generation::claim(group.clone()).is_ok());
        drop(new_backend);
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn worker_cleanup_reaps_real_child_on_error_and_panic() {
        for panic_worker in [false, true] {
            let child = Command::new("/bin/sh")
                .args(["-c", "while :; do :; done"])
                .process_group(0)
                .spawn()
                .unwrap();
            let checked =
                CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
            let slot = Arc::new(GroupSlot {
                owner: Mutex::new(Some(OwnedGroup::Checked(checked))),
                receipt: Mutex::new(None),
                active: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
                generation: AtomicUsize::new(0),
            });
            let worker_slot = slot.clone();
            let result = std::panic::catch_unwind(move || -> io::Result<()> {
                let _cleanup = WorkerCleanup(worker_slot);
                if panic_worker {
                    panic!("simulated panic");
                }
                Err(io::Error::other("simulated post-spawn error"))
            });
            if panic_worker {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().is_err());
            }
            assert!(
                slot.owner.lock().unwrap().is_none(),
                "checked cleanup did not reach Gone"
            );
        }
    }
    #[test]
    fn retired_generation_keeps_real_receipt_across_next_reset() {
        let slot = Arc::new(GroupSlot::default());
        let child = Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .process_group(0)
            .spawn()
            .unwrap();
        let group = CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
        *slot.owner.lock().unwrap() = Some(OwnedGroup::Checked(group));
        let worker_slot = slot.clone();
        let handle = std::thread::spawn(move || worker_with_cleanup(worker_slot, |_| Ok(())));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(handle.is_finished(), "worker cleanup timed out");
        let mut state = SupervisorState {
            handle: Some(handle),
            ..Default::default()
        };
        state.retire_finished().unwrap();
        let receipt = state
            .previous
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .receipt
            .clone()
            .expect("missing real receipt");
        let _next = Generation::claim(slot.clone()).unwrap();
        reset_generation(&slot).unwrap();
        assert!(slot.receipt.lock().unwrap().is_none());
        assert_eq!(
            state
                .previous
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .receipt
                .as_ref(),
            Some(&receipt)
        );
    }
    #[test]
    fn real_worker_loop_cancels_during_startup_and_failed_recovery() {
        struct CancelOnDrop(SharedGroup);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.cancel.store(true, Ordering::Release);
            }
        }
        for recovery in [false, true] {
            let (backend, root) = owned_test_backend();
            let spec = backend.spec.clone();
            let slot = backend.lease.group.clone();
            let _cancel_on_drop = CancelOnDrop(slot.clone());
            let worker_slot = slot.clone();
            let launches = Arc::new(AtomicUsize::new(0));
            let worker_launches = launches.clone();
            let (child_tx, child_rx) = mpsc::channel();
            backend.lease.owned.store(true, Ordering::Release);
            let handle = std::thread::spawn(move || {
                worker_with_cleanup(worker_slot, |slot| {
                    run_worker_loop(
                        &spec,
                        slot,
                        |spec, slot| {
                            let attempt = worker_launches.fetch_add(1, Ordering::AcqRel);
                            if recovery && attempt == 0 {
                                return Ok(RunningServer {
                                    identity: ServerIdentity {
                                        instance: spec.instance.clone(),
                                        worker_pid: std::process::id(),
                                        worker_started: "fixture".into(),
                                        server_pid: std::process::id(),
                                        server_started: "fixture".into(),
                                        port: 1,
                                        control_socket: spec.state_dir.join("control.sock"),
                                    },
                                    credential: "fixture".into(),
                                });
                            }
                            check_cancel(slot)?;
                            let child = Command::new("/bin/sh")
                                .args(["-c", "while :; do :; done"])
                                .process_group(0)
                                .spawn()?;
                            let id = child.id();
                            let group = match CheckedOwnedGroup::new(child) {
                                Ok(group) => group,
                                Err((mut child, error)) => {
                                    let _ = child.kill();
                                    let _ = child.wait();
                                    return Err(error);
                                }
                            };
                            *slot.owner.lock().unwrap() = Some(OwnedGroup::Checked(group));
                            child_tx.send(id).map_err(io::Error::other)?;
                            let (_tx, rx) = mpsc::channel();
                            wait_start_token(slot, &rx)?;
                            Err(io::Error::other("unexpected token"))
                        },
                        |_, _| false,
                    )
                })
            });
            backend.lease.supervisor.lock().unwrap().handle = Some(handle);
            if recovery {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut stream = loop {
                    match UnixStream::connect(backend.control_path()) {
                        Ok(stream) => break stream,
                        Err(_) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("control socket unavailable: {e}"),
                    }
                };
                stream.write_all(b"status\n").unwrap();
            }
            let id = child_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("child launch timed out");
            assert_eq!(
                slot.owner
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|owner| match owner {
                        OwnedGroup::Checked(group) => Some(group.child.id()),
                        _ => None,
                    }),
                Some(id)
            );
            let _ = backend.shutdown_owned(Duration::from_millis(200));
            let deadline = Instant::now() + Duration::from_secs(4);
            while !backend
                .lease
                .supervisor
                .lock()
                .unwrap()
                .handle
                .as_ref()
                .is_none_or(|handle| handle.is_finished())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            let report = backend.shutdown_owned(Duration::from_secs(1)).unwrap();
            assert_eq!(report.provider_group_reaped, Some(true));
            assert_eq!(
                launches.load(Ordering::Acquire),
                if recovery { 2 } else { 1 }
            );
            assert!(slot.owner.lock().unwrap().is_none());
            backend.lease.owned.store(false, Ordering::Release);
            drop(backend);
            if root.join("ledger.json").exists() {
                fs::remove_file(root.join("ledger.json")).unwrap();
            }
            fs::remove_dir(root).unwrap();
        }
    }
    #[test]
    fn opaque_handle_is_weak_generation_bound_and_uses_shared_gate() {
        let (backend, root) = owned_test_backend();
        backend.lease.owned.store(true, Ordering::Release);
        backend.lease.group.generation.store(1, Ordering::Release);
        let slot = backend.lease.group.clone();
        let child = Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .process_group(0)
            .spawn()
            .unwrap();
        let group = CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
        *slot.owner.lock().unwrap() = Some(OwnedGroup::Checked(group));
        let worker_slot = slot.clone();
        let handle = std::thread::spawn(move || worker_with_cleanup(worker_slot, |_| Ok(())));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(handle.is_finished(), "worker cleanup timed out");
        backend.lease.supervisor.lock().unwrap().handle = Some(handle);
        let stale = OwnedInstanceHandle::for_state_dir(&root).unwrap();
        assert_eq!(backend.lease.borrowers.load(Ordering::Acquire), 1);
        backend.lease.group.generation.store(2, Ordering::Release);
        let current = OwnedInstanceHandle::for_state_dir(&root).unwrap();
        assert_eq!(
            stale.shutdown_owned(Duration::from_secs(1)),
            Err(OwnedShutdownError::NotOwned)
        );
        let second = ManagedBackend::new(backend.spec.clone());
        assert_eq!(
            current.shutdown_owned(Duration::from_secs(1)),
            Err(OwnedShutdownError::Shared)
        );
        drop(second);
        let report = current.shutdown_owned(Duration::from_secs(1)).unwrap();
        assert_eq!(report.provider_group_reaped, Some(true));
        assert!(!report.control_acknowledged);
        backend.lease.owned.store(false, Ordering::Release);
        drop(backend);
        assert_eq!(
            current.shutdown_owned(Duration::from_secs(1)),
            Err(OwnedShutdownError::NotOwned)
        );
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn finished_supervisor_generation_can_be_retired_without_losing_result() {
        let handle =
            std::thread::spawn(|| -> io::Result<WorkerExit> { Err(io::Error::other("fixture")) });
        while !handle.is_finished() {
            std::thread::yield_now();
        }
        let mut state = SupervisorState {
            handle: Some(handle),
            ..Default::default()
        };
        state.retire_finished().unwrap();
        assert!(state.handle.is_none());
        assert_eq!(state.previous, Some(Err(OwnedShutdownError::WorkerError)));
        let (send, recv) = mpsc::channel::<()>();
        state.handle = Some(std::thread::spawn(move || -> io::Result<WorkerExit> {
            let _ = recv.recv();
            Ok(WorkerExit::default())
        }));
        assert_eq!(
            state.retire_finished().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        send.send(()).unwrap();
        state.handle.take().unwrap().join().unwrap().unwrap();
    }
    #[test]
    fn concurrent_borrow_waits_for_instance_shutdown_gate() {
        let (backend, root) = owned_test_backend();
        let gate = backend.lease.supervisor.lock().unwrap();
        let spec = backend.spec.clone();
        let (send, recv) = mpsc::channel();
        let join = std::thread::spawn(move || {
            let second = ManagedBackend::new(spec);
            send.send(()).unwrap();
            second
        });
        assert!(recv.recv_timeout(Duration::from_millis(30)).is_err());
        assert_eq!(backend.lease.borrowers.load(Ordering::Acquire), 1);
        drop(gate);
        recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let second = join.join().unwrap();
        assert_eq!(backend.lease.borrowers.load(Ordering::Acquire), 2);
        drop(second);
        drop(backend);
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn owned_shutdown_rejects_unowned_and_shared() {
        let (backend, root) = owned_test_backend();
        assert_eq!(
            backend.shutdown_owned(Duration::from_millis(50)),
            Err(OwnedShutdownError::NotOwned)
        );
        backend.lease.owned.store(true, Ordering::Release);
        let other = ManagedBackend::new(backend.spec.clone());
        assert_eq!(
            backend.shutdown_owned(Duration::from_millis(50)),
            Err(OwnedShutdownError::Shared)
        );
        drop(other);
        backend.lease.owned.store(false, Ordering::Release);
        drop(backend);
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn real_group_receipt_survives_ack_and_lost_ack_retry() {
        use std::os::unix::process::ExitStatusExt;
        for lose_ack in [false, true] {
            let (backend, root) = owned_test_backend();
            let socket = UnixListener::bind(backend.control_path()).unwrap();
            socket.set_nonblocking(true).unwrap();
            let child = Command::new("/bin/sh")
                .args(["-c", "while :; do :; done"])
                .process_group(0)
                .spawn()
                .unwrap();
            let group =
                CheckedOwnedGroup::new(child).unwrap_or_else(|_| panic!("invalid test child"));
            *backend.lease.group.owner.lock().unwrap() = Some(OwnedGroup::Checked(group));
            let slot = backend.lease.group.clone();
            let worker_slot = slot.clone();
            let (release_tx, release_rx) = mpsc::channel();
            backend.lease.owned.store(true, Ordering::Release);
            let handle = std::thread::spawn(move || {
                worker_with_cleanup(worker_slot, |_slot| {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    let mut stream = loop {
                        match socket.accept() {
                            Ok((stream, _)) => break stream,
                            Err(e)
                                if e.kind() == io::ErrorKind::WouldBlock
                                    && Instant::now() < deadline =>
                            {
                                std::thread::sleep(Duration::from_millis(5))
                            }
                            Err(e) => return Err(e),
                        }
                    };
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    let mut request = String::new();
                    BufReader::new(&mut stream).read_line(&mut request)?;
                    if request != "shutdown\n" {
                        return Err(io::Error::other("wrong request"));
                    }
                    if !lose_ack {
                        stream.write_all(b"ok\n")?;
                    }
                    drop(stream);
                    if lose_ack {
                        release_rx
                            .recv_timeout(Duration::from_secs(2))
                            .map_err(io::Error::other)?;
                    }
                    Ok(())
                })
            });
            backend.lease.supervisor.lock().unwrap().handle = Some(handle);
            if lose_ack {
                assert_eq!(
                    backend.shutdown_owned(Duration::from_secs(1)),
                    Err(OwnedShutdownError::BadAck)
                );
                assert!(backend.lease.supervisor.lock().unwrap().handle.is_some());
                release_tx.send(()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                while !backend
                    .lease
                    .supervisor
                    .lock()
                    .unwrap()
                    .handle
                    .as_ref()
                    .unwrap()
                    .is_finished()
                    && Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let report = backend.shutdown_owned(Duration::from_secs(3)).unwrap();
            assert_eq!(report.control_acknowledged, !lose_ack);
            assert_eq!(report.provider_group_reaped, Some(true));
            assert!(report.supervisor_finished);
            assert_eq!(backend.shutdown_owned(Duration::from_millis(1)), Ok(report));
            let receipt = slot
                .receipt
                .lock()
                .unwrap()
                .clone()
                .expect("actual checked receipt");
            assert!(receipt.leader_status.signal().is_some());
            assert!(slot.owner.lock().unwrap().is_none());
            backend.lease.owned.store(false, Ordering::Release);
            drop(backend);
            fs::remove_file(root.join("control.sock")).unwrap();
            fs::remove_dir(root).unwrap();
        }
    }
    #[test]
    fn owned_shutdown_ack_timeout_preserves_join_and_caches_success() {
        let (backend, root) = owned_test_backend();
        let socket = UnixListener::bind(backend.control_path()).unwrap();
        backend.lease.owned.store(true, Ordering::Release);
        let worker = std::thread::spawn(move || -> io::Result<WorkerExit> {
            let (mut stream, _) = socket.accept()?;
            let mut request = String::new();
            BufReader::new(&mut stream).read_line(&mut request)?;
            if request != "shutdown\n" {
                return Err(io::Error::other("wrong request"));
            }
            stream.write_all(b"ok\n")?;
            drop(stream);
            std::thread::sleep(Duration::from_millis(150));
            Ok(WorkerExit::default())
        });
        backend.lease.supervisor.lock().unwrap().handle = Some(worker);
        assert_eq!(
            backend.shutdown_owned(Duration::from_millis(40)),
            Err(OwnedShutdownError::Timeout)
        );
        assert!(backend.lease.supervisor.lock().unwrap().handle.is_some());
        let report = backend.shutdown_owned(Duration::from_secs(2)).unwrap();
        assert_eq!(report.provider_group_reaped, None);
        assert_eq!(backend.shutdown_owned(Duration::from_millis(1)), Ok(report));
        backend.lease.owned.store(false, Ordering::Release);
        drop(backend);
        fs::remove_file(root.join("control.sock")).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn owned_shutdown_uses_one_deadline_for_partial_reply() {
        let (backend, root) = owned_test_backend();
        let socket = UnixListener::bind(backend.control_path()).unwrap();
        backend.lease.owned.store(true, Ordering::Release);
        let worker = std::thread::spawn(move || -> io::Result<WorkerExit> {
            let (mut stream, _) = socket.accept()?;
            let mut line = String::new();
            BufReader::new(&mut stream).read_line(&mut line)?;
            std::thread::sleep(Duration::from_millis(200));
            stream.write_all(b"o")?;
            std::thread::sleep(Duration::from_millis(200));
            let _ = stream.write_all(b"k\n");
            Ok(WorkerExit::default())
        });
        backend.lease.supervisor.lock().unwrap().handle = Some(worker);
        let start = Instant::now();
        assert_eq!(
            backend.shutdown_owned(Duration::from_millis(300)),
            Err(OwnedShutdownError::Timeout)
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        let handle = backend
            .lease
            .supervisor
            .lock()
            .unwrap()
            .handle
            .take()
            .expect("timeout must retain supervisor handle");
        handle.join().unwrap().unwrap();
        backend.lease.owned.store(false, Ordering::Release);
        drop(backend);
        fs::remove_file(root.join("control.sock")).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn owned_shutdown_handles_peer_closed_before_write() {
        use std::os::fd::AsRawFd;
        let (backend, root) = owned_test_backend();
        let listener = UnixListener::bind(backend.control_path()).unwrap();
        let (closed_tx, closed_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || -> io::Result<()> {
            let (stream, _) = listener.accept()?;
            drop(stream);
            closed_tx
                .send(())
                .map_err(|_| io::Error::other("barrier failed"))?;
            Ok(())
        });
        let socket = connect_owned_socket(
            &backend.control_path(),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let fd = socket.as_raw_fd();
        // SAFETY: fd belongs to socket for the duration of this test.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let mut value: libc::c_int = 0;
            let mut length = std::mem::size_of_val(&value) as libc::socklen_t;
            // SAFETY: value and length are valid writable buffers.
            assert_eq!(
                unsafe {
                    libc::getsockopt(
                        fd,
                        libc::SOL_SOCKET,
                        libc::SO_NOSIGPIPE,
                        &mut value as *mut _ as *mut _,
                        &mut length,
                    )
                },
                0
            );
            assert_eq!(value, 1);
        }
        closed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let send_flags = libc::MSG_NOSIGNAL;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let send_flags = 0;
        let data = b"shutdown\n";
        // SAFETY: socket remains owned, data is live, peer has closed, and the
        // platform's no-SIGPIPE option/flag is set by the production path.
        let n = unsafe { libc::send(fd, data.as_ptr().cast(), data.len(), send_flags) };
        assert!(n < 0, "write after close unexpectedly succeeded");
        worker.join().unwrap().unwrap();
        drop(socket);
        drop(backend);
        fs::remove_file(root.join("control.sock")).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn owned_shutdown_rejects_bad_ack_and_eof() {
        for ack in [b"no\n".as_slice(), b"".as_slice()] {
            let (backend, root) = owned_test_backend();
            let socket = UnixListener::bind(backend.control_path()).unwrap();
            backend.lease.owned.store(true, Ordering::Release);
            let ack = ack.to_vec();
            let worker = std::thread::spawn(move || -> io::Result<WorkerExit> {
                let (mut stream, _) = socket.accept()?;
                let mut line = String::new();
                BufReader::new(&mut stream).read_line(&mut line)?;
                stream.write_all(&ack)?;
                Ok(WorkerExit::default())
            });
            backend.lease.supervisor.lock().unwrap().handle = Some(worker);
            assert_eq!(
                backend.shutdown_owned(Duration::from_secs(2)),
                Err(OwnedShutdownError::BadAck)
            );
            if let Some(worker) = backend.lease.supervisor.lock().unwrap().handle.take() {
                let _ = worker.join();
            }
            backend.lease.owned.store(false, Ordering::Release);
            drop(backend);
            fs::remove_file(root.join("control.sock")).unwrap();
            fs::remove_dir(root).unwrap();
        }
    }
    #[test]
    fn owned_shutdown_caches_worker_failure_and_panic() {
        for panic_worker in [false, true] {
            let (backend, root) = owned_test_backend();
            backend.lease.owned.store(true, Ordering::Release);
            let handle = std::thread::spawn(move || -> io::Result<WorkerExit> {
                if panic_worker {
                    panic!("fixture panic");
                }
                Err(io::Error::other("fixture error"))
            });
            while !handle.is_finished() {
                std::thread::yield_now();
            }
            backend.lease.supervisor.lock().unwrap().handle = Some(handle);
            let expected = if panic_worker {
                OwnedShutdownError::WorkerPanic
            } else {
                OwnedShutdownError::WorkerError
            };
            assert_eq!(
                backend.shutdown_owned(Duration::from_secs(1)),
                Err(expected)
            );
            assert_eq!(
                backend.shutdown_owned(Duration::from_secs(1)),
                Err(expected)
            );
            backend.lease.owned.store(false, Ordering::Release);
            drop(backend);
            fs::remove_dir(root).unwrap();
        }
    }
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
