//! Child-process helpers shared by provider adapters.
//!
//! Provider CLIs are ordinary executables that may be replaced or created
//! moments before a spawn. On Linux a file that another writer still has open
//! cannot be executed: `exec` answers `ETXTBSY` until that writer closes, so a
//! spawn can fail for a transient reason that is not the adapter's error to
//! report.
use std::io::ErrorKind;
use std::process::{Child, Command};
use std::time::Duration;

/// Total spawn attempts, including the first one.
const BUSY_ATTEMPTS: u32 = 5;

/// Spawn `command`, retrying a transient `ETXTBSY` (`ExecutableFileBusy`).
///
/// The delay grows 10, 20, 30, 40 ms: long enough for a concurrent writer to
/// close, short enough that a genuinely unrunnable file still reports the real
/// error instead of hanging the adapter.
pub fn spawn_retrying_busy(command: &mut Command) -> std::io::Result<Child> {
    let mut attempt = 1;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error)
                if error.kind() == ErrorKind::ExecutableFileBusy && attempt < BUSY_ATTEMPTS =>
            {
                std::thread::sleep(Duration::from_millis(10 * u64::from(attempt)));
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_executable_still_reports_not_found() {
        let mut command = Command::new("/nonexistent/pharos-adapter-test-binary");
        let error = spawn_retrying_busy(&mut command).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }
}
