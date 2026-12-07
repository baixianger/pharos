//! A confirmed upgrade restores only the verified service that was running.
use super::update_commands::{Installed, Manager, read_json};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::{Path, PathBuf}, process::{Command, Stdio}, time::{Duration, Instant}};

pub(super) struct Handoff {
    _scratch: tempfile::TempDir,
    helper: PathBuf,
    expected_helper: PathBuf,
    binary: PathBuf,
    pub home: PathBuf,
    manager: Manager,
    host: String,
    identity: Vec<(PathBuf, Vec<u8>)>,
    pub stopped: bool,
}
fn checked_helper(state: &Installed) -> Result<Vec<u8>, String> {
    let manifest = read_json(&state.root.join("MANIFEST.json")).ok_or("Package manifest unavailable")?;
    let expected = manifest["files"]["bin/pharos-node"].as_str().ok_or("Service helper checksum unavailable")?;
    let data = fs::read(state.root.join("bin/pharos-node")).map_err(|_| "Service helper unavailable")?;
    if hex::encode(Sha256::digest(&data)) != expected { return Err("Service helper checksum differs from package".into()); }
    Ok(data)
}
pub(super) fn bounded(command: Command, timeout: Duration) -> Result<std::process::Output, String> {
    bounded_impl(command, timeout, None)
}

pub(super) fn bounded_structured(command: Command, timeout: Duration, stdout_limit: usize) -> Result<std::process::Output, String> {
    bounded_impl(command, timeout, Some(stdout_limit))
}

fn bounded_impl(mut command: Command, timeout: Duration, stdout_limit: Option<usize>) -> Result<std::process::Output, String> {
    // Helper JSON and diagnostics are small; temporary files avoid inherited
    // pipes hanging on a service manager's unrelated descendants.
    let stdout = tempfile::tempfile().map_err(|_| "Cannot create service result file")?;
    let stderr = tempfile::tempfile().map_err(|_| "Cannot create service result file")?;
    command.stdin(Stdio::null()).stdout(stdout.try_clone().map_err(|_| "Cannot capture service result")?)
        .stderr(stderr.try_clone().map_err(|_| "Cannot capture service result")?);
    #[cfg(unix)]
    { use std::os::unix::process::CommandExt; command.process_group(0); }
    let mut child = command.spawn().map_err(|_| "Cannot run service helper")?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| "Cannot inspect service helper")? { break status; }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
            let _ = child.kill(); let _ = child.wait();
            return Err("Update subprocess timed out; inspect service state".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    use std::io::{Read, Seek};
    let mut stdout = stdout; let mut stderr = stderr;
    stdout.rewind().map_err(|_| "Cannot read service result")?; stderr.rewind().map_err(|_| "Cannot read service result")?;
    let mut out = Vec::new(); let mut err = Vec::new();
    let max_stdout = stdout_limit.unwrap_or(32_768);
    stdout.take(max_stdout.saturating_add(1) as u64).read_to_end(&mut out).map_err(|_| "Cannot read service result")?;
    stderr.take(32_769).read_to_end(&mut err).map_err(|_| "Cannot read service result")?;
    if stdout_limit.is_some_and(|limit| out.len() > limit) {
        return Err("Structured subprocess output exceeds safe limit".into());
    }
    Ok(std::process::Output { status, stdout: out, stderr: err })
}

/// Called only after the verified service has stopped and the host lease is held.
/// A failed or interrupted migration may already have committed: preserve its
/// backup and do not infer database compatibility from an error response.
pub(super) fn prepare_store(binary: &Path, home: &Path) -> Result<(), String> {
    let runtime = home.join("runtime");
    pharos_platform::verify_private_dir(&runtime).map_err(|_| "Node runtime directory unavailable")?;
    let db = runtime.join("lifecycle.sqlite3");
    let backup = runtime.join(format!("lifecycle-v4-backup-{}.sqlite3", uuid::Uuid::new_v4()));
    let mut command = Command::new(binary);
    command.args(["node-store", "prepare-upgrade", "--db"]).arg(&db)
        .arg("--backup").arg(&backup).arg("--confirm-stopped")
        .env("PHAROS_NO_UPDATE_CHECK", "1");
    let context = || format!("Node database preparation was not verified; possible backup: {}", backup.display());
    let output = bounded(command, Duration::from_secs(120)).map_err(|_| context())?;
    if !output.status.success() { return Err(context()); }
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| context())?;
    if !valid_store_report(&value, &backup) { return Err(context()); }
    Ok(())
}

