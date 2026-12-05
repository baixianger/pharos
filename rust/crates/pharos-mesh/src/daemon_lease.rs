//! One production daemon per OS host, regardless of profile, user or port.
//! Never unlink the lock file: replacing its inode would allow split ownership.
#[cfg(unix)]
use std::fs::File;
use std::io;

pub struct HostDaemonLease {
    #[cfg(unix)]
    _file: File,
    #[cfg(windows)]
    _handle: std::os::windows::io::OwnedHandle,
}

impl HostDaemonLease {
    pub fn acquire() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::fs::{OpenOptions, Permissions, TryLockError};
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
            // A fixed OS-wide location, deliberately independent of HOME,
            // TMPDIR, PHAROS_DATA_DIR, profile names and listener addresses.
            // Tests may override via PHAROS_TEST_DAEMON_LOCK so a developer
            // daemon holding the production lock does not fail the suite.
            let override_path = std::env::var_os("PHAROS_TEST_DAEMON_LOCK");
            let path = override_path
                .as_ref()
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("/tmp/me.pai.pharos.daemon.lock"));
            let path = path.as_path();
            let new = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o644)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path);
            let file = match new {
                Ok(file) => {
                    // Public empty coordination file, no identity or secrets.
                    // Other OS users need only read access to take flock.
                    file.set_permissions(Permissions::from_mode(0o644))?;
                    file
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(path)?,
                Err(error) => return Err(error),
            };
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(io::Error::other("invalid Pharos daemon lock file"));
            }
            match file.try_lock() {
                Ok(()) => Ok(Self { _file: file }),
                Err(TryLockError::WouldBlock) => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Pharos daemon is already running on this machine; connect to the existing daemon",
                )),
                Err(TryLockError::Error(error)) => Err(error),
            }
        }
        #[cfg(windows)]
        {
            use std::{
                hash::{Hash, Hasher},
                os::windows::io::FromRawHandle,
            };
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CreateMutexW(
                    attributes: *const std::ffi::c_void,
                    initial_owner: i32,
                    name: *const u16,
                ) -> *mut std::ffi::c_void;
                fn GetLastError() -> u32;
                fn SetLastError(code: u32);
            }
            // The object's existence is the lease. We never take thread-affine
            // mutex ownership: async runtimes may move the handle across threads.
            // Global scope fences all login sessions; default token ACLs and a
            // non-inheritable handle prevent another user from taking ownership.
            let name = match std::env::var_os("PHAROS_TEST_DAEMON_LOCK") {
                Some(path) => {
                    let mut hash = std::collections::hash_map::DefaultHasher::new();
                    path.hash(&mut hash);
                    format!("Global\\me.pai.pharos.daemon.test.{:016x}", hash.finish())
                }
                None => "Global\\me.pai.pharos.daemon".to_owned(),
            };
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // SAFETY: null attributes select the current token's default ACL,
            // FALSE creates an unowned mutex; wide is a terminated UTF-16 name.
            let (raw, error) = unsafe {
                SetLastError(0);
                let raw = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
                (raw, GetLastError())
            };
            if raw.is_null() {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            // SAFETY: this successful CreateMutexW returned a new owned handle.
            let handle = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) };
            if error == 183 {
                // ERROR_ALREADY_EXISTS
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Pharos daemon is already running on this machine; connect to the existing daemon",
                ));
            }
            Ok(Self { _handle: handle })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Pharos daemon requires Unix host locking",
            ))
        }
    }
}
