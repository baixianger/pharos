use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, GENERIC_READ, GENERIC_WRITE,
        INVALID_HANDLE_VALUE, LocalFree,
    },
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "state must be private and owned by this user",
    )
}
fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut result: Vec<_> = value.encode_wide().collect();
    if result.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in state path",
        ));
    }
    result.push(0);
    Ok(result)
}
fn state_path(path: &Path) -> io::Result<PathBuf> {
    // Validate the supplied spelling before Windows absolute-path conversion
    // can normalize trailing dots or spaces into a different filename.
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => match prefix.kind() {
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_) => {}
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "state requires a local disk path",
                    ));
                }
            },
            Component::RootDir => {}
            Component::Normal(name) => {
                let units: Vec<_> = name.encode_wide().collect();
                // Win32 also resolves device names when an extension is present.
                // Reject them before attempting to open a device as state.
                let base = name.to_string_lossy();
                let base = base.split('.').next().unwrap_or("").to_uppercase();
                let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
                    base.strip_prefix(prefix).is_some_and(|suffix| {
                        matches!(
                            suffix,
                            "0" | "1"
                                | "2"
                                | "3"
                                | "4"
                                | "5"
                                | "6"
                                | "7"
                                | "8"
                                | "9"
                                | "¹"
                                | "²"
                                | "³"
                        )
                    })
                });
                if units
                    .iter()
                    .any(|c| *c < 32 || matches!(*c, 34 | 42 | 58 | 60 | 62 | 63 | 124))
                    || matches!(units.last(), Some(32 | 46))
                    || matches!(
                        base.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    || numbered_device
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "ambiguous state path",
                    ));
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "non-normal state path",
                ));
            }
        }
    }
    let absolute = std::path::absolute(path)?;
    if !matches!(absolute.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "state requires a local disk path",
        ));
    }
    Ok(absolute)
}
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn sid_string(sid: PSID) -> io::Result<String> {
    let mut raw = ptr::null_mut();
    // SAFETY: all callers pass a SID in an owned token/descriptor returned by Windows.
    if sid.is_null() || unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _owned = Local(raw.cast());
    let mut length = 0;
    // SAFETY: successful conversion returns a valid NUL-terminated local allocation.
    while unsafe { *raw.add(length) } != 0 {
        length += 1;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(raw, length) }).map_err(|_| denied())
}
fn current_sid() -> io::Result<String> {
    let mut raw = ptr::null_mut();
    // SAFETY: a pseudo current-process handle needs no closing; the returned token does.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut needed = 0;
    let result = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if result != 0
        || io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
        || needed < size_of::<TOKEN_USER>() as u32
        || needed > 65536
    {
        return Err(denied());
    }
    // usize alignment covers TOKEN_USER, unlike a nominally byte-aligned buffer.
    let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}
