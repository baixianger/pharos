//! Descriptor-anchored access for the two Node directory operations.
use std::{
    ffi::{CStr, CString},
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path},
};

fn name(value: &std::ffi::OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path component"))
}
// Traversal needs search permission, not directory read permission. Only the
// final browse descriptor is opened for reading (O_PATH is Linux's equivalent).
#[cfg(target_os = "linux")]
const SEARCH: libc::c_int = libc::O_PATH;
#[cfg(target_os = "macos")]
const SEARCH: libc::c_int = libc::O_SEARCH;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const SEARCH: libc::c_int = libc::O_RDONLY;
fn open_dir(parent: &File, component: &std::ffi::OsStr, readable: bool) -> io::Result<File> {
    let name = name(component)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            (if readable { libc::O_RDONLY } else { SEARCH })
                | libc::O_DIRECTORY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn root_fd(root: &Path) -> io::Result<File> {
    if !root.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "root is not absolute",
        ));
    }
    let mut dir = File::open("/")?;
    for component in root.components() {
        match component {
            Component::RootDir => (),
            Component::Normal(part) => dir = open_dir(&dir, part, false)?,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid root")),
        }
    }
    Ok(dir)
}
fn walk(root: &Path, target: &Path, create: bool, hook: impl FnOnce()) -> io::Result<(File, bool)> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "outside authorized root"))?;
    let mut dir = root_fd(root)?;
    hook();
    let mut created = false;
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid path component",
            ));
        };
        match open_dir(&dir, part, false) {
            Ok(next) => dir = next,
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                let cpart = name(part)?;
                let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), cpart.as_ptr(), 0o755) };
                if rc == 0 {
                    created = true;
                } else {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
                dir = open_dir(&dir, part, false)?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok((dir, created))
}
pub(super) fn create(root: &Path, target: &Path) -> io::Result<bool> {
    walk(root, target, true, || {}).map(|(_, created)| created)
}
pub(super) fn browse(
    root: &Path,
    target: &Path,
) -> io::Result<Vec<(String, &'static str, String)>> {
    browse_with_hook(root, target, || {})
}
fn browse_with_hook(
    root: &Path,
    target: &Path,
    hook: impl FnOnce(),
) -> io::Result<Vec<(String, &'static str, String)>> {
    let (anchor, _) = walk(root, target, false, hook)?;
    let dir = open_dir(&anchor, std::ffi::OsStr::new("."), true)?;
    let copy = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    let stream = unsafe { libc::fdopendir(copy) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        unsafe {
            libc::close(copy);
        }
        return Err(error);
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let stream = Dir(stream);
    let mut entries = Vec::new();
    loop {
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(0) {
                return Err(error);
            }
            break;
        }
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        let Ok(name) = CString::new(bytes) else {
            continue;
        };
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            continue;
        }
        let mode = stat.st_mode & libc::S_IFMT;
        // Do not display symlinks: their target can change after enumeration.
        if mode == libc::S_IFLNK {
            continue;
        }
        let kind = if mode == libc::S_IFDIR {
            "dir"
        } else if mode == libc::S_IFREG {
            "file"
        } else {
            "other"
        };
        let part = std::ffi::OsStr::from_bytes(bytes);
        entries.push((
            part.to_string_lossy().into_owned(),
            kind,
            target.join(part).to_string_lossy().into_owned(),
        ));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn browse_refuses_swapped_directory_after_root_open() {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir(root.join("victim")).unwrap();
        std::fs::write(outside.join("sentinel"), b"x").unwrap();
        let result = browse_with_hook(&root, &root.join("victim"), || {
            std::fs::rename(root.join("victim"), root.join("old")).unwrap();
            symlink(&outside, root.join("victim")).unwrap();
        });
        assert!(result.is_err());
    }
    #[test]
    fn create_refuses_swapped_ancestor_after_root_open() {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir(root.join("victim")).unwrap();
        let result = walk(&root, &root.join("victim/new"), true, || {
            std::fs::rename(root.join("victim"), root.join("old")).unwrap();
            symlink(&outside, root.join("victim")).unwrap();
        });
        assert!(result.is_err());
        assert!(!outside.join("new").exists());
    }
    #[test]
    fn searchable_parent_does_not_require_read_permission() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path())
            .unwrap()
            .join("search-only");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o300)).unwrap();
        let created = create(&root, &root.join("child"));
        let browsed = browse(&root, &root.join("child"));
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(created.unwrap());
        assert!(browsed.unwrap().is_empty());
    }
    #[test]
    fn normal_browse_and_create_skip_symlink_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let root = base.as_path();
        std::fs::write(root.join("file"), b"x").unwrap();
        symlink(root.join("file"), root.join("alias")).unwrap();
        assert!(create(root, &root.join("a/b")).unwrap());
        assert!(!create(root, &root.join("a/b")).unwrap());
        let names: Vec<_> = browse(root, root)
            .unwrap()
            .into_iter()
            .map(|e| e.0)
            .collect();
        assert!(names.contains(&"file".into()));
        assert!(names.contains(&"a".into()));
        assert!(!names.contains(&"alias".into()));
    }
}
