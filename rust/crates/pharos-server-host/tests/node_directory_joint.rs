//! Joint synthetic Node/real BetterAuth Host/real shipping CLI directory fixture.
use axum::http::header;
use ed25519_dalek::SigningKey;
use pharos_server::bootstrap::{BootstrapOwner, initialize_new, open_ready};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn private(path: &Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    f.write_all(bytes).unwrap();
}
fn b64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
fn cli(binary: &Path, args: &[&str]) -> (bool, Vec<u8>, &'static str) {
    let mut child = Command::new(binary)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch CLI");
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut out = Vec::new();
            child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
            let mut stderr = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            let category = [
                "enrollment identity mismatch",
                "enrollment not active or identity mismatch",
                "owner identity mismatch",
                "session is not owned by local Node",
                "session identity mismatch",
                "request failed or outcome uncertain",
                "invalid response",
                "cannot open private file",
                "insecure private file",
                "invalid private JSON",
                "invalid signing key",
                "missing option",
                "invalid option",
                "unknown option",
                "legacy enrollment; reverify or re-enroll",
                "invalid server",
                "invalid origin",
                "enrollment origin mismatch",
                "node directory must be absolute",
                "invalid public name",
                "invalid expiry",
                "grant expired",
                "device file changed",
                "cannot create opaque reference",
                "output must be absolute",
                "invalid output",
                "cannot create private mapping",
                "cannot persist private mapping",
                "cannot sync mapping directory",
                "invalid owner",
                "owner must be loopback",
                "invalid owner token",
                "private paths must be absolute",
                "cannot inspect private file",
                "cannot read private file",
                "private file too large",
                "invalid URL",
                "response too large",
            ]
            .into_iter()
            .find(|e| stderr.trim() == format!("node-directory: {e}"))
            .unwrap_or("other");
            return (status.success(), out, category);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("CLI deadline exceeded");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
async fn receipt(
    records: &mut Vec<Value>,
    request: Value,
    response: reqwest::Response,
    expected: u16,
) -> Value {
    let status = response.status().as_u16();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, expected);
    assert_eq!(cache.as_deref(), Some("no-store"), "resolver response must not be cached");
    records.push(json!({"operationId":"resolveNodeDirectorySession","status":status,"cacheControl":cache,"request":request,"response":body}));
    records.last().unwrap()["response"].clone()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires prebuilt synthetic CLI and Node example"]
async fn real_host_shipping_cli_and_synthetic_owner_resolver() {
    tokio::time::timeout(Duration::from_secs(90), fixture())
        .await
        .expect("joint fixture timed out");
}
async fn fixture() {
    let cli_bin = std::env::var_os("PHAROS_TEST_DIRECTORY_CLI")
        .map(std::path::PathBuf::from)
        .expect("PHAROS_TEST_DIRECTORY_CLI required");
    let node_bin = std::env::var_os("PHAROS_TEST_DIRECTORY_NODE_EXAMPLE")
        .map(std::path::PathBuf::from)
        .expect("PHAROS_TEST_DIRECTORY_NODE_EXAMPLE required");
    assert!(
        cli_bin.is_absolute() && cli_bin.is_file() && node_bin.is_absolute() && node_bin.is_file()
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let config = pharos_server_host::HostConfig::local_loopback(&origin).unwrap();
    let secret = "synthetic-only-secret-thirty-two-bytes";
    let initial = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@fixture.invalid",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let tenant = initial.tenant_id.unwrap();
    let principal = initial.owner_id.unwrap();
    let h = open_ready(&root).await.unwrap();
    let key = SigningKey::from_bytes(&[73; 32]);
    let local = "c554f32a-41b1-4d13-bf17-3a3e6f4d8119";
    let nodes = h.nodes.clone();
    drop(h);
    let node_dir = dir.path().join("node");
    std::fs::create_dir(&node_dir).unwrap();
    std::fs::set_permissions(&node_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&node_dir.join("signing.key"), &[73; 32]);
    private(&node_dir.join("node-identity.json"),json!({"deviceId":local,"displayName":"Synthetic","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":b64(key.verifying_key().as_bytes()),"roles":["host"]}).to_string().as_bytes());
    let device = dir.path().join("device.json");
    let base = format!("{origin}/");
    let mapping = dir.path().join("mappings");
    std::fs::create_dir(&mapping).unwrap();
    std::fs::set_permissions(&mapping, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner_file = dir.path().join("owner-token");
    private(&owner_file, b"synthetic-owner-token");
    let app = pharos_server_host::router(root.clone(), web, secret.into(), config)
        .await
        .unwrap();
    let (host_stop, host_shutdown) = tokio::sync::oneshot::channel::<()>();
    let host = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = host_shutdown.await;
            })
            .await
            .unwrap()
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let login = client
        .post(format!("{origin}/auth/sign-in/email"))
        .header(header::ORIGIN, &origin)
        .json(&json!({"email":"owner@fixture.invalid","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let cookie_file = dir.path().join("cookie.json");
    private(
        &cookie_file,
        json!({"base":base,"origin":base,"cookie":cookie})
            .to_string()
            .as_bytes(),
    );
    let enroll_args = [
        "node",
        "enroll",
        "--base-url",
        base.as_str(),
        "--origin",
        base.as_str(),
        "--cookie-file",
        cookie_file.to_str().unwrap(),
        "--tenant",
        tenant.as_str(),
        "--node-dir",
        node_dir.to_str().unwrap(),
        "--device-file",
        device.to_str().unwrap(),
    ];
    let binary = cli_bin.clone();
    let owned: Vec<String> = enroll_args.iter().map(|s| s.to_string()).collect();
    let enrolled = tokio::task::spawn_blocking(move || {
        cli(
            &binary,
            &owned.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    })
    .await
    .unwrap();
    assert!(enrolled.0, "actual CLI enrollment failed");
    let saved: Value = serde_json::from_slice(&std::fs::read(&device).unwrap()).unwrap();
    assert_eq!(saved["bindingVersion"], 1);
    assert_eq!(saved["localNodeId"], local);
    let node_id = saved["nodeId"].as_str().unwrap().to_owned();
    assert_ne!(node_id, local);
    assert_eq!(
        node_id,
        format!("ed25519:{}", hex::encode(key.verifying_key().as_bytes()))
    );
    let token = saved["credential"].as_str().unwrap().to_owned();
    assert_eq!(
        std::fs::metadata(&device).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut owner = ChildGuard(
        Command::new(node_bin)
            .arg(&node_dir)
            .arg(&device)
            .arg(&mapping)
            .arg(&owner_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch synthetic Node fixture"),
    );
    let stdout = owner.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("Node startup timeout");
    let node: Value = serde_json::from_str(&line).unwrap();
    let owner_base = node["base"].as_str().unwrap();
    let session = node["sessionId"].as_str().unwrap();
    let probe_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    for (label, url, credential) in [
        (
            "server-node",
            format!("{origin}/api/v1/tenants/{tenant}/nodes/me"),
            token.as_str(),
        ),
        (
            "owner-hosts",
            format!("{owner_base}api/v1/hosts"),
            "synthetic-owner-token",
        ),
        (
            "owner-sessions",
            format!("{owner_base}api/v1/machines/{local}/sessions"),
            "synthetic-owner-token",
        ),
        (
            "owner-session",
            format!("{owner_base}api/v1/sessions/{session}"),
            "synthetic-owner-token",
        ),
    ] {
        let response = probe_client
            .get(url)
            .bearer_auth(credential)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.bytes().await.unwrap().len();
        eprintln!("synthetic probe {label}: status={status} bytes={bytes}");
        assert!(
            status == 200 && bytes <= 65536,
            "invalid bounded fixture response: {label}"
        );
    }
    let expiry = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 300)
        .to_string();
    let args = [
        "node-directory",
        "grant",
        "--device-file",
        device.to_str().unwrap(),
        "--node-dir",
        node_dir.to_str().unwrap(),
        "--mapping-dir",
        mapping.to_str().unwrap(),
        "--owner-base",
        owner_base,
        "--owner-token-file",
        owner_file.to_str().unwrap(),
        "--session-id",
        session,
        "--name",
        "Synthetic Session",
        "--expires-at",
        &expiry,
    ];
    let binary = cli_bin.clone();
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (success, out, category) = tokio::task::spawn_blocking(move || {
        cli(
            &binary,
            &owned.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    })
    .await
    .unwrap();
    assert!(success, "grant failed: {category}");
    let result: Value = serde_json::from_slice(&out).unwrap();
    let session_ref = result["sessionRef"].as_str().unwrap().to_owned();
    assert_eq!(
        std::fs::metadata(mapping.join(&session_ref)).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let args = [
        "node-directory",
        "publish",
        "--device-file",
        device.to_str().unwrap(),
        "--node-dir",
        node_dir.to_str().unwrap(),
        "--mapping-dir",
        mapping.to_str().unwrap(),
        "--session-ref",
        &session_ref,
        "--owner-base",
        owner_base,
        "--owner-token-file",
        owner_file.to_str().unwrap(),
    ];
    let binary = cli_bin.clone();
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    assert!(
        tokio::task::spawn_blocking(move || cli(
            &binary,
            &owned.iter().map(String::as_str).collect::<Vec<_>>()
        )
        .0)
        .await
        .unwrap()
    );
    let directory = client
        .get(format!("{origin}/api/v1/tenants/{tenant}/sessions"))
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(
        directory["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["sessionRef"] == session_ref)
    );
    let endpoint = format!("{owner_base}api/v1/node/directory/resolve");
    let request = json!({"serverOrigin":origin,"tenantId":tenant,"serverNodeId":node_id,"sessionRef":session_ref});
    let mut records = Vec::new();
    let unauthorized = client.post(&endpoint).json(&request).send().await.unwrap();
    receipt(&mut records, request.clone(), unauthorized, 401).await;
    let invalid = client
        .post(&endpoint)
        .bearer_auth("synthetic-owner-token")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    receipt(&mut records, json!({}), invalid, 400).await;
    let good = client
        .post(&endpoint)
        .bearer_auth("synthetic-owner-token")
        .json(&request)
        .send()
        .await
        .unwrap();
    let resolved = receipt(&mut records, request.clone(), good, 200).await;
    assert_eq!(resolved["localNodeId"], local);
    assert_eq!(resolved["sessionId"], session);
    let args = [
        "node-directory",
        "unpublish",
        "--device-file",
        device.to_str().unwrap(),
        "--node-dir",
        node_dir.to_str().unwrap(),
        "--mapping-dir",
        mapping.to_str().unwrap(),
        "--session-ref",
        &session_ref,
    ];
    let binary = cli_bin.clone();
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    assert!(
        tokio::task::spawn_blocking(move || cli(
            &binary,
            &owned.iter().map(String::as_str).collect::<Vec<_>>()
        )
        .0)
        .await
        .unwrap()
    );
    let unpublished = client
        .get(format!("{origin}/api/v1/tenants/{tenant}/sessions"))
        .header(header::COOKIE, cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(unpublished.status(), 200);
    let unpublished: Value = unpublished.json().await.unwrap();
    assert!(
        !unpublished["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["sessionRef"] == session_ref)
    );
    let mut wrong = request.clone();
    wrong["sessionRef"] = json!("different-opaque-reference");
    let denied = client
        .post(&endpoint)
        .bearer_auth("synthetic-owner-token")
        .json(&wrong)
        .send()
        .await
        .unwrap();
    receipt(&mut records, wrong, denied, 403).await;
    nodes.revoke(&tenant, &principal, &node_id).unwrap();
    let revoked = client
        .post(&endpoint)
        .bearer_auth("synthetic-owner-token")
        .json(&request)
        .send()
        .await
        .unwrap();
    receipt(&mut records, request.clone(), revoked, 403).await;
    host_stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), host)
        .await
        .expect("Host shutdown timed out")
        .unwrap();
    let offline = client
        .post(&endpoint)
        .bearer_auth("synthetic-owner-token")
        .json(&request)
        .send()
        .await
        .unwrap();
    receipt(&mut records, request, offline, 503).await;
    if let Some(path) = std::env::var_os("PHAROS_NODE_DIRECTORY_RECEIPTS") {
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute());
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .unwrap();
        f.write_all(&serde_json::to_vec_pretty(&records).unwrap())
            .unwrap();
    }
}
