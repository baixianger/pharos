//! Windows process-tree ownership for an explicitly gated CLI wrapper.
//!
//! The wrapper must call `wait_for_gate` before starting its target and must
//! pass through its inherited standard handles, working directory and environment.
use std::{
    ffi::{OsStr, c_void},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    process::{Child, Command, ExitStatus},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, LocalFree, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForSingleObject},
};

#[repr(C)]
#[derive(Default)]
struct BasicLimits {
    process_time: i64,
    job_time: i64,
    flags: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    active_limit: u32,
    affinity: usize,
    priority: u32,
    scheduling: u32,
}
#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    basic: BasicLimits,
    io_counters: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process_memory: usize,
    peak_job_memory: usize,
}
#[repr(C)]
#[derive(Default)]
struct Accounting {
    times: [i64; 4],
    page_faults: u32,
    total: u32,
    active: u32,
    terminated: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        job: *mut c_void,
        class: i32,
        information: *const c_void,
        length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    fn TerminateJobObject(job: *mut c_void, code: u32) -> i32;
    fn QueryInformationJobObject(
        job: *mut c_void,
        class: i32,
        information: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}
fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

/// The Job and the exact wrapper process remain owned until dropped. Closing
/// the Job kills the wrapper and every non-breakaway descendant.
pub struct OwnedChild {
    child: Child,
    job: OwnedHandle,
    _gate: OwnedHandle,
    status: Option<ExitStatus>,
    terminated: bool,
}
impl OwnedChild {
    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    pub fn leader_status(&self) -> Option<ExitStatus> {
        self.status
    }
    /// Terminates the entire tree and waits for both the wrapper and Job to be empty.
    pub fn close(&mut self, deadline: Instant) -> io::Result<()> {
        if !self.terminated {
            if unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            self.terminated = true;
        }
        while Instant::now() < deadline {
            if self.status.is_none() {
                self.status = self.child.try_wait()?;
            }
            let mut info = Accounting::default();
            if unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    1,
                    (&mut info as *mut Accounting).cast(),
                    size_of::<Accounting>() as u32,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if self.status.is_some() && info.active == 0 {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "process tree did not terminate",
        ))
    }
}

/// Create the wrapper described by `build`, put it in a kill-on-close Job,
/// and only then release its gate. `build` must pass the gate name to an
/// internal wrapper that calls `wait_for_gate` before executing the target.
/// If the parent dies before assignment, the wrapper times out without running
/// the target; after assignment, closing the Job kills the tree.
pub fn spawn_owned(build: impl FnOnce(&OsStr) -> Command) -> io::Result<OwnedChild> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
    let name = format!(
        "Local\\PharosOwned-{}",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let wide_name = wide(OsStr::new(&name));
    // The OWNER RIGHTS SID permits the creating owner; SYSTEM and Administrators
    // retain normal administrative access. The protected DACL avoids inheriting
    // grants from the process token's default descriptor.
    let sddl = wide(OsStr::new("D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)"));
    let mut descriptor = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    unsafe { SetLastError(0) };
    let raw = unsafe { CreateEventW(&attrs, 1, 0, wide_name.as_ptr()) };
    let error = unsafe { GetLastError() };
    unsafe { LocalFree(descriptor.cast()) };
    if raw.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if error == ERROR_ALREADY_EXISTS {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "process gate already exists",
        ));
    }
    let mut child = build(OsStr::new(&name)).spawn()?;
    let result = (|| {
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = ExtendedLimits::default();
        limits.basic.flags = 0x2000;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                9,
                (&limits as *const ExtendedLimits).cast(),
                size_of::<ExtendedLimits>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    })();
    match result {
        Ok(job) => Ok(OwnedChild {
            child,
            job,
            _gate: event,
            status: None,
            terminated: false,
        }),
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(e)
        }
    }
}

/// Called by the internal wrapper before starting the target. A bounded wait
/// makes an unassigned wrapper exit if the parent dies before Job assignment.
pub fn wait_for_gate(name: &OsStr) -> io::Result<()> {
    let wide_name = wide(name);
    let raw = unsafe { OpenEventW(0x0010_0000, 0, wide_name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    match unsafe { WaitForSingleObject(event.as_raw_handle(), 30_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "process gate timed out",
        )),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process::Stdio};

    #[test]
    fn owned_process_fixture() {
        let Ok(mode) = env::var("PHAROS_OWNED_FIXTURE") else {
            return;
        };
        let root = env::var_os("PHAROS_OWNED_ROOT").unwrap();
        let root = std::path::PathBuf::from(root);
        if mode == "wrapper" {
            wait_for_gate(&env::var_os("PHAROS_OWNED_GATE").unwrap()).unwrap();
            fs::write(root.join("started"), b"yes").unwrap();
            let mut child = Command::new(env::current_exe().unwrap())
                .arg("--exact")
                .arg("owned_process::tests::owned_process_fixture")
                .env("PHAROS_OWNED_FIXTURE", "descendant")
                .spawn()
                .unwrap();
            fs::write(root.join("spawned"), b"yes").unwrap();
            let _ = child.wait();
        } else if mode == "descendant" {
            thread::sleep(Duration::from_secs(2));
            fs::write(root.join("escaped"), b"yes").unwrap();
        }
    }

    #[test]
    fn gated_wrapper_and_descendant_are_owned() {
        let dir = tempfile::tempdir().unwrap();
        let mut process = spawn_owned(|gate| {
            let mut c = Command::new(env::current_exe().unwrap());
            c.arg("--exact")
                .arg("owned_process::tests::owned_process_fixture")
                .env("PHAROS_OWNED_FIXTURE", "wrapper")
                .env("PHAROS_OWNED_GATE", gate)
                .env("PHAROS_OWNED_ROOT", dir.path())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            c
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.path().join("spawned").exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(dir.path().join("started").exists());
        assert!(dir.path().join("spawned").exists());
        process
            .close(Instant::now() + Duration::from_secs(10))
            .unwrap();
        thread::sleep(Duration::from_millis(2100));
        assert!(!dir.path().join("escaped").exists());
    }
}
