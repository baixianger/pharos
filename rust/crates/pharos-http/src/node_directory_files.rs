//! Fixed private directory for owner-approved hosted Session mappings.
use std::path::Path;

pub(crate) fn valid_ref(value: &str) -> bool {
    value.len() == 48
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

#[cfg(unix)]
mod native {
    use super::{Path, valid_ref};
    use std::{
        ffi::CString,
        fs::File,
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::MetadataExt,
        },
    };

    pub(crate) struct Directory(File);
    impl Directory {
        pub(crate) fn open(path: &Path) -> Result<Self, &'static str> {
            if !path.is_absolute() {
                return Err("mapping directory must be absolute");
            }
            use std::os::unix::ffi::OsStrExt;
            let p = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| "invalid mapping directory")?;
            let fd = unsafe {
                libc::open(
                    p.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err("cannot open mapping directory");
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let m = file
                .metadata()
                .map_err(|_| "cannot inspect mapping directory")?;
            if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
                return Err("insecure mapping directory");
            }
            Ok(Self(file))
        }
        pub(crate) fn read(&self, reference: &str) -> Result<Vec<u8>, &'static str> {
            if !valid_ref(reference) {
                return Err("invalid mapping reference");
            }
            let name = CString::new(reference).map_err(|_| "invalid mapping reference")?;
            let fd = unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err("cannot read mapping");
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let m = file.metadata().map_err(|_| "cannot inspect mapping")?;
            if !m.is_file()
                || m.uid() != unsafe { libc::geteuid() }
                || m.mode() & 0o077 != 0
                || m.nlink() != 1
                || m.len() > 65536
            {
                return Err("insecure mapping");
            }
            let mut bytes = Vec::new();
            file.take(65537)
                .read_to_end(&mut bytes)
                .map_err(|_| "cannot read mapping")?;
            if bytes.len() > 65536 {
                return Err("mapping too large");
            }
            Ok(bytes)
        }
        pub(crate) fn lock(&self) -> Result<File, &'static str> {
            let name = CString::new(".lock").unwrap();
            let fd = unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err("cannot open mapping lock");
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let m = file.metadata().map_err(|_| "cannot inspect mapping lock")?;
            if !m.is_file()
                || m.uid() != unsafe { libc::geteuid() }
                || m.mode() & 0o077 != 0
                || m.nlink() != 1
            {
                return Err("insecure mapping lock");
            }
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err("cannot lock mappings");
            }
            Ok(file)
        }
        pub(crate) fn create(&self, reference: &str, bytes: &[u8]) -> Result<(), &'static str> {
            if !valid_ref(reference) || bytes.len() > 65536 {
                return Err("invalid mapping");
            }
            let name = CString::new(reference).map_err(|_| "invalid mapping")?;
            let fd = unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err("cannot create mapping");
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .and_then(|_| self.0.sync_all())
                .map_err(|_| "cannot persist mapping")
        }
        pub(crate) fn replace(
            &self,
            reference: &str,
            expected: &[u8],
            replacement: &[u8],
        ) -> Result<(), &'static str> {
            if self.read(reference)? != expected {
                return Err("mapping changed");
            }
            let mut random = [0u8; 16];
            File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut random))
                .map_err(|_| "cannot create mapping update")?;
            let temp = format!(
                ".update-{}",
                random
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            let name = CString::new(reference).map_err(|_| "invalid mapping")?;
            let temporary = CString::new(temp).unwrap();
            let fd = unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    temporary.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err("cannot create mapping update");
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            let result = file
                .write_all(replacement)
                .and_then(|_| file.sync_all())
                .map_err(|_| "cannot persist mapping update")
                .and_then(|_| {
                    if self.read(reference)? != expected {
                        return Err("mapping changed");
                    }
                    if unsafe {
                        libc::renameat(
                            self.0.as_raw_fd(),
                            temporary.as_ptr(),
                            self.0.as_raw_fd(),
                            name.as_ptr(),
                        )
                    } != 0
                    {
                        return Err("cannot replace mapping");
                    }
                    self.0
                        .sync_all()
                        .map_err(|_| "cannot sync mapping directory")
                });
            if result.is_err() {
                unsafe {
                    libc::unlinkat(self.0.as_raw_fd(), temporary.as_ptr(), 0);
                }
            }
            result
        }
    }
}

#[cfg(windows)]
mod native {
    use super::{Path, valid_ref};
    use pharos_platform::PrivateDirectory;
    use std::{
        fs::File,
        io::{Read, Write},
    };

