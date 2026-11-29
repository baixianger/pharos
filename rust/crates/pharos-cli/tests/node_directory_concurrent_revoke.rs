//! The shipping CLI must serialize competing local mapping revocations.
use base64::Engine;
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn private(path: &std::path::Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn finish(mut child: Child) -> std::process::Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("synthetic revoke process timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn concurrent_cli_revokes_have_one_winner_and_leave_other_mapping_untouched() {
    let root = tempfile::tempdir().unwrap();
    let node = root.path().join("node");
    let mappings = root.path().join("mappings");
    fs::create_dir(&node).unwrap();
    fs::create_dir(&mappings).unwrap();
    fs::set_permissions(&mappings, fs::Permissions::from_mode(0o700)).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let server_node = format!("ed25519:{}", hex::encode(key.verifying_key().as_bytes()));
    private(&node.join("signing.key"), &[7; 32]);
    private(&node.join("node-identity.json"), json!({"deviceId":"synthetic-local","signingPublicKeyB64":base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes())}).to_string().as_bytes());
    let device = root.path().join("device.json");
    private(&device, json!({"bindingVersion":1,"base":"http://127.0.0.1:1/","origin":"http://127.0.0.1:1/","tenant":"fixture","nodeId":server_node,"localNodeId":"synthetic-local","credential":"synthetic"}).to_string().as_bytes());
    let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mapping = |reference: &str| json!({"version":1,"serverOrigin":"http://127.0.0.1:1","tenantId":"fixture","serverNodeId":server_node,"localNodeId":"synthetic-local","sessionRef":reference,"sessionId":"synthetic-session","revision":7,"expiresAt":4102444800_u64,"enabled":true,"allowedOperations":["session.open"],"name":"Synthetic","providerType":null,"projectRef":null,"channelIds":[]});
    private(&mappings.join(a), mapping(a).to_string().as_bytes());
    private(&mappings.join(b), mapping(b).to_string().as_bytes());
    let before_b = fs::read(mappings.join(b)).unwrap();

    // Hold the same advisory lock both real processes must acquire, so both
    // are started against revision 7 before either can make the transition.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(mappings.join(".lock"))
        .unwrap();
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    let spawn = || {
        Command::new(env!("CARGO_BIN_EXE_pharos"))
            .arg("node-directory")
            .arg("revoke")
            .arg("--device-file")
            .arg(&device)
            .arg("--node-dir")
            .arg(&node)
            .arg("--mapping-dir")
            .arg(&mappings)
            .args(["--session-ref", a, "--revision", "7"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut first = spawn();
    let mut second = spawn();
    std::thread::sleep(Duration::from_millis(150));
    let first_blocked = first.try_wait().unwrap().is_none();
    let second_blocked = second.try_wait().unwrap().is_none();
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) }, 0);
    let first = finish(first);
    let second = finish(second);
    assert!(
        first_blocked && second_blocked,
        "both processes must be held before the lock is released"
    );
    assert_ne!(first.status.success(), second.status.success());
    let failed = if first.status.success() {
        &second
    } else {
        &first
    };
    assert!(String::from_utf8_lossy(&failed.stderr).contains("mapping changed or denied"));
    let saved: Value = serde_json::from_slice(&fs::read(mappings.join(a)).unwrap()).unwrap();
    assert_eq!(saved["revision"], 8);
    assert_eq!(saved["enabled"], false);
    assert_eq!(fs::read(mappings.join(b)).unwrap(), before_b);
}
