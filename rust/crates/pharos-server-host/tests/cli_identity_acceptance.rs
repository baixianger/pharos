//! Actual supplied CLI against isolated loopback host; this does not test TLS.
use ed25519_dalek::SigningKey;
use pharos_server::bootstrap::{BootstrapOwner, initialize_new};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

// Test-only outer Axum middleware validates original response bodies with a
// 64 KiB input limit and a bounded 10-second validator process.
fn validate_auth_wire(
    python: &std::path::Path,
    validator: &std::path::Path,
    document: &std::path::Path,
    method: &str,
    path: &str,
    status: u16,
    body: &[u8],
) -> Result<(), &'static str> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    if body.len() > 65536 {
        return Err("auth response too large");
    }
    let body: serde_json::Value = serde_json::from_slice(body).map_err(|_| "invalid auth JSON")?;
    // Whitelist both path and method; query strings and credentials never leave
    // memory in output, command arguments, or error messages.
    let legal = [
        ("POST", "/auth/sign-in/email"),
        ("GET", "/auth/get-session"),
        ("GET", "/auth/organization/list"),
        ("POST", "/auth/sign-out"),
        ("POST", "/auth/device/code"),
        ("POST", "/auth/device/token"),
        ("GET", "/auth/device"),
        ("POST", "/auth/device/approve"),
    ];
    if !legal.contains(&(method, path)) {
        return Err("unsupported auth observation");
    }
    let input = serde_json::to_vec(
        &serde_json::json!({"method":method,"path":path,"status":status,"body":body}),
    )
    .map_err(|_| "cannot serialize auth observation")?;
    struct ChildOwner {
        child: std::process::Child,
        writer: Option<std::thread::JoinHandle<std::io::Result<()>>>,
        reaped: bool,
    }
    impl Drop for ChildOwner {
        fn drop(&mut self) {
            if !self.reaped {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            if let Some(writer) = self.writer.take() {
                let _ = writer.join();
            }
        }
    }
    let child = Command::new(python)
        .arg(validator)
        .arg(document)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot start validator")?;
    let mut owner = ChildOwner {
        child,
        writer: None,
        reaped: false,
    };
    let mut stdin = owner.child.stdin.take().ok_or("validator stdin missing")?;
    owner.writer = Some(
        std::thread::Builder::new()
            .spawn(move || stdin.write_all(&input))
            .map_err(|_| "cannot start validator input")?,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match owner.child.try_wait() {
            Ok(Some(status)) => {
                owner.reaped = true;
                break Some(status);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => break None,
        }
    };
    if status.is_none() {
        return Err("auth wire schema mismatch or timeout");
    }
    let written = owner
        .writer
        .take()
        .ok_or("validator input missing")?
        .join()
        .map_err(|_| "validator input failed")?
        .is_ok();
    if !written || !status.is_some_and(|s| s.success()) {
        return Err("auth wire schema mismatch or timeout");
    }
    Ok(())
}

#[derive(Clone)]
struct AuthCapture {
    python: PathBuf,
    validator: PathBuf,
    document: PathBuf,
    records: Arc<std::sync::Mutex<Vec<Value>>>,
    failed: Arc<AtomicBool>,
}
async fn observe_auth(
    axum::extract::State(capture): axum::extract::State<AuthCapture>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = request.method().as_str().to_string();
    let path = request.uri().path().to_string();
    let routes = [
        "/auth/sign-in/email",
        "/auth/get-session",
        "/auth/organization/list",
        "/auth/sign-out",
        "/auth/device/code",
        "/auth/device/token",
        "/auth/device",
        "/auth/device/approve",
    ];
    let response = next.run(request).await;
    if !routes.contains(&path.as_str()) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 65536)
        .await
        .expect("auth fixture response exceeds capture limit");
    let status = parts.status.as_u16();
    let has_cookie = parts.headers.contains_key("set-cookie");
    let has_cache_control = parts.headers.contains_key("cache-control");
    let c = capture.clone();
    let m = method.clone();
    let p = path.clone();
    let b = bytes.clone();
    let valid = tokio::task::spawn_blocking(move || {
        validate_auth_wire(&c.python, &c.validator, &c.document, &m, &p, status, &b).is_ok()
    })
    .await
    .unwrap_or(false);
    if !valid {
        capture.failed.store(true, Ordering::SeqCst);
    }
    match capture.records.lock() {
        Ok(mut records) => records.push(json!({"method":method,"path":path,"status":status,"schemaValid":valid,"hasSetCookie":has_cookie,"hasCacheControl":has_cache_control})),
        Err(_) => capture.failed.store(true, Ordering::SeqCst),
    }
    axum::response::Response::from_parts(parts, axum::body::Body::from(bytes))
}

