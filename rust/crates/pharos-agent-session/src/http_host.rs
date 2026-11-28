//! Ownership primitives for Pharos-managed local HTTP agent processes.
//!
//! A ledger is evidence of ownership, not authority to kill a PID. All destructive
//! operations must re-observe process identity; credentials are never ledger data.
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The persisted, non-secret identity of a server started by Pharos.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerIdentity {
    pub instance: String,
    pub worker_pid: u32,
    pub worker_started: String,
    pub server_pid: u32,
    pub server_started: String,
    pub port: u16,
    #[serde(alias = "tmuxSocket")]
    pub control_socket: PathBuf,
}

/// A provider supplies its own HTTP health and connection semantics.
/// The shared supervisor must not infer a provider protocol from a port.
pub trait HttpServerBackend: Send + Sync {
    type Connection;
    type Error;
    fn instance(&self) -> &str;
    fn connect_and_check(
        &self,
        identity: &ServerIdentity,
    ) -> Result<(ServerIdentity, Self::Connection), Self::Error>;
    /// Start only a Pharos-owned process and return its observed identity.
    fn start_owned(&self) -> Result<(ServerIdentity, Self::Connection), Self::Error>;
    /// Stop only a confirmed child belonging to a dead owner. False means the
    /// backend could not prove ownership and must not signal it.
    fn reap_owned_orphan(&self, _identity: &ServerIdentity) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Remove only stale private control artifacts after identity checks.
    fn clear_stale_control(&self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn supports_guarded_start(&self) -> bool {
        false
    }
    fn owner_thread_running(&self) -> bool {
        true
    }
}

#[derive(Debug)]
pub enum AcquireError<E> {
    Io(io::Error),
    InstanceMismatch,
    OwnedServerWithoutWorker,
    StartUncertain,
    Unhealthy(E),
    Start(E),
    InvalidStartedIdentity,
}

/// Serialize each instance's inspection and start across Pharos processes.
pub struct HttpServerManager {
    lock_path: PathBuf,
    ledger_path: PathBuf,
    pending_path: PathBuf,
}
impl HttpServerManager {
    pub fn new(root: &Path) -> Self {
        Self {
            lock_path: root.join("instance.lock"),
            ledger_path: root.join("ledger.json"),
            pending_path: root.join("start.pending"),
        }
    }

    pub fn acquire<B: HttpServerBackend>(
        &self,
        backend: &B,
    ) -> Result<(ServerIdentity, B::Connection), AcquireError<B::Error>> {
        self.acquire_with_start_observer(backend, observe_start_time)
    }

