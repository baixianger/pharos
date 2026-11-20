//! Executable owner API/file boundary tests; no native endpoints or providers.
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
const TOKEN: &str = "owned-pairing-cli-contract";
fn private_file(path: &Path, value: &[u8]) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(value)
        .unwrap();
}
async fn cli(home: &Path, args: Vec<String>) -> Output {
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
#[derive(Clone)]
struct Api {
    requests: Arc<Mutex<Vec<Value>>>,
    response: Value,
    redirect: bool,
}
async fn handler(
    State(api): State<Api>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    assert!(headers["authorization"].to_str().unwrap() == format!("Bearer {TOKEN}"));
    api.requests.lock().unwrap().push(json!({"method":method.to_string(),"uri":uri.to_string(),"body":if body.is_empty(){Value::Null}else{serde_json::from_slice::<Value>(&body).unwrap()}}));
    (
        if api.redirect {
            StatusCode::TEMPORARY_REDIRECT
        } else {
            StatusCode::OK
        },
        [("location", "/must-not-replay")],
        axum::Json(api.response),
    )
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(response: Value, redirect: bool) -> (String, Api, Server) {
    let api = Api {
        requests: Arc::default(),
        response,
        redirect,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new().fallback(handler).with_state(api.clone());
    (
        format!("http://{address}"),
        api,
        Server(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        })),
    )
}
fn args(operation: &str, url: &str, token: &Path, extra: &[&str]) -> Vec<String> {
    let mut a = vec![
        "pairing".into(),
        operation.into(),
        "--base-url".into(),
        url.into(),
        "--owner-token-file".into(),
        token.to_str().unwrap().into(),
    ];
    a.extend(extra.iter().map(|s| s.to_string()));
    a
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invitation_is_private_and_never_printed_and_existing_output_prevents_a_send() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let (url, api, _server) = serve(
        json!({"nonceB64":"OWNED_NONCE_SENTINEL","signatureB64":"OWNED_SIGNATURE_SENTINEL"}),
        false,
    )
    .await;
    let out = root.path().join("invitation");
    let output = cli(
        root.path(),
        args("invite", &url, &token, &["--out", out.to_str().unwrap()]),
    )
    .await;
    assert!(output.status.success());
    assert_eq!(std::fs::metadata(&out).unwrap().mode() & 0o777, 0o600);
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("OWNED_NONCE_SENTINEL")
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("OWNED_NONCE_SENTINEL"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("OWNED_NONCE_SENTINEL"));
    assert!(api.requests.lock().unwrap()[0]["uri"] == "/api/v1/pairing/invitations");
    let again = cli(
        root.path(),
        args("invite", &url, &token, &["--out", out.to_str().unwrap()]),
    )
    .await;
    assert!(!again.status.success());
    assert_eq!(api.requests.lock().unwrap().len(), 1);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forbidden_flags_and_nonprivate_or_symlink_inputs_fail_before_submission() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let (url, api, _server) = serve(json!({}), false).await;
    let out = root.path().join("result");
    let input = root.path().join("input");
    private_file(&input, b"{}");
    let invalid = cli(
        root.path(),
        args(
            "join",
            &url,
            &token,
            &[
                "--invitation-file",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--token",
                "forbidden-inline-value",
            ],
        ),
    )
    .await;
    assert_eq!(invalid.status.code(), Some(2));
    assert!(!out.exists());
    std::fs::set_permissions(&input, PermissionsExt::from_mode(0o644)).unwrap();
    assert!(
        !cli(
            root.path(),
            args(
                "join",
                &url,
                &token,
                &[
                    "--invitation-file",
                    input.to_str().unwrap(),
                    "--out",
                    out.to_str().unwrap()
                ]
            )
        )
        .await
        .status
        .success()
    );
    std::fs::set_permissions(&input, PermissionsExt::from_mode(0o600)).unwrap();
    let link = root.path().join("link");
    symlink(&input, &link).unwrap();
    assert!(
        !cli(
            root.path(),
            args(
                "join",
                &url,
                &token,
                &[
                    "--invitation-file",
                    link.to_str().unwrap(),
                    "--out",
                    out.to_str().unwrap()
                ]
            )
        )
        .await
        .status
        .success()
    );
    assert!(!out.exists());
    assert!(api.requests.lock().unwrap().is_empty());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_retains_durable_partial_result_but_returns_failure_without_echoing_secrets() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let invitation = root.path().join("invitation");
    private_file(&invitation, br#"{"nonceB64":"OWNED_NONCE_SENTINEL"}"#);
    let acceptance = root.path().join("acceptance");
    private_file(&acceptance,br#"{"admission":{"acceptance":{"signatureB64":"OWNED_SIGNATURE_SENTINEL"}},"contact":{"endpointId":"owned-peer"}}"#);
    let (url,api,_server)=serve(json!({"admission":{"replayed":false,"retained":"OWNED_RESULT_SENTINEL"},"runtime":{"state":"inactive"},"activationError":"admission persisted; activation failed"}),false).await;
    let result = root.path().join("result");
    let output = cli(
        root.path(),
        args(
            "publish",
            &url,
            &token,
            &[
                "--invitation-file",
                invitation.to_str().unwrap(),
                "--acceptance-file",
                acceptance.to_str().unwrap(),
                "--out",
                result.to_str().unwrap(),
            ],
        ),
    )
    .await;
    assert_eq!(output.status.code(), Some(1));
    assert!(result.exists());
    assert!(
        std::fs::read_to_string(&result)
            .unwrap()
            .contains("OWNED_RESULT_SENTINEL")
    );
    for sentinel in [
        "OWNED_NONCE_SENTINEL",
        "OWNED_SIGNATURE_SENTINEL",
        "OWNED_RESULT_SENTINEL",
    ] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(sentinel));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(sentinel));
    }
    let requests = api.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0]["uri"] == "/api/v1/pairing/publish");
    assert!(requests[0]["body"]["contact"]["endpointId"] == "owned-peer");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirect_is_not_followed_or_replayed_and_reservation_remains_private() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let (url, api, _server) = serve(
        json!({"error":{"code":"rejected","message":"OWNED_PRIVATE_ERROR_SENTINEL"}}),
        true,
    )
    .await;
    let out = root.path().join("out");
    let output = cli(
        root.path(),
        args("invite", &url, &token, &["--out", out.to_str().unwrap()]),
    )
    .await;
    assert!(!output.status.success());
    assert_eq!(api.requests.lock().unwrap().len(), 1);
    assert_eq!(std::fs::metadata(&out).unwrap().len(), 0);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("OWNED_PRIVATE_ERROR_SENTINEL"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_route_uses_existing_owner_api_and_validates_before_submission() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let (url, api, _server) = serve(json!({"machineId":"paired-owner","transport":"tcp","runtime":{"state":"active"},"activationError":null}), false).await;
    let output = cli(
        root.path(),
        args(
            "route",
            &url,
            &token,
            &[
                "--machine",
                "paired-owner",
                "--transport",
                "tcp",
                "--host",
                "peer.local",
                "--port",
                "43127",
            ],
        ),
    )
    .await;
    assert!(
        output.status.success(),
        "ordinary paired TCP route command missing"
    );
    let output = cli(
        root.path(),
        args(
            "route",
            &url,
            &token,
            &["--machine", "paired-owner", "--transport", "iroh"],
        ),
    )
    .await;
    assert!(output.status.success());
    let output = cli(
        root.path(),
        args("route", &url, &token, &["--machine", "paired-owner"]),
    )
    .await;
    assert!(output.status.success());
    let requests = api.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["method"], "GET");
    assert_eq!(requests[2]["uri"], "/api/v1/pairing/route/paired-owner");
    assert_eq!(
        requests[0],
        json!({"method":"POST","uri":"/api/v1/pairing/route","body":{"machineId":"paired-owner","route":{"transport":"tcp","host":"peer.local","port":43127}}})
    );
    assert_eq!(
        requests[1]["body"],
        json!({"machineId":"paired-owner","route":{"transport":"iroh"}})
    );
    for extra in [
        vec![
            "--machine",
            "paired-owner",
            "--transport",
            "tcp",
            "--host",
            "peer.local",
        ],
        vec![
            "--machine",
            "paired-owner",
            "--transport",
            "tcp",
            "--host",
            "peer.local",
            "--port",
            "0",
        ],
        vec![
            "--machine",
            "paired-owner",
            "--transport",
            "tcp",
            "--host",
            "peer.local/path",
            "--port",
            "12",
        ],
        vec![
            "--machine",
            "paired-owner",
            "--transport",
            "iroh",
            "--host",
            "peer.local",
        ],
        vec!["--machine", "paired-owner", "--transport", "auto"],
    ] {
        let output = cli(root.path(), args("route", &url, &token, &extra)).await;
        assert_eq!(output.status.code(), Some(2));
    }
    assert_eq!(api.requests.lock().unwrap().len(), 3);
}