// Test-only: all device codes and issued access tokens remain in memory.
async fn device_negative_scenarios(
    client: &reqwest::Client,
    base: &str,
    owner_cookie: &str,
    other_cookie: &str,
    owner_id: &str,
    database: &better_auth::seaorm::sea_orm::DatabaseConnection,
) {
    use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    async fn issue(client: &reqwest::Client, base: &str) -> (String, String) {
        let r = client
            .post(format!("{base}/auth/device/code"))
            .header("Origin", base)
            .json(&json!({"client_id":"pharos-cli"}))
            .send()
            .await
            .unwrap_or_else(|_| panic!("device issuance transport"));
        assert!(r.status() == 200, "device issuance status");
        let v: Value = r
            .json()
            .await
            .unwrap_or_else(|_| panic!("device issuance JSON"));
        (
            v["device_code"]
                .as_str()
                .expect("missing device code")
                .to_owned(),
            v["user_code"]
                .as_str()
                .expect("missing user code")
                .to_owned(),
        )
    }
    async fn poll(client: &reqwest::Client, base: &str, code: &str) -> reqwest::Response {
        client.post(format!("{base}/auth/device/token")).header("Origin",base)
            .json(&json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","client_id":"pharos-cli","device_code":code}))
            .send().await.unwrap_or_else(|_| panic!("device poll transport"))
    }
    async fn error(response: reqwest::Response, status: u16, code: &str) {
        assert!(
            response.status().as_u16() == status,
            "unexpected device rejection status"
        );
        let v: Value = response
            .json()
            .await
            .unwrap_or_else(|_| panic!("device rejection JSON"));
        assert!(
            v["error"].as_str() == Some(code),
            "unexpected device rejection code"
        );
    }
    let (pending, _) = issue(client, base).await;
    error(
        poll(client, base, &pending).await,
        400,
        "authorization_pending",
    )
    .await;

    // A separate code avoids a poll-rate-dependent sleep or any clock mutation.
    let (device, user) = issue(client, base).await;
    let claim = client
        .get(format!("{base}/auth/device"))
        .header("Cookie", owner_cookie)
        .query(&[("user_code", &user)])
        .send()
        .await
        .unwrap_or_else(|_| panic!("claim transport"));
    assert!(claim.status() == 200, "owner claim status");
    let wrong = client
        .post(format!("{base}/auth/device/approve"))
        .header("Origin", base)
        .header("Cookie", other_cookie)
        .json(&json!({"userCode":user}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("wrong principal transport"));
    error(wrong, 403, "access_denied").await;
    let approved = client
        .post(format!("{base}/auth/device/approve"))
        .header("Origin", base)
        .header("Cookie", owner_cookie)
        .json(&json!({"userCode":user}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("approval transport"));
    assert!(approved.status() == 200, "owner approval status");
    let issued = poll(client, base, &device).await;
    assert!(issued.status() == 200, "approved token status");
    let issued: Value = issued.json().await.unwrap_or_else(|_| panic!("token JSON"));
    let token = issued["access_token"]
        .as_str()
        .expect("access token absent");
    let identity = client
        .get(format!("{base}/auth/get-session"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap_or_else(|_| panic!("session transport"));
    assert!(identity.status() == 200, "token session status");
    let identity: Value = identity
        .json()
        .await
        .unwrap_or_else(|_| panic!("session JSON"));
    assert!(
        identity["user"]["id"].as_str() == Some(owner_id),
        "token principal mismatch"
    );
    error(poll(client, base, &device).await, 400, "invalid_grant").await;

    // Backdate only this freshly HTTP-issued row in the isolated fixture store.
    // This avoids sleeping for the real 30-minute expiry or changing production TTL.
    let (expired, expired_user) = issue(client, base).await;
    let result = database
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "UPDATE \"deviceCode\" SET \"expiresAt\" = ? WHERE \"deviceCode\" = ? AND status = ?",
            [
                "2000-01-01T00:00:00+00:00".into(),
                expired.clone().into(),
                "pending".into(),
            ],
        ))
        .await
        .unwrap_or_else(|_| panic!("fixture expiry update"));
    assert!(result.rows_affected() == 1, "fixture expiry row count");
    let claim = client
        .get(format!("{base}/auth/device"))
        .header("Cookie", owner_cookie)
        .query(&[("user_code", &expired_user)])
        .send()
        .await
        .unwrap_or_else(|_| panic!("expired claim transport"));
    error(claim, 400, "expired_token").await;
    error(poll(client, base, &expired).await, 400, "expired_token").await;
    error(poll(client, base, &expired).await, 400, "invalid_grant").await;
}

// A narrow HTTP/1.1 proxy: one request per connection, no payload logging. It
// forwards the enrollment to the real host, reads the complete upstream reply,
// then drops that successful reply once to simulate a lost acknowledgement.
fn read_headers(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut c = [0];
        stream.read_exact(&mut c)?;
        bytes.push(c[0]);
        if bytes.len() > 65536 {
            return Err(std::io::Error::other("headers too large"));
        }
    }
    Ok(bytes)
}
fn length(headers: &str) -> usize {
    headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0)
}
struct ProxyGuard {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ProxyGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct ServerGuard(tokio::task::JoinHandle<()>);
impl Drop for ServerGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}
fn proxy(
    listener: TcpListener,
    upstream: std::net::SocketAddr,
    drop_once: Arc<AtomicBool>,
    commits: Arc<AtomicUsize>,
    enrollment_requests: Arc<AtomicUsize>,
) -> ProxyGuard {
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = std::thread::spawn(move || {
        let mut workers = Vec::new();
        while !stopped.load(Ordering::SeqCst) {
            let mut client = match listener.accept() {
                Ok((client, _)) => client,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            let upstream = upstream;
            let drop_once = drop_once.clone();
            let commits = commits.clone();
            let enrollment_requests = enrollment_requests.clone();
            workers.push(std::thread::spawn(move || {
                let result = (|| -> std::io::Result<()> {
                    client.set_read_timeout(Some(Duration::from_secs(30)))?;
                    client.set_write_timeout(Some(Duration::from_secs(30)))?;
                    let headers = read_headers(&mut client)?;
                    let text = String::from_utf8(headers).map_err(std::io::Error::other)?;
                    let is_enroll = text
                        .lines()
                        .next()
                        .unwrap_or("")
                        .contains("/nodes/enrollments ");
                    if is_enroll {
                        enrollment_requests.fetch_add(1, Ordering::SeqCst);
                    }
                    let mut body = vec![0; length(&text)];
                    client.read_exact(&mut body)?;
                    let mut server =
                        TcpStream::connect_timeout(&upstream, Duration::from_secs(30))?;
                    server.set_read_timeout(Some(Duration::from_secs(30)))?;
                    server.set_write_timeout(Some(Duration::from_secs(30)))?;
                    for line in text.lines().filter(|line| {
                        !line.is_empty() && !line.to_ascii_lowercase().starts_with("connection:")
                    }) {
                        write!(server, "{line}\r\n")?;
                    }
                    server.write_all(b"Connection: close\r\n\r\n")?;
                    server.write_all(&body)?;
                    let response_headers = read_headers(&mut server)?;
                    let response_text = String::from_utf8_lossy(&response_headers);
                    let mut response_body = Vec::new();
                    server.read_to_end(&mut response_body)?;
                    if is_enroll && drop_once.load(Ordering::SeqCst) {
                        if response_text.starts_with("HTTP/1.1 200 ") {
                            commits.fetch_add(1, Ordering::SeqCst);
                            drop_once.store(false, Ordering::SeqCst);
                            return Ok(());
                        }
                    }
                    client.write_all(&response_headers)?;
                    client.write_all(&response_body)?;
                    Ok(())
                })();
                if result.is_err() {
                    eprintln!("loopback proxy transport failed");
                }
            }));
        }
        for worker in workers {
            let _ = worker.join();
        }
    });
    ProxyGuard {
        stop,
        thread: Some(thread),
    }
}
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    for group in data.chunks(3) {
        let n = ((group[0] as u32) << 16)
            | ((group.get(1).copied().unwrap_or(0) as u32) << 8)
            | group.get(2).copied().unwrap_or(0) as u32;
        result.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        result.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        result.push(if group.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        result.push(if group.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    result
}
fn private(path: &Path, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}
// Concurrently drain both pipes. On overflow continue draining while notifying the
// owner, which immediately kills/reaps the child; never print captured contents.
const CHILD_OUTPUT_LIMIT: usize = 65536;
struct ControlledChild {
    child: Option<std::process::Child>,
    readers: Vec<std::thread::JoinHandle<Result<Vec<u8>, &'static str>>>,
    stop_readers: Arc<AtomicBool>,
}
impl Drop for ControlledChild {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stop_readers.store(true, Ordering::Release);
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}
fn drain_child_pipe(
    mut source: impl Read,
    signal: mpsc::Sender<&'static str>,
    stop: Arc<AtomicBool>,
    mut prompt: Option<mpsc::Sender<String>>,
) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 4096];
    let mut overflow = false;
    loop {
        match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !overflow && bytes.len() + n <= CHILD_OUTPUT_LIMIT {
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.iter().position(|b| *b == b'\n') {
                        if let Some(tx) = prompt.take() {
                            match std::str::from_utf8(&bytes[..end]) {
                                Ok(line) => {
                                    let _ = tx.send(line.to_owned());
                                }
                                Err(_) => {
                                    let _ = signal.send("invalid prompt");
                                    return Err("invalid prompt");
                                }
                            }
                        }
                    }
                } else if !overflow {
                    overflow = true;
                    let _ = signal.send("output limit exceeded");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = signal.send("output read failed");
                return Err("output read failed");
            }
        }
    }
    if overflow {
        Err("output limit exceeded")
    } else {
        Ok(bytes)
    }
}
fn start_controlled(
    cli: &Path,
    args: &[&str],
    prompt: Option<mpsc::Sender<String>>,
) -> Result<(ControlledChild, mpsc::Receiver<&'static str>), &'static str> {
    use std::os::fd::AsRawFd;
    let child = Command::new(cli)
        .env_clear()
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "spawn failed")?;
    let stop_readers = Arc::new(AtomicBool::new(false));
    let mut owner = ControlledChild {
        child: Some(child),
        readers: Vec::new(),
        stop_readers: stop_readers.clone(),
    };
    let stdout = owner
        .child
        .as_mut()
        .unwrap()
        .stdout
        .take()
        .ok_or("stdout unavailable")?;
    let stderr = owner
        .child
        .as_mut()
        .unwrap()
        .stderr
        .take()
        .ok_or("stderr unavailable")?;
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err("cannot configure output pipe");
        }
    }
    let (signal, notices) = mpsc::channel();
    let out_signal = signal.clone();
    let out_stop = stop_readers.clone();
    owner.readers.push(std::thread::spawn(move || {
        drain_child_pipe(stdout, out_signal, out_stop, None)
    }));
    owner.readers.push(std::thread::spawn(move || {
        drain_child_pipe(stderr, signal, stop_readers, prompt)
    }));
    Ok((owner, notices))
}
fn finish_controlled(
    mut owner: ControlledChild,
    status: std::process::ExitStatus,
) -> Result<std::process::Output, &'static str> {
    // try_wait reaped the child. Drain and join both readers even after exit.
    owner.child.take();
    owner.stop_readers.store(true, Ordering::Release);
    let readers = std::mem::take(&mut owner.readers);
    let mut outputs = Vec::new();
    let mut failed = None;
    for reader in readers {
        match reader.join() {
            Ok(Ok(data)) => outputs.push(data),
            Ok(Err(e)) => {
                failed = Some(e);
                outputs.push(Vec::new());
            }
            Err(_) => {
                failed = Some("output reader panicked");
                outputs.push(Vec::new());
            }
        }
    }
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(std::process::Output {
        status,
        stdout: outputs.remove(0),
        stderr: outputs.remove(0),
    })
}
fn bounded_command(
    cli: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<std::process::Output, &'static str> {
    let (mut owner, notices) = start_controlled(cli, args, None)?;
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        if let Ok(error) = notices.try_recv() {
            return Err(error);
        }
        match owner.child.as_mut().unwrap().try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => (),
            Err(_) => return Err("child wait failed"),
        }
        if std::time::Instant::now() >= deadline {
            return Err("child timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    finish_controlled(owner, status)
}
fn command(cli: &Path, _root: &Path, args: &[&str], success: bool) -> Value {
    let output = bounded_command(cli, args, Duration::from_secs(45))
        .expect("CLI child did not finish safely");
    assert_eq!(
        output.status.success(),
        success,
        "CLI unexpected exit for {}",
        args[0]
    );
    if success {
        serde_json::from_slice(&output.stdout).expect("CLI must emit JSON")
    } else {
        Value::Null
    }
}

#[test]
fn controlled_child_rejects_timeout_and_both_output_floods() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let timeout = bounded_command(Path::new("/bin/sleep"), &["10"], Duration::from_millis(150));
    assert!(matches!(timeout, Err("child timed out")));
    // Shell builtins only: no child-process tree to leave behind.
    for script in [
        "while :; do printf 012345678901234567890123456789; done",
        "while :; do printf 012345678901234567890123456789 >&2; done",
    ] {
        let flood = bounded_command(
            Path::new("/bin/sh"),
            &["-c", script],
            Duration::from_secs(5),
        );
        assert!(matches!(flood, Err("output limit exceeded")));
    }
}