    // The observer is used only to prepare this process's new guarded-start
    // marker. Existing ledger and marker identity checks always use the real observer.
    fn acquire_with_start_observer<B: HttpServerBackend>(
        &self,
        backend: &B,
        observe_owner: impl FnOnce(u32) -> io::Result<Option<String>>,
    ) -> Result<(ServerIdentity, B::Connection), AcquireError<B::Error>> {
        let _guard = InstanceLock::acquire(&self.lock_path).map_err(AcquireError::Io)?;
        if let Some(identity) = read_ledger(&self.ledger_path).map_err(AcquireError::Io)? {
            if identity.instance != backend.instance() {
                return Err(AcquireError::InstanceMismatch);
            }
            if matches!(identity.port, 0 | 3080 | 8787 | 18791) {
                return Err(AcquireError::InvalidStartedIdentity);
            }
            let worker_alive = identity_matches(identity.worker_pid, &identity.worker_started)
                .map_err(AcquireError::Io)?;
            let server_alive = identity_matches(identity.server_pid, &identity.server_started)
                .map_err(AcquireError::Io)?;
            if worker_alive
                && (identity.worker_pid != std::process::id() || backend.owner_thread_running())
            {
                // An unhealthy owner does not authorize starting a duplicate.
                let (current, connection) = backend
                    .connect_and_check(&identity)
                    .map_err(AcquireError::Unhealthy)?;
                if current.instance != identity.instance
                    || current.worker_pid != identity.worker_pid
                    || current.worker_started != identity.worker_started
                    || current.control_socket != identity.control_socket
                    || matches!(current.port, 0 | 3080 | 8787 | 18791)
                    || !identity_matches(current.server_pid, &current.server_started)
                        .map_err(AcquireError::Io)?
                {
                    return Err(AcquireError::InvalidStartedIdentity);
                }
                if current != identity {
                    write_ledger(&self.ledger_path, &current).map_err(AcquireError::Io)?;
                }
                // A crash after committing a healthy ledger can leave this
                // marker behind. It is safe to remove only after reattachment.
                match fs::remove_file(&self.pending_path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(AcquireError::Io(error)),
                }
                return Ok((current, connection));
            }
            if server_alive
                && (!backend
                    .reap_owned_orphan(&identity)
                    .map_err(AcquireError::Unhealthy)?
                    || identity_matches(identity.server_pid, &identity.server_started)
                        .map_err(AcquireError::Io)?)
            {
                return Err(AcquireError::OwnedServerWithoutWorker);
            }
            backend
                .clear_stale_control()
                .map_err(AcquireError::Unhealthy)?;
            match fs::remove_file(&self.pending_path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(AcquireError::Io(error)),
            }
        }
        // Crash during startup is ambiguous: never start another server merely
        // because an incomplete owner failed to publish its ledger.
        if self.pending_path.exists()
            && backend.supports_guarded_start()
            && let Ok(bytes) = fs::read(&self.pending_path)
            && let Ok(marker) = serde_json::from_slice::<GuardedStart>(&bytes)
            && marker.protocol == "guarded-child-v1"
            && (!identity_matches(marker.owner_pid, &marker.owner_started)
                .map_err(AcquireError::Io)?
                || (marker.owner_pid == std::process::id() && !backend.owner_thread_running()))
        {
            backend
                .clear_stale_control()
                .map_err(AcquireError::Unhealthy)?;
            fs::remove_file(&self.pending_path).map_err(AcquireError::Io)?;
        }
        // Refuse an existing ambiguous marker before attempting a new owner
        // observation. create_new below remains the final race-safe check.
        match fs::symlink_metadata(&self.pending_path) {
            Ok(_) => return Err(AcquireError::StartUncertain),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(AcquireError::Io(error)),
        }
        // Observe and serialize before creating any marker: if identity cannot
        // be verified, no start was attempted and there is nothing to recover.
        let marker_bytes = if backend.supports_guarded_start() {
            let owner_pid = std::process::id();
            let owner_started = observe_owner(owner_pid)
                .map_err(AcquireError::Io)?
                .ok_or_else(|| AcquireError::Io(io::Error::other("owner identity missing")))?;
            serde_json::to_vec(&GuardedStart {
                protocol: "guarded-child-v1".into(),
                owner_pid,
                owner_started,
            })
            .map_err(|error| AcquireError::Io(io::Error::other(error)))?
        } else {
            Vec::new()
        };
        let mut marker = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.pending_path)
        {
            Ok(marker) => marker,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(AcquireError::StartUncertain);
            }
            Err(error) => return Err(AcquireError::Io(error)),
        };
        marker.write_all(&marker_bytes).map_err(AcquireError::Io)?;
        marker.sync_all().map_err(AcquireError::Io)?;
        let (identity, connection) = backend.start_owned().map_err(AcquireError::Start)?;
        if identity.instance != backend.instance()
            || matches!(identity.port, 0 | 3080 | 8787 | 18791)
            || !identity_matches(identity.worker_pid, &identity.worker_started)
                .map_err(AcquireError::Io)?
            || !identity_matches(identity.server_pid, &identity.server_started)
                .map_err(AcquireError::Io)?
        {
            return Err(AcquireError::InvalidStartedIdentity);
        }
        write_ledger(&self.ledger_path, &identity).map_err(AcquireError::Io)?;
        fs::remove_file(&self.pending_path).map_err(AcquireError::Io)?;
        Ok((identity, connection))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuardedStart {
    protocol: String,
    owner_pid: u32,
    owner_started: String,
}

/// Serialize inspection and startup across Pharos processes. Dropping releases
/// the advisory lock; a crash also releases it without a stale-lock timeout.
pub struct InstanceLock(File);
impl InstanceLock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        Ok(Self(file))
    }
}
impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Return a stable creation-time identity only for the exact PID queried. A
/// missing process and an inability to inspect it remain distinct conditions.
pub fn observe_start_time(pid: u32) -> io::Result<Option<String>> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid PID"));
    }
    let output = Command::new("ps")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .output()?;
    if !output.status.success() {
        // `ps` exits 1 for a nonexistent PID; other failures must fail closed.
        return if output.status.code() == Some(1) && output.stdout.is_empty() {
            Ok(None)
        } else {
            Err(io::Error::other("could not inspect process identity"))
        };
    }
    let start = String::from_utf8(output.stdout)
        .map_err(|_| io::Error::other("invalid process identity"))?;
    let start = start.trim();
    if start.is_empty() {
        return Ok(None);
    }
    Ok(Some(start.to_owned()))
}

