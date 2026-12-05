//! Execute the packaged CLI layout: notices must not replace business output
//! and an offline-update attempt must not interrupt a running Node owner.
use serde_json::{Value, json};
use std::{fs, path::{Path, PathBuf}, process::Command, time::{SystemTime, UNIX_EPOCH}};

fn package(root: &Path) -> PathBuf {
    let bin=root.join("bin");fs::create_dir(&bin).unwrap();
    let executable=bin.join(if cfg!(windows) {"pharos.exe"} else {"pharos"});
    fs::copy(env!("CARGO_BIN_EXE_pharos"),&executable).unwrap();
    fs::write(root.join("MANIFEST.json"),json!({"release":"2.0.3"}).to_string()).unwrap();
    fs::write(root.join("INSTALLATION.json"),json!({"schemaVersion":1,"manager":"shell","entrypoint":executable}).to_string()).unwrap();
    executable
}
fn command(executable: &Path, root: &Path) -> Command {
    let mut command=Command::new(executable);
    command.env_clear().env("PATH",std::env::var_os("PATH").unwrap_or_default())
        .env("HOME",root).env("LOCALAPPDATA",root).env("XDG_CACHE_HOME",root.join("cache"));
    command
}
#[test]
fn cached_notice_preserves_result_and_is_throttled() {
    let temp=tempfile::tempdir().unwrap();let executable=package(temp.path());
    let cache=if cfg!(windows) {temp.path().join("Pharos/cache/updates")} else {temp.path().join("cache/pharos/updates")};
    fs::create_dir_all(&cache).unwrap();
    let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    fs::write(cache.join("release.json"),json!({"checkedAt":now,"latest":"2.1.0"}).to_string()).unwrap();
    let first=command(&executable,temp.path()).arg("--version").output().unwrap();
    assert!(first.status.success());assert_eq!(String::from_utf8_lossy(&first.stdout).trim(),"pharos 2.0.3");
    let notice=String::from_utf8(first.stderr).unwrap();
    assert!(notice.contains("2.0.3 -> 2.1.0"));assert!(notice.contains("Non-blocking update notice"));
    assert!(notice.contains("continue the current task"));assert!(notice.contains("explicit approval"));
    let second=command(&executable,temp.path()).arg("--version").output().unwrap();
    assert_eq!(second.status.code(),first.status.code());assert_eq!(second.stdout,first.stdout);assert!(second.stderr.is_empty());
    fs::write(temp.path().join("INSTALLATION.json"),json!({"schemaVersion":1,"manager":"unknown","entrypoint":executable}).to_string()).unwrap();
    fs::remove_file(cache.join("notice.json")).unwrap();
    let unknown=command(&executable,temp.path()).arg("--version").output().unwrap();
    assert!(unknown.status.success());assert_eq!(unknown.stdout,first.stdout);assert!(unknown.stderr.is_empty());
}

#[cfg(feature="daemon")]
#[test]
fn confirmed_update_defers_before_network_or_manager_when_owner_is_running() {
    let temp=tempfile::tempdir().unwrap();let executable=package(temp.path());
    let lock_path=temp.path().join("host.lock");
    let lock=fs::OpenOptions::new().read(true).write(true).create_new(true).open(&lock_path).unwrap();
    lock.try_lock().unwrap();
    for args in [vec!["update","--yes"], vec!["update","--apply","--yes"]] {
        let output=command(&executable,temp.path()).env("PHAROS_TEST_DAEMON_LOCK",&lock_path)
            .args(args).output().unwrap();
        assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
        let value:Value=serde_json::from_slice(&output.stdout).unwrap();assert_eq!(value["status"],"deferred");
        assert!(value["reason"].as_str().unwrap().contains("Continue current work"));
    }
    assert_eq!(fs::read_to_string(temp.path().join("MANIFEST.json")).unwrap(),"{\"release\":\"2.0.3\"}");
    assert!(!temp.path().join("cache").exists());
    drop(lock);
}

#[test]
fn bare_update_requires_approval_while_check_remains_read_only() {
    let temp=tempfile::tempdir().unwrap();let executable=package(temp.path());
    // Explicit target avoids network access. No manager/service may run before approval.
    let output=command(&executable,temp.path()).args(["update","--to","999.0.0"]).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("in a terminal to confirm"));
    let check=command(&executable,temp.path()).args(["update","--check","--to","999.0.0"]).output().unwrap();
    assert!(check.status.success(),"{}",String::from_utf8_lossy(&check.stderr));
    let value:Value=serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(value["status"],"updateAvailable");assert_eq!(value["requiresConfirmation"],true);
    assert_eq!(fs::read_to_string(temp.path().join("MANIFEST.json")).unwrap(),"{\"release\":\"2.0.3\"}");
}
