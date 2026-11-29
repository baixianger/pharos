//! Real Node CLI composition with a synthetic Server and private test root.
//! Run only after confirming the real machine-wide Node lease is free.
use axum::{http::{header, StatusCode}, Json, Router};
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io::Write, os::unix::fs::{OpenOptionsExt, PermissionsExt}, path::Path, process::{Child, Command, Stdio}, sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::Duration};

struct Owned { child: Child, events: std::path::PathBuf, addr: String }
fn event(path: &Path, value: Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).custom_flags(libc::O_NOFOLLOW).open(path) {
        let _ = writeln!(file, "{}", value);
        let _ = file.sync_all();
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            event(&self.events, json!({"event":"cleanup-kill","pid":self.child.id()}));
            let _ = self.child.kill();
            let status = self.child.wait().ok();
            event(&self.events, json!({"event":"cleanup-exit","pid":self.child.id(),"status":status.and_then(|s|s.code())}));
        }
    }
}
fn private(path: &Path, data: &[u8]) {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path).unwrap();
    f.write_all(data).unwrap();
}
fn port() -> u16 { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() }
async fn wait_ready(client: &reqwest::Client, base: &str, owned: &mut Owned) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = owned.child.try_wait().unwrap() {
            event(&owned.events, json!({"event":"early-exit","pid":owned.child.id(),"status":status.code()}));
            panic!("Node exited before readiness; inspect private stderr");
        }
        if let Ok(response) = client.get(format!("{base}/api/v1/hosts")).bearer_auth("synthetic-owner").send().await {
            if response.status() == StatusCode::OK {
                event(&owned.events, json!({"event":"ready","pid":owned.child.id(),"addr":owned.addr}));
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "Node readiness timed out");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
async fn stop(owned: &mut Owned) {
    event(&owned.events, json!({"event":"signal","signal":"SIGTERM","pid":owned.child.id()}));
    assert_eq!(unsafe { libc::kill(owned.child.id() as i32, libc::SIGTERM) }, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = owned.child.try_wait().unwrap() {
            event(&owned.events, json!({"event":"exit","pid":owned.child.id(),"status":status.code(),"success":status.success()}));
            assert!(status.success());
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "Node shutdown timed out");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let closed = std::net::TcpStream::connect_timeout(&owned.addr.parse().unwrap(), Duration::from_secs(1)).is_err();
    event(&owned.events, json!({"event":"port-check","addr":owned.addr,"closed":closed}));
    assert!(closed, "Node listener remained open");
}
fn start(binary: &Path, root: &Path, owner: &Path, addr: &str, device: Option<&Path>, events: &Path, stderr_path: &Path, executable_sha: &str) -> Owned {
    let stderr = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(stderr_path).unwrap();
    let mut cmd = Command::new(binary);
    cmd.args(["serve", "--role", "node", "--addr", addr, "--node-data-dir"])
        .arg(root).arg("--owner-token-file").arg(owner).args(["--disable-control", "--session-adapter", "none"])
        .env_remove("PHAROS_NODE_DIRECTORY_GRANT_DIR").env_remove("PHAROS_NODE_DIRECTORY_GRANT_FILE")
        .env_remove("PHAROS_NODE_HITL_GRANT_FILE").env_remove("PHAROS_DATA_DIR")
        .env("PHAROS_NODE_BROWSER_ORIGIN", "https://fixture.invalid")
        .stdout(Stdio::null()).stderr(Stdio::from(stderr));
    if let Some(path) = device { cmd.env("PHAROS_NODE_DEVICE_FILE", path); } else { cmd.env_remove("PHAROS_NODE_DEVICE_FILE"); }
    let child = cmd.spawn().expect("start captured Node CLI");
    event(events, json!({"event":"spawn","pid":child.id(),"addr":addr,"binarySha256":executable_sha}));
    Owned { child, events: events.to_owned(), addr: addr.to_owned() }
}
async fn record(records: &mut Vec<Value>, response: reqwest::Response, status: u16, request: Value) -> Value {
    assert_eq!(response.status().as_u16(), status);
    assert_eq!(response.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let value: Value = response.json().await.unwrap();
    if status != 200 {
        let code = match status { 400 => "invalidRequest", 401 => "unauthorized", 403 => "forbidden", 503 => "unavailable", _ => panic!("unexpected status") };
        assert_eq!(value["error"]["code"], code);
    }
    records.push(json!({"operationId":"resolveNodeDirectoryNode","status":status,"cacheControl":"no-store","request":request,"response":value}));
    records.last().unwrap()["response"].clone()
}
#[tokio::test(flavor="multi_thread", worker_threads=4)]
#[ignore = "requires captured Node CLI and an unoccupied machine-wide Node lease"]
async fn real_node_cli_mounts_machine_resolver_without_session_grants() {
    assert_eq!(std::env::var("PHAROS_TEST_NODE_LEASE_PREFLIGHT").as_deref(), Ok("confirmed-free"));
    let binary = std::path::PathBuf::from(std::env::var_os("PHAROS_TEST_MACHINE_NODE_CLI").expect("captured CLI required"));
    assert!(binary.is_absolute() && binary.is_file());
    let executable_sha = format!("{:x}", Sha256::digest(std::fs::read(&binary).unwrap()));
    assert_eq!(executable_sha, std::env::var("PHAROS_TEST_MACHINE_NODE_CLI_SHA256").expect("captured CLI hash required"));
    let parent = std::path::PathBuf::from(std::env::var_os("PHAROS_MACHINE_FIXTURE_PARENT").expect("private evidence parent required"));
    let meta = std::fs::symlink_metadata(&parent).unwrap();
    assert!(parent.is_absolute() && meta.is_dir() && !meta.file_type().is_symlink() && meta.permissions().mode() & 0o077 == 0);
    let dir = tempfile::Builder::new().prefix("node-machine-").tempdir_in(parent).unwrap().keep();
    std::fs::set_permissions(&dir,std::fs::Permissions::from_mode(0o700)).unwrap();
    let events = dir.join("lifecycle.jsonl");
    private(&events, b"");
    let root = dir.join("node"); let owner = dir.join("owner-token");
    private(&owner,b"synthetic-owner");
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(3)).build().unwrap();
    let first_addr = format!("127.0.0.1:{}",port()); let first_base = format!("http://{first_addr}");
    let mut first = start(&binary,&root,&owner,&first_addr,None,&events,&dir.join("first.stderr"),&executable_sha);
    wait_ready(&client,&first_base,&mut first).await;
    stop(&mut first).await;
    let identity: Value = serde_json::from_slice(&std::fs::read(root.join("node-identity.json")).unwrap()).unwrap();
    let local = identity["deviceId"].as_str().unwrap().to_owned();
    let key_bytes: [u8;32] = std::fs::read(root.join("signing.key")).unwrap().try_into().unwrap();
    let node = format!("ed25519:{}",hex::encode(SigningKey::from_bytes(&key_bytes).verifying_key().as_bytes()));
    let state = Arc::new(AtomicUsize::new(0)); let stub_state = state.clone();
    let stub_node = node.clone(); let stub_local = local.clone();
    let stub = Router::new().route("/api/v1/tenants/synthetic/nodes/me",axum::routing::get(move |headers: axum::http::HeaderMap| {
        let node = stub_node.clone(); let local = stub_local.clone(); let state = stub_state.clone(); async move {
            if headers.get(header::AUTHORIZATION).and_then(|x|x.to_str().ok()) != Some("Bearer synthetic-device") || state.load(Ordering::SeqCst) == 1 { return (StatusCode::UNAUTHORIZED,Json(json!({}))); }
            (StatusCode::OK,Json(json!({"status":"active","nodeId":node,"localNodeId":local})))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_origin = format!("http://{}",listener.local_addr().unwrap());
    let stub_task = tokio::spawn(async move { axum::serve(listener,stub).await.unwrap() });
    let device = dir.join("device.json");
    private(&device,json!({"bindingVersion":1,"base":format!("{server_origin}/"),"origin":server_origin,"tenant":"synthetic","nodeId":node,"localNodeId":local,"credential":"synthetic-device"}).to_string().as_bytes());
    let addr = format!("127.0.0.1:{}",port()); let base = format!("http://{addr}");
    let mut node_process = start(&binary,&root,&owner,&addr,Some(&device),&events,&dir.join("second.stderr"),&executable_sha);
    wait_ready(&client,&base,&mut node_process).await;
    let endpoint = format!("{base}/api/v1/node/directory/resolve-node");
    let input = json!({"serverOrigin":server_origin,"tenantId":"synthetic","serverNodeId":node});
    let mut records = Vec::new();
    let unauth = client.post(&endpoint).header(header::ORIGIN,"https://fixture.invalid").json(&input).send().await.unwrap();
    record(&mut records,unauth,401,input.clone()).await;
    let bad_origin = client.post(&endpoint).bearer_auth("synthetic-owner").header(header::ORIGIN,"https://wrong.invalid").json(&input).send().await.unwrap();
    record(&mut records,bad_origin,403,input.clone()).await;
    let malformed = client.post(&endpoint).bearer_auth("synthetic-owner").header(header::ORIGIN,"https://fixture.invalid").json(&json!({})).send().await.unwrap();
    record(&mut records,malformed,400,json!({})).await;
    let good = client.post(&endpoint).bearer_auth("synthetic-owner").header(header::ORIGIN,"https://fixture.invalid").json(&input).send().await.unwrap();
    assert_eq!(record(&mut records,good,200,input.clone()).await,json!({"localNodeId":local}));
    let usage = client.get(format!("{base}/api/v1/machines/{local}/usage")).send().await.unwrap();
    assert_eq!(usage.status(),StatusCode::UNAUTHORIZED);
    state.store(1,Ordering::SeqCst);
    let revoked = client.post(&endpoint).bearer_auth("synthetic-owner").header(header::ORIGIN,"https://fixture.invalid").json(&input).send().await.unwrap();
    record(&mut records,revoked,403,input.clone()).await;
    stub_task.abort(); let _ = stub_task.await;
    let offline = client.post(&endpoint).bearer_auth("synthetic-owner").header(header::ORIGIN,"https://fixture.invalid").json(&input).send().await.unwrap();
    record(&mut records,offline,503,input).await;
    stop(&mut node_process).await;
    assert_eq!(format!("{:x}", Sha256::digest(std::fs::read(&binary).unwrap())),executable_sha);
    let output = std::path::PathBuf::from(std::env::var_os("PHAROS_MACHINE_RESOLVER_RECEIPTS").expect("private receipt path required"));
    assert!(output.is_absolute());
    let parent = output.parent().unwrap().metadata().unwrap();
    assert!(parent.is_dir() && parent.permissions().mode() & 0o077 == 0);
    for item in &mut records { item["binarySha256"] = json!(executable_sha); }
    private(&output,serde_json::to_vec_pretty(&records).unwrap().as_slice());
}