/// A PID reuse or missing process must never be interpreted as owned.
pub fn identity_matches(pid: u32, expected_start: &str) -> io::Result<bool> {
    Ok(observe_start_time(pid)?.as_deref() == Some(expected_start))
}

/// Atomic replacement for a validated non-secret ledger. File permissions
/// prevent other local users from editing control metadata.
pub fn write_ledger(path: &Path, identity: &ServerIdentity) -> io::Result<()> {
    if identity.instance.is_empty() || matches!(identity.port, 0 | 3080 | 8787 | 18791) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid managed server identity",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ledger has no parent"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".ledger-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    serde_json::to_writer(&mut file, identity).map_err(io::Error::other)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}

pub fn read_ledger(path: &Path) -> io::Result<Option<ServerIdentity>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct FakeBackend {
        starts: AtomicUsize,
        identity: ServerIdentity,
    }
    impl HttpServerBackend for FakeBackend {
        type Connection = ();
        type Error = ();
        fn instance(&self) -> &str {
            &self.identity.instance
        }
        fn connect_and_check(&self, identity: &ServerIdentity) -> Result<(ServerIdentity, ()), ()> {
            Ok((identity.clone(), ()))
        }
        fn start_owned(&self) -> Result<(ServerIdentity, ()), ()> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(30));
            Ok((self.identity.clone(), ()))
        }
    }

    #[test]
    fn guarded_start_observation_failure_does_not_create_pending_marker() {
        struct FailingStart(AtomicUsize);
        impl HttpServerBackend for FailingStart {
            type Connection = ();
            type Error = ();
            fn instance(&self) -> &str {
                "guarded"
            }
            fn connect_and_check(&self, _: &ServerIdentity) -> Result<(ServerIdentity, ()), ()> {
                Err(())
            }
            fn start_owned(&self) -> Result<(ServerIdentity, ()), ()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(())
            }
            fn supports_guarded_start(&self) -> bool {
                true
            }
        }
        let root = std::env::temp_dir().join(format!("pharos-observer-{}", uuid::Uuid::new_v4()));
        let manager = HttpServerManager::new(&root);
        let backend = FailingStart(AtomicUsize::new(0));
        let result = manager.acquire_with_start_observer(&backend, |pid| {
            assert_eq!(pid, std::process::id());
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"))
        });
        assert!(
            matches!(result, Err(AcquireError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        assert!(!root.join("start.pending").exists());
        assert_eq!(backend.0.load(Ordering::SeqCst), 0);
        let result = manager.acquire_with_start_observer(&backend, |pid| {
            assert_eq!(pid, std::process::id());
            Ok(Some("injected-observed-start".into()))
        });
        assert!(matches!(result, Err(AcquireError::Start(()))));
        assert_eq!(backend.0.load(Ordering::SeqCst), 1);
        let pending = fs::read(root.join("start.pending")).unwrap();
        let marker: GuardedStart = serde_json::from_slice(&pending).unwrap();
        assert_eq!(marker.owner_pid, std::process::id());
        assert_eq!(marker.owner_started, "injected-observed-start");
        // A start error is ambiguous; preserve the exact existing marker and
        // refuse it before any new owner observation.
        fs::write(root.join("start.pending"), b"ambiguous fixture").unwrap();
        let result =
            manager.acquire_with_start_observer(&backend, |_| panic!("observer must not run"));
        assert!(matches!(result, Err(AcquireError::StartUncertain)));
        assert_eq!(
            fs::read(root.join("start.pending")).unwrap(),
            b"ambiguous fixture"
        );
        assert_eq!(backend.0.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn concurrent_acquires_create_only_one_owned_instance() {
        let root = std::env::temp_dir().join(format!("pharos-owner-test-{}", uuid::Uuid::new_v4()));
        let pid = std::process::id();
        let started = observe_start_time(pid).unwrap().unwrap();
        let backend = Arc::new(FakeBackend {
            starts: AtomicUsize::new(0),
            identity: ServerIdentity {
                instance: "mock-instance".into(),
                worker_pid: pid,
                worker_started: started.clone(),
                server_pid: pid,
                server_started: started,
                port: 42425,
                control_socket: root.join("control.sock"),
            },
        });
        let workers: Vec<_> = (0..6)
            .map(|_| {
                let root = root.clone();
                let backend = backend.clone();
                std::thread::spawn(move || {
                    HttpServerManager::new(&root)
                        .acquire(backend.as_ref())
                        .unwrap()
                        .0
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), backend.identity);
        }
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn orphaned_server_or_interrupted_start_never_launches_a_duplicate() {
        let root =
            std::env::temp_dir().join(format!("pharos-orphan-test-{}", uuid::Uuid::new_v4()));
        let pid = std::process::id();
        let started = observe_start_time(pid).unwrap().unwrap();
        let backend = FakeBackend {
            starts: AtomicUsize::new(0),
            identity: ServerIdentity {
                instance: "mock".into(),
                worker_pid: pid,
                worker_started: "not-the-current-process".into(),
                server_pid: pid,
                server_started: started,
                port: 42426,
                control_socket: root.join("control.sock"),
            },
        };
        write_ledger(&root.join("ledger.json"), &backend.identity).unwrap();
        assert!(matches!(
            HttpServerManager::new(&root).acquire(&backend),
            Err(AcquireError::OwnedServerWithoutWorker)
        ));
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
        fs::remove_dir_all(&root).unwrap();

        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("start.pending"), b"").unwrap();
        assert!(matches!(
            HttpServerManager::new(&root).acquire(&backend),
            Err(AcquireError::StartUncertain)
        ));
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn pid_reuse_is_never_treated_as_owned() {
        let pid = std::process::id();
        let start = observe_start_time(pid).unwrap().unwrap();
        assert!(identity_matches(pid, &start).unwrap());
        assert!(!identity_matches(pid, "not-the-creation-time").unwrap());
    }
    #[test]
    fn guarded_start_marker_recovers_only_after_owner_identity_is_gone() {
        struct Guarded(FakeBackend);
        impl HttpServerBackend for Guarded {
            type Connection = ();
            type Error = ();
            fn instance(&self) -> &str {
                self.0.instance()
            }
            fn connect_and_check(&self, id: &ServerIdentity) -> Result<(ServerIdentity, ()), ()> {
                self.0.connect_and_check(id)
            }
            fn start_owned(&self) -> Result<(ServerIdentity, ()), ()> {
                self.0.start_owned()
            }
            fn supports_guarded_start(&self) -> bool {
                true
            }
        }
        let root = std::env::temp_dir().join(format!("pharos-guard-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let pid = std::process::id();
        let started = observe_start_time(pid).unwrap().unwrap();
        let backend = Guarded(FakeBackend {
            starts: AtomicUsize::new(0),
            identity: ServerIdentity {
                instance: "guarded".into(),
                worker_pid: pid,
                worker_started: started.clone(),
                server_pid: pid,
                server_started: started.clone(),
                port: 44444,
                control_socket: root.join("control.sock"),
            },
        });
        let marker = root.join("start.pending");
        let live = GuardedStart {
            protocol: "guarded-child-v1".into(),
            owner_pid: pid,
            owner_started: started,
        };
        fs::write(&marker, serde_json::to_vec(&live).unwrap()).unwrap();
        assert!(matches!(
            HttpServerManager::new(&root).acquire(&backend),
            Err(AcquireError::StartUncertain)
        ));
        let dead = GuardedStart {
            owner_started: "not-the-owner".into(),
            ..live
        };
        fs::write(&marker, serde_json::to_vec(&dead).unwrap()).unwrap();
        assert!(HttpServerManager::new(&root).acquire(&backend).is_ok());
        assert_eq!(backend.0.starts.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn ledger_forbids_reserved_ports_and_contains_no_credentials() {
        let root =
            std::env::temp_dir().join(format!("pharos-ledger-test-{}", uuid::Uuid::new_v4()));
        let path = root.join("ledger.json");
        let mut identity = ServerIdentity {
            instance: "test".into(),
            worker_pid: 1,
            worker_started: "a".into(),
            server_pid: 2,
            server_started: "b".into(),
            port: 3080,
            control_socket: root.join("control.sock"),
        };
        for port in [0, 3080, 8787, 18791] {
            identity.port = port;
            assert!(write_ledger(&path, &identity).is_err());
        }
        identity.port = 42423;
        write_ledger(&path, &identity).unwrap();
        assert_eq!(read_ledger(&path).unwrap(), Some(identity));
        let data = fs::read_to_string(path).unwrap();
        assert!(!data.contains("password") && !data.contains("token"));
        // Test-owned temp directory only.
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn lock_serializes_contending_owners() {
        use std::sync::mpsc;
        use std::time::Duration;
        let root = std::env::temp_dir().join(format!("pharos-lock-test-{}", uuid::Uuid::new_v4()));
        let path = root.join("owner.lock");
        let first = InstanceLock::acquire(&path).unwrap();
        let (sender, receiver) = mpsc::channel();
        let other_path = path.clone();
        let worker = std::thread::spawn(move || {
            let _second = InstanceLock::acquire(&other_path).unwrap();
            sender.send(()).unwrap();
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err());
        drop(first);
        receiver.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
