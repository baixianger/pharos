//! Real CLI against an authenticated in-process Node fixture, without a daemon lease.
use serde_json::{Value, json};
use std::{
    io::{Read, Write}, net::TcpStream, os::unix::fs::PermissionsExt,
    process::Command, time::Duration,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_reads_node_machine_and_discovered_session() {
    let temp = tempfile::tempdir().unwrap();
    let discovery_fixture_root = temp.path().join("discovery-fixture");
    let session_dir = discovery_fixture_root.join(".codex/sessions/2026/11");
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(session_dir.join("rollout-fixture.jsonl"), concat!(
        "{\"session_id\":\"node-native-fixture\",\"cwd\":\"/fixture/project\",\"model\":\"fixture\"}\n",
        "{\"role\":\"user\",\"content\":\"synthetic session\"}\n"
    )).unwrap();
    let identity = serde_json::from_value(json!({"deviceId":"node-fixture-owner", "displayName":"Fixture Node", "trustGroupId":"fixture-group", "membershipEpoch":1, "signingPublicKeyB64":"fixture", "roles":["host"]})).unwrap();
    let state = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: temp.path().join("node"),
        identity,
        session_adapter: pharos_http::SessionAdapterChoice::None,
    })
    .unwrap();
    state.hosts.set_discovery_root(&discovery_fixture_root);
    let app = pharos_daemon::auth::with_node_owner_auth(
        pharos_http::node_router(state),
        pharos_daemon::AuthToken::new("node-fixture-token").unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let token = temp.path().join("token");
    std::fs::write(&token, "node-fixture-token").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let base = format!("http://{addr}");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pharos"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(args)
            .arg("--base-url")
            .arg(&base)
            .arg("--owner-token-file")
            .arg(&token)
            .output()
            .unwrap()
    };
    let list = run(&["machine", "list"]);
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    let list: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list["hosts"][0]["hostId"], "node-fixture-owner");
    let get = run(&["machine", "get", "--machine", "node-fixture-owner"]);
    assert!(
        get.status.success(),
        "{}",
        String::from_utf8_lossy(&get.stderr)
    );
    let get: Value = serde_json::from_slice(&get.stdout).unwrap();
    assert_eq!(get["hostId"], "node-fixture-owner");
    let sessions = run(&["session", "list", "--machine", "node-fixture-owner"]);
    assert!(
        sessions.status.success(),
        "{}",
        String::from_utf8_lossy(&sessions.stderr)
    );
    let sessions: Value = serde_json::from_slice(&sessions.stdout).unwrap();
    assert!(
        sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["nativeId"] == "node-native-fixture"),
        "{sessions}"
    );
    let unknown = run(&["session", "list", "--machine", "not-this-node"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("404"));

    // A client may send headers and body in separate packets. The unsupported
    // route must consume the bounded body before returning its structured error.
    let mut delayed = TcpStream::connect(addr).unwrap();
    delayed.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let body = r#"{"waitMs":2000}"#;
    write!(delayed, "POST /api/v1/machines/discovery HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer node-fixture-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    let mut first = [0; 1];
    let pending = delayed.read(&mut first).unwrap_err();
    assert!(matches!(pending.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
    delayed.write_all(body.as_bytes()).unwrap();
    delayed.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut rejection = String::new();
    delayed.read_to_string(&mut rejection).unwrap();
    assert!(rejection.starts_with("HTTP/1.1 502"), "{rejection}");
    assert!(rejection.contains("unsupportedOperation"), "{rejection}");

    let discovery = run(&["machine", "discover"]);
    assert!(!discovery.status.success());
    assert!(
        String::from_utf8_lossy(&discovery.stderr).contains("unsupportedOperation"),
        "unexpected discovery rejection (status {}): {}",
        discovery.status,
        String::from_utf8_lossy(&discovery.stderr)
    );
    server.abort();
    let _ = server.await;
}
