//! Process creation identities for ownership checks, without PID-only authority.
use std::io;

pub fn observe_start_time(pid: u32) -> io::Result<Option<String>> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid PID"));
    }
    platform_start_time(pid)
}

#[cfg(unix)]
fn platform_start_time(pid: u32) -> io::Result<Option<String>> {
    use std::process::Command;
    let output = Command::new("ps")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .output()?;
    if !output.status.success() {
        // `ps` exits 1 for a nonexistent PID; other failures must fail closed.
        return if output.status.code() == Some(1) && output.stdout.is_empty() {
            Ok(None)
        } else {
            Err(io::Error::other("could not inspect process identity"))
        };
    }
    let start = String::from_utf8(output.stdout)
        .map_err(|_| io::Error::other("invalid process identity"))?;
    let start = start.trim();
    if start.is_empty() {
        return Ok(None);
    }
    Ok(Some(start.to_owned()))
}

#[cfg(windows)]
fn platform_start_time(pid: u32) -> io::Result<Option<String>> {
    use std::{
        ffi::c_void,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
    }
    // Query only: no terminate rights and no privilege escalation. Retain the
    // kernel handle throughout inspection so PID reuse cannot change its target.
    let raw = unsafe { OpenProcess(0x1000 | 0x00100000, 0, pid) }; // QUERY_LIMITED_INFORMATION | SYNCHRONIZE
    if raw.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(87) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    // SAFETY: OpenProcess returned this fresh, non-inheritable owned handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
        0 => return Ok(None), // exited, including processes with exit code 259
        258 => {}             // WAIT_TIMEOUT: still running
        _ => return Err(io::Error::last_os_error()),
    }
    let (mut created, mut exited, mut kernel, mut user) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    // SAFETY: the retained process handle has query access and each output points
    // to a distinct initialized FILETIME with the Windows ABI layout.
    if unsafe {
        GetProcessTimes(
            handle.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let ticks = (u64::from(created.high) << 32) | u64::from(created.low);
    Ok(Some(format!("windows-filetime:{ticks:016x}")))
}

#[cfg(not(any(unix, windows)))]
fn platform_start_time(_pid: u32) -> io::Result<Option<String>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "process identity unavailable",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_observes_owned_process_and_rejects_reaped_or_invalid_pid() {
        let pid = std::process::id();
        let own = observe_start_time(pid).unwrap().unwrap();
        assert_eq!(observe_start_time(pid).unwrap().as_ref(), Some(&own));
        assert_eq!(
            observe_start_time(0).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(observe_start_time(u32::MAX).unwrap().is_none());
        #[cfg(unix)]
        let child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        #[cfg(windows)]
        let child = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ])
            .spawn()
            .unwrap();
        struct Cleanup(std::process::Child);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = Cleanup(child);
        let child_pid = child.0.id();
        assert!(observe_start_time(child_pid).unwrap().is_some());
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert!(observe_start_time(child_pid).unwrap().is_none());
    }
}
