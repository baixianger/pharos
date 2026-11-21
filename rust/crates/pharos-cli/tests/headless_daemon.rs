//! Production CLI daemon ownership and headless API acceptance. No provider runs.
use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
fn port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
fn command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pharos"));
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("PHAROS_WEBUI_DIR", home.join("missing-web-files"));
    cmd
}
fn start(home: &Path, data: &Path, port: u16) -> Owned {
    let log = fs::File::create(home.join(format!("daemon-{port}.log"))).unwrap();
    let token = home.join("owner-token");
    if !token.exists() {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)
            .unwrap();
        file.write_all(b"non-secret-owned-daemon-test").unwrap();
    }
    let mut child = Owned(
        command(home)
            .args([
                "serve",
                "--addr",
                &format!("127.0.0.1:{port}"),
                "--data-dir",
            ])
            .arg(data)
            .arg("--owner-token-file")
            .arg(token)
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "daemon exited before health"
        );
        if ureq::get(&format!("http://127.0.0.1:{port}/health"))
            .call()
            .is_ok()
        {
            return child;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("owned daemon did not become healthy")
}

#[test]
fn one_host_daemon_serves_without_ui_rejects_other_profiles_and_recovers_after_exit() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let data = a.path().join("data");
    let never_open = b.path().join("must-not-open");
    let first_port = port();
    let mut first = start(a.path(), &data, first_port);
    let base = format!("http://127.0.0.1:{first_port}");
    assert!(matches!(
        ureq::get(&base).call(),
        Err(ureq::Error::Status(404, _))
    ));
    assert!(matches!(
        ureq::get(&format!("{base}/workspace.html")).call(),
        Err(ureq::Error::Status(404, _))
    ));
    let id_file = data.join("mesh/node-identity.json");
    let identity = fs::read(&id_file).unwrap();
    let listed = command(a.path())
        .args(["machine", "list", "--base-url", &base])
        .arg("--owner-token-file")
        .arg(a.path().join("owner-token"))
        .output()
        .unwrap();
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    assert!(serde_json::from_slice::<serde_json::Value>(&listed.stdout).is_ok());
    let other = command(b.path())
        .args([
            "serve",
            "--addr",
            &format!("127.0.0.1:{}", port()),
            "--data-dir",
        ])
        .arg(&never_open)
        .output()
        .unwrap();
    assert!(!other.status.success());
    assert!(String::from_utf8_lossy(&other.stderr).contains("already running"));
    assert!(
        !never_open.exists(),
        "refused daemon must not create a second identity"
    );
    assert_eq!(fs::read(&id_file).unwrap(), identity);
    assert!(ureq::get(&format!("{base}/health")).call().is_ok());
    // Abrupt termination must not leave a permanent PID/lockfile barrier.
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    let second_port = port();
    let mut recovered = start(a.path(), &data, second_port);
    assert_eq!(fs::read(id_file).unwrap(), identity);
    #[cfg(unix)]
    {
        // Only this test's owned child is signalled.
        unsafe { libc::kill(recovered.0.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = recovered.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "owned daemon failed graceful shutdown"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn version_is_available_without_starting_a_daemon_or_creating_state() {
    let home = tempfile::tempdir().unwrap();
    for flag in ["--version", "-V"] {
        let result = command(home.path()).arg(flag).output().unwrap();
        assert!(result.status.success());
        assert_eq!(
            String::from_utf8(result.stdout).unwrap().trim(),
            format!("pharos {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(result.stderr.is_empty());
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}