struct PrivateDescriptor(Local);
impl PrivateDescriptor {
    fn new() -> io::Result<Self> {
        let sid = current_sid()?;
        // Protected DACL: current user plus the OS's privileged administrators.
        // Explicit owner avoids an elevated token assigning Administrators as owner.
        let text = format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        let text = wide(OsStr::new(&text))?;
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Local(descriptor)))
    }
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}
fn check_acl(file: &File) -> io::Result<()> {
    let (mut owner, mut dacl, mut descriptor) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: the live file handle has READ_CONTROL; Windows owns the returned
    // descriptor allocation and all pointers within it until LocalFree below.
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let _owned = Local(descriptor);
    let sid = current_sid()?;
    if owner.is_null() || dacl.is_null() || sid_string(owner)? != sid {
        return Err(denied());
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe {
        GetAclInformation(
            dacl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    for index in 0..info.AceCount {
        let mut raw = ptr::null_mut();
        if unsafe { GetAce(dacl, index, &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        match header.AceType {
            1 => continue,             // ACCESS_DENIED_ACE_TYPE cannot grant access.
            0 => {}                    // ACCESS_ALLOWED_ACE_TYPE
            _ => return Err(denied()), // Do not guess at object/callback grants.
        }
        if usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(denied());
        }
        let allow = raw.cast::<ACCESS_ALLOWED_ACE>();
        let allowed_sid = unsafe { ptr::addr_of_mut!((*allow).SidStart).cast() };
        if unsafe { IsValidSid(allowed_sid) } == 0 {
            return Err(denied());
        }
        if unsafe { GetLengthSid(allowed_sid) } as usize > usize::from(header.AceSize) - 8 {
            return Err(denied());
        }
        let allowed = sid_string(allowed_sid)?;
        if allowed != sid && allowed != "S-1-5-18" && allowed != "S-1-5-32-544" {
            return Err(denied());
        }
    }
    Ok(())
}
pub(super) fn verify(file: &File, directory: bool) -> io::Result<()> {
    let m = file.metadata()?;
    if m.is_dir() != directory
        || (!directory && !m.is_file())
        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(denied());
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !directory && info.nNumberOfLinks != 1 {
        return Err(denied());
    }
    check_acl(file)
}
pub(super) fn verify_private_dir(path: &Path) -> io::Result<()> {
    let path = state_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    verify(&file, true)
}
pub(super) fn create_new_private_dir(path: &Path) -> io::Result<()> {
    let path = state_path(path)?;
    let descriptor = PrivateDescriptor::new()?;
    let attributes = descriptor.attributes();
    let name = wide(path.as_os_str())?;
    // SAFETY: the name and descriptor remain live for the atomic creation call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    verify_private_dir(&path)
}
pub(super) fn create_private_dir(path: &Path) -> io::Result<()> {
    let path = state_path(path)?;
    let descriptor = PrivateDescriptor::new()?;
    let attributes = descriptor.attributes();
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match component {
            Component::Prefix(_) | Component::RootDir => continue,
            Component::Normal(_) => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "non-normal state path",
                ));
            }
        }
        let name = wide(current.as_os_str())?;
        // SAFETY: descriptor/attributes/path stay live; newly created components
        // receive the private DACL atomically, before any credential can be written.
        if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
                return Err(error);
            }
        }
        let metadata = std::fs::symlink_metadata(&current)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
    }
    verify_private_dir(&path)
}
pub(super) fn open_private_file(path: &Path) -> io::Result<File> {
    let path = state_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    verify(&file, false)?;
    Ok(file)
}
pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
    let path = state_path(path)?;
    let descriptor = PrivateDescriptor::new()?;
    let attributes = descriptor.attributes();
    let name = wide(path.as_os_str())?;
    // SAFETY: all pointers stay live across this synchronous create-new call;
    // existing files and reparse points are never overwritten.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_handle(raw) };
    verify(&file, false)?;
    Ok(file)
}

/// Held private state directory. Names are single components, never paths.
/// Flushing a file before rename does not promise directory-entry durability
/// across power loss on Windows.
#[derive(Debug)]
pub struct PrivateDirectory(File);

/// A private file bound to its owning directory.
#[derive(Debug)]
pub struct PrivateFile<'a> {
    file: File,
    directory: &'a PrivateDirectory,
}
impl std::ops::Deref for PrivateFile<'_> {
    type Target = File;
    fn deref(&self) -> &File {
        &self.file
    }
}
impl std::io::Write for PrivateFile<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        std::io::Write::write(&mut self.file, data)
    }
    fn flush(&mut self) -> io::Result<()> {
        std::io::Write::flush(&mut self.file)
    }
}

