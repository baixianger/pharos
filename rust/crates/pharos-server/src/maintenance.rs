//! Process-lifetime maintenance lease for a single server data root.
//! Older server binaries do not participate; operators must stop them first.
use crate::{Error, Result, TenantRuntime};
use std::os::{
    fd::AsRawFd,
    unix::fs::{MetadataExt, OpenOptionsExt},
};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

struct Lease {
    file: File,
    name: &'static str,
    root: PathBuf,
    root_device: u64,
    root_inode: u64,
    device: u64,
    inode: u64,
}
impl Lease {
    fn acquire(root: &Path, exclusive: bool) -> Result<Self> {
        Self::acquire_named(root, exclusive, ".maintenance.lock")
    }
    fn acquire_named(root: &Path, exclusive: bool, name: &'static str) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::InvalidPath);
        }
        crate::directory(root)?;
        let root = root.canonicalize()?;
        let dir = fs::symlink_metadata(&root)?;
        if dir.uid() != unsafe { libc::geteuid() } {
            return Err(Error::InvalidPath);
        }
        let path = root.join(name);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
        {
            return Err(Error::InvalidPath);
        }
        let flags = if exclusive {
            libc::LOCK_EX
        } else {
            libc::LOCK_SH
        } | libc::LOCK_NB;
        if unsafe { libc::flock(file.as_raw_fd(), flags) } != 0 {
            return Err(Error::Conflict);
        }
        let lease = Self {
            file,
            name,
            root,
            root_device: dir.dev(),
            root_inode: dir.ino(),
            device: meta.dev(),
            inode: meta.ino(),
        };
        if !lease.valid() {
            return Err(Error::InvalidPath);
        }
        Ok(lease)
    }
    fn valid(&self) -> bool {
        let Ok(root) = fs::symlink_metadata(&self.root) else {
            return false;
        };
        let Ok(path) = fs::symlink_metadata(self.root.join(self.name)) else {
            return false;
        };
        let Ok(file) = self.file.metadata() else {
            return false;
        };
        root.is_dir()
            && root.uid() == unsafe { libc::geteuid() }
            && root.mode() & 0o077 == 0
            && root.dev() == self.root_device
            && root.ino() == self.root_inode
            && path.is_file()
            && path.nlink() == 1
            && path.dev() == self.device
            && path.ino() == self.inode
            && file.dev() == self.device
            && file.ino() == self.inode
            && path.uid() == unsafe { libc::geteuid() }
            && path.mode() & 0o077 == 0
    }
    fn valid_for(&self, runtime: &TenantRuntime) -> bool {
        self.valid() && runtime.root == self.root.join("catalog")
    }
}
pub struct HostLease(Lease);

/// Exclusive owner of the volatile Native Human Board service for one root.
/// The file descriptor must be retained by every active blocking operation.
pub struct NativeHumanExclusiveLease {
    host: HostLease,
    exclusive: Lease,
}
impl NativeHumanExclusiveLease {
    pub fn acquire(root: &Path) -> Result<Self> {
        let host = HostLease::acquire(root)?;
        let exclusive = Lease::acquire_named(root, true, ".native-human.lock")?;
        Ok(Self { host, exclusive })
    }
    pub fn valid_for(&self, runtime: &TenantRuntime) -> bool {
        self.host.valid_for(runtime) && self.exclusive.valid_for(runtime)
    }
}
impl HostLease {
    /// Bind a checked capability to this lease's canonical owned root.
    pub(crate) fn valid_for_root(&self, root: &Path) -> bool {
        root.is_absolute() && self.0.valid() && root.canonicalize().is_ok_and(|p| p == self.0.root)
    }
    pub fn acquire(root: &Path) -> Result<Self> {
        Ok(Self(Lease::acquire(root, false)?))
    }
    pub fn valid_for(&self, runtime: &TenantRuntime) -> bool {
        self.0.valid_for(runtime)
    }
}
pub struct ExclusiveMaintenanceLease(Lease);
impl ExclusiveMaintenanceLease {
    /// Tie a PostgreSQL offline operation to the actual owned Host root.
    pub fn valid_for_root(&self, root: &Path) -> bool {
        root.is_absolute() && self.0.valid() && root.canonicalize().is_ok_and(|p| p == self.0.root)
    }
    pub fn acquire(root: &Path) -> Result<Self> {
        Ok(Self(Lease::acquire(root, true)?))
    }
    pub fn valid_for(&self, runtime: &TenantRuntime) -> bool {
        self.0.valid_for(runtime)
    }
}
