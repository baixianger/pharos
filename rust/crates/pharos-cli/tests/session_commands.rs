//! Executable/API boundary checks; these do not run a provider or a remote host.
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::IntoResponse,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Output},
    sync::{Arc, Mutex},
};

const TOKEN: &str = "owned-session-cli-fixture";
fn private_token(path: &Path) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    writeln!(file, "{TOKEN}").unwrap();
}
async fn cli(args: Vec<String>, home: &Path) -> Output {
    let home = home.to_owned();
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_pharos"))
            .env_clear()
            .env("HOME", home)
            .args(args)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}
#[test]
fn invalid_session_destination_fails_before_reading_credentials_or_body() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env_clear()
        .env("HOME", root.path())
        .args([
            "session",
            "send",
            "--session",
            "peer:owner:",
            "--text-file",
            missing.to_str().unwrap(),
            "--request-id",
            "owned-request",
            "--owner-token-file",
            missing.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("peer:OWNER:SESSION"));
    assert!(!root.path().join("Library").exists());
    assert!(!missing.exists());
}

#[derive(Clone)]
struct Api {
    requests: Arc<Mutex<Vec<Value>>>,
    response: Value,
    reject: bool,
}
async fn handler(
    State(state): State<Api>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    assert_eq!(
        headers.get("authorization").unwrap(),
        &format!("Bearer {TOKEN}")
    );
    state.requests.lock().unwrap().push(json!({"method":method.as_str(),"uri":uri.to_string(),"body":if body.is_empty() {Value::Null} else {serde_json::from_slice::<Value>(&body).unwrap()}}));
    (
        if state.reject {
            StatusCode::NOT_IMPLEMENTED
        } else {
            StatusCode::OK
        },
        axum::Json(state.response),
    )
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(api: Api) -> (String, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().fallback(handler).with_state(api);
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{address}"), Server(task))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machine_inventory_retains_owner_provenance_and_offline_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("owner-token");
    private_token(&token);
    let response = json!({"machineId":"machine-b","inventoryStale":true,"observation":{"reachable":false,"sampledAtMs":1234},"sessions":[{"sessionId":"historical-only","agent":"claude","nativeId":"native-history","provenance":"discovered","resumeCommand":null}]});
    let api = Api {
        requests: Arc::default(),
        response: response.clone(),
        reject: false,
    };
    let (url, _server) = serve(api.clone()).await;
    for command in [["machine", "sessions"], ["session", "list"]] {
        let output = cli(
            [
                command.as_slice(),
                &[
                    "--machine",
                    "machine-b",
                    "--owner-token-file",
                    token.to_str().unwrap(),
                    "--base-url",
                    &url,
                ],
            ]
            .concat()
            .into_iter()
            .map(String::from)
            .collect(),
            root.path(),
        )
        .await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            response
        );
    }
    let requests = api.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert_eq!(request["method"], "GET");
        assert_eq!(request["uri"], "/api/v1/machines/machine-b/sessions");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qualified_session_send_preserves_identity_body_and_request_key_without_retry() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("owner-token");
    private_token(&token);
    let text = root.path().join("prompt");
    std::fs::write(&text, "owned prompt\nsecond line").unwrap();
    let response = json!({"error":{"code":"unsupportedOperation"}});
    let api = Api {
        requests: Arc::default(),
        response,
        reject: true,
    };
    let (url, _server) = serve(api.clone()).await;
    let output = cli(
        [
            "session",
            "send",
            "--session",
            "peer:machine-b:native/id",
            "--request-id",
            "request-1",
            "--text-file",
            text.to_str().unwrap(),
            "--owner-token-file",
            token.to_str().unwrap(),
            "--base-url",
            &url,
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        root.path(),
    )
    .await;
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupportedOperation"));
    let requests = api.requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "must not retry an action");
    assert_eq!(requests[0]["method"], "POST");
    assert_eq!(
        requests[0]["uri"],
        "/api/v1/sessions/peer:machine-b:native%2Fid/messages"
    );
    assert_eq!(
        requests[0]["body"],
        json!({"text":"owned prompt\nsecond line","requestId":"request-1"})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_status_posts_vendor_observation_without_retry() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("owner-token");
    private_token(&token);
    let response = json!({"accepted":true});
    let api = Api {
        requests: Arc::default(),
        response: response.clone(),
        reject: false,
    };
    let (url, _server) = serve(api.clone()).await;
    let output = cli(
        [
            "session",
            "status",
            "--session",
            "thr_local",
            "--state",
            "working",
            "--vendor",
            "codex",
            "--owner-token-file",
            token.to_str().unwrap(),
            "--base-url",
            &url,
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        root.path(),
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        response
    );
    {
        let requests = api.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "must not retry a status observation");
        assert_eq!(requests[0]["method"], "POST");
        assert_eq!(requests[0]["uri"], "/api/v1/sessions/status");
        assert_eq!(
            requests[0]["body"],
            json!({"vendorSessionId":"thr_local","state":"working","vendor":"codex"})
        );
    }
    for bad in ["busy", "Idle", "waiting"] {
        let code = cli(
            [
                "session",
                "status",
                "--session",
                "thr_local",
                "--state",
                bad,
                "--owner-token-file",
                token.to_str().unwrap(),
                "--base-url",
                &url,
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            root.path(),
        )
        .await
        .status
        .code();
        assert_eq!(code, Some(2), "rejected state {bad:?}");
    }
    assert_eq!(api.requests.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_status_maps_hook_stdin_without_hardcoded_session() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("owner-token");
    private_token(&token);
    let api = Api {
        requests: Arc::default(),
        response: json!({"accepted":true}),
        reject: false,
    };
    let (url, _server) = serve(api.clone()).await;
    let hook = json!({
        "session_id": "abc123",
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash"
    })
    .to_string();
    let output = tokio::task::spawn_blocking({
        let home = root.path().to_owned();
        let token = token.to_str().unwrap().to_owned();
        let url = url.clone();
        let hook = hook.clone();
        move || {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = Command::new(env!("CARGO_BIN_EXE_pharos"))
                .env_clear()
                .env("HOME", home)
                .args([
                    "session",
                    "status",
                    "--from-hook-stdin",
                    "--owner-token-file",
                    &token,
                    "--base-url",
                    &url,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(hook.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        }
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = api.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["uri"], "/api/v1/sessions/status");
    assert_eq!(
        requests[0]["body"],
        json!({
            "vendorSessionId":"abc123",
            "state":"waiting_human",
            "hookEventName":"PermissionRequest"
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_read_and_lifecycle_commands_address_only_the_explicit_owner() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("owner-token");
    private_token(&token);
    let api = Api {
        requests: Arc::default(),
        response: json!({"sessionId":"peer:machine-b:session-1"}),
        reject: false,
    };
    let (url, _server) = serve(api.clone()).await;
    for operation in ["get", "history", "config", "stop", "revive"] {
        let output = cli(
            [
                "session",
                operation,
                "--session",
                "peer:machine-b:session-1",
                "--owner-token-file",
                token.to_str().unwrap(),
                "--base-url",
                &url,
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            root.path(),
        )
        .await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["sessionId"],
            "peer:machine-b:session-1"
        );
    }
    let requests = api.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    for (request, (method, suffix)) in requests.iter().zip([
        ("GET", ""),
        ("GET", "/history"),
        ("GET", "/config"),
        ("POST", "/stop"),
        ("POST", "/revive"),
    ]) {
        assert_eq!(request["method"], method);
        assert_eq!(
            request["uri"],
            format!("/api/v1/sessions/peer:machine-b:session-1{suffix}")
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machine_discovery_is_bounded_owner_probe_without_enrollment_flags() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_token(&token);
    let response = json!({"source":"bonjour","windowMs":750,"windowComplete":true,"candidates":[{"machineId":"unpaired-owner","endpointId":"public-key","authenticated":false,"reachability":"unverified","pairingMatch":"unpaired"}]});
    let api = Api {
        requests: Arc::default(),
        response: response.clone(),
        reject: false,
    };
    let (url, _server) = serve(api.clone()).await;
    let prefix = vec![
        "machine".into(),
        "discover".into(),
        "--owner-token-file".into(),
        token.to_str().unwrap().into(),
        "--base-url".into(),
        url,
    ];
    let mut args = prefix.clone();
    args.extend(["--wait-ms".into(), "750".into()]);
    let output = cli(args, root.path()).await;
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        response
    );
    assert_eq!(
        api.requests.lock().unwrap()[0],
        json!({"method":"POST","uri":"/api/v1/machines/discovery","body":{"waitMs":750}})
    );
    for flags in [
        vec!["--wait-ms", "0"],
        vec!["--wait-ms", "10001"],
        vec!["--wait-ms", "invalid"],
        vec!["--machine", "must-not-enroll"],
        vec!["--roles", "controller"],
    ] {
        let mut args = prefix.clone();
        args.extend(flags.into_iter().map(str::to_owned));
        assert_eq!(cli(args, root.path()).await.status.code(), Some(2));
    }
    assert_eq!(api.requests.lock().unwrap().len(), 1);
}
