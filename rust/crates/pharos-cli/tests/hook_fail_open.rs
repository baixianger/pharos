use std::{
    fs,
    io::Read,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn run(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env("HOME", home)
        .args(args)
        .output()
        .unwrap()
}
fn quiet(output: &std::process::Output) {
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn failure_silence_legacy_and_private_diagnostics() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let dir = temp.path().join("Library/Application Support/Pharos");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    quiet(&run(
        temp.path(),
        &["hook", "--", "channel", "unknown-secret-value"],
    ));
    let normal = run(temp.path(), &["channel", "unknown-secret-value"]);
    assert!(!normal.status.success());
    assert!(!normal.stderr.is_empty());
    quiet(&run(temp.path(), &["hook", "--", "serve"]));
    quiet(&run(
        temp.path(),
        &["hook", "--", "hook", "--", "session", "list"],
    ));
    quiet(&run(temp.path(), &["hook"]));
    for args in [
        ["mesh", "mark", "--hook"],
        ["mesh", "unread", "--hook-stop"],
        ["mesh", "unread", "--hook-post-tool"],
    ] {
        quiet(&run(temp.path(), &args));
    }
    assert!(!run(temp.path(), &["mesh", "session-start"])
        .status
        .success());
    assert!(!run(temp.path(), &["mesh", "unread", "--other"])
        .status
        .success());
    let log = fs::read_to_string(dir.join("hook-diagnostics.log")).unwrap();
    assert!(log.contains("hook failed"));
    assert!(log.contains("hook retired"));
    assert!(!log.contains("secret"));
    assert!(!log.contains(temp.path().to_str().unwrap()));
    fs::remove_file(dir.join("hook-diagnostics.log")).unwrap();
    let outside = temp.path().join("outside");
    fs::write(&outside, "unchanged").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("hook-diagnostics.log")).unwrap();
    quiet(&run(temp.path(), &["hook", "--", "session", "unknown"]));
    assert_eq!(fs::read_to_string(&outside).unwrap(), "unchanged");
    fs::remove_file(dir.join("hook-diagnostics.log")).unwrap();
    fs::hard_link(&outside, dir.join("hook-diagnostics.log")).unwrap();
    quiet(&run(temp.path(), &["hook", "--", "session", "unknown"]));
    assert_eq!(fs::read_to_string(&outside).unwrap(), "unchanged");
    fs::remove_file(dir.join("hook-diagnostics.log")).unwrap();
    fs::write(dir.join("hook-diagnostics.log"), vec![b'x'; 65536]).unwrap();
    fs::set_permissions(
        dir.join("hook-diagnostics.log"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    quiet(&run(temp.path(), &["hook", "--", "session", "unknown"]));
    assert_eq!(
        fs::metadata(dir.join("hook-diagnostics.log"))
            .unwrap()
            .len(),
        65536
    );
    fs::remove_file(dir.join("hook-diagnostics.log")).unwrap();
    fs::create_dir(dir.join("hook-diagnostics.log")).unwrap();
    quiet(&run(temp.path(), &["hook", "--", "session", "unknown"]));
}

#[test]
fn session_status_through_hook_forwards_stdin_and_stays_quiet() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let dir = temp.path().join("Library/Application Support/Pharos");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let token = temp.path().join("token");
    fs::write(&token, "test-token").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let token = token.to_str().unwrap();
    // Bound but unused listener: connection succeeds then stalls until the hook deadline.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env("HOME", temp.path())
        .args([
            "hook",
            "--",
            "session",
            "status",
            "--from-hook-stdin",
            "--owner-token-file",
            token,
            "--base-url",
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"session_id":"hook-sess","hook_event_name":"Stop"}"#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    quiet(&output);
    assert!(start.elapsed() < Duration::from_secs(3));
    let normal = run(
        temp.path(),
        &[
            "session",
            "status",
            "--session",
            "local-session",
            "--state",
            "not-a-state",
            "--owner-token-file",
            token,
            "--base-url",
            &url,
        ],
    );
    assert_eq!(normal.status.code(), Some(2));
    assert!(!normal.stderr.is_empty());
}

#[test]
fn offline_and_stalled_http_are_bounded_even_with_open_stdin() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let dir = temp.path().join("Library/Application Support/Pharos");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let token = temp.path().join("token");
    fs::write(&token, "test-token").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let token = token.to_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(4);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("request was not observed: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut buf = [0; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => panic!("connection did not close: {e}"),
            }
        }
    });
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env("HOME", temp.path())
        .args([
            "hook",
            "--",
            "machine",
            "list",
            "--base-url",
            &url,
            "--owner-token-file",
            token,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    quiet(&output);
    assert!(start.elapsed() < Duration::from_secs(3));
    server.join().unwrap(); // EOF proves the timed-out child closed its connection.
    assert!(fs::read_to_string(dir.join("hook-diagnostics.log"))
        .unwrap()
        .contains("hook timeout"));
    quiet(&run(
        temp.path(),
        &[
            "hook",
            "--",
            "machine",
            "list",
            "--base-url",
            &url,
            "--owner-token-file",
            token,
        ],
    ));
}