// Prompt, approval and exit share one deadline and the same bounded pipe owner.
async fn prompt_command<F, Fut>(
    cli: &Path,
    args: &[&str],
    timeout: Duration,
    approve: F,
) -> Result<std::process::Output, &'static str>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<(), &'static str>>,
{
    let (tx, rx) = mpsc::channel();
    let (mut owner, notices) = start_controlled(cli, args, Some(tx))?;
    let deadline = tokio::time::Instant::now() + timeout;
    let line = loop {
        if let Ok(error) = notices.try_recv() {
            return Err(error);
        }
        match rx.try_recv() {
            Ok(line) => break line,
            Err(mpsc::TryRecvError::Disconnected) => return Err("prompt unavailable"),
            Err(mpsc::TryRecvError::Empty) => (),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("child timed out");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let approve = approve(line);
    tokio::pin!(approve);
    loop {
        if let Ok(error) = notices.try_recv() {
            return Err(error);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("child timed out");
        }
        tokio::select! {
            result = &mut approve => { result?; break; },
            _ = tokio::time::sleep(Duration::from_millis(10)) => (),
        }
    }
    let status = loop {
        if let Ok(error) = notices.try_recv() {
            return Err(error);
        }
        match owner.child.as_mut().unwrap().try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => (),
            Err(_) => return Err("child wait failed"),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("child timed out");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    finish_controlled(owner, status)
}
async fn invited_device_login(
    cli: &Path,
    base: &str,
    session: &Path,
    cookie: &str,
    client: &reqwest::Client,
) {
    let args = [
        "identity",
        "login",
        "--base-url",
        base,
        "--origin",
        base,
        "--cookie-file",
        session.to_str().unwrap(),
    ];
    let output = prompt_command(cli, &args, Duration::from_secs(30), |line| async move {
        let code = line
            .trim()
            .rsplit_once("enter code ")
            .ok_or("device prompt missing")?
            .1;
        let claim = client
            .get(format!("{base}/auth/device"))
            .header("Cookie", cookie)
            .query(&[("user_code", code)])
            .send()
            .await
            .map_err(|_| "device claim failed")?;
        if claim.status() != 200 {
            return Err("device claim rejected");
        }
        let approve = client
            .post(format!("{base}/auth/device/approve"))
            .header("Origin", base)
            .header("Cookie", cookie)
            .json(&json!({"userCode":code}))
            .send()
            .await
            .map_err(|_| "device approval failed")?;
        if approve.status() != 200 {
            return Err("device approval rejected");
        }
        Ok(())
    })
    .await
    .expect("device login did not finish safely");
    assert!(output.status.success(), "device login failed");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["authenticated"], true);
    let saved: Value = serde_json::from_slice(&std::fs::read(session).unwrap()).unwrap();
    let token = saved["accessToken"].as_str().unwrap();
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(
            !text.contains("SyntheticPassword123!")
                && !text.contains(token)
                && !text.contains("phn1_")
        );
    }
    assert_eq!(
        std::fs::metadata(session).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[tokio::test]
async fn prompt_child_limits_and_deadline_cover_entire_flow() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let scenarios = [
        (
            "printf 'enter code ABC\\n' >&2; while :; do printf 012345678901234567890123456789; done",
            "output limit exceeded",
        ),
        (
            "printf 'enter code ABC\\n' >&2; while :; do printf 012345678901234567890123456789 >&2; done",
            "output limit exceeded",
        ),
        (
            "printf 'enter code ABC\\n' >&2; while :; do :; done",
            "child timed out",
        ),
    ];
    for (script, expected) in scenarios {
        let result = prompt_command(
            Path::new("/bin/sh"),
            &["-c", script],
            Duration::from_millis(500),
            |_| async { Ok(()) },
        )
        .await;
        assert!(matches!(result, Err(error) if error == expected));
    }
    let result = prompt_command(
        Path::new("/bin/sh"),
        &["-c", "printf 'enter code ABC\\n' >&2; printf ok"],
        Duration::from_secs(2),
        |line| async move {
            assert_eq!(line, "enter code ABC");
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"ok");
    let result = prompt_command(
        Path::new("/bin/sh"),
        &["-c", "printf 'enter code ABC\\n' >&2; while :; do :; done"],
        Duration::from_millis(150),
        |_| async { std::future::pending::<Result<(), &'static str>>().await },
    )
    .await;
    assert!(matches!(result, Err("child timed out")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an explicitly supplied CLI and new isolated test root"]
async fn cli_device_login_node_recovery_and_logout() {
    let cli = PathBuf::from(std::env::var_os("PHAROS_ACCEPTANCE_CLI").expect("CLI path required"));
    let root = PathBuf::from(std::env::var_os("PHAROS_ACCEPTANCE_ROOT").expect("root required"));
    assert!(cli.is_absolute() && cli.is_file() && root.is_absolute() && root.is_dir());
    // Explicit opt-in distinguishes the private installer link from the direct-CLI CI gate.
    if std::env::var_os("PHAROS_REQUIRE_INSTALLED_LINK").is_some() {
        use sha2::{Digest, Sha256};
        let installer_root = PathBuf::from(
            std::env::var_os("PHAROS_ACCEPTANCE_INSTALLER_ROOT").expect("installer root required"),
        );
        let expected_link = installer_root.join("fixture-home/.local/bin/pharos");
        let expected_helper = installer_root.join("Pharos.app/Contents/Helpers/pharos");
        assert_eq!(cli, expected_link);
        assert!(
            std::fs::symlink_metadata(&cli)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            cli.canonicalize().unwrap(),
            expected_helper.canonicalize().unwrap()
        );
        let digest = format!(
            "{:x}",
            Sha256::digest(std::fs::read(&expected_helper).unwrap())
        );
        let expected_hash =
            std::env::var("PHAROS_ACCEPTANCE_HELPER_SHA256").expect("helper hash required");
        assert_eq!(digest, expected_hash);
        assert_eq!(
            format!("{:x}", Sha256::digest(std::fs::read(&cli).unwrap())),
            expected_hash
        );
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let base = format!("http://{authority}");
    // Only the test bypasses the HTTPS constructor; actual production validation stays intact.
    let mut config = pharos_server_host::HostConfig::new("https://example.test").unwrap();
    config.origin = base.clone();
    config.authority = authority;
    let data = root.join("data");
    let web = root.join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let secret = "synthetic-isolated-test-secret-32-bytes";
    let state = initialize_new(
        &data,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@example.test",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let identity_path = data.join("identity.sqlite");
    let tenant = state.tenant_id.unwrap();
    let app = pharos_server_host::router(data, web, secret.into(), config)
        .await
        .unwrap();
    let capture = std::env::var_os("PHAROS_AUTH_SCHEMA_DOCUMENT").map(|document| AuthCapture {
        document: document.into(),
        python: std::env::var_os("PHAROS_AUTH_SCHEMA_PYTHON")
            .expect("validator Python required")
            .into(),
        validator: std::env::var_os("PHAROS_AUTH_SCHEMA_VALIDATOR")
            .expect("validator script required")
            .into(),
        records: Arc::new(std::sync::Mutex::new(Vec::new())),
        failed: Arc::new(AtomicBool::new(false)),
    });
    let app = if let Some(capture) = &capture {
        app.layer(axum::middleware::from_fn_with_state(
            capture.clone(),
            observe_auth,
        ))
    } else {
        app
    };
    let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_addr = server_listener.local_addr().unwrap();
    assert!(server_addr.ip().is_loopback());
    let mut server = ServerGuard(tokio::spawn(async move {
        axum::serve(server_listener, app).await.unwrap()
    }));
    let drop_once = Arc::new(AtomicBool::new(false));
    let commits = Arc::new(AtomicUsize::new(0));
    let enrollment_requests = Arc::new(AtomicUsize::new(0));
    let proxy_guard = proxy(
        listener,
        server_addr,
        drop_once.clone(),
        commits.clone(),
        enrollment_requests.clone(),
    );
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{base}/auth/sign-in/email"))
        .header("Origin", &base)
        .json(&json!({"email":"owner@example.test","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let session = root.join("session.json");
    let session_s = session.to_str().unwrap();
    invited_device_login(&cli, &base, &session, &cookie, &client).await;
    assert_eq!(
        std::fs::metadata(&session).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Real BetterAuth device session from the login above; never print it.
    let saved: Value = serde_json::from_slice(&std::fs::read(&session).unwrap()).unwrap();
    assert_eq!(saved["authKind"], "userBearer");
    let token = saved["accessToken"].as_str().unwrap();
    let prefix = format!("{base}/api/v1/tenants/{tenant}");
    let channel = client
        .post(format!("{prefix}/channels"))
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .header("Idempotency-Key", "human-device-channel")
        .json(&json!({"name":"human-device"}))
        .send()
        .await
        .unwrap();
    assert_eq!(channel.status(), 200);
    let channel: Value = channel.json().await.unwrap();
    let channel = channel["id"].as_str().unwrap().to_owned();
    let thread = client
        .post(format!("{prefix}/channels/{channel}/threads"))
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .header("Idempotency-Key", "human-device-thread")
        .json(&json!({"title":"human-device"}))
        .send()
        .await
        .unwrap();
    assert_eq!(thread.status(), 200);
    let thread: Value = thread.json().await.unwrap();
    let thread = thread["id"].as_str().unwrap().to_owned();
    let collection = format!("{prefix}/channels/{channel}/human-requests");
    let create_file = root.join("human-create.json");
    private(&create_file, br#"{"kind":"clarification","question":"Synthetic question","options":[],"eligible":"members","expiresAt":null}"#);
    let cli_task = cli.clone();
    let root_task = root.clone();
    let base_task = base.clone();
    let session_task = session.clone();
    let tenant_task = tenant.clone();
    let channel_task = channel.clone();
    let thread_task = thread.clone();
    let created = tokio::task::spawn_blocking(move || {
        let args = [
            "human-request",
            "create",
            "--base-url",
            &base_task,
            "--origin",
            &base_task,
            "--cookie-file",
            session_task.to_str().unwrap(),
            "--tenant",
            &tenant_task,
            "--channel",
            &channel_task,
            "--thread",
            &thread_task,
            "--body-file",
            create_file.to_str().unwrap(),
            "--idempotency-key",
            "human-device-create",
        ];
        command(&cli_task, &root_task, &args, true)
    })
    .await
    .unwrap();
    let id = created["request"]["id"].as_str().unwrap().to_owned();
    let revision = created["request"]["revision"].as_i64().unwrap();
    let list = client
        .get(&collection)
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(list.status(), 200);
    assert_eq!(list.headers().get("cache-control").unwrap(), "no-store");
    let list: Value = list.json().await.unwrap();
    assert!(
        list["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == id && r["revision"] == revision)
    );
    let cli_task = cli.clone();
    let root_task = root.clone();
    let base_task = base.clone();
    let session_task = session.clone();
    let tenant_task = tenant.clone();
    let channel_task = channel.clone();
    let id_task = id.clone();
    tokio::task::spawn_blocking(move || {
        let common = ["--base-url",base_task.as_str(),"--origin",base_task.as_str(),"--cookie-file",session_task.to_str().unwrap(),"--tenant",tenant_task.as_str(),"--channel",channel_task.as_str()];
        let mut list=vec!["human-request","list"]; list.extend(common);
        let rows=command(&cli_task,&root_task,&list,true);
        assert!(rows["requests"].as_array().unwrap().iter().any(|r|r["id"]==id_task && r["revision"]==revision));
        let answer=root_task.join("human-answer.json");
        private(&answer,format!("{{\"revision\":{revision},\"answer\":{{\"optionId\":null,\"text\":\"synthetic answer\"}}}}").as_bytes());
        let mut decide=vec!["human-request","decide"];decide.extend(common);decide.extend(["--request",&id_task,"--body-file",answer.to_str().unwrap(),"--idempotency-key","human-device-decision"]);
        let receipt=command(&cli_task,&root_task,&decide,true);
        assert_eq!(receipt["requestId"],id_task); assert_eq!(receipt["revision"],revision);
        assert!(receipt.get("answer").is_none());
    }).await.unwrap();
    let stale = client
        .post(format!("{collection}/{id}/decisions"))
        .header("Origin", &base)
        .header("Idempotency-Key", "human-device-stale")
        .bearer_auth(token)
        .json(&json!({"revision":revision+1,"answer":{"optionId":null,"text":"synthetic answer"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    assert_eq!(stale.headers().get("cache-control").unwrap(), "no-store");
    let stale: Value = stale.json().await.unwrap();
    assert_eq!(stale["error"]["code"], "conflict");
    for (invalid, status, code) in [
        ("Bearer pha1_synthetic", 401, "unauthorized"),
        ("Bearer phn1_synthetic", 401, "unauthorized"),
        ("Basic synthetic", 400, "invalidRequest"),
        ("Bearer", 400, "invalidRequest"),
    ] {
        let result = client
            .get(&collection)
            .header("Authorization", invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), status);
        assert_eq!(result.headers().get("cache-control").unwrap(), "no-store");
        let value: Value = result.json().await.unwrap();
        assert_eq!(value["error"]["code"], code);
    }
    let mixed = client
        .get(&collection)
        .header("Cookie", &cookie)
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(mixed.status(), 400);
    assert_eq!(mixed.headers().get("cache-control").unwrap(), "no-store");
    let mixed: Value = mixed.json().await.unwrap();
    assert_eq!(mixed["error"]["code"], "invalidRequest");
    let duplicate = client
        .get(&collection)
        .header("Authorization", format!("Bearer {token}"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 400);
    assert_eq!(
        duplicate.headers().get("cache-control").unwrap(),
        "no-store"
    );
    let duplicate: Value = duplicate.json().await.unwrap();
    assert_eq!(duplicate["error"]["code"], "invalidRequest");
    let bad_origin = client
        .post(format!("{collection}/{id}/decisions"))
        .header("Origin", "https://invalid.example")
        .header("Idempotency-Key", "human-device-bad-origin")
        .bearer_auth(token)
        .json(&json!({"revision":revision,"answer":{"optionId":null,"text":"synthetic answer"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);
    assert_eq!(
        bad_origin.headers().get("cache-control").unwrap(),
        "no-store"
    );
    let bad_origin: Value = bad_origin.json().await.unwrap();
    assert_eq!(bad_origin["error"]["code"], "forbidden");
    // A second real tenant member is invited while the owner remains active.
    let invited = client
        .post(format!("{prefix}/invitations"))
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .json(&json!({"email":"reviewer@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invited.status(), 200);
    let invited: Value = invited.json().await.unwrap();
    let invitation = invited["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let accepted = client.post(format!("{base}/api/v1/invitations/accept"))
        .header("Origin", &base).json(&json!({"token":invitation,"name":"Reviewer fixture","password":"SyntheticPassword123!"})).send().await.unwrap();
    assert_eq!(accepted.status(), 200);
    if capture.is_some() {
        let invalid = client
            .post(format!("{base}/auth/sign-in/email"))
            .header("Origin", &base)
            .json(&json!({"email":"reviewer@example.test","password":"wrong-synthetic-password"}))
            .send()
            .await
            .unwrap();
        assert_eq!(invalid.status(), 401);
        let approve = client
            .post(format!("{base}/auth/device/approve"))
            .header("Origin", &base)
            .json(&json!({"userCode":"not-a-valid-code"}))
            .send()
            .await
            .unwrap();
        assert_eq!(approve.status(), 401);
        let invalid_code = client
            .post(format!("{base}/auth/device/code"))
            .header("Origin", &base)
            .json(&json!({"client_id":"not-pharos-cli"}))
            .send()
            .await
            .unwrap();
        assert_eq!(invalid_code.status(), 400);
    }
    let login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header("Origin", &base)
        .json(&json!({"email":"reviewer@example.test","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let reviewer_cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    if capture.is_some() {
        let orgs = client
            .get(format!("{base}/auth/organization/list"))
            .header("Cookie", &reviewer_cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(orgs.status(), 200);
    }
    let who = client
        .get(format!("{base}/auth/get-session"))
        .header("Cookie", &reviewer_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(who.status(), 200);
    let who: Value = who.json().await.unwrap();
    let reviewer = who["user"]["id"].as_str().unwrap();
    // Box this substantial fixture branch so it does not inflate the outer test future.
    Box::pin(async {
    let invited_session = root.join("invited-session.json");
    let owner_id = client.get(format!("{base}/auth/get-session")).header("Cookie", &cookie)
        .send().await.unwrap().json::<Value>().await.unwrap()["user"]["id"].as_str().unwrap().to_owned();
    assert_ne!(reviewer, owner_id);
    if std::env::var_os("PHAROS_TEST_DEVICE_NEGATIVES").is_some() {
        let mut identity_options = better_auth::seaorm::sea_orm::ConnectOptions::new(format!("sqlite://{}?mode=rw", identity_path.display()));
        identity_options.sqlx_logging(false);
        let identity_db = better_auth::seaorm::sea_orm::Database::connect(identity_options).await
            .unwrap_or_else(|_| panic!("cannot open fixture identity database"));
        let bounded_client = reqwest::Client::builder().timeout(Duration::from_secs(30))
            .build().unwrap_or_else(|_| panic!("cannot create bounded device client"));
        Box::pin(device_negative_scenarios(&bounded_client, &base, &cookie, &reviewer_cookie, &owner_id, &identity_db)).await;
    }
    // A second *real* organization/tenant, owned by bootstrap owner only.
    let org_response = client.post(format!("{base}/auth/organization/create"))
        .header("Origin", &base).header("Cookie", &cookie)
        .json(&json!({"name":"Other fixture","slug":"other-fixture"})).send().await.unwrap();
    assert_eq!(org_response.status(), 200);
    let org: Value = org_response.json().await.unwrap();
    let org_id = org["id"].as_str().unwrap();
    let provision = client.post(format!("{base}/api/v1/organizations/{org_id}/tenant"))
        .header("Origin", &base).header("Cookie", &cookie).send().await.unwrap();
    assert_eq!(provision.status(), 200);
    let second: Value = provision.json().await.unwrap();
    let second_tenant = second["tenantId"].as_str().unwrap().to_owned();
    assert_ne!(second_tenant, tenant);
    // The device protocol is not pre-bound to an intended principal. An owner-approved
    // login must identify the owner and fail the invitee equality check, not invent a server denial.
    let owner_control = root.join("owner-control-session.json");
    invited_device_login(&cli, &base, &owner_control, &cookie, &client).await;
    let cli2 = cli.clone(); let root2 = root.clone(); let base2 = base.clone(); let control2 = owner_control.clone();
    let control = tokio::task::spawn_blocking(move || command(&cli2, &root2,
        &["identity","status","--base-url",&base2,"--origin",&base2,"--cookie-file",control2.to_str().unwrap()], true)).await.unwrap();
    assert_eq!(control["principal"]["id"], owner_id);
    assert_ne!(control["principal"]["id"], reviewer);
    let cli2 = cli.clone(); let root2 = root.clone(); let base2 = base.clone(); let control2 = owner_control.clone();
    tokio::task::spawn_blocking(move || command(&cli2, &root2,
        &["identity","logout","--base-url",&base2,"--origin",&base2,"--cookie-file",control2.to_str().unwrap()], true)).await.unwrap();
    assert!(!owner_control.exists());
    for attempt in 0..2 {
        invited_device_login(&cli, &base, &invited_session, &reviewer_cookie, &client).await;
        let cli2 = cli.clone(); let root2 = root.clone(); let base2 = base.clone(); let session2 = invited_session.clone();
        let status = tokio::task::spawn_blocking(move || {
            command(&cli2, &root2, &["identity","status","--base-url",&base2,"--origin",&base2,"--cookie-file",session2.to_str().unwrap()], true)
        }).await.unwrap();
        assert_eq!(status["principal"]["id"], reviewer);
        assert!(status["tenants"].as_array().unwrap().iter().any(|v| v["tenantId"] == tenant));
        assert_ne!(status["principal"]["id"], owner_id);
        let saved: Value = serde_json::from_slice(&std::fs::read(&invited_session).unwrap()).unwrap();
        let invited_token = saved["accessToken"].as_str().unwrap();
        assert!(!status.to_string().contains(invited_token));
        let denied = client.get(format!("{base}/api/v1/tenants/{second_tenant}/invitations"))
            .bearer_auth(invited_token).send().await.unwrap();
        assert_eq!(denied.status(), 403);
        if attempt == 0 {
            let cli2 = cli.clone(); let root2 = root.clone(); let base2 = base.clone();
            let session2 = invited_session.clone(); let tenant2 = tenant.clone();
            let drop_next = drop_once.clone(); let commit_count = commits.clone();
            let request_count = enrollment_requests.clone();
            tokio::task::spawn_blocking(move || {
                let node = root2.join("invited-node"); std::fs::create_dir(&node).unwrap();
                let key = SigningKey::from_bytes(&[19;32]);
                private(&node.join("signing.key"), &key.to_bytes());
                private(&node.join("node-identity.json"), json!({"deviceId":"invited-node","signingPublicKeyB64":base64(key.verifying_key().as_bytes())}).to_string().as_bytes());
                let device = root2.join("invited-device.json");
                let enroll = ["node","enroll","--base-url",&base2,"--origin",&base2,"--cookie-file",session2.to_str().unwrap(),"--tenant",&tenant2,"--node-dir",node.to_str().unwrap(),"--device-file",device.to_str().unwrap()];
                let before = commit_count.load(Ordering::SeqCst);
                let requests_before = request_count.load(Ordering::SeqCst);
                drop_next.store(true, Ordering::SeqCst);
                let output = bounded_command(&cli2, &enroll, Duration::from_secs(45)).expect("enrollment child did not finish safely");
                assert!(!output.status.success());
                assert_eq!(commit_count.load(Ordering::SeqCst), before + 1, "invited enrollment was not committed before dropped response");
                let receipt = root2.join("invited-device.json.enrollment-pending");
                assert_eq!(std::fs::metadata(&receipt).unwrap().permissions().mode() & 0o777, 0o600);
                let pending: Value = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
                assert_eq!(pending["state"], "enrollment_uncertain");
                let node_id = pending["nodeId"].as_str().unwrap();
                let displayed = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                let session_data: Value = serde_json::from_slice(&std::fs::read(&session2).unwrap()).unwrap();
                let session_token = session_data["accessToken"].as_str().unwrap();
                assert!(!displayed.contains("SyntheticPassword123!") && !displayed.contains("phn1_") && !displayed.contains(session_token));
                if device.exists() {
                    let bytes = std::fs::read(&device).unwrap();
                    assert!(serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.get("credential").cloned()).is_none());
                }
                command(&cli2, &root2, &enroll, false);
                assert_eq!(commit_count.load(Ordering::SeqCst), before + 1);
                assert_eq!(request_count.load(Ordering::SeqCst), requests_before + 1, "uncertain retry must not send another enrollment POST");
                let revoke = ["node","revoke","--base-url",&base2,"--origin",&base2,"--cookie-file",session2.to_str().unwrap(),"--tenant",&tenant2,"--node-id",node_id];
                command(&cli2, &root2, &revoke, true);
                if device.exists() { std::fs::remove_file(&device).unwrap(); }
                std::fs::remove_file(&receipt).unwrap();
                command(&cli2, &root2, &enroll, true);
                let status = ["node","status","--base-url",&base2,"--origin",&base2,"--tenant",&tenant2,"--device-file",device.to_str().unwrap()];
                assert_eq!(command(&cli2, &root2, &status, true)["active"], true);
                let revoke = ["node","revoke","--base-url",&base2,"--origin",&base2,"--cookie-file",session2.to_str().unwrap(),"--tenant",&tenant2,"--device-file",device.to_str().unwrap()];
                command(&cli2, &root2, &revoke, true);
                assert!(!device.exists());
            }).await.unwrap();
        }
        let cli2 = cli.clone(); let root2 = root.clone(); let base2 = base.clone(); let session2 = invited_session.clone();
        tokio::task::spawn_blocking(move || command(&cli2, &root2,
            &["identity","logout","--base-url",&base2,"--origin",&base2,"--cookie-file",session2.to_str().unwrap()], true)).await.unwrap();
        assert!(!invited_session.exists());
    }
    }).await;
    let member_path = format!("{prefix}/channels/{channel}/members/{reviewer}");
    let role = client
        .put(&member_path)
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .json(&json!({"role":"reviewer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(role.status(), 200);
    let review = client.post(format!("{prefix}/channels/{channel}/threads/{thread}/human-requests"))
        .header("Origin", &base).header("Cookie", &cookie).header("Idempotency-Key", "role-review")
        .json(&json!({"kind":"approval","question":"Synthetic review","options":[{"id":"approve","label":"Approve"}],"eligible":"reviewers","expiresAt":null})).send().await.unwrap();
    assert_eq!(review.status(), 200);
    let review: Value = review.json().await.unwrap();
    let review_id = review["request"]["id"].as_str().unwrap();
    let review_rev = review["request"]["revision"].as_i64().unwrap();
    let visible = client
        .get(&collection)
        .header("Cookie", &reviewer_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(visible.status(), 200);
    let visible: Value = visible.json().await.unwrap();
    assert!(
        visible["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == review_id)
    );
    let sibling = client.post(format!("{prefix}/channels/{channel}/threads/{thread}/human-requests"))
        .header("Origin", &base).header("Cookie", &cookie).header("Idempotency-Key", "role-review-positive")
        .json(&json!({"kind":"approval","question":"Synthetic positive review","options":[{"id":"approve","label":"Approve"}],"eligible":"reviewers","expiresAt":null})).send().await.unwrap();
    assert_eq!(sibling.status(), 200);
    let sibling: Value = sibling.json().await.unwrap();
    let sibling_id = sibling["request"]["id"].as_str().unwrap();
    let sibling_rev = sibling["request"]["revision"].as_i64().unwrap();
    let approved = client
        .post(format!("{collection}/{sibling_id}/decisions"))
        .header("Origin", &base)
        .header("Cookie", &reviewer_cookie)
        .header("Idempotency-Key", "review-positive")
        .json(&json!({"revision":sibling_rev,"answer":{"optionId":"approve","text":null}}))
        .send()
        .await
        .unwrap();
    assert_eq!(approved.status(), 200);
    let approved: Value = approved.json().await.unwrap();
    assert_eq!(approved["decision"]["requestId"], sibling_id);
    assert_eq!(approved["decision"]["revision"], sibling_rev);
    let downgraded = client
        .put(&member_path)
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .json(&json!({"role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(downgraded.status(), 200);
    let denied = client
        .post(format!("{collection}/{review_id}/decisions"))
        .header("Origin", &base)
        .header("Cookie", &reviewer_cookie)
        .header("Idempotency-Key", "revoked-review")
        .json(&json!({"revision":review_rev,"answer":{"optionId":"approve","text":null}}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 404);
    assert_eq!(denied.headers().get("cache-control").unwrap(), "no-store");
    let denied: Value = denied.json().await.unwrap();
    assert_eq!(denied["error"]["code"], "notFound");
    let owner_check = client
        .get(&collection)
        .header("Cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_check.status(), 200);
    let owner_check: Value = owner_check.json().await.unwrap();
    assert!(
        owner_check["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == review_id
                && r["revision"] == review_rev
                && r["state"] == "pending")
    );
    // Real registered Agent credential: no payload or credential is printed.
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1000;
    let registered = client
        .post(format!("{prefix}/agents"))
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .json(&json!({"name":"synthetic-agent","expiresAt":expiry,"capabilities":["channel.read"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(registered.status(), 201);
    let registered: Value = registered.json().await.unwrap();
    let agent_token = registered["token"].as_str().unwrap();
    assert!(agent_token.starts_with("pha1_"));
    let agent_id = registered["agent"]["id"].as_str().unwrap();
    let member = client
        .put(format!("{prefix}/channels/{channel}/agents/{agent_id}"))
        .header("Origin", &base)
        .header("Cookie", &cookie)
        .json(&json!({"role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(member.status(), 200);
    let agent_read = client
        .get(format!("{prefix}/channels/{channel}/threads"))
        .bearer_auth(agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(agent_read.status(), 200);
    for write in [false, true] {
        let response = if write {
            client
                .post(format!("{collection}/{id}/decisions"))
                .header("Origin", &base)
                .header("Idempotency-Key", "agent-denied")
                .bearer_auth(agent_token)
                .json(&json!({"revision":revision,"answer":{"optionId":null,"text":"synthetic"}}))
                .send()
                .await
                .unwrap()
        } else {
            client
                .get(&collection)
                .bearer_auth(agent_token)
                .send()
                .await
                .unwrap()
        };
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["code"], "unauthorized");
    }
    let client_node = client.clone();
    let collection_node = collection.clone();
    let id_node = id.clone();
    let origin_node = base.clone();
    let cli2 = cli.clone();
    let root2 = root.clone();
    let base2 = base.clone();
    let session2 = session.clone();
    tokio::task::spawn_blocking(move || {
        let session = session2.to_str().unwrap();
        let common = ["--base-url", base2.as_str(), "--origin", base2.as_str(), "--cookie-file", session];
        let mut status = vec!["identity", "status"]; status.extend(common); command(&cli2, &root2, &status, true);
        let node = root2.join("node"); std::fs::create_dir(&node).unwrap();
        let key = SigningKey::from_bytes(&[7;32]);
        private(&node.join("signing.key"), &key.to_bytes());
        private(&node.join("node-identity.json"), json!({"deviceId":"fixture-node","signingPublicKeyB64":base64(key.verifying_key().as_bytes())}).to_string().as_bytes());
        let device = root2.join("device.json"); let device_s = device.to_str().unwrap(); let node_s = node.to_str().unwrap();
        let enroll = ["node", "enroll", "--base-url", &base2, "--origin", &base2, "--cookie-file", session, "--tenant", &tenant, "--node-dir", node_s, "--device-file", device_s];
        let previous_commits = commits.load(Ordering::SeqCst);
        drop_once.store(true, Ordering::SeqCst);
        command(&cli2, &root2, &enroll, false);
        assert_eq!(commits.load(Ordering::SeqCst), previous_commits + 1, "proxy did not observe committed enrollment response");
        let receipt = root2.join("device.json.enrollment-pending");
        assert_eq!(std::fs::metadata(&receipt).unwrap().permissions().mode() & 0o777, 0o600);
        let pending: Value = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
        assert_eq!(pending["state"], "enrollment_uncertain");
        if device.exists() {
            let bytes = std::fs::read(&device).unwrap();
            assert!(serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.get("credential").cloned()).is_none(), "uncertain enrollment exposed a usable credential");
        }
        let node_id = pending["nodeId"].as_str().unwrap();
        command(&cli2, &root2, &enroll, false);
        let revoke = ["node", "revoke", "--base-url", &base2, "--origin", &base2, "--cookie-file", session, "--tenant", &tenant, "--node-id", node_id];
        command(&cli2, &root2, &revoke, true);
        // The operator explicitly clears the local uncertain reservation after revocation.
        if device.exists() { std::fs::remove_file(&device).unwrap(); }
        std::fs::remove_file(&receipt).unwrap();
        command(&cli2, &root2, &enroll, true);
        let status = ["node", "status", "--base-url", &base2, "--origin", &base2, "--tenant", &tenant, "--device-file", device_s];
        assert_eq!(command(&cli2, &root2, &status, true)["active"], true);
        // Enrollment above created an actual Node credential; inspect it only in memory.
        let enrolled: Value = serde_json::from_slice(&std::fs::read(&device).unwrap()).unwrap();
        let node_token = enrolled["credential"].as_str().unwrap();
        assert!(node_token.starts_with("phn1_"));
        tokio::runtime::Handle::current().block_on(async {
            for write in [false, true] {
                let response = if write {
                    client_node.post(format!("{collection_node}/{id_node}/decisions"))
                        .header("Origin", &origin_node).header("Idempotency-Key", "node-denied")
                        .bearer_auth(node_token).json(&json!({"revision":revision,"answer":{"optionId":null,"text":"synthetic"}})).send().await.unwrap()
                } else { client_node.get(&collection_node).bearer_auth(node_token).send().await.unwrap() };
                assert_eq!(response.status(), 401);
                assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
                let body: Value = response.json().await.unwrap(); assert_eq!(body["error"]["code"], "unauthorized");
            }
        });
        let revoke = ["node", "revoke", "--base-url", &base2, "--origin", &base2, "--cookie-file", session, "--tenant", &tenant, "--device-file", device_s];
        command(&cli2, &root2, &revoke, true);
        assert!(!device.exists());
        let mut logout = vec!["identity", "logout"]; logout.extend(common); command(&cli2, &root2, &logout, true);
        assert!(!session2.exists());
    }).await.unwrap();
    drop(proxy_guard);
    if let Some(capture) = capture {
        assert!(
            !capture.failed.load(Ordering::SeqCst),
            "auth wire schema mismatch or observation failure"
        );
        let records = capture.records.lock().unwrap();
        for path in [
            "/auth/sign-in/email",
            "/auth/get-session",
            "/auth/organization/list",
            "/auth/sign-out",
            "/auth/device/code",
            "/auth/device/token",
            "/auth/device",
            "/auth/device/approve",
        ] {
            assert!(
                records
                    .iter()
                    .any(|r| r["path"] == path && r["schemaValid"] == true),
                "missing auth operation observation"
            );
        }
        for (method, path, status) in [
            ("POST", "/auth/sign-in/email", 401),
            ("POST", "/auth/device/approve", 401),
            ("POST", "/auth/device/code", 400),
        ] {
            assert!(
                records.iter().any(|r| r["method"] == method
                    && r["path"] == path
                    && r["status"] == status
                    && r["schemaValid"] == true),
                "missing expected auth negative observation"
            );
        }
        let output = std::env::var_os("PHAROS_AUTH_SCHEMA_RECEIPTS")
            .expect("private auth receipts path required");
        private(Path::new(&output), &serde_json::to_vec(&*records).unwrap());
    }
    server.0.abort();
    let _ = (&mut server.0).await;
}
fn validate_auth_request(
    python: &std::path::Path,
    validator: &std::path::Path,
    document: &std::path::Path,
    item: Value,
    expected: bool,
) -> Result<(), &'static str> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let input = serde_json::to_vec(&item).map_err(|_| "cannot serialize request")?;
    if input.len() > 65536 {
        return Err("request too large");
    }
    struct ChildOwner {
        child: std::process::Child,
        writer: Option<std::thread::JoinHandle<std::io::Result<()>>>,
        reaped: bool,
    }
    impl Drop for ChildOwner {
        fn drop(&mut self) {
            if !self.reaped {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            if let Some(writer) = self.writer.take() {
                let _ = writer.join();
            }
        }
    }
    let child = Command::new(python)
        .arg(validator)
        .arg(document)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot start validator")?;
    let mut owner = ChildOwner {
        child,
        writer: None,
        reaped: false,
    };
    let mut stdin = owner.child.stdin.take().ok_or("validator stdin missing")?;
    owner.writer = Some(
        std::thread::Builder::new()
            .spawn(move || stdin.write_all(&input))
            .map_err(|_| "cannot start validator input")?,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match owner.child.try_wait() {
            Ok(Some(status)) => {
                owner.reaped = true;
                break Some(status);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => break None,
        }
    };
    if status.is_none() {
        return Err("auth wire schema mismatch or timeout");
    }
    let written = owner
        .writer
        .take()
        .ok_or("validator input missing")?
        .join()
        .map_err(|_| "validator input failed")?
        .is_ok();
    if !written || !status.is_some_and(|s| s.code() == Some(if expected { 0 } else { 1 })) {
        return Err("auth wire schema mismatch or timeout");
    }
    Ok(())
}

async fn auth_request_schema(item: Value, expected: bool) {
    let python = PathBuf::from(
        std::env::var_os("PHAROS_AUTH_SCHEMA_PYTHON").expect("schema Python required"),
    );
    let validator = PathBuf::from(
        std::env::var_os("PHAROS_AUTH_REQUEST_VALIDATOR").expect("request validator required"),
    );
    let document = PathBuf::from(
        std::env::var_os("PHAROS_AUTH_SCHEMA_DOCUMENT").expect("fresh schema required"),
    );
    tokio::task::spawn_blocking(move || {
        validate_auth_request(&python, &validator, &document, item, expected)
    })
    .await
    .expect("request validator task")
    .expect("request schema classification");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a fresh schema and isolated new test root"]
async fn auth_request_contract_and_negative_cases() {
    let root = PathBuf::from(std::env::var_os("PHAROS_ACCEPTANCE_ROOT").expect("root required"));
    assert!(root.is_absolute() && root.is_dir());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let base = format!("http://{authority}");
    let mut config = pharos_server_host::HostConfig::new("https://example.test").unwrap();
    config.origin = base.clone();
    config.authority = authority;
    let data = root.join("auth-contract-data");
    let web = root.join("auth-contract-web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let secret = "synthetic-isolated-test-secret-32-bytes";
    initialize_new(
        &data,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@example.test",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let app = pharos_server_host::router(data, web, secret.into(), config)
        .await
        .unwrap();
    let capture = AuthCapture {
        document: std::env::var_os("PHAROS_AUTH_SCHEMA_DOCUMENT")
            .expect("fresh schema required")
            .into(),
        python: std::env::var_os("PHAROS_AUTH_SCHEMA_PYTHON")
            .expect("schema Python required")
            .into(),
        validator: std::env::var_os("PHAROS_AUTH_SCHEMA_VALIDATOR")
            .expect("response validator required")
            .into(),
        records: Arc::new(std::sync::Mutex::new(Vec::new())),
        failed: Arc::new(AtomicBool::new(false)),
    };
    let app = app.layer(axum::middleware::from_fn_with_state(
        capture.clone(),
        observe_auth,
    ));
    let mut server = ServerGuard(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap()
    }));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client setup");
    let login_body = json!({"email":"owner@example.test","password":"SyntheticPassword123!"});
    auth_request_schema(json!({"method":"POST","path":"/auth/sign-in/email","contentType":"application/json","body":login_body}), true).await;
    let login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header("Origin", &base)
        .json(&login_body)
        .send()
        .await
        .unwrap_or_else(|_| panic!("auth transport failure"));
    assert_eq!(login.status(), 200, "allowed origin login");
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    auth_request_schema(json!({"method":"POST","path":"/auth/device/code","contentType":"application/json","body":{"client_id":"pharos-cli"}}), true).await;
    let issued: Value = client
        .post(format!("{base}/auth/device/code"))
        .header("Origin", &base)
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap_or_else(|_| panic!("auth transport failure"))
        .json()
        .await
        .unwrap_or_else(|_| panic!("auth JSON failure"));
    let device = issued["device_code"].as_str().unwrap();
    let user = issued["user_code"].as_str().unwrap();
    auth_request_schema(
        json!({"method":"GET","path":"/auth/device","query":{"user_code":user}}),
        true,
    )
    .await;
    assert_eq!(
        client
            .get(format!("{base}/auth/device"))
            .header("Cookie", &cookie)
            .query(&[("user_code", user)])
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        200,
        "device claim"
    );
    auth_request_schema(json!({"method":"POST","path":"/auth/device/approve","contentType":"application/json","body":{"userCode":user}}), true).await;
    assert_eq!(
        client
            .post(format!("{base}/auth/device/approve"))
            .header("Origin", &base)
            .header("Cookie", &cookie)
            .json(&json!({"userCode":user}))
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        200,
        "device approval"
    );
    let token_body = json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","client_id":"pharos-cli","device_code":device});
    auth_request_schema(json!({"method":"POST","path":"/auth/device/token","contentType":"application/json","body":token_body}), true).await;
    let token: Value = client
        .post(format!("{base}/auth/device/token"))
        .header("Origin", &base)
        .json(&token_body)
        .send()
        .await
        .unwrap_or_else(|_| panic!("auth transport failure"))
        .json()
        .await
        .unwrap_or_else(|_| panic!("auth JSON failure"));
    let bearer = token["access_token"].as_str().unwrap();
    for (label, request) in [
        (
            "cookie",
            client
                .get(format!("{base}/auth/organization/list"))
                .header("Cookie", &cookie),
        ),
        (
            "bearer",
            client
                .get(format!("{base}/auth/organization/list"))
                .bearer_auth(bearer),
        ),
    ] {
        auth_request_schema(
            json!({"method":"GET","path":"/auth/organization/list"}),
            true,
        )
        .await;
        assert_eq!(
            request
                .send()
                .await
                .unwrap_or_else(|_| panic!("auth transport failure"))
                .status(),
            200,
            "organization {label}"
        );
    }
    auth_request_schema(
        json!({"method":"GET","path":"/auth/organization/list"}),
        true,
    )
    .await;
    assert_eq!(
        client
            .get(format!("{base}/auth/organization/list"))
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        401,
        "anonymous organization"
    );
    auth_request_schema(
        json!({"method":"GET","path":"/auth/device","query":{}}),
        false,
    )
    .await;
    assert_eq!(
        client
            .get(format!("{base}/auth/device"))
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        400,
        "missing user code"
    );
    auth_request_schema(
        json!({"method":"GET","path":"/auth/device","query":{"user_code":"invalid-synthetic"}}),
        true,
    )
    .await;
    assert_eq!(
        client
            .get(format!("{base}/auth/device"))
            .query(&[("user_code", "invalid-synthetic")])
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        400,
        "invalid user code"
    );
    for (label, bad) in [
        (
            "grant",
            json!({"grant_type":"wrong","client_id":"pharos-cli","device_code":"synthetic"}),
        ),
        (
            "client",
            json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","client_id":"wrong","device_code":"synthetic"}),
        ),
    ] {
        auth_request_schema(json!({"method":"POST","path":"/auth/device/token","contentType":"application/json","body":bad}), false).await;
        assert_eq!(
            client
                .post(format!("{base}/auth/device/token"))
                .header("Origin", &base)
                .json(&bad)
                .send()
                .await
                .unwrap_or_else(|_| panic!("auth transport failure"))
                .status(),
            400,
            "invalid {label}"
        );
    }
    auth_request_schema(json!({"method":"POST","path":"/auth/sign-in/email","contentType":"application/json","body":login_body}), true).await;
    assert_eq!(
        client
            .post(format!("{base}/auth/sign-in/email"))
            .header("Origin", "https://invalid.example")
            .json(&login_body)
            .send()
            .await
            .unwrap_or_else(|_| panic!("auth transport failure"))
            .status(),
        403,
        "untrusted origin"
    );
    {
        let records = capture.records.lock().unwrap();
        // These cases require explicit status schemas; other defaults remain unmodeled.
        let expected = [
            (
                "allowed_origin",
                "POST",
                "/auth/sign-in/email",
                200,
                true,
                true,
            ),
            ("device_issue", "POST", "/auth/device/code", 200, true, true),
            ("device_claim", "GET", "/auth/device", 200, true, true),
            (
                "device_approve",
                "POST",
                "/auth/device/approve",
                200,
                true,
                true,
            ),
            (
                "device_token",
                "POST",
                "/auth/device/token",
                200,
                true,
                true,
            ),
            (
                "organization_cookie",
                "GET",
                "/auth/organization/list",
                200,
                true,
                true,
            ),
            (
                "organization_bearer",
                "GET",
                "/auth/organization/list",
                200,
                true,
                true,
            ),
            (
                "organization_anonymous",
                "GET",
                "/auth/organization/list",
                401,
                true,
                true,
            ),
            ("missing_user_code", "GET", "/auth/device", 400, false, true),
            ("invalid_user_code", "GET", "/auth/device", 400, true, true),
            (
                "invalid_grant",
                "POST",
                "/auth/device/token",
                400,
                false,
                true,
            ),
            (
                "invalid_client",
                "POST",
                "/auth/device/token",
                400,
                false,
                true,
            ),
            (
                "rejected_origin",
                "POST",
                "/auth/sign-in/email",
                403,
                true,
                true,
            ),
        ];
        assert_eq!(records.len(), expected.len(), "capture count");
        let document: Value =
            serde_json::from_slice(&std::fs::read(&capture.document).expect("schema read"))
                .expect("schema JSON");
        let mut cases = Vec::new();
        for (r, (label, method, path, status, request_valid, response_modeled)) in
            records.iter().zip(expected)
        {
            assert!(
                r["method"] == method && r["path"] == path && r["status"] == status,
                "case capture mismatch"
            );
            let response = &document["paths"][path][method.to_ascii_lowercase()]["responses"];
            if response_modeled {
                assert!(
                    response[status.to_string()]["content"]["application/json"]["schema"]
                        .is_object(),
                    "known response schema missing"
                );
                assert_eq!(
                    r["schemaValid"].as_bool(),
                    Some(true),
                    "known response schema mismatch"
                );
            } else {
                assert!(
                    response[status.to_string()].is_null()
                        && response["default"]["content"].is_null(),
                    "default unexpectedly modeled"
                );
            }
            cases.push(json!({"case":label,"method":method,"path":path,"status":status,"requestSchemaValid":request_valid,"responseSchemaValid":if response_modeled { Some(true) } else { None }}));
        }
        let output =
            std::env::var_os("PHAROS_AUTH_SCHEMA_RECEIPTS").expect("private receipts required");
        private(Path::new(&output), &serde_json::to_vec(&cases).unwrap());
    }
    server.0.abort();
    let _ = (&mut server.0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires fresh auth schema and isolated private fixture root"]
async fn auth_signin_optional_fields_wire() {
    let root = PathBuf::from(std::env::var_os("PHAROS_ACCEPTANCE_ROOT").expect("root required"));
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    assert!(root.is_absolute() && root.canonicalize().unwrap() == root, "root must be absolute and contain no symlink components");
    let meta = std::fs::symlink_metadata(&root).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink());
    assert_eq!(meta.uid(), unsafe { libc::geteuid() });
    assert_eq!(meta.mode() & 0o7777, 0o700);
    let child = root.join("auth-signin-optional");
    std::fs::DirBuilder::new().mode(0o700).create(&child).expect("new private fixture directory required");
    let meta = std::fs::symlink_metadata(&child).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o7777 == 0o700);
    let root = child;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let base = format!("http://{authority}");
    let mut config = pharos_server_host::HostConfig::new("https://example.test").unwrap();
    config.origin = base.clone();
    config.authority = authority;
    let data = root.join("signin-optional-data");
    let web = root.join("signin-optional-web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let secret = "synthetic-isolated-test-secret-32-bytes";
    initialize_new(&data, pharos_server_host::auth_config(secret.into(), &config), BootstrapOwner {
        email: "owner@example.test", name: "Owner", password: "SyntheticPassword123!",
        organization_name: "Fixture", organization_slug: "fixture",
    }).await.unwrap();
    let app = pharos_server_host::router(data, web, secret.into(), config).await.unwrap();
    let capture = AuthCapture {
        document: std::env::var_os("PHAROS_AUTH_SCHEMA_DOCUMENT").expect("fresh schema required").into(),
        python: std::env::var_os("PHAROS_AUTH_SCHEMA_PYTHON").expect("schema Python required").into(),
        validator: std::env::var_os("PHAROS_AUTH_SCHEMA_VALIDATOR").expect("response validator required").into(),
        records: Arc::new(std::sync::Mutex::new(Vec::new())), failed: Arc::new(AtomicBool::new(false)),
    };
    let app = app.layer(axum::middleware::from_fn_with_state(capture.clone(), observe_auth));
    let mut server = ServerGuard(tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }));
    let run = tokio::spawn(async move {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10)).build().unwrap();
    let cases = [
        ("omitted", json!({}), true, 200, false),
        ("remember_false", json!({"rememberMe":false}), true, 200, false),
        ("remember_true", json!({"rememberMe":true}), true, 200, false),
        ("trusted_callback", json!({"callbackURL":"/fixture"}), true, 200, false),
        ("null_callback", json!({"callbackURL":null}), false, 400, false),
        ("null_remember", json!({"rememberMe":null}), false, 400, false),
        ("wrong_callback", json!({"callbackURL":0}), false, 400, false),
        ("wrong_remember", json!({"rememberMe":"false"}), false, 400, false),
        ("foreign_callback", json!({"callbackURL":"https://untrusted.invalid/"}), true, 403, false),
        ("foreign_origin", json!({}), true, 403, true),
    ];
    let mut rows = Vec::new();
    for (label, fields, expected_schema, expected_status, foreign_origin) in cases {
        let mut body = json!({"email":"owner@example.test","password":"SyntheticPassword123!"});
        body.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        auth_request_schema(json!({"method":"POST","path":"/auth/sign-in/email","contentType":"application/json","body":body}), expected_schema).await;
        let before = capture.records.lock().unwrap().len();
        let origin = if foreign_origin { "https://untrusted.invalid" } else { &base };
        let response = client.post(format!("{base}/auth/sign-in/email")).header("Origin", origin)
            .json(&body).send().await.unwrap_or_else(|_| panic!("auth transport failure"));
        let status = response.status().as_u16();
        let values = response.headers().get_all(reqwest::header::CONTENT_TYPE);
        let mut values = values.iter();
        let raw = values.next().expect("missing content type").to_str().expect("invalid content type");
        assert!(values.next().is_none(), "duplicate content type");
        let mut segments = raw.split(';');
        assert!(segments.next().unwrap().trim().eq_ignore_ascii_case("application/json"), "unexpected media type");
        for segment in segments {
            let (key, value) = segment.trim().split_once('=').expect("malformed media parameter");
            let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
            let value = value.trim();
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
            assert!(token(key.trim()) && token(value), "invalid media parameter");
        }
        assert_eq!(status, expected_status, "unexpected status for {label}");
        let record = { let records = capture.records.lock().unwrap(); assert_eq!(records.len(), before + 1); records[before].clone() };
        assert_eq!(record["schemaValid"], true, "schema invalid for {label}");
        assert_eq!(record["status"], status);
        rows.push(json!({"case":label,"method":"POST","path":"/auth/sign-in/email","status":status,"requestSchemaValid":expected_schema,"responseSchemaValid":true,"jsonContentType":true}));
    }
    assert!(!capture.failed.load(Ordering::SeqCst));
    private(&root.join("signin-receipts.json"), &serde_json::to_vec(&rows).unwrap());
    });
    let result = run.await;
    server.0.abort();
    let _ = (&mut server.0).await;
    if let Err(error) = result { if error.is_panic() { std::panic::resume_unwind(error.into_panic()); } panic!("scenario task cancelled"); }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signout_actual_host_anonymous_origin_cookie_and_bearer_revocation() {
    let parent = tempfile::tempdir().unwrap();
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = parent.path().join("root"); let web = parent.path().join("web");
    std::fs::create_dir(&web).unwrap(); std::fs::write(web.join("index.html"), "synthetic").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let cfg = pharos_server_host::HostConfig::local_loopback(&origin).unwrap();
    let secret = "synthetic-isolated-test-secret-32-bytes";
    initialize_new(&root, pharos_server_host::auth_config(secret.into(), &cfg), BootstrapOwner {
        email: "owner@example.test", name: "Owner", password: "SyntheticPassword123!",
        organization_name: "Fixture", organization_slug: "fixture",
    }).await.unwrap();
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&cfg);
    let app = pharos_server_host::router(root, web, secret.into(), cfg).await.unwrap();
    let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(async move { axum::serve(listener, app).with_graceful_shutdown(async { let _ = shutdown.await; }).await });
    let result = tokio::spawn(async move {
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
        let anonymous = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).send().await.unwrap();
        assert!(anonymous.status() == 200, "anonymous signout status");
        let body: Value = anonymous.json().await.unwrap();
        assert!(body == json!({"success":true}), "anonymous signout response");
        async fn json_response(response: reqwest::Response, expected: u16) -> Value {
            assert!(response.status().as_u16() == expected, "unexpected auth status");
            let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
            assert!(content_type.split(';').next().is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json")), "auth response media");
            response.json::<Value>().await.expect("auth response JSON")
        }
        // No OAuth provider extension is configured; relative callback stays local.
        for optional in [json!({"callbackURL":"/fixture"}), json!({"disableRedirect":true}), json!({"state":"synthetic-state"}), json!({"callbackURL":"/fixture","disableRedirect":false,"state":"synthetic-state"})] {
            let response = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).json(&optional).send().await.unwrap();
            assert!(json_response(response, 200).await == json!({"success":true}), "optional signout response");
        }
        let login = client.post(format!("{origin}/auth/sign-in/email")).header("Origin", &origin)
            .json(&json!({"email":"owner@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert!(login.status() == 200, "login failed");
        let login_set_cookie = login.headers().get(reqwest::header::SET_COOKIE).unwrap().to_str().unwrap().to_owned();
        let cookie = login_set_cookie.split(';').next().unwrap().to_owned();
        let cookie_name = cookie.split_once('=').unwrap().0.to_owned();
        let attr = |line: &str, name: &str| -> Option<String> {
            line.split(';').skip(1).filter_map(|part| part.trim().split_once('='))
                .find(|(key,_)| key.eq_ignore_ascii_case(name)).map(|(_,value)| value.trim().to_owned())
        };
        let login_path = attr(&login_set_cookie, "path");
        let login_domain = attr(&login_set_cookie, "domain");
        let body: Value = login.json().await.unwrap();
        let token = body.get("token").and_then(Value::as_str).expect("session token missing").to_owned();
        let cookie_session = client.get(format!("{origin}/auth/get-session")).header("Cookie", &cookie).send().await.unwrap();
        assert!(cookie_session.status() == 200, "cookie positive status");
        let cookie_identity: Value = cookie_session.json().await.unwrap();
        let bearer_session = client.get(format!("{origin}/auth/get-session")).bearer_auth(&token).send().await.unwrap();
        assert!(bearer_session.status() == 200, "bearer positive status");
        let bearer_identity: Value = bearer_session.json().await.unwrap();
        let session_id = cookie_identity.pointer("/session/id").and_then(Value::as_str).expect("session identity missing").to_owned();
        let user_id = cookie_identity.pointer("/user/id").and_then(Value::as_str).expect("user identity missing").to_owned();
        assert!(bearer_identity.pointer("/session/id").and_then(Value::as_str) == Some(session_id.as_str()) && bearer_identity.pointer("/user/id").and_then(Value::as_str) == Some(user_id.as_str()), "cookie and bearer identities differ");
        let denied = client.post(format!("{origin}/auth/sign-out")).header("Origin", "https://untrusted.invalid").header("Cookie", &cookie).send().await.unwrap();
        let denied = json_response(denied, 403).await;
        assert!(denied.get("message").and_then(Value::as_str).is_some_and(|s| !s.is_empty()), "foreign-origin error envelope");
        let still = client.get(format!("{origin}/auth/get-session")).header("Cookie", &cookie).send().await.unwrap();
        assert!(still.status() == 200, "foreign-origin session status");
        let still: Value = still.json().await.unwrap();
        assert!(still.pointer("/session/id").and_then(Value::as_str) == Some(session_id.as_str()) && still.pointer("/user/id").and_then(Value::as_str) == Some(user_id.as_str()), "foreign origin changed session identity");
        let invalid_bodies = [json!({"callbackURL":null}),json!({"callbackURL":1}),json!({"disableRedirect":null}),json!({"disableRedirect":"invalid"}),json!({"state":null}),json!({"state":false})];
        for body in invalid_bodies {
            let invalid = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).header("Cookie", &cookie).json(&body).send().await.unwrap();
            let error = json_response(invalid, 400).await;
            assert!(error.get("message").and_then(Value::as_str).is_some_and(|s| !s.is_empty()), "validation error envelope");
            let still = client.get(format!("{origin}/auth/get-session")).header("Cookie", &cookie).send().await.unwrap();
            assert!(still.status() == 200, "invalid-body session status");
            let still: Value = still.json().await.unwrap();
            assert!(still.pointer("/session/id").and_then(Value::as_str) == Some(session_id.as_str()) && still.pointer("/user/id").and_then(Value::as_str) == Some(user_id.as_str()), "invalid body changed session identity");
        }
        let malformed = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).header("Cookie", &cookie).header(reqwest::header::CONTENT_TYPE,"application/json").body("{").send().await.unwrap();
        let error = json_response(malformed, 400).await;
        assert!(error.get("message").and_then(Value::as_str).is_some_and(|s| !s.is_empty()), "malformed JSON error envelope");
        let still = client.get(format!("{origin}/auth/get-session")).header("Cookie", &cookie).send().await.unwrap();
        assert!(still.status() == 200, "malformed-body session status");
        let still: Value = still.json().await.unwrap();
        assert!(still.pointer("/session/id").and_then(Value::as_str) == Some(session_id.as_str()) && still.pointer("/user/id").and_then(Value::as_str) == Some(user_id.as_str()), "malformed body changed session identity");
        let logout = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).header("Cookie", &cookie).send().await.unwrap();
        assert!(logout.status() == 200, "signout status");
        let cleared = logout.headers().get_all(reqwest::header::SET_COOKIE).iter().any(|value| value.to_str().is_ok_and(|line| {
            let pair = line.split(';').next().unwrap_or("");
            let same_cookie = pair.split_once('=').is_some_and(|(name,value)| name == cookie_name && value.is_empty());
            same_cookie && attr(line, "path") == login_path && attr(line, "domain") == login_domain && attr(line, "max-age").as_deref() == Some("0")
        }));
        assert!(cleared, "session cookie clear missing");
        assert!(logout.json::<Value>().await.unwrap() == json!({"success":true}), "signout response");
        for request in [client.get(format!("{origin}/auth/get-session")).header("Cookie", &cookie), client.get(format!("{origin}/auth/get-session")).bearer_auth(&token)] {
            let session = request.send().await.unwrap();
            assert!(session.status() == 200 && session.json::<Value>().await.unwrap().is_null(), "revoked session still accepted");
        }
        let repeated = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).header("Cookie", &cookie).send().await.unwrap();
        assert!(repeated.status() == 200 && repeated.json::<Value>().await.unwrap() == json!({"success":true}), "repeat signout");
        // Independent fresh session proves the bearer POST path itself.
        let fresh = client.post(format!("{origin}/auth/sign-in/email")).header("Origin", &origin)
            .json(&json!({"email":"owner@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert!(fresh.status() == 200, "fresh login failed");
        let fresh_cookie = fresh.headers().get(reqwest::header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_owned();
        let fresh_body: Value = fresh.json().await.unwrap();
        let fresh_token = fresh_body.get("token").and_then(Value::as_str).expect("fresh session token missing").to_owned();
        let bearer_before = client.get(format!("{origin}/auth/get-session")).bearer_auth(&fresh_token).send().await.unwrap();
        assert!(bearer_before.status() == 200, "fresh bearer status");
        let bearer_before: Value = bearer_before.json().await.unwrap();
        let fresh_session = bearer_before.pointer("/session/id").and_then(Value::as_str).expect("fresh session missing").to_owned();
        let fresh_user = bearer_before.pointer("/user/id").and_then(Value::as_str).expect("fresh user missing").to_owned();
        let cookie_before = client.get(format!("{origin}/auth/get-session")).header("Cookie", &fresh_cookie).send().await.unwrap();
        assert!(cookie_before.status() == 200, "fresh cookie status");
        let cookie_before: Value = cookie_before.json().await.unwrap();
        assert!(cookie_before.pointer("/session/id").and_then(Value::as_str) == Some(fresh_session.as_str()) && cookie_before.pointer("/user/id").and_then(Value::as_str) == Some(fresh_user.as_str()), "fresh credential identities differ");
        let bearer_logout = client.post(format!("{origin}/auth/sign-out")).header("Origin", &origin).bearer_auth(&fresh_token).send().await.unwrap();
        assert!(json_response(bearer_logout, 200).await == json!({"success":true}), "bearer signout response");
        for request in [client.get(format!("{origin}/auth/get-session")).header("Cookie", &fresh_cookie), client.get(format!("{origin}/auth/get-session")).bearer_auth(&fresh_token)] {
            let session = request.send().await.unwrap();
            assert!(session.status() == 200 && session.json::<Value>().await.unwrap().is_null(), "bearer signout did not revoke session");
        }
    }).await;
    let _ = stop.send(());
    let server_ok = match tokio::time::timeout(Duration::from_secs(5), &mut server).await {
        Ok(Ok(Ok(()))) => true,
        Ok(_) => false,
        Err(_) => { server.abort(); let _ = server.await; false }
    };
    let lifecycle_ok = lifecycle.cancel_and_wait().await.is_ok();
    if let Err(error) = result { if error.is_panic() { std::panic::resume_unwind(error.into_panic()); } panic!("scenario cancelled"); }
    assert!(server_ok, "fixture server failed to stop");
    assert!(lifecycle_ok, "fixture lifecycle failed to drain");
}
