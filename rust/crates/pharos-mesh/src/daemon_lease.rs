//! One production daemon per OS host, regardless of profile, user or port.
//! Never unlink the lock file: replacing its inode would allow split ownership.
use std::fs::File;
use std::io;

pub struct HostDaemonLease {
    _file: File,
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
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Pharos daemon requires Unix host locking",
            ))
        }
    }
}