fn valid_store_report(value: &Value, backup: &Path) -> bool {
    if value["version"] != 5 { return false; }
    match (value["status"].as_str(), value["migrated"].as_bool()) {
        (Some("current"), Some(false)) => value["backup"].is_null(),
        (Some("migrated"), Some(true)) => value["backup"].as_str().is_some_and(|p| Path::new(p) == backup),
        // A running managed Node must already have its lifecycle store.
        _ => false,
    }
}
impl Handoff {
    pub fn inspect(state: &Installed) -> Result<Self, String> {
        if !cfg!(target_os = "macos") || !matches!(state.manager, Manager::Shell | Manager::Homebrew) {
            return Err("Managed service replacement is currently available only for verified macOS installations".into());
        }
        let data = checked_helper(state)?;
        let scratch = tempfile::Builder::new().prefix("pharos-update-").tempdir().map_err(|_| "Cannot stage service helper")?;
        let helper = scratch.path().join("pharos-node"); fs::write(&helper, data).map_err(|_| "Cannot stage service helper")?;
        let expected_helper = if state.manager == Manager::Homebrew {
            let prefix = state.entrypoint.parent().and_then(Path::parent).filter(|p| p.file_name().is_some_and(|s| s == "libexec"))
                .and_then(Path::parent).ok_or("Homebrew service location unavailable")?;
            prefix.join("bin/pharos-node")
        } else { super::update_commands::shell_locations(state)?.0.join("current/bin/pharos-node") };
        let home = std::env::var_os("PHAROS_NODE_HOME").map(PathBuf::from).unwrap_or_else(||
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/PharosNode"));
        let mut this = Self { _scratch: scratch, helper, expected_helper, binary: state.entrypoint.clone(), home,
            manager: state.manager, host: String::new(), identity: Vec::new(), stopped: false };
        let output = bounded(this.command("update-inspect"), Duration::from_secs(10))?;
        if !output.status.success() { return Err("Service ownership could not be verified; continue current work and inspect pharos-node status".into()); }
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| "Installed helper does not support managed upgrades; finish work and perform the one-time original-installer upgrade")?;
        let expected_manager = if state.manager == Manager::Homebrew { "homebrew" } else { "launchd" };
        if value["configured"] != true || value["running"] != true || value["manager"] != expected_manager
            || value["nodeHome"].as_str() != this.home.to_str() {
            return Err("The running Node is not a verified service owned by this installation".into());
        }
        this.host = this.ready_status()?["hostId"].as_str().ok_or("Node identity unavailable")?.to_owned();
        for path in [this.home.join("config/pharos/node/device.json"), this.home.join("runtime/signing.key"), this.home.join("owner-token")] {
            let mut file = pharos_platform::open_private_file(&path).map_err(|_| "Node identity files unavailable")?;
            use std::io::Read;
            let mut data = Vec::new(); file.by_ref().take(32_769).read_to_end(&mut data).map_err(|_| "Cannot inspect Node identity")?;
            if data.len() > 32_768 { return Err("Node identity file too large".into()); }
            this.identity.push((path, Sha256::digest(&data).to_vec()));
        }
        Ok(this)
    }
    fn command(&self, action: &str) -> Command {
        let mut cmd = Command::new("/bin/bash");
        cmd.arg(&self.helper).arg(action).env("PHAROS_BINARY", &self.binary)
            .env("PHAROS_NODE_HOME", &self.home).env("PHAROS_SERVICE_HELPER_EXPECTED_PATH", &self.expected_helper)
            .env("HOMEBREW_NO_AUTO_UPDATE", "1").env("HOMEBREW_NO_INSTALL_CLEANUP", "1");
        if self.manager == Manager::Homebrew { cmd.env("PHAROS_SERVICE_MANAGER", "homebrew"); }
        else { cmd.env_remove("PHAROS_SERVICE_MANAGER"); }
        cmd
    }
    fn status(&self) -> Result<Value, String> {
        let options = HashMap::from([
            ("--base-url".into(), "http://127.0.0.1:18790".into()),
            ("--owner-token-file".into(), self.home.join("owner-token").to_str().ok_or("Invalid Node home")?.into()),
        ]);
        let value = crate::owner_api::request_without_body("GET", &["node".into(), "update-status".into()], &options)
            .map_err(|_| "Node cannot prove upgrade readiness. Continue current work; this older or unavailable Node needs the one-time stopped-service upgrade".to_owned())?;
        if value["protocol"] != "host-activity-v1" || value["processId"].as_u64().is_none_or(|pid| pid == 0)
            || value["hostId"].as_str().is_none_or(str::is_empty) {
            return Err("Node has active or unresolved work. Continue current work and retry at an idle point".into());
        }
        if !self.host.is_empty() && value["hostId"] != self.host { return Err("Node identity changed; upgrade deferred".into()); }
        Ok(value)
    }
    pub fn ready_status(&self) -> Result<Value, String> {
        let value = self.status()?;
        if value["blockers"].as_u64() != Some(0) { return Err("Node has active or unresolved work. Continue current work and retry at an idle point".into()); }
        journal_idle(&self.home.join("config/pharos/node"))?;
        Ok(value)
    }
    pub fn stop(&mut self) -> Result<(), String> {
        // Mark before invocation: even a failed stop may already have stopped it.
        self.stopped = true;
        if !bounded(self.command("stop"), Duration::from_secs(45))?.status.success() {
            return Err("Could not stop the verified Node service".into());
        }
        Ok(())
    }
    pub fn restore(&mut self) -> Result<(), String> {
        if !self.stopped { return Ok(()); }
        if !bounded(self.command("start"), Duration::from_secs(45))?.status.success() { return Err("Node restart failed; run pharos-node status".into()); }
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if bounded(self.command("status"), Duration::from_secs(10)).is_ok_and(|v| v.status.success()) {
                for (path, expected) in &self.identity {
                    use std::io::Read;
                    let mut data = Vec::new();
                    pharos_platform::open_private_file(path).map_err(|_| "Node identity disappeared after restart")?
                        .take(32_769).read_to_end(&mut data).map_err(|_| "Cannot verify restarted Node identity")?;
                    if Sha256::digest(&data).as_slice() != expected { return Err("Node identity changed after restart; inspect service state".into()); }
                }
                let value = self.status()?;
                if value["hostId"] != self.host { return Err("Restarted Node identity differs".into()); }
                self.stopped = false;
                return Ok(());
            }
            if Instant::now() >= deadline { return Err("Node started but authenticated Server heartbeat was not confirmed; run pharos-node status".into()); }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn journal_idle(root: &Path) -> Result<(), String> {
    // The standard managed service has no arbitrary --journal-dir. Inspect all
    // durable owner-operation journals without migrating or acknowledging them.
    pharos_platform::verify_private_dir(root).map_err(|_| "Node journal directory unavailable")?;
    for item in fs::read_dir(root).map_err(|_| "Cannot inspect Node journals")? {
        let item = item.map_err(|_| "Cannot inspect Node journal")?;
        if !item.file_name().to_string_lossy().starts_with("owner-operation-journal-") { continue; }
        pharos_platform::verify_private_dir(&item.path()).map_err(|_| "Unsafe Node journal")?;
        let path = item.path().join("operations.sqlite3");
        let _file = pharos_platform::open_private_file(&path).map_err(|_| "Node journal unavailable")?;
        let db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .map_err(|_| "Cannot read Node journal")?;
        let application: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0)).map_err(|_| "Node journal identity unknown")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(|_| "Node journal version unknown")?;
        if application != 0x50484f4a || version != 1 { return Err("Node journal identity or version differs".into()); }
        let pending: i64 = db.query_row("SELECT count(*) FROM operations WHERE state != 2", [], |r| r.get(0)).map_err(|_| "Node journal state unknown")?;
        if pending != 0 { return Err("Node has unfinished operation receipts. Continue current work and reconnect before upgrading".into()); }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn upgrade_accepts_only_matching_current_or_migrated_store_report() {
        let backup = Path::new("/private/node/lifecycle-backup.sqlite3");
        assert!(valid_store_report(&serde_json::json!({"version":5,"status":"current","migrated":false,"backup":null}), backup));
        assert!(valid_store_report(&serde_json::json!({"version":5,"status":"migrated","migrated":true,"backup":"/private/node/lifecycle-backup.sqlite3"}), backup));
        for value in [serde_json::json!({"version":5,"status":"absent","migrated":false,"backup":null}), serde_json::json!({"version":4,"status":"current","migrated":false,"backup":null}), serde_json::json!({"version":5,"status":"migrated","migrated":true,"backup":"/other"}), serde_json::json!({"version":5,"status":"current","migrated":true,"backup":null})] {
            assert!(!valid_store_report(&value, backup));
        }
    }
    #[test]
    fn update_service_journal_probe_never_acknowledges_unfinished_work() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("node");
        pharos_platform::create_private_dir(&root).unwrap();
        assert!(journal_idle(&root).is_ok());
        let journal = root.join("owner-operation-journal-test");
        pharos_platform::create_private_dir(&journal).unwrap();
        let path = journal.join("operations.sqlite3");
        drop(pharos_platform::create_private_file(&path).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA application_id=1346916170; PRAGMA user_version=1; CREATE TABLE operations(state INTEGER); INSERT INTO operations VALUES(0),(1),(2);").unwrap();
        // Set the independently named application ID exactly as the production journal.
        db.pragma_update(None, "application_id", 0x50484f4ai64).unwrap();
        assert!(journal_idle(&root).unwrap_err().contains("unfinished"));
        assert_eq!(db.query_row("SELECT count(*) FROM operations WHERE state != 2", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
        db.execute("UPDATE operations SET state=2", []).unwrap();
        assert!(journal_idle(&root).is_ok());
        db.pragma_update(None, "application_id", 0).unwrap();
        assert!(journal_idle(&root).is_err());
    }
    #[test]
    fn update_service_timeout_terminates_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child-pid");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & echo $! > \"$1\"; wait", "timeout-test"]).arg(&pidfile);
        let start = Instant::now();
        assert!(bounded(command, Duration::from_millis(300)).unwrap_err().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(3));
        let pid: i32 = fs::read_to_string(pidfile).unwrap().trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if unsafe { libc::kill(pid, 0) } != 0 { break; }
            assert!(Instant::now() < deadline, "descendant survived updater timeout");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}
