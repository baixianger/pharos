//! Own the gated provider wrapper and its descendants through a Windows job.
use std::{
    ffi::c_void,
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Child, ExitStatus},
    time::{Duration, Instant},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroupCheckError {
    Timeout,
    Permission,
    System,
}
fn classify(error: io::Error) -> GroupCheckError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        GroupCheckError::Permission
    } else {
        GroupCheckError::System
    }
}

pub(super) struct CheckedOwnedGroup {
    pub(super) child: Child,
    pub(super) leader_status: Option<ExitStatus>,
    job: OwnedHandle,
    terminated: bool,
}
impl CheckedOwnedGroup {
    /// The caller must not release the child's stdin gate before this succeeds.
    pub(super) fn new(child: Child) -> Result<Self, (Child, io::Error)> {
        let job = (|| {
            // SAFETY: null inputs create an unnamed, non-inheritable job with
            // the caller token's default descriptor and no foreign processes.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is the successful, uniquely-owned creation result.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits = ExtendedLimits::default();
            limits.basic.flags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            // SAFETY: exact Windows ABI layout, size and live owned handle.
            if unsafe {
                SetInformationJobObject(
                    handle.as_raw_handle(),
                    9,
                    (&limits as *const ExtendedLimits).cast(),
                    size_of::<ExtendedLimits>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: Child retains the exact process handle, and its provider
            // gate is still closed. No process is selected by PID or name.
            if unsafe { AssignProcessToJobObject(handle.as_raw_handle(), child.as_raw_handle()) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(handle)
        })();
        match job {
            Ok(job) => Ok(Self {
                child,
                leader_status: None,
                job,
                terminated: false,
            }),
            Err(error) => Err((child, error)),
        }
    }

    pub(super) fn close(&mut self, deadline: Instant) -> Result<(), GroupCheckError> {
        if Instant::now() >= deadline {
            return Err(GroupCheckError::Timeout);
        }
        if !self.terminated {
            // SAFETY: only processes assigned to our private owned job are
            // terminated. Its descendants cannot request breakaway permission.
            if unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } == 0 {
                return Err(classify(io::Error::last_os_error()));
            }
            self.terminated = true;
        }
        while Instant::now() < deadline {
            if self.leader_status.is_none() {
                self.leader_status = self.child.try_wait().map_err(classify)?;
            }
            let mut accounting = Accounting::default();
            // SAFETY: the live job handle and writable class-1 ABI buffer are
            // valid; we retain both the job and Child on every error/timeout.
            if unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    1,
                    (&mut accounting as *mut Accounting).cast(),
                    size_of::<Accounting>() as u32,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(classify(io::Error::last_os_error()));
            }
            if self.leader_status.is_some() && accounting.active == 0 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(GroupCheckError::Timeout)
    }
}