    pub(crate) struct Directory(PrivateDirectory);
    impl Directory {
        pub(crate) fn open(path: &Path) -> Result<Self, &'static str> {
            if !path.is_absolute() {
                return Err("mapping directory must be absolute");
            }
            PrivateDirectory::open(path)
                .map(Self)
                .map_err(|_| "insecure mapping directory")
        }
        pub(crate) fn read(&self, reference: &str) -> Result<Vec<u8>, &'static str> {
            if !valid_ref(reference) {
                return Err("invalid mapping reference");
            }
            let file = self
                .0
                .open_file(reference, false)
                .map_err(|_| "cannot read mapping")?;
            if file.metadata().map_err(|_| "cannot inspect mapping")?.len() > 65536 {
                return Err("insecure mapping");
            }
            let mut bytes = Vec::new();
            file.take(65537)
                .read_to_end(&mut bytes)
                .map_err(|_| "cannot read mapping")?;
            if bytes.len() > 65536 {
                return Err("mapping too large");
            }
            Ok(bytes)
        }
        pub(crate) fn lock(&self) -> Result<File, &'static str> {
            let file = self
                .0
                .lock_file(".lock")
                .map_err(|_| "cannot open mapping lock")?;
            file.lock().map_err(|_| "cannot lock mappings")?;
            Ok(file)
        }
        pub(crate) fn create(&self, reference: &str, bytes: &[u8]) -> Result<(), &'static str> {
            if !valid_ref(reference) || bytes.len() > 65536 {
                return Err("invalid mapping");
            }
            let mut file = self
                .0
                .create_file(reference)
                .map_err(|_| "cannot create mapping")?;
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| "cannot persist mapping")
        }
        pub(crate) fn replace(
            &self,
            reference: &str,
            expected: &[u8],
            replacement: &[u8],
        ) -> Result<(), &'static str> {
            if !valid_ref(reference) || replacement.len() > 65536 {
                return Err("invalid mapping");
            }
            if self.read(reference)? != expected {
                return Err("mapping changed");
            }
            let name = format!(".update-{}", uuid::Uuid::new_v4().simple());
            let mut file = self
                .0
                .create_file(&name)
                .map_err(|_| "cannot create mapping update")?;
            let result = (|| {
                file.write_all(replacement)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| "cannot persist mapping update")?;
                if self.read(reference)? != expected {
                    return Err("mapping changed");
                }
                self.0
                    .rename_replace(&file, reference)
                    .map_err(|_| "cannot replace mapping")
            })();
            if result.is_err() {
                let _ = self.0.remove_file(&file);
            }
            result
        }
    }
}

pub(crate) use native::Directory;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn held_directory_cas_and_unsafe_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("mappings");
        pharos_platform::create_private_dir(&root).unwrap();
        let dir = Directory::open(&root).unwrap();
        let id = "a".repeat(48);
        let lock = dir.lock().unwrap();
        dir.create(&id, b"first").unwrap();
        dir.replace(&id, b"first", b"revoked").unwrap();
        assert!(dir.replace(&id, b"first", b"stale").is_err());
        assert_eq!(dir.read(&id).unwrap(), b"revoked");
        assert!(dir.read("../device").is_err());
        assert!(std::fs::rename(&root, tmp.path().join("moved")).is_err());
        let other = "b".repeat(48);
        std::fs::hard_link(root.join(&id), root.join(&other)).unwrap();
        assert!(dir.read(&id).is_err());
        assert!(dir.read(&other).is_err());
        drop(lock);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn independent_mappings_compare_and_swap_and_reject_unsafe_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("mappings");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let directory = Directory::open(&root).unwrap();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let _lock = directory.lock().unwrap();
        directory.create(a, b"first").unwrap();
        directory.create(b, b"second").unwrap();
        directory.replace(a, b"first", b"revoked").unwrap();
        assert!(directory.replace(a, b"first", b"stale").is_err());
        assert_eq!(directory.read(a).unwrap(), b"revoked");
        assert_eq!(directory.read(b).unwrap(), b"second");
        assert!(directory.read("../device").is_err());
        let c = "cccccccccccccccccccccccccccccccccccccccccccccccc";
        symlink(root.join(a), root.join(c)).unwrap();
        assert!(directory.read(c).is_err());
        let d = "dddddddddddddddddddddddddddddddddddddddddddddddd";
        std::fs::hard_link(root.join(b), root.join(d)).unwrap();
        assert!(directory.read(d).is_err());
        assert!(directory.read(b).is_err());
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Directory::open(&root).is_err());
    }
}
