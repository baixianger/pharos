//! Descriptor-anchored access for the two Node directory operations.
#[cfg(unix)]
mod unix {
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
    fn walk(
        root: &Path,
        target: &Path,
        create: bool,
        hook: impl FnOnce(),
    ) -> io::Result<(File, bool)> {
        let relative = target.strip_prefix(root).map_err(|_| {
            io::Error::new(io::ErrorKind::PermissionDenied, "outside authorized root")
        })?;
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
    pub(crate) fn create(root: &Path, target: &Path) -> io::Result<bool> {
        walk(root, target, true, || {}).map(|(_, created)| created)
    }
    pub(crate) fn browse(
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
}

#[cfg(unix)]
pub(super) use unix::{browse, create};

#[cfg(windows)]
mod windows {
    use std::{
        ffi::{OsStr, OsString},
        fs::{File, OpenOptions},
        io,
        mem::{offset_of, size_of},
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt},
            io::{AsRawHandle, FromRawHandle},
        },
        path::{Component, Path, PathBuf},
        ptr,
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                NtCreateFile, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
                FILE_SYNCHRONOUS_IO_NONALERT,
            },
        },
        Win32::{
            Foundation::{
                RtlNtStatusToDosError, ERROR_NO_MORE_FILES, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
            },
            Storage::FileSystem::{
                FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
                GetFileInformationByHandleEx, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_DIRECTORY,
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY,
                FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                FILE_TRAVERSE, SYNCHRONIZE,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    fn checked_dir(file: File) -> io::Result<File> {
        let attr = file.metadata()?.file_attributes();
        if attr & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attr & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "reparse point or non-directory",
            ));
        }
        Ok(file)
    }
    // NtCreateFile's RootDirectory anchors both opens and creates to the held
    // parent handle. FILE_OPEN_REPARSE_POINT plus handle metadata rejects all
    // reparse points, not just symbolic links.
    fn relative(parent: &File, part: &OsStr, access: u32, disposition: u32) -> io::Result<File> {
        let mut wide: Vec<u16> = part.encode_wide().collect();
        if wide.is_empty()
            || wide.contains(&0)
            || wide.contains(&(b':' as u16))
            || wide.len() > (u16::MAX as usize / 2)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid path component",
            ));
        }
        let length = (wide.len() * 2) as u16;
        let mut name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: wide.as_mut_ptr(),
        };
        let attrs = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle().cast(),
            ObjectName: &mut name,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: ptr::null_mut(),
            SecurityQualityOfService: ptr::null_mut(),
        };
        let mut status: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
        let mut handle = ptr::null_mut();
        let result = unsafe {
            NtCreateFile(
                &mut handle,
                access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                &attrs,
                &mut status,
                ptr::null(),
                FILE_ATTRIBUTE_DIRECTORY,
                SHARE,
                disposition,
                FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { RtlNtStatusToDosError(result) } as i32,
            ));
        }
        checked_dir(unsafe { File::from_raw_handle(handle.cast()) })
    }
    fn walk(
        root: &Path,
        target: &Path,
        create: bool,
        list: bool,
        hook: impl FnOnce(),
    ) -> io::Result<(File, bool)> {
        let relative_path = target.strip_prefix(root).map_err(|_| {
            io::Error::new(io::ErrorKind::PermissionDenied, "outside authorized root")
        })?;
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "root is not absolute",
            ));
        }
        let mut components = root.components().peekable();
        let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) =
            (components.next(), components.next())
        else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid root"));
        };
        let mut volume = PathBuf::from(prefix.as_os_str());
        volume.push("\\");
        let target_empty = relative_path.components().next().is_none();
        let access =
            |last: bool| FILE_TRAVERSE | if list && last { FILE_LIST_DIRECTORY } else { 0 };
        let open_volume = |access| {
            checked_dir(
                OpenOptions::new()
                    .access_mode(access | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
                    .share_mode(SHARE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&volume)?,
            )
        };
        let mut dir = open_volume(if components.peek().is_none() {
            access(target_empty)
        } else {
            FILE_TRAVERSE
        })?;
        // Retain the previous handle so a parent can be reopened with create
        // rights only when a child is actually missing. Verify its identity
        // before use, because its name could have been replaced meanwhile.
        let mut previous: Option<(File, OsString)> = None;
        while let Some(part) = components.next() {
            let Component::Normal(part) = part else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid root"));
            };
            let root_access = if components.peek().is_none() {
                access(target_empty)
            } else {
                FILE_TRAVERSE
            };
            let next = relative(&dir, part, root_access, FILE_OPEN)?;
            previous = Some((dir, part.to_os_string()));
            dir = next;
        }
        hook();
        let mut created = false;
        let mut remaining = relative_path.components().peekable();
        while let Some(component) = remaining.next() {
            let Component::Normal(part) = component else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid path component",
                ));
            };
            let child_access = access(remaining.peek().is_none());
            let next = match relative(&dir, part, child_access, FILE_OPEN) {
                Ok(next) => next,
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    let writable = match &previous {
                        Some((parent, name)) => relative(
                            parent,
                            name,
                            FILE_TRAVERSE | FILE_ADD_SUBDIRECTORY,
                            FILE_OPEN,
                        )?,
                        None => open_volume(FILE_TRAVERSE | FILE_ADD_SUBDIRECTORY)?,
                    };
                    if !pharos_platform::same_file_identity(&dir, &writable)? {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "directory replaced",
                        ));
                    }
                    match relative(&writable, part, child_access, FILE_CREATE) {
                        Ok(next) => {
                            created = true;
                            next
                        }
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                            relative(&dir, part, child_access, FILE_OPEN)?
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            };
            previous = Some((dir, part.to_os_string()));
            dir = next;
        }
        Ok((dir, created))
    }
    pub(crate) fn create(root: &Path, target: &Path) -> io::Result<bool> {
        walk(root, target, true, false, || {}).map(|(_, made)| made)
    }
    pub(crate) fn browse(
        root: &Path,
        target: &Path,
    ) -> io::Result<Vec<(String, &'static str, String)>> {
        let (dir, _) = walk(root, target, false, true, || {})?;
        let mut result = Vec::new();
        // u64 backing ensures alignment for the Windows directory record.
        let mut storage = vec![0u64; 8192];
        let mut first = true;
        loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    dir.as_raw_handle().cast(),
                    if first {
                        FileIdBothDirectoryRestartInfo
                    } else {
                        FileIdBothDirectoryInfo
                    },
                    storage.as_mut_ptr().cast(),
                    (storage.len() * 8) as u32,
                )
            };
            first = false;
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(error);
            }
            let bytes = unsafe {
                std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), storage.len() * 8)
            };
            let mut offset = 0usize;
            loop {
                let header = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if offset
                    .checked_add(size_of::<FILE_ID_BOTH_DIR_INFO>())
                    .filter(|end| *end <= bytes.len())
                    .is_none()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid directory record",
                    ));
                }
                let record = unsafe {
                    ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<FILE_ID_BOTH_DIR_INFO>())
                };
                let name_len = record.FileNameLength as usize;
                if name_len % 2 != 0
                    || offset
                        .checked_add(header)
                        .and_then(|v| v.checked_add(name_len))
                        .filter(|end| *end <= bytes.len())
                        .is_none()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid directory name",
                    ));
                }
                if record.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                    let name_bytes = &bytes[offset + header..offset + header + name_len];
                    let wide: Vec<u16> = name_bytes
                        .chunks_exact(2)
                        .map(|p| u16::from_ne_bytes([p[0], p[1]]))
                        .collect();
                    let name = OsString::from_wide(&wide);
                    if name != "." && name != ".." {
                        let kind = if record.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                            "dir"
                        } else {
                            "file"
                        };
                        result.push((
                            name.to_string_lossy().into_owned(),
                            kind,
                            target.join(&name).to_string_lossy().into_owned(),
                        ));
                    }
                }
                if record.NextEntryOffset == 0 {
                    break;
                }
                let step = record.NextEntryOffset as usize;
                if step < header
                    || offset
                        .checked_add(step)
                        .filter(|end| *end < bytes.len())
                        .is_none()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid directory offset",
                    ));
                }
                offset += step;
            }
        }
        Ok(result)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn creates_and_lists_within_authorized_root() {
            let tmp = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(tmp.path()).unwrap();
            std::fs::write(root.join("file"), b"content").unwrap();
            assert!(create(&root, &root.join("one/two")).unwrap());
            assert!(!create(&root, &root.join("one/two")).unwrap());
            let names: Vec<_> = browse(&root, &root)
                .unwrap()
                .into_iter()
                .map(|item| item.0)
                .collect();
            assert!(names.contains(&"one".to_string()));
            assert!(names.contains(&"file".to_string()));
            assert!(create(&root, &root.join("../escape")).is_err());
        }

        #[test]
        fn refuses_junction_swapped_after_root_open() {
            let tmp = tempfile::tempdir().unwrap();
            let base = std::fs::canonicalize(tmp.path()).unwrap();
            let root = base.join("root");
            let outside = base.join("outside");
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(&outside).unwrap();
            std::fs::create_dir(root.join("victim")).unwrap();
            let result = walk(&root, &root.join("victim/new"), true, false, || {
                std::fs::rename(root.join("victim"), root.join("old")).unwrap();
                let status = std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(root.join("victim"))
                    .arg(&outside)
                    .status()
                    .unwrap();
                assert!(
                    status.success(),
                    "junction creation must succeed for this test"
                );
            });
            assert!(result.is_err());
            assert!(!outside.join("new").exists());
            assert!(!browse(&root, &root)
                .unwrap()
                .iter()
                .any(|entry| entry.0 == "victim"));
            std::fs::remove_dir(root.join("victim")).unwrap();
        }
    }
}
#[cfg(windows)]
pub(super) use windows::{browse, create};
