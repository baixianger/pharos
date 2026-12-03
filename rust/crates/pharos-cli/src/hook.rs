//! A bounded, silent boundary for best-effort agent notifications.
use std::{
    io::Write,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(1);
const MAX_LOG: u64 = 64 * 1024;

pub(crate) fn is_retired_hook(args: &[String]) -> bool {
    matches!(args, [mesh, action, flag] if mesh == "mesh" &&
        ((action == "mark" && flag == "--hook") ||
         (action == "unread" && (flag == "--hook-post-tool" || flag == "--hook-stop"))))
}

pub(crate) fn retired() -> ExitCode {
    diagnostic("retired");
    ExitCode::SUCCESS
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let Some([separator, command, rest @ ..]) = args.get(..) else {
        diagnostic("invalid");
        return ExitCode::SUCCESS;
    };
    // Allow only existing client entry points. In particular, do not start a daemon,
    // recurse into hook, or execute arbitrary programs.
    if separator != "--"
        || !matches!(
            command.as_str(),
            "channel"
                | "thread"
                | "machine"
                | "session"
                | "pairing"
                | "identity"
                | "node"
                | "project"
        )
    {
        diagnostic("invalid");
        return ExitCode::SUCCESS;
    }
    let Ok(exe) = std::env::current_exe() else {
        diagnostic("spawn");
        return ExitCode::SUCCESS;
    };
    let mut cmd = Command::new(exe);
    // Forward stdin so `session status` can read vendor hook JSON (ADR-0016).
    // Keep stdout/stderr discarded for fail-open silence.
    cmd.arg(command)
        .args(rest)
        .env("PHAROS_NO_UPDATE_CHECK", "1")
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let Ok(mut child) = cmd.spawn() else {
        diagnostic("spawn");
        return ExitCode::SUCCESS;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    diagnostic("failed");
                }
                break;
            }
            Ok(None) if started.elapsed() < DEADLINE => thread::sleep(Duration::from_millis(10)),
            _ => {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                diagnostic("timeout");
                break;
            }
        }
    }
    ExitCode::SUCCESS
}

// Best-effort private, bounded categorical diagnostics. Never create the data
// directory, follow a symlink, block on a FIFO, or write input/arguments/output.
fn diagnostic(category: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::{
            ffi::OsStrExt,
            fs::MetadataExt,
            io::{AsRawFd, FromRawFd},
        };
        use std::{ffi::CString, fs::File, path::Component};
        let path = super::default_data_dir();
        if !path.is_absolute() {
            return;
        }
        let Ok(root) = File::open("/") else { return };
        let mut dir = root;
        for component in path.components() {
            let Component::Normal(name) = component else {
                if matches!(component, Component::RootDir) {
                    continue;
                }
                return;
            };
            let Ok(name) = CString::new(name.as_bytes()) else {
                return;
            };
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return;
            }
            dir = unsafe { File::from_raw_fd(fd) };
        }
        let Ok(parent) = dir.metadata() else { return };
        if parent.uid() != unsafe { libc::geteuid() } || parent.mode() & 0o022 != 0 {
            return;
        }
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c"hook-diagnostics.log".as_ptr(),
                libc::O_WRONLY
                    | libc::O_APPEND
                    | libc::O_CREAT
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return;
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let Ok(meta) = file.metadata() else { return };
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.len() > MAX_LOG - 32
        {
            return;
        }
        // Avoid concurrent writers racing the size bound; never wait for the lock.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return;
        }
        if file
            .metadata()
            .map(|m| m.len() <= MAX_LOG - 32)
            .unwrap_or(false)
        {
            let _ = writeln!(file, "hook {category}");
        }
    }
    #[cfg(not(unix))]
    let _ = category;
}