impl PrivateDirectory {
    pub fn open(path: &Path) -> io::Result<Self> {
        use windows_sys::{
            Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
            Win32::{
                Foundation::{OBJ_CASE_INSENSITIVE, UNICODE_STRING},
                System::{IO::IO_STATUS_BLOCK, WindowsProgramming::RtlFreeUnicodeString},
            },
        };
        let path = state_path(path)?;
        let name = wide(path.as_os_str())?;
        let mut nt_name = UNICODE_STRING::default();
        let status = unsafe {
            nt::RtlDosPathNameToNtPathName_U_WithStatus(
                name.as_ptr(),
                &mut nt_name,
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if status < 0 {
            return Err(nt_error(status));
        }
        let attrs = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: ptr::null_mut(),
            ObjectName: &nt_name,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: ptr::null(),
            SecurityQualityOfService: ptr::null(),
        };
        let mut result = ptr::null_mut();
        let mut ios = IO_STATUS_BLOCK::default();
        let status = unsafe {
            nt::NtCreateFile(
                &mut result,
                GENERIC_READ | GENERIC_WRITE | SYNCHRONIZE,
                &attrs,
                &mut ios,
                ptr::null(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                nt::FILE_OPEN,
                nt::FILE_DIRECTORY_FILE
                    | nt::FILE_OPEN_REPARSE_POINT
                    | nt::FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        unsafe { RtlFreeUnicodeString(&mut nt_name) };
        if status < 0 {
            return Err(nt_error(status));
        }
        let file = unsafe { File::from_raw_handle(result) };
        verify(&file, true)?;
        Ok(Self(file))
    }

    fn open_relative(
        &self,
        name: &str,
        writable: bool,
        create: bool,
        lock: bool,
        deletable: bool,
    ) -> io::Result<File> {
        use windows_sys::{
            Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
            Win32::{
                Foundation::{OBJ_CASE_INSENSITIVE, UNICODE_STRING},
                System::IO::IO_STATUS_BLOCK,
            },
        };
        let mut name = component(name)?;
        let length = u16::try_from(name.len() * 2)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))?;
        let unicode = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: name.as_mut_ptr(),
        };
        let descriptor = if create {
            Some(PrivateDescriptor::new()?)
        } else {
            None
        };
        let attrs = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: self.0.as_raw_handle(),
            ObjectName: &unicode,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: descriptor.as_ref().map_or(ptr::null(), |d| d.0.0.cast()),
            SecurityQualityOfService: ptr::null(),
        };
        let mut result = ptr::null_mut();
        let mut ios = IO_STATUS_BLOCK::default();
        let access = GENERIC_READ
            | SYNCHRONIZE
            | if writable { GENERIC_WRITE } else { 0 }
            | if deletable { DELETE } else { 0 };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | if lock { 0 } else { FILE_SHARE_DELETE };
        let status = unsafe {
            nt::NtCreateFile(
                &mut result,
                access,
                &attrs,
                &mut ios,
                ptr::null(),
                FILE_ATTRIBUTE_NORMAL,
                share,
                if create {
                    nt::FILE_CREATE
                } else {
                    nt::FILE_OPEN
                },
                nt::FILE_NON_DIRECTORY_FILE
                    | nt::FILE_OPEN_REPARSE_POINT
                    | nt::FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(nt_error(status));
        }
        let file = unsafe { File::from_raw_handle(result) };
        verify(&file, false)?;
        Ok(file)
    }
    pub fn open_file(&self, name: &str, writable: bool) -> io::Result<File> {
        self.open_relative(name, writable, false, false, false)
    }
    pub fn create_file(&self, name: &str) -> io::Result<PrivateFile<'_>> {
        Ok(PrivateFile {
            file: self.open_relative(name, true, true, false, true)?,
            directory: self,
        })
    }
    /// Open an existing private file with deletion authority, bound to this directory.
    pub fn open_existing_deletable_file(&self, name: &str) -> io::Result<PrivateFile<'_>> {
        Ok(PrivateFile {
            file: self.open_relative(name, false, false, false, true)?,
            directory: self,
        })
    }
    /// Atomically create a private file and pin its identity until closed.
    pub fn create_pinned_file(&self, name: &str) -> io::Result<File> {
        self.open_relative(name, true, true, true, false)
    }
    /// Open an existing private file without delete sharing, pinning its identity.
    pub fn open_existing_pinned_file(&self, name: &str) -> io::Result<File> {
        self.open_relative(name, true, false, true, false)
    }
    pub fn lock_file(&self, name: &str) -> io::Result<File> {
        match self.open_relative(name, true, true, true, false) {
            Ok(file) => Ok(file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.open_relative(name, true, false, true, false)
            }
            Err(e) => Err(e),
        }
    }
    fn check_source(&self, source: &PrivateFile<'_>) -> io::Result<()> {
        if !std::ptr::eq(self, source.directory) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file belongs to another directory",
            ));
        }
        Ok(())
    }
    pub fn rename_replace(&self, source: &PrivateFile<'_>, name: &str) -> io::Result<()> {
        use windows_sys::{Wdk::Storage::FileSystem as nt, Win32::System::IO::IO_STATUS_BLOCK};
        self.check_source(source)?;
        verify(&source.file, false)?;
        let name = component(name)?;
        let offset = std::mem::offset_of!(nt::FILE_RENAME_INFORMATION, FileName);
        let size = (offset + name.len() * 2).max(size_of::<nt::FILE_RENAME_INFORMATION>());
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let info = buffer.as_mut_ptr().cast::<nt::FILE_RENAME_INFORMATION>();
        unsafe {
            (*info).Anonymous.ReplaceIfExists = true;
            (*info).RootDirectory = self.0.as_raw_handle();
            (*info).FileNameLength = (name.len() * 2) as u32;
            ptr::copy_nonoverlapping(
                name.as_ptr(),
                ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
                name.len(),
            );
            let mut ios = IO_STATUS_BLOCK::default();
            let status = nt::NtSetInformationFile(
                source.as_raw_handle(),
                &mut ios,
                info.cast(),
                size as u32,
                nt::FileRenameInformation,
            );
            if status < 0 {
                return Err(nt_error(status));
            }
        }
        Ok(())
    }
    pub fn remove_file(&self, source: &PrivateFile<'_>) -> io::Result<()> {
        self.check_source(source)?;
        verify(&source.file, false)?;
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        if unsafe {
            SetFileInformationByHandle(
                source.as_raw_handle(),
                FileDispositionInfo,
                (&info as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
fn nt_error(status: i32) -> io::Error {
    io::Error::from_raw_os_error(unsafe {
        windows_sys::Win32::Foundation::RtlNtStatusToDosError(status)
    } as i32)
}
fn component(name: &str) -> io::Result<Vec<u16>> {
    // Check the original spelling before absolute-path normalization can
    // discard a trailing dot or space and make two names indistinguishable.
    let units: Vec<u16> = OsStr::new(name).encode_wide().collect();
    if units.is_empty()
        || units.len() > 255
        || units.contains(&0)
        || matches!(units.last(), Some(32 | 46))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid file name",
        ));
    }
    let path = Path::new(name);
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Normal(_)))
        || parts.next().is_some()
        || name.contains(['/', '\\'])
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected one file name",
        ));
    }
    // Reuse the same Windows device, stream and ambiguity checks as state paths.
    state_path(&Path::new("C:\\").join(name))?;
    Ok(units)
}

pub(super) fn open_private_append(path: &Path) -> io::Result<File> {
    let path = state_path(path)?;
    let name = wide(path.as_os_str())?;
    let descriptor = PrivateDescriptor::new()?;
    let attributes = descriptor.attributes();
    loop {
        let open = |disposition, security| unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | FILE_APPEND_DATA,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                security,
                disposition,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        let raw = open(OPEN_EXISTING, ptr::null());
        let raw = if raw == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
            let created = open(CREATE_NEW, &attributes);
            if created == INVALID_HANDLE_VALUE {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(error);
            }
            created
        } else {
            raw
        };
        let file = unsafe { File::from_raw_handle(raw) };
        verify(&file, false)?;
        return Ok(file);
    }
}

/// Compare stable Windows file identities using volume serial and file index.
pub fn same_file_identity(a: &File, b: &File) -> io::Result<bool> {
    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    Ok(identity(a)? == identity(b)?)
}
