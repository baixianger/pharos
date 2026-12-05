//! Cross-process activity/upgrade exclusion for the local client.
//! This does not replace the daemon's installation/host lease.
use std::io;

pub struct ClientActivityLease {
    #[cfg(unix)]
    _file: std::fs::File,
}
pub struct ClientUpdateLease {
    #[cfg(unix)]
    _file: std::fs::File,
}

impl ClientActivityLease {
    /// A nonblocking shared lease, held for the complete modifying operation.
    pub fn acquire() -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                _file: lock(
                    std::path::Path::new("/tmp/me.pai.pharos.activity.lock"),
                    false,
                )?,
            })
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "client activity lock requires Unix",
            ))
        }
    }
}
impl ClientUpdateLease {
    /// A nonblocking exclusive lease; fails while activities or another update hold it.
    pub fn acquire() -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                _file: lock(
                    std::path::Path::new("/tmp/me.pai.pharos.activity.lock"),
                    true,
                )?,
            })
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "client update lock requires Unix",
            ))
        }
    }
}

#[cfg(unix)]
fn lock(path: &std::path::Path, exclusive: bool) -> io::Result<std::fs::File> {
    use std::{
        fs::{OpenOptions, Permissions},
        os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    };
    // Public, empty coordination inode. Never unlink it: that would permit two locks.
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => {
            file.set_permissions(Permissions::from_mode(0o644))?;
            file
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?,
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() != 0 || meta.mode() & 0o7777 != 0o644 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid client activity lock file",
        ));
    }
    let operation = if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    } | libc::LOCK_NB;
    // SAFETY: fd is an open, owned file handle; flock does not retain pointers.
    if unsafe { libc::flock(file.as_raw_fd(), operation) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::fs::symlink,
        process::{Command, Stdio},
    };

    #[test]
    fn subprocess_activity() {
        let Some(path) = std::env::var_os("PHAROS_TEST_CLIENT_ACTIVITY_PATH") else {
            return;
        };
        let _lease = lock(std::path::Path::new(&path), false).unwrap();
        println!("activity-held");
        std::io::stdout().flush().unwrap();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
    }
    #[test]
    fn independent_processes_exclude_updates_and_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("activity.lock");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "client_update::tests::subprocess_activity",
                "--nocapture",
            ])
            .env("PHAROS_TEST_CLIENT_ACTIVITY_PATH", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line.contains("activity-held") {
                break;
            }
        }
        let another = lock(&path, false).unwrap();
        assert_eq!(
            lock(&path, true).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(another);
        child.stdin.take().unwrap().write_all(b"release\n").unwrap();
        assert!(child.wait().unwrap().success());
        let update = lock(&path, true).unwrap();
        assert_eq!(
            lock(&path, false).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            lock(&path, true).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(update);
        assert!(lock(&path, false).is_ok());
        assert!(path.exists());
    }
    #[test]
    fn unsafe_symlink_and_hardlink_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, []).unwrap();
        let symlink_path = dir.path().join("symlink");
        symlink(&target, &symlink_path).unwrap();
        assert!(lock(&symlink_path, false).is_err());
        let hard = dir.path().join("hard");
        std::fs::hard_link(&target, &hard).unwrap();
        assert!(lock(&hard, false).is_err());
    }
}
